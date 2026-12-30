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
                &navigation_step_request(session, 32),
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
                &navigation_step_request(session, 32),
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
                &non_finite,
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
                    &invalid_step,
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
                &navigation_step_request(session, 0),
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
                &navigation_step_request(session, 2),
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
                &navigation_step_request(session, 1),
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
                &navigation_step_request(invalid_session, 32),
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
                &navigation_step_request(session, 32),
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
                &navigation_step_request(no_navigation, 32),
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
                ..Default::default()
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
                    ..Default::default()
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
        ..Default::default()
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

#[test]
fn a_search_can_leave_out_dear_and_closed_navigation_areas() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);

    // 16 × 10 grid (1 m cells): straight way along z = 7..10, longer detour
    // along z = 0..3, separated by an unwalkable wall at x = 3..13, z = 3..7.
    let mut cells = Vec::new();
    for x in 0..16i64 {
        for z in 0..10i64 {
            if (3..13).contains(&x) && (3..7).contains(&z) {
                continue;
            }
            cells.push(NativePlanarNavCell { x, y: 0, z });
        }
    }
    replace_navigation(&api, session, &cells);

    let set_areas = |areas: &[NativeNavigationArea], removed: &[u64]| {
        let status = unsafe {
            (api.set_navigation_areas)(
                api.context,
                &NativeNavigationAreasRequest {
                    session,
                    areas: areas.as_ptr(),
                    areas_len: areas.len(),
                    removed: removed.as_ptr(),
                    removed_len: removed.len(),
                    grid_id: 0,
                },
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, ABI_OK);
    };

    let area_box = |id: u64, kind: NativeNavigationAreaKind, cost: u64| NativeNavigationArea {
        id,
        min: NativeVec3 {
            x: 6.0,
            y: -1.0,
            z: 7.0,
        },
        max: NativeVec3 {
            x: 10.0,
            y: 2.0,
            z: 10.0,
        },
        kind,
        traversal_cost: cost,
        ..Default::default()
    };

    let start_cell = NativePlanarNavCell { x: 1, y: 0, z: 8 };
    let goal_cell = NativePlanarNavCell { x: 14, y: 0, z: 8 };
    let start_pos = NativeVec3 {
        x: 1.5,
        y: 0.5,
        z: 8.5,
    };
    let goal_pos = NativeVec3 {
        x: 14.5,
        y: 0.5,
        z: 8.5,
    };

    let step_path = |bridge: &mut RuntimeSpatialBridge,
                     from: NativeVec3,
                     target: NativeVec3,
                     ignored: &[u64]| {
        let request = NativeNavigationStepRequest {
            session,
            from,
            target,
            max_step_units: 0.5,
            max_visited: 4096,
            grid_id: 0,
            ignored_areas: ignored.as_ptr(),
            ignored_areas_len: ignored.len(),
        };
        assert_waypoint_matches_step(bridge, request);
        let res = bridge.evaluate_navigation(request).unwrap();
        let path = if res.path_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(res.path, res.path_len) }
                .iter()
                .map(|c| [c.x, c.y, c.z])
                .collect()
        };
        (res.outcome, path)
    };

    let unweighted_path = |bridge: &mut RuntimeSpatialBridge, ignored: &[u64]| {
        let res = bridge
            .request_navigation_path(NativeNavigationPathRequest {
                session,
                start: start_cell,
                goal: goal_cell,
                max_visited: 4096,
                grid_id: 0,
                ignored_areas: ignored.as_ptr(),
                ignored_areas_len: ignored.len(),
            })
            .unwrap();
        let path = if res.path_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(res.path, res.path_len) }
                .iter()
                .map(|c| [c.x, c.y, c.z])
                .collect()
        };
        (res.outcome, path)
    };

    let weighted_path = |bridge: &mut RuntimeSpatialBridge, ignored: &[u64]| {
        let res = bridge
            .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
                session,
                start: start_cell,
                goal: goal_cell,
                max_visited: 4096,
                grid_id: 0,
                ignored_areas: ignored.as_ptr(),
                ignored_areas_len: ignored.len(),
            })
            .unwrap();
        let path = if res.path_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(res.path, res.path_len) }
                .iter()
                .map(|c| [c.x, c.y, c.z])
                .collect()
        };
        (res.outcome, path, res.total_traversal_cost)
    };

    // Baseline with no areas at all.
    let (base_out, base_step) = step_path(&mut bridge, start_pos, goal_pos, &[]);
    assert_eq!(base_out, NativeNavigationPathOutcome::Reached);
    assert!(base_step.iter().all(|c| c[2] >= 7));
    let (_, base_weighted, base_cost) = weighted_path(&mut bridge, &[]);

    // 1. Dear area across the straight way: default detours; leaving it out
    // takes the exact baseline straight way at the baseline cost.
    const DEAR: u64 = 11;
    set_areas(&[area_box(DEAR, NativeNavigationAreaKind::Dear, 20)], &[]);

    let (def_out, def_step) = step_path(&mut bridge, start_pos, goal_pos, &[]);
    let (ign_out, ign_step) = step_path(&mut bridge, start_pos, goal_pos, &[DEAR]);
    assert_eq!(def_out, NativeNavigationPathOutcome::Reached);
    assert_eq!(ign_out, NativeNavigationPathOutcome::Reached);
    assert!(def_step.iter().any(|c| c[2] <= 2), "{def_step:?}");
    assert_eq!(ign_step, base_step);

    let (def_w_out, def_w, _) = weighted_path(&mut bridge, &[]);
    let (ign_w_out, ign_w, ign_w_cost) = weighted_path(&mut bridge, &[DEAR]);
    assert_eq!(def_w_out, NativeNavigationPathOutcome::Reached);
    assert_eq!(ign_w_out, NativeNavigationPathOutcome::Reached);
    assert!(def_w.iter().any(|c| c[2] <= 2), "{def_w:?}");
    assert_eq!(ign_w, base_weighted);
    assert_eq!(ign_w_cost, base_cost);

    // 2. Closed area across the straight way: default detours for all three
    // request kinds; leaving it out takes the straight way.
    const CLOSED: u64 = 12;
    set_areas(
        &[area_box(CLOSED, NativeNavigationAreaKind::Closed, 1)],
        &[DEAR],
    );

    let (_, def_step) = step_path(&mut bridge, start_pos, goal_pos, &[]);
    let (_, ign_step) = step_path(&mut bridge, start_pos, goal_pos, &[CLOSED]);
    assert!(def_step.iter().any(|c| c[2] <= 2), "{def_step:?}");
    assert_eq!(ign_step, base_step);

    let (_, def_p) = unweighted_path(&mut bridge, &[]);
    let (_, ign_p) = unweighted_path(&mut bridge, &[CLOSED]);
    assert!(def_p.iter().any(|c| c[2] <= 2), "{def_p:?}");
    assert!(ign_p.iter().all(|c| c[2] >= 7), "{ign_p:?}");

    let (_, def_w, _) = weighted_path(&mut bridge, &[]);
    let (_, ign_w, ign_w_cost) = weighted_path(&mut bridge, &[CLOSED]);
    assert!(def_w.iter().any(|c| c[2] <= 2), "{def_w:?}");
    assert_eq!(ign_w, base_weighted);
    assert_eq!(ign_w_cost, base_cost);

    // Starting or targeting inside an omitted Closed area succeeds, while
    // default rejects it.
    let inside_closed = NativeVec3 {
        x: 7.5,
        y: 0.5,
        z: 8.5,
    };
    let (blocked_goal, _) = step_path(&mut bridge, start_pos, inside_closed, &[]);
    let (open_goal, _) = step_path(&mut bridge, start_pos, inside_closed, &[CLOSED]);
    assert_eq!(blocked_goal, NativeNavigationPathOutcome::GoalBlocked);
    assert_eq!(open_goal, NativeNavigationPathOutcome::Reached);
    let (blocked_start, _) = step_path(&mut bridge, inside_closed, goal_pos, &[]);
    let (open_start, _) = step_path(&mut bridge, inside_closed, goal_pos, &[CLOSED]);
    assert_eq!(blocked_start, NativeNavigationPathOutcome::StartBlocked);
    assert_eq!(open_start, NativeNavigationPathOutcome::Reached);

    // 3. Overlapping Closed + Dear areas on the same cells: leaving out only
    // Closed still respects Dear; leaving out both takes the straight way.
    const OVERLAP_DEAR: u64 = 13;
    set_areas(
        &[area_box(OVERLAP_DEAR, NativeNavigationAreaKind::Dear, 20)],
        &[],
    );
    let (_, only_closed_step) = step_path(&mut bridge, start_pos, goal_pos, &[CLOSED]);
    assert!(
        only_closed_step.iter().any(|c| c[2] <= 2),
        "overlapping Dear area must still count: {only_closed_step:?}"
    );
    let (_, only_closed_unweighted) = unweighted_path(&mut bridge, &[CLOSED]);
    assert!(
        only_closed_unweighted.iter().all(|c| c[2] >= 7),
        "unweighted ignores Dear cost once Closed is left out: {only_closed_unweighted:?}"
    );
    let (_, both_step) = step_path(&mut bridge, start_pos, goal_pos, &[CLOSED, OVERLAP_DEAR]);
    assert_eq!(both_step, base_step);

    // 4. Solid areas cannot be left out.
    const SOLID: u64 = 14;
    set_areas(
        &[area_box(SOLID, NativeNavigationAreaKind::Solid, 1)],
        &[CLOSED, OVERLAP_DEAR],
    );
    let (_, solid_ignored_step) = step_path(&mut bridge, start_pos, goal_pos, &[SOLID]);
    assert!(
        solid_ignored_step.iter().any(|c| c[2] <= 2),
        "Solid area must stay closed even if listed in ignored_areas: {solid_ignored_step:?}"
    );
}

