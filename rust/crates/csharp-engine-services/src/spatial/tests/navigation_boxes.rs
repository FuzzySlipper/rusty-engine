//! A grid over a street of boxes, as a game's first town or a test's room is
//! put together: a cube's mesh, set up at a size of its own for each wall.

use super::*;
use crate::spatial::collision_navigation;
use engine_spatial::{
    CharacterControllerConfig, StaticMeshAssetId, StaticMeshColliderAsset,
    StaticMeshColliderInstance, StaticMeshInstanceId, StaticMeshTransform, VoxelCollisionScene,
};
use std::sync::Arc;

const GRID: u64 = 7;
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
    let instances = boxes
        .zip(1..)
        .map(|([min, max], id)| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(id),
            asset: StaticMeshAssetId(1),
            transform: StaticMeshTransform {
                translation: [0, 1, 2].map(|axis| (min[axis] + max[axis]) * 0.5),
                scale: [0, 1, 2].map(|axis| max[axis] - min[axis]),
                ..StaticMeshTransform::IDENTITY
            },
        });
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

/// Everything of a published grid in a number, to see two versions agree.
fn fingerprint(bridge: &RuntimeSpatialBridge, session: NativeSpatialSessionHandle) -> String {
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
