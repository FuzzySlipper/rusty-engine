//! Solid areas (#12568): each closes on a grid what a collider of its shape
//! would have closed had the grid been derived with it there.

use super::*;
use engine_spatial::CharacterControllerConfig;
use std::time::Duration;

const GRID: u64 = 3;
/// Two rooms of 6 by 4 m and a wall of half a metre between, with a doorway.
const WIDE: i64 = 24;
const DEEP: i64 = 34;
const WALL: std::ops::Range<i64> = 16..18;
const VOXEL: f64 = 0.25;

/// A box, turned about the vertical through its middle.
#[derive(Clone, Copy)]
struct Leaf {
    middle: [f32; 3],
    half: [f32; 3],
    turn: f32,
}

impl Leaf {
    fn area(self, id: u64) -> NativeNavigationArea {
        let corner = |side: f32| {
            let at = |axis: usize| self.middle[axis] + side * self.half[axis];
            NativeVec3 {
                x: at(0),
                y: at(1),
                z: at(2),
            }
        };
        NativeNavigationArea {
            id,
            min: corner(-1.0),
            max: corner(1.0),
            turn: self.turn,
            kind: NativeNavigationAreaKind::Solid,
            ..Default::default()
        }
    }

    /// The same box as triangles.
    fn mesh(self) -> (Vec<[f64; 3]>, Vec<[u32; 3]>) {
        let (sin, cos) = self.turn.sin_cos();
        let corners = (0..8u32).map(|corner| {
            let side = |bit: u32| if corner >> bit & 1 == 1 { 1.0 } else { -1.0 };
            let [x, y, z] = [0, 1, 2].map(|axis| side(axis as u32) * self.half[axis]);
            [
                self.middle[0] + x * cos + z * sin,
                self.middle[1] + y,
                self.middle[2] - x * sin + z * cos,
            ]
            .map(f64::from)
        });
        let sides = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let triangles = sides
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]);
        (corners.collect(), triangles.collect())
    }
}

/// The rooms, whose doorway is `door` along x, and leaves that stand there.
fn rooms(door: std::ops::Range<i64>, leaves: &[Leaf]) -> Arc<VoxelCollisionScene> {
    rooms_over(door, 0..0, leaves)
}

/// The rooms with a ditch across, in rows `ditch`.
fn rooms_over(
    door: std::ops::Range<i64>,
    ditch: std::ops::Range<i64>,
    leaves: &[Leaf],
) -> Arc<VoxelCollisionScene> {
    let mut voxels = Vec::new();
    for x in -1..WIDE + 1 {
        for z in -1..DEEP + 1 {
            let outside = x < 0 || z < 0 || x == WIDE || z == DEEP;
            let wall = outside || WALL.contains(&z) && !door.contains(&x);
            let low = if ditch.contains(&z) { -9 } else { -1 };
            let high = if wall { 9 } else { low + 1 };
            voxels.extend((low..high).map(|y| [x, y, z]));
        }
    }
    let mut scene = VoxelCollisionScene::from_solid_voxels(VOXEL, 16, voxels).unwrap();
    let assets = leaves.iter().zip(1..).map(|(leaf, id)| {
        let (corners, triangles) = leaf.mesh();
        StaticMeshColliderAsset::new(StaticMeshAssetId(id), corners, triangles).unwrap()
    });
    let instances = (1..=leaves.len() as u64).map(|id| StaticMeshColliderInstance {
        id: StaticMeshInstanceId(id),
        asset: StaticMeshAssetId(id),
        transform: StaticMeshTransform::IDENTITY,
    });
    let (assets, instances): (Vec<_>, Vec<_>) = (assets.collect(), instances.collect());
    scene
        .replace_static_mesh_colliders(assets, instances)
        .unwrap();
    Arc::new(scene)
}

fn derive(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    cell: f64,
    radius: f32,
    deferred: bool,
) {
    derive_for(bridge, session, cell, body(radius), deferred);
}

fn body(radius: f32) -> CharacterControllerConfig {
    let mut character = CharacterControllerConfig::default();
    character.shape.radius = radius;
    character.shape.standing_height = 1.7;
    character
}

fn derive_for(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    cell: f64,
    character: CharacterControllerConfig,
    deferred: bool,
) {
    let mut config = collision_navigation::flat_config(cell, 1, 0.3, 1.7, 45.0);
    config.grid_id = GRID;
    config.character = native_character_config(character);
    config.diagonal_neighbors = true;
    config.vertical_search_cells = 1;
    config.maximum_cells = 1 << 16;
    // Over a ditch of a metre.
    config.jump_gap_cells = (1.0 / cell) as u32;
    let request = NativeCollisionNavigationReplaceRequest {
        session,
        world_min: NativeVec3::default(),
        world_max: NativeVec3 {
            x: (WIDE as f64 * VOXEL) as f32,
            y: 2.0,
            z: (DEEP as f64 * VOXEL) as f32,
        },
        config,
        deferred,
    };
    bridge.replace_collision_navigation(&request).unwrap();
}

