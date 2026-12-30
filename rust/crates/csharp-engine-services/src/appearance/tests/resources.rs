use super::*;

/// A one-triangle static mesh document.
fn triangle_mesh_json() -> Vec<u8> {
    let attribute = |name, components| render_model::MeshAttribute {
        name,
        components,
        kind: render_model::MeshAttributeKind::F32,
    };
    serde_json::to_vec(&StaticMeshAsset {
        asset: "mesh/triangle".to_owned(),
        payload: render_model::MeshPayloadDescriptor {
            texture_space: None,
            distance_field: None,
            layout: render_model::MeshBufferLayout {
                vertex_count: 3,
                index_count: 3,
                index_width: render_model::MeshIndexWidth::U32,
                attributes: vec![
                    attribute(render_model::MeshAttributeName::Position, 3),
                    attribute(render_model::MeshAttributeName::Normal, 3),
                ],
            },
            groups: vec![render_model::MeshGroupDescriptor {
                material_slot: 0,
                start: 0,
                count: 3,
            }],
            bounds: render_model::MeshBoundsDescriptor {
                min: [0.0; 3],
                max: [1.0, 1.0, 0.0],
            },
            source: render_model::MeshPayloadSource::Inline {
                positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].into(),
                normals: [0.0_f32, 0.0, 1.0].repeat(3).into(),
                uvs: None,
                colors: None,
                indices: vec![0, 1, 2].into(),
            },
            provenance: render_model::MeshProvenance::StaticAsset,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: false,
            morph: None,
            product_data: None,
            water_bed: None,
            closed_solid: None,
        },
        material_slots: vec![MeshMaterialSlot {
            slot: 0,
            material: "material/triangle".to_owned(),
        }],
        collision: MeshCollisionPolicy::VisualOnly,
        deferred: false,
    })
    .expect("a mesh document")
}

/// An animated mesh opened deferred is imported in the call, so it can
/// be shown and posed at once, and the renderer prepares it with the
/// call's batch: it is defined when the call ends, marked deferred,
/// whether or not anything shows it yet.
#[test]
fn a_deferred_animated_mesh_joins_the_calls_preparation_batch() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "body.glb".to_owned(),
        crate::ContentBytes::from(
            &include_bytes!("../../../../../../fixtures/csharp-joint-attachments/content/body.glb")
                [..],
        ),
    );
    let fresh = || {
        RuntimeAppearanceBridge::over_content(
            RuntimeAppearanceCatalog::default(),
            content_resources.clone(),
        )
    };
    let mut bridge = fresh();
    let path = b"body.glb";
    let open = |bridge: &mut RuntimeAppearanceBridge, deferred| {
        bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                deferred,
            })
            .expect("an animated mesh")
    };
    let defined = |call: &RuntimeAppearanceCall| {
        call.render_ops()
            .into_iter()
            .filter_map(|op| match op {
                RenderDiff::DefineAnimatedMesh { asset } => Some(asset.deferred),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    bridge.begin_call();
    open(&mut bridge, false);
    assert_eq!(bridge.resource_preparation().last_batch, 0);
    bridge.settle_call();
    assert_eq!(
        defined(&bridge.call),
        Vec::<bool>::new(),
        "shown by nothing, not defined"
    );
    bridge.warn_missing_references();

    // An identity already open is that resource, deferred or not.
    let mut bridge = fresh();
    bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
        completed_batch: 0,
        pending: 0,
        failed: 0,
    }));
    bridge.begin_call();
    let mesh = open(&mut bridge, true);
    let joints = bridge
        .read_animation_joints(mesh)
        .expect("its rig, at once");
    assert!(joints.joints_len > 0);
    assert_eq!(bridge.resource_preparation().last_batch, 1);
    bridge.settle_call();
    assert_eq!(defined(&bridge.call), vec![true]);
    bridge.warn_missing_references();
    assert_eq!(bridge.resource_preparation().completed_batch, 0);
    bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
        completed_batch: 1,
        pending: 0,
        failed: 0,
    }));
    assert_eq!(bridge.resource_preparation().completed_batch, 1);
}

