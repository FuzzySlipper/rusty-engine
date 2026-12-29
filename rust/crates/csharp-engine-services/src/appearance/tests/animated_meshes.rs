use super::*;
use sha2::Digest;

/// A GLB of Gaussian splats (`docs/splat-characters.md`) opens as an
/// animated mesh and publishes its definition and instance as one does.
#[test]
fn a_splat_glb_opens_as_an_animated_mesh() {
    let floats = |values: &[f32]| {
        values
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>()
    };
    let mut bin = floats(&[0.0, 1.0, 0.0, 0.2, 1.1, 0.0]);
    bin.extend(floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]));
    bin.extend(floats(&[0.05; 6]));
    bin.extend([200, 100, 50, 255, 50, 100, 200, 255]);
    let view = |offset: usize, length: usize| serde_json::json!({"buffer": 0, "byteOffset": offset, "byteLength": length});
    let document = serde_json::json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "body", "mesh": 0}],
        "meshes": [{"primitives": [{"mode": 0, "attributes":
            {"POSITION": 0, "_ROTATION": 1, "_SCALE": 2, "_COLOR": 3}}]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3",
             "min": [0.0, 1.0, 0.0], "max": [0.2, 1.1, 0.0]},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"},
            {"bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3"},
            {"bufferView": 3, "componentType": 5121, "normalized": true, "count": 2, "type": "VEC4"},
        ],
        "bufferViews": [view(0, 24), view(24, 32), view(56, 24), view(80, 8)],
        "buffers": [{"byteLength": bin.len()}],
    });
    let mut json = serde_json::to_vec(&document).unwrap();
    json.resize(json.len().div_ceil(4) * 4, b' ');
    let mut glb = Vec::new();
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);
    let mut content = BTreeMap::new();
    content.insert("splats.glb".to_owned(), crate::ContentBytes::from(glb));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.begin_call();
    let path = b"splats.glb";
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            },
            deferred: false,
        })
        .expect("a splat GLB is admitted");
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .unwrap();
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    let ops: Vec<_> = bridge
        .call
        .outputs
        .iter()
        .filter_map(|output| match output {
            RuntimeAppearanceCallOutput::Frame(frame) => Some(&frame.ops),
            _ => None,
        })
        .flatten()
        .collect();
    let bounds = ops
        .iter()
        .find_map(|op| match op {
            RenderDiff::DefineAnimatedMesh { asset } => Some(asset.bounds),
            _ => None,
        })
        .expect("the splats are defined");
    // The Gaussians' centres to three standard deviations.
    assert!((bounds.min[0] + 0.15).abs() < 1e-4 && (bounds.max[1] - 1.25).abs() < 1e-4);
    assert!(ops
        .iter()
        .any(|op| matches!(op, RenderDiff::CreateAnimatedMeshInstance { .. })));
}

