//! A grid over a street of boxes, as a game's first town or a test's room is
//! put together: a cube's mesh, set up at a size of its own for each wall.

use super::*;
use crate::spatial::collision_navigation;
use engine_spatial::{
    CharacterControllerConfig, StaticMeshAssetId, StaticMeshColliderAsset,
    StaticMeshColliderInstance, StaticMeshInstanceId, StaticMeshTransform, VoxelCollisionScene,
};
use std::sync::Arc;

pub(super) const GRID: u64 = 7;
/// How far one street is from the next, along X.
const STREET: f64 = 24.0;
const HIGH: f64 = 2.6;
const DOOR: f64 = 2.2;

/// How often a grid is published again with nothing changed.
const REPEATS: u32 = 10;

/// The corners of the boxes of a street with a wall across it: a gate and a
/// postern in the wall, and three houses with a doorway each.
fn street() -> Vec<[[f64; 3]; 2]> {
    let house = |west: f64, north: f64, south: f64, door: [f64; 2]| {
        let (east, wall) = (west + 5.5, 0.3);
        let front = if west < 0.0 { east - wall } else { west };
        let back = if west < 0.0 { west } else { east - wall };
        [
            [[west, 0.0, north], [east, HIGH, north + wall]],
            [[west, 0.0, south - wall], [east, HIGH, south]],
            [[back, 0.0, north], [back + wall, HIGH, south]],
            [[front, 0.0, north], [front + wall, HIGH, door[0]]],
            [[front, 0.0, door[1]], [front + wall, HIGH, south]],
            [[front, DOOR, door[0]], [front + wall, HIGH, door[1]]],
        ]
    };
    let mut boxes = vec![
        [[-12.0, -0.5, -15.0], [12.0, 0.0, -6.0]],
        [[-12.0, -0.5, -6.0], [12.0, 0.0, 12.0]],
        [[-12.0, 0.0, -14.5], [12.0, HIGH, -14.0]],
        [[-12.0, 0.0, 11.0], [12.0, HIGH, 11.5]],
        [[-12.0, 0.0, -6.3], [-1.0, HIGH, -5.7]],
        [[1.0, 0.0, -6.3], [3.0, HIGH, -5.7]],
        [[4.0, 0.0, -6.3], [12.0, HIGH, -5.7]],
        [[-1.0, DOOR, -6.3], [1.0, HIGH, -5.7]],
        [[3.0, DOOR, -6.3], [4.0, HIGH, -5.7]],
        // A chest, a barrel, a well, a bed and two stairs.
        [[9.4, 0.0, -4.2], [10.4, 0.55, -3.6]],
        [[-5.2, 0.0, 1.7], [-4.5, 0.9, 2.4]],
        [[1.6, 0.0, 0.9], [2.8, 0.8, 2.1]],
        [[-10.6, 0.0, 4.4], [-8.6, 0.5, 5.4]],
        [[-2.0, 0.0, 9.0], [2.0, 0.2, 11.0]],
        [[-2.0, 0.2, 10.0], [2.0, 0.4, 11.0]],
    ];
    boxes.extend(house(-11.0, -4.5, 1.5, [0.2, 1.2]));
    boxes.extend(house(-11.0, 4.0, 9.5, [6.0, 7.3]));
    boxes.extend(house(5.5, -4.5, 1.5, [-2.0, -0.7]));
    boxes
}

/// A unit cube, wound outward.
fn cube() -> StaticMeshColliderAsset {
    let corner = |at: usize| [0, 1, 2].map(|axis| if at >> axis & 1 == 1 { 0.5 } else { -0.5 });
    let sides = [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ];
    let triangles = sides
        .iter()
        .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]);
    StaticMeshColliderAsset::new(
        StaticMeshAssetId(1),
        (0..8).map(corner).collect(),
        triangles.collect(),
    )
    .unwrap()
}

