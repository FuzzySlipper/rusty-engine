use super::*;

#[test]
fn joint_change_rejects_missing_joint_without_poisoning_or_mutating_call() {
    const BODY: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        BTreeMap::from([("body.glb".to_owned(), crate::ContentBytes::from(BODY))]),
    );
    bridge.begin_call();
    let text = |s: &str| NativeUtf8Slice {
        bytes: s.as_ptr(),
        len: s.len(),
    };
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: text("body.glb"),
            deferred: false,
        })
        .unwrap();
    let body = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .unwrap();
    let child = bridge.create_primitive(primitive_request()).unwrap();
    let body_fact = appearance_fact(body);
    let mut child_fact = appearance_fact(child);
    child_fact.object_id = 8;
    child_fact.has_parent_object = true;
    child_fact.parent_object_id = body_fact.object_id;
    let facts = [body_fact, child_fact];
    let attachments = [NativeMeshJointAttachment {
        child_object_id: 8,
        joint: text("RightHand"),
    }];
    let mut request = NativeAppearanceChangesRequest {
        upserts: facts.as_ptr(),
        upserts_len: facts.len(),
        removals: std::ptr::null(),
        removals_len: 0,
        attachments: attachments.as_ptr(),
        attachments_len: 1,
    };
    let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
    let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe { publish_appearance_changes(context, &request, &mut receipt) },
        ABI_OK
    );
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    // A snapshot cannot name joints, so it keeps the attachment.
    unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap();
    let mut world = render_presentation::PresentationWorld::default();
    let mut settle = |bridge: &mut RuntimeAppearanceBridge| {
        bridge.settle_call();
        for output in &bridge.call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        bridge.warn_missing_references();
        world.snapshot().frame.ops.iter().find_map(|op| match op {
            RenderDiff::SetParentJoint {
                joint: Some(joint), ..
            } => Some(joint.clone()),
            _ => None,
        })
    };
    assert_eq!(settle(&mut bridge).as_deref(), Some("RightHand"));
    assert!(sink.snapshot().events.is_empty());

    // A joint the body does not have is kept, with one warning: the child
    // hangs at the body's origin.
    bridge.begin_call();
    let missing = [NativeMeshJointAttachment {
        child_object_id: 8,
        joint: text("MissingHand"),
    }];
    request.attachments = missing.as_ptr();
    assert_eq!(
        unsafe { publish_appearance_changes(context, &request, &mut receipt) },
        ABI_OK
    );
    assert_eq!(settle(&mut bridge).as_deref(), Some("MissingHand"));
    let warned: Vec<String> = sink
        .snapshot()
        .events
        .iter()
        .map(|event| format!("{}: {}", event.code(), event.message()))
        .collect();
    assert!(
        warned.len() == 1
            && warned[0].starts_with("CSHARP_JOINT_ATTACHMENT")
            && warned[0].contains("MissingHand"),
        "{warned:?}"
    );
}

#[test]
fn large_object_ids_and_zero_rotations_publish_and_non_finite_transforms_are_refused() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let parent = bridge.create_primitive(primitive_request()).unwrap();
    let child = bridge.create_primitive(primitive_request()).unwrap();
    // Object ids are the product's u64s; render frames never reach
    // JavaScript, so ids above 2^53 pass as they are.
    let parent_id = 1_u64 << 60;
    let mut parent_fact = appearance_fact(parent);
    parent_fact.object_id = parent_id;
    // A zero rotation is admitted; the renderer draws it as the identity.
    parent_fact.transform.rotation = NativeQuat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    let mut child_fact = appearance_fact(child);
    child_fact.object_id = parent_id + 1;
    child_fact.has_parent_object = true;
    child_fact.parent_object_id = parent_id;
    // A non-finite component is refused where the fact enters, before
    // anything is staged: it would reach the renderer's shared bounds.
    for poison in [f32::NAN, f32::INFINITY] {
        let mut bad = child_fact;
        bad.transform.translation.x = poison;
        let facts = [parent_fact, bad];
        let error = unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap_err();
        assert_eq!(error.code(), "CSHARP_APPEARANCE_TRANSFORM");
    }
    let mut bad = child_fact;
    bad.transform.scale.y = f32::NAN;
    let error = unsafe { bridge.stage_snapshot(&bad, 1) }.unwrap_err();
    assert_eq!(error.code(), "CSHARP_APPEARANCE_TRANSFORM");
    assert!(bridge.call.outputs.is_empty());

    let facts = [parent_fact, child_fact];
    unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap();
    bridge.settle_call();
    let mut world = render_presentation::PresentationWorld::default();
    for output in bridge.call.outputs {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            world.apply(frame.clone()).unwrap();
        }
    }
    let sources = world
        .snapshot()
        .frame
        .ops
        .iter()
        .filter_map(|op| match op {
            RenderDiff::Create { node, .. } => {
                Some((node.metadata.source_entity?, node.transform.rotation))
            }
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        sources,
        BTreeMap::from([(parent_id, [0.0; 4]), (parent_id + 1, [0.0, 0.0, 0.0, 1.0])])
    );
}