#[test]
fn deferred_textures_and_meshes_form_one_preparation_batch_per_call() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert("a.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    content_resources.insert(
        "triangle.json".to_owned(),
        crate::ContentBytes::from(triangle_mesh_json()),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    // Each sampling is its own texture; the same one opened again is the
    // one already open, deferred or not.
    let open_texture = |bridge: &mut RuntimeAppearanceBridge, deferred, wrap| {
        let content = bridge.content_path("a.png").expect("content");
        bridge
            .admit_resource(
                content,
                NativeTextureFilter::Nearest,
                wrap,
                NativeTextureColorSpace::Srgb,
                &[],
                deferred,
            )
            .expect("a texture")
            .handle
    };
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };

    // A call opening nothing deferred numbers no batch.
    bridge.begin_call();
    open_texture(&mut bridge, false, NativeTextureWrap::Clamp);
    assert_eq!(bridge.resource_preparation().last_batch, 0);
    bridge.end_call();

    // Without a renderer nothing prepares them, so nothing waits.
    bridge.begin_call();
    let mesh = bridge.content_path("triangle.json").expect("content");
    bridge
        .admit_static_mesh(mesh, white, true)
        .expect("a static mesh");
    let mesh = bridge.content_path("triangle.json").expect("content");
    bridge
        .admit_static_mesh(mesh, white, true)
        .expect("a static mesh");
    assert_eq!(
        bridge.resource_preparation(),
        csharp_engine_abi::NativeResourcePreparationReadout {
            completed_batch: 1,
            last_batch: 1,
            ..Default::default()
        }
    );
    let deferred_meshes = bridge
        .call
        .state
        .projector
        .resources()
        .static_meshes
        .iter()
        .filter(|asset| asset.deferred)
        .count();
    assert_eq!(deferred_meshes, 2);
    bridge.end_call();

    // A renderer reports how far it is; a call that defers joins the
    // next batch, once however much it opens.
    bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
        completed_batch: 0,
        pending: 2,
        failed: 0,
    }));
    bridge.begin_call();
    let texture = open_texture(&mut bridge, true, NativeTextureWrap::Repeat);
    assert!(
        bridge
            .resource(texture.value)
            .expect("the texture")
            .texture()
            .is_some_and(|texture| texture.deferred),
        "a texture opened deferred is prepared off the update"
    );
    let mesh = bridge.content_path("triangle.json").expect("content");
    bridge
        .admit_static_mesh(mesh, white, true)
        .expect("a static mesh");
    assert_eq!(
        bridge.resource_preparation(),
        csharp_engine_abi::NativeResourcePreparationReadout {
            completed_batch: 0,
            last_batch: 2,
            pending_resources: 2,
            failed_resources: 0,
        }
    );
    bridge.end_call();
    assert_eq!(bridge.preparation_batch(), 2);
}

/// The renderer makes a new object's pipelines on its workers, so the
/// call publishing one is a preparation batch; a call moving it is not.
#[test]
fn a_call_that_publishes_a_new_object_joins_a_preparation_batch() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.begin_call();
    let cube = bridge.create_primitive(primitive_request()).unwrap();
    assert_eq!(bridge.preparation_batch(), 0, "an appearance draws nothing");
    let mut fact = appearance_fact(cube);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("a snapshot");
    assert_eq!(bridge.preparation_batch(), 1);
    bridge.end_call();

    bridge.begin_call();
    fact.transform.translation.x += 1.0;
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("a snapshot");
    assert_eq!(bridge.preparation_batch(), 1);
    bridge.end_call();

    // The batch is drawn once the renderer has made its pipelines, and
    // stays drawn: a renderer that reports less afterwards (one
    // rebuilt, making the world's pipelines again) takes nothing back.
    let report = |completed_batch, pending| {
        Some(crate::RendererPreparation {
            completed_batch,
            pending,
            failed: 0,
        })
    };
    bridge.ingest_renderer_preparation(report(0, 3));
    assert_eq!(bridge.resource_preparation().completed_batch, 0);
    bridge.ingest_renderer_preparation(report(1, 0));
    assert_eq!(bridge.resource_preparation().completed_batch, 1);
    bridge.ingest_renderer_preparation(report(0, 3));
    assert_eq!(bridge.resource_preparation().completed_batch, 1);
}

