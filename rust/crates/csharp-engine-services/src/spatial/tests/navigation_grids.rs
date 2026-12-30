use super::*;

#[test]
fn collision_navigation_projects_retained_collision_and_evaluation_reuses_overlay() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::new(
        VoxelCollisionScene::from_solid_voxels(1.0, 8, [[0, 0, 0], [1, 0, 0], [2, 0, 0]]).unwrap(),
    );
    let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_collision_navigation)(
                api.context,
                &collision_navigation_request(session),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(receipt.walkable_cell_count, 3);
    let projection = bridge
        .sessions
        .get(&session.value)
        .unwrap()
        .grid(0)
        .unwrap();
    assert_eq!(
        projection.kind(),
        NativeNavigationProjectionKind::CollisionDerived
    );
    assert!(
        projection.voxel_world().is_none(),
        "a mesh-derived surface is not a volumetric free-space grid"
    );

    let mut step = navigation_step_request(session, 32);
    step.from.y = 1.02;
    step.target.y = 1.02;
    let mut evaluated = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(api.context, &step, &mut evaluated, std::ptr::null_mut())
        },
        ABI_OK
    );
    assert_eq!(evaluated.outcome, NativeNavigationPathOutcome::Reached);

    let before = navigation_state_fingerprint(&bridge, session);
    for (minimum, maximum) in [(-f32::MAX, f32::MAX), (f32::MAX / 2.0, f32::MAX)] {
        let mut invalid = collision_navigation_request(session);
        invalid.world_min.x = minimum;
        invalid.world_max.x = maximum;
        assert_ne!(
            unsafe {
                (api.replace_collision_navigation)(
                    api.context,
                    &invalid,
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(navigation_state_fingerprint(&bridge, session), before);
    }

    let blocked = [NativeNavigationTraversalCell {
        cell: NativePlanarNavCell { x: 1, y: 1, z: 0 },
        allowed: false,
        traversal_cost: 1,
    }];
    let mut overlay = NativeNavigationTraversalReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_navigation_traversal)(
                api.context,
                &NativeNavigationTraversalReplaceRequest {
                    session,
                    cells: blocked.as_ptr(),
                    cells_len: blocked.len(),
                    grid_id: 0,
                },
                &mut overlay,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(api.context, &step, &mut evaluated, std::ptr::null_mut())
        },
        ABI_OK
    );
    assert_eq!(evaluated.outcome, NativeNavigationPathOutcome::NoPath);
}

