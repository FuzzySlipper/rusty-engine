use super::*;

fn replace_navigation(
    api: &NativeSpatialApi,
    session: NativeSpatialSessionHandle,
    cells: &[NativePlanarNavCell],
) {
    let mut receipt = NativeNavigationReplaceReceipt::default();
    assert_eq!(
        unsafe {
            (api.replace_navigation)(
                api.context,
                &NativeNavigationReplaceRequest {
                    session,
                    config: NativePlanarNavConfig {
                        grid_id: 1,
                        cell_size: 1.0,
                        chunk_size: 8,
                        max_step_cells: 1,
                    },
                    cells: cells.as_ptr(),
                    cells_len: cells.len(),
                },
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
}

#[test]
fn evaluate_navigation_step_returns_typed_facts_without_retained_state_mutation() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let cells = [
        NativePlanarNavCell { x: 0, y: 0, z: 0 },
        NativePlanarNavCell { x: 1, y: 0, z: 0 },
        NativePlanarNavCell { x: 2, y: 0, z: 0 },
    ];
    replace_navigation(&api, session, &cells);

    let retained = navigation_state_fingerprint(&bridge, session);
    let mut step = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 32),
                &mut step,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);
    // The step returns its whole path; copy it before the next call.
    let path = unsafe { std::slice::from_raw_parts(step.path, step.path_len) }.to_vec();
    assert_eq!(
        path.iter().map(|cell| cell.x).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(step.next_path_cell.x, 1);

    let assert_unchanged = |receipt: NativeNavigationStepResult,
                            expected: NativeNavigationPathOutcome| {
        assert_eq!(receipt.outcome, expected);
        assert_eq!(navigation_state_fingerprint(&bridge, session), retained);
    };

    let mut receipt = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 32),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::Reached);

    let mut non_finite = navigation_step_request(session, 32);
    non_finite.from.x = f32::NAN;
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                non_finite,
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::NonFinitePosition);

    // A bad step is refused before the path search: even with a budget
    // the search would refuse, the step is what is reported.
    for (max_step_units, max_visited) in [(0.0, 32), (-0.5, 32), (f32::NAN, 32), (-0.5, 0)] {
        let mut invalid_step = navigation_step_request(session, max_visited);
        invalid_step.max_step_units = max_step_units;
        assert_eq!(
            unsafe {
                (api.evaluate_navigation_step)(
                    api.context,
                    invalid_step,
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_unchanged(receipt, NativeNavigationPathOutcome::InvalidStep);
        assert_eq!(receipt.visited, 0);
    }

    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 0),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::InvalidQueryBudget);

    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 2),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::Reached);

    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 1),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_unchanged(receipt, NativeNavigationPathOutcome::NoPath);

    let invalid_session = NativeSpatialSessionHandle { value: u64::MAX };
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(invalid_session, 32),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        0
    );
    assert_eq!(navigation_state_fingerprint(&bridge, session), retained);
}

#[test]
fn evaluate_navigation_step_reports_no_path_and_missing_projection_without_state_changes() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let cells = [
        NativePlanarNavCell { x: 0, y: 0, z: 0 },
        NativePlanarNavCell { x: 2, y: 0, z: 0 },
    ];
    replace_navigation(&api, session, &cells);
    let retained = navigation_state_fingerprint(&bridge, session);

    let mut receipt = NativeNavigationStepResult::default();
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(session, 32),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(receipt.outcome, NativeNavigationPathOutcome::NoPath);
    assert_eq!(navigation_state_fingerprint(&bridge, session), retained);

    let no_navigation = create_session(&api);
    let no_navigation_revision = bridge
        .sessions
        .get(&no_navigation.value)
        .expect("live session")
        .navigation_revision;
    assert_eq!(
        unsafe {
            (api.evaluate_navigation_step)(
                api.context,
                navigation_step_request(no_navigation, 32),
                &mut receipt,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    assert_eq!(
        receipt.outcome,
        NativeNavigationPathOutcome::ProjectionUnavailable
    );
    let missing = bridge
        .sessions
        .get(&no_navigation.value)
        .expect("live session");
    assert!(missing.grid(0).is_none());
    assert_eq!(missing.navigation_revision, no_navigation_revision);
}

#[test]
fn a_non_finite_intermediate_cell_centre_refuses_the_step() {
    // The fixture strip with only the middle cell's support height raised
    // past the f32 range: the artifact admits it, and the step toward
    // that cell's centre would otherwise carry a NaN height.
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/csharp-spatial-artifact/valid.json");
    let valid: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture).unwrap()).unwrap();
    let step = |support_height: f64| {
        let mut artifact = valid.clone();
        artifact["navigation"]["cells"][1]["supportHeight"] = support_height.into();
        let path = "spatial/floor.json";
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::from([(
            path.to_owned(),
            crate::ContentBytes::from(serde_json::to_vec(&artifact).unwrap()),
        )]));
        let api = crate::content::api(&mut content);
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.open_reference)(
                    api.context,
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
        let mut bridge = RuntimeSpatialBridge::new();
        bridge.bind_content(&content);
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 8,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .expect("session creates");
        bridge
            .replace_content_artifact(&NativeSpatialContentArtifactReplaceRequest {
                session,
                content: reference,
                navigation_grid_id: 7,
                navigation_chunk_size: 8,
                navigation_max_step_cells: 1,
            })
            .expect("artifact admits");
        bridge
            .evaluate_navigation(NativeNavigationStepRequest {
                session,
                from: NativeVec3 {
                    x: 0.5,
                    y: 0.0,
                    z: 0.5,
                },
                target: NativeVec3 {
                    x: 2.5,
                    y: 0.0,
                    z: 0.5,
                },
                max_step_units: 0.5,
                max_visited: 32,
                grid_id: 0,
            })
            .expect("step evaluates")
    };

    let flat = step(0.0);
    assert_eq!(flat.outcome, NativeNavigationPathOutcome::Reached);
    assert_eq!(
        (
            flat.next_waypoint.x,
            flat.next_waypoint.y,
            flat.next_waypoint.z
        ),
        (1.0, 0.0, 0.5)
    );
    assert_eq!(flat.next_path_cell.x, 1);

    let raised = step(1e39);
    assert_eq!(
        raised.outcome,
        NativeNavigationPathOutcome::NonFinitePosition
    );
    assert_eq!(raised.reached, 0);
}