fn streets(count: usize) -> Arc<VoxelCollisionScene> {
    let boxes = (0..count).flat_map(|at| {
        street()
            .into_iter()
            .map(move |corners| corners.map(|[x, y, z]| [x + at as f64 * STREET, y, z]))
    });
    let instances = boxes.zip(1..).map(|(corners, id)| placed(id, corners));
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, []).unwrap();
    scene
        .replace_static_mesh_colliders([cube()], instances.collect::<Vec<_>>())
        .unwrap();
    Arc::new(scene)
}

/// A session with `scene` of `count` streets, and what publishes a grid over
/// them.
fn over(
    scene: &Arc<VoxelCollisionScene>,
    count: usize,
    cell: f64,
    diagonal: bool,
) -> (
    RuntimeSpatialBridge,
    NativeCollisionNavigationReplaceRequest,
) {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 16,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .unwrap();
    bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::clone(scene);
    let mut config = collision_navigation::flat_config(cell, 1, 0.3, 1.8, 45.0);
    let mut character = CharacterControllerConfig::default();
    character.shape.radius = 0.3;
    character.shape.standing_height = 1.8;
    config.maximum_drop = f64::from(character.surface.maximum_step_height);
    config.character = native_character_config(character);
    config.grid_id = GRID;
    config.diagonal_neighbors = diagonal;
    config.maximum_cells = 1 << 20;
    let request = NativeCollisionNavigationReplaceRequest {
        session,
        world_min: NativeVec3 {
            x: -12.0,
            y: -1.0,
            z: -14.0,
        },
        world_max: NativeVec3 {
            x: -12.0 + (STREET * count as f64) as f32,
            y: 3.0,
            z: 11.0,
        },
        config,
        deferred: false,
    };
    (bridge, request)
}

/// Moves the session's origin along X, and what publishes the same ground.
fn move_origin(
    bridge: &mut RuntimeSpatialBridge,
    request: &mut NativeCollisionNavigationReplaceRequest,
    by: i64,
) {
    let world_origin = crate::world_origin::api(bridge);
    let mut prepared = NativeWorldOriginPreparedHandle::default();
    let origin = bridge.sessions[&request.session.value]
        .world_origin
        .origin();
    let prepare = NativeWorldOriginPrepareRequest {
        session: request.session,
        target_cell_x: origin.cell()[0] + by,
        target_cell_y: 0,
        target_cell_z: 0,
        entities: std::ptr::null(),
        entities_len: 0,
        exclude_outside_envelope: false,
    };
    let context = world_origin.context;
    let no_error = std::ptr::null_mut();
    let prepare = unsafe { (world_origin.prepare)(context, &prepare, &mut prepared, no_error) };
    let commit = NativeWorldOriginCommitRequest { prepared };
    let mut committed = NativeWorldOriginCommitReceipt::default();
    let commit = unsafe { (world_origin.commit)(context, commit, &mut committed, no_error) };
    assert_eq!((prepare, commit), (ABI_OK, ABI_OK));
    request.world_min.x -= by as f32;
    request.world_max.x -= by as f32;
}

/// After the origin has moved, twice over, a house wall is taken out: the
/// grid is the one derived whole there, though little of it is derived.
#[test]
fn a_grid_changed_after_the_origin_moved_is_the_one_derived_whole() {
    let scene = streets(1);
    for diagonal in [false, true] {
        let (mut bridge, mut request) = over(&scene, 1, 0.5, diagonal);
        let session = request.session;
        bridge.replace_collision_navigation(&request).unwrap();
        move_origin(&mut bridge, &mut request, 40);
        move_origin(&mut bridge, &mut request, -7);
        let moved = bridge.sessions.get_mut(&session.value).unwrap();
        moved
            .change_static_meshes(|session| {
                let walls = [StaticMeshInstanceId(16)];
                Arc::make_mut(&mut session.scene).apply_static_mesh_residency([], [], [], walls)
            })
            .unwrap();
        let receipt = bridge.replace_collision_navigation(&request).unwrap();
        assert!(receipt.derived_column_count > 0);
        assert!(receipt.derived_column_count * 4 < receipt.reused_column_count);

        let moved = Arc::clone(&bridge.sessions[&session.value].scene);
        let (mut whole, mut at_once) = over(&moved, 1, 0.5, diagonal);
        (at_once.world_min, at_once.world_max) = (request.world_min, request.world_max);
        let fresh = whole.replace_collision_navigation(&at_once).unwrap();
        assert_eq!(
            fingerprint(&bridge, session),
            fingerprint(&whole, at_once.session)
        );
        assert_eq!(receipt.component_count, fresh.component_count);
    }
}

