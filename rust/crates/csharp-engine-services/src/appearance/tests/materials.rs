use super::*;
use crate::appearance::materials::{material_descriptor, texture_descriptors_for_material};

#[test]
fn emission_and_occlusion_maps_and_unlit_reach_the_material_descriptor() {
    let mut content = BTreeMap::new();
    content.insert("glow.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.begin_call();
    let colour = bridge.open_resource(&resource_request("glow.png")).unwrap();
    let mut data_request = resource_request("glow.png");
    data_request.color_space = NativeTextureColorSpace::Linear;
    let data = bridge.open_resource(&data_request).unwrap();
    let resources = &bridge.call.state.render_resources;
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let request =
        |unlit: bool,
         emission_map: NativeRenderResourceHandle,
         occlusion_map: NativeRenderResourceHandle| NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: white,
            texture: NativeRenderResourceReference::default(),
            roughness: 0.8,
            texture_tint: white,
            emission_color: NativeVec3 {
                x: 1.0,
                y: 0.5,
                z: 0.0,
            },
            emission_intensity: 3.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            unlit,
            emission_map: NativeRenderResourceReference {
                value: emission_map.value,
            },
            occlusion_map: NativeRenderResourceReference {
                value: occlusion_map.value,
            },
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
    let none = NativeRenderResourceHandle::default();
    let plain = material_descriptor(
        "material/plain".to_owned(),
        request(false, none, none),
        resources,
    )
    .unwrap()
    .0;
    assert!(!plain.unlit && plain.emission_map.is_none() && plain.occlusion_map.is_none());

    let mapped = material_descriptor(
        "material/mapped".to_owned(),
        request(true, colour.handle, data.handle),
        resources,
    )
    .unwrap()
    .0;
    assert!(mapped.unlit);
    let emission = mapped.emission_map.as_ref().expect("emission map");
    let occlusion = mapped.occlusion_map.as_ref().expect("occlusion map");
    assert!(
        occlusion.texture.ends_with("-linear"),
        "{}",
        occlusion.texture
    );
    assert_ne!(
        emission.texture, occlusion.texture,
        "one PNG, two colour spaces"
    );
    let textures = texture_descriptors_for_material(&mapped, resources).unwrap();
    assert_eq!(
        textures.len(),
        2,
        "both maps are retained with the material"
    );

    let refused = material_descriptor(
        "material/colour-occlusion".to_owned(),
        request(false, none, colour.handle),
        resources,
    )
    .unwrap_err();
    assert_eq!(
        refused.code(),
        "CSHARP_MATERIAL_OCCLUSION_MAP",
        "occlusion maps are data"
    );
    let refused = material_descriptor(
        "material/unknown-emission".to_owned(),
        request(false, NativeRenderResourceHandle { value: 999 }, none),
        resources,
    )
    .unwrap_err();
    assert_eq!(refused.code(), "CSHARP_MATERIAL_EMISSION_MAP");

    // A packed occlusion, roughness, metalness map takes the occlusion
    // slot with the strength; 0 means full strength; it excludes a plain
    // occlusion map and must be data too.
    let orm = |occlusion_map: NativeRenderResourceHandle, strength: f32| NativeMaterialRequest {
        orm_map: NativeRenderResourceReference {
            value: data.handle.value,
        },
        occlusion_strength: strength,
        flat_shading: false,
        wind_bend: 0.0,
        wind_flutter: 0.0,
        wind_bow: 0.0,
        water: Default::default(),
        translucent_shadow: false,
        screen_reflection: 0.0,
        foliage: Default::default(),
        ..request(false, none, occlusion_map)
    };
    let packed = material_descriptor("material/orm".to_owned(), orm(none, 0.5), resources)
        .unwrap()
        .0;
    let map = packed.occlusion_map.as_ref().expect("orm map");
    assert!(map.roughness_metalness && map.strength == 0.5 && map.texture.ends_with("-linear"));
    let full = material_descriptor("material/orm-full".to_owned(), orm(none, 0.0), resources)
        .unwrap()
        .0;
    assert_eq!(full.occlusion_map.as_ref().unwrap().strength, 1.0);
    // Both maps draw with the occlusion map, with a warning.
    let (both, perceived) =
        material_descriptor("material/both".to_owned(), orm(data.handle, 1.0), resources).unwrap();
    assert!(!both.occlusion_map.as_ref().unwrap().roughness_metalness);
    assert!(perceived.is_some());
    let refused = material_descriptor(
        "material/orm-colour".to_owned(),
        NativeMaterialRequest {
            orm_map: NativeRenderResourceReference {
                value: colour.handle.value,
            },
            ..request(false, none, none)
        },
        resources,
    )
    .unwrap_err();
    assert_eq!(refused.code(), "CSHARP_MATERIAL_ORM_MAP");
}

#[test]
fn material_replacement_succeeds_and_an_invalid_one_keeps_the_prior_material() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let color = NativeColor {
        r: 0.2,
        g: 0.4,
        b: 0.6,
        a: 1.0,
    };
    let request = NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color,
        texture: NativeRenderResourceReference { value: 0 },
        roughness: 0.5,
        texture_tint: color,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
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
    };
    let original = bridge.create_material(request).expect("material");
    let replacement = bridge
        .replace_material(NativeMaterialUpdateRequest {
            material: original,
            replacement: request,
        })
        .expect("an identical descriptor is a valid replacement");
    assert_ne!(replacement.value, original.value);
    let state = &bridge.call.state;
    assert!(!state.materials.contains_key(&original.value));
    assert!(state.materials.contains_key(&replacement.value));

    let invalid = NativeMaterialRequest {
        texture: NativeRenderResourceReference { value: 99 },
        ..request
    };
    bridge
        .replace_material(NativeMaterialUpdateRequest {
            material: replacement,
            replacement: invalid,
        })
        .expect_err("an unknown texture is refused");
    let state = &bridge.call.state;
    assert!(state.materials.contains_key(&replacement.value));
}