#[test]
fn product_call_snapshot_shares_immutable_resource_bodies() {
    let bytes: Arc<[u8]> = Arc::from(vec![0x5a; 8 * 1024 * 1024]);
    let pointer = bytes.as_ptr();
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge
        .call
        .state
        .render_resources
        .stage(CsharpRenderResource::test_mesh(crate::ContentBytes::from(
            bytes,
        )))
        .unwrap();

    bridge.begin_call();
    let call = &bridge.call;
    let resource = call.state.render_resources.get(1).unwrap();
    assert_eq!(resource.bytes().as_ptr(), pointer);
    assert_eq!(resource.bytes().len(), 8 * 1024 * 1024);
}

#[test]
#[ignore = "run by scripts/run-performance-regression.sh"]
fn performance_probe_appearance_call_stage() {
    const ITERATIONS: usize = 10_000;
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge
        .call
        .state
        .render_resources
        .stage(CsharpRenderResource::test_mesh(crate::ContentBytes::from(
            vec![0x5a; 8 * 1024 * 1024],
        )))
        .unwrap();
    for _ in 0..100 {
        bridge.begin_call();
        bridge.end_call();
    }
    let allocated_pointer = bridge
        .call
        .state
        .render_resources
        .get(1)
        .unwrap()
        .bytes()
        .as_ptr();
    let mut durations = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        let started = std::time::Instant::now();
        bridge.begin_call();
        assert_eq!(
            bridge
                .call
                .state
                .render_resources
                .get(1)
                .unwrap()
                .bytes()
                .as_ptr(),
            allocated_pointer,
        );
        bridge.end_call();
        durations.push(started.elapsed().as_nanos());
    }
    durations.sort_unstable();
    let median = durations[(durations.len() - 1) / 2] as f64 / 1_000_000.0;
    let p95 =
        durations[((durations.len() - 1) as f64 * 0.95).round() as usize] as f64 / 1_000_000.0;
    let mean = durations.iter().sum::<u128>() as f64 / durations.len() as f64 / 1_000_000.0;
    println!(
        "RUSTY_PERF {}",
        serde_json::json!({
            "schemaVersion": 1,
            "lane": "rust-appearance-call-stage",
            "iterations": ITERATIONS,
            "unit": "milliseconds",
            "resourceBytes": 8 * 1024 * 1024,
            "minimum": durations[0] as f64 / 1_000_000.0,
            "median": median,
            "p95": p95,
            "maximum": durations[durations.len() - 1] as f64 / 1_000_000.0,
            "mean": mean,
        })
    );
}

#[test]
fn appearance_snapshot_copies_parent_identity_into_the_retained_graph() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let parent = bridge
        .create_primitive(NativePrimitiveAppearanceRequest {
            geometry: NativePrimitiveGeometry::Group,
            ..primitive_request()
        })
        .unwrap();
    let child = bridge.create_primitive(primitive_request()).unwrap();
    let parent_fact = appearance_fact(parent);
    let mut child_fact = appearance_fact(child);
    child_fact.object_id = 8;
    child_fact.has_parent_object = true;
    child_fact.parent_object_id = parent_fact.object_id;

    let facts = [child_fact, parent_fact];
    unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.expect("hierarchical snapshot");

    // The managed entity projection forwards snapshots as given. A
    // repeated object takes its last fact; the Engine refuses a missing
    // parent and a cycle, and a refused snapshot adds nothing to the call.
    let repeated = [child_fact, parent_fact, parent_fact];
    unsafe { bridge.stage_snapshot(repeated.as_ptr(), repeated.len()) }
        .expect("a repeated object takes its last fact");
    let mut orphan = child_fact;
    orphan.parent_object_id = 99;
    let mut cyclic_parent = parent_fact;
    cyclic_parent.has_parent_object = true;
    cyclic_parent.parent_object_id = child_fact.object_id;
    for refused in [vec![orphan, parent_fact], vec![child_fact, cyclic_parent]] {
        let error = unsafe { bridge.stage_snapshot(refused.as_ptr(), refused.len()) }
            .expect_err("invalid hierarchy is refused");
        assert_eq!(error.code(), "CSHARP_VISUAL_SNAPSHOT");
    }
    assert_eq!(bridge.call.state.projector.retained_objects(), 2);
    bridge.settle_call();
    assert!(matches!(
        bridge.call.render_ops().as_slice(),
        [
            render_model::RenderDiff::Create {
                parent: None,
                node: render_model::RenderNode {
                    geometry: Geometry::Group,
                    ..
                },
                ..
            },
            render_model::RenderDiff::Create {
                parent: Some(_),
                ..
            },
        ]
    ));
}