fn laid(
    scene: Arc<VoxelCollisionScene>,
    cell: f64,
    radius: f32,
) -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
    laid_for(scene, cell, body(radius))
}

fn laid_for(
    scene: Arc<VoxelCollisionScene>,
    cell: f64,
    character: CharacterControllerConfig,
) -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = create_session(&api(&mut bridge));
    bridge.sessions.get_mut(&session.value).unwrap().scene = scene;
    derive_for(&mut bridge, session, cell, character, false);
    (bridge, session)
}

fn set(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    areas: &[NativeNavigationArea],
    removed: &[u64],
) {
    let api = api(bridge);
    let request = NativeNavigationAreasRequest {
        session,
        areas: areas.as_ptr(),
        areas_len: areas.len(),
        removed: removed.as_ptr(),
        removed_len: removed.len(),
        grid_id: GRID,
    };
    let set = unsafe { (api.set_navigation_areas)(api.context, &request, std::ptr::null_mut()) };
    assert_eq!(set, ABI_OK);
}

/// Where each open cell is stood in, to the millimetre, and each open step.
type Open = (
    BTreeMap<VoxelCoord, [i64; 3]>,
    BTreeSet<(VoxelCoord, VoxelCoord)>,
);

fn open(bridge: &RuntimeSpatialBridge, session: NativeSpatialSessionHandle) -> Open {
    let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
    let (rules, edges) = (grid.traversal(), grid.edge_admission.as_ref().unwrap());
    let cells: Vec<_> = (grid.projection.walkable_cells())
        .filter(|cell| rules.is_allowed(*cell))
        .collect();
    let steps = cells.iter().flat_map(|from| {
        let to = edges.from(*from).filter(|to| rules.allows_step(*from, *to));
        to.map(|to| (*from, to)).collect::<Vec<_>>()
    });
    let steps = steps.collect();
    let stands = cells.iter().map(|cell| {
        let at = grid.cell_center(*cell);
        let at = [at.x, at.y, at.z].map(|along| (f64::from(along) * 1000.0).round() as i64);
        (*cell, at)
    });
    (stands.collect(), steps)
}

/// Checks that areas leave open what colliders in their place do. A step that
/// is only there with the collider, where somebody stands aside, does not
/// count: an area opens nothing.
fn assert_as_solid(door: std::ops::Range<i64>, leaves: &[Leaf], cell: f64, radius: f32) -> Open {
    let (bare, session) = laid(rooms(door.clone(), &[]), cell, radius);
    let bare = open(&bare, session);
    let left = assert_same(|leaves| rooms(door.clone(), leaves), leaves, cell, radius);
    assert!(left.1.len() < bare.1.len(), "it closes something");
    left
}

fn assert_same(
    rooms: impl Fn(&[Leaf]) -> Arc<VoxelCollisionScene>,
    leaves: &[Leaf],
    cell: f64,
    radius: f32,
) -> Open {
    let (mut bridge, session) = laid(rooms(&[]), cell, radius);
    let bare = open(&bridge, session);
    let areas: Vec<_> = leaves
        .iter()
        .zip(1..)
        .map(|(leaf, id)| leaf.area(id))
        .collect();
    set(&mut bridge, session, &areas, &[]);
    let (cells, steps) = open(&bridge, session);
    let (real, session_real) = laid(rooms(leaves), cell, radius);
    let (mut real_cells, mut real_steps) = open(&real, session_real);
    real_cells.retain(|cell, _| bare.0.contains_key(cell));
    real_steps.retain(|step| bare.1.contains(step));
    assert_eq!(cells, real_cells, "cells of {cell} m, a body of {radius} m");
    let only = |one: &BTreeSet<_>, other: &BTreeSet<_>| -> Vec<_> {
        one.difference(other).copied().collect()
    };
    let missed = (only(&steps, &real_steps), only(&real_steps, &steps));
    assert_eq!(
        missed,
        (vec![], vec![]),
        "steps of {cell} m, a body of {radius} m"
    );
    // Taken away, it leaves all as it was.
    let ids: Vec<_> = areas.iter().map(|area| area.id).collect();
    set(&mut bridge, session, &[], &ids);
    assert_eq!(open(&bridge, session), bare);
    (cells, steps)
}

/// The leaf of a shut door, 5 cm thick, so far across the wall.
fn shut(door: &std::ops::Range<i64>, z: f32) -> Leaf {
    let voxel = VOXEL as f32;
    let (low, high) = (door.start as f32 * voxel, door.end as f32 * voxel);
    Leaf {
        middle: [(low + high) * 0.5, 1.0, z],
        half: [(high - low) * 0.5, 1.0, 0.025],
        turn: 0.0,
    }
}

/// Whether any way leads from one room to the other.
fn joined((cells, steps): &Open, cell: f64) -> bool {
    let row = |z: f64| (z / cell) as i64;
    let mut seen: BTreeSet<_> = (cells.keys())
        .filter(|cell| cell.z < row(3.5))
        .copied()
        .collect();
    loop {
        let next: Vec<_> = (steps.iter())
            .filter(|(from, to)| seen.contains(from) && !seen.contains(to))
            .map(|(_, to)| *to)
            .collect();
        if next.is_empty() {
            return seen.iter().any(|cell| cell.z > row(5.0));
        }
        seen.extend(next);
    }
}