#[test]
fn material_metalness_and_hdr_colours_reach_the_descriptor_and_nan_is_refused() {
    let color = NativeColor {
        r: 1.0,
        g: 0.75,
        b: 0.3,
        a: 1.0,
    };
    let metal = NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color,
        texture: NativeRenderResourceReference { value: 0 },
        roughness: 0.35,
        texture_tint: color,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 1.0,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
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
    };
    let resources = RenderResourceRegistry::default();
    let descriptor = material_descriptor("material/metal".to_owned(), metal, &resources)
        .expect("metal material")
        .0;
    assert_eq!(descriptor.metalness, 1.0);
    assert!(
        !descriptor.keep_dry,
        "a material wets with the scene by default"
    );
    let dry = material_descriptor(
        "material/dry".to_owned(),
        NativeMaterialRequest {
            keep_dry: true,
            sinks_under_snow: true,
            ..metal
        },
        &resources,
    )
    .expect("dry material")
    .0;
    assert!(dry.keep_dry, "KeepDry reaches the descriptor");
    assert!(
        dry.sinks_under_snow && !descriptor.sinks_under_snow,
        "SinksUnderSnow reaches the descriptor"
    );
    let glossy = material_descriptor(
        "material/glossy".to_owned(),
        NativeMaterialRequest {
            screen_reflection: 0.3,
            foliage: Default::default(),
            ..metal
        },
        &resources,
    )
    .expect("glossy material")
    .0;
    assert!(
        glossy.screen_reflection == 0.3 && descriptor.screen_reflection == 0.0,
        "ScreenReflection reaches the descriptor"
    );
    let glass = material_descriptor(
        "material/glass".to_owned(),
        NativeMaterialRequest {
            alpha_mode: NativeMaterialAlphaMode::Blend,
            refraction: 0.65,
            shadow_transmission: NativeVec3 {
                x: 0.9,
                y: 0.2,
                z: 0.3,
            },
            ..metal
        },
        &resources,
    )
    .expect("glass material")
    .0;
    assert_eq!(glass.refraction, 0.65);
    assert_eq!(glass.shadow_transmission, [0.9, 0.2, 0.3]);
    assert_eq!(descriptor.refraction, 0.0);
    assert_eq!(descriptor.shadow_transmission, [0.0; 3]);
    // Above-1 metalness and an HDR tint are a look; the renderer takes
    // metalness at most 1 where it shades.
    let hdr = NativeColor {
        r: 1.5,
        g: 2.0,
        b: 0.5,
        a: 1.0,
    };
    let over = material_descriptor(
        "material/over".to_owned(),
        NativeMaterialRequest {
            metalness: 1.5,
            texture_tint: hdr,
            ..metal
        },
        &resources,
    )
    .expect("bright metal")
    .0;
    assert_eq!(over.metalness, 1.5);
    assert_eq!(over.texture_tint, [1.5, 2.0, 0.5, 1.0]);
    // An alpha over 1 is drawn as given, with a warning.
    let (_, perceived) = material_descriptor(
        "material/over-alpha".to_owned(),
        NativeMaterialRequest {
            texture_tint: NativeColor { a: 1.5, ..hdr },
            ..metal
        },
        &resources,
    )
    .expect("an alpha over 1");
    assert!(perceived.is_some());
    // A mask cutoff outside 0 to 1 is drawn as given, with a warning.
    let (wide, perceived) = material_descriptor(
        "material/wide-cutoff".to_owned(),
        NativeMaterialRequest {
            alpha_mode: NativeMaterialAlphaMode::Mask,
            alpha_cutoff: 1.5,
            ..metal
        },
        &resources,
    )
    .expect("a cutoff over 1");
    assert_eq!(
        wide.alpha_mode,
        render_model::MaterialAlphaModeDescriptor::Mask { cutoff: 1.5 }
    );
    assert!(perceived.is_some());
    for refused in [
        NativeMaterialRequest {
            metalness: f32::NAN,
            ..metal
        },
        // A non-finite cutoff would reach the frame diffs, which a scene
        // snapshot writes as null and cannot read back.
        NativeMaterialRequest {
            alpha_mode: NativeMaterialAlphaMode::Mask,
            alpha_cutoff: f32::NAN,
            ..metal
        },
        NativeMaterialRequest {
            alpha_mode: NativeMaterialAlphaMode::Mask,
            alpha_cutoff: f32::INFINITY,
            ..metal
        },
        NativeMaterialRequest {
            texture_tint: NativeColor {
                a: f32::INFINITY,
                ..hdr
            },
            ..metal
        },
    ] {
        let error =
            material_descriptor("material/bad".to_owned(), refused, &resources).unwrap_err();
        assert_eq!(error.code(), "CSHARP_MATERIAL");
    }
}

