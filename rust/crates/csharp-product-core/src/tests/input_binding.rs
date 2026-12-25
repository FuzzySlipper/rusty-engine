use super::*;
use runtime_input::RuntimeDirectIntentClaim;

#[test]
fn duplicate_input_returns_recoverable_cursor_without_replaying_the_event() {
    let _guard = DIRECT_INPUT_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _drop_guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    let (mut runtime, root) = direct_input_fixture_runtime("duplicate-input-recovery");

    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start duplicate-input fixture");
    runtime
        .admit_manual_step()
        .expect("drain start clear before duplicate input");
    DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();

    let binding = input_binding(&runtime.lifecycle);
    let first = input_clear(binding, 1);
    runtime
        .input(ProductHostInputBatch::new(vec![first.clone()]))
        .expect("admit first input");
    let warnings = runtime.diagnostics.snapshot().warning_count;
    let duplicate = runtime
        .input(ProductHostInputBatch::new(vec![first]))
        .expect("safe duplicate returns a typed receipt");
    assert_eq!(
        runtime.diagnostics.snapshot().warning_count,
        warnings,
        "a safe drop is not a warning"
    );
    let result = duplicate.result();
    assert!(!result.is_accepted());
    let encoded = serde_json::to_value(result).expect("duplicate receipt serializes");
    assert_eq!(encoded["code"], "CSHARP_INPUT_STALE_DROPPED");
    assert_eq!(encoded["disposition"], "rejected-recoverable");
    assert_eq!(encoded["acceptedCount"], 0);
    assert_eq!(encoded["droppedCount"], 1);
    assert_eq!(encoded["acceptedThrough"], serde_json::Value::Null);
    assert_eq!(encoded["consumedThrough"], "1");
    assert_eq!(encoded["nextInputSequence"], "2");

    runtime
        .admit_manual_step()
        .expect("deliver only the first input");
    let events = DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].len(), 1);
    assert_eq!(events[0][0].kind, NativeInputEventKind::Clear);
    assert_eq!(events[0][0].sequence, 1);

    drop(runtime);
    fs::remove_dir_all(root).expect("remove duplicate-input fixture content");
}