/// A clip pack that lacks two of the primary's leaf joints binds by joint
/// names with one warning naming them, and its clips leave those joints
/// at rest. A pack whose rig differs binds by rig with one warning.
#[test]
fn a_clip_pack_missing_leaf_joints_binds_with_one_warning_and_leaves_them_at_rest() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    // The pack is the character with its two toe joints renamed (same
    // length, so the GLB's chunk sizes hold): it lacks `LeftToes` and
    // `RightToes`, which its `run` clip turns in the character's own.
    let mut pack_glb = CHARACTER_GLB.to_vec();
    for (from, to) in [
        (&b"\"LeftToes\""[..], &b"\"LeftToeZ\""[..]),
        (&b"\"RightToes\""[..], &b"\"RightToeZ\""[..]),
    ] {
        let at = pack_glb
            .windows(from.len())
            .position(|window| window == from)
            .expect("the joint is named once");
        pack_glb[at..at + to.len()].copy_from_slice(to);
    }
    let mut content = BTreeMap::new();
    content.insert(
        "primary.glb".to_owned(),
        crate::ContentBytes::from(CHARACTER_GLB),
    );
    content.insert("pack.glb".to_owned(), crate::ContentBytes::from(pack_glb));
    let utf8 = |bytes: &'static [u8]| NativeUtf8Slice {
        bytes: bytes.as_ptr(),
        len: bytes.len(),
    };
    let open = |bridge: &mut RuntimeAppearanceBridge| {
        bridge.begin_call();
        let primary = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: utf8(b"primary.glb"),
                deferred: false,
            })
            .expect("the primary is admitted");
        let pack = bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: utf8(b"pack.glb"),
            })
            .expect("the pack is admitted");
        NativeAnimationClipPackAssociationRequest {
            primary_mesh: primary,
            clip_pack: pack,
            producer: utf8(b"fixture"),
            license: utf8(b"CC0-1.0"),
        }
    };
    let warnings = |sink: &RuntimeDiagnosticsSink| {
        sink.snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_ANIMATION_CLIP_PACK_RIG")
            .map(|event| event.message().to_owned())
            .collect::<Vec<_>>()
    };

    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content.clone());
    bridge.bind_diagnostics_sink(sink.clone());
    let associate = open(&mut bridge);
    for _ in 0..2 {
        bridge
            .associate_clip_pack(&associate, AnimationClipPackBinding::JointNames)
            .expect("the pack binds");
    }
    let published = warnings(&sink);
    assert_eq!(published.len(), 1, "{published:?}");
    assert!(published[0].contains("2 of") && published[0].contains("`LeftToes`, `RightToes`"));

    let primary = bridge.resource(associate.primary_mesh.value).unwrap();
    let pack = bridge.resource(associate.clip_pack.value).unwrap();
    let mesh = primary.animated_mesh().unwrap();
    assert_eq!(mesh.clip_packs.len(), 1);
    let model = ::animation_pose::PoseModel::decode(mesh, primary.bytes(), |identity| {
        (identity == pack.resource()).then_some(pack.bytes())
    })
    .expect("the primary poses with its pack");
    let world = Transform::default();
    let rest = model.rest(&world);
    let sampled = model
        .sample(
            &[::animation_pose::ClipSample {
                clip: "run",
                time: 0.5,
                normalized: true,
                weight: 1.0,
            }],
            &AnimatedMeshPose::default(),
            &world,
        )
        .unwrap();
    let joints = &mesh.rig.as_ref().unwrap().joints;
    let index = |id: &str| joints.iter().position(|joint| joint.id == id).unwrap();
    // A joint's transform in its parent's frame (to float noise through
    // the chain above it).
    let local = |pose: &[render_model::PosedJoint], id: &str| {
        let parent = joints[index(id)].parent.as_deref().unwrap();
        ::animation_pose::transform_matrix(&pose[index(parent)].model).inverse()
            * ::animation_pose::transform_matrix(&pose[index(id)].model)
    };
    for toe in ["LeftToes", "RightToes"] {
        assert!(
            local(&sampled, toe).abs_diff_eq(local(&rest, toe), 1e-4),
            "{toe} stays at rest"
        );
    }
    assert!(
        !local(&sampled, "LeftFoot").abs_diff_eq(local(&rest, "LeftFoot"), 1e-2),
        "the pack's run turns the foot"
    );

    // By rig, the renamed joints make the signatures differ: it binds,
    // with one warning.
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.bind_diagnostics_sink(sink.clone());
    let associate = open(&mut bridge);
    bridge
        .associate_animation_clip_pack(&associate)
        .expect("the pack binds by rig");
    assert_eq!(warnings(&sink).len(), 1);
}