#[test]
fn material_texture_repeat_and_stochastic_tiling_reach_the_descriptor() {
    let color = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let plain = NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 4.0,
        color,
        texture: NativeRenderResourceReference { value: 0 },
        roughness: 0.9,
        texture_tint: color,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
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
    };
    let resources = RenderResourceRegistry::default();
    let descriptor = material_descriptor("material/plain".to_owned(), plain, &resources)
        .expect("plain material")
        .0;
    assert_eq!(
        descriptor.texture_transform, None,
        "a zero scale repeats once"
    );
    assert_eq!(descriptor.stochastic_tiling, None);
    let floor = NativeMaterialRequest {
        texture_scale: NativeVec2 {
            x: 1.0 / 3.0,
            y: 0.0,
        },
        texture_offset: NativeVec2 { x: 0.5, y: 0.25 },
        stochastic_tiling: 6.0,
        ..plain
    };
    let descriptor = material_descriptor("material/floor".to_owned(), floor, &resources)
        .expect("floor material")
        .0;
    assert_eq!(
        descriptor.texture_transform,
        Some(render_model::MaterialTextureTransformDescriptor {
            scale: [1.0 / 3.0, 1.0],
            offset: [0.5, 0.25],
        })
    );
    assert_eq!(
        descriptor.stochastic_tiling,
        Some(render_model::MaterialStochasticTilingDescriptor { contrast: 6.0 })
    );
    // A contrast under 1 is drawn as given; a negative one would raise a
    // zero weight to a negative power.
    let (soft, perceived) = material_descriptor(
        "material/soft".to_owned(),
        NativeMaterialRequest {
            stochastic_tiling: 0.5,
            ..floor
        },
        &resources,
    )
    .expect("a soft contrast");
    assert_eq!(soft.stochastic_tiling.unwrap().contrast, 0.5);
    assert!(perceived.is_some());
    let error = material_descriptor(
        "material/negative".to_owned(),
        NativeMaterialRequest {
            stochastic_tiling: -1.0,
            ..floor
        },
        &resources,
    )
    .unwrap_err();
    assert_eq!(error.code(), "CSHARP_MATERIAL");
}

#[test]
fn normal_maps_are_linear_textures_retained_beside_the_base_texture() {
    let mut content = BTreeMap::new();
    content.insert("stone.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.begin_call();
    let colour = bridge
        .open_resource(&resource_request("stone.png"))
        .unwrap();
    let mut data_request = resource_request("stone.png");
    data_request.color_space = NativeTextureColorSpace::Linear;
    let data = bridge.open_resource(&data_request).unwrap();
    assert_ne!(colour.handle, data.handle, "one PNG, two colour spaces");
    let resources = &bridge.call.state.render_resources;
    let linear = resources
        .get(data.handle.value)
        .and_then(CsharpRenderResource::texture)
        .and_then(|texture| texture.payload.as_ref())
        .map(|payload| payload.color_space);
    assert_eq!(linear, Some(render_model::TextureColorSpace::Linear));

    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let request = |normal_map: NativeRenderResourceHandle| NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color: white,
        texture: NativeRenderResourceReference {
            value: colour.handle.value,
        },
        roughness: 0.8,
        texture_tint: white,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: NativeRenderResourceReference {
            value: normal_map.value,
        },
        normal_scale: 0.5,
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
    };
    let refused = material_descriptor("material/a".to_owned(), request(colour.handle), resources)
        .unwrap_err();
    assert_eq!(refused.code(), "CSHARP_MATERIAL_NORMAL_MAP");
    let descriptor = material_descriptor("material/b".to_owned(), request(data.handle), resources)
        .unwrap()
        .0;
    let map = descriptor.normal_map.as_ref().expect("normal map");
    assert_eq!(map.scale, 0.5);
    let textures = texture_descriptors_for_material(&descriptor, resources).unwrap();
    assert_eq!(textures.len(), 2);
    assert_eq!(textures[1].id, map.texture);
    assert!(map.texture.ends_with("-linear"));
}

