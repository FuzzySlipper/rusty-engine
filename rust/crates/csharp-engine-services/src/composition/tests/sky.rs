use super::*;

#[test]
fn sky_background_publishes_its_texture_before_selection_and_rebuilds_on_attach() {
    let mut content = BTreeMap::new();
    content.insert(
        "sky.png".to_owned(),
        crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
    );
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        content,
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");

    services.begin_call(binding());
    let api = services.api();
    let mut texture = NativeRenderResourceInfo::default();
    assert_eq!(
        unsafe {
            (api.graphics.open_resource)(
                api.graphics.context,
                &crate::appearance::tests::resource_request("sky.png"),
                &mut texture,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.camera_view.set_sky_background)(
                api.camera_view.context,
                texture.handle,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut staged = services.finish_call().expect("sky call");
    let output = staged.take_output();
    assert!(matches!(
        output.frames[0].ops.as_slice(),
        [
            render_model::RenderDiff::DefineTexture { texture: defined },
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetSkyBackground { background: Some(background) }),
        ] if defined.id == background.texture
            && defined.payload.is_some()
            && defined.identity.is_some()
    ));

    let attachment_output = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment_output.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(matches!(
        frame.ops.as_slice(),
        [
            render_model::RenderDiff::DefineTexture { texture: defined },
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetSkyBackground { background: Some(background) }),
        ] if defined.id == background.texture
    ));

    // Re-selecting the same retained texture cannot emit a stale version
    // update or advance the canonical graphics frontier.
    let shown = services.presentation_world_revision();
    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.set_sky_background)(
                api.camera_view.context,
                texture.handle,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut call = services.finish_call().unwrap();
    assert!(call
        .take_output()
        .frames
        .iter()
        .all(|frame| frame.ops.is_empty()));
    assert_eq!(services.presentation_world_revision(), shown);

    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.set_sky_background)(
                api.camera_view.context,
                NativeRenderResourceHandle { value: u64::MAX },
                std::ptr::null_mut(),
            )
        },
        ABI_OK,
        "camera staging cannot inspect Appearance-owned handles"
    );
    // A sky naming a texture the Engine does not hold draws the default
    // sky, as one released under it does.
    let mut call = services
        .finish_call()
        .expect("an unknown sky texture is not an error");
    assert!(!call
        .take_output()
        .frames
        .iter()
        .any(|frame| frame.ops.iter().any(|op| matches!(
            op,
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetSkyBackground {
                background: Some(_)
            })
        ))));

    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.set_background_color)(
                api.camera_view.context,
                &NativeSetBackgroundColorRequest {
                    color: NativeColor {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    },
                },
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut colored = services.finish_call().expect("background color");
    let colored_output = colored.take_output();
    assert!(matches!(
        colored_output.frames[0].ops.as_slice(),
        [render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetBackgroundColor { color })]
            if *color == [0.0, 0.0, 0.0, 1.0]
    ));

    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.clear_sky_background)(
                api.camera_view.context,
                &NativeClearSkyBackgroundRequest::default(),
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut cleared = services.finish_call().expect("clear sky");
    let cleared_output = cleared.take_output();
    assert!(matches!(
        cleared_output.frames[0].ops.as_slice(),
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetSkyBackground { background: None }
        )]
    ));
}