#[test]
fn collision_navigation_connects_an_offset_quarter_meter_step_with_character_edges() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let vertices = [
        NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 1.0,
        },
        NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        },
        // The riser is offset inside the route's first cell-to-cell span,
        // matching the west-mouth failure shape rather than an aligned
        // grid stair.
        NativeVec3 {
            x: 0.75,
            y: 0.25,
            z: 0.0,
        },
        NativeVec3 {
            x: 3.0,
            y: 0.25,
            z: 0.0,
        },
        NativeVec3 {
            x: 3.0,
            y: 0.25,
            z: 1.0,
        },
        NativeVec3 {
            x: 0.75,
            y: 0.25,
            z: 1.0,
        },
        NativeVec3 {
            x: 0.75,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 0.75,
            y: 0.0,
            z: 1.0,
        },
    ];
    let triangles = [
        NativeTriangle { a: 0, b: 2, c: 1 },
        NativeTriangle { a: 0, b: 3, c: 2 },
        NativeTriangle { a: 4, b: 6, c: 5 },
        NativeTriangle { a: 4, b: 7, c: 6 },
        NativeTriangle { a: 8, b: 9, c: 7 },
        NativeTriangle { a: 8, b: 7, c: 4 },
    ];
    let assets = [NativeStaticMeshAsset {
        id: 40,
        mesh_resource: NativeMeshResourceReference { value: 0 },
        first_vertex: 0,
        vertex_count: vertices.len() as u32,
        first_triangle: 0,
        triangle_count: triangles.len() as u32,
    }];
    let instances = [NativeStaticMeshInstance {
        id: 40,
        asset: 40,
        transform: NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                w: 1.0,
                ..Default::default()
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
    }];
    let mut collision = NativeCollisionReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_collision)(
                api.context,
                &NativeCollisionReplaceRequest {
                    session,
                    assets: assets.as_ptr(),
                    assets_len: assets.len(),
                    vertices: vertices.as_ptr(),
                    vertices_len: vertices.len(),
                    triangles: triangles.as_ptr(),
                    triangles_len: triangles.len(),
                    instances: instances.as_ptr(),
                    instances_len: instances.len(),
                },
                &mut collision,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let navigation = collision_navigation_request(session);
    let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_collision_navigation)(
                api.context,
                &navigation,
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(receipt.walkable_cell_count, 3);

    let request = NativeNavigationPathRequest {
        session,
        start: NativePlanarNavCell { x: 0, y: 0, z: 0 },
        goal: NativePlanarNavCell { x: 2, y: 0, z: 0 },
        max_visited: 32,
        grid_id: 0,
        ..Default::default()
    };
    let path = bridge.request_navigation_path(request).unwrap();
    assert_eq!(path.outcome, NativeNavigationPathOutcome::Reached);
    let weighted = bridge
        .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
            session,
            start: request.start,
            goal: request.goal,
            max_visited: request.max_visited,
            grid_id: 0,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(weighted.outcome, NativeNavigationPathOutcome::Reached);

    let mut step = navigation_step_request(session, 32);
    step.from.y = 0.02;
    step.target.y = 0.27;
    let evaluated = bridge.evaluate_navigation(step).unwrap();
    assert_eq!(evaluated.outcome, NativeNavigationPathOutcome::Reached);
    let waypoint = assert_waypoint_matches_step(&mut bridge, step);
    assert_eq!(waypoint.path_cells as usize, path.path_len);
    let off_the_grid = assert_waypoint_matches_step(
        &mut bridge,
        NativeNavigationStepRequest {
            target: NativeVec3 {
                x: 900.0,
                ..step.target
            },
            ..step
        },
    );
    assert_eq!(
        off_the_grid.outcome,
        NativeNavigationPathOutcome::GoalNotWalkable
    );
    assert_eq!(off_the_grid.path_cells, 0);

    let reverse = bridge
        .request_navigation_path(NativeNavigationPathRequest {
            start: request.goal,
            goal: request.start,
            ..request
        })
        .unwrap();
    assert_eq!(reverse.outcome, NativeNavigationPathOutcome::Reached);
}