#[test]
fn a_thin_leaf_closes_what_a_collider_there_does() {
    for cell in [0.5, 0.25] {
        for door in [8..12, 9..14] {
            // In the middle of the wall, between two cells and in one; flush
            // with a side of it.
            for z in [4.25, 4.125, 4.0, 4.4, 4.475] {
                for radius in [0.2, 0.3] {
                    let open = assert_as_solid(door.clone(), &[shut(&door, z)], cell, radius);
                    assert!(!joined(&open, cell), "through {door:?} at {z}, {cell} m");
                }
            }
        }
    }
}

#[test]
fn a_leaf_that_stands_open_or_ajar_closes_what_a_collider_there_does() {
    let door = 8..14;
    for cell in [0.5, 0.25] {
        for turn in [0.0f32, 0.4, 1.1, std::f32::consts::FRAC_PI_2, 2.5, -0.7] {
            // Hung at one side of the doorway.
            let half = 0.7;
            let leaf = Leaf {
                middle: [2.05 + half * turn.cos(), 1.0, 4.0 - half * turn.sin()],
                half: [half, 1.0, 0.025],
                turn,
            };
            assert_as_solid(door.clone(), &[leaf], cell, 0.25);
        }
    }
}

#[test]
fn a_leaf_that_goes_leaves_what_another_near_it_closes() {
    let door = 8..14;
    for cell in [0.5, 0.25] {
        for eighth in 1..24 {
            let stays = shut(&door, 4.3).area(1);
            let goes = shut(&door, 4.3 - eighth as f32 * 0.125).area(2);
            let (mut bridge, session) = laid(rooms(door.clone(), &[]), cell, 0.25);
            set(&mut bridge, session, &[stays], &[]);
            let alone = open(&bridge, session);
            set(&mut bridge, session, &[goes], &[]);
            set(&mut bridge, session, &[], &[2]);
            assert_eq!(open(&bridge, session), alone, "{cell} m, {eighth}");
        }
    }
}

#[test]
fn a_leaf_over_a_ditch_closes_the_jumps_a_collider_there_does() {
    let door = 8..14;
    for cell in [0.5, 0.25] {
        for (z, height) in [(4.25, 1.0), (4.0, 0.1), (3.92, 1.0)] {
            // The low one lies between two columns: a collider in the middle of
            // one is a floor there, and floors have no jumps over them. None
            // touches a body that stands in the middle of a cell by a hair.
            let mut leaf = shut(&door, z);
            (leaf.middle[1], leaf.half[1]) = (height, height);
            let ditch = |leaves: &[Leaf]| rooms_over(door.clone(), 15..19, leaves);
            let (bare, session) = laid(ditch(&[]), cell, 0.25);
            assert!(
                joined(&open(&bare, session), cell),
                "over the ditch, {cell} m"
            );
            let left = assert_same(ditch, &[leaf], cell, 0.25);
            assert_eq!(
                joined(&left, cell),
                height < 0.5,
                "{height} m high at {z}, {cell} m"
            );
        }
    }
}

#[test]
fn solids_beside_one_another_close_what_colliders_there_do() {
    let door = 8..14;
    let crate_at = |x: f32, z: f32, half: f32| Leaf {
        middle: [x, half, z],
        half: [half; 3],
        turn: 0.3,
    };
    // The way between two crates is as wide as both leave it, and a board of
    // 10 cm across the doorway is stepped over.
    let board = Leaf {
        middle: [2.75, 0.05, 4.25],
        half: [0.75, 0.05, 0.1],
        turn: 0.0,
    };
    let crates = [crate_at(2.0, 2.0, 0.4), crate_at(3.3, 2.1, 0.45)];
    for cell in [0.5, 0.25] {
        assert_as_solid(door.clone(), &crates, cell, 0.25);
        let (mut bridge, session) = laid(rooms(door.clone(), &[]), cell, 0.25);
        set(&mut bridge, session, &[board.area(1)], &[]);
        assert!(joined(&open(&bridge, session), cell), "over the board");
        // One after the other comes to the same as both at once.
        set(&mut bridge, session, &[crates[0].area(2)], &[1]);
        set(&mut bridge, session, &[crates[1].area(3)], &[]);
        let both = open(&bridge, session);
        let (mut other, there) = laid(rooms(door.clone(), &[]), cell, 0.25);
        let areas = [crates[0].area(2), crates[1].area(3), board.area(1)];
        set(&mut other, there, &areas, &[]);
        set(&mut other, there, &[], &[1]);
        assert_eq!(open(&other, there), both);
    }
}

