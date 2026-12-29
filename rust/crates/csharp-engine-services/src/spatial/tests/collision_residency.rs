use super::*;

#[test]
fn sessions_build_distance_fields_only_while_the_renderer_traces_them() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let first = create_session(&api);
    assert!(
        !bridge.sessions[&first.value].scene.distance_fields(),
        "a session builds no fields until the setting asks"
    );
    assert!(bridge.set_distance_fields(true), "the live session changed");
    assert!(bridge.sessions[&first.value].scene.distance_fields());
    let second = create_session(&api);
    assert!(
        bridge.sessions[&second.value].scene.distance_fields(),
        "a session created later follows the setting"
    );
    assert!(
        !bridge.set_distance_fields(true),
        "already so: nothing changed"
    );
    assert!(bridge.set_distance_fields(false));
    assert!(bridge
        .sessions
        .values()
        .all(|session| !session.scene.distance_fields()));
}

#[test]
fn mesh_resource_collision_is_copied_before_graphics_release() {
    let mut appearance = crate::appearance::RuntimeAppearanceBridge::over_content(
        render_projection::RuntimeAppearanceCatalog::default(),
        BTreeMap::new(),
    );
    appearance.begin_call();
    let appearance_context =
        (&mut appearance as *mut crate::appearance::RuntimeAppearanceBridge).cast();
    let mut material = NativeMaterialHandle::default();
    assert_eq!(
        unsafe {
            crate::appearance::create_material(
                appearance_context,
                NativeMaterialRequest {
                    texture_scale: NativeVec2::default(),
                    texture_offset: NativeVec2::default(),
                    stochastic_tiling: 0.0,
                    shader: Default::default(),
                    triplanar_sharpness: 0.0,
                    color: NativeColor {
                        r: 0.8,
                        g: 0.8,
                        b: 0.8,
                        a: 1.0,
                    },
                    texture: NativeRenderResourceReference::default(),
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
                },
                &mut material,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let positions = [
        NativeVec3 {
            x: -1.0,
            y: 0.0,
            z: -1.0,
        },
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: -1.0,
        },
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 1.0,
        },
        NativeVec3 {
            x: -1.0,
            y: 0.0,
            z: 1.0,
        },
    ];
    let normals = [NativeVec3 {
        x: 0.0,
        y: 1.0,
        z: 0.0,
    }; 4];
    let indices = [0, 2, 1, 0, 3, 2];
    let groups = [NativeMeshGroup {
        material_slot: 0,
        start: 0,
        count: indices.len() as u32,
    }];
    let bindings = [NativeMeshMaterialBinding {
        material_slot: 0,
        material,
    }];
    let mut mesh = NativeMeshResourceHandle::default();
    assert_eq!(
        unsafe {
            crate::render_resources::create_mesh_resource(
                appearance_context,
                &NativeMeshResourceCreateRequest {
                    positions: positions.as_ptr(),
                    positions_len: positions.len(),
                    normals: normals.as_ptr(),
                    normals_len: normals.len(),
                    uvs: std::ptr::null(),
                    uvs_len: 0,
                    colors: std::ptr::null(),
                    colors_len: 0,
                    indices: indices.as_ptr(),
                    indices_len: indices.len(),
                    groups: groups.as_ptr(),
                    groups_len: groups.len(),
                    bindings: bindings.as_ptr(),
                    bindings_len: bindings.len(),
                    layer_weights: std::ptr::null(),
                    layer_weights_len: 0,
                    layer_palette: std::ptr::null(),
                    layer_palette_len: 0,
                    billboard: false,
                    deferred: false,
                    product_data: std::ptr::null(),
                    product_data_len: 0,
                },
                &mut mesh,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );

    let mut bridge = RuntimeSpatialBridge::new();
    bridge.bind_appearance(&mut appearance);
    let spatial_api = api(&mut bridge);
    let session = create_session(&spatial_api);
    let assets = [NativeStaticMeshAsset {
        id: 7,
        mesh_resource: NativeMeshResourceReference { value: mesh.value },
        first_vertex: 0,
        vertex_count: 0,
        first_triangle: 0,
        triangle_count: 0,
    }];
    let instances = [NativeStaticMeshInstance {
        id: 9,
        asset: 7,
        transform: NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
    }];
    let mut receipt = NativeCollisionReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (spatial_api.replace_collision)(
                spatial_api.context,
                &NativeCollisionReplaceRequest {
                    session,
                    assets: assets.as_ptr(),
                    assets_len: assets.len(),
                    vertices: std::ptr::null(),
                    vertices_len: 0,
                    triangles: std::ptr::null(),
                    triangles_len: 0,
                    instances: instances.as_ptr(),
                    instances_len: instances.len(),
                },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            crate::appearance::destroy_mesh_resource(appearance_context, mesh, std::ptr::null_mut())
        },
        ABI_OK
    );

    let mut hit = NativeSpatialHit::default();
    assert_eq!(
        unsafe {
            (spatial_api.cast_ray)(
                spatial_api.context,
                &NativeSpatialRaycastRequest {
                    session,
                    origin: NativeVec3 {
                        x: 0.0,
                        y: 1.0,
                        z: 0.0,
                    },
                    direction: NativeVec3 {
                        x: 0.0,
                        y: -1.0,
                        z: 0.0,
                    },
                    max_distance: 2.0,
                    filter: NativeSpatialQueryFilter::default(),
                    entities: std::ptr::null(),
                    entities_len: 0,
                    ignored_entities: std::ptr::null(),
                    ignored_entities_len: 0,
                    hitbox_overrides: std::ptr::null(),
                    hitbox_overrides_len: 0,
                },
                &mut hit,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(hit.present);
    assert_eq!(hit.kind, NativeSpatialHitKind::StaticMesh);
    assert_eq!(hit.asset, 7);
}

#[test]
fn spatial_session_surface_mode_selects_only_the_derived_mesh_posture() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::MarchingCubes,
        })
        .expect("selected surface mode creates a canonical scene");
    let voxel_api = crate::voxel::api(&mut bridge);
    let edits = [NativeVoxelEdit {
        state: 0,
        kind: NativeVoxelEditKind::Set,
        address: NativeVoxelAddress { x: 0, y: 0, z: 0 },
        material_slot: 1,
    }];
    let mut receipt = NativeVoxelEditReceipt::default();
    let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (voxel_api.apply_edits)(
                voxel_api.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                },
                &mut receipt,
                &mut error,
            )
        },
        ABI_OK
    );
    let scene = &bridge.sessions[&session.value].scene;
    assert_eq!(scene.mesh_options().mode, SurfaceMode::MarchingCubes);
    assert_eq!(scene.solid_voxel_count(), 1);
    assert_eq!(receipt.accepted_revision, 1);
}

