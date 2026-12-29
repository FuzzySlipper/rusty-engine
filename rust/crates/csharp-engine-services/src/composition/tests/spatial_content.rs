use super::*;

#[test]
fn content_backed_spatial_replacement_is_identified_and_fail_atomic() {
    let valid_path = "spatial/example/collision-navigation.json";
    let invalid_path = "spatial/example/invalid-collision-navigation.json";
    let valid = br#"{
            "schemaVersion":1,
            "staticMeshArtifactId":"mesh/example",
            "bounds":{"min":[0.0,0.0,0.0],"max":[3.0,20.0,2.0]},
            "collision":{"positions":[[0.0,0.0,0.0],[2.0,0.0,0.0],[0.0,0.0,2.0]],"triangles":[[0,1,2]]},
            "navigation":{"id":"navigation/example","config":{"schemaVersion":1,"cellSize":0.8,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1},"cells":[{"column":0,"row":0,"level":51,"supportHeight":12.8,"walkable":true},{"column":1,"row":0,"level":51,"supportHeight":12.8,"walkable":true},{"column":2,"row":0,"level":51,"supportHeight":12.8,"walkable":true}]}
        }"#;
    let invalid = br#"{
            "schemaVersion":1,
            "staticMeshArtifactId":"mesh/invalid",
            "bounds":{"min":[0.0,0.0,0.0],"max":[2.0,1.0,2.0]},
            "collision":{"positions":[[0.0,0.0,0.0],[2.0,0.0,0.0],[0.0,0.0,2.0]],"triangles":[[0,1,9]]},
            "navigation":{"id":"navigation/invalid","config":{"schemaVersion":1,"cellSize":1.0,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1},"cells":[]}
        }"#;
    let mut content = BTreeMap::new();
    content.insert(
        valid_path.to_owned(),
        crate::ContentBytes::from(valid.as_slice()),
    );
    content.insert(
        invalid_path.to_owned(),
        crate::ContentBytes::from(invalid.as_slice()),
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
    let mut session = NativeSpatialSessionHandle::default();
    assert_eq!(
        unsafe {
            (api.spatial.create_session)(
                api.spatial.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 8,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut valid_reference = NativeContentReferenceHandle::default();
    let valid_open = NativeContentOpenRequest {
        path: NativeUtf8Slice {
            bytes: valid_path.as_ptr(),
            len: valid_path.len(),
        },
    };
    assert_eq!(
        unsafe {
            (api.content.open_reference)(
                api.content.context,
                &valid_open,
                &mut valid_reference,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let request = NativeSpatialContentArtifactReplaceRequest {
        session,
        content: valid_reference,
        navigation_grid_id: 7,
        navigation_chunk_size: 8,
        navigation_max_step_cells: 1,
    };
    let mut receipt = NativeSpatialContentArtifactReplaceReceipt::default();
    let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe {
            (api.spatial.replace_content_artifact)(
                api.spatial.context,
                &request,
                &mut receipt,
                &mut error,
            )
        },
        ABI_OK
    );
    assert_eq!(receipt.content_reference_value, valid_reference.value);
    assert_eq!(receipt.collision_vertex_count, 3);
    assert_eq!(receipt.collision_triangle_count, 1);
    assert_eq!(receipt.navigation_cell_count, 3);

    let mut step = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.spatial.evaluate_navigation_step)(
                api.spatial.context,
                &NativeNavigationStepRequest {
                    session,
                    from: NativeVec3 {
                        x: 0.4,
                        y: 12.8,
                        z: 0.4,
                    },
                    target: NativeVec3 {
                        x: 2.0,
                        y: 12.8,
                        z: 0.4,
                    },
                    max_step_units: 0.5,
                    max_visited: 32,
                    grid_id: 0,
                    ..Default::default()
                },
                &mut step,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);
    assert_eq!(step.next_path_cell.y, 51);
    assert!((step.next_waypoint.y - 12.8).abs() < f32::EPSILON);

    let mut readout = NativeSpatialContentArtifactReadout::default();
    assert_eq!(
        unsafe {
            (api.spatial.read_content_artifact)(
                api.spatial.context,
                NativeSpatialContentArtifactReadRequest { session },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(readout.present);
    assert_eq!(
        readout.content_reference_value,
        receipt.content_reference_value
    );
    assert_eq!(
        readout.collision_projection_hash,
        receipt.collision_projection_hash
    );
    assert_eq!(
        readout.navigation_projection_hash,
        receipt.navigation_projection_hash
    );

    let mut invalid_reference = NativeContentReferenceHandle::default();
    let invalid_open = NativeContentOpenRequest {
        path: NativeUtf8Slice {
            bytes: invalid_path.as_ptr(),
            len: invalid_path.len(),
        },
    };
    assert_eq!(
        unsafe {
            (api.content.open_reference)(
                api.content.context,
                &invalid_open,
                &mut invalid_reference,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let scene_before = Arc::clone(&services.spatial.sessions[&session.value].scene);
    let invalid_request = NativeSpatialContentArtifactReplaceRequest {
        content: invalid_reference,
        ..request
    };
    let mut rejected = NativeSpatialContentArtifactReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.spatial.replace_content_artifact)(
                api.spatial.context,
                &invalid_request,
                &mut rejected,
                &mut error,
            )
        },
        0
    );
    assert_spatial_admission_diagnostic(error, "CSHARP_SPATIAL_CONTENT_COLLISION");
    let mut after_rejection = NativeSpatialContentArtifactReadout::default();
    assert_eq!(
        unsafe {
            (api.spatial.read_content_artifact)(
                api.spatial.context,
                NativeSpatialContentArtifactReadRequest { session },
                &mut after_rejection,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(after_rejection, readout);
    assert!(
        Arc::ptr_eq(
            &scene_before,
            &services.spatial.sessions[&session.value].scene
        ),
        "refusal must preserve the exact scene, including collision and residency"
    );

    assert_eq!(
        unsafe {
            (api.content.destroy_reference)(
                api.content.context,
                valid_reference,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.spatial.replace_content_artifact)(
                api.spatial.context,
                &request,
                &mut rejected,
                &mut error,
            )
        },
        0,
        "a stale Content reference was accepted"
    );
    assert_spatial_admission_diagnostic(error, "CSHARP_SPATIAL_CONTENT_REFERENCE");

    // Collision residency that removes the base artifact's instance takes
    // the base out of the composition: its cells leave navigation in the
    // same call. Its asset stays while an ordinary instance uses it.
    // The first admission's collider asset id, counted down from the top.
    let base_asset = u64::MAX;
    let collision_residency = |instances: &[NativeStaticMeshInstance],
                               removed_instances: &[u64]| {
        let mut collision = NativeCollisionReplaceReceipt::default();
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.spatial.apply_collision_residency)(
                    api.spatial.context,
                    &NativeCollisionResidencyRequest {
                        session,
                        assets: std::ptr::null(),
                        assets_len: 0,
                        vertices: std::ptr::null(),
                        vertices_len: 0,
                        triangles: std::ptr::null(),
                        triangles_len: 0,
                        instances: instances.as_ptr(),
                        instances_len: instances.len(),
                        removed_assets: std::ptr::null(),
                        removed_assets_len: 0,
                        removed_instances: removed_instances.as_ptr(),
                        removed_instances_len: removed_instances.len(),
                        deferred: false,
                    },
                    &mut collision,
                    &mut error,
                )
            },
            ABI_OK
        );
        collision
    };
    let product_copy = [NativeStaticMeshInstance {
        id: 77,
        asset: base_asset,
        transform: NativeTransform {
            translation: NativeVec3 {
                x: 10.0,
                y: 0.0,
                z: 0.0,
            },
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
    collision_residency(&product_copy, &[]);
    let collision = collision_residency(&[], &[base_asset]);
    assert_eq!((collision.asset_count, collision.instance_count), (1, 1));
    match services.spatial.sessions[&session.value]
        .scene
        .raycast_world([10.4, 5.0, 0.4], [0.0, -1.0, 0.0], 50.0)
    {
        Some(engine_spatial::SpatialCollisionHit::StaticMesh(hit)) => {
            assert_eq!((hit.instance.0, hit.asset.0), (77, base_asset));
        }
        other => panic!("the base asset's copy was not hit: {other:?}"),
    }
    let mut removed = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.spatial.evaluate_navigation_step)(
                api.spatial.context,
                &NativeNavigationStepRequest {
                    session,
                    from: NativeVec3 {
                        x: 0.4,
                        y: 12.8,
                        z: 0.4,
                    },
                    target: NativeVec3 {
                        x: 2.0,
                        y: 12.8,
                        z: 0.4,
                    },
                    max_step_units: 0.5,
                    max_visited: 32,
                    grid_id: 0,
                    ..Default::default()
                },
                &mut removed,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        removed.outcome,
        NativeNavigationPathOutcome::StartNotWalkable
    );
    assert!(removed.navigation_revision > step.navigation_revision);
    let mut without_base = NativeSpatialContentArtifactReadout::default();
    assert_eq!(
        unsafe {
            (api.spatial.read_content_artifact)(
                api.spatial.context,
                NativeSpatialContentArtifactReadRequest { session },
                &mut without_base,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert!(!without_base.present);
    let _ = services.finish_call();
}
/// An admitted artifact's navigation, like its collision, follows a
/// world-origin commit by a non-whole number of its 0.8 m cells, and a
/// replacement admitted afterwards keeps the committed origin.
#[test]
fn content_artifact_navigation_follows_world_origin_commits() {
    let path = "spatial/example/collision-navigation.json";
    let artifact = br#"{
            "schemaVersion":1,
            "staticMeshArtifactId":"mesh/example",
            "bounds":{"min":[0.0,0.0,0.0],"max":[3.0,20.0,2.0]},
            "collision":{"positions":[[0.0,0.0,0.0],[2.0,0.0,0.0],[0.0,0.0,2.0]],"triangles":[[0,1,2]]},
            "navigation":{"id":"navigation/example","config":{"schemaVersion":1,"cellSize":0.8,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1},"cells":[{"column":0,"row":0,"level":51,"supportHeight":12.8,"walkable":true},{"column":1,"row":0,"level":51,"supportHeight":12.8,"walkable":true},{"column":2,"row":0,"level":51,"supportHeight":12.8,"walkable":true}]}
        }"#;
    let mut content = BTreeMap::new();
    content.insert(
        path.to_owned(),
        crate::ContentBytes::from(artifact.as_slice()),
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
    let mut session = NativeSpatialSessionHandle::default();
    assert_eq!(
        unsafe {
            (api.spatial.create_session)(
                api.spatial.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 8,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut reference = NativeContentReferenceHandle::default();
    assert_eq!(
        unsafe {
            (api.content.open_reference)(
                api.content.context,
                &NativeContentOpenRequest {
                    path: NativeUtf8Slice {
                        bytes: path.as_ptr(),
                        len: path.len(),
                    },
                },
                &mut reference,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let replace = || {
        let mut receipt = NativeSpatialContentArtifactReplaceReceipt::default();
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.spatial.replace_content_artifact)(
                    api.spatial.context,
                    &NativeSpatialContentArtifactReplaceRequest {
                        session,
                        content: reference,
                        navigation_grid_id: 7,
                        navigation_chunk_size: 8,
                        navigation_max_step_cells: 1,
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
    };
    let step = |from: [f32; 3], target: [f32; 3]| {
        let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        let mut step = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.spatial.evaluate_navigation_step)(
                    api.spatial.context,
                    &NativeNavigationStepRequest {
                        session,
                        from: vec3(from),
                        target: vec3(target),
                        max_step_units: 0.5,
                        max_visited: 32,
                        grid_id: 0,
                        ..Default::default()
                    },
                    &mut step,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        step
    };
    let ray_distance = |services: &EngineServiceSet, from: [f32; 3]| {
        let hit = services.spatial.sessions[&session.value]
            .scene
            .raycast_world(from.map(f64::from), [0.0, -1.0, 0.0], 50.0);
        match hit {
            Some(engine_spatial::SpatialCollisionHit::StaticMesh(hit)) => Some(hit.distance),
            _ => None,
        }
    };
    let moved = |point: [f32; 3], delta: [f32; 3]| [0, 1, 2].map(|axis| point[axis] + delta[axis]);
    let (from, target, above) = ([0.4, 12.8, 0.4], [2.0, 12.8, 0.4], [0.5, 5.0, 0.5]);

    replace();
    let before = step(from, target);
    assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);
    let distance = ray_distance(&services, above).expect("the artifact collision is resident");

    let mut prepared = NativeWorldOriginPreparedHandle::default();
    assert_eq!(
        unsafe {
            (api.world_origin.prepare)(
                api.world_origin.context,
                &NativeWorldOriginPrepareRequest {
                    session,
                    target_cell_x: 1_000,
                    target_cell_y: 3,
                    target_cell_z: 5,
                    entities: std::ptr::null(),
                    entities_len: 0,
                    exclude_outside_envelope: false,
                },
                &mut prepared,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut commit = NativeWorldOriginCommitReceipt::default();
    assert_eq!(
        unsafe {
            (api.world_origin.commit)(
                api.world_origin.context,
                NativeWorldOriginCommitRequest { prepared },
                &mut commit,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let delta = [-1_000.0, -3.0, -5.0];

    let after = step(moved(from, delta), moved(target, delta));
    assert_eq!(after.outcome, NativeNavigationPathOutcome::Reached);
    assert_eq!(
        (
            after.next_path_cell.x,
            after.next_path_cell.y,
            after.next_path_cell.z
        ),
        (
            before.next_path_cell.x,
            before.next_path_cell.y,
            before.next_path_cell.z
        )
    );
    let expected = moved(
        [
            before.next_waypoint.x,
            before.next_waypoint.y,
            before.next_waypoint.z,
        ],
        delta,
    );
    assert!(
        (after.next_waypoint.x - expected[0]).abs() < 1.0e-3
            && (after.next_waypoint.y - expected[1]).abs() < 1.0e-3
            && (after.next_waypoint.z - expected[2]).abs() < 1.0e-3,
        "waypoint {:?} is not {expected:?}",
        after.next_waypoint
    );
    assert_eq!(
        step(from, target).outcome,
        NativeNavigationPathOutcome::StartNotWalkable,
        "the pre-commit local position still navigated"
    );
    assert_eq!(ray_distance(&services, moved(above, delta)), Some(distance));

    // A whole-content replacement keeps the committed origin and admits
    // the artifact's collision and navigation together in the current frame.
    replace();
    let mut origin = NativeWorldOriginReadout::default();
    assert_eq!(
        unsafe {
            (api.world_origin.read)(
                api.world_origin.context,
                NativeWorldOriginReadRequest { session },
                &mut origin,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!((origin.cell_x, origin.cell_y, origin.cell_z), (1_000, 3, 5));
    assert_eq!(
        step(from, target).outcome,
        NativeNavigationPathOutcome::Reached
    );
    assert_eq!(ray_distance(&services, above), Some(distance));
    let _ = services.finish_call();
}

/// Placed spatial artifacts compose with each other, the session's own
/// static collision and world-origin commits, and each comes and goes
/// under its identity without touching the rest.
#[test]
fn placed_content_artifacts_compose_and_unload_independently() {
    // A strip of `columns` walkable 1 m cells at height 0, floored by two
    // collision triangles.
    let strip = |name: &str, columns: usize| {
        let cells: Vec<String> = (0..columns)
            .map(|column| {
                format!(
                    r#"{{"column":{column},"row":0,"level":0,"supportHeight":0.0,"walkable":true}}"#
                )
            })
            .collect();
        format!(
            r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/{name}","bounds":{{"min":[0.0,-1.0,0.0],"max":[{columns}.0,1.0,1.0]}},"collision":{{"positions":[[0.0,0.0,0.0],[{columns}.0,0.0,0.0],[0.0,0.0,1.0],[{columns}.0,0.0,1.0]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/{name}","config":{{"schemaVersion":1,"cellSize":1.0,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
            cells.join(",")
        )
    };
    let mut content = BTreeMap::new();
    for (path, bytes) in [
        ("spatial/west.json", strip("west", 3)),
        ("spatial/east.json", strip("east", 2)),
        ("spatial/broken.json", "{\"schemaVersion\":1}".to_owned()),
    ] {
        content.insert(path.to_owned(), crate::ContentBytes::from(bytes.as_bytes()));
    }
    let mut services = EngineServiceSet::new(
        parse_runtime_appearance_catalog(None).expect("default catalog"),
        content,
        None,
        RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
    )
    .expect("service set");
    services.begin_call(binding());
    let api = services.api();
    let mut session = NativeSpatialSessionHandle::default();
    assert_eq!(
        unsafe {
            (api.spatial.create_session)(
                api.spatial.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 8,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let open = |path: &str| {
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.content.open_reference)(
                    api.content.context,
                    &NativeContentOpenRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        reference
    };
    let (west, east, broken) = (
        open("spatial/west.json"),
        open("spatial/east.json"),
        open("spatial/broken.json"),
    );
    let place = |id, content, column_offset| NativeSpatialContentArtifactInstance {
        id,
        content,
        column_offset,
        level_offset: 0,
        row_offset: 0,
        quarter_turns: 0,
        translation: NativeVec3::default(),
    };
    let translated =
        |id, content, column_offset, translation| NativeSpatialContentArtifactInstance {
            translation,
            ..place(id, content, column_offset)
        };
    let residency = |admitted: &[NativeSpatialContentArtifactInstance], removed: &[u64]| {
        let mut receipt = NativeSpatialContentArtifactResidencyReceipt::default();
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let status = unsafe {
            (api.spatial.apply_content_artifact_residency)(
                api.spatial.context,
                &NativeSpatialContentArtifactResidencyRequest {
                    session,
                    admitted: admitted.as_ptr(),
                    admitted_len: admitted.len(),
                    removed: removed.as_ptr(),
                    removed_len: removed.len(),
                    navigation_grid_id: 7,
                    navigation_chunk_size: 8,
                    navigation_max_step_cells: 1,
                    deferred: false,
                },
                &mut receipt,
                &mut error,
            )
        };
        if status == ABI_OK {
            Ok(receipt)
        } else {
            assert_eq!(error.diagnostics_len, 1);
            let diagnostic = unsafe { *error.diagnostics };
            Err(unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(
                    diagnostic.code.bytes,
                    diagnostic.code.len,
                ))
                .unwrap()
                .to_owned()
            })
        }
    };
    let step = |from: [f32; 3], target: [f32; 3]| {
        let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        let mut step = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.spatial.evaluate_navigation_step)(
                    api.spatial.context,
                    &NativeNavigationStepRequest {
                        session,
                        from: vec3(from),
                        target: vec3(target),
                        max_step_units: 0.5,
                        max_visited: 64,
                        grid_id: 0,
                        ..Default::default()
                    },
                    &mut step,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        step
    };
    let floor_height = |services: &EngineServiceSet, [x, z]: [f32; 2]| match services
        .spatial
        .sessions[&session.value]
        .scene
        .raycast_world([f64::from(x), 5.0, f64::from(z)], [0.0, -1.0, 0.0], 50.0)
    {
        Some(engine_spatial::SpatialCollisionHit::StaticMesh(hit)) => Some(hit.point.y),
        _ => None,
    };
    let floor_below = |services: &EngineServiceSet, point| floor_height(services, point).is_some();
    let has_instance = |services: &EngineServiceSet, id: u64| {
        services.spatial.sessions[&session.value]
            .scene
            .static_mesh_instance(engine_spatial::StaticMeshInstanceId(id))
            .is_some()
    };

    // The session's own static collision: a terrain tile far away.
    let terrain_vertices = [
        NativeVec3 {
            x: 20.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 22.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 20.0,
            y: 0.0,
            z: 2.0,
        },
    ];
    let terrain_triangle = [NativeTriangle { a: 0, b: 1, c: 2 }];
    let terrain_asset = [NativeStaticMeshAsset {
        id: 500,
        mesh_resource: NativeMeshResourceReference { value: 0 },
        first_vertex: 0,
        vertex_count: 3,
        first_triangle: 0,
        triangle_count: 1,
    }];
    let identity = NativeTransform {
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
    };
    let terrain_instance = [NativeStaticMeshInstance {
        id: 500,
        asset: 500,
        transform: identity,
    }];
    let collision_residency = |assets: &[NativeStaticMeshAsset],
                               instances: &[NativeStaticMeshInstance],
                               removed_instances: &[u64]| {
        let mut receipt = NativeCollisionReplaceReceipt::default();
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.spatial.apply_collision_residency)(
                    api.spatial.context,
                    &NativeCollisionResidencyRequest {
                        session,
                        assets: assets.as_ptr(),
                        assets_len: assets.len(),
                        vertices: terrain_vertices.as_ptr(),
                        vertices_len: terrain_vertices.len(),
                        triangles: terrain_triangle.as_ptr(),
                        triangles_len: terrain_triangle.len(),
                        instances: instances.as_ptr(),
                        instances_len: instances.len(),
                        removed_assets: std::ptr::null(),
                        removed_assets_len: 0,
                        removed_instances: removed_instances.as_ptr(),
                        removed_instances_len: removed_instances.len(),
                        deferred: false,
                    },
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        receipt
    };
    collision_residency(&terrain_asset, &terrain_instance, &[]);

    // Two closures side by side: one navigation across their boundary.
    let translated_west = NativeVec3 {
        x: 0.25,
        y: 0.375,
        z: 0.25,
    };
    // The west strip's floor stands where its translation lifts it.
    let west_floor = translated_west.y;
    let translated_east = NativeVec3 {
        x: 0.1,
        y: 0.125,
        z: 0.2,
    };
    let receipt = residency(
        &[
            translated(1, west, 0, translated_west),
            translated(2, east, 3, translated_east),
        ],
        &[],
    )
    .unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (2, 5)
    );
    let across = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
    assert_eq!(across.outcome, NativeNavigationPathOutcome::Reached);
    // The step keeps to the translated floor it starts on.
    assert!((across.next_waypoint.y - west_floor).abs() < 1.0e-3);
    assert!((floor_height(&services, [1.5, 0.5]).unwrap() - 0.375).abs() < 1.0e-9);
    assert!((floor_height(&services, [4.5, 0.5]).unwrap() - 0.125).abs() < 1.0e-9);
    assert!(floor_below(&services, [1.5, 0.5]) && floor_below(&services, [4.5, 0.5]));
    assert!(
        has_instance(&services, 500),
        "the session's own collision stays"
    );
    // The translated west artifact begins at x=.25. Navigation maps a
    // position within a cell of that translated footprint onto it, as
    // collision-derived navigation's snap across does; one farther out
    // fails rather than falling back to its integer cell.
    assert!(floor_height(&services, [0.05, 0.5]).is_none());
    assert_eq!(
        step([0.05, west_floor, 0.5], [1.5, west_floor, 0.5]).outcome,
        NativeNavigationPathOutcome::Reached
    );
    assert_eq!(
        step([-0.8, west_floor, 0.5], [1.5, west_floor, 0.5]).outcome,
        NativeNavigationPathOutcome::StartNotWalkable
    );

    // Malformed artifacts refuse and change nothing.
    let revision = across.navigation_revision;
    assert_eq!(
        residency(&[place(3, west, 6), place(4, broken, 9)], &[]).unwrap_err(),
        "CSHARP_SPATIAL_CONTENT_SCHEMA"
    );
    let malformed_translation = translated(
        3,
        west,
        6,
        NativeVec3 {
            x: f32::NAN,
            y: 0.0,
            z: 0.0,
        },
    );
    assert_eq!(
        residency(&[malformed_translation], &[]).unwrap_err(),
        "CSHARP_SPATIAL_CONTENT_TRANSFORM"
    );
    let unchanged = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
    assert_eq!(unchanged.navigation_revision, revision);
    assert!(!has_instance(&services, 3) && has_instance(&services, 1));

    // A resident identity placed again is replaced, and the last of
    // a repeated identity wins.
    let receipt = residency(&[place(1, west, 6), place(1, east, 6)], &[]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (2, 4)
    );
    assert!(!floor_below(&services, [1.5, 0.5]) && floor_below(&services, [6.5, 0.5]));
    residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
    assert!(floor_below(&services, [1.5, 0.5]));

    // Collision residency may remove a placed artifact's instance; the
    // placement leaves the composition with it, its navigation cells at
    // once and its asset with its last user.
    let before = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
    assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);
    let receipt = collision_residency(&[], &[], &[1]);
    assert_eq!(
        receipt.asset_count, 2,
        "the terrain and east assets stay, the west one leaves"
    );
    assert!(!has_instance(&services, 1) && !floor_below(&services, [1.5, 0.5]));
    let removed = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
    assert_eq!(
        removed.outcome,
        NativeNavigationPathOutcome::StartNotWalkable
    );
    assert!(removed.navigation_revision > before.navigation_revision);
    let receipt = residency(&[], &[]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (1, 2)
    );
    let receipt = residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (2, 5)
    );
    let before = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
    assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);

    // So may replacing it with the product's own instance.
    let product_instance = [NativeStaticMeshInstance {
        id: 1,
        asset: 500,
        transform: identity,
    }];
    let receipt = collision_residency(&[], &product_instance, &[]);
    assert_eq!(receipt.asset_count, 2);
    assert!(has_instance(&services, 1) && !floor_below(&services, [1.5, 0.5]));
    let replaced = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
    assert_eq!(
        replaced.outcome,
        NativeNavigationPathOutcome::StartNotWalkable
    );
    assert!(replaced.navigation_revision > before.navigation_revision);
    // Placing the artifact again replaces the product's instance.
    let receipt = residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (2, 5)
    );
    assert!(floor_below(&services, [1.5, 0.5]));

    // Unload one closure; the other and the terrain stay.
    let receipt = residency(&[], &[1]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (1, 2)
    );
    assert!(
        !has_instance(&services, 1) && has_instance(&services, 2) && has_instance(&services, 500)
    );
    assert!(!floor_below(&services, [1.5, 0.5]) && floor_below(&services, [4.5, 0.5]));
    assert_eq!(
        step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]).outcome,
        NativeNavigationPathOutcome::StartNotWalkable
    );
    // Reload it under the same identity.
    let receipt = residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (2, 5)
    );
    assert!(floor_below(&services, [1.5, 0.5]));

    // An ordinary instance of the west artifact's asset keeps the asset
    // when the artifact leaves, through collision or content residency.
    let west_asset = services.spatial.sessions[&session.value]
        .scene
        .static_mesh_instance(engine_spatial::StaticMeshInstanceId(1))
        .unwrap()
        .0;
    let product_copy = [NativeStaticMeshInstance {
        id: 600,
        asset: west_asset.0,
        transform: NativeTransform {
            translation: NativeVec3 {
                x: 30.0,
                y: 0.0,
                z: 0.0,
            },
            ..identity
        },
    }];
    let copy_hit = |services: &EngineServiceSet| match services.spatial.sessions[&session.value]
        .scene
        .raycast_world([30.5, 5.0, 0.5], [0.0, -1.0, 0.0], 50.0)
    {
        Some(engine_spatial::SpatialCollisionHit::StaticMesh(hit)) => {
            Some((hit.instance.0, hit.asset))
        }
        _ => None,
    };
    collision_residency(&[], &product_copy, &[]);
    assert_eq!(copy_hit(&services), Some((600, west_asset)));
    let before = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
    assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);
    let receipt = collision_residency(&[], &[], &[1]);
    assert_eq!(
        (receipt.asset_count, receipt.instance_count),
        (3, 3),
        "terrain, east and the west asset its copy still uses"
    );
    assert!(!has_instance(&services, 1) && !floor_below(&services, [1.5, 0.5]));
    assert_eq!(copy_hit(&services), Some((600, west_asset)));
    let removed = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
    assert_eq!(
        removed.outcome,
        NativeNavigationPathOutcome::StartNotWalkable
    );
    assert!(removed.navigation_revision > before.navigation_revision);
    residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
    let receipt = residency(&[], &[1]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (1, 2)
    );
    assert!(!has_instance(&services, 1) && !floor_below(&services, [1.5, 0.5]));
    assert_eq!(copy_hit(&services), Some((600, west_asset)));
    collision_residency(&[], &[], &[600]);
    let receipt = residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (2, 5)
    );
    assert!(floor_below(&services, [1.5, 0.5]));

    // A quarter turn takes the east strip from +X to -Z: its cells run
    // north from the west strip's first one, and so does its floor.
    let turned = NativeSpatialContentArtifactInstance {
        quarter_turns: 1,
        ..place(9, east, 0)
    };
    let receipt = residency(&[turned], &[]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (3, 7)
    );
    assert_eq!(
        step([0.5, west_floor, 0.5], [0.5, 0.0, -1.5]).outcome,
        NativeNavigationPathOutcome::Reached
    );
    assert!(floor_below(&services, [0.5, -1.5]) && !floor_below(&services, [1.5, -0.5]));
    let receipt = residency(&[], &[9]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (2, 5)
    );

    // A world-origin commit moves every closure; a later placement lands
    // on the same grid.
    let mut prepared = NativeWorldOriginPreparedHandle::default();
    assert_eq!(
        unsafe {
            (api.world_origin.prepare)(
                api.world_origin.context,
                &NativeWorldOriginPrepareRequest {
                    session,
                    target_cell_x: 10,
                    target_cell_y: 0,
                    target_cell_z: 0,
                    entities: std::ptr::null(),
                    entities_len: 0,
                    exclude_outside_envelope: false,
                },
                &mut prepared,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut commit = NativeWorldOriginCommitReceipt::default();
    assert_eq!(
        unsafe {
            (api.world_origin.commit)(
                api.world_origin.context,
                NativeWorldOriginCommitRequest { prepared },
                &mut commit,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        step([-9.5, west_floor, 0.5], [-5.5, 0.0, 0.5]).outcome,
        NativeNavigationPathOutcome::Reached
    );
    assert!(floor_below(&services, [-5.5, 0.5]));
    assert!((floor_height(&services, [-5.5, 0.5]).unwrap() - 0.125).abs() < 1.0e-9);
    let receipt = residency(&[place(4, east, 5)], &[]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (3, 7)
    );
    assert_eq!(
        step([-9.5, west_floor, 0.5], [-3.5, 0.0, 0.5]).outcome,
        NativeNavigationPathOutcome::Reached
    );
    assert!(floor_below(&services, [-3.5, 0.5]));

    let receipt = residency(&[], &[1, 2, 4]).unwrap();
    assert_eq!(
        (receipt.instance_count, receipt.navigation_cell_count),
        (0, 0)
    );
    assert!(has_instance(&services, 500));
    // Unloading every closure keeps the rebased grid for the next one.
    residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
    assert!(floor_below(&services, [-8.5, 0.5]) && !floor_below(&services, [1.5, 0.5]));
    assert!((floor_height(&services, [-8.5, 0.5]).unwrap() - 0.375).abs() < 1.0e-9);
    assert_eq!(
        step([-9.5, west_floor, 0.5], [-8.5, west_floor, 0.5]).outcome,
        NativeNavigationPathOutcome::Reached
    );
    let _ = services.finish_call();
}

/// A navigation step on a 64-block composed city of about a million
/// walkable cells, against one block alone, aligned and translated.
/// `cargo test --release -p csharp-engine-services --lib measure_composed_navigation_step -- --ignored --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn measure_composed_navigation_step() {
    const BLOCK: usize = 128;
    const BLOCKS_PER_SIDE: i64 = 8;
    const STEPS: u32 = 200;
    let cells: Vec<String> = (0..BLOCK * BLOCK)
        .map(|index| {
            let (column, row) = (index % BLOCK, index / BLOCK);
            format!(
                r#"{{"column":{column},"row":{row},"level":0,"supportHeight":0.0,"walkable":true}}"#
            )
        })
        .collect();
    let block = format!(
        r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/block","bounds":{{"min":[0.0,-1.0,0.0],"max":[{BLOCK}.0,1.0,{BLOCK}.0]}},"collision":{{"positions":[[0.0,0.0,0.0],[{BLOCK}.0,0.0,0.0],[0.0,0.0,{BLOCK}.0],[{BLOCK}.0,0.0,{BLOCK}.0]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/block","config":{{"schemaVersion":1,"cellSize":1.0,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
        cells.join(",")
    );
    let mut content = BTreeMap::new();
    content.insert(
        "spatial/block.json".to_owned(),
        crate::ContentBytes::from(block.as_bytes()),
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
    let mut session = NativeSpatialSessionHandle::default();
    assert_eq!(
        unsafe {
            (api.spatial.create_session)(
                api.spatial.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 8,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let path = "spatial/block.json";
    let mut reference = NativeContentReferenceHandle::default();
    assert_eq!(
        unsafe {
            (api.content.open_reference)(
                api.content.context,
                &NativeContentOpenRequest {
                    path: NativeUtf8Slice {
                        bytes: path.as_ptr(),
                        len: path.len(),
                    },
                },
                &mut reference,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let instance = |index: i64, translation| NativeSpatialContentArtifactInstance {
        id: index as u64 + 1,
        content: reference,
        column_offset: (index % BLOCKS_PER_SIDE) * BLOCK as i64,
        level_offset: 0,
        row_offset: (index / BLOCKS_PER_SIDE) * BLOCK as i64,
        quarter_turns: 0,
        translation,
    };
    let residency = |admitted: &[NativeSpatialContentArtifactInstance], removed: &[u64]| {
        let mut receipt = NativeSpatialContentArtifactResidencyReceipt::default();
        assert_eq!(
            unsafe {
                (api.spatial.apply_content_artifact_residency)(
                    api.spatial.context,
                    &NativeSpatialContentArtifactResidencyRequest {
                        session,
                        admitted: admitted.as_ptr(),
                        admitted_len: admitted.len(),
                        removed: removed.as_ptr(),
                        removed_len: removed.len(),
                        navigation_grid_id: 7,
                        navigation_chunk_size: 8,
                        navigation_max_step_cells: 1,
                        deferred: false,
                    },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        receipt
    };
    let step = |from: [f32; 3], target: [f32; 3]| {
        let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        let mut step = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.spatial.evaluate_navigation_step)(
                    api.spatial.context,
                    &NativeNavigationStepRequest {
                        session,
                        from: vec3(from),
                        target: vec3(target),
                        max_step_units: 0.5,
                        max_visited: 64,
                        grid_id: 0,
                        ..Default::default()
                    },
                    &mut step,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        step
    };
    // Steps a few cells across the last block, which every layout holds.
    let last = BLOCKS_PER_SIDE * BLOCKS_PER_SIDE - 1;
    let corner = [last % BLOCKS_PER_SIDE, last / BLOCKS_PER_SIDE]
        .map(|offset| (offset * BLOCK as i64) as f32 + 10.5);
    let measure = |label: &str| {
        let from = [corner[0], 0.0, corner[1]];
        let target = [corner[0] + 3.0, 0.0, corner[1]];
        assert_eq!(
            step(from, target).outcome,
            NativeNavigationPathOutcome::Reached
        );
        let started = std::time::Instant::now();
        for _ in 0..STEPS {
            std::hint::black_box(step(from, target));
        }
        let per_step = started.elapsed() / STEPS;
        println!("{label}: {per_step:?} per step");
        per_step
    };
    let shifted = NativeVec3 {
        x: 0.25,
        y: 0.0,
        z: 0.25,
    };
    let mut results = Vec::new();
    for (layout, translation) in [("aligned", NativeVec3::default()), ("translated", shifted)] {
        let started = std::time::Instant::now();
        let one = residency(&[instance(last, translation)], &[]);
        println!(
            "{layout} single block: {} cells admitted in {:?}",
            one.navigation_cell_count,
            started.elapsed()
        );
        let single = measure(&format!("{layout} single block"));
        let rest: Vec<_> = (0..last)
            .map(|index| instance(index, translation))
            .collect();
        let started = std::time::Instant::now();
        let city = residency(&rest, &[]);
        println!(
            "{layout} city: {} cells admitted in {:?}",
            city.navigation_cell_count,
            started.elapsed()
        );
        let composed = measure(&format!("{layout} city"));
        results.push((layout, single, composed));
        let every: Vec<u64> = (0..=last).map(|index| index as u64 + 1).collect();
        residency(&[], &every);
        assert_eq!(
            step(
                [corner[0], 0.0, corner[1]],
                [corner[0] + 3.0, 0.0, corner[1]]
            )
            .outcome,
            NativeNavigationPathOutcome::StartNotWalkable,
            "removed blocks leave the lookup"
        );
    }
    let _ = services.finish_call();
    for (layout, single, composed) in results {
        assert!(
            composed < single * 4,
            "{layout}: a step on the city ({composed:?}) is not within a small factor of one block ({single:?})"
        );
    }
}

fn assert_spatial_admission_diagnostic(error: NativeOperationErrorReceipt, expected: &str) {
    assert_eq!(error.diagnostics_len, 1);
    let diagnostic = unsafe { *error.diagnostics };
    let text = |value: NativeUtf8Slice| unsafe {
        std::str::from_utf8(std::slice::from_raw_parts(value.bytes, value.len)).unwrap()
    };
    assert_eq!(text(diagnostic.code), expected);
    assert!(!text(diagnostic.message).is_empty());
}