/// What a planar search costs when nothing is left out, against calling the
/// pathfinder directly on the grid's default overlay, and when leaving an area out:
/// `cargo test --release -p csharp-engine-services --lib measure_navigation_search_without_ignored_areas -- --ignored --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn measure_navigation_search_without_ignored_areas() {
    use std::time::Instant;

    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let session = create_session(&api);
    let mut cells = Vec::with_capacity(64 * 64);
    for x in 0..64i64 {
        for z in 0..64i64 {
            if (10..54).contains(&x) && (28..34).contains(&z) {
                continue;
            }
            cells.push(NativePlanarNavCell { x, y: 0, z });
        }
    }
    replace_navigation(&api, session, &cells);

    let area = NativeNavigationArea {
        id: 7,
        min: NativeVec3 {
            x: 28.0,
            y: -1.0,
            z: 34.0,
        },
        max: NativeVec3 {
            x: 34.0,
            y: 2.0,
            z: 64.0,
        },
        kind: NativeNavigationAreaKind::Dear,
        traversal_cost: 20,
        ..Default::default()
    };
    let status = unsafe {
        (api.set_navigation_areas)(
            api.context,
            &NativeNavigationAreasRequest {
                session,
                areas: &area,
                areas_len: 1,
                removed: std::ptr::null(),
                removed_len: 0,
                grid_id: 0,
            },
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ABI_OK);

    const ROUNDS: usize = 500;
    let start = NativePlanarNavCell { x: 4, y: 0, z: 48 };
    let goal = NativePlanarNavCell { x: 58, y: 0, z: 48 };
    let from = NativeVec3 {
        x: 4.5,
        y: 0.5,
        z: 48.5,
    };
    let target = NativeVec3 {
        x: 58.5,
        y: 0.5,
        z: 48.5,
    };
    let ignored = [7u64];

    let measure = |label: &str, f: &mut dyn FnMut()| {
        for _ in 0..20 {
            f();
        }
        let mut samples = Vec::with_capacity(ROUNDS);
        for _ in 0..ROUNDS {
            let t0 = Instant::now();
            f();
            samples.push(t0.elapsed().as_nanos() as u64);
        }
        samples.sort_unstable();
        println!(
            "{label}: median {:.2} µs, p95 {:.2} µs",
            samples[ROUNDS / 2] as f64 / 1e3,
            samples[ROUNDS * 95 / 100] as f64 / 1e3
        );
    };

    let direct_start = VoxelCoord::new(start.x, start.y, start.z);
    let direct_goal = VoxelCoord::new(goal.x, goal.y, goal.z);
    measure("direct find_weighted_path (default overlay)", &mut || {
        let nav = bridge.sessions[&session.value].grid(0).unwrap();
        let res = svc_pathfinding::find_weighted_path(
            &nav.projection,
            nav.traversal(),
            nav.links(),
            svc_pathfinding::NavPathQuery {
                start: direct_start,
                goal: direct_goal,
                max_visited: 8192,
            },
            nav.policy,
        )
        .unwrap();
        std::hint::black_box(res.outcome);
    });
    measure(
        "request_weighted_navigation_path (ignored = [])",
        &mut || {
            let res = bridge
                .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
                    session,
                    start,
                    goal,
                    max_visited: 8192,
                    grid_id: 0,
                    ..Default::default()
                })
                .unwrap();
            std::hint::black_box(res.outcome);
        },
    );
    measure(
        "request_weighted_navigation_path (ignored = [7])",
        &mut || {
            let res = bridge
                .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
                    session,
                    start,
                    goal,
                    max_visited: 8192,
                    grid_id: 0,
                    ignored_areas: ignored.as_ptr(),
                    ignored_areas_len: ignored.len(),
                })
                .unwrap();
            std::hint::black_box(res.outcome);
        },
    );
    measure("evaluate_navigation_waypoint (ignored = [])", &mut || {
        let res = bridge
            .evaluate_navigation_waypoint(NativeNavigationStepRequest {
                session,
                from,
                target,
                max_step_units: 0.5,
                max_visited: 8192,
                grid_id: 0,
                ..Default::default()
            })
            .unwrap();
        std::hint::black_box(res.outcome);
    });
    measure("evaluate_navigation_waypoint (ignored = [7])", &mut || {
        let res = bridge
            .evaluate_navigation_waypoint(NativeNavigationStepRequest {
                session,
                from,
                target,
                max_step_units: 0.5,
                max_visited: 8192,
                grid_id: 0,
                ignored_areas: ignored.as_ptr(),
                ignored_areas_len: ignored.len(),
            })
            .unwrap();
        std::hint::black_box(res.outcome);
    });
}