type Published = NativeCollisionNavigationReplaceReceipt;

/// Publishes the first street's grid in a new session that shares `grids`,
/// with whatever `change` makes different.
fn beside(
    grids: &Arc<SharedNavigationGrids>,
    scene: &Arc<VoxelCollisionScene>,
    change: impl FnOnce(&mut NativeCollisionNavigationReplaceRequest),
) -> (RuntimeSpatialBridge, NativeSpatialSessionHandle, Published) {
    let (mut bridge, mut request) = over(scene, 1, 0.5, false);
    bridge.shared_grids = Some(Arc::clone(grids));
    change(&mut request);
    let receipt = bridge.replace_collision_navigation(&request).unwrap();
    (bridge, request.session, receipt)
}

/// Sessions whose collision was put together apart, but is the same, take one
/// derivation; what a session then sets on its grid stays its own.
#[test]
fn a_grid_over_equal_collision_is_taken_from_another_session() {
    let grids = Arc::default();
    let (mut first, session, derived) = beside(&grids, &streets(1), |_| {});
    let whole = fingerprint(&first, session);
    assert_eq!(derived.reused_column_count, 0);
    let cell = {
        let grid = first.sessions[&session.value].grid(GRID).unwrap();
        let mapping = grid.vertical_mapping.as_ref().unwrap();
        mapping.stood_on().next().unwrap().0
    };
    let closed = [NativeNavigationTraversalCell {
        cell: native_nav_cell(cell),
        allowed: false,
        traversal_cost: 1,
    }];
    first
        .replace_navigation_traversal(&NativeNavigationTraversalReplaceRequest {
            session,
            grid_id: GRID,
            cells: closed.as_ptr(),
            cells_len: closed.len(),
        })
        .unwrap();

    let (second, other, taken) = beside(&grids, &streets(1), |_| {});
    assert_eq!(taken.derived_column_count, 0);
    assert_eq!(taken.edge_test_count, 0);
    assert_eq!(taken.reused_column_count, derived.derived_column_count);
    assert_eq!(taken.navigation_revision, derived.navigation_revision);
    assert_eq!(taken.component_count, derived.component_count);
    assert_eq!(fingerprint(&second, other), whole);
    let closed = |bridge: &RuntimeSpatialBridge, session: NativeSpatialSessionHandle| {
        let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
        *grid.traversal.rows() != Default::default()
    };
    assert!(closed(&first, session));
    assert!(!closed(&second, other));
}

