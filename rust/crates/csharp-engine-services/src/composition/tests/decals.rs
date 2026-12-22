use super::*;

/// Decals in one view each name their own atlas: each publishes the
/// texture ids it samples, defined with their resources. A texture
/// released under a decal goes with a warning, and the decal is
/// republished without it, its fade kept (#11971).
#[test]
fn decals_name_their_own_atlases_and_a_released_one_republishes_them_without_it() {
    let mut scene = ViewTextureScene::new(3);
    scene.services.begin_call(binding());
    let scorch = scene.open("decal-0.png");
    let sigil = scene.open("decal-1.png");
    let camera = scene.open("decal-2.png");
    let api = scene.services.api();
    // The camera's atlas is another image, which a decal whose own
    // image goes must not take up.
    assert_eq!(
        unsafe {
            (api.camera_view.set_decal_atlas)(
                api.camera_view.context,
                &NativeDecalAtlasRequest {
                    color: view_texture_reference(camera),
                    normals: NativeRenderResourceReference::default(),
                    emission: view_texture_reference(camera),
                },
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    for (id, texture, life) in [(1, scorch, 5.0), (2, sigil, 0.0)] {
        let request = NativeDecalRequest {
            atlas: NativeDecalAtlasRequest {
                color: view_texture_reference(texture),
                normals: NativeRenderResourceReference::default(),
                emission: view_texture_reference(texture),
            },
            ..decal_request(id, life, 1.0)
        };
        assert_eq!(
            unsafe {
                (api.camera_view.set_decal)(api.camera_view.context, &request, std::ptr::null_mut())
            },
            ABI_OK
        );
    }
    scene.finish();
    let defined = scene.defined_textures();
    assert_eq!(
        defined.len(),
        3,
        "each decal's own texture and the camera's"
    );
    let atlases: Vec<_> = scene
        .published
        .iter()
        .filter_map(|op| match op {
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetDecal {
                id,
                decal,
            }) => Some((*id, decal.atlas.clone().expect("its own atlas"))),
            _ => None,
        })
        .collect();
    assert_eq!(atlases.len(), 2);
    assert_ne!(atlases[0].1.color, atlases[1].1.color);
    assert_eq!(atlases[0].1.emission, atlases[0].1.color);
    assert!(atlases
        .iter()
        .all(|(_, atlas)| defined.contains(atlas.color.as_ref().expect("a colour"))));
    let faded = |published: &[render_model::RenderDiff]| {
        published.iter().find_map(|op| match op {
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetDecal {
                id: 1,
                decal,
            }) => Some(decal.clone()),
            _ => None,
        })
    };
    let first = faded(&scene.published).expect("decal 1");
    assert!(first.fade_end > 0.0);

    scene.published.clear();
    scene.services.begin_call(binding());
    release(&mut scene.services, scorch);
    scene.finish();
    let warnings = scene
        .sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
        .count();
    assert_eq!(warnings, 1);
    let again = faded(&scene.published).expect("decal 1 republished");
    assert_eq!(
        again.atlas,
        Some(render_model::DecalAtlasDescriptor {
            color: None,
            normals: None,
            emission: None,
        }),
        "its own atlas, without the texture that went, not the camera's"
    );
    assert_eq!(
        (again.fade_start, again.fade_end),
        (first.fade_start, first.fade_end)
    );
    assert!(scene
        .published
        .contains(&render_model::RenderDiff::ReleaseTexture {
            id: atlases[0].1.color.clone().expect("a colour")
        }));
    let defined = scene.defined_textures();
    assert_eq!(defined.len(), 2, "the sigil's and the camera's");
    assert!(defined.contains(atlases[1].1.color.as_ref().expect("a colour")));

    // Shutdown retires each user of a texture first, a decal's own atlas
    // among them, so the product's disposal warns of nothing and restages
    // nothing.
    scene.published.clear();
    scene.services.begin_shutdown_call(binding());
    release(&mut scene.services, sigil);
    release(&mut scene.services, camera);
    scene.finish();
    let warnings = scene
        .sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
        .count();
    assert_eq!(warnings, 1, "only the release before shutdown");
    assert!(faded(&scene.published).is_none());
    assert!(!scene.published.iter().any(|op| matches!(
        op,
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetDecal { .. })
    )));
    assert!(scene.defined_textures().is_empty());
}

fn decal_request(id: u64, life_seconds: f32, fade_seconds: f32) -> NativeDecalRequest {
    NativeDecalRequest {
        id,
        center: NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 2.0,
        },
        rotation: NativeQuat::default(),
        size: NativeVec3 {
            x: 0.5,
            y: 0.4,
            z: 0.5,
        },
        region: NativeVec4::default(),
        color: NativeColor {
            r: 0.2,
            g: 0.1,
            b: 0.1,
            a: 0.8,
        },
        roughness: 0.0,
        normal_strength: 0.0,
        emission: NativeVec3::default(),
        angle_falloff: true,
        on_vegetation: false,
        on_animated_meshes: false,
        life_seconds,
        fade_seconds,
        atlas: NativeDecalAtlasRequest::default(),
    }
}

