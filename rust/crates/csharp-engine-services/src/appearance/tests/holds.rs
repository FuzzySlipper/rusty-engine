use super::*;

/// Only the call that releases a live appearance warns about what still
/// uses it: a replacement's old handle, disposed again, does not.
#[test]
fn an_appearance_released_under_a_scatter_warns_once() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    bridge.begin_call();
    let appearance = bridge
        .create_primitive(tests::primitive_request())
        .expect("appearance");
    bridge
        .hold_for_scatter(appearance.value, true)
        .expect("scatter grows it");
    bridge
        .destroy_appearance(appearance)
        .expect("disposed under its scatter");
    bridge.destroy_appearance(appearance).expect("and again");
    let warned = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_SCATTER_APPEARANCE_IN_USE")
        .count();
    assert_eq!(warned, 1);
}

/// An animated body released while shown, with its GLB released after
/// it, stays defined for the objects that still show it: an attached
/// child keeps following its joint through moves and recreation, a
/// fresh world realizes the snapshot, and the mesh goes with the call
/// that stops showing it.
#[test]
fn a_released_body_keeps_its_mesh_for_attached_children_until_unshown() {
    const BODY: &[u8] = include_bytes!(
        "../../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        BTreeMap::from([("body.glb".to_owned(), crate::ContentBytes::from(BODY))]),
    );
    let text = |s: &'static str| NativeUtf8Slice {
        bytes: s.as_ptr(),
        len: s.len(),
    };
    let mut world = render_presentation::PresentationWorld::default();
    fn finish(
        bridge: &mut RuntimeAppearanceBridge,
        world: &mut render_presentation::PresentationWorld,
    ) -> Vec<RenderDiff> {
        bridge.settle_call();
        let mut ops = Vec::new();
        for output in &bridge.call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                ops.extend(frame.ops.iter().cloned());
                world.apply(frame.clone()).unwrap();
            }
        }
        bridge.warn_missing_references();
        ops
    }
    bridge.begin_call();
    let resource = bridge
        .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
            path: text("body.glb"),
            deferred: false,
        })
        .unwrap();
    let body = bridge
        .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
        .unwrap();
    let cube = bridge.create_primitive(primitive_request()).unwrap();
    let mut root = appearance_fact(cube);
    root.object_id = 6;
    let mut body_fact = appearance_fact(body);
    body_fact.has_parent_object = true;
    body_fact.parent_object_id = 6;
    let mut child = appearance_fact(cube);
    child.object_id = 8;
    child.has_parent_object = true;
    child.parent_object_id = body_fact.object_id;
    let attachments = [NativeMeshJointAttachment {
        child_object_id: 8,
        joint: text("RightHand"),
    }];
    let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
    let publish = |facts: &[NativeAppearanceFact]| {
        let request = NativeAppearanceChangesRequest {
            upserts: facts.as_ptr(),
            upserts_len: facts.len(),
            removals: std::ptr::null(),
            removals_len: 0,
            attachments: attachments.as_ptr(),
            attachments_len: 1,
        };
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe { publish_appearance_changes(context, &request, &mut receipt) },
            ABI_OK
        );
    };
    publish(&[root, body_fact, child]);
    finish(&mut bridge, &mut world);

    // The body, then its GLB, released while it shows.
    bridge.begin_call();
    bridge.destroy_appearance(body).unwrap();
    bridge.destroy_resource(resource).unwrap();
    let ops = finish(&mut bridge, &mut world);
    assert!(!ops
        .iter()
        .any(|op| matches!(op, RenderDiff::ReleaseAnimatedMesh { .. })));

    // The child moves every update, and the root's layer changes, which
    // recreates the body and its child under it.
    for step in 1..=2 {
        bridge.begin_call();
        child.transform.translation.x = step as f32;
        publish(&[child]);
        finish(&mut bridge, &mut world);
    }
    bridge.begin_call();
    root.layer = NativeRenderLayer::Backdrop;
    unsafe { bridge.stage_snapshot([root, body_fact, child].as_ptr(), 3) }.unwrap();
    let ops = finish(&mut bridge, &mut world);
    assert!(ops.iter().any(|op| matches!(
        op,
        RenderDiff::SetParentJoint { joint: Some(joint), .. } if joint == "RightHand"
    )));
    let mut fresh = render_presentation::PresentationWorld::default();
    fresh
        .apply(world.snapshot().frame)
        .expect("a fresh world realizes the snapshot");

    // Shown no more, the body lets go and the GLB goes with this call.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(&root, 1) }.unwrap();
    let ops = finish(&mut bridge, &mut world);
    assert!(ops
        .iter()
        .any(|op| matches!(op, RenderDiff::ReleaseAnimatedMesh { .. })));
    assert!(bridge.resource(resource.value).is_err());
}