#[test]
fn control_and_lifecycle_refuse_a_binding_that_was_replaced() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("mailbox-fence-admission");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    let old_binding = runtime.binding();
    runtime
        .control(
            product_host_contracts::ProductHostControlOperation::Replace,
            old_binding,
        )
        .unwrap();
    let binding = runtime.binding();
    assert!(runtime
        .control(
            product_host_contracts::ProductHostControlOperation::Replace,
            old_binding,
        )
        .is_err());
    assert!(runtime
        .lifecycle_with_binding(ProductHostLifecycleOperation::Restart, Some(old_binding))
        .is_err());
    runtime
        .control(
            product_host_contracts::ProductHostControlOperation::Replace,
            binding,
        )
        .unwrap();
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_menu_pauses_and_resumes_whoever_holds_input_and_twice_is_no_fault() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("menu-pause");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    // The window took input back after the page last read its binding.
    let page = runtime.binding();
    runtime
        .control(
            product_host_contracts::ProductHostControlOperation::Replace,
            page,
        )
        .unwrap();
    for (operation, state) in [
        (ProductHostLifecycleOperation::Pause, RuntimeState::Paused),
        (ProductHostLifecycleOperation::Resume, RuntimeState::Running),
    ] {
        runtime
            .lifecycle_with_binding(operation, Some(page))
            .unwrap();
        assert_eq!(runtime.lifecycle.state(), state);
        let Err(again) = runtime.lifecycle_with_binding(operation, Some(page)) else {
            panic!("the state was reached already");
        };
        assert_eq!(
            again.disposition(),
            product_host_contracts::ProductHostFaultDisposition::RejectedRecoverable
        );
        assert_eq!(runtime.lifecycle.state(), state);
    }
    // A page from before a restart does not reach the new game.
    let restarted = runtime.binding();
    runtime
        .lifecycle_with_binding(ProductHostLifecycleOperation::Restart, Some(restarted))
        .unwrap();
    assert!(runtime
        .lifecycle_with_binding(ProductHostLifecycleOperation::Pause, Some(page))
        .is_err());
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_harness_claim_holds_input_until_release_or_its_lease_lapses() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = realtime_drop_fixture_runtime("input-claim");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    let page = runtime.binding();
    let claim_of = |outputs: &[RuntimePublication]| match outputs.first() {
        Some(RuntimePublication::Binding { input_claim, .. }) => input_claim.clone(),
        other => panic!("a control change publishes a binding first, not {other:?}"),
    };

    let lease = std::time::Duration::from_secs(60);

    // A claim moves the binding, clears held input, and names its holder.
    let (_, outputs) = runtime
        .claim_control(page, "crew-agent-2".to_owned(), lease)
        .expect("claim")
        .into_parts();
    assert_ne!(runtime.binding(), page, "a claim moves the binding");
    assert_eq!(claim_of(&outputs).as_deref(), Some("crew-agent-2"));
    assert_eq!(runtime.pending_inputs.len(), 1);
    assert_eq!(
        runtime.pending_inputs[0].clear_reason,
        NativeInputClearReason::ControlRevisionChange
    );
    // The page's binding is stale now; a page attaching sees the claim.
    assert!(runtime
        .claim_control(page, "other".to_owned(), lease)
        .is_err());
    let (_, attached) = runtime.connect().unwrap().into_parts();
    assert!(attached.iter().any(|output| matches!(
        output,
        RuntimePublication::Binding { input_claim: Some(label), .. } if label == "crew-agent-2"
    )));

    // Release hands input back to the page.
    let (_, released) = runtime
        .control(ProductHostControlOperation::Release, runtime.binding())
        .unwrap()
        .into_parts();
    assert_eq!(claim_of(&released), None);

    // A lease that lapses without input is released on the tick that finds it lapsed.
    runtime
        .claim_control(
            runtime.binding(),
            "crew-agent-3".to_owned(),
            std::time::Duration::from_millis(1),
        )
        .unwrap();
    let held = runtime.binding();
    // The lease counts from the first observation after the claim.
    runtime
        .advance_realtime(CanonicalU64::new(1_000_000))
        .unwrap();
    assert_eq!(runtime.binding(), held);
    let (_, expired) = runtime
        .advance_realtime(CanonicalU64::new(2_000_000))
        .unwrap()
        .into_parts();
    assert_eq!(claim_of(&expired), None);
    assert_ne!(runtime.binding(), held, "the release moves the binding");
    assert_eq!(
        runtime.pending_inputs.last().unwrap().clear_reason,
        NativeInputClearReason::ControlRevisionChange
    );
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_desktop_window_holds_gameplay_input_until_it_gives_it_back_or_a_harness_claims_it() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = realtime_drop_fixture_runtime("window-input");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    let page = runtime.binding();
    let window_of = |outputs: &[RuntimePublication]| match outputs.first() {
        Some(RuntimePublication::Binding { window_input, .. }) => *window_input,
        other => panic!("a route change publishes a binding first, not {other:?}"),
    };
    let w = |edge| RuntimeInputFact::Key {
        code: runtime_input_model::KeyboardControl::KeyW,
        edge,
    };

    // The window's facts are dropped until it holds input.
    let before = runtime.pending_inputs.len();
    runtime
        .window_input(vec![w(runtime_input_model::PhysicalEdge::Pressed)])
        .unwrap();
    assert_eq!(runtime.pending_inputs.len(), before);

    // Taking input moves the binding, clears held input and says so.
    let (_, outputs) = runtime
        .route_window_input(true, false)
        .unwrap()
        .into_parts();
    assert!(window_of(&outputs));
    assert_ne!(runtime.binding(), page);
    let routed = runtime.binding();
    assert_eq!(
        runtime.pending_inputs[0].clear_reason,
        NativeInputClearReason::ControlRevisionChange
    );
    let (_, again) = runtime
        .route_window_input(true, false)
        .unwrap()
        .into_parts();
    assert!(again.is_empty(), "taking it again changes nothing");
    assert_eq!(runtime.binding(), routed);

    // The window's facts take the lane's next sequences and reach the
    // product under the window's binding.
    runtime
        .window_input(vec![
            w(runtime_input_model::PhysicalEdge::Pressed),
            w(runtime_input_model::PhysicalEdge::Released),
        ])
        .unwrap();
    let keys: Vec<_> = runtime
        .pending_inputs
        .iter()
        .filter(|input| input.kind == NativeInputEventKind::Key)
        .map(|input| (input.keyboard, input.edge))
        .collect();
    assert_eq!(
        keys,
        [
            (NativeKeyboardControl::KeyW, NativeInputEdge::Pressed),
            (NativeKeyboardControl::KeyW, NativeInputEdge::Released),
        ]
    );
    assert_eq!(runtime.next_input_sequence(), CanonicalU64::new(3));

    // A harness's claim takes input from the window; the window's facts
    // and its giving back change nothing then, and it cannot take input
    // back while the claim holds.
    let lease = std::time::Duration::from_secs(60);
    let (_, claimed) = runtime
        .claim_control(routed, "crew-agent-2".to_owned(), lease)
        .unwrap()
        .into_parts();
    assert!(!window_of(&claimed));
    let held = runtime.pending_inputs.len();
    runtime
        .window_input(vec![w(runtime_input_model::PhysicalEdge::Pressed)])
        .unwrap();
    assert_eq!(runtime.pending_inputs.len(), held);
    let claim = runtime.binding();
    assert!(runtime
        .route_window_input(false, false)
        .unwrap()
        .into_parts()
        .1
        .is_empty());
    assert!(runtime
        .route_window_input(true, false)
        .unwrap()
        .into_parts()
        .1
        .is_empty());
    assert_eq!(runtime.binding(), claim);

    // Once the harness releases, the window takes input and gives it back.
    runtime
        .control(ProductHostControlOperation::Release, claim)
        .unwrap();
    runtime.route_window_input(true, false).unwrap();
    let routed = runtime.binding();
    let (_, returned) = runtime
        .route_window_input(false, false)
        .unwrap()
        .into_parts();
    assert!(!window_of(&returned));
    assert_ne!(
        runtime.binding(),
        routed,
        "giving input back moves the binding"
    );
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_pages_controller_reaches_the_product_while_the_window_holds_input() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = realtime_drop_fixture_runtime("window-controller");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    let page = input_binding(&runtime.lifecycle);
    let context = runtime.input_lane.context().clone();
    let event = |binding, sequence, fact| {
        RuntimeInputEvent::Physical(RuntimeInputIngress::new(
            binding,
            sequence,
            context.clone(),
            fact,
        ))
    };
    let button = RuntimeInputFact::ControllerButton {
        button: runtime_input_model::ControllerButton::Button0,
        edge: runtime_input_model::PhysicalEdge::Pressed,
    };
    let key = RuntimeInputFact::Key {
        code: runtime_input_model::KeyboardControl::KeyW,
        edge: runtime_input_model::PhysicalEdge::Pressed,
    };
    runtime.route_window_input(true, false).unwrap();
    let routed = input_binding(&runtime.lifecycle);
    let before = runtime.pending_inputs.len();
    // The page's batch carries its own sequences; its controller fact
    // takes the lane's next one, its key is the window's to send, and a
    // fact from before the window took input is stale.
    runtime
        .input(ProductHostInputBatch::new(vec![
            event(routed, 7, key),
            event(routed, 8, button.clone()),
            event(page, 1, button.clone()),
        ]))
        .unwrap();
    let kinds: Vec<_> = runtime.pending_inputs[before..]
        .iter()
        .map(|input| input.kind)
        .collect();
    assert_eq!(kinds, [NativeInputEventKind::ControllerButton]);
    assert_eq!(runtime.next_input_sequence(), CanonicalU64::new(2));

    // A window that reads the controller itself leaves the page none.
    runtime.route_window_input(false, false).unwrap();
    runtime.route_window_input(true, true).unwrap();
    let reading = input_binding(&runtime.lifecycle);
    let before = runtime.pending_inputs.len();
    runtime
        .input(ProductHostInputBatch::new(vec![event(
            reading,
            1,
            button.clone(),
        )]))
        .unwrap();
    assert!(
        runtime.pending_inputs[before..]
            .iter()
            .all(|input| input.kind != NativeInputEventKind::ControllerButton),
        "the page's controller does not count"
    );
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn page_claims_made_as_the_window_takes_or_gives_back_input_reach_the_product_once() {
    let _guard = DIRECT_INPUT_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _drop_guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = remapping_fixture_runtime("window-route-claims");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    runtime.admit_manual_step().unwrap();
    let claim = |binding, sequence| {
        RuntimeInputEvent::DirectIntent(RuntimeDirectIntentClaim::new(
            binding,
            sequence,
            standard_input_context(),
            "fixture.attack",
            RuntimeIntentValue::Digital { active: true },
        ))
    };
    let delivered_claims = || {
        let events = std::mem::take(
            &mut *DIRECT_INPUT_CALLBACK_EVENTS
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        events
            .iter()
            .flatten()
            .filter(|event| {
                event.provenance == NativeInputProvenance::DirectUi
                    && event.intent == b"fixture.attack"
            })
            .count()
    };
    delivered_claims();

    // A menu choice claims, then returns to play: the window takes the
    // pointer. The claim admitted before the grab, one still on the old
    // binding, and one made under the new binding while the window holds
    // input all reach the product; a replayed batch adds nothing.
    let page = runtime.binding();
    let page_input = input_binding(&runtime.lifecycle);
    runtime
        .input(ProductHostInputBatch::new(vec![claim(page_input, 1)]))
        .unwrap();
    runtime.route_window_input(true, false).unwrap();
    let routed = input_binding(&runtime.lifecycle);
    assert_ne!(runtime.binding(), page);
    for _ in 0..2 {
        runtime
            .input(ProductHostInputBatch::new(vec![claim(page_input, 2)]))
            .unwrap();
    }
    runtime
        .input(ProductHostInputBatch::new(vec![claim(routed, 1)]))
        .unwrap();
    runtime.admit_manual_step().unwrap();
    assert_eq!(delivered_claims(), 3);

    // Escape gives the pointer back; the page claims a pause in its
    // pointerlockchange handler before it adopts the new binding. Its
    // clear on adopting it keeps the claim, and its later claims follow
    // the usual path.
    runtime.route_window_input(false, false).unwrap();
    let returned = input_binding(&runtime.lifecycle);
    for _ in 0..2 {
        runtime
            .input(ProductHostInputBatch::new(vec![claim(routed, 2)]))
            .unwrap();
    }
    runtime
        .input(ProductHostInputBatch::new(vec![
            RuntimeInputEvent::Physical(RuntimeInputIngress::new(
                returned,
                1,
                standard_input_context(),
                RuntimeInputFact::Clear {
                    reason: InputClearReason::ControlRevisionChange,
                },
            )),
            claim(returned, 2),
        ]))
        .unwrap();
    // Once the page sends under the new binding, nothing older counts.
    runtime
        .input(ProductHostInputBatch::new(vec![claim(routed, 3)]))
        .unwrap();
    runtime.admit_manual_step().unwrap();
    assert_eq!(delivered_claims(), 2);
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn host_input_recovery_rebinds_in_place_without_a_world_snapshot() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("host-input-recovery");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start host-input recovery fixture");
    let previous_binding = runtime.binding();
    let pending_binding = input_binding(&runtime.lifecycle);
    runtime.pending_inputs.push(clear_input_owned(
        pending_binding,
        InputClearReason::FocusLoss,
    ));

    let (_, outputs) = runtime
        .recover_input_overflow()
        .expect("host input recovery completes")
        .into_parts();
    assert_ne!(runtime.binding(), previous_binding);
    assert_eq!(runtime.pending_inputs.len(), 1);
    assert_eq!(
        runtime.pending_inputs[0].clear_reason,
        NativeInputClearReason::ControlRevisionChange
    );
    let recovery = outputs.iter().map(publication_value).collect::<Vec<_>>();
    assert_eq!(recovery.first().unwrap()["kind"], "binding");
    assert_eq!(recovery.last().unwrap()["kind"], "complete-baseline");
    // A same-incarnation input fence rebinds in place: no world snapshot.
    assert!(!recovery.iter().any(|output| output["kind"] == "frame"));
    runtime
        .admit_manual_step()
        .expect("next operation remains usable after input recovery");

    drop(runtime);
    fs::remove_dir_all(root).expect("remove host input recovery fixture content");
}

#[test]
fn a_refused_input_batch_fences_input_and_releases_held_keys() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("refused-input-fence");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start refused-input fixture");
    let old_binding = input_binding(&runtime.lifecycle);
    let physical = |binding, sequence, fact| {
        RuntimeInputEvent::Physical(RuntimeInputIngress::new(
            binding,
            sequence,
            standard_input_context(),
            fact,
        ))
    };
    let key_w = |edge| RuntimeInputFact::Key {
        code: runtime_input_model::KeyboardControl::KeyW,
        edge,
    };
    let pointer_delta = || RuntimeInputFact::PointerDelta {
        x: AxisValue::new(0.5).unwrap(),
        y: AxisValue::new(0.0).unwrap(),
    };
    runtime
        .input(ProductHostInputBatch::new(vec![physical(
            old_binding,
            1,
            key_w(runtime_input::PhysicalEdge::Pressed),
        )]))
        .expect("admit W press");

    // A product's undeclared direct intent between a pointer delta and
    // the W release.
    let warnings = runtime.diagnostics.snapshot().warning_count;
    let previous_binding = runtime.binding();
    let refused = runtime
        .input(ProductHostInputBatch::new(vec![
            physical(old_binding, 2, pointer_delta()),
            RuntimeInputEvent::DirectIntent(RuntimeDirectIntentClaim::new(
                old_binding,
                3,
                standard_input_context(),
                "no.such.intent",
                RuntimeIntentValue::Digital { active: true },
            )),
            physical(old_binding, 4, key_w(runtime_input::PhysicalEdge::Released)),
        ]))
        .expect("a refused batch is answered with a fence");
    assert_eq!(runtime.diagnostics.snapshot().warning_count, warnings + 1);
    let (result, outputs) = refused.into_parts();
    assert!(!result.is_accepted());
    let encoded = serde_json::to_value(&result).expect("refused receipt serializes");
    assert_eq!(encoded["code"], "CSHARP_INPUT_UNKNOWN_INTENT");
    assert_eq!(encoded["disposition"], "resync-required");
    assert_eq!(encoded["count"], 3);
    assert_eq!(
        outputs
            .iter()
            .filter(|output| matches!(output, RuntimePublication::Binding { .. }))
            .count(),
        1
    );
    assert_ne!(runtime.binding(), previous_binding);

    // The page's in-flight batch at the old binding drops as stale.
    let stale = runtime
        .input(ProductHostInputBatch::new(vec![physical(
            old_binding,
            5,
            pointer_delta(),
        )]))
        .expect("old-binding input is a safe stale drop");
    let encoded = serde_json::to_value(stale.result()).expect("stale receipt serializes");
    assert_eq!(encoded["acceptedCount"], 0);
    assert_eq!(encoded["nextInputSequence"], "1");

    let fresh_binding = input_binding(&runtime.lifecycle);
    let fresh = runtime
        .input(ProductHostInputBatch::new(vec![physical(
            fresh_binding,
            1,
            pointer_delta(),
        )]))
        .expect("admit input at the fresh binding");
    assert!(fresh.result().is_accepted());

    // The product sees one clear and the fresh event: no W press
    // survives without a clear after it, and nothing from the refused
    // batch arrives.
    let kinds = runtime
        .pending_inputs
        .iter()
        .map(|event| (event.kind, event.clear_reason))
        .collect::<Vec<_>>();
    assert_eq!(kinds.len(), 2, "{kinds:?}");
    assert_eq!(kinds[0].0, NativeInputEventKind::Clear);
    assert_eq!(kinds[0].1, NativeInputClearReason::ControlRevisionChange);
    assert_eq!(kinds[1].0, NativeInputEventKind::PointerDelta);

    drop(runtime);
    fs::remove_dir_all(root).expect("remove refused-input fixture content");
}