/// A session that took its grid derives a later change to its own walls, and
/// the one it took the grid from does not see it.
#[test]
fn a_grid_taken_from_another_session_changes_alone() {
    let grids = Arc::default();
    let (first, session, _) = beside(&grids, &streets(1), |_| {});
    let whole = fingerprint(&first, session);
    let (mut bridge, request) = over(&streets(1), 1, 0.5, false);
    bridge.shared_grids = Some(Arc::clone(&grids));
    bridge.replace_collision_navigation(&request).unwrap();
    let session_of = request.session;
    let changed = bridge.sessions.get_mut(&session_of.value).unwrap();
    changed
        .change_static_meshes(|session| {
            let walls = [StaticMeshInstanceId(16)];
            Arc::make_mut(&mut session.scene).apply_static_mesh_residency([], [], [], walls)
        })
        .unwrap();
    let receipt = bridge.replace_collision_navigation(&request).unwrap();
    assert!(receipt.derived_column_count > 0 && receipt.reused_column_count > 0);
    let opened = Arc::clone(&bridge.sessions[&session_of.value].scene);
    let (mut alone, whole_request) = over(&opened, 1, 0.5, false);
    alone.replace_collision_navigation(&whole_request).unwrap();
    assert_eq!(
        fingerprint(&bridge, session_of),
        fingerprint(&alone, whole_request.session)
    );
    assert_ne!(fingerprint(&bridge, session_of), whole);
    assert_eq!(fingerprint(&first, session), whole);

    // Moved ground is not what the kept grid stands on.
    let (mut moved, mut request_moved) = over(&streets(1), 1, 0.5, false);
    move_origin(&mut moved, &mut request_moved, 40);
    moved.shared_grids = Some(Arc::clone(&grids));
    let receipt = moved.replace_collision_navigation(&request_moved).unwrap();
    assert_eq!(receipt.reused_column_count, 0);
}

/// A session that had another box takes the grid all the same, whether it
/// keeps none or some of what it had; and what it derives anew whole there,
/// others take.
#[test]
fn a_session_that_had_another_box_takes_a_grid_and_leaves_one() {
    type Move = fn(&mut NativeCollisionNavigationReplaceRequest);
    let west: Move = |request| request.world_max.x = 0.0;
    let east: Move = |request| request.world_min.x = 0.0;
    let most: Move = |request| request.world_min.x = -6.0;
    let publish = |bridge: &mut RuntimeSpatialBridge, session, at: Move| {
        let (_, mut request) = over(&streets(1), 1, 0.5, false);
        request.session = session;
        at(&mut request);
        bridge.replace_collision_navigation(&request).unwrap()
    };
    for (first, then) in [(west, east), (most, east), (west, most)] {
        let grids = Arc::default();
        let (known, session, derived) = beside(&grids, &streets(1), then);
        let (mut bridge, other, _) = beside(&grids, &streets(1), first);
        let taken = publish(&mut bridge, other, then);
        assert_eq!(taken.derived_column_count, 0);
        assert_eq!(taken.reused_column_count, derived.derived_column_count);
        assert_eq!(fingerprint(&bridge, other), fingerprint(&known, session));
    }

    let grids = Arc::default();
    let (mut bridge, session, _) = beside(&grids, &streets(1), west);
    let derived = publish(&mut bridge, session, east);
    assert_eq!(derived.reused_column_count, 0);
    let (fresh, other, taken) = beside(&grids, &streets(1), east);
    assert_eq!(taken.derived_column_count, 0);
    assert_eq!(fingerprint(&fresh, other), fingerprint(&bridge, session));
}

fn instance(scene: &VoxelCollisionScene, id: u64) -> Option<StaticMeshColliderInstance> {
    let id = StaticMeshInstanceId(id);
    let (asset, transform) = scene.static_mesh_instance(id)?;
    Some(StaticMeshColliderInstance {
        id,
        asset,
        transform,
    })
}