#[test]
fn reopened_content_resources_realize_without_rehashing() {
    const TEXTURE: &str = "textures/ß #1 ткань.png";
    const MESH: &str = "meshes/треугольник.rstatmsh";
    let mesh = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures/csharp-static-mesh/triangle.rstatmsh"),
    )
    .unwrap();
    let content = crate::content::RuntimeContentBridge::new(BTreeMap::from([
        (TEXTURE.to_owned(), crate::ContentBytes::from(RGBA_PNG)),
        (MESH.to_owned(), crate::ContentBytes::from(mesh)),
    ]));
    let content = Box::new(content);
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    bridge.bind_content(&content);
    bridge.begin_call();
    let first = bridge.open_resource(&resource_request(TEXTURE)).unwrap();
    let again = bridge.open_resource(&resource_request(TEXTURE)).unwrap();
    let mut repeat = resource_request(TEXTURE);
    repeat.wrap = NativeTextureWrap::Repeat;
    let repeat = bridge.open_resource(&repeat).unwrap();
    assert_eq!(first.handle, again.handle);
    assert_ne!(first.handle, repeat.handle);
    assert_eq!(
        [first.byte_length, repeat.byte_length],
        [RGBA_PNG.len() as u32; 2]
    );
    // A reloaded body is new content with its own identity, read afresh.
    const TILES: &[u8] =
        include_bytes!("../../../../../../fixtures/csharp-voxel-atlases/content/tiles.png");
    let mut content = content;
    content.reload(BTreeMap::from([(
        TEXTURE.to_owned(),
        crate::ContentBytes::from(TILES),
    )]));
    let reloaded = bridge.open_resource(&resource_request(TEXTURE)).unwrap();
    assert_ne!(reloaded.handle, first.handle);
    let reloaded = bridge
        .resource(reloaded.handle.value)
        .unwrap()
        .texture()
        .unwrap();
    assert_eq!((reloaded.width, reloaded.height), (4, 2));
    let frame = NativeSpriteAtlasFrame {
        frame_id: 0,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 0.5, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    };
    unsafe {
        bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
            texture: first.handle,
            frames: &frame,
            frames_len: 1,
        })
    }
    .unwrap();
    let material = |texture: NativeRenderResourceHandle| NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        texture: NativeRenderResourceReference {
            value: texture.value,
        },
        roughness: 1.0,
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
    };
    for texture in [first.handle, first.handle, repeat.handle] {
        bridge.create_material(material(texture)).unwrap();
    }
    let texture_ids = {
        let state = &bridge.call.state;
        [first.handle, repeat.handle].map(|handle| {
            state
                .render_resources
                .get(handle.value)
                .unwrap()
                .asset_identity()
                .to_owned()
        })
    };
    let resources = bridge.call.state.projector.resources();
    for id in &texture_ids {
        let texture = resources.textures.get(id).expect("material texture");
        assert_eq!((texture.width, texture.height), (2, 1));
    }
    // A binary static mesh is admitted from its descriptor, named by the
    // file's content identity (hashed once), and draws from the same body.
    let mesh_request = NativeStaticMeshContentAppearanceRequest {
        path: NativeUtf8Slice {
            bytes: MESH.as_ptr(),
            len: MESH.len(),
        },
        color: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
    };
    for _ in 0..2 {
        bridge
            .create_static_mesh_from_content(&mesh_request)
            .unwrap();
    }
    let state = &bridge.call.state;
    let meshes = state
        .render_resources
        .iter()
        .filter(|resource| resource.kind() == CsharpRenderResourceKind::Mesh)
        .collect::<Vec<_>>();
    assert_eq!(meshes.len(), 1);
    let asset = state
        .projector
        .resources()
        .static_meshes
        .iter()
        .last()
        .unwrap();
    let streams = render_model::decode_mesh_resource_payload(&asset.payload, meshes[0].bytes())
        .expect("the renderer reads the admitted streams");
    let MeshPayloadSource::Inline { indices, .. } = streams.source else {
        unreachable!("decoded streams are inline");
    };
    assert_eq!(indices, [0, 1, 2]);
}