/// A clip pack on a skeleton of other bone lengths binds to a splat
/// figure by joint names, and its clips can be fitted until an appearance
/// holds the figure; the splat multiplier is validated and published.
#[test]
fn a_clip_pack_binds_by_joint_names_and_fits_a_clip() {
    const FIGURE: &[u8] =
        include_bytes!("../../../../../../fixtures/render/assets/splats/skinned-arm.glb");
    const PACK: &[u8] =
        include_bytes!("../../../../../../fixtures/render/assets/splats/arm-pack.glb");
    let mut content = BTreeMap::new();
    content.insert("figure.glb".to_owned(), crate::ContentBytes::from(FIGURE));
    content.insert("pack.glb".to_owned(), crate::ContentBytes::from(PACK));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    let utf8 = |bytes: &'static [u8]| NativeUtf8Slice {
        bytes: bytes.as_ptr(),
        len: bytes.len(),
    };
    bridge.begin_call();
    let figure = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: utf8(b"figure.glb"),
            deferred: false,
        })
        .expect("the figure is admitted");
    let pack = bridge
        .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
            path: utf8(b"pack.glb"),
        })
        .expect("the pack is admitted");
    let associate = NativeAnimationClipPackAssociationRequest {
        primary_mesh: figure,
        clip_pack: pack,
        producer: utf8(b"fixture"),
        license: utf8(b"CC0-1.0"),
    };
    bridge
        .associate_clip_pack(&associate, AnimationClipPackBinding::JointNames)
        .expect("the pack names every joint of the figure");
    let fit = |clip: &'static [u8], scale_y: f32| NativeAnimationClipTranslationFitRequest {
        primary_mesh: figure,
        clip_pack: pack,
        clip: utf8(clip),
        joint: utf8(b"root"),
        scale: NativeVec3 {
            x: 1.0,
            y: scale_y,
            z: 1.0,
        },
        offset: NativeVec3 {
            x: 0.0,
            y: 0.25,
            z: 0.0,
        },
    };
    let unknown = bridge
        .fit_animation_clip_translation(&fit(b"walk", 0.5))
        .expect_err("the pack has no clip `walk`");
    assert_eq!(unknown.code(), "CSHARP_ANIMATION_CLIP_FIT");
    bridge
        .fit_animation_clip_translation(&fit(b"raise", 0.25))
        .unwrap();
    // A later fit of the same clip and joint replaces the first.
    bridge
        .fit_animation_clip_translation(&fit(b"raise", 0.5))
        .unwrap();
    let carried = bridge
        .resource(figure.value)
        .unwrap()
        .animated_mesh()
        .unwrap()
        .clip_packs
        .clone();
    assert_eq!(carried.len(), 1);
    assert_eq!(carried[0].binding, AnimationClipPackBinding::JointNames);
    assert_eq!(
        carried[0].translation_fits,
        vec![AnimationClipTranslationFit {
            clip: "raise".to_owned(),
            joint: "root".to_owned(),
            scale: [1.0, 0.5, 1.0],
            offset: [0.0, 0.25, 0.0],
        }]
    );
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource: figure })
        .unwrap();
    let closed = bridge
        .fit_animation_clip_translation(&fit(b"raise", 0.5))
        .expect_err("an appearance holds the figure");
    assert_eq!(
        closed.code(),
        "CSHARP_ANIMATION_CLIP_PACK_ASSOCIATION_CLOSED"
    );
    let palette = [NativeColor {
        r: 0.25,
        g: 0.5,
        b: 0.75,
        a: 1.0,
    }];
    let splat = |multiplier: f32| NativeSplatAppearanceRequest {
        appearance,
        multiplier: NativeVec3 {
            x: multiplier,
            y: multiplier,
            z: multiplier,
        },
        pixel_grid: 5,
        pixel_coverage: 0.5,
        palette: palette.as_ptr(),
        palette_len: palette.len(),
        pose_rate: 8.0,
        lighting: NativeSplatLighting::Lit,
        light_floor: 0.25,
        shadow_caster: NativeSplatShadowCaster::Ellipsoids,
        fade_near: 0.0,
        fade_far: 0.0,
        surface_bias: 0.0,
        close_near: 0.0,
        close_far: 0.0,
        close_bias: 0.0,
        material: false,
        diffuse_wrap: 0.0,
        transparency: 0.5,
    };
    // A value that is not finite, a grid past 16 pixels and a palette
    // past 256 colours are refused; the rest draws as given, with one
    // warning.
    let many = vec![palette[0]; 257];
    for refused in [
        splat(f32::NAN),
        NativeSplatAppearanceRequest {
            pose_rate: f32::INFINITY,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            close_bias: f32::NAN,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            pixel_grid: 17,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            palette: many.as_ptr(),
            palette_len: many.len(),
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            transparency: f32::NAN,
            ..splat(1.0)
        },
    ] {
        assert_eq!(
            bridge.set_splat_appearance(&refused).unwrap_err().code(),
            "CSHARP_SPLAT_APPEARANCE"
        );
    }
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    for drawn in [
        splat(-1.0),
        NativeSplatAppearanceRequest {
            pixel_grid: 0,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            pixel_coverage: 0.0,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            pose_rate: -1.0,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            light_floor: 1.5,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            fade_near: 10.0,
            fade_far: 8.0,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            surface_bias: 0.6,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            close_near: 1.2,
            close_far: 1.0,
            ..splat(1.0)
        },
        NativeSplatAppearanceRequest {
            transparency: 1.5,
            ..splat(1.0)
        },
    ] {
        bridge.set_splat_appearance(&drawn).unwrap();
    }
    let codes: Vec<String> = sink
        .snapshot()
        .events
        .iter()
        .map(|event| event.code().to_owned())
        .collect();
    assert_eq!(codes, ["CSHARP_SPLAT_APPEARANCE"], "one warning");
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    bridge.warn_missing_references();
    bridge.begin_call();
    bridge.set_splat_appearance(&splat(0.5)).unwrap();
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    assert!(bridge.call.outputs.iter().any(|output| matches!(
        output,
        RuntimeAppearanceCallOutput::Frame(frame) if frame.ops.iter().any(|op| matches!(
            op,
            RenderDiff::SetSplatAppearance { appearance, .. } if appearance.multiplier == [0.5; 3]
                && appearance.pixel_grid == 5
                && appearance.palette == [[0.25, 0.5, 0.75]]
                && appearance.pose_rate == 8.0
                && appearance.lighting == render_model::SplatLighting::Lit
                && appearance.light_floor == 0.25
                && appearance.shadow_caster == render_model::SplatShadowCaster::Ellipsoids
                && appearance.transparency == 0.5
        ))
    )));
}