#[test]
fn product_shaders_open_without_composing_and_are_retained_with_their_materials() {
    const TINT: &str = "#import rusty::types::Surface
#import rusty::material::material
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface) * material.parameters[0];
}
";
    let mut content = BTreeMap::new();
    content.insert(
        "shaders/tint.wgsl".to_owned(),
        crate::ContentBytes::from(TINT.as_bytes()),
    );
    content.insert(
        "shaders/broken.wgsl".to_owned(),
        crate::ContentBytes::from(
            TINT.replace("standard_shade(surface)", "missing")
                .as_bytes(),
        ),
    );
    content.insert(
        "shaders/binary.wgsl".to_owned(),
        crate::ContentBytes::from(&[0xff_u8, 0xfe, 0x00][..]),
    );
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.begin_call();
    // Composed where it draws, by the renderer, which names the file and
    // line of an error; opening it only reads it.
    let broken = bridge
        .open_resource(&resource_request("shaders/broken.wgsl"))
        .unwrap();
    assert_eq!(broken.kind, NativeRenderResourceKind::Shader);
    let refused = bridge
        .open_resource(&resource_request("shaders/binary.wgsl"))
        .unwrap_err();
    assert_eq!(refused.code(), "CSHARP_SHADER");
    let shader = bridge
        .open_resource(&resource_request("shaders/tint.wgsl"))
        .unwrap();
    assert_eq!(shader.kind, NativeRenderResourceKind::Shader);

    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let parameter = csharp_engine_abi::NativeVec4 {
        x: 1.0,
        y: 0.5,
        z: 0.25,
        w: 1.0,
    };
    let request = |displacement_bound: f32| NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        color: white,
        texture: NativeRenderResourceReference::default(),
        roughness: 0.8,
        texture_tint: white,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
        triplanar_sharpness: 0.0,
        shader: csharp_engine_abi::NativeMaterialShader {
            shader: NativeRenderResourceReference {
                value: shader.handle.value,
            },
            parameter_0: parameter,
            displacement_bound,
            ..Default::default()
        },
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
    };
    // A non-finite bound grows no box; a negative one is drawn as 0.
    let negative = bridge
        .create_material(request(-1.0))
        .expect("a negative bound");
    for bound in [f32::NAN, f32::INFINITY] {
        assert_eq!(
            bridge.create_material(request(bound)).unwrap_err().code(),
            "CSHARP_MATERIAL"
        );
    }
    let material = bridge.create_material(request(2.5)).unwrap();
    // Its shader compiles with this call's batch once the call ends,
    // whether or not anything draws it yet.
    assert_eq!(bridge.preparation_batch(), 1);
    assert!(bridge.call.reconcile_resources);
    let resources = bridge.call.state.projector.resources();
    let descriptor = resources.materials.last().unwrap();
    let used = descriptor
        .shader
        .as_ref()
        .expect("the material names its shader");
    assert_eq!(used.parameters[0], [1.0, 0.5, 0.25, 1.0]);
    assert_eq!(used.displacement_bound, 2.5);
    assert_eq!(resources.shaders.len(), 1);
    assert_eq!(resources.shaders[0].id, used.shader);
    assert_eq!(resources.shaders[0].path, "shaders/tint.wgsl");
    // Released while its material holds it, the shader stays until the
    // material goes, so the renderer never loses a shader in use.
    bridge.destroy_resource(shader.handle).unwrap();
    assert_eq!(bridge.call.state.projector.resources().shaders.len(), 1);
    bridge.destroy_material(material).unwrap();
    bridge.destroy_material(negative).unwrap();
    bridge.settle_call();
    assert!(bridge.call.state.projector.resources().shaders.is_empty());
}

