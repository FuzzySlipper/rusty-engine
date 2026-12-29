use super::*;

fn image_effect_request(
    shader: NativeRenderResourceHandle,
    texture: NativeRenderResourceHandle,
) -> NativeImageEffectRequest {
    NativeImageEffectRequest {
        shader: view_texture_reference(shader),
        parameter_0: NativeVec4::default(),
        parameter_1: NativeVec4::default(),
        parameter_2: NativeVec4::default(),
        parameter_3: NativeVec4::default(),
        texture_a: view_texture_reference(texture),
        texture_b: NativeRenderResourceReference::default(),
    }
}

fn set_image_effect(services: &mut EngineServiceSet, request: NativeImageEffectRequest) {
    let api = services.api();
    assert_eq!(
        unsafe {
            (api.camera_view.set_image_effect)(
                api.camera_view.context,
                &request,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
}

/// A product that swaps its sky, a moon, its decal atlas and an image
/// effect's texture region by region, releasing each texture it is
/// done with, leaves the renderer holding only the textures it draws:
/// the camera view's textures go with their resources (#11599).
#[test]
fn swapped_view_textures_are_released_with_their_resources() {
    const SWAPS: usize = 5;
    let mut scene = ViewTextureScene::new(SWAPS);
    scene.services.begin_call(binding());
    let shader = scene.open("effect.wgsl");
    scene.finish();
    let mut previous: Vec<NativeRenderResourceHandle> = Vec::new();
    let mut counts = Vec::new();
    for swap in 0..SWAPS {
        scene.services.begin_call(binding());
        let [sky, moon, decal, effect] =
            VIEW_TEXTURE_KINDS.map(|kind| scene.open(&format!("{kind}-{swap}.png")));
        let api = scene.services.api();
        unsafe {
            assert_eq!(
                (api.camera_view.set_sky_background)(
                    api.camera_view.context,
                    sky,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
            assert_eq!(
                (api.camera_view.set_decal_atlas)(
                    api.camera_view.context,
                    &NativeDecalAtlasRequest {
                        color: view_texture_reference(decal),
                        normals: NativeRenderResourceReference::default(),
                        emission: NativeRenderResourceReference::default(),
                    },
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
        }
        set_image_effect(&mut scene.services, image_effect_request(shader, effect));
        set_moon(&mut scene.services, textured_moon(0, 1.0, moon, 0.0));
        for texture in std::mem::replace(&mut previous, vec![sky, moon, decal, effect]) {
            release(&mut scene.services, texture);
        }
        scene.finish();
        counts.push(scene.defined_textures().len());
    }
    assert_eq!(
        counts,
        [VIEW_TEXTURE_KINDS.len(); SWAPS],
        "textures the world holds after each swap"
    );
}

/// An image effect's texture released while the effect samples it goes
/// with a warning, as the sky's does: the release call republishes the
/// effect without it and the renderer lets it go, so the committed
/// effect never names a texture the Engine released (#11599).
#[test]
fn an_image_effect_texture_released_under_the_effect_goes_with_a_warning() {
    let mut scene = ViewTextureScene::new(1);
    scene.services.begin_call(binding());
    let shader = scene.open("effect.wgsl");
    let lut = scene.open("effect-0.png");
    set_image_effect(&mut scene.services, image_effect_request(shader, lut));
    scene.finish();
    let defined = scene.defined_textures();
    assert_eq!(defined.len(), 1, "the effect's texture");

    scene.published.clear();
    scene.services.begin_call(binding());
    release(&mut scene.services, lut);
    scene.finish();
    let warnings: Vec<_> = scene
        .sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
        .map(|event| event.message().to_owned())
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("image effect"), "{warnings:?}");
    let untextured = |op: &render_model::RenderDiff| {
        matches!(op, render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetImageEffect {
            effect: Some(effect)
        }) if effect.textures == [None, None])
    };
    assert!(
        scene.published.iter().any(untextured),
        "{:?}",
        scene.published
    );
    assert!(scene
        .published
        .contains(&render_model::RenderDiff::ReleaseTexture {
            id: defined[0].clone()
        }));
    assert!(scene.defined_textures().is_empty());
    assert!(scene.world.snapshot().frame.ops.iter().any(untextured));
}

/// A product that swaps its image effect's shader region by region,
/// releasing each shader it is done with, leaves the renderer holding
/// only the shader it draws: the effect's shader goes with its resource
/// (#11616).
#[test]
fn swapped_image_effect_shaders_are_released_with_their_resources() {
    const SWAPS: usize = 5;
    let mut scene = ViewTextureScene::new(SWAPS);
    let mut previous = None;
    let mut counts = Vec::new();
    for swap in 0..SWAPS {
        scene.services.begin_call(binding());
        let shader = scene.open(&format!("effect-{swap}.wgsl"));
        set_image_effect(
            &mut scene.services,
            image_effect_request(shader, NativeRenderResourceHandle::default()),
        );
        if let Some(previous) = previous.replace(shader) {
            release(&mut scene.services, previous);
        }
        scene.finish();
        counts.push(scene.defined_shaders().len());
    }
    assert_eq!(
        counts, [1; SWAPS],
        "shaders the world holds after each swap"
    );

    // Released under the effect, the shader goes with the effect.
    scene.services.begin_call(binding());
    release(&mut scene.services, previous.expect("the last shader"));
    scene.finish();
    assert!(scene.defined_shaders().is_empty());
}

/// An image effect whose shader handle names no resource the product
/// holds is off, with one warning per handle: one released while a
/// material still holds its shader, or one never opened. The effect
/// follows the caller's handle, so it never names a shader released
/// when the material goes. A handle to a resource that is not a shader
/// is still refused (#11616).
#[test]
fn an_image_effect_with_a_shader_the_product_does_not_hold_is_off_with_one_warning() {
    let mut scene = ViewTextureScene::new(1);
    scene.services.begin_call(binding());
    let shader = scene.open("effect-0.wgsl");
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let request = NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: csharp_engine_abi::NativeMaterialShader {
            shader: view_texture_reference(shader),
            ..Default::default()
        },
        triplanar_sharpness: 0.0,
        color: white,
        texture: NativeRenderResourceReference::default(),
        roughness: 1.0,
        texture_tint: white,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
        unlit: false,
        emission_map: NativeRenderResourceReference::default(),
        occlusion_map: NativeRenderResourceReference::default(),
        orm_map: Default::default(),
        occlusion_strength: 0.0,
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
    };
    let api = scene.services.api();
    let mut material = NativeMaterialHandle::default();
    assert_eq!(
        unsafe {
            (api.graphics.create_material)(
                api.graphics.context,
                request,
                &mut material,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    release(&mut scene.services, shader);
    let effect = |shader| image_effect_request(shader, NativeRenderResourceHandle::default());
    set_image_effect(&mut scene.services, effect(shader));
    scene.finish();
    let no_effect = |scene: &ViewTextureScene| {
        let on = |op: &render_model::RenderDiff| {
            matches!(
                op,
                render_model::RenderDiff::Environment(
                    render_model::EnvironmentOp::SetImageEffect { effect: Some(_) }
                )
            )
        };
        assert!(!scene.published.iter().any(on));
        assert!(!scene.world.snapshot().frame.ops.iter().any(on));
    };
    no_effect(&scene);
    let effect_warnings = |scene: &ViewTextureScene| {
        scene
            .sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_IMAGE_EFFECT")
            .count()
    };
    assert_eq!(effect_warnings(&scene), 1);

    // Set again every update, the same handle warns no more; a handle
    // never opened warns once of its own.
    let never_opened = NativeRenderResourceHandle { value: 0xdead };
    for _ in 0..2 {
        scene.services.begin_call(binding());
        set_image_effect(&mut scene.services, effect(shader));
        set_image_effect(&mut scene.services, effect(never_opened));
        scene.finish();
    }
    assert_eq!(effect_warnings(&scene), 2);
    no_effect(&scene);

    // An effect that is on goes off when set with such a handle.
    scene.services.begin_call(binding());
    let live = scene.open("effect.wgsl");
    set_image_effect(&mut scene.services, effect(live));
    scene.finish();
    scene.published.clear();
    scene.services.begin_call(binding());
    set_image_effect(&mut scene.services, effect(never_opened));
    scene.finish();
    assert!(scene
        .published
        .contains(&render_model::RenderDiff::Environment(
            render_model::EnvironmentOp::SetImageEffect { effect: None }
        )));
    no_effect(&scene);
    assert_eq!(effect_warnings(&scene), 2, "that handle warned already");

    // A texture is not a shader: refused.
    scene.services.begin_call(binding());
    let texture = scene.open("effect-0.png");
    set_image_effect(&mut scene.services, effect(texture));
    let error = scene
        .services
        .finish_call()
        .err()
        .expect("a texture as the shader is refused");
    assert_eq!(error.code(), "CSHARP_IMAGE_EFFECT", "{error:?}");
}

/// An image effect whose shader is released goes with a warning, alone
/// or with its texture: a texture released later republishes nothing
/// that names the shader, and the renderer lets the texture go (#11599).
#[test]
fn an_image_effect_goes_with_its_released_shader_and_its_texture_after() {
    let effect_set = || {
        let mut scene = ViewTextureScene::new(1);
        scene.services.begin_call(binding());
        let shader = scene.open("effect.wgsl");
        let lut = scene.open("effect-0.png");
        set_image_effect(&mut scene.services, image_effect_request(shader, lut));
        scene.finish();
        scene.published.clear();
        (scene, shader, lut)
    };
    let gone = |scene: &ViewTextureScene| {
        assert!(scene
            .published
            .contains(&render_model::RenderDiff::Environment(
                render_model::EnvironmentOp::SetImageEffect { effect: None }
            )));
        assert!(!scene.world.snapshot().frame.ops.iter().any(|op| matches!(
            op,
            render_model::RenderDiff::Environment(render_model::EnvironmentOp::SetImageEffect {
                effect: Some(_)
            })
        )));
    };

    // The shader, then the texture.
    let (mut scene, shader, lut) = effect_set();
    scene.services.begin_call(binding());
    release(&mut scene.services, shader);
    scene.finish();
    gone(&scene);
    scene.services.begin_call(binding());
    release(&mut scene.services, lut);
    scene.finish();
    assert!(scene.defined_textures().is_empty());

    // Both in one call.
    let (mut scene, shader, lut) = effect_set();
    scene.services.begin_call(binding());
    release(&mut scene.services, shader);
    release(&mut scene.services, lut);
    scene.finish();
    gone(&scene);
    assert!(scene.defined_textures().is_empty());
    let warnings = scene
        .sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
        .count();
    assert_eq!(warnings, 1, "the effect went with its shader");
}

#[test]
fn an_image_effect_refuses_unfinite_values_and_shader_zero_removes_it_or_nothing() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
    let mut services = services_warning_to(&sink);
    let row = |x| NativeVec4 {
        x,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    let request = |shader, first| NativeImageEffectRequest {
        shader: NativeRenderResourceReference { value: shader },
        parameter_0: row(first),
        parameter_1: row(0.0),
        parameter_2: row(0.0),
        parameter_3: row(0.0),
        texture_a: NativeRenderResourceReference { value: 0 },
        texture_b: NativeRenderResourceReference { value: 0 },
    };
    services.begin_call(binding());
    let api = services.api();
    let set = |request: NativeImageEffectRequest, refusal| unsafe {
        (api.camera_view.set_image_effect)(api.camera_view.context, &request, refusal)
    };
    // The retained description keeps an effect's parameters: a NaN one
    // is refused, and warns of nothing.
    let mut refusal = crate::operation_diagnostics::empty_receipt();
    assert_eq!(set(request(7, f32::NAN), &mut refusal), 0);
    assert_eq!(
        crate::operation_diagnostics::receipt_codes(&refusal),
        ["CSHARP_IMAGE_EFFECT"]
    );
    assert!(warned(&sink).is_empty());
    assert_eq!(set(request(0, 1.0), std::ptr::null_mut()), ABI_OK);
    // No effect was committed, so removing it changes nothing.
    let mut call = services.finish_call().expect("removal");
    assert!(call
        .take_output()
        .frames
        .iter()
        .all(|frame| frame.ops.is_empty()));
}