/// A sky texture something else still holds: released by the product,
/// the sky drops it in that call, and the holder's release frees it
/// later without the committed sky ever naming it.
#[test]
fn a_held_sky_texture_released_leaves_the_sky_in_the_same_call() {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::from([(
            "sky.png".to_owned(),
            crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
        )]),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    let mut world = render_presentation::PresentationWorld::default();
    let mut finish = |services: &mut EngineServiceSet| {
        let mut call = services.finish_call().expect("call");
        let ops: Vec<_> = call
            .take_output()
            .frames
            .into_iter()
            .inspect(|frame| {
                world.apply(frame.clone()).expect("the world applies it");
            })
            .flat_map(|frame| frame.ops)
            .collect();
        ops
    };
    services.begin_call(binding());
    let api = services.api();
    let mut texture = NativeRenderResourceInfo::default();
    assert_eq!(
        unsafe {
            (api.graphics.open_resource)(
                api.graphics.context,
                &crate::appearance::tests::resource_request("sky.png"),
                &mut texture,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let frames = [NativeSpriteAtlasFrame {
        frame_id: 1,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    }];
    let mut atlas = NativeSpriteAtlasHandle::default();
    assert_eq!(
        unsafe {
            (api.graphics.create_sprite_atlas)(
                api.graphics.context,
                &NativeSpriteAtlasCreateRequest {
                    texture: texture.handle,
                    frames: frames.as_ptr(),
                    frames_len: frames.len(),
                },
                &mut atlas,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.camera_view.set_sky_background)(
                api.camera_view.context,
                texture.handle,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    finish(&mut services);

    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.graphics.destroy_resource)(
                api.graphics.context,
                texture.handle,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let ops = finish(&mut services);
    assert!(
        ops.contains(&render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetSkyBackground { background: None }
        )),
        "{ops:?}"
    );
    assert!(!ops
        .iter()
        .any(|op| matches!(op, render_model::RenderDiff::ReleaseTexture { .. })));

    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.graphics.destroy_sprite_atlas)(api.graphics.context, atlas, std::ptr::null_mut())
        },
        ABI_OK
    );
    let ops = finish(&mut services);
    assert!(
        !ops.iter().any(|op| matches!(
            op,
            render_model::RenderDiff::Environment(
                render_model::EnvironmentOp::SetSkyBackground { .. }
            )
        )),
        "{ops:?}"
    );
    assert!(!world.snapshot().frame.ops.iter().any(|op| matches!(
        op,
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetSkyBackground {
            background: Some(_)
        })
    )));
}

#[test]
fn the_sky_light_publishes_as_retained_environment_and_zero_turns_it_off() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        BTreeMap::new(),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    services.begin_call(binding());
    let api = services.api();
    let set = |intensity, refusal| unsafe {
        (api.camera_view.set_sky_light)(
            api.camera_view.context,
            &NativeSkyLightRequest { intensity },
            refusal,
        )
    };
    assert_eq!(set(0.8, std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("sky light call");
    let selected =
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetSkyLight {
            sky_light: Some(render_model::SkyLightDescriptor { intensity: 0.8 }),
        });
    assert_eq!(
        call.take_output().frames[0].ops,
        std::slice::from_ref(&selected)
    );
    let attachment = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(frame.ops.contains(&selected));

    services.begin_call(binding());
    let api = services.api();
    let set = |intensity, refusal| unsafe {
        (api.camera_view.set_sky_light)(
            api.camera_view.context,
            &NativeSkyLightRequest { intensity },
            refusal,
        )
    };
    // An intensity that is not finite would stay in the probe bake and
    // the fog history; a negative one is no sky light, as 0 is.
    for refused in [f32::INFINITY, f32::NAN] {
        let mut refusal = empty_receipt();
        assert_eq!(set(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_SKY_LIGHT"]);
    }
    for intensity in [-1.0, 0.0] {
        assert_eq!(set(intensity, std::ptr::null_mut()), ABI_OK);
    }
    let mut call = services.finish_call().expect("off");
    assert_eq!(
        call.take_output().frames[0].ops,
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetSkyLight { sky_light: None }
        )]
    );
}

#[test]
fn the_moon_publishes_as_retained_environment_and_zero_radiance_takes_it_away() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let request = |radiance, phase| NativeMoonRequest {
        direction: NativeVec3 {
            x: 0.3,
            y: 0.4,
            z: -1.0,
        },
        radius_degrees: 1.2,
        color: NativeVec3 {
            x: 1.0,
            y: 0.95,
            z: 0.85,
        },
        radiance,
        phase,
        earthshine: 0.05,
        halo: 0.2,
        light_intensity: 0.25,
        slot: 0,
        texture: NativeRenderResourceReference::default(),
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2::default(),
    };
    services.begin_call(binding());
    let api = services.api();
    let set = |request: NativeMoonRequest, refusal| unsafe {
        (api.camera_view.set_moon)(api.camera_view.context, &request, refusal)
    };
    assert_eq!(set(request(4.0, 0.25), std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("moon call");
    let selected = render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetMoon {
        slot: 0,
        moon: Some(render_model::MoonDescriptor {
            direction: [0.3, 0.4, -1.0],
            radius_degrees: 1.2,
            color: [1.0, 0.95, 0.85],
            radiance: 4.0,
            phase: 0.25,
            earthshine: 0.05,
            halo: 0.2,
            light_intensity: 0.25,
            ..Default::default()
        }),
    });
    assert_eq!(
        call.take_output().frames[0].ops,
        std::slice::from_ref(&selected)
    );
    let attachment = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(frame.ops.contains(&selected));

    services.begin_call(binding());
    let api = services.api();
    let set = |request: NativeMoonRequest, refusal| unsafe {
        (api.camera_view.set_moon)(api.camera_view.context, &request, refusal)
    };
    let nowhere = NativeMoonRequest {
        direction: NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        ..request(4.0, 0.5)
    };
    let no_slot = NativeMoonRequest {
        slot: render_model::MOON_SLOTS as u32,
        ..request(4.0, 0.5)
    };
    // A slot past the sky's and a value that is not finite (the clouds'
    // history and the sky's light keep it) are refused, and warn of
    // nothing; a negative radiance is drawn as given and warned of, and a
    // direction without length places the moon nowhere.
    for refused in [request(4.0, f32::NAN), no_slot] {
        let mut refusal = empty_receipt();
        assert_eq!(set(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_MOON"]);
    }
    assert!(warned(&sink).is_empty());
    for drawn in [request(-1.0, 0.5), nowhere] {
        assert_eq!(set(drawn, std::ptr::null_mut()), ABI_OK);
    }
    assert_eq!(warned(&sink), ["CSHARP_MOON"]);
    // The default request takes it away.
    let off: NativeMoonRequest = unsafe { std::mem::zeroed() };
    assert_eq!(set(off, std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("off");
    assert_eq!(
        call.take_output().frames[0].ops,
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetMoon {
                slot: 0,
                moon: None,
            }
        )]
    );
}

#[test]
fn a_moons_texture_is_defined_once_and_a_moon_released_under_draws_white() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::from([(
            "moon.png".to_owned(),
            crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
        )]),
        None,
        sink.clone(),
    )
    .unwrap();
    services.begin_call(binding());
    let api = services.api();
    let mut info = NativeRenderResourceInfo::default();
    assert_eq!(
        unsafe {
            (api.graphics.open_resource)(
                api.graphics.context,
                &crate::appearance::tests::resource_request("moon.png"),
                &mut info,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let request = |slot, x: f32| NativeMoonRequest {
        direction: NativeVec3 { x, y: 1.0, z: -1.0 },
        radius_degrees: 2.0,
        color: NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
        radiance: 1.0,
        phase: 1.0,
        earthshine: 0.0,
        halo: 0.0,
        light_intensity: 0.0,
        slot,
        texture: NativeRenderResourceReference {
            value: info.handle.value,
        },
        uv_min: NativeVec2 { x: 0.5, y: 0.0 },
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
    };
    let set = |request: NativeMoonRequest| {
        assert_eq!(
            unsafe {
                (api.camera_view.set_moon)(api.camera_view.context, &request, std::ptr::null_mut())
            },
            ABI_OK
        );
    };
    set(request(1, 0.0));
    let mut call = services.finish_call().expect("moon call");
    let ops = call.take_output().frames[0].ops.clone();
    let Some(render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetMoon {
        slot: 1,
        moon: Some(moon),
    })) = ops.last()
    else {
        panic!("the moon is published last: {ops:?}");
    };
    let texture = moon.texture.clone().expect("a texture");
    assert_eq!(moon.uv_min, [0.5, 0.0]);
    assert!(ops.iter().any(|op| matches!(op,
        render_model::RenderDiff::DefineTexture { texture: defined } if defined.id == texture)));

    // A moon moves every update: its texture goes out once.
    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.set_moon)(
                api.camera_view.context,
                &request(1, 0.5),
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut call = services.finish_call().expect("moved");
    let ops = call.take_output().frames[0].ops.clone();
    assert_eq!(ops.len(), 1, "only the moon: {ops:?}");
    assert!(
        matches!(&ops[0], render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetMoon {
        moon: Some(moon), ..
    }) if moon.texture.as_ref() == Some(&texture))
    );

    // Released while the moon draws with it, the texture goes with a
    // warning, and the release call itself publishes the moon
    // untextured; the next update moves it untextured.
    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.graphics.destroy_resource)(api.graphics.context, info.handle, std::ptr::null_mut())
        },
        ABI_OK
    );
    let warnings: Vec<_> = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
        .map(|event| event.message().to_owned())
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(&texture), "{warnings:?}");
    let mut call = services.finish_call().expect("released");
    let ops: Vec<_> = call
        .take_output()
        .frames
        .iter()
        .flat_map(|frame| frame.ops.clone())
        .collect();
    assert!(
        ops.iter()
            .any(|op| matches!(op, render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetMoon {
            slot: 1,
            moon: Some(moon),
        }) if moon.texture.is_none())),
        "{ops:?}"
    );
    services.begin_call(binding());
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.set_moon)(
                api.camera_view.context,
                &request(1, 0.75),
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut call = services.finish_call().expect("an update after the release");
    let ops = call.take_output().frames[0].ops.clone();
    assert!(
        matches!(&ops[..], [render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetMoon {
            moon: Some(moon), ..
        })] if moon.texture.is_none()),
        "{ops:?}"
    );

    // Radiance 0 clears its own slot.
    services.begin_call(binding());
    let api = services.api();
    let off = NativeMoonRequest {
        radiance: 0.0,
        ..request(1, 0.0)
    };
    assert_eq!(
        unsafe { (api.camera_view.set_moon)(api.camera_view.context, &off, std::ptr::null_mut()) },
        ABI_OK
    );
    let mut call = services.finish_call().expect("off");
    assert!(call.take_output().frames[0]
        .ops
        .contains(&render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetMoon {
                slot: 1,
                moon: None
            }
        )));
}