#[test]
fn a_shut_leaf_stays_shut_on_the_next_grid_and_as_the_world_moves() {
    let door = 8..12;
    let leaf = shut(&door, 4.25);
    let (mut bridge, session) = laid(rooms(door.clone(), &[]), 0.5, 0.3);
    set(&mut bridge, session, &[leaf.area(1)], &[]);
    let closed = open(&bridge, session);
    let steps = closed.1.clone();
    derive(&mut bridge, session, 0.5, 0.3, true);
    while bridge.sessions[&session.value]
        .derivations
        .contains_key(&GRID)
    {
        bridge.settle_deferred_residency();
        std::thread::yield_now();
    }
    assert_eq!(open(&bridge, session), closed);
    navigation_grids::commit_world_origin(&mut bridge, session, [5, 0, -3]);
    assert_eq!(open(&bridge, session).1, steps);
    // Set again where it stands now, on the grid that moved.
    let mut moved = leaf;
    moved.middle[0] -= 5.0;
    moved.middle[2] += 3.0;
    set(&mut bridge, session, &[], &[1]);
    assert!(joined(&open(&bridge, session), 0.5));
    set(&mut bridge, session, &[moved.area(1)], &[]);
    assert_eq!(open(&bridge, session).1, steps);
}

/// The supports of a column, as a product reads them.
fn supports(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    [x, z]: [i64; 2],
) -> Vec<NativeCollisionNavigationSample> {
    let api = api(bridge);
    let request = NativeCollisionNavigationColumnRequest {
        session,
        x,
        z,
        grid_id: GRID,
    };
    let mut column = NativeCollisionNavigationColumnResult::default();
    let explained = unsafe {
        let error = std::ptr::null_mut();
        (api.explain_collision_navigation_column)(api.context, &request, &mut column, error)
    };
    assert_eq!(explained, ABI_OK);
    let samples = unsafe { std::slice::from_raw_parts(column.samples, column.samples_len) };
    let supports = samples.iter().filter(|sample| {
        let is_support = sample.outcome == NativeCollisionNavigationSampleOutcome::Support;
        assert!(is_support || native_vec3_value(sample.stand) == Vec3::ZERO);
        is_support
    });
    supports.copied().collect()
}

/// Checks that columns and routes say where each cell of the grid is stood
/// in, once the origin has moved it by `cells`.
fn assert_says_where_cells_are_stood_in(
    bridge: &mut RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    cells: [i64; 2],
) {
    let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
    let walkable = grid.projection.walkable_cells();
    let stands: Vec<_> = walkable
        .map(|cell| (cell, grid.is_open(cell), grid.cell_center(cell)))
        .collect();
    for (cell, is_open, stand) in stands {
        let column = [cell.x + cells[0], cell.z + cells[1]];
        let of_cell = |sample: &NativeCollisionNavigationSample| sample.cell.y == cell.y;
        let supports = supports(bridge, session, column);
        let support = supports.into_iter().find(of_cell).unwrap();
        assert_eq!(support.allowed, is_open, "{cell:?}");
        let off = (native_vec3_value(support.stand) - stand).length();
        assert!(!is_open || off < 1.0e-4, "{cell:?}: {stand:?} {support:?}");
        let request = NativeNavigationStepRequest {
            session,
            from: native_vec3(stand),
            // Outside the rooms.
            target: native_vec3(stand + Vec3::new(100.0, 0.0, 0.0)),
            max_step_units: 1.0,
            max_visited: 8192,
            grid_id: GRID,
            ..Default::default()
        };
        let refused = assert_waypoint_matches_step(bridge, request);
        assert_ne!(refused.outcome, NativeNavigationPathOutcome::Reached);
        let start = if is_open { stand } else { Vec3::ZERO };
        assert_eq!(native_vec3_value(refused.start), start, "{cell:?}");
    }
}

#[test]
fn a_column_and_a_route_say_where_a_cell_is_stood_in() {
    // A doorway narrower than two cells, off the middle of its column, and a
    // leaf ajar that a body in the next cells stands aside of.
    let (mut bridge, session) = laid(rooms(9..13, &[]), 0.5, 0.3);
    let beside = |bridge: &RuntimeSpatialBridge| {
        let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
        let open = grid.projection.walkable_cells().filter(|cell| {
            let middle = grid.projection.grid().voxel_center_world(*cell);
            let stand = grid.standing_place(*cell);
            grid.is_open(*cell) && [stand.x - middle.x, stand.z - middle.z] != [0.0; 2]
        });
        open.count()
    };
    let by_walls = beside(&bridge);
    assert!(by_walls > 0);
    assert_says_where_cells_are_stood_in(&mut bridge, session, [0, 0]);
    let leaf = Leaf {
        middle: [1.3, 1.0, 2.05],
        half: [0.5, 1.0, 0.04],
        turn: 0.4,
    };
    set(&mut bridge, session, &[leaf.area(1)], &[]);
    assert!(beside(&bridge) > by_walls);
    assert_says_where_cells_are_stood_in(&mut bridge, session, [0, 0]);
    navigation_grids::commit_world_origin(&mut bridge, session, [5, 0, -3]);
    let gone = bridge.sessions[&session.value].grid(GRID).unwrap();
    assert_eq!(gone.grid_origin, [-5.0, 0.0, 3.0]);
    assert_says_where_cells_are_stood_in(&mut bridge, session, [-10, 6]);
}