/// A floor of `FLOOR` cells with a pool four cells long and eight wide across
/// the straight way, on a grid the host names and on one derived from
/// collision. The step goes round it when that is cheaper, and through it
/// when it is not, along the weighted query's route.
#[test]
fn a_step_weighs_what_cells_cost() {
    const FLOOR: [i64; 2] = [30, 24];
    const GOAL_X: i64 = 25;
    const LANE_Z: i64 = 12;
    let in_pool = |cell: &NativePlanarNavCell| {
        (10..14).contains(&cell.x) && (LANE_Z - 4..LANE_Z + 4).contains(&cell.z)
    };
    let columns = || (0..FLOOR[0]).flat_map(|x| (0..FLOOR[1]).map(move |z| (x, z)));
    for from_collision in [false, true] {
        let mut bridge = RuntimeSpatialBridge::new();
        let api = api(&mut bridge);
        let session = create_session(&api);
        let y = i64::from(from_collision);
        let cells: Vec<_> = columns()
            .map(|(x, z)| NativePlanarNavCell { x, y, z })
            .collect();
        if from_collision {
            let floor = columns().map(|(x, z)| [x, 0, z]);
            bridge.sessions.get_mut(&session.value).unwrap().scene =
                Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 8, floor).unwrap());
            let mut request = collision_navigation_request(session);
            (request.world_max.x, request.world_max.z) = (FLOOR[0] as f32, FLOOR[1] as f32);
            request.config.maximum_cells = 4096;
            let receipt = bridge.replace_collision_navigation(&request).unwrap();
            assert_eq!(receipt.walkable_cell_count as usize, cells.len());
        } else {
            replace_navigation(&api, session, &cells);
        }
        let mut route = |pool_cost: u64, pool_allowed: bool| {
            let pool: Vec<_> = cells
                .iter()
                .filter(|cell| in_pool(cell))
                .map(|&cell| NativeNavigationTraversalCell {
                    cell,
                    allowed: pool_allowed,
                    traversal_cost: pool_cost,
                })
                .collect();
            assert_eq!(pool.len(), 32);
            let mut receipt = NativeNavigationTraversalReplaceReceipt::default();
            assert_eq!(
                unsafe {
                    (api.replace_navigation_traversal)(
                        api.context,
                        &NativeNavigationTraversalReplaceRequest {
                            session,
                            cells: pool.as_ptr(),
                            cells_len: pool.len(),
                            grid_id: 0,
                        },
                        &mut receipt,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            let at = |x: i64| NativeVec3 {
                x: x as f32 + 0.5,
                y: y as f32 + 0.02,
                z: LANE_Z as f32 + 0.5,
            };
            let request = NativeNavigationStepRequest {
                from: at(0),
                target: at(GOAL_X),
                ..navigation_step_request(session, 4096)
            };
            assert_waypoint_matches_step(&mut bridge, request);
            let step = bridge.evaluate_navigation(request).unwrap();
            assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);
            let path = unsafe { std::slice::from_raw_parts(step.path, step.path_len) }.to_vec();
            let visited = step.visited;
            let ends = [0, GOAL_X].map(|x| NativePlanarNavCell { x, y, z: LANE_Z });
            let weighted = bridge
                .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
                    session,
                    start: ends[0],
                    goal: ends[1],
                    max_visited: 4096,
                    grid_id: 0,
                })
                .unwrap();
            let cheapest =
                unsafe { std::slice::from_raw_parts(weighted.path, weighted.path_len) }.to_vec();
            let wet = path.iter().filter(|cell| in_pool(cell)).count();
            (path, wet, cheapest, visited)
        };

        let (dear, wet, cheapest, _) = route(20, true);
        assert_eq!((dear.len(), wet), (34, 0));
        assert_eq!(format!("{dear:?}"), format!("{cheapest:?}"));
        let (cheap, wet, cheapest, _) = route(2, true);
        assert_eq!((cheap.len(), wet), (26, 4));
        assert_eq!(format!("{cheap:?}"), format!("{cheapest:?}"));

        // With nothing costly the search is the ordinary one, which stops
        // at the goal as it finds it.
        let (plain, wet, _, visited) = route(1, true);
        assert_eq!((plain.len(), wet, visited), (26, 4, 26));
        // A closed cell's cost is never paid, so it doesn't count as costly.
        let (closed, wet, _, visited) = route(20, false);
        assert_eq!((closed.len(), wet), (34, 0));
        assert_eq!(visited, route(1, false).3);
    }
}