#[test]
fn collision_navigation_uses_retained_static_mesh_support_and_wall_clearance() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let vertices = [
        NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 3.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 3.0,
            y: 0.0,
            z: 1.0,
        },
        NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        },
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 1.0,
            y: 0.0,
            z: 1.0,
        },
        NativeVec3 {
            x: 1.0,
            y: 2.0,
            z: 1.0,
        },
        NativeVec3 {
            x: 1.0,
            y: 2.0,
            z: 0.0,
        },
    ];
    let triangles = [
        NativeTriangle { a: 0, b: 2, c: 1 },
        NativeTriangle { a: 0, b: 3, c: 2 },
        NativeTriangle { a: 4, b: 6, c: 5 },
        NativeTriangle { a: 4, b: 7, c: 6 },
    ];
    let assets = [NativeStaticMeshAsset {
        id: 19,
        mesh_resource: NativeMeshResourceReference { value: 0 },
        first_vertex: 0,
        vertex_count: vertices.len() as u32,
        first_triangle: 0,
        triangle_count: 2,
    }];
    let instances = [NativeStaticMeshInstance {
        id: 20,
        asset: 19,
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
    let mut collision = NativeCollisionReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_collision)(
                api.context,
                &NativeCollisionReplaceRequest {
                    session,
                    assets: assets.as_ptr(),
                    assets_len: assets.len(),
                    vertices: vertices.as_ptr(),
                    vertices_len: vertices.len(),
                    triangles: triangles.as_ptr(),
                    triangles_len: triangles.len(),
                    instances: instances.as_ptr(),
                    instances_len: instances.len(),
                },
                &mut collision,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_collision_navigation)(
                api.context,
                &collision_navigation_request(session),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        receipt.walkable_cell_count, 3,
        "static mesh floor provides support"
    );
    let low_ceiling_vertices = [
        NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 3.0,
            y: 0.0,
            z: 0.0,
        },
        NativeVec3 {
            x: 3.0,
            y: 0.0,
            z: 1.0,
        },
        NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        },
        NativeVec3 {
            x: 0.0,
            y: 0.5,
            z: 0.0,
        },
        NativeVec3 {
            x: 3.0,
            y: 0.5,
            z: 0.0,
        },
        NativeVec3 {
            x: 3.0,
            y: 0.5,
            z: 1.0,
        },
        NativeVec3 {
            x: 0.0,
            y: 0.5,
            z: 1.0,
        },
    ];
    let low_ceiling_triangles = [
        NativeTriangle { a: 0, b: 2, c: 1 },
        NativeTriangle { a: 0, b: 3, c: 2 },
        NativeTriangle { a: 4, b: 5, c: 6 },
        NativeTriangle { a: 4, b: 6, c: 7 },
    ];
    let low_ceiling_asset = [NativeStaticMeshAsset {
        id: 21,
        mesh_resource: NativeMeshResourceReference { value: 0 },
        first_vertex: 0,
        vertex_count: low_ceiling_vertices.len() as u32,
        first_triangle: 0,
        triangle_count: low_ceiling_triangles.len() as u32,
    }];
    let low_ceiling_instance = [NativeStaticMeshInstance {
        id: 22,
        asset: 21,
        transform: instances[0].transform,
    }];
    assert_eq!(
        unsafe {
            (api.replace_collision)(
                api.context,
                &NativeCollisionReplaceRequest {
                    session,
                    assets: low_ceiling_asset.as_ptr(),
                    assets_len: 1,
                    vertices: low_ceiling_vertices.as_ptr(),
                    vertices_len: low_ceiling_vertices.len(),
                    triangles: low_ceiling_triangles.as_ptr(),
                    triangles_len: low_ceiling_triangles.len(),
                    instances: low_ceiling_instance.as_ptr(),
                    instances_len: 1,
                },
                &mut collision,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.replace_collision_navigation)(
                api.context,
                &collision_navigation_request(session),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut low_step = navigation_step_request(session, 32);
    low_step.from.y = 0.02;
    low_step.target.y = 0.02;
    let mut low_receipt = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                &low_step,
                &mut low_receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        low_receipt.outcome,
        NativeNavigationPathOutcome::StartNotWalkable,
        "a roof support cannot relabel the lower floor as walkable"
    );
    let wall_assets = [NativeStaticMeshAsset {
        triangle_count: triangles.len() as u32,
        ..assets[0]
    }];
    assert_eq!(
        unsafe {
            (api.replace_collision)(
                api.context,
                &NativeCollisionReplaceRequest {
                    session,
                    assets: wall_assets.as_ptr(),
                    assets_len: wall_assets.len(),
                    vertices: vertices.as_ptr(),
                    vertices_len: vertices.len(),
                    triangles: triangles.as_ptr(),
                    triangles_len: triangles.len(),
                    instances: instances.as_ptr(),
                    instances_len: instances.len(),
                },
                &mut collision,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        unsafe {
            (api.replace_collision_navigation)(
                api.context,
                &collision_navigation_request(session),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        receipt.walkable_cell_count, 3,
        "standing capsules remain valid on either side of a thin wall"
    );
    let mut step = navigation_step_request(session, 32);
    step.from.y = 0.02;
    step.target.y = 0.02;
    let mut evaluated = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(api.context, &step, &mut evaluated, std::ptr::null_mut())
        },
        ABI_OK
    );
    assert_eq!(
        evaluated.outcome,
        NativeNavigationPathOutcome::NoPath,
        "edge admission prevents a route from crossing the thin wall"
    );
    let path = bridge
        .request_navigation_path(NativeNavigationPathRequest {
            session,
            start: NativePlanarNavCell { x: 0, y: 0, z: 0 },
            goal: NativePlanarNavCell { x: 2, y: 0, z: 0 },
            max_visited: 32,
            grid_id: 0,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(path.outcome, NativeNavigationPathOutcome::NoPath);
    let weighted = bridge
        .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
            session,
            start: NativePlanarNavCell { x: 0, y: 0, z: 0 },
            goal: NativePlanarNavCell { x: 2, y: 0, z: 0 },
            max_visited: 32,
            grid_id: 0,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(weighted.outcome, NativeNavigationPathOutcome::NoPath);
}

#[test]
fn volumetric_weighted_navigation_bridge_retains_overlay_and_source_identity() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let solids = [NativePlanarNavCell { x: 0, y: 0, z: 0 }];
    let navigation_config = NativePlanarNavConfig {
        grid_id: 0,
        cell_size: 1.0,
        chunk_size: 8,
        max_step_cells: 1,
        steps: NativeNavigationSteps::Straight,
    };
    let mut navigation_receipt = NativeNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_voxel_navigation)(
                api.context,
                &NativeNavigationVoxelReplaceRequest {
                    session,
                    config: navigation_config,
                    agent_height_voxels: 1,
                    require_solid_floor: false,
                    solid_cells: solids.as_ptr(),
                    solid_cells_len: solids.len(),
                },
                &mut navigation_receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );

    let overlay_cells = [NativeNavigationVolumetricTraversalCell {
        cell: NativePlanarNavCell { x: 0, y: 2, z: 0 },
        allowed: true,
        traversal_cost: 4,
    }];
    let mut overlay_receipt = NativeNavigationVolumetricTraversalReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_volumetric_navigation_traversal)(
                api.context,
                &NativeNavigationVolumetricTraversalReplaceRequest {
                    session,
                    cells: overlay_cells.as_ptr(),
                    cells_len: overlay_cells.len(),
                    grid_id: 0,
                },
                &mut overlay_receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(overlay_receipt.traversal_cell_count, 1);
    assert_ne!(overlay_receipt.volumetric_source_hash, 0);

    let mut readout = NativeNavigationVolumetricWeightedPathResult::default();
    assert_eq!(
        unsafe {
            (api.request_weighted_volumetric_navigation_path)(
                api.context,
                NativeNavigationVolumetricWeightedPathRequest {
                    session,
                    start: NativePlanarNavCell { x: 0, y: 1, z: 0 },
                    goal: NativePlanarNavCell { x: 0, y: 2, z: 0 },
                    max_visited: 4096,
                    config: NativeNavigationVolumetricConfig {
                        size_x: 1,
                        size_y: 1,
                        size_z: 1,
                        neighbor_set: NativeNavigationVolumetricNeighborSet::Faces6,
                        vertical_policy: NativeNavigationVolumetricVerticalPolicy::AllowVertical,
                        traversal_rule: NativeNavigationVolumetricTraversalRule::EmptyCells,
                    },
                    grid_id: 0,
                },
                &mut readout,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(readout.outcome, NativeNavigationPathOutcome::Reached);
    assert_eq!(readout.total_traversal_cost, 4);
    assert_eq!(readout.path_len, 2);
    assert_eq!(
        readout.volumetric_source_hash,
        overlay_receipt.volumetric_source_hash
    );

    let mut clear_receipt = NativeNavigationVolumetricTraversalReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.clear_volumetric_navigation_traversal)(
                api.context,
                NativeNavigationVolumetricTraversalClearRequest {
                    session,
                    grid_id: 0,
                },
                &mut clear_receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(clear_receipt.traversal_cell_count, 0);
    assert_eq!(
        clear_receipt.volumetric_source_hash,
        readout.volumetric_source_hash
    );
}

/// Commits `session`'s world origin to `target` and returns how far local
/// coordinates moved: origin before minus origin after.
pub(in crate::spatial) fn commit_world_origin(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    target: [i64; 3],
) -> [f32; 3] {
    let world_origin = crate::world_origin::api(bridge);
    let request = NativeWorldOriginPrepareRequest {
        session,
        target_cell_x: target[0],
        target_cell_y: target[1],
        target_cell_z: target[2],
        entities: std::ptr::null(),
        entities_len: 0,
        exclude_outside_envelope: false,
    };
    let mut prepared = NativeWorldOriginPreparedHandle::default();
    assert_eq!(
        unsafe {
            (world_origin.prepare)(
                world_origin.context,
                &request,
                &mut prepared,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let mut receipt = NativeWorldOriginCommitReceipt::default();
    assert_eq!(
        unsafe {
            (world_origin.commit)(
                world_origin.context,
                NativeWorldOriginCommitRequest { prepared },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    [
        receipt.origin_before_cell_x - receipt.origin_after_cell_x,
        receipt.origin_before_cell_y - receipt.origin_after_cell_y,
        receipt.origin_before_cell_z - receipt.origin_after_cell_z,
    ]
    .map(|value| value as f32)
}

/// One navigation step with its path copied out of bridge storage.
fn navigation_step(
    api: &NativeSpatialApi,
    session: NativeSpatialSessionHandle,
    from: [f32; 3],
    target: [f32; 3],
) -> (NativeNavigationStepResult, Vec<NativePlanarNavCell>) {
    let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
    let mut step = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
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
    let path = if step.path_len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(step.path, step.path_len) }.to_vec()
    };
    (step, path)
}

/// Takes the same step before and after two origin commits (one by a
/// non-whole number of cells, one moving every axis) and checks that the
/// route, its cells and overlays are unchanged while every returned
/// position moved with local coordinates.
fn assert_navigation_follows_origin(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    from: [f32; 3],
    target: [f32; 3],
    unreachable: Option<[f32; 3]>,
) {
    let api = api(bridge);
    let translated =
        |point: [f32; 3], delta: [f32; 3]| [0, 1, 2].map(|axis| point[axis] + delta[axis]);
    let close = |left: NativeVec3, right: [f32; 3]| {
        (left.x - right[0]).abs() < 1.0e-3
            && (left.y - right[1]).abs() < 1.0e-3
            && (left.z - right[2]).abs() < 1.0e-3
    };
    let at = |value: NativeVec3| [value.x, value.y, value.z];
    let cells = |path: &[NativePlanarNavCell]| {
        path.iter()
            .map(|cell| (cell.x, cell.y, cell.z))
            .collect::<Vec<_>>()
    };
    let (before, before_path) = navigation_step(&api, session, from, target);
    assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);
    let before_nearest = unreachable.map(|goal| navigation_step(&api, session, from, goal).0);
    if let Some(nearest) = before_nearest {
        assert_eq!(nearest.outcome, NativeNavigationPathOutcome::NoPath);
        assert!(nearest.nearest_present);
    }
    let retained = navigation_state_fingerprint(bridge, session);

    let mut moved = [0.0_f32; 3];
    for origin in [[1_000, 3, 5], [-7, -2, 999]] {
        let delta = commit_world_origin(bridge, session, origin);
        moved = translated(moved, delta);
        let (after, after_path) = navigation_step(
            &api,
            session,
            translated(from, moved),
            translated(target, moved),
        );
        assert_eq!(
            after.outcome,
            NativeNavigationPathOutcome::Reached,
            "after {origin:?}"
        );
        assert_eq!(
            cells(&after_path),
            cells(&before_path),
            "the route changed after {origin:?}"
        );
        assert_eq!(
            cells(&[after.next_path_cell]),
            cells(&[before.next_path_cell])
        );
        assert!(
            close(
                after.next_waypoint,
                translated(at(before.next_waypoint), moved)
            ),
            "waypoint {:?} did not move with the origin by {moved:?} from {:?}",
            after.next_waypoint,
            before.next_waypoint
        );
        if let (Some(goal), Some(nearest)) = (unreachable, before_nearest) {
            let (after, _) = navigation_step(
                &api,
                session,
                translated(from, moved),
                translated(goal, moved),
            );
            assert_eq!(after.outcome, NativeNavigationPathOutcome::NoPath);
            assert_eq!(cells(&[after.nearest_cell]), cells(&[nearest.nearest_cell]));
            assert!(close(after.nearest, translated(at(nearest.nearest), moved)));
        }
        assert_eq!(
            navigation_state_fingerprint(bridge, session),
            retained,
            "a commit changed the retained navigation"
        );
        let (stale, _) = navigation_step(&api, session, from, target);
        assert_ne!(
            stale.outcome,
            NativeNavigationPathOutcome::Reached,
            "the pre-commit local position still navigated after {origin:?}"
        );
    }
}

#[test]
fn host_walkable_navigation_follows_world_origin_commits() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    // Two rows of 0.8 m cells, an island at x = 5, and a closed cell the
    // route detours around.
    let mut cells: Vec<_> = (0..3)
        .flat_map(|x| (0..2).map(move |z| NativePlanarNavCell { x, y: 0, z }))
        .collect();
    cells.push(NativePlanarNavCell { x: 5, y: 0, z: 0 });
    let mut receipt = NativeNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_navigation)(
                api.context,
                &NativeNavigationReplaceRequest {
                    session,
                    config: NativePlanarNavConfig {
                        grid_id: 1,
                        cell_size: 0.8,
                        chunk_size: 8,
                        max_step_cells: 1,
                        steps: NativeNavigationSteps::Straight,
                    },
                    cells: cells.as_ptr(),
                    cells_len: cells.len(),
                    edges: std::ptr::null(),
                    edges_len: 0,
                },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let closed = [NativeNavigationTraversalCell {
        cell: NativePlanarNavCell { x: 1, y: 0, z: 0 },
        allowed: false,
        traversal_cost: 1,
    }];
    let mut overlay = NativeNavigationTraversalReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_navigation_traversal)(
                api.context,
                &NativeNavigationTraversalReplaceRequest {
                    session,
                    cells: closed.as_ptr(),
                    cells_len: closed.len(),
                    grid_id: 0,
                },
                &mut overlay,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let (detour, path) = navigation_step(&api, session, [0.4, 0.4, 0.4], [2.0, 0.4, 0.4]);
    assert_eq!(detour.outcome, NativeNavigationPathOutcome::Reached);
    assert!(path.iter().all(|cell| cell.x != 1 || cell.z != 0));
    assert_navigation_follows_origin(
        &mut bridge,
        session,
        [0.4, 0.4, 0.4],
        [2.0, 0.4, 0.4],
        Some([4.4, 0.4, 0.4]),
    );
}

#[test]
fn collision_and_voxel_derived_navigation_follow_world_origin_commits() {
    let floor = || (0..3).flat_map(|x| (0..2).map(move |z| [x, 0, z]));

    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    bridge.sessions.get_mut(&session.value).unwrap().scene =
        Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 8, floor()).unwrap());
    let mut request = collision_navigation_request(session);
    request.world_max.z = 2.0;
    let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_collision_navigation)(
                api.context,
                &request,
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(receipt.walkable_cell_count, 6);
    assert_navigation_follows_origin(
        &mut bridge,
        session,
        [0.5, 1.02, 0.5],
        [2.5, 1.02, 1.5],
        None,
    );
    // A publication after the commits derives in the current frame, where
    // the floor moved by the commits' total (7, 2, -999).
    let [x, y, z] = [7.0, 2.0, -999.0];
    let mut republished = request;
    republished.world_min = NativeVec3 { x, y, z };
    republished.world_max = NativeVec3 {
        x: x + 3.0,
        y: y + 3.0,
        z: z + 2.0,
    };
    assert_eq!(
        unsafe {
            (api.replace_collision_navigation)(
                api.context,
                &republished,
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(receipt.walkable_cell_count, 6);
    assert_eq!(
        receipt.reused_column_count, 6,
        "the cache moved with whole cells"
    );
    let (step, _) = navigation_step(
        &api,
        session,
        [x + 0.5, y + 1.02, z + 0.5],
        [x + 2.5, y + 1.02, z + 1.5],
    );
    assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);

    let mut bridge = RuntimeSpatialBridge::new();
    let api = super::api(&mut bridge);
    let session = create_session(&api);
    let solids: Vec<_> = floor()
        .map(|[x, y, z]| NativePlanarNavCell { x, y, z })
        .collect();
    let mut receipt = NativeNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_voxel_navigation)(
                api.context,
                &NativeNavigationVoxelReplaceRequest {
                    session,
                    config: NativePlanarNavConfig {
                        grid_id: 0,
                        cell_size: 1.0,
                        chunk_size: 8,
                        max_step_cells: 1,
                        steps: NativeNavigationSteps::Straight,
                    },
                    agent_height_voxels: 1,
                    require_solid_floor: true,
                    solid_cells: solids.as_ptr(),
                    solid_cells_len: solids.len(),
                },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(receipt.walkable_cell_count, 6);
    assert_navigation_follows_origin(&mut bridge, session, [0.5, 1.5, 0.5], [2.5, 1.5, 1.5], None);
}