#[test]
fn every_way_that_is_asked_for_goes_round_a_leaf() {
    let door = 8..12;
    let (mut bridge, session) = laid(rooms(door.clone(), &[]), 0.5, 0.3);
    let cell = |z: f64| NativePlanarNavCell {
        x: 5,
        y: 0,
        z: (z / 0.5) as i64,
    };
    let between = |bridge: &mut RuntimeSpatialBridge, from: f32, to: f32| {
        let (start, goal) = (cell(from.into()), cell(to.into()));
        let request = NativeNavigationPathRequest {
            session,
            start,
            goal,
            max_visited: 10_000,
            grid_id: GRID,
            ..Default::default()
        };
        let path = bridge.request_navigation_path(request).unwrap().outcome;
        let request = NativeNavigationWeightedPathRequest {
            session,
            start,
            goal,
            max_visited: 10_000,
            grid_id: GRID,
            ..Default::default()
        };
        let weighted = bridge.request_weighted_navigation_path(request).unwrap();
        let at = |z: f32| NativeVec3 { x: 2.75, y: 0.0, z };
        let step = NativeNavigationStepRequest {
            from: at(from),
            target: at(to),
            grid_id: GRID,
            ..navigation_step_request(session, 10_000)
        };
        let step = assert_waypoint_matches_step(bridge, step);
        [path, weighted.outcome, step.outcome]
    };
    let outcomes = |bridge: &mut RuntimeSpatialBridge| between(bridge, 2.0, 6.0);
    use NativeNavigationPathOutcome::{GoalBlocked, NoPath, Reached, StartBlocked};
    assert_eq!(outcomes(&mut bridge), [Reached; 3]);
    set(&mut bridge, session, &[shut(&door, 4.25).area(1)], &[]);
    assert_eq!(outcomes(&mut bridge), [NoPath; 3]);
    // From where it closes a cell and to there it is as with a closed area.
    let leaf = shut(&door, 4.25).area(1);
    let closed = NativeNavigationArea {
        kind: NativeNavigationAreaKind::Closed,
        ..leaf
    };
    let [solid, closed] = [leaf, closed].map(|area| {
        set(&mut bridge, session, &[area], &[]);
        [(4.25, 6.0), (2.0, 4.25)].map(|(from, to)| between(&mut bridge, from, to))
    });
    assert_eq!(solid, closed);
    assert_eq!(solid.map(|all| all[0]), [StartBlocked, GoalBlocked]);
    set(&mut bridge, session, &[], &[1]);
    assert_eq!(outcomes(&mut bridge), [Reached; 3]);
}

/// The ground a crowd makes of the grid, with what is closed now.
fn ground(bridge: &RuntimeSpatialBridge, session: NativeSpatialSessionHandle) -> svc_crowd::Ground {
    let mut ground = bridge.crowd_cells(session, GRID).unwrap().ground();
    let costs = bridge.crowd_costs(session, GRID);
    let mut cost = costs.base_price(&ground);
    for area in costs.crowd_areas(&ground) {
        for cell in area.cells {
            let slot = &mut cost[cell as usize];
            *slot = slot.max(area.cost);
        }
    }
    let shut = costs.shut(&ground);
    ground.set_costs(cost, shut);
    ground
}

/// What of it is open, step by step.
fn steps_of(ground: &svc_crowd::Ground) -> BTreeSet<(VoxelCoord, VoxelCoord)> {
    let at = |cell: u32| {
        let [x, y, z] = ground.cells()[cell as usize].map(i64::from);
        VoxelCoord::new(x, y, z)
    };
    let cells = (0..ground.len() as u32).filter(|cell| !ground.closed(*cell));
    let steps = cells.flat_map(|from| {
        let to = (0..8).map(move |way| ground.step(from, way));
        to.filter(|to| *to != svc_crowd::NONE)
            .map(move |to| (from, to))
    });
    steps.map(|(from, to)| (at(from), at(to))).collect()
}

#[test]
fn a_crowd_has_the_steps_that_ways_have() {
    let door = 9..14;
    for (cell, z) in [(0.5, 4.0), (0.5, 4.4), (0.25, 4.25)] {
        let (mut bridge, session) = laid(rooms(door.clone(), &[]), cell, 0.25);
        let bare = steps_of(&ground(&bridge, session));
        assert_eq!(bare, open(&bridge, session).1);
        set(&mut bridge, session, &[shut(&door, z).area(1)], &[]);
        let ground = ground(&bridge, session);
        assert_eq!(steps_of(&ground), open(&bridge, session).1, "{cell} m, {z}");

        // Twenty who want to the other room, some of them on their way there.
        let mut crowd = svc_crowd::Crowd::new();
        crowd.set_ground(0, svc_crowd::Plan::new(ground));
        for id in 0..20u64 {
            let (x, z) = (0.75 + (id % 5) as f32 * 1.1, 0.5 + (id / 5) as f32 * 0.8);
            let body = svc_crowd::Body {
                radius: 0.25,
                ..Default::default()
            };
            crowd.set(id, body, [x, 0.0, z], 0.0);
        }
        let to_there = |id: u64| svc_crowd::Goal::Go {
            to: [0.75 + (id % 5) as f32 * 1.1, 0.0, 6.5],
            within: 0.3,
            yaw: None,
            whom: None,
            at_full_speed: false,
        };
        (0..20).for_each(|id| crowd.set_goal(id, to_there(id)));
        for _ in 0..60 * 10 {
            crowd.step(1.0 / 60.0, &svc_crowd::Alone);
            assert!(crowd.read().all(|walker| walker.at[2] < z));
        }
        assert!(crowd
            .read()
            .all(|walker| walker.state == svc_crowd::State::NoWay));
    }
}