/// Anything the grid depends on that differs derives another; and only the
/// grids used last are kept.
#[test]
fn a_grid_over_other_collision_or_settings_is_derived() {
    let grids: Arc<SharedNavigationGrids> = Arc::default();
    let scene = streets(1);
    beside(&grids, &scene, |_| {});
    let reused = |receipt: Published| receipt.reused_column_count > 0;

    let mut nudged = (*streets(1)).clone();
    let mut wall = instance(&nudged, 16).unwrap();
    wall.transform.translation[0] += 0.001;
    nudged
        .apply_static_mesh_residency([], [wall], [], [])
        .unwrap();
    assert!(!reused(beside(&grids, &Arc::new(nudged), |_| {}).2));
    let mut voxel = VoxelCollisionScene::from_solid_voxels(1.0, 16, [[0, 0, 0]]).unwrap();
    let walls = (1..).map_while(|id| instance(&scene, id));
    voxel
        .replace_static_mesh_colliders([cube()], walls.collect::<Vec<_>>())
        .unwrap();
    assert!(!reused(beside(&grids, &Arc::new(voxel), |_| {}).2));
    type Change = fn(&mut NativeCollisionNavigationReplaceRequest);
    let changes: [Change; 5] = [
        |request| request.world_max.x -= 1.0,
        |request| request.world_max.y += 0.25,
        |request| request.config.maximum_drop += 0.5,
        |request| request.config.character.shape.radius -= 0.05,
        |request| request.config.diagonal_neighbors = true,
    ];
    for change in changes {
        assert!(!reused(beside(&grids, &scene, change).2));
    }
    // Eight are kept, and the first is the eighth back.
    assert_eq!(changes.len() + 3, shared_grids::KEPT);
    assert!(reused(beside(&grids, &scene, |_| {}).2));
    beside(&grids, &scene, |request| request.world_max.x -= 2.0);
    assert!(reused(beside(&grids, &scene, |_| {}).2));
    assert!(!reused(
        beside(&grids, &scene, |request| {
            request.config.maximum_drop += 0.75;
        })
        .2
    ));
}

/// A box over which nothing changed is published again as it was: a solid
/// area stays, a cell closed for the publication before does not, and later
/// changes are still followed.
#[test]
fn a_grid_published_again_unchanged_is_the_grid_that_was() {
    let scene = streets(1);
    let (mut bridge, request) = over(&scene, 1, 0.5, false);
    let session = request.session;
    let first = bridge.replace_collision_navigation(&request).unwrap();
    let was = fingerprint(&bridge, session);
    let blocked = |bridge: &RuntimeSpatialBridge, cell| {
        let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
        !grid.traversal().is_allowed(cell)
    };
    let cell = {
        let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
        let mapping = grid.vertical_mapping.as_ref().unwrap();
        mapping.stood_on().next().unwrap().0
    };
    let closed = [NativeNavigationTraversalCell {
        cell: native_nav_cell(cell),
        allowed: false,
        traversal_cost: 1,
    }];
    bridge
        .replace_navigation_traversal(&NativeNavigationTraversalReplaceRequest {
            session,
            cells: closed.as_ptr(),
            cells_len: closed.len(),
            grid_id: GRID,
        })
        .unwrap();
    assert!(blocked(&bridge, cell));

    let again = bridge.replace_collision_navigation(&request).unwrap();
    assert_eq!(fingerprint(&bridge, session), was);
    assert!(!blocked(&bridge, cell));
    assert!(again.navigation_revision > first.navigation_revision);
    assert_eq!(
        (again.derived_column_count, again.reused_column_count),
        (0, first.derived_column_count)
    );
    assert_eq!(
        (
            again.projection_hash,
            again.walkable_cell_count,
            again.component_count
        ),
        (
            first.projection_hash,
            first.walkable_cell_count,
            first.component_count
        )
    );
}