#[test]
fn a_shown_appearance_released_keeps_its_object_and_a_republished_fact_warns_once() {
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    let codes = |code: &str| {
        sink.snapshot()
            .events
            .iter()
            .filter(|event| event.code() == code)
            .count()
    };
    let mut world = render_presentation::PresentationWorld::default();
    let mut finish = |bridge: &mut RuntimeAppearanceBridge| {
        bridge.settle_call();
        let mut ops = Vec::new();
        for output in &bridge.call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                ops.extend(frame.ops.iter().cloned());
                world.apply(frame.clone()).unwrap();
            }
        }
        bridge.warn_missing_references();
        ops
    };
    bridge.begin_call();
    let appearance = bridge.create_primitive(primitive_request()).unwrap();
    let fact = appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    finish(&mut bridge);

    // Released while shown: one warning, and the object stays.
    bridge.begin_call();
    bridge.destroy_appearance(appearance).unwrap();
    assert_eq!(codes("CSHARP_APPEARANCE_IN_USE"), 1);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    let ops = finish(&mut bridge);
    assert!(
        !ops.iter()
            .any(|op| matches!(op, RenderDiff::Destroy { .. })),
        "{ops:?}"
    );
    assert_eq!(codes("CSHARP_APPEARANCE_MISSING_REFERENCE"), 1);
    // Republished every update, the dead handle is not told again; a new
    // object naming it is left out, and told once.
    let fresh = NativeAppearanceFact {
        object_id: 8,
        ..fact
    };
    for _ in 0..2 {
        bridge.begin_call();
        unsafe { bridge.stage_snapshot([fact, fresh].as_ptr(), 2) }.unwrap();
        let ops = finish(&mut bridge);
        assert!(
            !ops.iter().any(|op| matches!(op, RenderDiff::Create { .. })),
            "{ops:?}"
        );
    }
    assert_eq!(codes("CSHARP_APPEARANCE_MISSING_REFERENCE"), 2);
    // Leaving the snapshot removes it.
    bridge.begin_call();
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
    let ops = finish(&mut bridge);
    assert!(
        ops.iter()
            .any(|op| matches!(op, RenderDiff::Destroy { .. })),
        "{ops:?}"
    );

    // Another made in its place is another appearance.
    bridge.begin_call();
    let shown = bridge.create_primitive(primitive_request()).unwrap();
    let fact = appearance_fact(shown);
    unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
    bridge.destroy_appearance(shown).unwrap();
    let replacement = bridge.create_primitive(primitive_request()).unwrap();
    assert_ne!(replacement.value, shown.value);
    assert_eq!(codes("CSHARP_APPEARANCE_IN_USE"), 2);
    finish(&mut bridge);
}

#[test]
fn selected_resources_are_deduplicated_and_create_time_only() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "selected.png".to_owned(),
        crate::ContentBytes::from(RGBA_PNG),
    );
    content_resources.insert(
        "unselected.png".to_owned(),
        crate::ContentBytes::from(&b"not an RGBA PNG"[..]),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );

    bridge.begin_call();
    let selected = bridge
        .open_resource(&resource_request("selected.png"))
        .expect("selected RGBA texture");
    assert_eq!(
        bridge
            .open_resource(&resource_request("selected.png"))
            .expect("reopened resource")
            .handle
            .value,
        selected.handle.value
    );
    assert_eq!(bridge.call.state.render_resources.len(), 1);
    bridge.settle_call();
    bridge.warn_missing_references();

    // A `.png` body the PNG decoder cannot read a header from is trusted
    // content: it opens with an unknown size, and the renderer reports it
    // when it decodes the texture.
    bridge.begin_call();
    let unreadable = bridge
        .open_resource(&resource_request("unselected.png"))
        .expect("trusted content opens");
    let texture = bridge
        .resource(unreadable.handle.value)
        .unwrap()
        .texture()
        .unwrap();
    assert_eq!((texture.width, texture.height), (0, 0));
    assert_eq!(bridge.call.state.render_resources.len(), 2);
}