#[test]
fn input_from_before_a_restart_drops_as_stale_without_a_fence() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = drop_fixture_runtime("pre-restart-input");
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .expect("start pre-restart fixture");
    let old_binding = input_binding(&runtime.lifecycle);
    runtime
        .lifecycle(ProductHostLifecycleOperation::Restart)
        .expect("restart pre-restart fixture");
    let fresh_binding = input_binding(&runtime.lifecycle);
    let key_w = |binding, sequence, edge| {
        RuntimeInputEvent::Physical(RuntimeInputIngress::new(
            binding,
            sequence,
            standard_input_context(),
            RuntimeInputFact::Key {
                code: runtime_input_model::KeyboardControl::KeyW,
                edge,
            },
        ))
    };
    runtime
        .input(ProductHostInputBatch::new(vec![key_w(
            fresh_binding,
            1,
            runtime_input::PhysicalEdge::Pressed,
        )]))
        .expect("admit W press in the new generation");
    let pending_before = runtime.pending_inputs.len();
    let warnings = runtime.diagnostics.snapshot().warning_count;
    let binding_before = runtime.binding();

    // A page that has not seen the restart releases W at the old generation.
    let stale = runtime
        .input(ProductHostInputBatch::new(vec![key_w(
            old_binding,
            2,
            runtime_input::PhysicalEdge::Released,
        )]))
        .expect("pre-restart input is a safe stale drop");
    let (result, outputs) = stale.into_parts();
    let encoded = serde_json::to_value(&result).expect("stale receipt serializes");
    assert_eq!(encoded["code"], "CSHARP_INPUT_STALE_DROPPED");
    assert_eq!(encoded["acceptedCount"], 0);
    assert_eq!(encoded["droppedCount"], 1);
    assert_eq!(encoded["nextInputSequence"], "2");
    assert!(outputs.is_empty(), "no fence is published");
    assert_eq!(runtime.binding(), binding_before);
    assert_eq!(runtime.diagnostics.snapshot().warning_count, warnings);
    assert_eq!(runtime.pending_inputs.len(), pending_before);
    let last = runtime.pending_inputs.last().expect("W press is pending");
    assert_eq!(last.kind, NativeInputEventKind::Key);
    assert_eq!(last.edge, NativeInputEdge::Pressed);

    // The lane still holds W: its release at the fresh binding is the
    // next sequence and reaches the product.
    runtime
        .input(ProductHostInputBatch::new(vec![key_w(
            fresh_binding,
            2,
            runtime_input::PhysicalEdge::Released,
        )]))
        .expect("admit W release in the new generation");
    assert_eq!(runtime.pending_inputs.len(), pending_before + 1);

    drop(runtime);
    fs::remove_dir_all(root).expect("remove pre-restart fixture content");
}