#[test]
fn animated_resource_release_removes_baseline_and_reopen_redefines_before_instance() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut content = BTreeMap::new();
    content.insert(
        "character.glb".to_owned(),
        crate::ContentBytes::from(CHARACTER_GLB),
    );
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    let mut world = render_presentation::PresentationWorld::default();
    for _ in 0..2 {
        bridge.begin_call();
        let path = b"character.glb";
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                deferred: false,
            })
            .unwrap();
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .unwrap();
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        bridge.settle_call();
        let ops: Vec<_> = bridge
            .call
            .outputs
            .iter()
            .filter_map(|output| match output {
                RuntimeAppearanceCallOutput::Frame(frame) => Some(&frame.ops),
                _ => None,
            })
            .flatten()
            .collect();
        let definition = ops
            .iter()
            .position(|op| matches!(op, RenderDiff::DefineAnimatedMesh { .. }))
            .unwrap();
        let instance = ops
            .iter()
            .position(|op| matches!(op, RenderDiff::CreateAnimatedMeshInstance { .. }))
            .unwrap();
        assert!(
            definition < instance,
            "reopening restores the logical definition before its first use"
        );
        for output in &bridge.call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        bridge.warn_missing_references();
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
        bridge.destroy_appearance(appearance).unwrap();
        bridge.destroy_resource(resource).unwrap();
        bridge.settle_call();
        assert!(bridge.call.outputs.iter().any(|output| matches!(output, RuntimeAppearanceCallOutput::Frame(frame) if frame.ops.iter().any(|op| matches!(op, RenderDiff::ReleaseAnimatedMesh { .. })))));
        for output in &bridge.call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        assert!(
            !world.snapshot().frame.ops.iter().any(|op| matches!(
                op,
                RenderDiff::DefineAnimatedMesh { .. }
                    | RenderDiff::CreateAnimatedMeshInstance { .. }
            )),
            "fresh unloaded baseline cannot require the retired GLB body"
        );
        assert!(bridge.call.state.render_resources.is_empty());
        bridge.warn_missing_references();
    }
}

#[test]
fn animated_filename_spelling_is_admitted_through_csharp_service() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let expected_asset = format!("mesh-animation/{:x}", sha2::Sha256::digest(CHARACTER_GLB));
    for relative_path in [
        "actors/UAL1_Standard.glb",
        "actors/UAL1 Standard.glb",
        "actors/ual1-standard.glb",
    ] {
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            relative_path.to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge = RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            content_resources,
        );

        bridge.begin_call();
        bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: relative_path.as_ptr(),
                    len: relative_path.len(),
                },
                deferred: false,
            })
            .expect("filename spelling is not an identity requirement");

        let resource = bridge
            .call
            .state
            .render_resources
            .first()
            .expect("one admitted animated resource");
        assert_eq!(resource.path(), format!("content/{relative_path}"));
        assert_eq!(
            resource.animated_mesh().expect("animated descriptor").asset,
            expected_asset
        );
    }
}