/// What setting a leaf and taking it away costs the update, against a grid
/// derived anew:
/// `cargo test --release -p csharp-engine-services --lib measure_solid_areas -- --ignored --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn measure_solid_areas() {
    const ROUNDS: u32 = 200;
    let door = 8..14;
    for (cell, turn) in [(0.5, 0.0), (0.5, 0.4), (0.25, 0.0), (0.25, 0.4)] {
        let leaf = Leaf {
            turn,
            ..shut(&door, 4.25)
        };
        let leaf = leaf.area(1);
        let (mut bridge, session) = laid(rooms(door.clone(), &[]), cell, 0.25);
        let mut time = |turn: &mut dyn FnMut(&mut RuntimeSpatialBridge) -> Duration| {
            let mut took: Vec<_> = (0..ROUNDS)
                .map(|_| turn(&mut bridge).as_secs_f64() * 1e6)
                .collect();
            took.sort_by(f64::total_cmp);
            // The middle, and all but the worst of a hundred.
            [took.len() / 2, took.len() * 99 / 100].map(|at| took[at] as u32)
        };
        let shuts = time(&mut |bridge| {
            let started = Instant::now();
            set(bridge, session, &[leaf], &[]);
            let took = started.elapsed();
            set(bridge, session, &[], &[1]);
            took
        });
        let opens = time(&mut |bridge| {
            set(bridge, session, &[leaf], &[]);
            let started = Instant::now();
            set(bridge, session, &[], &[1]);
            started.elapsed()
        });
        let grid = time(&mut |bridge| {
            bridge
                .clear_navigation(NativeNavigationClearRequest {
                    session,
                    grid_id: GRID,
                })
                .unwrap();
            let started = Instant::now();
            derive(bridge, session, cell, 0.25, false);
            started.elapsed()
        });
        println!("SOLID_AREA cell={cell} turn={turn} shuts_us={shuts:?} opens_us={opens:?} grid_us={grid:?}");
    }
}

/// A route between two places of [`GRID`]: its outcome, and its cells.
fn route(
    bridge: &RuntimeSpatialBridge,
    session: NativeSpatialSessionHandle,
    [from, target]: [Vec3; 2],
) -> (NativeNavigationPathOutcome, Vec<VoxelCoord>) {
    let session_state = &bridge.sessions[&session.value];
    let request = NativeNavigationStepRequest {
        session,
        from: native_vec3(from),
        target: native_vec3(target),
        max_step_units: 100.0,
        max_visited: 8192,
        grid_id: GRID,
        ..Default::default()
    };
    let grid = session_state.grid(GRID).unwrap();
    let (step, path) = evaluate_navigation_step_facts(session_state, grid, request);
    if let Some(first) = path.first() {
        assert_eq!(native_vec3_value(step.start), grid.cell_center(*first));
    }
    (step.outcome, path)
}

/// A wall 10 cm thick across the rooms at `z`, with a doorway at its far end.
fn thin_wall(z: f32) -> [Leaf; 2] {
    [[0.0, 4.0], [5.4, 6.0]].map(|[low, high]: [f32; 2]| Leaf {
        middle: [(low + high) * 0.5, 1.0, z],
        half: [(high - low) * 0.5, 1.0, 0.05],
        turn: 0.0,
    })
}

/// The floor with `leaves` on it, as colliders or as solid areas.
fn floor_with(
    leaves: &[Leaf],
    areas: bool,
    cell: f64,
    character: CharacterControllerConfig,
) -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
    let stand = if areas { &[] } else { leaves };
    let (mut bridge, session) = laid_for(rooms(0..WIDE, stand), cell, character);
    if areas {
        let areas: Vec<_> = leaves
            .iter()
            .zip(1..)
            .map(|(leaf, id)| leaf.area(id))
            .collect();
        set(&mut bridge, session, &areas, &[]);
    }
    (bridge, session)
}

/// A body that steps as the default one does, and one that does not step.
fn with_and_without_steps(radius: f32) -> [CharacterControllerConfig; 2] {
    let stepping = body(radius);
    let mut level = stepping.clone();
    level.surface.maximum_step_height = 0.0;
    [stepping, level]
}