/// What a first derivation costs one core, over streets. `taskset -c 4 cargo
/// test --release -p csharp-engine-services --lib measure_streets -- --ignored
/// --nocapture`, with `case=` for one of them.
#[test]
#[ignore = "timing measurement"]
fn measure_streets() {
    let only =
        std::env::args().find_map(|argument| argument.strip_prefix("case=").map(str::to_owned));
    for (name, count, cell, diagonal, times) in [
        ("fine", 1, 0.25, false, 8),
        ("coarse", 3, 0.5, false, 8),
        ("wide", 3, 0.25, false, 3),
        ("diagonal", 1, 0.25, true, 5),
    ] {
        if only.as_deref().is_some_and(|only| only != name) {
            continue;
        }
        let scene = streets(count);
        let (mut took, mut again, mut moved) = (Vec::new(), Vec::new(), Vec::new());
        let mut last = None;
        for _ in 0..times {
            let (mut bridge, mut request) = over(&scene, count, cell, diagonal);
            let session = request.session;
            let started = std::time::Instant::now();
            let receipt = bridge.replace_collision_navigation(&request).unwrap();
            took.push(started.elapsed().as_secs_f64() * 1.0e6);
            let started = std::time::Instant::now();
            for _ in 0..REPEATS {
                bridge.replace_collision_navigation(&request).unwrap();
            }
            again.push(started.elapsed().as_secs_f64() * 1.0e6 / f64::from(REPEATS));
            let whole = fingerprint(&bridge, session);
            let started = std::time::Instant::now();
            for by in [16, -16] {
                move_origin(&mut bridge, &mut request, by);
                bridge.replace_collision_navigation(&request).unwrap();
            }
            moved.push(started.elapsed().as_secs_f64() * 1.0e6 / 2.0);
            assert_eq!(fingerprint(&bridge, session), whole);
            last = Some((bridge, session, receipt));
        }
        took.sort_by(f64::total_cmp);
        again.sort_by(f64::total_cmp);
        moved.sort_by(f64::total_cmp);
        let (bridge, session, receipt) = last.unwrap();
        let columns = receipt.derived_column_count as f64;
        println!(
            "{name}: {columns} columns, {} cells, {} edge tests; {:.1} ms, {:.2} us a column, {:.0} us again, {:.0} us with the origin moved; {}",
            receipt.walkable_cell_count,
            receipt.edge_test_count,
            took[times / 2] / 1000.0,
            took[times / 2] / columns,
            again[times / 2],
            moved[times / 2],
            fingerprint(&bridge, session),
        );
    }
}

/// The cube of [`cube`] as the box between two corners.
fn placed(id: u64, [min, max]: [[f64; 3]; 2]) -> StaticMeshColliderInstance {
    StaticMeshColliderInstance {
        id: StaticMeshInstanceId(id),
        asset: StaticMeshAssetId(1),
        transform: StaticMeshTransform {
            translation: [0, 1, 2].map(|axis| (min[axis] + max[axis]) * 0.5),
            scale: [0, 1, 2].map(|axis| max[axis] - min[axis]),
            ..StaticMeshTransform::IDENTITY
        },
    }
}

/// A session over a floor of 140 m with `others` crates on it, and what
/// publishes a grid over the middle `wide` metres of it. A wall across it at
/// the leaf of [`turn_leaf`] ends at each of `gaps` along X. With `trenches`, one
/// of a metre crosses the floor every four, from nine metres off, and they are
/// jumped.
fn yard(
    others: usize,
    wide: f64,
    gaps: &[[f64; 2]],
    trenches: bool,
) -> (
    RuntimeSpatialBridge,
    NativeCollisionNavigationReplaceRequest,
) {
    // Between the trenches lies a strip of floor each.
    let strips: Vec<_> = if trenches {
        let far =
            (0..15).flat_map(|at| [10.0, -13.0].map(|z: f64| z + z.signum() * at as f64 * 4.0));
        let far = far.map(|z| [z, z + 3.0]);
        far.chain([[-9.0, 9.0]]).collect()
    } else {
        vec![[-70.0, 70.0]]
    };
    let floor = strips.into_iter().zip(200..);
    let floor =
        floor.map(|([south, north], id)| placed(id, [[-70.0, -1.0, south], [70.0, 0.0, north]]));
    let crates = (0..others).map(|at| {
        let (x, z) = ((at % 50) as f64 * 2.7 - 67.0, (at / 50) as f64 * 3.3 - 66.0);
        placed(1000 + at as u64, [[x, 0.0, z], [x + 0.4, 1.0, z + 0.4]])
    });
    let mut west = -70.0;
    let ends = gaps
        .iter()
        .copied()
        .chain((!gaps.is_empty()).then_some([70.0; 2]));
    let walls = ends.zip(10..).map(|([low, high], id)| {
        let wall = placed(id, [[west, 0.0, 1.0], [low, 2.5, 1.1]]);
        west = high;
        wall
    });
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, []).unwrap();
    scene
        .replace_static_mesh_colliders(
            [cube()],
            floor.chain(crates).chain(walls).collect::<Vec<_>>(),
        )
        .unwrap();
    let (bridge, mut request) = over(&Arc::new(scene), 1, 0.5, false);
    let half = (wide * 0.5) as f32;
    (request.world_min.x, request.world_min.z) = (-half, -half);
    (request.world_max.x, request.world_max.z) = (half, half);
    request.config.jump_gap_cells = if trenches { 4 } else { 0 };
    (bridge, request)
}