#[test]
fn live_animated_admission_releases_resources_and_recovers_after_bad_source() {
    const CHARACTER: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::new());
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.bind_content(&content);
    bridge.begin_call();
    let admit = |content: &mut crate::content::RuntimeContentBridge, bytes: &[u8]| {
        let mut handle = NativeContentReferenceHandle::default();
        let request = NativeContentAdmissionRequest {
            path: NativeUtf8Slice {
                bytes: b"live.glb".as_ptr(),
                len: 8,
            },
            bytes: NativeByteSlice {
                bytes: bytes.as_ptr(),
                len: bytes.len(),
            },
            dependencies: std::ptr::null(),
            dependencies_len: 0,
        };
        assert_eq!(
            unsafe {
                crate::content::admit_reference(
                    (content as *mut crate::content::RuntimeContentBridge).cast(),
                    &request,
                    &mut handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        handle
    };
    let reference = admit(&mut content, CHARACTER);
    let resource = bridge
        .admit_animated_mesh(content.retained_content(reference).unwrap(), false)
        .unwrap();
    assert!(bridge.imports.cached("live.glb").is_none());
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .unwrap();
    let bad = admit(&mut content, b"not a GLB");
    let mut result = NativeRenderResourceHandle::default();
    let mut receipt = std::mem::MaybeUninit::<NativeOperationErrorReceipt>::uninit();
    let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
    assert_eq!(
        unsafe {
            open_animated_mesh_from_content(
                context,
                &NativeAnimationContentRequest {
                    content: bad,
                    deferred: false,
                },
                &mut result,
                receipt.as_mut_ptr(),
            )
        },
        0
    );
    let receipt = unsafe { receipt.assume_init() };
    assert_eq!(receipt.diagnostics_len, 1);
    assert!(bridge.resource(resource.value).is_ok());
    let external = external_image_glb(CHARACTER, "texture.png");
    let external_reference = admit(&mut content, &external);
    let mut external_content = content.retained_content(external_reference).unwrap();
    // The missing companion does not resolve from the previous model:
    // the image stays a URI, which draws the renderer's fallback.
    let fallback = bridge
        .admit_animated_mesh(external_content.clone(), false)
        .unwrap();
    assert_eq!(
        asset_import::ParsedGlb::parse(bridge.resource(fallback.value).unwrap().bytes())
            .unwrap()
            .relative_resource_uris(asset_import::ResourceUris::AsWritten)
            .unwrap(),
        ["texture.png"]
    );
    bridge.destroy_resource(fallback).unwrap();
    external_content.files = crate::content::ContentFiles::supplied(BTreeMap::from([(
        "texture.png".into(),
        crate::ContentBytes::from(RGBA_PNG),
    )]));
    let external_resource = bridge.admit_animated_mesh(external_content, false).unwrap();
    assert!(asset_import::ParsedGlb::parse(
        bridge.resource(external_resource.value).unwrap().bytes()
    )
    .unwrap()
    .relative_resource_uris(asset_import::ResourceUris::AsWritten)
    .unwrap()
    .is_empty());
    assert!(bridge.imports.cached("live.glb").is_none());
    bridge.destroy_resource(external_resource).unwrap();
    bridge.destroy_appearance(appearance).unwrap();
    bridge.destroy_resource(resource).unwrap();
    assert!(bridge.resource(resource.value).is_err());
    bridge.end_call();
}

#[test]
fn animated_external_image_closure_missing_image_draws_its_fallback_and_warns() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let external = external_image_glb(CHARACTER_GLB, "Textures/character.png");
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "actors/character.glb".to_owned(),
        crate::ContentBytes::from(external.as_slice()),
    );
    // Looked up as written, so the other case is not the same file.
    content_resources.insert(
        "actors/textures/character.png".to_owned(),
        crate::ContentBytes::from(RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    let resource_path = b"actors/character.glb";

    bridge.begin_call();
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: resource_path.as_ptr(),
                len: resource_path.len(),
            },
            deferred: false,
        })
        .expect("a missing image is admitted");
    // The image stays a URI, which the renderer decodes to its fallback.
    assert_eq!(
        asset_import::ParsedGlb::parse(bridge.resource(resource.value).unwrap().bytes())
            .unwrap()
            .relative_resource_uris(asset_import::ResourceUris::AsWritten)
            .unwrap(),
        ["Textures/character.png"]
    );
    let warnings: Vec<_> = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_ANIMATION_GLB_MISSING_IMAGE")
        .map(|event| event.message().to_owned())
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("actors/Textures/character.png"));
}