#[test]
fn texture_sampling_variants_share_pixels_but_retain_distinct_handles_and_materials() {
    let mut content = BTreeMap::new();
    content.insert("tiles.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    content.insert("alias.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.begin_call();
    let clamp = bridge
        .open_resource(&resource_request("tiles.png"))
        .unwrap();
    let mut repeat_request = resource_request("tiles.png");
    repeat_request.wrap = NativeTextureWrap::Repeat;
    let repeat = bridge.open_resource(&repeat_request).unwrap();
    let mut linear_request = repeat_request;
    linear_request.filter = NativeTextureFilter::Linear;
    let linear = bridge.open_resource(&linear_request).unwrap();
    assert_ne!(clamp.handle, repeat.handle);
    assert_ne!(repeat.handle, linear.handle);
    for path in ["tiles.png", "alias.png"] {
        let mut alias = resource_request(path);
        alias.wrap = NativeTextureWrap::Repeat;
        assert_eq!(bridge.open_resource(&alias).unwrap().handle, repeat.handle);
        assert_eq!(
            bridge
                .open_resource(&resource_request(path))
                .unwrap()
                .handle,
            clamp.handle
        );
    }
    let clamp_resource = bridge.resource(clamp.handle.value).unwrap();
    let repeat_resource = bridge.resource(repeat.handle.value).unwrap();
    assert_eq!(clamp_resource.resource(), repeat_resource.resource());
    assert_eq!(clamp_resource.identity(), repeat_resource.identity());
    assert_ne!(
        clamp_resource.asset_identity(),
        repeat_resource.asset_identity()
    );
    assert_eq!(clamp_resource.texture().unwrap().wrap, TextureWrap::Clamp);
    assert_eq!(repeat_resource.texture().unwrap().wrap, TextureWrap::Repeat);
    assert_eq!(
        bridge
            .resource(linear.handle.value)
            .unwrap()
            .texture()
            .unwrap()
            .filter,
        TextureFilter::Linear
    );
    for resource in [clamp, repeat, linear] {
        bridge
            .create_material(NativeMaterialRequest {
                texture_scale: NativeVec2::default(),
                texture_offset: NativeVec2::default(),
                stochastic_tiling: 0.0,
                shader: Default::default(),
                triplanar_sharpness: 0.0,
                color: NativeColor {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                texture: NativeRenderResourceReference {
                    value: resource.handle.value,
                },
                roughness: 1.0,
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
            .unwrap();
    }
    let resources = bridge.call.state.projector.resources_mut();
    assert_eq!(resources.textures.len(), 3);
    assert_eq!(
        resources
            .textures
            .iter()
            .filter(|texture| texture.wrap == TextureWrap::Clamp)
            .count(),
        1
    );
    assert_eq!(
        resources
            .textures
            .iter()
            .filter(|texture| texture.wrap == TextureWrap::Repeat)
            .count(),
        2
    );
}

#[test]
fn colours_and_content_slots_are_admitted_by_the_call_that_supplies_them() {
    // The projection retains admitted values as they are, so the call
    // that supplies a colour refuses it. A content group whose slot
    // names no material is admitted, and draws with the lit fallback.
    let mut unbound = triangle_mesh_document();
    unbound.payload.groups[0].material_slot = 1;
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "mesh.json".to_owned(),
        crate::ContentBytes::from(
            serde_json::to_vec(&triangle_mesh_document()).expect("mesh JSON"),
        ),
    );
    content_resources.insert(
        "unbound.json".to_owned(),
        crate::ContentBytes::from(serde_json::to_vec(&unbound).expect("mesh JSON")),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
    bridge.begin_call();
    let invalid = NativeColor {
        r: f32::NAN,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    let primitive = bridge.create_primitive(NativePrimitiveAppearanceRequest {
        color: invalid,
        ..primitive_request()
    });
    assert_eq!(primitive.unwrap_err().code(), "CSHARP_PRIMITIVE_COLOR");
    let mesh = bridge.create_static_mesh_from_content(&NativeStaticMeshContentAppearanceRequest {
        color: NativeColor {
            r: f32::INFINITY,
            ..invalid
        },
        ..mesh_content_request()
    });
    assert_eq!(mesh.unwrap_err().code(), "CSHARP_STATIC_MESH_COLOR");
    // A refused content mesh retains nothing.
    let state = &bridge.call.state;
    assert_eq!(state.render_resources.iter().count(), 0);
    assert!(state.projector.resources().static_meshes.is_empty());

    let primitive = bridge.create_primitive(primitive_request()).unwrap();
    let mesh = bridge
        .create_static_mesh_from_content(&mesh_content_request())
        .unwrap();
    let unbound = bridge
        .create_static_mesh_from_content(&NativeStaticMeshContentAppearanceRequest {
            path: NativeUtf8Slice {
                bytes: b"unbound.json".as_ptr(),
                len: b"unbound.json".len(),
            },
            ..mesh_content_request()
        })
        .expect("an unbound group slot is admitted");
    let mut facts = [
        appearance_fact(primitive),
        appearance_fact(mesh),
        appearance_fact(unbound),
    ];
    facts[1].object_id = 8;
    facts[2].object_id = 9;
    unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.expect("admitted values");
}

#[test]
fn a_call_reconciles_the_resources_it_changed_not_the_whole_catalog() {
    // #9809: every call that changed resources used to validate and diff
    // the whole renderer catalog, so a content mesh created, or disposed,
    // per call took O(N) each. A call is timed on catalogs 8× apart: alike
    // when it touches what it changed, 8× when it passes over the catalog.
    // Windows of the same calls alternate between the two catalogs and
    // the quickest of each is compared, so the tests running beside this
    // one slow both alike (#11598: timing a whole pass of each size, one
    // after the other, failed one full-suite run in three to six).
    const SMALL: usize = 1_000;
    const LARGE: usize = 8_000;
    const CALLS: usize = 100;
    const ROUNDS: usize = 5;
    /// Linear is 1×; a pass over the catalog per call is 8×.
    const BOUND: u32 = 4;
    struct Catalog {
        bridge: RuntimeAppearanceBridge,
        published: Vec<(u64, NativeAppearanceHandle)>,
        next: u64,
    }
    impl Catalog {
        fn new(count: usize) -> Self {
            let mut content_resources = BTreeMap::new();
            content_resources.insert(
                "mesh.json".to_owned(),
                crate::ContentBytes::from(
                    serde_json::to_vec(&triangle_mesh_document()).expect("mesh JSON"),
                ),
            );
            let mut catalog = Self {
                bridge: RuntimeAppearanceBridge::over_content(
                    RuntimeAppearanceCatalog::default(),
                    content_resources,
                ),
                published: Vec::with_capacity(count + CALLS),
                next: 1,
            };
            for _ in 0..count {
                catalog.create();
            }
            catalog
        }

        /// One call creating a content mesh and publishing an object
        /// drawing it.
        fn create(&mut self) {
            self.bridge.begin_call();
            let mesh = self
                .bridge
                .create_static_mesh_from_content(&mesh_content_request())
                .expect("mesh");
            let fact = NativeAppearanceFact {
                object_id: self.next,
                ..appearance_fact(mesh)
            };
            self.next += 1;
            self.bridge
                .stage_changes(&[fact], Some(&[]), &BTreeMap::new())
                .expect("publish the mesh");
            self.bridge.end_call();
            self.published.push((fact.object_id, mesh));
        }

        /// One call removing the newest object and disposing its mesh.
        fn dispose(&mut self) {
            let (object, mesh) = self.published.pop().expect("a published object");
            self.bridge.begin_call();
            self.bridge
                .stage_changes(&[], Some(&[object]), &BTreeMap::new())
                .expect("remove the object");
            self.bridge.destroy_appearance(mesh).expect("dispose");
            self.bridge.end_call();
        }

        /// `CALLS` creations and as many disposals, leaving the catalog
        /// its size.
        fn window(&mut self) -> std::time::Duration {
            let started = std::time::Instant::now();
            for _ in 0..CALLS {
                self.create();
            }
            for _ in 0..CALLS {
                self.dispose();
            }
            started.elapsed()
        }
    }

    let (mut small, mut large) = (Catalog::new(SMALL), Catalog::new(LARGE));
    let (mut quickest_small, mut quickest_large) =
        (std::time::Duration::MAX, std::time::Duration::MAX);
    for _ in 0..ROUNDS {
        quickest_small = quickest_small.min(small.window());
        quickest_large = quickest_large.min(large.window());
    }
    assert!(
        quickest_large < quickest_small * BOUND,
        "{CALLS} calls of each kind took {quickest_large:?} on {LARGE} objects, \
         {quickest_small:?} on {SMALL}"
    );
    while !small.published.is_empty() {
        small.dispose();
    }
    let resources = small.bridge.call.state.projector.resources();
    assert!(resources.static_meshes.is_empty() && resources.materials.is_empty());
    assert!(small.bridge.call.state.render_resources.is_empty());
}

#[test]
fn presentation_material_and_animation_calls_read_only_the_resources_they_name() {
    let (mut bridge, appearance, controller) = animated_controller_setup();
    // Many unrelated resources beside the ones the calls name.
    let mut content = BTreeMap::from([("sky.png".to_owned(), crate::ContentBytes::from(RGBA_PNG))]);
    let fonts: Vec<String> = (0..200_u32).map(|n| format!("fonts/{n}.woff2")).collect();
    for (n, path) in fonts.iter().enumerate() {
        let mut bytes = b"wOF2".to_vec();
        bytes.extend_from_slice(&(n as u32).to_le_bytes());
        content.insert(path.clone(), crate::ContentBytes::from(bytes));
    }
    bridge.bind_content(Box::leak(Box::new(
        crate::content::RuntimeContentBridge::new(content),
    )));
    let open = |bridge: &mut RuntimeAppearanceBridge, path: &str| {
        let mut request = resource_request("");
        request.path = NativeUtf8Slice {
            bytes: path.as_ptr(),
            len: path.len(),
        };
        bridge.open_resource(&request).expect("admitted").handle
    };
    let font_handles: Vec<_> = fonts.iter().map(|path| open(&mut bridge, path)).collect();
    let sky = open(&mut bridge, "sky.png");
    let slice = |value: &'static [u8]| NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    };
    let reads = || RESOURCE_INVENTORY_READS.with(std::cell::Cell::get);
    RESOURCE_INVENTORY_READS.with(|count| count.set(0));

    // A billboard naming a texture and a font, then updated.
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let mut billboard = NativePresentationBillboardDescriptor {
        logical_id: 9,
        anchor: NativePresentationAnchor {
            kind: NativePresentationAnchorKind::World,
            position: NativeVec3::default(),
            entity: 0,
            offset: NativeVec3::default(),
        },
        content_kind: NativeBillboardContentKind::Icon,
        localization_key: slice(b"marker"),
        fallback_text: slice(b"Marker"),
        value: slice(b""),
        unit_key: slice(b""),
        fallback_unit: slice(b""),
        texture: NativeRenderResourceReference { value: sky.value },
        font_kind: NativePresentationFontKind::Asset,
        font_asset: NativeRenderResourceReference {
            value: font_handles[150].value,
        },
        font_family: slice(b"ui"),
        height_pixels: 16.0,
        color: white,
        background: NativeColor::default(),
        max_distance: 100.0,
        layer: NativePresentationBillboardLayer::AlwaysOnTop,
        visible: true,
    };
    let owner = bridge
        .presentation_create_billboard(&billboard)
        .expect("icon billboard");
    billboard.height_pixels = 24.0;
    bridge
        .presentation_update_billboard(owner, &billboard)
        .expect("billboard update");

    // An emitter and an emission drawing the texture as a sprite.
    let size_curve = [
        NativePresentationParticleScalarKey {
            age: 0.0,
            value: 1.0,
        },
        NativePresentationParticleScalarKey {
            age: 1.0,
            value: 0.0,
        },
    ];
    let color_curve = [
        NativePresentationParticleColorKey {
            age: 0.0,
            color: white,
        },
        NativePresentationParticleColorKey {
            age: 1.0,
            color: white,
        },
    ];
    let particles = NativePresentationParticleDescriptor {
        logical_id: 31,
        signal_id: slice(b"sparks"),
        anchor: billboard.anchor,
        visual: NativePresentationParticleVisual::Billboard,
        size_mode: Default::default(),
        blend: Default::default(),
        softness_metres: 0.0,
        backdrop: false,
        motion: Default::default(),
        meets_world: false,
        places: 0,
        scaled_by_places: false,
        lit: false,
        sprite: NativeRenderResourceReference { value: sky.value },
        sprite_frame_count: 1,
        rate_per_second: 1.0,
        burst_count: 2,
        lifetime_min_seconds: 0.1,
        lifetime_max_seconds: 1.0,
        velocity_min: NativeVec3::default(),
        velocity_max: NativeVec3::default(),
        acceleration: NativeVec3::default(),
        size_curve: size_curve.as_ptr(),
        size_curve_len: size_curve.len(),
        color_curve: color_curve.as_ptr(),
        color_curve_len: color_curve.len(),
        flipbook_frames_per_second: 0.0,
        seed: 7,
        max_particles: 8,
        visible: true,
        has_collision: false,
        collision: inert_particle_collision(),
        collision_volumes: std::ptr::null(),
        collision_volumes_len: 0,
    };
    bridge
        .presentation_create_emitter(&particles)
        .expect("sprite emitter");
    bridge
        .presentation_emit_particles(slice(b"burst"), &particles)
        .expect("sprite emission");

    // A textured material, updated and replaced.
    let material_request = |roughness: f32| NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color: white,
        texture: NativeRenderResourceReference { value: sky.value },
        roughness,
        texture_tint: white,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Opaque,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: Default::default(),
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
    let material = bridge.create_material(material_request(0.5)).unwrap();
    bridge
        .update_material(NativeMaterialUpdateRequest {
            material,
            replacement: material_request(0.6),
        })
        .unwrap();
    bridge
        .replace_material(NativeMaterialUpdateRequest {
            material,
            replacement: material_request(0.7),
        })
        .unwrap();

    // The controller's target, published again unchanged.
    let fact = appearance_fact(appearance);
    for _ in 0..3 {
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("snapshot");
    }
    bridge.read_animation_controller(controller).unwrap();
    bridge.read_animation().unwrap();

    // Direct playback names one of the instance mesh's clips.
    let direct = bridge
        .create_animation_instance(NativeAnimationInstanceRequest {
            appearance,
            object_id: 8,
        })
        .unwrap();
    let play = |clip: &'static [u8]| NativeAnimationPlaybackRequest {
        instance: direct,
        kind: NativeAnimationPlaybackKind::Play,
        clip: slice(clip),
        loop_mode: NativeAnimationLoopMode::Repeat,
        speed: 1.0,
        weight: 1.0,
        restart: false,
        fade_seconds: 0.0,
        has_fade: false,
        normalized_time: 0.0,
    };
    bridge.set_animation_playback(&play(b"idle")).unwrap();
    assert_eq!(
        bridge
            .set_animation_playback(&play(b"no-such-clip"))
            .unwrap_err()
            .code(),
        "CSHARP_ANIMATION_CLIP"
    );

    // Renderer byte requests resolve by identity.
    let resources = &bridge.call.state.render_resources;
    let texture = resources.get(sky.value).unwrap();
    assert_eq!(
        resources
            .by_identity(texture.resource())
            .map(CsharpRenderResource::resource),
        Some(texture.resource())
    );
    assert_eq!(reads(), 0, "no call read the whole resource inventory");
}