/// Lays a leaf of 1.4 by 0.1 m at (1, 1), or takes it away.
fn turn_leaf(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle, there: bool) {
    let one = |x, y, z| NativeVec3 { x, y, z };
    let leaf = NativeStaticMeshInstance {
        id: 100,
        asset: 1,
        transform: NativeTransform {
            translation: one(1.7, 1.25, 1.05),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: one(1.4, 2.5, 0.1),
        },
    };
    let removed = 100;
    let request = NativeCollisionResidencyRequest {
        session,
        assets: std::ptr::null(),
        assets_len: 0,
        vertices: std::ptr::null(),
        vertices_len: 0,
        triangles: std::ptr::null(),
        triangles_len: 0,
        instances: &leaf,
        instances_len: usize::from(there),
        removed_assets: std::ptr::null(),
        removed_assets_len: 0,
        removed_instances: &removed,
        removed_instances_len: usize::from(!there),
        deferred: false,
    };
    bridge.apply_collision_residency(&request).unwrap();
}

/// The components of a grid, as the cells each of them has.
fn components(
    bridge: &RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
) -> (usize, String) {
    let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
    let components = grid.components.as_ref().unwrap();
    (components.len(), fingerprint(bridge, session))
}

/// Many crates set down at once, more than are worth a box each, change the
/// columns near them only, and the grid is the one derived whole.
#[test]
fn a_grid_among_many_changes_derives_the_columns_near_them() {
    let (mut bridge, request) = yard(0, 100.0, &[], false);
    let session = request.session;
    bridge.replace_collision_navigation(&request).unwrap();
    let place = |at: usize| {
        let (x, z) = ((at % 30) as f64 * 0.7 - 30.0, (at / 30) as f64 * 0.9 - 30.0);
        placed(5000 + at as u64, [[x, 0.0, z], [x + 0.4, 1.0, z + 0.4]])
    };
    let crates: Vec<_> = (0..600).map(place).collect();
    let set = |bridge: &mut RuntimeSpatialBridge, crates: Vec<StaticMeshColliderInstance>, gone| {
        let state = bridge.sessions.get_mut(&session.value).unwrap();
        state.change_static_meshes(|state| {
            let scene = Arc::make_mut(&mut state.scene);
            scene
                .apply_static_mesh_residency([], crates, [], gone)
                .unwrap();
        });
    };
    set(&mut bridge, crates.clone(), Vec::new());
    let receipt = bridge.replace_collision_navigation(&request).unwrap();
    assert!(receipt.derived_column_count > 1000);
    assert!(receipt.derived_column_count * 10 < receipt.reused_column_count);

    let state = bridge.sessions[&session.value].scene.clone();
    let (mut other, mut alone) = over(&state, 1, 0.5, false);
    (alone.world_min, alone.world_max) = (request.world_min, request.world_max);
    other.replace_collision_navigation(&alone).unwrap();
    assert_eq!(
        components(&bridge, session),
        components(&other, alone.session)
    );

    // The same crates under other numbers are the same ground.
    let gone = crates.iter().map(|instance| instance.id).collect();
    let numbered = crates
        .into_iter()
        .map(|instance| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(instance.id.0 + 7),
            ..instance
        });
    let (first, rest): (Vec<_>, Vec<_>) = numbered.partition(|instance| instance.id.0 < 5300);
    set(&mut bridge, first.into_iter().chain(rest).collect(), gone);
    let receipt = bridge.replace_collision_navigation(&request).unwrap();
    assert_eq!(receipt.derived_column_count, 0);
}