/// A 1×1 image unlike `RGBA_PNG`: equal bytes open as one resource.
const OTHER_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xe0, 0x3a, 0x21, 0xf7,
    0x1f, 0x00, 0x03, 0xc0, 0x01, 0xf0, 0xcf, 0x27, 0xb5, 0xa8, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn moon_textures() -> (
    EngineServiceSet,
    NativeRenderResourceHandle,
    NativeRenderResourceHandle,
) {
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::from([
            (
                "one.png".to_owned(),
                crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
            ),
            ("two.png".to_owned(), crate::ContentBytes::from(OTHER_PNG)),
        ]),
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .unwrap();
    services.begin_call(binding());
    let api = services.api();
    let open = |path: &'static str| {
        let mut info = NativeRenderResourceInfo::default();
        let status = unsafe {
            (api.graphics.open_resource)(
                api.graphics.context,
                &crate::appearance::tests::resource_request(path),
                &mut info,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, ABI_OK);
        info.handle
    };
    let textures = (open("one.png"), open("two.png"));
    assert_ne!(textures.0, textures.1, "two resources");
    (services, textures.0, textures.1)
}

/// A callback may set a moon, then clear or replace it and release what
/// it no longer draws: only each slot's last request is published, so the
/// released texture is not read again.
#[test]
fn a_superseded_moon_does_not_hold_the_texture_a_call_released() {
    // Set, clear, release: the slot was empty and stays so.
    let (mut services, one, _) = moon_textures();
    set_moon(&mut services, textured_moon(1, 1.0, one, 0.0));
    set_moon(&mut services, textured_moon(1, 0.0, one, 0.0));
    release(&mut services, one);
    let mut call = services.finish_call().expect("set, clear, release");
    let ops = call.take_output().frames[0].ops.clone();
    assert!(
        !ops.iter().any(|op| matches!(
            op,
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetMoon {
                moon: Some(_),
                ..
            }) | render_model::RenderDiff::DefineTexture { .. }
        )),
        "nothing of the released texture: {ops:?}"
    );

    // Set, replace, release.
    let (mut services, one, two) = moon_textures();
    set_moon(&mut services, textured_moon(1, 1.0, one, 0.0));
    set_moon(&mut services, textured_moon(1, 1.0, two, 0.5));
    release(&mut services, one);
    let mut call = services.finish_call().expect("set, replace, release");
    let ops = call.take_output().frames[0].ops.clone();
    let moons: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetMoon {
                slot,
                moon: Some(moon),
            }) => Some((*slot, moon)),
            _ => None,
        })
        .collect();
    assert_eq!(moons.len(), 1, "one moon, the last: {ops:?}");
    assert_eq!(moons[0].0, 1);
    assert_eq!(moons[0].1.direction[0], 0.5);
    let texture = moons[0].1.texture.clone().expect("the second texture");
    assert!(ops.iter().any(|op| matches!(op,
        render_model::RenderDiff::DefineTexture { texture: defined } if defined.id == texture)));

    // A moon a later call clears and releases publishes the slot empty.
    services.begin_call(binding());
    set_moon(&mut services, textured_moon(1, 0.0, two, 0.0));
    release(&mut services, two);
    let mut call = services.finish_call().expect("clear, release");
    assert!(call.take_output().frames[0]
        .ops
        .contains(&render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetMoon {
                slot: 1,
                moon: None
            }
        )));
}