#[test]
fn animated_mesh_material_bindings_retain_selected_material_handles() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "character.glb".to_owned(),
        crate::ContentBytes::from(CHARACTER_GLB),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let path = b"character.glb";

    bridge.begin_call();
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            },
            deferred: false,
        })
        .expect("admitted animated GLB");
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .expect("animated appearance");
    let material = bridge
        .create_material(NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: NativeColor {
                r: 0.8,
                g: 0.2,
                b: 0.1,
                a: 1.0,
            },
            texture: NativeRenderResourceReference { value: 0 },
            roughness: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            texture_tint: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            emission_map: Default::default(),
            occlusion_map: Default::default(),
            orm_map: Default::default(),
            occlusion_strength: 0.0,
            unlit: false,
            flat_shading: false,
            keep_dry: false,
            sinks_under_snow: false,
            billboard: Default::default(),
            wind_bend: 0.0,
            wind_flutter: 0.0,
            wind_bow: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
            foliage: Default::default(),
            refraction: 0.0,
            shadow_transmission: Default::default(),
        })
        .expect("material");
    let bindings = [NativeMeshMaterialBinding {
        material_slot: 0,
        material,
    }];
    unsafe {
        bridge
            .update_animated_mesh_materials(&NativeAnimatedMeshMaterialUpdateRequest {
                appearance,
                bindings: bindings.as_ptr(),
                bindings_len: bindings.len(),
            })
            .expect("animated material binding");
    }
    let invalid_bindings = [NativeMeshMaterialBinding {
        material_slot: 1,
        material,
    }];
    assert_eq!(
        unsafe {
            bridge.update_animated_mesh_materials(&NativeAnimatedMeshMaterialUpdateRequest {
                appearance,
                bindings: invalid_bindings.as_ptr(),
                bindings_len: invalid_bindings.len(),
            })
        }
        .expect_err("unbound embedded material slot is rejected")
        .code(),
        "CSHARP_ANIMATED_MESH_SLOT"
    );
    assert!(
        bridge
            .call
            .state
            .material_appearances
            .contains_key(&material.value),
        "the bound material is counted"
    );

    unsafe {
        bridge
            .update_animated_mesh_materials(&NativeAnimatedMeshMaterialUpdateRequest {
                appearance,
                bindings: std::ptr::null(),
                bindings_len: 0,
            })
            .expect("clear animated material bindings");
    }
    bridge
        .destroy_material(material)
        .expect("cleared material is releasable");

    let factor = |material_slot, base: f32| NativeMeshMaterialFactors {
        material_slot,
        override_base_color: true,
        base_color: NativeColor {
            r: base,
            g: 0.25,
            b: 0.0,
            a: 1.0,
        },
        override_emission: false,
        emissive_factor: NativeVec3::default(),
        emissive_strength: 0.0,
        override_texture_tint: false,
        texture_tint: Default::default(),
    };
    let update = |bridge: &mut RuntimeAppearanceBridge, factors: &[NativeMeshMaterialFactors]| unsafe {
        bridge.update_animated_mesh_material_factors(&NativeAnimatedMeshMaterialFactorsRequest {
            appearance,
            factors: factors.as_ptr(),
            factors_len: factors.len(),
        })
    };
    // A repeated slot takes its last factors.
    update(&mut bridge, &[factor(0, 0.5), factor(0, 0.75)]).expect("slot 0 factors");
    let identity = bridge.call.state.appearances[&appearance.value].clone();
    let parameters = match bridge.call.state.projector.appearance(&identity) {
        Some(Appearance::AnimatedMesh {
            material_parameters,
            ..
        }) => material_parameters.clone(),
        _ => panic!("animated appearance"),
    };
    assert_eq!(parameters[&0].base_color, Some([0.75, 0.25, 0.0, 1.0]));
    assert_eq!(
        parameters[&0].emission, None,
        "the GLB's own emission stays"
    );
    for (factors, code) in [
        (vec![factor(1, 0.5)], "CSHARP_ANIMATED_MESH_SLOT"),
        (vec![factor(0, f32::NAN)], "CSHARP_ANIMATED_MESH_FACTORS"),
    ] {
        assert_eq!(
            update(&mut bridge, &factors).expect_err("refused").code(),
            code
        );
    }
    update(&mut bridge, &[]).expect("clear factors");
}