/// A passage with a doorway to the ground outside, and a room at its end that
/// nothing leads into. With the way to the room asked for, the nearest place
/// is outside while the doorway is open; once its cells are closed, by
/// themselves or by an area, it is one in the passage, on the walker's side of
/// the door.
#[test]
fn the_nearest_place_is_on_the_walkers_side_of_closed_cells() {
    const SIZE: [i64; 2] = [10, 12];
    const DOORWAY: [[i64; 2]; 2] = [[3, 4], [3, 5]];
    let wall = |[x, z]: [i64; 2]| {
        let along = (x == 0 || x == 3) && !DOORWAY.contains(&[x, z]);
        along || (x < 3 && (z == 3 || z == 11))
    };
    let mut voxels = Vec::new();
    for x in 0..SIZE[0] {
        for z in 0..SIZE[1] {
            let height = if wall([x, z]) { 4 } else { 1 };
            voxels.extend((0..height).map(|y| [x, y, z]));
        }
    }
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    bridge.sessions.get_mut(&session.value).unwrap().scene =
        Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap());
    let mut request = collision_navigation_request(session);
    (request.world_max.x, request.world_max.z) = (SIZE[0] as f32, SIZE[1] as f32);
    request.config.maximum_cells = 1024;
    bridge.replace_collision_navigation(&request).unwrap();
    let door = NativeNavigationArea {
        id: 1,
        min: NativeVec3 {
            x: 3.0,
            y: 1.0,
            z: 4.0,
        },
        max: NativeVec3 {
            x: 4.0,
            y: 2.0,
            z: 6.0,
        },
        allowed: false,
        traversal_cost: 1,
    };
    let close = |cells: &[[i64; 2]], areas: &[NativeNavigationArea]| {
        let cells: Vec<_> = cells
            .iter()
            .map(|&[x, z]| NativeNavigationTraversalCell {
                cell: NativePlanarNavCell { x, y: 1, z },
                allowed: false,
                traversal_cost: 1,
            })
            .collect();
        let status = unsafe {
            (api.replace_navigation_traversal)(
                api.context,
                &NativeNavigationTraversalReplaceRequest {
                    session,
                    cells: cells.as_ptr(),
                    cells_len: cells.len(),
                    grid_id: 0,
                },
                &mut NativeNavigationTraversalReplaceReceipt::default(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, ABI_OK);
        let status = unsafe {
            (api.set_navigation_areas)(
                api.context,
                &NativeNavigationAreasRequest {
                    session,
                    areas: areas.as_ptr(),
                    areas_len: areas.len(),
                    removed: [door.id].as_ptr(),
                    removed_len: 1,
                    grid_id: 0,
                },
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, ABI_OK);
    };
    // Both calls, which `assert_waypoint_matches_step` holds to one answer.
    let mut go = |target: NativeVec3| {
        let at = |x: f32, z: f32| NativeVec3 { x, y: 1.02, z };
        let request = NativeNavigationStepRequest {
            from: at(1.5, 9.5),
            target: at(target.x, target.z),
            ..navigation_step_request(session, 4096)
        };
        assert_waypoint_matches_step(&mut bridge, request)
    };
    let room = NativeVec3 {
        x: 2.5,
        y: 1.0,
        z: 1.5,
    };
    for (closed, areas, nearest, searches) in [
        (&[][..], &[][..], [4, 1], false),
        (&DOORWAY[..], &[], [2, 4], true),
        (&[], &[door], [2, 4], true),
        (&[], &[], [4, 1], false),
    ] {
        close(closed, areas);
        let answer = go(room);
        assert_eq!(answer.outcome, NativeNavigationPathOutcome::NoPath);
        assert!(answer.nearest_present);
        let cell = answer.nearest_cell;
        assert_eq!([cell.x, cell.z], nearest, "{closed:?} {areas:?}");
        assert_eq!(answer.visited > 0, searches, "{closed:?} {areas:?}");
        // The walker can go there.
        let there = go(answer.nearest);
        assert_eq!(there.outcome, NativeNavigationPathOutcome::Reached);
    }
}