/// Coarse land laid with a product's own edges: two banks of a river side by
/// side that only a bridge joins, the way under that bridge, a cliff that is
/// jumped down and not climbed, a hole down within one tile, and an island.
#[test]
fn edges_alone_say_where_a_step_leads() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = create_session(&api(&mut bridge));
    let cell = |x, y, z| NativePlanarNavCell { x, y, z };
    let edge = |from, to, extra_cost| NativeNavigationEdge {
        from,
        to,
        extra_cost,
    };
    let (west, east) = ([0, 1].map(|z| cell(0, 0, z)), [0, 1].map(|z| cell(1, 0, z)));
    let (under, top, island) = (cell(1, 0, 2), cell(2, 300, 0), cell(9, 0, 9));
    let (cellar, vault) = (cell(0, -3, 1), cell(0, -4, 1));
    let there_and_back = |a, b, cost| [edge(a, b, cost), edge(b, a, cost)];
    let edges: Vec<_> = [
        there_and_back(west[0], west[1], 0),
        there_and_back(east[0], east[1], 0),
        // The bridge joins two cells that lie across a corner.
        there_and_back(west[0], east[1], 5),
        // Far: a ferry, which costs more.
        there_and_back(west[1], under, 100),
    ]
    .into_iter()
    .flatten()
    // Off the cliff, on to the far side.
    .chain([edge(top, west[0], 0), edge(cell(50, 0, 0), east[0], 0)])
    // Down the hole.
    .chain([edge(west[1], cellar, 6)])
    .collect();
    let cells = [
        west[0], west[1], east[0], east[1], under, top, island, cellar, vault,
    ];
    let lay = |bridge: &mut RuntimeSpatialBridge, edges: &[NativeNavigationEdge], steps| {
        bridge
            .replace_navigation(&NativeNavigationReplaceRequest {
                session,
                config: NativePlanarNavConfig {
                    grid_id: 3,
                    cell_size: 16.0,
                    chunk_size: 16,
                    max_step_cells: 0,
                    steps,
                },
                cells: cells.as_ptr(),
                cells_len: cells.len(),
                edges: edges.as_ptr(),
                edges_len: edges.len(),
            })
            .unwrap();
        let rows = cells.map(|cell| NativeNavigationTraversalCell {
            cell,
            allowed: true,
            traversal_cost: 10,
        });
        bridge
            .replace_navigation_traversal(&NativeNavigationTraversalReplaceRequest {
                session,
                cells: rows.as_ptr(),
                cells_len: rows.len(),
                grid_id: 3,
            })
            .unwrap();
    };
    let route = |bridge: &mut RuntimeSpatialBridge, start, goal| {
        let found = bridge
            .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
                session,
                start,
                goal,
                max_visited: 100,
                grid_id: 3,
                ..Default::default()
            })
            .unwrap();
        let path = unsafe { std::slice::from_raw_parts(found.path, found.path_len) };
        let path: Vec<_> = path.iter().map(|cell| (cell.x, cell.y, cell.z)).collect();
        (path, found.total_traversal_cost, found.visited)
    };
    lay(&mut bridge, &edges, NativeNavigationSteps::Edges);
    // Over the bridge, 14 for the corner and 5 more, then 10.
    let (path, cost, _) = route(&mut bridge, west[0], east[0]);
    assert_eq!(
        (&path[..], cost),
        (&[(0, 0, 0), (1, 0, 1), (1, 0, 0)][..], 29)
    );
    // The far bank's neighbour is reached by the ferry alone.
    assert_eq!(
        route(&mut bridge, east[1], under).0,
        [(1, 0, 1), (0, 0, 0), (0, 0, 1), (1, 0, 2)]
    );
    assert_eq!(route(&mut bridge, top, west[1]).1, 20);
    // Up the cliff there is no way, which only a search can tell; to the
    // island none either, which the labels say at once.
    let (path, _, visited) = route(&mut bridge, west[0], top);
    assert!(path.is_empty() && visited > 0);
    assert_eq!(route(&mut bridge, west[0], island), (vec![], 0, 0));
    // Down the hole and not up it, nor to what lies under it unjoined.
    let (path, cost, _) = route(&mut bridge, west[0], cellar);
    assert_eq!(
        (&path[..], cost),
        (&[(0, 0, 0), (0, 0, 1), (0, -3, 1)][..], 26)
    );
    assert!(route(&mut bridge, cellar, west[1]).0.is_empty());
    assert_eq!(route(&mut bridge, cellar, vault), (vec![], 0, 0));

    // Without an edge no cell leads to another; without `Edges` the edges
    // are not read.
    lay(&mut bridge, &[], NativeNavigationSteps::Edges);
    assert!(route(&mut bridge, west[0], west[1]).0.is_empty());
    lay(&mut bridge, &edges, NativeNavigationSteps::Straight);
    assert_eq!(route(&mut bridge, west[0], east[0]).1, 10);
    lay(&mut bridge, &edges, NativeNavigationSteps::Diagonal);
    assert_eq!(route(&mut bridge, west[0], east[1]).1, 14);
}