/// Decals publish as retained scene state: a decal with a life fades
/// from the presentation time its call publishes at and is removed once
/// faded; replacing one changes its emission; removing, the readout,
/// the atlas and the refusals.
#[test]
fn decals_publish_fade_on_the_presentation_timeline_and_go_when_faded() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::from([(
            "atlas.png".to_owned(),
            crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
        )]),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    let update = |services: &mut EngineServiceSet, step: u64, steps: u32| {
        services.begin_update_call(
            binding(),
            NativeProductUpdateFacts {
                lifecycle_state: NativeProductLifecycleState::Running,
                generation: 1,
                control_revision: 1,
                observed_host_time_nanoseconds: 0,
                simulation_step: step,
                fixed_step_hz: 10,
                admitted_step_count: steps,
                dropped_step_count: 0,
                fixed_delta_seconds: 0.1,
                gameplay_time_selected: true,
                gameplay_rate: 1.0,
                gameplay_advance_remaining_steps: 0,
                host_elapsed_seconds: 0.1,
            },
        );
    };
    let calls = |api: &NativeEngineApi| {
        let api = *api;
        (
            move |request: NativeDecalRequest, refusal| unsafe {
                (api.camera_view.set_decal)(api.camera_view.context, &request, refusal)
            },
            move || unsafe {
                let mut readout = NativeDecalReadout::default();
                assert_eq!(
                    (api.camera_view.read_decals)(
                        api.camera_view.context,
                        &mut readout,
                        std::ptr::null_mut()
                    ),
                    ABI_OK
                );
                readout
            },
        )
    };
    // Ten steps (one second) of presentation time first.
    update(&mut services, 0, 10);
    services.finish_call().expect("a second");
    update(&mut services, 10, 1);
    let api = services.api();
    let (set, read) = calls(&api);
    let mut atlas_info = NativeRenderResourceInfo::default();
    assert_eq!(
        unsafe {
            (api.graphics.open_resource)(
                api.graphics.context,
                &crate::appearance::tests::resource_request("atlas.png"),
                &mut atlas_info,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let atlas = NativeDecalAtlasRequest {
        color: NativeRenderResourceReference {
            value: atlas_info.handle.value,
        },
        normals: NativeRenderResourceReference::default(),
        emission: NativeRenderResourceReference {
            value: atlas_info.handle.value,
        },
    };
    assert_eq!(
        unsafe {
            (api.camera_view.set_decal_atlas)(api.camera_view.context, &atlas, std::ptr::null_mut())
        },
        ABI_OK
    );
    assert_eq!(
        set(decal_request(1, 0.0, 0.0), std::ptr::null_mut()),
        ABI_OK
    );
    let glowing = NativeVec3 {
        x: 4.0,
        y: 1.5,
        z: 0.2,
    };
    assert_eq!(
        set(
            NativeDecalRequest {
                emission: glowing,
                ..decal_request(2, 0.5, 0.25)
            },
            std::ptr::null_mut()
        ),
        ABI_OK
    );
    assert_eq!(read().emissive, 1);
    // Placing decal 2 again cools it; placing it glowing again restores it.
    assert_eq!(
        set(decal_request(2, 0.5, 0.25), std::ptr::null_mut()),
        ABI_OK
    );
    assert_eq!(read().emissive, 0);
    assert_eq!(
        set(
            NativeDecalRequest {
                emission: glowing,
                ..decal_request(2, 0.5, 0.25)
            },
            std::ptr::null_mut()
        ),
        ABI_OK
    );
    // A centre or size that is not finite would overflow the decal's
    // span of bucket cells: refused, so nothing is placed.
    let mut refused = decal_request(3, 0.0, 0.0);
    for bad in [
        NativeVec3 {
            x: f32::INFINITY,
            y: 1.0,
            z: 1.0,
        },
        NativeVec3 {
            x: f32::NAN,
            y: 1.0,
            z: 1.0,
        },
    ] {
        refused.size = bad;
        let mut refusal = empty_receipt();
        assert_eq!(set(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_DECAL"]);
    }
    refused.size = NativeVec3 {
        x: 1.0,
        y: 1.0,
        z: 1.0,
    };
    refused.center.x = f32::NEG_INFINITY;
    let mut refusal = empty_receipt();
    assert_eq!(set(refused, &mut refusal), 0);
    assert_eq!(receipt_codes(&refusal), ["CSHARP_DECAL"]);
    assert_eq!((read().decals, read().emissive), (2, 1));
    let mut call = services.finish_call().expect("decal call");
    let ops = call.take_output().frames[0].ops.clone();
    let placed = |id: u64| {
        ops.iter().find_map(|op| match op {
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetDecal {
                id: placed,
                decal,
            }) if *placed == id => Some(decal.clone()),
            _ => None,
        })
    };
    assert!(ops.iter().any(|op| matches!(
        op,
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetDecalAtlas {
            atlas: Some(render_model::DecalAtlasDescriptor {
                normals: None,
                emission: Some(_),
                ..
            })
        })
    )));
    let lasting = placed(1).expect("decal 1");
    assert_eq!(
        (lasting.rotation, lasting.uv_rect, lasting.fade_end),
        ([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0], 0.0),
        "no turn and no region take the whole atlas unturned; no life stays"
    );
    // Published at 1.1 s: decal 2 fades from 1.6 s to 1.85 s.
    let fading = placed(2).expect("decal 2");
    assert_eq!(fading.emission, [4.0, 1.5, 0.2]);
    assert!((fading.fade_start - 1.6).abs() < 1e-9 && (fading.fade_end - 1.85).abs() < 1e-9);

    // Past its fade, decal 2 goes; decal 1 is removed by the product.
    update(&mut services, 11, 8);
    let api = services.api();
    let (_, read) = calls(&api);
    assert_eq!(
        unsafe {
            (api.camera_view.remove_decal)(
                api.camera_view.context,
                &NativeDecalRemoval { id: 1 },
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(read().decals, 1);
    let mut call = services.finish_call().expect("removal call");
    let ops = call.take_output().frames[0].ops.clone();
    assert_eq!(
        ops,
        [
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::RemoveDecal {
                id: 1
            }),
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::RemoveDecal {
                id: 2
            }),
        ]
    );
    update(&mut services, 19, 1);
    let api = services.api();
    assert_eq!(calls(&api).1().decals, 0);
    services.finish_call().expect("empty");
}