/// A moon set and moved in one callback still defines its texture: the
/// last request carries what the first would have sent.
#[test]
fn a_moon_moved_in_the_call_that_set_it_still_defines_its_texture() {
    let (mut services, one, _) = moon_textures();
    set_moon(&mut services, textured_moon(0, 1.0, one, 0.0));
    set_moon(&mut services, textured_moon(0, 1.0, one, 0.5));
    let mut call = services.finish_call().expect("set, moved");
    let ops = call.take_output().frames[0].ops.clone();
    let Some(render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetMoon {
        moon: Some(moon),
        ..
    })) = ops.last()
    else {
        panic!("the moon is published last: {ops:?}");
    };
    assert_eq!(moon.direction[0], 0.5);
    let texture = moon.texture.clone().expect("a texture");
    assert!(ops.iter().any(|op| matches!(op,
        render_model::RenderDiff::DefineTexture { texture: defined } if defined.id == texture)));
}

#[test]
fn a_star_field_publishes_its_catalogue_and_band_and_holds_them_while_it_draws() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let catalogue = br#"{"format": "rusty.stars.v1", "stars": [[0, 1, 0, 2, 1, 1, 1], [1, 0, 0, 4, 1, 0.9, 0.8]]}"#;
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).unwrap(),
        BTreeMap::from([
            (
                "band.png".to_owned(),
                crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
            ),
            (
                "sky.stars.json".to_owned(),
                crate::ContentBytes::from(&catalogue[..]),
            ),
            (
                "bad.stars.json".to_owned(),
                crate::ContentBytes::from(&b"{}"[..]),
            ),
        ]),
        None,
        sink.clone(),
    )
    .unwrap();
    services.begin_call(binding());
    let api = services.api();
    let open = |path: &'static str, refusal| {
        let mut info = NativeRenderResourceInfo::default();
        let status = unsafe {
            (api.graphics.open_resource)(
                api.graphics.context,
                &crate::appearance::tests::resource_request(path),
                &mut info,
                refusal,
            )
        };
        (status, info)
    };
    let (status, stars) = open("sky.stars.json", std::ptr::null_mut());
    assert_eq!(status, ABI_OK);
    assert_eq!(stars.kind, NativeRenderResourceKind::StarCatalogue);
    let (_, band) = open("band.png", std::ptr::null_mut());
    let mut refusal = empty_receipt();
    assert_eq!(open("bad.stars.json", &mut refusal).0, 0);
    assert_eq!(receipt_codes(&refusal), ["CSHARP_STAR_CATALOGUE"]);
    let request = |limit: f32, band_strength: f32| NativeStarsRequest {
        catalogue: NativeRenderResourceReference {
            value: stars.handle.value,
        },
        band: NativeRenderResourceReference {
            value: band.handle.value,
        },
        orientation: NativeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 2.0,
        },
        limiting_magnitude: limit,
        brightness: 1.0,
        band_strength,
        twinkle: 0.2,
    };
    let set = |request: NativeStarsRequest, refusal| unsafe {
        (api.camera_view.set_stars)(api.camera_view.context, &request, refusal)
    };
    assert_eq!(set(request(5.0, 0.5), std::ptr::null_mut()), ABI_OK);
    // A value that is not finite, or a band strength past 1 that would
    // overflow the sky's light capture, is refused; a limiting magnitude
    // past 30 or a negative band strength is drawn as given and warned
    // of.
    for refused in [request(f32::NAN, 0.5), request(5.0, 2.0)] {
        let mut refusal = empty_receipt();
        assert_eq!(set(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_STARS"]);
    }
    assert!(!warned(&sink).iter().any(|code| code == "CSHARP_STARS"));
    assert_eq!(set(request(40.0, -0.5), std::ptr::null_mut()), ABI_OK);
    assert!(warned(&sink).iter().any(|code| code == "CSHARP_STARS"));
    assert_eq!(set(request(5.0, 0.5), std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("stars call");
    let ops = call.take_output().frames[0].ops.clone();
    let Some(render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetStars {
        stars: Some(field),
    })) = ops.last()
    else {
        panic!("the field is published last: {ops:?}");
    };
    assert!(field.catalogue.starts_with("stars/"));
    assert_eq!(field.limiting_magnitude, 5.0);
    let band_id = field.band.clone().expect("a band");
    assert!(ops.iter().any(|op| matches!(op, render_model::RenderDiff::DefineTexture { texture } if texture.id == band_id)));
    // The catalogue is the renderer's to read, packed.
    let packed = services
        .borrowed_renderer_resource(&field.catalogue)
        .expect("catalogue resource");
    assert_eq!(render_model::unpack_star_catalogue(packed.bytes()).len(), 2);

    // Released under the field, the band goes, and the release call
    // itself publishes the stars without it; with the catalogue released
    // too, the field goes.
    let released = |services: &mut EngineServiceSet, resource| {
        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.graphics.destroy_resource)(
                    api.graphics.context,
                    resource,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut call = services.finish_call().expect("the release");
        let ops = call.take_output().frames[0].ops.clone();
        ops.into_iter()
            .rev()
            .find_map(|op| match op {
                render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetStars {
                    stars,
                }) => Some(stars),
                _ => None,
            })
            .expect("the field is published")
    };
    let field = released(&mut services, band.handle).expect("the stars draw");
    assert_eq!(field.band, None);
    assert_eq!(field.limiting_magnitude, 5.0);
    assert_eq!(released(&mut services, stars.handle), None);

    // Catalogue 0 takes the field away.
    services.begin_call(binding());
    let api = services.api();
    let off: NativeStarsRequest = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { (api.camera_view.set_stars)(api.camera_view.context, &off, std::ptr::null_mut()) },
        ABI_OK
    );
    services.finish_call().expect("off");
}