#[test]
fn shader_keywords_open_variants_and_shader_textures_are_held_by_their_materials() {
    const GLOW: &str = "#import rusty::types::Surface
#import rusty::material::{product_map_a, product_sampler_a}
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
#ifdef GLOW
    return standard_shade(surface) + textureSample(product_map_a, product_sampler_a, surface.uv);
#else
    return standard_shade(surface);
#endif
}
";
    let mut content = BTreeMap::new();
    content.insert(
        "shaders/glow.wgsl".to_owned(),
        crate::ContentBytes::from(GLOW.as_bytes()),
    );
    content.insert("noise.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.begin_call();
    let open = |bridge: &mut RuntimeAppearanceBridge, keywords: &'static str| {
        let mut request = resource_request("shaders/glow.wgsl");
        request.shader_keywords = NativeUtf8Slice {
            bytes: keywords.as_ptr(),
            len: keywords.len(),
        };
        bridge.open_resource(&request)
    };
    let plain = open(&mut bridge, "").unwrap();
    let glow = open(&mut bridge, "GLOW  EXTRA").unwrap();
    assert_ne!(
        plain.handle, glow.handle,
        "a keyword set is its own resource"
    );
    assert_eq!(
        open(&mut bridge, "EXTRA GLOW").unwrap().handle,
        glow.handle,
        "in any order"
    );
    let refused = open(&mut bridge, "NORMAL_MAP").unwrap_err();
    assert_eq!(refused.code(), "CSHARP_SHADER");
    assert_eq!(
        open(&mut bridge, "glow").unwrap_err().code(),
        "CSHARP_SHADER"
    );
    let resources = &bridge.call.state.render_resources;
    let variant = resources.get(glow.handle.value).unwrap().shader().unwrap();
    assert_eq!(variant.keywords, ["EXTRA", "GLOW"]);

    let noise = bridge
        .open_resource(&resource_request("noise.png"))
        .unwrap();
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let request = |texture_a: u64, texture_b: u64| NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        color: white,
        texture: NativeRenderResourceReference::default(),
        roughness: 0.8,
        texture_tint: white,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: NativeRenderResourceReference::default(),
        normal_scale: 1.0,
        triplanar_sharpness: 0.0,
        shader: csharp_engine_abi::NativeMaterialShader {
            shader: NativeRenderResourceReference {
                value: glow.handle.value,
            },
            texture_a: NativeRenderResourceReference { value: texture_a },
            texture_b: NativeRenderResourceReference { value: texture_b },
            ..Default::default()
        },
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
    };
    assert_eq!(
        bridge
            .create_material(request(plain.handle.value, 0))
            .unwrap_err()
            .code(),
        "CSHARP_MATERIAL_SHADER",
        "a shader texture must be a texture"
    );
    let material = bridge
        .create_material(request(noise.handle.value, 0))
        .unwrap();
    let resources = bridge.call.state.projector.resources();
    let used = resources.materials.last().unwrap().shader.clone().unwrap();
    let [Some(noise_id), None] = used.textures else {
        panic!("slot A holds the texture: {:?}", used.textures);
    };
    assert!(resources
        .textures
        .iter()
        .any(|texture| texture.id == noise_id));
    // Each texture keeps its slot: B alone leaves A white.
    let only_b = bridge
        .create_material(request(0, noise.handle.value))
        .unwrap();
    let resources = bridge.call.state.projector.resources();
    let used = resources.materials.last().unwrap().shader.clone().unwrap();
    assert_eq!(used.textures, [None, Some(noise_id)]);
    bridge.destroy_material(only_b).unwrap();
    // Still held by the first material, it outlives its release.
    bridge.destroy_resource(noise.handle).unwrap();
    assert!(bridge.resource(noise.handle.value).is_ok());
    bridge.destroy_material(material).unwrap();
    bridge.settle_call();
    assert!(bridge
        .call
        .state
        .render_resources
        .get(noise.handle.value)
        .is_none());
}

#[test]
fn a_call_naming_an_undefined_material_draws_its_fallback_and_warns() {
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.bind_diagnostics_sink(sink.clone());
    bridge.begin_call();
    let projector = &mut bridge.call.state.projector;
    let mut textured = render_material(
        "material/textured".to_owned(),
        NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
    );
    textured.texture = Some("texture/absent".to_owned());
    projector.resources_mut().materials.push(textured);
    projector.reconcile().expect("not refused");
    bridge.end_call();
    let warnings: Vec<_> = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_APPEARANCE_MISSING_REFERENCE")
        .map(|event| event.message().to_owned())
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("texture/absent") && warnings[0].contains("white"));
}