#[test]
fn render_resource_release_counts_owners_guards_live_materials_and_reopens_fresh_slot() {
    let mut content = BTreeMap::new();
    content.insert(
        "release.png".to_owned(),
        crate::ContentBytes::from(RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());

    bridge.begin_call();
    let first = bridge
        .open_resource(&resource_request("release.png"))
        .unwrap();
    let duplicate = bridge
        .open_resource(&resource_request("release.png"))
        .unwrap();
    assert_eq!(first.handle, duplicate.handle);
    bridge
        .destroy_resource(first.handle)
        .expect("one duplicate owner released");
    assert!(bridge.resource(first.handle.value).is_ok());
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
                value: first.handle.value,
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
    // Released while its material holds it: the caller's ownership ends,
    // and the texture lives on until the material lets go.
    bridge.destroy_resource(first.handle).unwrap();
    assert!(bridge.resource(first.handle.value).is_ok());
    let warnings: Vec<_> = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
        .map(|event| event.message().to_owned())
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("held 1 time(s), first by a live material"));
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
    bridge.settle_call();
    let mut world = render_presentation::PresentationWorld::default();
    for output in &bridge.call.outputs {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            world.apply(frame.clone()).unwrap();
        }
    }
    assert!(world
        .snapshot()
        .frame
        .ops
        .iter()
        .any(|op| matches!(op, RenderDiff::DefineTexture { .. })));
    bridge.warn_missing_references();
    bridge.begin_call();
    bridge
        .destroy_material(NativeMaterialHandle { value: 1 })
        .unwrap();
    // The call that lets go of the last holder frees it.
    bridge.settle_call();
    assert!(bridge
        .call
        .state
        .render_resources
        .get(first.handle.value)
        .is_none());
    for output in &bridge.call.outputs {
        if let RuntimeAppearanceCallOutput::Frame(frame) = output {
            world.apply(frame.clone()).unwrap();
        }
    }
    assert!(
        !world.snapshot().frame.ops.iter().any(|op| matches!(
            op,
            RenderDiff::DefineTexture { .. } | RenderDiff::DefineMaterial { .. }
        )),
        "fresh unloaded baseline has no stale texture or material definition"
    );
    bridge.warn_missing_references();

    bridge.begin_call();
    let reopened = bridge
        .open_resource(&resource_request("release.png"))
        .unwrap();
    assert_ne!(
        reopened.handle, first.handle,
        "released handles stay tombstoned"
    );
}