#[test]
fn sun_shafts_publish_as_retained_environment_and_zero_intensity_turns_them_off() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    services.begin_call(binding());
    let api = services.api();
    let set = |intensity, length, refusal| unsafe {
        (api.camera_view.set_sun_shafts)(
            api.camera_view.context,
            &NativeSunShaftsRequest { intensity, length },
            refusal,
        )
    };
    assert_eq!(set(1.5, 0.4, std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("shafts call");
    let selected =
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetSunShafts {
            sun_shafts: Some(render_model::SunShaftsDescriptor {
                intensity: 1.5,
                length: 0.4,
            }),
        });
    assert_eq!(
        call.take_output().frames[0].ops,
        std::slice::from_ref(&selected)
    );
    let attachment = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(frame.ops.contains(&selected));

    services.begin_call(binding());
    let api = services.api();
    let set = |intensity, length, refusal| unsafe {
        (api.camera_view.set_sun_shafts)(
            api.camera_view.context,
            &NativeSunShaftsRequest { intensity, length },
            refusal,
        )
    };
    // A value that is not finite is refused; a negative intensity is no
    // shafts.
    for (intensity, length) in [(1.0, f32::NAN), (f32::NAN, 0.5), (f32::INFINITY, 0.5)] {
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        assert_eq!(set(intensity, length, &mut refusal), 0);
        assert_eq!(
            crate::operation_diagnostics::receipt_codes(&refusal),
            ["CSHARP_SUN_SHAFTS"]
        );
    }
    for (intensity, length) in [(-1.0, 0.5), (0.0, 0.5)] {
        assert_eq!(set(intensity, length, std::ptr::null_mut()), ABI_OK);
    }
    assert!(warned(&sink).is_empty());
    let mut call = services.finish_call().expect("off");
    assert_eq!(
        call.take_output().frames[0].ops,
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetSunShafts { sun_shafts: None }
        )]
    );
}