#[test]
fn a_route_keeps_to_the_side_of_a_thin_wall_its_ends_are_on() {
    for (cell, radius) in [(1.0, 0.2), (1.0, 0.3), (0.75, 0.2)] {
        for character in with_and_without_steps(radius) {
            for areas in [false, true] {
                let cut = (0..20)
                    .map(|at| {
                        assert_keeps_to_its_side(4.0 + at as f32 * 0.05, areas, cell, &character)
                    })
                    .sum::<usize>();
                assert!(cut > 0, "{:?}", (cell, radius, areas));
            }
        }
    }
}

/// Goes from either side of a thin wall at `wall` to the other and back, and
/// says how many of the places beside it lie in a cell open beyond it.
fn assert_keeps_to_its_side(
    wall: f32,
    areas: bool,
    cell: f64,
    character: &CharacterControllerConfig,
) -> usize {
    let (bridge, session) = floor_with(&thin_wall(wall), areas, cell, character.clone());
    let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
    let mut cut = 0;
    for side in [-1.0, 1.0] {
        // On the floor, and as far off it as the snap lets a position be.
        for feet in [0.0, -0.09, 0.09] {
            let off = side * (0.05 + character.shape.radius + 0.02);
            let near = Vec3::new(1.3, feet, wall + off);
            let far = Vec3::new(1.3, 0.0, wall - side * 2.5);
            let own = grid.world_cell(near);
            let is_beyond = |cell| (grid.cell_center(cell).z - wall) * side < 0.0;
            if !grid.projection.is_walkable(own) || !grid.traversal().is_allowed(own) {
                continue;
            }
            cut += usize::from(is_beyond(own));
            for ends in [[near, far], [far, near]] {
                let (outcome, path) = route(&bridge, session, ends);
                let step = character.surface.maximum_step_height;
                let case = (areas, cell, step, wall, near, &path);
                assert_eq!(outcome, NativeNavigationPathOutcome::Reached, "{case:?}");
                let beyond = [path[0], path[path.len() - 1]].map(is_beyond);
                assert_eq!(beyond, ends.map(|end| end == far), "{case:?}");
                // Round by the doorway, more than 3 m off.
                assert!(path.len() as f64 * cell > 6.0, "{case:?}");
            }
        }
    }
    cut
}

/// Checks that a route begins and ends in the cell `place` lies in, which is
/// open, though walls part the place from every cell.
fn assert_keeps_its_cell(walls: &[Leaf], cell: f64, place: Vec3) {
    for character in with_and_without_steps(0.2) {
        for areas in [false, true] {
            let (bridge, session) = floor_with(walls, areas, cell, character.clone());
            let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
            let own = grid.world_cell(place);
            assert!(grid.projection.is_walkable(own) && grid.traversal().is_allowed(own));
            // On the side its own cell is open on.
            let side = (grid.cell_center(own).z - place.z).signum();
            let away = Vec3::new(place.x, 0.0, place.z + side * 2.5);
            for ends in [[place, away], [away, place]] {
                let (outcome, path) = route(&bridge, session, ends);
                let case = (areas, cell, place, &path);
                assert_eq!(outcome, NativeNavigationPathOutcome::Reached, "{case:?}");
                let end = if ends[0] == place {
                    path[0]
                } else {
                    path[path.len() - 1]
                };
                assert_eq!(end, own, "{case:?}");
            }
        }
    }
}

#[test]
fn a_place_walls_part_from_every_cell_keeps_its_own() {
    // Between two walls half a metre apart nobody stands in a cell's middle,
    // and the cell they cut is open beyond one of them. A route begins there
    // all the same: to refuse it would also refuse who is inside a wall, as
    // neither touches anything (#12693).
    let walls = [3.7, 4.3].map(|z| Leaf {
        middle: [3.0, 1.0, z],
        half: [3.0, 1.0, 0.05],
        turn: 0.0,
    });
    assert_keeps_its_cell(&walls, 1.0, Vec3::new(1.3, 0.0, 4.02));
}

#[test]
fn who_got_into_a_wall_is_led_out_of_it() {
    // A wall 0.4 m thick that ends somewhere in a cell, and somebody who
    // clipped its end: so deep in it as to touch none of its faces, or barely.
    for (cell, radius) in [(0.5, 0.2), (0.75, 0.2), (1.0, 0.2), (0.75, 0.3), (1.0, 0.3)] {
        for areas in [false, true] {
            let mut looked = 0;
            for end in [3.3, 3.5, 3.53, 3.6, 4.0] {
                for middle in [4.3, 4.5, 4.7] {
                    looked += assert_leads_out_of(end, middle, areas, cell, radius);
                }
            }
            assert!(looked > 0, "{:?}", (cell, radius, areas));
        }
    }
}