#[test]
fn admitted_clip_pack_is_retained_separately_and_augments_effective_graph_clips() {
    use sha2::{Digest, Sha256};

    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "primary.glb".to_owned(),
        crate::ContentBytes::from(CHARACTER_GLB),
    );
    content_resources.insert(
        "pack.glb".to_owned(),
        crate::ContentBytes::from(CHARACTER_GLB),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let primary_path = b"primary.glb";
    let pack_path = b"pack.glb";
    let hash = format!("sha256:{:x}", Sha256::digest(CHARACTER_GLB));
    let producer = b"test-import";
    let license = b"CC0-1.0";

    bridge.begin_call();
    let primary = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: NativeUtf8Slice {
                bytes: primary_path.as_ptr(),
                len: primary_path.len(),
            },
            deferred: false,
        })
        .expect("primary animated mesh admission");
    let pack = bridge
        .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
            path: NativeUtf8Slice {
                bytes: pack_path.as_ptr(),
                len: pack_path.len(),
            },
        })
        .expect("clip-pack admission");
    assert_ne!(
        primary.value, pack.value,
        "same bytes retain distinct roles"
    );
    let associate = NativeAnimationClipPackAssociationRequest {
        primary_mesh: primary,
        clip_pack: pack,
        producer: NativeUtf8Slice {
            bytes: producer.as_ptr(),
            len: producer.len(),
        },
        license: NativeUtf8Slice {
            bytes: license.as_ptr(),
            len: license.len(),
        },
    };
    // A pack whose clip ids the primary already plays binds, with one
    // warning naming them; its clips play in their place.
    {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        let content = ["primary.glb", "pack.glb"]
            .map(|path| (path.to_owned(), crate::ContentBytes::from(CHARACTER_GLB)))
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut colliding =
            RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
        colliding.bind_diagnostics_sink(sink.clone());
        colliding.begin_call();
        let primary = colliding
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: primary_path.as_ptr(),
                    len: primary_path.len(),
                },
                deferred: false,
            })
            .unwrap();
        let pack = colliding
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: NativeUtf8Slice {
                    bytes: pack_path.as_ptr(),
                    len: pack_path.len(),
                },
            })
            .unwrap();
        for _ in 0..2 {
            colliding
                .associate_animation_clip_pack(&NativeAnimationClipPackAssociationRequest {
                    primary_mesh: primary,
                    clip_pack: pack,
                    ..associate
                })
                .expect("a pack sharing clip ids binds");
        }
        let warnings = sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_ANIMATION_CLIP_PACK_CLIP_ID")
            .map(|event| event.message().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].ends_with("`idle`, `run`, `jump`"),
            "{warnings:?}"
        );
    }

    // The repository has no second compatible animated GLB fixture with
    // different clips: the pack's clips are renamed in memory so its
    // clips add to the primary's.
    bridge
        .call
        .state
        .render_resources
        .animated_mesh_mut(pack.value)
        .expect("clip-pack descriptor")
        .clips
        .iter_mut()
        .enumerate()
        .for_each(|(index, clip)| clip.id = format!("pack-clip-{index}"));
    bridge
        .associate_animation_clip_pack(&associate)
        .expect("typed compatible in-memory clip-pack association");
    let primary_mesh = bridge
        .resource(primary.value)
        .expect("primary resource")
        .animated_mesh()
        .expect("primary descriptor");
    assert_eq!(primary_mesh.clip_packs.len(), 1);
    assert_eq!(
        primary_mesh.clip_packs[0].asset,
        format!("animation-clip-pack/{}", render_model::content_name(&hash))
    );
    assert_eq!(primary_mesh.clip_packs[0].provenance.source_identity, hash);
    assert_eq!(
        primary_mesh.clip_packs[0].provenance.target_identity,
        primary_mesh.identity.clone().expect("primary identity")
    );
    let expected_effective_clip_count =
        primary_mesh.clips.len() + primary_mesh.clip_packs[0].clips.len();
    assert_eq!(
        mesh_clip_ids(primary_mesh).count(),
        expected_effective_clip_count,
    );
    let graph_id = b"clip-pack-graph";
    let state_id = b"wave";
    let clip_id = b"pack-clip-0";
    let graph = bridge
        .create_animation_graph(&NativeAnimationGraphCreateRequest {
            resource: primary,
            graph_id: NativeUtf8Slice {
                bytes: graph_id.as_ptr(),
                len: graph_id.len(),
            },
            version: 1,
            initial_state_id: NativeUtf8Slice {
                bytes: state_id.as_ptr(),
                len: state_id.len(),
            },
        })
        .expect("graph retains the assembled primary mesh");
    bridge
        .define_animation_state(&NativeAnimationStateDefinitionRequest {
            graph,
            state_id: NativeUtf8Slice {
                bytes: state_id.as_ptr(),
                len: state_id.len(),
            },
            motion_kind: NativeAnimationMotionKind::Clip,
            clip_a: NativeUtf8Slice {
                bytes: clip_id.as_ptr(),
                len: clip_id.len(),
            },
            clip_b: NativeUtf8Slice::default(),
            parameter_id: NativeUtf8Slice::default(),
            minimum_milli: 0,
            maximum_milli: 0,
            speed_milli: 1000,
        })
        .expect("graph state can name an effective clip-pack clip");
    let appearance = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource: primary })
        .expect("primary animated appearance");
    let instance = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance,
            object_id: 17,
        })
        .expect("animation instance");
    bridge
        .create_animation_controller(NativeAnimationControllerCreateRequest {
            graph,
            instance,
            tick_duration_millis: 16,
        })
        .expect("controller validates the effective clip list");
    let readout = bridge.read_animation().expect("animation readout");
    assert_eq!(readout.admitted_meshes, 1);
    assert_eq!(readout.admitted_clip_packs, 1);
    assert_eq!(readout.retained_clip_pack_associations, 1);
}

