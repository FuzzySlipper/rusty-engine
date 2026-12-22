use super::*;

#[test]
fn sprite_atlas_admits_more_frames_than_the_former_cap() {
    // 5,000 frames: past the former 4,096.
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let frames: Vec<_> = (0..5_000_u32)
        .map(|frame_id| NativeSpriteAtlasFrame {
            frame_id,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        })
        .collect();
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    unsafe {
        bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
            texture,
            frames: frames.as_ptr(),
            frames_len: frames.len(),
        })
    }
    .expect("a 5,000-frame atlas");
    bridge.end_call();
}

#[test]
fn a_sprite_batch_is_one_appearance_object_and_draw_over_shared_instances() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    let frames = [4_u32, 7].map(|frame_id| NativeSpriteAtlasFrame {
        frame_id,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    });
    let instances: Vec<_> = (0..10_000_u32)
        .map(|index| NativeSpriteBatchInstance {
            position: NativeVec3 {
                x: (index % 100) as f32,
                y: 0.0,
                z: (index / 100) as f32,
            },
            scale: 1.0 + (index % 3) as f32 * 0.25,
            frame_id: if index % 2 == 0 { 4 } else { 7 },
        })
        .collect();
    let shared = atlas_sprite_request(NativeSpriteAtlasHandle::default(), 4);
    let request = |atlas, instances: &[NativeSpriteBatchInstance]| NativeSpriteBatchRequest {
        atlas,
        instances: instances.as_ptr(),
        instances_len: instances.len(),
        pivot: shared.pivot,
        size: shared.size,
        billboard: NativeBillboardMode::Cylindrical,
        render_order: 0,
        depth: shared.depth,
        tint: shared.tint,
        material: shared.material,
    };
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
            texture,
            frames: frames.as_ptr(),
            frames_len: frames.len(),
        })
    }
    .expect("atlas");
    let batch = unsafe { bridge.create_sprite_batch(&request(atlas, &instances)) }
        .expect("a 10,000-sprite batch");
    // An undefined frame (the whole texture) or a non-positive scale is
    // drawn as given and warned of once.
    let mut wrong = instances[..3].to_vec();
    wrong[2].frame_id = 5;
    for _ in 0..2 {
        unsafe { bridge.create_sprite_batch(&request(atlas, &wrong)) }
            .expect("an undefined frame draws the whole texture");
    }
    wrong[2] = NativeSpriteBatchInstance {
        scale: 0.0,
        ..instances[0]
    };
    unsafe { bridge.create_sprite_batch(&request(atlas, &wrong)) }
        .expect("a zero scale draws nothing");
    assert_eq!(warned(&sink, "CSHARP_SPRITE_ATLAS_FRAME"), 1);
    assert_eq!(warned(&sink, "CSHARP_SPRITE_BATCH"), 1);
    let fact = tests::appearance_fact(batch);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("publish the batch");
    bridge.settle_call();
    let created: Vec<_> = bridge
        .call
        .render_ops()
        .into_iter()
        .filter_map(|op| match op {
            RenderDiff::CreateSpriteBatch { batch, .. } => Some(batch),
            RenderDiff::CreateSprite { .. } => panic!("a batch draws no single sprites"),
            _ => None,
        })
        .collect();
    assert_eq!(created.len(), 1, "one renderer node");
    assert_eq!(created[0].instances.len(), 10_000);
    assert_eq!(created[0].sprite.billboard, BillboardMode::Cylindrical);
    assert_eq!(created[0].instances[1].frame, 7);
    // A few bytes per instance, shared by the catalog and the renderer op.
    assert_eq!(std::mem::size_of::<SpriteBatchInstance>(), 20);
    let identity = &bridge.call.state.appearances[&batch.value];
    let Some(Appearance::SpriteBatch { batch: retained }) =
        bridge.call.state.projector.appearance(identity)
    else {
        panic!("a sprite batch appearance");
    };
    assert!(Arc::ptr_eq(&retained.instances, &created[0].instances));
    bridge.warn_missing_references();
    assert_eq!(bridge.call.state.projector.retained_objects(), 1);

    bridge.begin_call();
    // Released under its batch, which draws white quads until it goes.
    bridge
        .destroy_sprite_atlas(atlas)
        .expect("release the atlas in use");
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("remove the batch");
    bridge.destroy_appearance(batch).expect("dispose the batch");
    bridge.end_call();
}