/// Checks that somebody inside a wall has a route to and from both sides of it
/// wherever their cell is open, and says at how many places it is.
fn assert_leads_out_of(end: f32, middle: f32, areas: bool, cell: f64, radius: f32) -> usize {
    let wall = Leaf {
        middle: [(0.7 + end) * 0.5, 1.0, middle],
        half: [(end - 0.7) * 0.5, 1.0, 0.2],
        turn: 0.0,
    };
    let (bridge, session) = floor_with(&[wall], areas, cell, body(radius));
    let grid = bridge.sessions[&session.value].grid(GRID).unwrap();
    let mut looked = 0;
    for [back, off] in [
        [0.1, -0.15],
        [0.1, 0.0],
        [0.05, 0.15],
        [0.03, 0.0],
        [0.01, 0.0],
    ] {
        let place = Vec3::new(end - back, 0.0, middle + off);
        let own = grid.world_cell(place);
        if !grid.projection.is_walkable(own) || !grid.traversal().is_allowed(own) {
            continue;
        }
        looked += 1;
        for z in [1.5, 7.5] {
            let away = Vec3::new(2.0, 0.0, z);
            for ends in [[place, away], [away, place]] {
                let (outcome, path) = route(&bridge, session, ends);
                let case = (areas, cell, radius, ends, &path);
                assert_eq!(outcome, NativeNavigationPathOutcome::Reached, "{case:?}");
            }
        }
    }
    looked
}

#[test]
fn a_slope_parts_no_place_from_its_cell() {
    // 40 degrees up along x and along z, under a body that steps and one that
    // does not. The snap is as wide as a cell rises.
    let rise = 40f64.to_radians().tan();
    for along in [[1.0, 0.0], [0.0, 1.0]] {
        let height = |x: f64, z: f64| (x * along[0] + z * along[1]) * rise * 0.9;
        let corners = [[-1.0, -1.0], [7.0, -1.0], [7.0, 10.0], [-1.0, 10.0]];
        let corners = corners.map(|[x, z]| [x, height(x, z), z]).to_vec();
        let id = StaticMeshAssetId(1);
        let mut scene = VoxelCollisionScene::from_solid_voxels(VOXEL, 16, []).unwrap();
        let ramp = StaticMeshColliderAsset::new(id, corners, vec![[0, 2, 1], [0, 3, 2]]).unwrap();
        let instance = StaticMeshColliderInstance {
            id: StaticMeshInstanceId(1),
            asset: id,
            transform: StaticMeshTransform::IDENTITY,
        };
        scene
            .replace_static_mesh_colliders(vec![ramp], vec![instance])
            .unwrap();
        let scene = Arc::new(scene);
        for character in with_and_without_steps(0.2) {
            let step = character.surface.maximum_step_height;
            let (bridge, session) = laid_for(scene.clone(), 0.5, character);
            let state = &bridge.sessions[&session.value];
            let grid = state.grid(GRID).unwrap();
            let mut looked = 0;
            for (x, z) in (0..40).flat_map(|x| (0..40).map(move |z| (x, z))) {
                let [x, z] = [x, z].map(|at| 0.1 + f64::from(at) * 0.05);
                let at = Vec3::new(x as f32, height(x, z) as f32, z as f32);
                let own = grid.world_cell(at);
                if grid.projection.is_walkable(own) {
                    looked += 1;
                    let end = navigation_ends::route_end(state, grid, GRID, grid.traversal(), at);
                    assert_eq!(end, own, "{at:?} {step}");
                }
            }
            assert!(looked > 100, "{looked} places");
        }
    }
}

/// Two boxes, one turned by an eighth: a barrel.
fn barrel([x, z]: [f32; 2], radius: f32, height: f32) -> [Leaf; 2] {
    [0.0, std::f32::consts::FRAC_PI_4].map(|turn| Leaf {
        middle: [x, height * 0.5, z],
        half: [radius, height * 0.5, radius],
        turn,
    })
}

#[test]
fn nobody_is_stood_on_the_rim_of_what_is_higher_than_a_step() {
    // The default step is 0.4 m. By either barrel the body's round foot could rest
    // on the edge while its middle is over the floor.
    let is_on_the_rim = |y: i64, height: f32| 5 < y && y < (height * 1000.0) as i64 - 5;
    let places = [3.0f32, 3.05, 3.1, 3.15, 3.2].map(|x| [x, 2.0]);
    let mut stood_on = 0;
    for place in places {
        let low = barrel(place, 0.2, 0.38);
        let (mut bridge, session) = laid(rooms(8..16, &[]), 0.25, 0.3);
        set(&mut bridge, session, &[low[0].area(1), low[1].area(2)], &[]);
        let (cells, steps) = open(&bridge, session);
        for (cell, _) in (cells.iter()).filter(|(_, [_, y, _])| is_on_the_rim(*y, 0.38)) {
            let up = |(from, to): &(VoxelCoord, VoxelCoord)| to == cell && cells[from][1] <= 5;
            assert!(steps.iter().any(up), "no way up to {cell:?}");
            stood_on += 1;
        }
        let high = assert_as_solid(8..16, &barrel(place, 0.2, 0.48), 0.25, 0.3);
        assert!(high.0.values().all(|[_, y, _]| !is_on_the_rim(*y, 0.48)));
    }
    assert!(stood_on > 0, "a low one is still stepped onto");
}