/// What a small change of the collision costs, by how large the grid is and
/// how many other colliders there are:
/// `cargo test --release -p csharp-engine-services --lib measure_small_changes -- --ignored --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn measure_small_changes() {
    const ROUNDS: usize = 200;
    /// Where the leaf turns.
    const GATE: [f64; 2] = [1.0, 2.4];
    let open: &[[f64; 2]] = &[];
    for (name, others, gaps, trenches) in [
        ("open", 0, open, false),
        ("open", 2000, open, false),
        ("two gates", 0, &[GATE, [5.0, 6.4]], false),
        ("a gate 7 m off", 0, &[GATE, [9.0, 10.4]], false),
        ("a gate 7 m off, trenches", 0, &[GATE, [9.0, 10.4]], true),
        ("a far gate", 0, &[GATE, [32.0, 33.4]], false),
        ("one gate", 0, &[GATE], false),
    ] {
        for wide in [10.0, 34.0, 68.0, 136.0] {
            let (mut bridge, request) = yard(others, wide, gaps, trenches);
            let session = request.session;
            let started = std::time::Instant::now();
            bridge.replace_collision_navigation(&request).unwrap();
            let first = started.elapsed().as_micros();
            let [mut leaf, mut shut, mut opened, mut same] =
                [(); 4].map(|()| Vec::with_capacity(ROUNDS));
            let mut receipt = None;
            for round in 0..ROUNDS {
                let started = std::time::Instant::now();
                turn_leaf(&mut bridge, session, round % 2 == 0);
                leaf.push(started.elapsed());
                let started = std::time::Instant::now();
                receipt = Some(bridge.replace_collision_navigation(&request).unwrap());
                let change = if round % 2 == 0 {
                    &mut shut
                } else {
                    &mut opened
                };
                change.push(started.elapsed());
                let started = std::time::Instant::now();
                bridge.replace_collision_navigation(&request).unwrap();
                same.push(started.elapsed());
            }
            let receipt = receipt.unwrap();
            let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
            let edges = grid.edge_admission.as_ref().unwrap();
            let cells = grid.vertical_mapping.as_ref().unwrap().stood_on();
            let jumps: usize = cells.map(|(cell, ..)| edges.beyond(cell).count()).sum();
            let of = |took: &mut Vec<std::time::Duration>| {
                took.sort_unstable();
                [0, took.len() / 2].map(|at| took[at].as_micros())
            };
            println!(
                "SMALL {name}, others={others} wide={wide} jumps={jumps} first_us={first} derived={} reused={} shut_us={:?} opened_us={:?} same_us={:?} leaf_us={:?}",
                receipt.derived_column_count,
                receipt.reused_column_count,
                of(&mut shut),
                of(&mut opened),
                of(&mut same),
                of(&mut leaf),
            );
        }
    }
}

/// Everything of a published grid in a number, to see two versions agree.
pub(super) fn fingerprint(
    bridge: &RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
) -> String {
    use std::hash::{Hash, Hasher};
    let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    let mapping = grid.vertical_mapping.as_ref().unwrap();
    for (cell, height, _) in mapping.stood_on() {
        (cell.x, cell.y, cell.z, height.to_bits()).hash(&mut hash);
    }
    for (cell, _, center) in mapping.stood_on() {
        let middle = grid.projection.grid().voxel_center_world(cell);
        if center != [middle.x, middle.z] {
            (cell.x, cell.z, center.map(f64::to_bits)).hash(&mut hash);
        }
    }
    format!("{:016x} {:016x}", grid.projection_hash(), hash.finish())
}