/// One clip pack serves two primary meshes on its rig, each posed by its
/// own controller, and the world's snapshot carries both poses.
#[test]
fn one_clip_pack_poses_two_meshes_and_a_snapshot_keeps_both() {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    // Copies of one rigged GLB, some of its text written over: a second
    // primary, and a pack with clips of its own names.
    let variant = |changes: &[(&str, &str)]| -> Arc<[u8]> {
        let mut bytes = CHARACTER_GLB.to_vec();
        for (from, to) in changes {
            assert_eq!(from.len(), to.len());
            let at = bytes
                .windows(from.len())
                .position(|window| window == from.as_bytes())
                .expect("the fixture has the text");
            bytes[at..at + from.len()].copy_from_slice(to.as_bytes());
        }
        Arc::from(bytes)
    };
    let mut content_resources = BTreeMap::new();
    content_resources.insert("a.glb".to_owned(), crate::ContentBytes::from(CHARACTER_GLB));
    content_resources.insert(
        "b.glb".to_owned(),
        crate::ContentBytes::from(variant(&[("FBX2glTF", "FBX2GLTF")])),
    );
    content_resources.insert(
        "pack.glb".to_owned(),
        crate::ContentBytes::from(variant(&[
            ("\"idle\"", "\"rest\""),
            ("\"run\"", "\"jog\""),
            ("\"jump\"", "\"leap\""),
        ])),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let slice = |bytes: &[u8]| NativeUtf8Slice {
        bytes: bytes.as_ptr(),
        len: bytes.len(),
    };
    let none = NativeUtf8Slice {
        bytes: std::ptr::null(),
        len: 0,
    };

    bridge.begin_call();
    let pack = bridge
        .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
            path: slice(b"pack.glb"),
        })
        .expect("clip pack");
    let clip = b"jog";
    let mut characters = Vec::new();
    for (path, object_id) in [(&b"a.glb"[..], 7), (&b"b.glb"[..], 8)] {
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: slice(path),
                deferred: false,
            })
            .expect("primary");
        bridge
            .associate_animation_clip_pack(&NativeAnimationClipPackAssociationRequest {
                primary_mesh: resource,
                clip_pack: pack,
                producer: slice(b"test"),
                license: slice(b"CC0-1.0"),
            })
            .expect("the one pack associates with each primary");
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("appearance");
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id,
            })
            .expect("instance");
        let graph = bridge
            .create_animation_graph(&NativeAnimationGraphCreateRequest {
                resource,
                graph_id: slice(path),
                version: 1,
                initial_state_id: slice(b"move"),
            })
            .expect("graph");
        bridge
            .define_animation_state(&NativeAnimationStateDefinitionRequest {
                graph,
                state_id: slice(b"move"),
                motion_kind: NativeAnimationMotionKind::Clip,
                clip_a: slice(clip),
                clip_b: none,
                parameter_id: none,
                minimum_milli: 0,
                maximum_milli: 0,
                speed_milli: 1000,
            })
            .expect("a state on the pack's clip");
        let controller = bridge
            .create_animation_controller(NativeAnimationControllerCreateRequest {
                graph,
                instance,
                tick_duration_millis: 16,
            })
            .expect("controller");
        characters.push((
            NativeAppearanceFact {
                object_id,
                ..appearance_fact(appearance)
            },
            controller,
        ));
    }
    let facts = characters.iter().map(|(fact, _)| *fact).collect::<Vec<_>>();
    unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.expect("both placed");
    // Each controller plays its own length.
    for (ticks, (_, controller)) in [3, 6].into_iter().zip(&characters) {
        for tick in 1..=ticks {
            bridge
                .tick_animation(NativeAnimationTickRequest {
                    controller: *controller,
                    tick,
                })
                .expect("tick");
        }
    }
    let targets = [7, 8].map(|object| {
        bridge
            .call
            .state
            .projector
            .object_handle(object)
            .expect("target")
    });
    let mut world = render_presentation::PresentationWorld::default();
    animation_pose::end_call_posed(&mut bridge, &mut world, 0.0);

    let snapshot = world.snapshot().frame;
    let poses = targets.map(|target| {
        snapshot
            .ops
            .iter()
            .find_map(|op| match op {
                RenderDiff::SetEvaluatedPose { handle, pose } if *handle == target => {
                    Some(pose.nodes.clone())
                }
                _ => None,
            })
            .expect("the snapshot carries its pose")
    });
    assert_ne!(poses[0], poses[1], "each controller keeps its own time");
    for (target, object) in targets.into_iter().zip([7, 8]) {
        let reading = bridge.call.state.poses.joints(target).expect("posed");
        assert_ne!(
            reading.latest.joints, reading.rest,
            "the pack's clip poses object {object}"
        );
    }
}