#[test]
fn residency_changes_the_scene_in_place_unless_a_reader_holds_it() {
    let path = "spatial/a.json";
    let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
        path.to_owned(),
        spatial_artifact("a", 0.25, &[(0, 0, 0, 0.0), (1, 0, 0, 0.0)]),
    )]));
    let a = open_content(&mut content, path);
    let mut bridge = RuntimeSpatialBridge::new();
    bridge.bind_content(&content);
    let session = create_session(&api(&mut bridge));
    let residency = |bridge: &mut RuntimeSpatialBridge, id: u64, removed: &[u64]| {
        let admitted = [NativeSpatialContentArtifactInstance {
            id,
            content: a,
            column_offset: id as i64 * 2,
            level_offset: 0,
            row_offset: 0,
            quarter_turns: 0,
            translation: NativeVec3::default(),
        }];
        bridge
            .apply_content_artifact_residency(&NativeSpatialContentArtifactResidencyRequest {
                session,
                admitted: admitted.as_ptr(),
                admitted_len: admitted.len(),
                removed: removed.as_ptr(),
                removed_len: removed.len(),
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
                deferred: false,
            })
            .unwrap()
    };
    let scene = |bridge: &RuntimeSpatialBridge| Arc::clone(&bridge.sessions[&session.value].scene);
    residency(&mut bridge, 1, &[]);

    // Nothing else holds the scene: it changes where it is.
    let before = Arc::as_ptr(&scene(&bridge));
    let identity = bridge.collision_source.cursor_identity(session).unwrap();
    residency(&mut bridge, 2, &[]);
    assert_eq!(Arc::as_ptr(&scene(&bridge)), before);
    assert!(bridge.collision_source.cursor_identity(session).unwrap() > identity);
    assert!(Arc::ptr_eq(
        &bridge.collision_source.scene(session).unwrap(),
        &scene(&bridge)
    ));

    // A reader holding the published scene keeps it unchanged.
    let held = bridge.collision_source.scene(session).unwrap();
    let held_revision = held.static_mesh_collision_revision();
    residency(&mut bridge, 3, &[1]);
    assert_eq!(held.static_mesh_collision_revision(), held_revision);
    assert_eq!(held.projection_static_mesh_instance_count(), 2);
    let published = bridge.collision_source.scene(session).unwrap();
    assert!(!Arc::ptr_eq(&held, &published));
    assert!(Arc::ptr_eq(&published, &scene(&bridge)));
    assert_eq!(published.projection_static_mesh_instance_count(), 2);
    assert!(published
        .static_mesh_instance(StaticMeshInstanceId(1))
        .is_none());
    assert!(published
        .static_mesh_instance(StaticMeshInstanceId(3))
        .is_some());
    drop((held, published));

    // A change the scene refuses keeps the publication as it was, for a
    // reader holding it too.
    let identity = bridge.collision_source.cursor_identity(session).unwrap();
    let published = bridge.collision_source.scene(session).unwrap();
    let revision = published.static_mesh_collision_revision();
    let missing_asset = [NativeStaticMeshInstance {
        id: 900,
        asset: 901,
        transform: NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
    }];
    assert!(bridge
        .apply_collision_residency(&NativeCollisionResidencyRequest {
            session,
            assets: std::ptr::null(),
            assets_len: 0,
            vertices: std::ptr::null(),
            vertices_len: 0,
            triangles: std::ptr::null(),
            triangles_len: 0,
            instances: missing_asset.as_ptr(),
            instances_len: missing_asset.len(),
            removed_assets: std::ptr::null(),
            removed_assets_len: 0,
            removed_instances: [3u64].as_ptr(),
            removed_instances_len: 1,
            deferred: false,
        })
        .is_err());
    assert_eq!(
        bridge.collision_source.cursor_identity(session).unwrap(),
        identity
    );
    for scene in [published, bridge.collision_source.scene(session).unwrap()] {
        assert_eq!(scene.static_mesh_collision_revision(), revision);
        assert!(scene
            .static_mesh_instance(StaticMeshInstanceId(3))
            .is_some());
    }
    assert!(bridge.sessions[&session.value]
        .content
        .placed
        .contains_key(&3));
}