/// What coarse land costs to lay and to search.
/// `cargo test --release -p csharp-engine-services -- --ignored --nocapture measure_coarse_land`
#[test]
#[ignore = "measurement"]
fn measure_coarse_land() {
    const REPEATS: u32 = 10;
    for side in [64_i64, 128, 256] {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = create_session(&api(&mut bridge));
        let cell = |x, z| NativePlanarNavCell { x, y: 0, z };
        // A river down the middle, so that half the land is out of reach.
        let bank = |x: i64| x < side / 2;
        let cells: Vec<_> = (0..side)
            .flat_map(|x| (0..side).map(move |z| cell(x, z)))
            .filter(|cell| cell.x != side / 2)
            .collect();
        let edges: Vec<_> = cells
            .iter()
            .flat_map(|&from| {
                let around = (-1..=1).flat_map(|dx| (-1..=1).map(move |dz| (dx, dz)));
                around
                    .map(move |(dx, dz)| (from, cell(from.x + dx, from.z + dz)))
                    .filter(|(from, to)| (from.x, from.z) != (to.x, to.z))
                    .filter(|(from, to)| bank(from.x) == bank(to.x))
                    .filter(|(_, to)| to.x != side / 2)
                    .filter(|(_, to)| (0..side).contains(&to.x) && (0..side).contains(&to.z))
            })
            .map(|(from, to)| NativeNavigationEdge {
                from,
                to,
                extra_cost: 0,
            })
            .collect();
        let costed: Vec<_> = edges
            .iter()
            .map(|edge| NativeNavigationEdge {
                extra_cost: 3,
                ..*edge
            })
            .collect();
        for (name, steps, edges) in [
            ("straight", NativeNavigationSteps::Straight, &[][..]),
            ("diagonal", NativeNavigationSteps::Diagonal, &[][..]),
            ("edges", NativeNavigationSteps::Edges, &edges[..]),
            (
                "edges, each dear",
                NativeNavigationSteps::Edges,
                &costed[..],
            ),
        ] {
            let started = std::time::Instant::now();
            for _ in 0..REPEATS {
                bridge
                    .replace_navigation(&NativeNavigationReplaceRequest {
                        session,
                        config: NativePlanarNavConfig {
                            grid_id: 1,
                            cell_size: 16.0,
                            chunk_size: 16,
                            max_step_cells: 1,
                            steps,
                        },
                        cells: cells.as_ptr(),
                        cells_len: cells.len(),
                        edges: edges.as_ptr(),
                        edges_len: edges.len(),
                    })
                    .unwrap();
            }
            let lay = started.elapsed() / REPEATS;
            let mut search = |goal| {
                let started = std::time::Instant::now();
                let mut visited = 0;
                for _ in 0..REPEATS {
                    visited = bridge
                        .request_weighted_navigation_path(NativeNavigationWeightedPathRequest {
                            session,
                            start: cell(0, 0),
                            goal,
                            max_visited: 1_000_000,
                            grid_id: 1,
                            ..Default::default()
                        })
                        .unwrap()
                        .visited;
                }
                (started.elapsed() / REPEATS, visited)
            };
            println!(
                "{side} by {side}, {name}: laid in {lay:?}; across {:?}; out of reach {:?}",
                search(cell(side / 2 - 1, side - 1)),
                search(cell(side - 1, side - 1)),
            );
        }
    }
}