#[test]
fn sprite_atlas_copies_frames_resolves_readout_and_releases_with_appearance() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let frames = [
        NativeSpriteAtlasFrame {
            frame_id: 7,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 0.5, y: 1.0 },
            has_size: true,
            size: NativeVec2 { x: 16.0, y: 32.0 },
        },
        NativeSpriteAtlasFrame {
            frame_id: 9,
            uv_min: NativeVec2 { x: 0.5, y: 0.0 },
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
    ];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    assert_eq!(
        unsafe {
            bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture: NativeRenderResourceHandle::default(),
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
        }
        .expect_err("zero cannot alias the first admitted texture")
        .code(),
        "CSHARP_RENDER_RESOURCE_HANDLE"
    );
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
            .expect("atlas")
    };
    let sprite = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("atlas sprite");
    assert_eq!(
        bridge.read_sprite(sprite).expect("initial frame").size.x,
        16.0
    );
    bridge
        .set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: sprite,
            frame_id: 9,
        })
        .expect("select second frame");
    let readout = bridge.read_sprite(sprite).expect("selected frame");
    assert_eq!(readout.atlas.value, atlas.value);
    assert_eq!(readout.frame_id, 9);
    assert_eq!(readout.uv_min.x, 0.5);
    assert!(!readout.has_size);
    // Released under its sprite: the sprite's own calls refuse, as the
    // atlas handle is never reused, and the sprite itself still disposes.
    bridge
        .destroy_sprite_atlas(atlas)
        .expect("release the atlas in use");
    assert_eq!(
        bridge.read_sprite(sprite).unwrap_err().code(),
        "CSHARP_SPRITE_ATLAS_HANDLE"
    );
    bridge
        .destroy_appearance(sprite)
        .expect("release sprite lease");
}

#[test]
fn sprite_viewport_updates_retain_valid_placement_and_clear_it_when_disabled() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let frames = [NativeSpriteAtlasFrame {
        frame_id: 7,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: true,
        size: NativeVec2 { x: 16.0, y: 8.0 },
    }];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
            .expect("atlas")
    };
    let sprite = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("atlas sprite");
    bridge
        .set_sprite_viewport(NativeSpriteViewportUpdateRequest {
            appearance: sprite,
            enabled: true,
            minimum: NativeVec2 { x: -0.1, y: 0.0 },
            size: NativeVec2 { x: 0.5, y: 0.25 },
            alignment: NativeVec2 { x: 0.5, y: 0.0 },
            fit: NativeSpriteViewportFit::Contain,
        })
        .expect("valid overscan placement");
    bridge
        .set_sprite_viewport(NativeSpriteViewportUpdateRequest {
            appearance: sprite,
            enabled: true,
            minimum: NativeVec2::default(),
            size: NativeVec2 { x: 0.0, y: 1.0 },
            alignment: NativeVec2::default(),
            fit: NativeSpriteViewportFit::Stretch,
        })
        .expect("a zero size is drawn as given");
    bridge
        .set_sprite_viewport(NativeSpriteViewportUpdateRequest {
            appearance: sprite,
            enabled: false,
            minimum: NativeVec2::default(),
            size: NativeVec2::default(),
            alignment: NativeVec2::default(),
            fit: NativeSpriteViewportFit::Stretch,
        })
        .expect("disabled placement clears the optional fact");
}

#[test]
fn atlas_sprite_failures_leave_the_sprite_and_its_atlas() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    let frames = [NativeSpriteAtlasFrame {
        frame_id: 4,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    }];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
            .expect("atlas")
    };
    let sprite = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 4))
        .expect("atlas sprite");
    // A frame the atlas lacks draws, and reads back, the whole texture.
    bridge
        .set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: sprite,
            frame_id: 99,
        })
        .expect("an unknown frame draws the whole texture");
    let whole = bridge.read_sprite(sprite).expect("whole-texture sprite");
    assert_eq!(
        (whole.frame_id, whole.uv_max.x, whole.has_size),
        (99, 1.0, false)
    );
    bridge
        .set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: sprite,
            frame_id: 4,
        })
        .expect("a known frame");
    // A NaN tint reaches the shaded colour: refused.
    let mut invalid_descriptor = atlas_sprite_request(atlas, 4);
    invalid_descriptor.tint.r = f32::NAN;
    assert_eq!(
        bridge
            .create_sprite_from_atlas(invalid_descriptor)
            .expect_err("invalid descriptor")
            .code(),
        "CSHARP_SPRITE_ATLAS_FRAME"
    );
    let primitive = bridge
        .create_primitive(tests::primitive_request())
        .expect("primitive");
    assert_eq!(
        bridge
            .set_sprite_frame(NativeSpriteFrameUpdateRequest {
                appearance: primitive,
                frame_id: 4,
            })
            .expect_err("wrong appearance kind")
            .code(),
        "CSHARP_SPRITE_ATLAS_APPEARANCE"
    );
    let mut invalid = sprite_request(texture);
    invalid.tint.a = f32::INFINITY;
    assert_eq!(
        bridge
            .create_sprite(invalid)
            .expect_err("an infinite tint is refused")
            .code(),
        "CSHARP_SPRITE_FRAME"
    );
    bridge.destroy_appearance(sprite).expect("released");
    bridge
        .destroy_sprite_atlas(atlas)
        .expect("no sprite holds it");
}