#[test]
fn the_atmosphere_publishes_as_retained_environment_and_all_zero_turns_it_off() {
    use crate::operation_diagnostics::{empty_receipt, receipt_codes};
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let request = |falloff: f32, radius: f32| NativeAtmosphereRequest {
        fog_base_height: 40.0,
        fog_falloff_height: falloff,
        haze_color: NativeColor {
            r: 1.0,
            g: 0.6,
            b: 0.3,
            a: 1.0,
        },
        haze_exponent: 8.0,
        sun_radius_degrees: radius,
        sun_halo: 0.4,
        sun_radiance: 40.0,
        sky_sun_direction: NativeVec3 {
            x: 0.0,
            y: -0.05,
            z: -1.0,
        },
        sky_sun_color: NativeColor {
            r: 1.0,
            g: 0.5,
            b: 0.3,
            a: 1.0,
        },
        sky_sun_intensity: 2.0,
    };
    services.begin_call(binding());
    let api = services.api();
    let set = |request: NativeAtmosphereRequest, refusal| unsafe {
        (api.camera_view.set_atmosphere)(api.camera_view.context, &request, refusal)
    };
    assert_eq!(set(request(25.0, 1.5), std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("atmosphere call");
    let selected =
        render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetAtmosphere {
            atmosphere: Some(render_model::AtmosphereDescriptor {
                fog_base_height: 40.0,
                fog_falloff_height: 25.0,
                haze_color: [1.0, 0.6, 0.3],
                haze_exponent: 8.0,
                sun_radius_degrees: 1.5,
                sun_halo: 0.4,
                sun_radiance: 40.0,
                sky_sun_direction: [0.0, -0.05, -1.0],
                sky_sun_color: [1.0, 0.5, 0.3],
                sky_sun_intensity: 2.0,
            }),
        });
    assert_eq!(
        call.take_output().frames[0].ops,
        std::slice::from_ref(&selected)
    );
    let attachment = services.snapshot_outputs(binding());
    let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
        panic!("baseline graphics frame");
    };
    assert!(frame.ops.contains(&selected));

    services.begin_call(binding());
    let api = services.api();
    let set = |request: NativeAtmosphereRequest, refusal| unsafe {
        (api.camera_view.set_atmosphere)(api.camera_view.context, &request, refusal)
    };
    // A value that is not finite is refused: the retained description
    // keeps it, the sky's sun lights the clouds' history and the disc is
    // drawn into the sky's light capture.
    for refused in [
        request(10.0, f32::NAN),
        NativeAtmosphereRequest {
            sky_sun_intensity: f32::INFINITY,
            ..request(10.0, 1.0)
        },
        NativeAtmosphereRequest {
            fog_base_height: f32::NAN,
            ..request(10.0, 1.0)
        },
    ] {
        let mut refusal = empty_receipt();
        assert_eq!(set(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_ATMOSPHERE"]);
    }
    // A negative falloff is fog of one density and a negative radiance
    // follows the light: drawn as given, and a negative halo warned of.
    for drawn in [
        request(-1.0, 1.0),
        NativeAtmosphereRequest {
            sun_radiance: -1.0,
            ..request(10.0, 1.0)
        },
        NativeAtmosphereRequest {
            sun_halo: -1.0,
            ..request(10.0, 1.0)
        },
    ] {
        assert_eq!(set(drawn, std::ptr::null_mut()), ABI_OK);
    }
    assert_eq!(warned(&sink), ["CSHARP_ATMOSPHERE"]);
    let off = NativeAtmosphereRequest {
        fog_base_height: 0.0,
        fog_falloff_height: 0.0,
        haze_color: NativeColor {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        },
        haze_exponent: 0.0,
        sun_radius_degrees: 0.0,
        sun_halo: 0.0,
        sun_radiance: 0.0,
        sky_sun_direction: NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        sky_sun_color: NativeColor {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        },
        sky_sun_intensity: 0.0,
    };
    assert_eq!(set(off, std::ptr::null_mut()), ABI_OK);
    let mut call = services.finish_call().expect("off");
    assert_eq!(
        last_of_each(&call.take_output().frames[0].ops),
        [render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetAtmosphere { atmosphere: None }
        )]
    );
}