#[test]
fn material_updates_hold_exactly_the_textures_the_material_names() {
    let mut content = BTreeMap::new();
    content.insert("foam.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    content.insert("glow.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    bridge.begin_call();
    let foam = bridge.open_resource(&resource_request("foam.png")).unwrap();
    let glow = bridge
        .open_resource(&NativeRenderResourceRequest {
            // Sampled differently, so a resource apart from the foam.
            filter: NativeTextureFilter::Linear,
            ..resource_request("glow.png")
        })
        .unwrap();
    assert_ne!(foam.handle, glow.handle);
    let white = NativeColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let water = |foam_texture: u64, emission_map: u64| NativeMaterialRequest {
        texture_scale: NativeVec2::default(),
        texture_offset: NativeVec2::default(),
        stochastic_tiling: 0.0,
        shader: Default::default(),
        triplanar_sharpness: 0.0,
        color: white,
        texture: Default::default(),
        roughness: 0.1,
        texture_tint: white,
        emission_color: NativeVec3::default(),
        emission_intensity: 0.0,
        double_sided: false,
        alpha_mode: NativeMaterialAlphaMode::Blend,
        alpha_cutoff: 0.5,
        metalness: 0.0,
        normal_map: Default::default(),
        normal_scale: 1.0,
        emission_map: NativeRenderResourceReference {
            value: emission_map,
        },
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
        water: NativeMaterialWater {
            shallow_color: white,
            deep_color: white,
            depth_scale: 2.0,
            shoreline_width: 0.5,
            foam_threshold: 0.5,
            wave_scale: 4.0,
            foam_texture: NativeRenderResourceReference {
                value: foam_texture,
            },
            ..Default::default()
        },
        translucent_shadow: false,
        screen_reflection: 0.0,
        foliage: Default::default(),
        refraction: 0.0,
        shadow_transmission: Default::default(),
    };
    let material = bridge.create_material(water(0, 0)).unwrap();
    // Updated to name a foam texture and an emission map, twice: each
    // is held once.
    for _ in 0..2 {
        bridge
            .update_material(NativeMaterialUpdateRequest {
                material,
                replacement: water(foam.handle.value, glow.handle.value),
            })
            .unwrap();
    }
    for texture in [foam.handle, glow.handle] {
        assert!(bridge.call.state.render_resources.held(texture.value));
    }
    // Updated to name neither: both are let go.
    bridge
        .update_material(NativeMaterialUpdateRequest {
            material,
            replacement: water(0, 0),
        })
        .unwrap();
    // A replacement holds what it names, and releases what it replaced.
    let material = bridge
        .replace_material(NativeMaterialUpdateRequest {
            material,
            replacement: water(foam.handle.value, glow.handle.value),
        })
        .unwrap();
    for texture in [foam.handle, glow.handle] {
        assert!(bridge.call.state.render_resources.held(texture.value));
    }
    bridge
        .replace_material(NativeMaterialUpdateRequest {
            material,
            replacement: water(0, 0),
        })
        .unwrap();
    bridge.destroy_resource(foam.handle).unwrap();
    bridge.destroy_resource(glow.handle).unwrap();
    assert!(bridge.resource(foam.handle.value).is_err());
    assert!(bridge.resource(glow.handle.value).is_err());
    bridge.end_call();
}

#[test]
fn render_resource_release_under_the_retained_sky_warns_and_goes_ahead() {
    let mut content = BTreeMap::new();
    content.insert("sky.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
    let mut bridge =
        RuntimeAppearanceBridge::over_content(RuntimeAppearanceCatalog::default(), content);
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    let mut camera = crate::camera_view::RuntimeCameraViewBridge::new();
    bridge.bind_camera_view(&mut camera);

    bridge.begin_call();
    let sky = bridge.open_resource(&resource_request("sky.png")).unwrap();
    bridge.settle_call();
    bridge.warn_missing_references();

    camera.begin_call();
    assert_eq!(
        unsafe {
            crate::camera_view::set_sky_background(
                (&mut camera as *mut crate::camera_view::RuntimeCameraViewBridge).cast(),
                sky.handle,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );

    bridge.begin_call();
    bridge.destroy_resource(sky.handle).unwrap();
    assert!(bridge.resource(sky.handle.value).is_err());
    let warnings = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
        .count();
    assert_eq!(warnings, 1);
    bridge.end_call();
}

#[test]
fn disposing_appearances_costs_what_they_hold_not_the_live_count() {
    // #9801: each disposal used to scan every live holder for every
    // internal resource, and the renderer catalog and paths for entries
    // it removed, so retiring N appearances took O(N²). Content meshes
    // are internal resources, and each content mesh and legacy sprite
    // adds catalog entries of its own.
    #[derive(Clone, Copy, Debug)]
    enum Kind {
        /// Atlas sprites with a content mesh every 100.
        AtlasSprites,
        ContentMeshes,
        LegacySprites,
    }
    // A disposal is timed in catalogs 32× apart: alike when it costs what
    // the appearance holds, 32× when it passes over the live count.
    // Windows of the same disposals alternate between the two catalogs
    // and the quickest of each is compared, so the tests running beside
    // this one slow both alike (#11617: timing a whole pass of each size
    // failed full-suite runs, as #11598's did). Under heavy load the
    // larger catalog still loses its cache to them and runs up to 6×
    // slower, so the sizes are far enough apart to clear that.
    const SMALL: usize = 500;
    const LARGE: usize = 16_000;
    const DISPOSALS: usize = 100;
    const ROUNDS: usize = 7;
    /// Linear is 1×, and up to 6× with the cache lost; a pass over the
    /// live count per disposal is 32×.
    const BOUND: u32 = 12;
    /// A content mesh among the atlas sprites every this many.
    const MESH_EVERY: usize = 100;
    struct Catalog {
        kind: Kind,
        bridge: RuntimeAppearanceBridge,
        texture: NativeRenderResourceHandle,
        atlas: NativeSpriteAtlasHandle,
        live: std::collections::VecDeque<NativeAppearanceHandle>,
        made: usize,
        size: usize,
    }
    impl Catalog {
        /// `size` live appearances of `kind`, in one call left open.
        fn new(kind: Kind, size: usize) -> Self {
            let mut content_resources = BTreeMap::new();
            content_resources.insert("atlas.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
            content_resources.insert(
                "mesh.json".to_owned(),
                crate::ContentBytes::from(
                    serde_json::to_vec(&triangle_mesh_document()).expect("mesh JSON"),
                ),
            );
            let mut bridge = RuntimeAppearanceBridge::over_content(
                RuntimeAppearanceCatalog::default(),
                content_resources,
            );
            let frames = [NativeSpriteAtlasFrame {
                frame_id: 7,
                uv_min: NativeVec2::default(),
                uv_max: NativeVec2 { x: 1.0, y: 1.0 },
                has_size: false,
                size: NativeVec2::default(),
            }];
            bridge.begin_call();
            let texture = bridge
                .open_resource(&resource_request("atlas.png"))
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
            let mut catalog = Self {
                kind,
                bridge,
                texture,
                atlas,
                live: std::collections::VecDeque::with_capacity(size + size / MESH_EVERY + 1),
                made: 0,
                size,
            };
            catalog.refill();
            catalog
        }

        /// Create appearances until `size` are live.
        fn refill(&mut self) {
            while self.live.len() < self.size {
                let created = match self.kind {
                    Kind::AtlasSprites => {
                        if self.made.is_multiple_of(MESH_EVERY) {
                            self.live.push_back(
                                self.bridge
                                    .create_static_mesh_from_content(&mesh_content_request())
                                    .expect("mesh"),
                            );
                        }
                        self.bridge
                            .create_sprite_from_atlas(atlas_sprite_request(self.atlas, 7))
                    }
                    Kind::ContentMeshes => self
                        .bridge
                        .create_static_mesh_from_content(&mesh_content_request()),
                    Kind::LegacySprites => self.bridge.create_sprite(sprite_request(self.texture)),
                };
                self.live.push_back(created.expect("appearance"));
                self.made += 1;
            }
        }

        /// `DISPOSALS` disposals of the oldest live appearances, then
        /// untimed creations back to `size`.
        fn window(&mut self) -> std::time::Duration {
            let started = std::time::Instant::now();
            for _ in 0..DISPOSALS {
                let appearance = self.live.pop_front().expect("a live appearance");
                self.bridge.destroy_appearance(appearance).expect("dispose");
            }
            let elapsed = started.elapsed();
            self.refill();
            elapsed
        }

        /// Dispose every appearance: only the atlas and its texture stay.
        fn finish(mut self) {
            let kind = self.kind;
            while let Some(appearance) = self.live.pop_front() {
                self.bridge.destroy_appearance(appearance).expect("dispose");
            }
            let resources = self.bridge.call.state.projector.resources();
            assert!(resources.static_meshes.is_empty() && resources.materials.is_empty());
            assert_eq!(resources.textures.len(), 1, "{kind:?}: the atlas's texture");
            assert_eq!(resources.sprite_atlases.len(), 1, "{kind:?}: the atlas");
            self.bridge.end_call();
            assert_eq!(
                self.bridge.call.state.render_resources.len(),
                1,
                "{kind:?}: only the atlas texture stays"
            );
        }
    }

    for kind in [Kind::AtlasSprites, Kind::ContentMeshes, Kind::LegacySprites] {
        let (mut small, mut large) = (Catalog::new(kind, SMALL), Catalog::new(kind, LARGE));
        let (mut quickest_small, mut quickest_large) =
            (std::time::Duration::MAX, std::time::Duration::MAX);
        for _ in 0..ROUNDS {
            quickest_small = quickest_small.min(small.window());
            quickest_large = quickest_large.min(large.window());
        }
        assert!(
            quickest_large < quickest_small * BOUND,
            "{kind:?}: {DISPOSALS} disposals took {quickest_large:?} among {LARGE}, \
             {quickest_small:?} among {SMALL}"
        );
        small.finish();
        large.finish();
    }
}