#[test]
fn sprites_retain_selected_sampling_and_typed_material_facts() {
    let mut content = BTreeMap::new();
    content.insert("sprite.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    content.insert("normal.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    content.insert("mask.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    content.insert("glow.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.begin_call();
    let mut sprite_texture_request = resource_request("sprite.png");
    sprite_texture_request.filter = NativeTextureFilter::Linear;
    sprite_texture_request.wrap = NativeTextureWrap::Repeat;
    let sprite_texture = bridge
        .open_resource(&sprite_texture_request)
        .expect("selected sprite texture");
    let normal_texture = bridge
        .open_resource(&resource_request("normal.png"))
        .expect("selected normal texture");
    let tint_mask = bridge
        .open_resource(&resource_request("mask.png"))
        .expect("tint mask texture");
    let emission_map = bridge
        .open_resource(&resource_request("glow.png"))
        .expect("emission map texture");
    let frames = [NativeSpriteAtlasFrame {
        frame_id: 7,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    }];
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture: sprite_texture.handle,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
            .expect("atlas")
    };
    let mut request = atlas_sprite_request(atlas, 7);
    request.material = NativeSpriteMaterialDescriptor {
        lighting: NativeSpriteLightingMode::AuthoredNormal,
        normal_texture: NativeRenderResourceReference {
            value: normal_texture.handle.value,
        },
        depth_texture: NativeRenderResourceReference::default(),
        normal_strength: 1.5,
        normal_bias: 0.1,
        alpha_mode: NativeSpriteAlphaMode::Mask,
        alpha_cutoff: 0.4,
        shadow: NativeSpriteShadowPolicy::CastAndReceive,
        blend: NativeSpriteBlendMode::Alpha,
        softness_metres: 0.0,
        tint_mask: NativeRenderResourceReference {
            value: tint_mask.handle.value,
        },
        emission_color: NativeVec3 {
            x: 1.0,
            y: 0.5,
            z: 0.25,
        },
        emission_intensity: 3.0,
        emission_map: NativeRenderResourceReference {
            value: emission_map.handle.value,
        },
        wind_bend: 0.25,
        wind_whole_texels: true,
        authored_facing: 0.0,
    };
    let appearance = bridge
        .create_sprite_from_atlas(request)
        .expect("typed sprite material");
    let normal_identity = bridge
        .resource(normal_texture.handle.value)
        .unwrap()
        .asset_identity()
        .to_owned();
    let mask_identity = bridge
        .resource(tint_mask.handle.value)
        .unwrap()
        .asset_identity()
        .to_owned();
    let emission_identity = bridge
        .resource(emission_map.handle.value)
        .unwrap()
        .asset_identity()
        .to_owned();
    let resources = bridge.call.state.projector.resources_mut();
    let atlas_texture = resources
        .textures
        .iter()
        .find(|texture| texture.id == "texture/atlas-1")
        .expect("atlas texture");
    assert_eq!(atlas_texture.filter, TextureFilter::Linear);
    assert_eq!(atlas_texture.wrap, TextureWrap::Repeat);
    assert!(
        resources
            .textures
            .iter()
            .any(|texture| texture.id == normal_identity),
        "normal map must be present in the retained resource baseline"
    );
    assert!(
        resources
            .textures
            .iter()
            .any(|texture| texture.id == mask_identity),
        "tint mask must be present in the retained resource baseline"
    );
    assert!(
        resources
            .textures
            .iter()
            .any(|texture| texture.id == emission_identity),
        "emission map must be present in the retained resource baseline"
    );
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.settle_call();
    let mut world = render_presentation::PresentationWorld::default();
    for output in &bridge.call.outputs {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            world.apply(frame.clone()).unwrap();
        }
    }
    let encoded = serde_json::to_string(&world.snapshot().frame).unwrap();
    assert!(encoded.contains("sprite/atlas-1"));
    assert!(encoded.contains("authoredNormal"));
    assert!(encoded.contains("castAndReceive"));
    assert!(encoded.contains(&format!("\"tintMask\":\"{mask_identity}\"")));
    assert!(encoded.contains(&format!("\"emissionMap\":\"{emission_identity}\"")));
    assert!(encoded.contains("\"emissionIntensity\":3.0"));
    assert!(encoded.contains("\"windBend\":0.25"));
    assert!(encoded.contains("\"windWholeTexels\":true"));
    bridge.warn_missing_references();
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
    bridge.destroy_appearance(appearance).unwrap();
    bridge.destroy_sprite_atlas(atlas).unwrap();
    bridge.destroy_resource(sprite_texture.handle).unwrap();
    bridge.destroy_resource(normal_texture.handle).unwrap();
    bridge.destroy_resource(tint_mask.handle).unwrap();
    bridge.destroy_resource(emission_map.handle).unwrap();
    bridge.settle_call();
    for output in &bridge.call.outputs {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            world.apply(frame.clone()).unwrap();
        }
    }
    assert!(
        !world.snapshot().frame.ops.iter().any(|op| matches!(
            op,
            RenderDiff::DefineTexture { .. }
                | RenderDiff::DefineSpriteAtlas { .. }
                | RenderDiff::CreateSprite { .. }
        )),
        "fresh unloaded baseline cannot retain an atlas or either of its texture sources"
    );
}