/// Where rays down over the tiles meet the static colliders.
fn floor_hits(
    bridge: &RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
) -> Vec<Option<f64>> {
    let scene = &bridge.sessions[&session.value].scene;
    (0..6 * 16)
        .map(|x| {
            scene
                .raycast_world([x as f64 + 0.5, 10.0, 8.5], [0.0, -1.0, 0.0], 20.0)
                .map(|hit| match hit {
                    engine_spatial::SpatialCollisionHit::StaticMesh(hit) => hit.distance,
                    engine_spatial::SpatialCollisionHit::Voxel(hit) => -hit.distance,
                })
        })
        .collect()
}

#[test]
fn deferred_collision_residency_installs_once_baked_as_a_synchronous_batch_applies() {
    let (mut sync, mut deferred) = (RuntimeSpatialBridge::new(), RuntimeSpatialBridge::new());
    let (sync_session, session) = (
        create_session(&api(&mut sync)),
        create_session(&api(&mut deferred)),
    );
    let read = |bridge: &mut RuntimeSpatialBridge| {
        bridge
            .read_collision_residency(NativeCollisionResidencyReadRequest { session })
            .unwrap()
    };
    let window: Vec<_> = (1..=4).map(|tile| placed(tile, tile)).collect();
    let tiles = [1, 2, 3, 4];
    collision_residency(
        &mut sync,
        sync_session,
        &tiles,
        &window,
        &[],
        &[],
        0.0,
        false,
    )
    .unwrap();
    let receipt =
        collision_residency(&mut deferred, session, &tiles, &window, &[], &[], 0.0, true).unwrap();
    // Nothing changes in the call: the receipt names the batch, and the
    // readout says how far it is.
    assert_eq!(receipt.deferred_batch, 1);
    assert_eq!(
        (
            receipt.revision_before,
            receipt.revision_after,
            receipt.instance_count
        ),
        (0, 0, 0)
    );
    assert!(floor_hits(&deferred, session).iter().all(Option::is_none));
    let reading = read(&mut deferred);
    assert_eq!((reading.completed_batch, reading.pending_batches), (0, 1));
    assert!(reading.baked_instances <= reading.planned_instances);
    settle_collision(&mut deferred, session);
    let reading = read(&mut deferred);
    assert_eq!((reading.completed_batch, reading.refused_batches), (1, 0));
    assert_eq!(reading.static_collision_revision, 1);
    assert_eq!(
        floor_hits(&deferred, session),
        floor_hits(&sync, sync_session)
    );
    assert!(floor_hits(&deferred, session)[16..80]
        .iter()
        .all(Option::is_some));

    // While batches are in flight: one raises tile 2's geometry by a
    // metre and removes tile 3, the next moves tile 4 onto a new asset
    // and removes tile 2. They bake one after another and end as the
    // same batches applied in turn.
    // Admitted tiles, placed instances, removed assets and instances.
    type Batch<'a> = (
        &'a [u64],
        Vec<NativeStaticMeshInstance>,
        &'a [u64],
        &'a [u64],
    );
    let batches: [Batch; 2] = [
        (&[2], vec![], &[3], &[3]),
        (&[5], vec![placed(4, 5)], &[2, 4], &[2]),
    ];
    for (tiles, instances, removed_assets, removed_instances) in &batches {
        for (bridge, session, deferred) in [
            (&mut sync, sync_session, false),
            (&mut deferred, session, true),
        ] {
            collision_residency(
                bridge,
                session,
                tiles,
                instances,
                removed_assets,
                removed_instances,
                1.0,
                deferred,
            )
            .unwrap();
        }
        deferred.settle_deferred_residency();
    }
    settle_collision(&mut deferred, session);
    assert_eq!(
        floor_hits(&deferred, session),
        floor_hits(&sync, sync_session)
    );
    let scene = |bridge: &RuntimeSpatialBridge, session: NativeSpatialSessionHandle| {
        let scene = &bridge.sessions[&session.value].scene;
        (
            scene.projection_static_mesh_instance_count(),
            scene.static_mesh_projection().projection_hash(),
        )
    };
    assert_eq!(scene(&deferred, session), scene(&sync, sync_session));

    // A batch whose instance names no asset is refused when it is
    // planned, changing nothing; a synchronous change after a deferred
    // one installs it first.
    let before = floor_hits(&deferred, session);
    collision_residency(
        &mut deferred,
        session,
        &[],
        &[placed(9, 99)],
        &[],
        &[],
        0.0,
        true,
    )
    .unwrap();
    collision_residency(
        &mut deferred,
        session,
        &[6],
        &[placed(6, 6)],
        &[],
        &[],
        0.0,
        true,
    )
    .unwrap();
    collision_residency(&mut deferred, session, &[], &[], &[], &[6], 0.0, false).unwrap();
    let reading = read(&mut deferred);
    assert_eq!(
        (
            reading.pending_batches,
            reading.completed_batch,
            reading.refused_batches
        ),
        (0, 5, 1)
    );
    assert_eq!(floor_hits(&deferred, session), before);
}
