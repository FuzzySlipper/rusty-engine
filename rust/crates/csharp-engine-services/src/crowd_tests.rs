use super::*;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;
use std::ptr::null_mut;

/// A floor of 24 by 12 m with a wall across that has one door, and a crowd.
struct Place {
    services: EngineServiceSet,
    session: NativeSpatialSessionHandle,
    crowd: NativeCrowdHandle,
    step: u64,
}

fn at(x: f32, z: f32) -> NativeVec3 {
    NativeVec3 { x, y: 0.0, z }
}

fn binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

macro_rules! ask {
    ($api:expr, $call:ident, $($given:expr),*) => {
        assert_eq!(unsafe { ($api.$call)($api.context, $($given,)* null_mut()) }, ABI_OK)
    };
}

fn body(id: u64, x: f32, z: f32) -> NativeCrowdBody {
    NativeCrowdBody {
        id,
        position: at(x, z),
        radius: 0.3,
        height: 1.8,
        speed: 1.4,
        weight: 1.0,
        room: 0.2,
        ..NativeCrowdBody::default()
    }
}

fn go(id: u64, x: f32, z: f32) -> NativeCrowdGoal {
    NativeCrowdGoal {
        id,
        aim: NativeCrowdAim::Go,
        point: at(x, z),
        distance: 0.3,
        ..NativeCrowdGoal::default()
    }
}

/// Columns of the wall and of its door, in cells of half a metre.
const WALL: i64 = 24;
const DOOR: std::ops::Range<i64> = 10..13;

impl Place {
    fn new() -> Self {
        Self::stepped_by(NativeCrowdStepping::Updates)
    }

    fn stepped_by(stepping: NativeCrowdStepping) -> Self {
        let services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        let mut place = Self {
            services,
            session: NativeSpatialSessionHandle::default(),
            crowd: NativeCrowdHandle::default(),
            step: 0,
        };
        place.call(|place, api| {
            let config = NativeSpatialSessionConfig {
                collision_voxel_size: 0.5,
                collision_chunk_size: 16,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            };
            ask!(api.spatial, create_session, config, &mut place.session);
            let cells: Vec<_> = (0..48i64)
                .flat_map(|x| (0..24i64).map(move |z| (x, z)))
                .filter(|(x, z)| *x != WALL || DOOR.contains(z))
                .map(|(x, z)| NativePlanarNavCell { x, y: 0, z })
                .collect();
            let request = NativeNavigationReplaceRequest {
                session: place.session,
                config: NativePlanarNavConfig {
                    grid_id: 1,
                    cell_size: 0.5,
                    chunk_size: 16,
                    max_step_cells: 1,
                    steps: NativeNavigationSteps::Straight,
                },
                cells: cells.as_ptr(),
                cells_len: cells.len(),
                edges: std::ptr::null(),
                edges_len: 0,
            };
            let mut receipt = NativeNavigationReplaceReceipt::default();
            ask!(api.spatial, replace_navigation, &request, &mut receipt);
            let request = NativeCrowdCreateRequest {
                session: place.session,
                stepping,
            };
            ask!(api.crowd, create, &request, &mut place.crowd);
        });
        place
    }

    fn call<R>(&mut self, calls: impl FnOnce(&mut Self, &NativeEngineApi) -> R) -> R {
        self.services.begin_call(binding());
        let api = self.services.api();
        let result = calls(self, &api);
        self.services.finish_call().expect("a call");
        result
    }

    fn set(&mut self, bodies: &[NativeCrowdBody], goals: &[NativeCrowdGoal]) {
        self.call(|place, api| {
            let request = NativeCrowdBodiesRequest {
                crowd: place.crowd,
                bodies: bodies.as_ptr(),
                bodies_len: bodies.len(),
                removed: std::ptr::null(),
                removed_len: 0,
            };
            ask!(api.crowd, set_bodies, &request);
            let request = NativeCrowdGoalsRequest {
                crowd: place.crowd,
                goals: goals.as_ptr(),
                goals_len: goals.len(),
            };
            ask!(api.crowd, set_goals, &request);
        });
    }

    fn remove(&mut self, removed: &[u64]) {
        self.call(|place, api| {
            let request = NativeCrowdBodiesRequest {
                crowd: place.crowd,
                bodies: std::ptr::null(),
                bodies_len: 0,
                removed: removed.as_ptr(),
                removed_len: removed.len(),
            };
            ask!(api.crowd, set_bodies, &request);
        });
    }

    fn put(&mut self, id: u64, [x, z]: [f32; 2]) {
        let to = NativeCrowdPlace {
            id,
            position: at(x, z),
            velocity: NativeVec3::default(),
            yaw_radians: 0.0,
        };
        self.call(|place, api| {
            let request = NativeCrowdPlacesRequest {
                crowd: place.crowd,
                places: &to,
                places_len: 1,
            };
            ask!(api.crowd, place, &request);
        });
    }

    fn run(&mut self, seconds: f32) -> Vec<NativeCrowdWalker> {
        for _ in 0..(seconds * 60.0) as u32 {
            self.step += 1;
            let facts = crate::ocean::tests::update(self.step, 1);
            self.services.begin_update_call(binding(), facts);
            self.services.finish_call().expect("a call");
        }
        self.read()
    }

    /// Steps by the product, so many in one call.
    fn steps(&mut self, count: u32) -> Vec<NativeCrowdWalker> {
        self.call(|place, api| {
            for _ in 0..count {
                let request = NativeCrowdStepRequest {
                    crowd: place.crowd,
                    seconds: 1.0 / 60.0,
                };
                ask!(api.crowd, step, &request);
            }
        });
        self.read()
    }

    fn read(&mut self) -> Vec<NativeCrowdWalker> {
        self.call(|place, api| {
            let mut result = NativeCrowdWalkersResult {
                walkers: std::ptr::null(),
                walkers_len: 0,
            };
            ask!(api.crowd, read_walkers, place.crowd, &mut result);
            unsafe { borrowed_slice(result.walkers, result.walkers_len, "walkers") }
                .unwrap()
                .to_vec()
        })
    }

    /// Measures from so many units further on.
    fn move_origin(&mut self, [x, y, z]: [i64; 3]) {
        self.call(|place, api| {
            let request = NativeWorldOriginPrepareRequest {
                session: place.session,
                target_cell_x: x,
                target_cell_y: y,
                target_cell_z: z,
                entities: std::ptr::null(),
                entities_len: 0,
                exclude_outside_envelope: false,
            };
            let mut prepared = NativeWorldOriginPreparedHandle::default();
            ask!(api.world_origin, prepare, &request, &mut prepared);
            let request = NativeWorldOriginCommitRequest { prepared };
            let mut receipt = NativeWorldOriginCommitReceipt::default();
            ask!(api.world_origin, commit, request, &mut receipt);
        });
    }

    fn shut(&mut self, shut: bool) {
        self.call(|place, api| {
            let cells: Vec<_> = DOOR
                .map(|z| NativeNavigationTraversalCell {
                    cell: NativePlanarNavCell { x: WALL, y: 0, z },
                    allowed: !shut,
                    traversal_cost: 1,
                })
                .collect();
            let request = NativeNavigationTraversalReplaceRequest {
                session: place.session,
                grid_id: 1,
                cells: cells.as_ptr(),
                cells_len: cells.len(),
            };
            let mut receipt = NativeNavigationTraversalReplaceReceipt::default();
            ask!(
                api.spatial,
                replace_navigation_traversal,
                &request,
                &mut receipt
            );
        });
    }
}

#[test]
fn a_crowd_walks_the_published_grid_through_its_door() {
    let mut place = Place::new();
    let bodies: Vec<_> = (0..12u64)
        .map(|id| body(id + 1, 4.0 + (id % 4) as f32, 3.0 + (id / 4) as f32))
        .collect();
    let goals: Vec<_> = (0..12u64)
        .map(|id| go(id + 1, 18.0 + (id % 4) as f32, 3.0 + (id / 4) as f32 * 2.0))
        .collect();
    place.set(&bodies, &goals);
    let there = place.run(25.0);
    assert_eq!(there.len(), 12);
    for walker in there {
        assert_eq!(walker.state, NativeCrowdState::Stands, "{walker:?}");
        assert!(walker.position.x > 17.0, "{walker:?}");
    }
    let mut readout = NativeCrowdReadout::default();
    place.call(|place, api| ask!(api.crowd, read, place.crowd, &mut readout));
    assert_eq!((readout.bodies, readout.walking), (12, 0));
}

#[test]
fn a_crowd_does_the_same_where_there_is_no_thread_to_step_it() {
    let walk = |threads: bool| {
        let mut place = Place::new();
        for crowd in place.services.crowd.crowds.values_mut() {
            crowd.worker = Worker::new(threads).unwrap();
        }
        let bodies: Vec<_> = (0..12u64)
            .map(|id| body(id + 1, 4.0 + (id % 4) as f32, 3.0 + (id / 4) as f32))
            .collect();
        let goals: Vec<_> = (0..12u64).map(|id| go(id + 1, 20.0, 5.0)).collect();
        place.set(&bodies, &goals);
        let first = place.run(2.0);
        place.shut(true);
        let second = place.run(4.0);
        let mut readout = NativeCrowdReadout::default();
        place.call(|place, api| ask!(api.crowd, read, place.crowd, &mut readout));
        if !threads {
            assert!(readout.step_microseconds > 0);
            assert!(readout.waited_microseconds >= readout.step_microseconds);
        }
        format!("{first:?} {second:?}")
    };
    assert_eq!(walk(true), walk(false));
}

#[test]
fn the_products_own_steps_come_out_the_same_however_many_a_call_makes() {
    let walk = |in_a_call: u32, updates: bool| {
        let mut place = Place::stepped_by(NativeCrowdStepping::Product);
        let bodies: Vec<_> = (0..12u64)
            .map(|id| body(id + 1, 4.0 + (id % 4) as f32, 3.0 + (id / 4) as f32))
            .collect();
        let goals: Vec<_> = (0..12u64).map(|id| go(id + 1, 20.0, 5.0)).collect();
        place.set(&bodies, &goals);
        let mut walked = String::new();
        for part in 0..4 {
            place.shut(part == 1);
            for _ in 0..120 / in_a_call {
                if updates {
                    // The time of an update is not a crowd's that is stepped.
                    place.run(0.05);
                }
                place.steps(in_a_call);
            }
            walked += &format!("{:?}", place.read());
        }
        let first = place.read()[0].position;
        assert!(first.x > 6.0, "{first:?}");
        walked
    };
    let one = walk(1, false);
    assert_eq!(one, walk(4, false));
    assert_eq!(one, walk(3, true));
}

#[test]
fn only_a_crowd_made_for_it_is_stepped_by_the_product_and_only_forward() {
    for (stepping, seconds, is_ok) in [
        (NativeCrowdStepping::Updates, 0.1, false),
        (NativeCrowdStepping::Product, 0.1, true),
        (NativeCrowdStepping::Product, 0.0, false),
        (NativeCrowdStepping::Product, f32::NAN, false),
    ] {
        let mut place = Place::stepped_by(stepping);
        place.call(|place, api| {
            let request = NativeCrowdStepRequest {
                crowd: place.crowd,
                seconds,
            };
            let step = api.crowd.step;
            let status = unsafe { step(api.crowd.context, &request, null_mut()) };
            assert_eq!(status == ABI_OK, is_ok, "{stepping:?} {seconds}");
        });
    }
}

#[test]
fn a_goal_says_whom_it_is_for_and_whether_one_comes_at_full_speed() {
    let player = NativeCrowdBody {
        mover: NativeCrowdMover::Product,
        ..body(2, 10.0, 3.0)
    };
    let wolf = NativeCrowdBody {
        speed: 3.0,
        acceleration: 30.0,
        ..body(1, 2.0, 3.0)
    };
    // The slowest it is over the last two metres, and how far off it ends.
    let comes = |whom: u64, at_full_speed: bool| {
        let mut place = Place::stepped_by(NativeCrowdStepping::Product);
        let goal = NativeCrowdGoal {
            whom,
            at_full_speed,
            ..go(1, 7.9, 3.0)
        };
        place.set(&[wolf, player], &[goal]);
        let mut slowest = f32::INFINITY;
        for _ in 0..60 * 8 {
            let one = place.steps(1)[0];
            if one.state == NativeCrowdState::Walks && one.position.x > 5.9 {
                slowest = slowest.min(one.velocity.x);
            }
        }
        let end = place.read()[0].position;
        (slowest, (end.x - 7.9).hypot(end.z - 3.0))
    };
    let (attacks, off) = comes(2, true);
    assert!(attacks > 2.95 && off <= 0.3, "{attacks} {off}");
    // As people do it slows down before the point, whomever it goes for.
    for whom in [0, 2] {
        let (walks, _) = comes(whom, false);
        assert!(walks < 1.5, "{whom}: {walks}");
    }
    // For nobody, or one who is not there, it heeds the player.
    let (heeds, _) = comes(0, true);
    assert!(heeds < attacks - 0.1, "{heeds} {attacks}");
    assert_eq!(comes(0, true), comes(77, true));
}

#[test]
fn a_shut_door_stops_them_and_opens_again() {
    let mut place = Place::new();
    place.shut(true);
    place.set(&[body(1, 4.0, 5.0)], &[go(1, 20.0, 5.0)]);
    let there = place.run(3.0)[0];
    assert_eq!(there.state, NativeCrowdState::NoWay);
    assert!(there.position.x < 5.0, "{there:?}");
    place.shut(false);
    let there = place.run(15.0)[0];
    assert_eq!(there.state, NativeCrowdState::Stands, "{there:?}");
    assert!(there.position.x > 19.0, "{there:?}");
}

#[test]
fn a_shut_area_stays_shut_as_the_world_origin_moves() {
    let mut place = Place::new();
    place.call(|place, api| {
        // A leaf of half a centimetre, flush with the far side of the wall.
        let (x, z) = ((WALL + 1) as f32 * 0.5, [DOOR.start, DOOR.end]);
        let door = NativeNavigationArea {
            id: 1,
            min: at(x - 0.005, z[0] as f32 * 0.5),
            max: NativeVec3 {
                y: 2.0,
                ..at(x, z[1] as f32 * 0.5)
            },
            ..Default::default()
        };
        let request = NativeNavigationAreasRequest {
            session: place.session,
            areas: &door,
            areas_len: 1,
            removed: std::ptr::null(),
            removed_len: 0,
            grid_id: 1,
        };
        ask!(api.spatial, set_navigation_areas, &request);
    });
    place.set(&[body(1, 4.0, 5.0)], &[go(1, 20.0, 5.0)]);
    assert_eq!(place.run(1.0)[0].state, NativeCrowdState::NoWay);
    place.move_origin([30, 0, -7]);
    // What is dangerous there is looked at, and with it all is priced anew.
    place.call(|place, api| {
        let request = NativeCrowdDangersRequest {
            crowd: place.crowd,
            places: std::ptr::null(),
            places_len: 0,
            fires: std::ptr::null(),
            fires_len: 0,
            smoke_metres: 1.0,
            glare_metres: 1.0,
            water_metres: 1.0,
            wades_metres: 0.0,
        };
        ask!(api.crowd, set_dangers, &request);
    });
    let there = place.run(6.0)[0];
    assert_eq!(there.state, NativeCrowdState::NoWay, "{there:?}");
    assert!(there.position.x < 5.0 - 30.0, "{there:?}");
}

#[test]
fn one_the_product_moves_is_gone_round_and_a_steered_one_only_wants() {
    let mut place = Place::new();
    let player = NativeCrowdBody {
        mover: NativeCrowdMover::Product,
        ..body(9, 6.0, 5.0)
    };
    let steered = NativeCrowdBody {
        mover: NativeCrowdMover::Steered,
        ..body(5, 3.0, 9.0)
    };
    place.set(
        &[body(1, 2.0, 5.0), player, steered],
        &[go(1, 10.0, 5.0), go(5, 10.0, 9.0)],
    );
    let mut nearest = f32::INFINITY;
    for _ in 0..60 {
        let all = place.run(0.1);
        nearest = nearest.min((all[0].position.x - 6.0).hypot(all[0].position.z - 5.0));
        assert_eq!((all[2].position.x, all[2].position.z), (6.0, 5.0));
        assert_eq!((all[1].position.x, all[1].position.z), (3.0, 9.0));
        assert!(all[1].velocity.x > 1.0, "{:?}", all[1]);
    }
    assert!(nearest > 0.55, "{nearest}");
    assert!(place.read()[0].position.x > 9.0);
}

#[test]
fn everybody_walks_on_when_the_world_origin_moves() {
    let mut place = Place::new();
    place.set(&[body(1, 4.0, 5.0), body(2, 4.0, 7.0)], &[go(1, 20.0, 5.0)]);
    place.run(4.0);
    let before = place.read();
    place.move_origin([100, 3, -40]);
    let after = place.read();
    for (before, after) in before.iter().zip(&after) {
        let moved = [
            after.position.x - before.position.x,
            after.position.y - before.position.y,
            after.position.z - before.position.z,
        ];
        assert_eq!(moved, [-100.0, -3.0, 40.0]);
    }
    let there = place.run(12.0)[0];
    assert_eq!(there.state, NativeCrowdState::Stands, "{there:?}");
    assert!((there.position.x + 80.0).abs() < 0.5, "{there:?}");
    // A grid that changes afterwards lies there too.
    place.shut(true);
    place.shut(false);
    let mut goal = go(2, -80.0, 47.0);
    goal.point.y = -3.0;
    place.call(|place, api| {
        let request = NativeCrowdGoalsRequest {
            crowd: place.crowd,
            goals: &goal,
            goals_len: 1,
        };
        ask!(api.crowd, set_goals, &request);
    });
    let there = place.run(16.0)[1];
    assert!((there.position.x + 80.0).abs() < 0.8, "{there:?}");
}

type Face = [[f32; 3]; 4];

/// A place with grid 2 over faces, up to so many metres along x and z. Gives
/// the gravity of the grid's character too.
fn laid(
    faces: &[Face],
    size: [f32; 2],
    set: impl FnOnce(&mut NativeCollisionNavigationConfig),
) -> (Place, f32) {
    laid_from(faces, [0.0; 2], size, set)
}

/// The same with the grid from one corner to another.
fn laid_from(
    faces: &[Face],
    low: [f32; 2],
    [wide, deep]: [f32; 2],
    set: impl FnOnce(&mut NativeCollisionNavigationConfig),
) -> (Place, f32) {
    let top = faces.iter().flatten().map(|corner| corner[1]);
    let top = top.fold(2.5, f32::max) + 2.5;
    laid_in(
        Place::new(),
        faces,
        [low[0], 0.0, low[1]],
        [wide, top, deep],
        set,
    )
}

/// Loads `faces` and a collision navigation grid into `place`.
fn laid_in(
    mut place: Place,
    faces: &[Face],
    low: [f32; 3],
    high: [f32; 3],
    set: impl FnOnce(&mut NativeCollisionNavigationConfig),
) -> (Place, f32) {
    let mut config = std::mem::MaybeUninit::<NativeCollisionNavigationConfig>::uninit();
    place.call(|place, api| {
        let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
        let mut face = |corners: [[f32; 3]; 4]| {
            let first = vertices.len() as u32;
            vertices.extend(corners.map(|[x, y, z]| NativeVec3 { x, y, z }));
            triangles.extend([[0, 1, 2], [0, 2, 3]].map(|[a, b, c]| NativeTriangle {
                a: first + a,
                b: first + b,
                c: first + c,
            }));
        };
        faces.iter().copied().for_each(&mut face);
        let asset = NativeStaticMeshAsset {
            id: 1,
            mesh_resource: unsafe { std::mem::zeroed() },
            first_vertex: 0,
            vertex_count: vertices.len() as u32,
            first_triangle: 0,
            triangle_count: triangles.len() as u32,
        };
        let one = NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        };
        let instance = NativeStaticMeshInstance {
            id: 1,
            asset: 1,
            transform: NativeTransform {
                translation: NativeVec3::default(),
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: one,
            },
        };
        let request = NativeCollisionReplaceRequest {
            session: place.session,
            assets: &asset,
            assets_len: 1,
            vertices: vertices.as_ptr(),
            vertices_len: vertices.len(),
            triangles: triangles.as_ptr(),
            triangles_len: triangles.len(),
            instances: &instance,
            instances_len: 1,
        };
        let mut receipt = NativeCollisionReplaceReceipt::default();
        ask!(api.spatial, replace_collision, &request, &mut receipt);
        let context = api.spatial.context;
        let default = api.spatial.default_collision_navigation_config;
        assert_eq!(unsafe { default(context, config.as_mut_ptr()) }, ABI_OK);
    });
    let mut config = unsafe { config.assume_init() };
    config.grid_id = 2;
    set(&mut config);
    place.call(|place, api| {
        let request = NativeCollisionNavigationReplaceRequest {
            session: place.session,
            world_min: NativeVec3 {
                x: low[0],
                y: low[1],
                z: low[2],
            },
            world_max: NativeVec3 {
                x: high[0],
                y: high[1],
                z: high[2],
            },
            config,
            deferred: false,
        };
        let mut receipt = NativeCollisionNavigationReplaceReceipt::default();
        ask!(
            api.spatial,
            replace_collision_navigation,
            &request,
            &mut receipt
        );
    });
    (place, config.character.vertical.gravity)
}

/// A place with grid 2: floor `before` metres high to x = 6, then `after`,
/// and no stairs.
fn ledge(before: f32, after: f32) -> (Place, f32) {
    let floor =
        |y: f32, from: f32, to: f32| [[from, y, 0.0], [from, y, 6.0], [to, y, 6.0], [to, y, 0.0]];
    let faces = [
        floor(before, 0.0, 6.0),
        floor(after, 6.0, 12.0),
        [
            [6.0, after, 0.0],
            [6.0, before, 0.0],
            [6.0, before, 6.0],
            [6.0, after, 6.0],
        ],
    ];
    laid(&faces, [12.0, 6.0], |config| {
        config.cell_size = 0.25;
        config.maximum_drop = 1.6;
        config.vertical_search_cells = 7;
        config.diagonal_neighbors = true;
        config.jump_ledges = true;
    })
}

/// How wide the walkers of [`walled`] are, half of it.
const SLIM: f32 = 0.2;
/// Half of its walls.
const THIN: f32 = 0.05;

/// A box as faces that look outward.
fn block(low: [f32; 3], high: [f32; 3]) -> [Face; 6] {
    let corner = |bits: usize| {
        [0, 1, 2].map(|axis| {
            if bits >> axis & 1 == 1 {
                high[axis]
            } else {
                low[axis]
            }
        })
    };
    [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ]
    .map(|side| side.map(corner))
}

/// A place with grid 2 in cells of a metre: a floor and walls 10 cm thick
/// across it, each with a doorway from x = 4 to 5.4.
fn walled(walls: &[f32], size: [f32; 2]) -> Place {
    walled_in(1.0, walls, size)
}

fn walled_in(cell: f64, walls: &[f32], [wide, deep]: [f32; 2]) -> Place {
    let mut faces = block([0.0, -0.5, 0.0], [wide, 0.0, deep]).to_vec();
    for z in walls {
        for [low, high] in [[0.0, 4.0], [5.4, wide]] {
            faces.extend(block([low, 0.0, z - THIN], [high, 2.5, z + THIN]));
        }
    }
    let (place, _) = laid(&faces, [wide, deep], |config| {
        config.cell_size = cell;
        config.character.shape.radius = SLIM;
    });
    place
}

fn slim(id: u64, [x, z]: [f32; 2]) -> NativeCrowdBody {
    NativeCrowdBody {
        grid_id: 2,
        radius: SLIM,
        ..body(id, x, z)
    }
}

/// Runs `case` with a wall at each place along a cell and a side of it: the
/// place, the wall's z, the side, and a point close by the wall there.
fn beside_a_wall(mut case: impl FnMut(&mut Place, f32, f32, [f32; 2])) {
    for step in 0..10 {
        let wall = 4.0 + step as f32 * 0.1;
        for side in [-1.0, 1.0] {
            let mut place = walled(&[wall], [7.0, 9.0]);
            let near = [0.8, wall + side * (THIN + SLIM + 0.02)];
            case(&mut place, wall, side, near);
        }
    }
}

#[test]
fn a_body_put_beside_a_thin_wall_stays_on_its_side() {
    beside_a_wall(|place, wall, side, near| {
        let standing = |walker: NativeCrowdWalker| {
            let clear = (walker.position.z - wall) * side - THIN;
            assert!(clear > SLIM * 0.5, "{wall} {side} {walker:?}");
            assert_eq!(walker.state, NativeCrowdState::Stands, "{wall} {side}");
        };
        place.set(&[slim(1, near)], &[]);
        standing(place.run(1.0)[0]);
        // Two metres on, and not round by the door.
        place.set(&[], &[go(1, near[0], near[1] + side * 2.0)]);
        let there = place.run(3.0)[0];
        standing(there);
        let away = (there.position.z - near[1]) * side;
        assert!(away > 1.4, "{wall} {side} {there:?}");
        // The same for one that comes there later, through the air.
        place.remove(&[1]);
        place.set(&[slim(2, [5.0, wall + side * 2.5])], &[]);
        place.run(0.2);
        place.put(2, near);
        place.run(1.0).into_iter().for_each(standing);
        // And when everything is measured from elsewhere before it is found.
        place.remove(&[2]);
        place.set(&[slim(3, near)], &[]);
        place.move_origin([0, 0, 3]);
        for walker in place.run(1.0) {
            let z = walker.position.z + 3.0;
            let clear = (z - wall) * side - THIN;
            assert!(clear > SLIM * 0.5, "{wall} {side} {walker:?}");
        }
    });
}

#[test]
fn a_goal_behind_a_thin_wall_is_reached_round_by_the_door() {
    beside_a_wall(|place, wall, side, near| {
        let from = [0.8, wall - side * (THIN + SLIM + 0.02)];
        let points = [NativeVec3 {
            x: near[0],
            y: 0.0,
            z: near[1],
        }];
        place.call(|place, api| {
            let request = NativeCrowdPointsRequest {
                crowd: place.crowd,
                id: 7,
                points: points.as_ptr(),
                points_len: 1,
            };
            ask!(api.crowd, set_points, &request);
        });
        let nearest = NativeCrowdGoal {
            aim: NativeCrowdAim::Nearest,
            whom: 7,
            ..go(2, 0.0, 0.0)
        };
        let goal = go(1, near[0], near[1]);
        // One it is near enough to from the start, but for the wall.
        let close = NativeCrowdGoal {
            distance: 1.0,
            ..goal
        };
        for goal in [goal, close, nearest] {
            place.remove(&[1, 2]);
            place.set(&[slim(goal.id, from)], &[goal]);
            let walker = place.run(20.0)[0];
            let case = (wall, side, walker);
            assert_eq!(walker.state, NativeCrowdState::Stands, "{case:?}");
            assert!((walker.position.z - wall) * side > 0.0, "{case:?}");
            let away = (walker.position.x - near[0]).hypot(walker.position.z - near[1]);
            assert!(away < 1.6, "{away} {case:?}");
        }
    });
}

#[test]
fn a_body_put_across_a_wall_in_its_own_cell_changes_sides() {
    // The wall runs through a cell of 2 m, whose middle is beyond it.
    let mut place = walled_in(2.0, &[4.4], [10.0, 10.0]);
    for mover in [NativeCrowdMover::Crowd, NativeCrowdMover::Product] {
        let body = NativeCrowdBody {
            mover,
            ..slim(1, [1.0, 5.0])
        };
        place.remove(&[1]);
        place.set(&[body, slim(2, [1.0, 7.0])], &[]);
        place.run(1.0);
        place.put(1, [1.0, 4.1]);
        place.run(1.0);
        // Who comes to it comes round by the door.
        let whom = NativeCrowdGoal {
            aim: NativeCrowdAim::Go,
            ..go(2, 1.0, 3.2)
        };
        place.set(&[], &[whom]);
        let there = place.run(0.5);
        assert!(there[0].position.z < 4.35, "{:?}", there[0]);
    }
    // Moved on by its product with small steps, it is not lost there.
    for step in 0..60 {
        place.put(1, [1.0 + step as f32 * 0.04, 4.1]);
        let there = place.run(1.0 / 60.0)[0];
        assert_ne!(there.state, NativeCrowdState::NoWay, "{there:?}");
    }
}

#[test]
fn nobody_arrives_through_a_wall_however_near() {
    // The wall is in the middle of its cells, of which the larger are open on
    // one side of it and the smaller closed.
    for (cell, wall, from, to, within) in [
        (1.0, 4.5, [0.8, 3.5], [0.8, 5.5], 2.1),
        (1.0, 4.5, [1.5, 5.4], [1.5, 3.6], 1.9),
        (1.0, 4.5, [0.8, 3.5], [0.8, 4.8], 1.4),
        (0.5, 4.25, [0.8, 3.5], [0.8, 5.0], 1.6),
        (0.5, 4.25, [0.8, 3.5], [0.8, 4.4], 1.0),
        (0.5, 4.25, [0.8, 5.0], [0.8, 4.1], 1.0),
    ] {
        let mut place = walled_in(cell, &[wall], [7.0, 9.0]);
        let goal = NativeCrowdGoal {
            distance: within,
            ..go(1, to[0], to[1])
        };
        place.set(&[slim(1, from)], &[goal]);
        let there = place.run(0.5)[0];
        assert_eq!(there.state, NativeCrowdState::Walks, "{to:?} {there:?}");
        let there = place.run(20.0)[0];
        assert_eq!(there.state, NativeCrowdState::Stands, "{to:?} {there:?}");
        let side = (there.position.z - wall) * (to[1] - wall);
        assert!(side > 0.0, "{to:?} {there:?}");
    }
}

#[test]
fn who_stands_at_a_point_across_the_wall_is_no_queue_at_ones_own() {
    for (first, second, goes_round) in [(3.9, 4.3, true), (3.9, 3.9, false), (3.9, 3.7, false)] {
        let mut place = walled(&[4.1], [7.0, 9.0]);
        place.set(&[slim(1, [1.5, 3.65])], &[go(1, 1.5, first)]);
        place.run(1.0);
        place.set(&[slim(2, [1.5, 3.2])], &[go(2, 1.5, second)]);
        let there = place.run(0.5)[1];
        let state = if goes_round {
            NativeCrowdState::Walks
        } else {
            NativeCrowdState::Stands
        };
        assert_eq!(there.state, state, "{second} {there:?}");
        let there = place.run(20.0)[1];
        assert_eq!(there.state, NativeCrowdState::Stands, "{second} {there:?}");
        let beyond = there.position.z > 4.1;
        assert_eq!(beyond, goes_round, "{second} {there:?}");
    }
}

/// Presses somebody from `from` against a wall at `to` between two others, by
/// one that does not give way. The least `clear` says any of the three has.
fn pressed(
    place: &mut Place,
    [from, to]: [[f32; 2]; 2],
    clear: impl Fn([f32; 2]) -> f32,
) -> (f32, NativeCrowdWalker) {
    let way = [to[0] - from[0], to[1] - from[1]];
    let far = way[0].hypot(way[1]);
    let way = way.map(|along| along / far);
    let aside = |by: f32| [from[0] - way[1] * by, from[1] + way[0] * by];
    let back = |by: f32| [from[0] - way[0] * by, from[1] - way[1] * by];
    let presses = NativeCrowdBody {
        mover: NativeCrowdMover::Product,
        ..slim(9, back(0.5))
    };
    let three = [0.0, 0.4, -0.4].map(aside);
    place.remove(&[1, 2, 3, 9]);
    place.set(
        &[
            slim(1, three[0]),
            slim(2, three[1]),
            slim(3, three[2]),
            presses,
        ],
        &[],
    );
    place.run(0.2);
    let (mut least, mut whose) = (f32::INFINITY, None);
    for step in 0..90 {
        place.put(9, back(0.5 - (step as f32 / 60.0).min(1.0) * 0.45));
        for walker in place.run(1.0 / 60.0).into_iter().take(3) {
            let clear = clear([walker.position.x, walker.position.z]);
            if clear < least {
                (least, whose) = (clear, Some(walker));
            }
        }
    }
    (least, whose.unwrap())
}

/// What one has of its radius who has turned sideways, and a little for how
/// exactly the walls are known.
const SIDEWAYS: f32 = SLIM * 0.6 - 0.01;

#[test]
fn who_is_pressed_against_a_thin_wall_stays_out_of_it() {
    for cell in [1.0, 0.5, 0.25] {
        for step in 0..10 {
            let wall = 4.0 + step as f32 * 0.1;
            let mut place = walled_in(cell, &[wall], [7.0, 9.0]);
            for side in [-1.0, 1.0] {
                let near = wall + side * (THIN + SLIM + 0.05);
                let (least, whose) = pressed(&mut place, [[1.8, near], [1.8, wall]], |[_, z]| {
                    (z - wall) * side - THIN
                });
                assert!(least > SIDEWAYS, "{cell} {wall} {side} {least} {whose:?}");
            }
        }
    }
}

#[test]
fn who_is_pressed_against_the_end_of_a_wall_stays_out_of_it() {
    // A wall that ends in the open, at every place in a cell.
    for cell in [1.0, 0.5, 0.25] {
        for step in (0..100).step_by(7) {
            let z = 4.02 + (step % 10) as f32 * 0.1;
            let end = 2.0 + (step / 10) as f32 * 0.1 + 0.05;
            let mut faces = block([0.0, -0.5, 0.0], [5.0, 0.0, 9.0]).to_vec();
            faces.extend(block([0.0, 0.0, z - THIN], [end, 2.5, z + THIN]));
            let (mut place, _) = laid(&faces, [5.0, 9.0], |config| {
                config.cell_size = cell;
                config.character.shape.radius = SLIM;
            });
            let off = THIN + SLIM + 0.05;
            let beside = [-0.3, -0.1, -0.04, 0.06].map(|by| end + by);
            let cases = (beside.into_iter())
                .flat_map(|x| [-1.0, 1.0].map(|side| [[x, z + side * off], [x, z]]))
                .chain([[[end + SLIM + 0.05, z], [end, z]]]);
            for case in cases {
                let (least, whose) = pressed(&mut place, case, |[x, at]| {
                    (x - end).max(0.0).hypot(((at - z).abs() - THIN).max(0.0))
                });
                assert!(
                    least > SIDEWAYS,
                    "{cell} {z} {end} {case:?} {least} {whose:?}"
                );
            }
        }
    }
}

#[test]
fn a_stair_or_a_ramp_is_no_wall_for_who_climbs_it() {
    // Up 2.4 m between two walls, by steps of 12 by 40 cm or by a slope.
    const STEPS: usize = 20;
    let (rise, run) = (0.12, 0.4);
    let far = 3.0 + STEPS as f32 * run;
    for (stair, cell) in [
        (true, 1.0),
        (true, 0.5),
        (true, 0.25),
        (false, 1.0),
        (false, 0.5),
    ] {
        let mut faces = block([0.0, -0.5, 0.0], [4.0, 0.0, 15.0]).to_vec();
        let top = STEPS as f32 * rise;
        if stair {
            for step in 0..STEPS {
                let (z, y) = (3.0 + step as f32 * run, (step + 1) as f32 * rise);
                faces.extend(block([1.0, 0.0, z], [3.0, y, far]));
            }
        } else {
            let corner = |x, y, z| [x, y, z];
            faces.push([
                corner(1.0, 0.0, 3.0),
                corner(1.0, top, far),
                corner(3.0, top, far),
                corner(3.0, 0.0, 3.0),
            ]);
        }
        faces.extend(block([1.0, 0.0, far], [3.0, top, 15.0]));
        for x in [0.9, 3.0] {
            faces.extend(block([x, 0.0, 3.0], [x + 0.1, 5.0, 15.0]));
        }
        let (mut place, _) = laid(&faces, [4.0, 15.0], |config| {
            config.cell_size = cell;
            config.character.shape.radius = SLIM;
        });
        let bodies: Vec<_> = (0..12)
            .map(|id| {
                slim(
                    id + 1,
                    [1.3 + (id % 4) as f32 * 0.45, 0.6 + (id / 4) as f32 * 0.5],
                )
            })
            .collect();
        let goals: Vec<_> = (0..12)
            .map(|id| {
                let [x, z] = [1.3 + (id % 4) as f32 * 0.45, 12.0 + (id / 4) as f32 * 0.7];
                let mut goal = go(id + 1, x, z);
                goal.point.y = top;
                goal
            })
            .collect();
        place.set(&bodies, &goals);
        let walkers = place.run(25.0);
        let up = |walker: &&NativeCrowdWalker| walker.position.y > top - 0.1;
        let count = walkers.iter().filter(up).count();
        assert_eq!(count, 12, "{stair} {cell} {walkers:#?}");
    }
}

#[test]
fn a_slope_is_walked_however_far_it_rises_from_cell_to_cell() {
    // 8 m of slope between two floors, by rises of up to 49 degrees.
    let (foot, far) = (4.0f32, 12.0f32);
    for (step, cell) in [(0.4, 0.5), (0.4, 1.0), (0.75, 0.8), (0.75, 1.0)] {
        for rise in [0.45f32, 0.8, 1.0, 1.15] {
            let top = (far - foot) * rise;
            let faces = [
                [
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, foot],
                    [6.0, 0.0, foot],
                    [6.0, 0.0, 0.0],
                ],
                [
                    [0.0, 0.0, foot],
                    [0.0, top, far],
                    [6.0, top, far],
                    [6.0, 0.0, foot],
                ],
                [
                    [0.0, top, far],
                    [0.0, top, 16.0],
                    [6.0, top, 16.0],
                    [6.0, top, far],
                ],
            ];
            let (mut place, _) = laid(&faces, [6.0, 16.0], |config| {
                let half = cell / 2.0 * std::f64::consts::SQRT_2 * 50.0f64.to_radians().tan();
                config.cell_size = cell;
                config.character.surface.maximum_step_height = step;
                config.maximum_drop = f64::from(step);
                config.vertical_search_cells = 3;
                (config.snap_above, config.snap_below) = (half, half);
            });
            let bodies = [slim(1, [1.5, 1.5]), {
                let mut above = slim(2, [4.5, 14.5]);
                above.position.y = top;
                above
            }];
            let mut up = go(1, 1.5, 14.5);
            up.point.y = top;
            place.set(&bodies, &[up, go(2, 4.5, 1.5)]);
            let walkers = place.run(20.0);
            let there = [[1.5, top, 14.5], [4.5, 0.0, 1.5]];
            for (walker, [x, y, z]) in walkers.iter().zip(there) {
                let at = walker.position;
                let off = (at.x - x).hypot(at.z - z).max((at.y - y).abs());
                assert!(off < 0.3, "step {step} cell {cell} rise {rise}: {walker:?}");
            }
        }
    }
}

/// `Speed` is along the ground, as somebody walks (#13074).
#[test]
fn a_slope_is_walked_as_fast_as_the_level() {
    for (cell, degrees) in [
        (0.5, 0.0f32),
        (0.5, 20.0),
        (0.5, 30.0),
        (0.5, 44.0),
        (1.0, 30.0),
    ] {
        let rise = degrees.to_radians().tan();
        let slope = [[
            [0.0, 0.0, 0.0],
            [0.0, 16.0 * rise, 16.0],
            [6.0, 16.0 * rise, 16.0],
            [6.0, 0.0, 0.0],
        ]];
        let (mut place, _) = laid(&slope, [6.0, 16.0], |config| {
            let half = cell / 2.0 * std::f64::consts::SQRT_2 * 50.0f64.to_radians().tan();
            config.cell_size = cell;
            config.vertical_search_cells = 3;
            (config.snap_above, config.snap_below) = (half, half);
        });
        let on = |z: f32| NativeVec3 {
            y: z * rise,
            ..at(1.5, z)
        };
        // Up, down and slantwise.
        for (from, to) in [
            (on(2.0), on(14.0)),
            (on(14.0), on(2.0)),
            (on(2.0), NativeVec3 { x: 4.5, ..on(12.0) }),
        ] {
            place.remove(&[1]);
            let mut lone = slim(1, [from.x, from.z]);
            (lone.position, lone.speed, lone.acceleration) = (from, 1.3, 30.0);
            let mut goal = go(1, to.x, to.z);
            goal.point = to;
            place.set(&[lone], &[goal]);
            let was = place.run(1.0)[0].position;
            let is = place.run(3.0)[0].position;
            let far = [is.x - was.x, is.y - was.y, is.z - was.z];
            let pace = far.iter().map(|far| far * far).sum::<f32>().sqrt() / 3.0;
            assert!(
                (pace - 1.3).abs() < 0.03,
                "{degrees} degrees, cells of {cell}: {pace} m/s"
            );
        }
    }
}

/// A floor of 20 by 20 m about nothing with boxes 3 m high on it, each from x and z
/// to x and z, and a grid for one of 30 cm.
fn among(boxes: &[[f32; 4]], cell: f64, diagonals: bool) -> Place {
    let mut faces = block([-20.0, -0.5, -20.0], [20.0, 0.0, 20.0]).to_vec();
    for [x, z, to_x, to_z] in boxes {
        faces.extend(block([*x, 0.0, *z], [*to_x, 3.0, *to_z]));
    }
    let (place, _) = laid_from(&faces, [-10.0; 2], [10.0; 2], |config| {
        config.cell_size = cell;
        config.diagonal_neighbors = diagonals;
        config.character.shape.radius = 0.3;
    });
    place
}

/// How a walk of one alone ended.
struct Walk {
    /// Metres from its goal.
    left: f32,
    walker: NativeCrowdWalker,
    /// Whether it comes no further and is not there.
    stuck: bool,
    /// Where it was after each step.
    trail: Vec<[f32; 2]>,
}

impl Walk {
    /// Whether one of the boxes is between it and where it was to go.
    fn behind(&self, boxes: &[[f32; 4]], to: [f32; 2]) -> bool {
        let at = [self.walker.position.x, self.walker.position.z];
        let on = |share: f32| [0, 1].map(|axis| at[axis] + (to[axis] - at[axis]) * share);
        (0..=100).map(|part| on(part as f32 * 0.01)).any(|on| {
            let within = |wall: &[f32; 4]| {
                [0, 1]
                    .iter()
                    .all(|axis| (wall[*axis]..wall[axis + 2]).contains(&on[*axis]))
            };
            boxes.iter().any(within)
        })
    }

    /// The most metres it went in a step.
    fn leap(&self) -> f32 {
        let steps = self.trail.windows(2);
        let far = steps.map(|at| (at[1][0] - at[0][0]).hypot(at[1][1] - at[0][1]));
        far.fold(0.0, f32::max)
    }

    /// The least metres to one of the boxes.
    fn nearest(&self, boxes: &[[f32; 4]]) -> f32 {
        let off = |at: &[f32; 2], wall: &[f32; 4]| {
            let off = [0, 1].map(|axis| at[axis] - at[axis].clamp(wall[axis], wall[axis + 2]));
            off[0].hypot(off[1])
        };
        let all = (self.trail.iter()).flat_map(|at| boxes.iter().map(move |wall| off(at, wall)));
        all.fold(f32::INFINITY, f32::min)
    }
}

/// Walks one alone, who cannot turn sideways, until it says that it stands, comes
/// no further or had a minute.
fn alone(place: &mut Place, from: [f32; 2], to: [f32; 2]) -> Walk {
    alone_at([1.3, 4.0], 0.3, place, from, to)
}

/// The same at a speed, and gaining it at so many m/s².
fn alone_at(
    [speed, acceleration]: [f32; 2],
    radius: f32,
    place: &mut Place,
    from: [f32; 2],
    to: [f32; 2],
) -> Walk {
    let lone = NativeCrowdBody {
        grid_id: 2,
        radius,
        speed,
        acceleration,
        narrows: 1.0,
        room: 0.1,
        ..body(1, from[0], from[1])
    };
    place.remove(&[1]);
    place.set(&[lone], &[go(1, to[0], to[1])]);
    let mut was = from;
    let mut trail = Vec::new();
    for round in 1.. {
        let mut walker = place.read()[0];
        for _ in 0..180 {
            walker = place.run(0.017)[0];
            trail.push([walker.position.x, walker.position.z]);
        }
        let is = [walker.position.x, walker.position.z];
        let left = (is[0] - to[0]).hypot(is[1] - to[1]);
        let still = (is[0] - was[0]).hypot(is[1] - was[1]) < 0.1 || round == 20;
        let stands = walker.state == NativeCrowdState::Stands;
        if stands || still {
            return Walk {
                left,
                walker,
                stuck: !stands,
                trail,
            };
        }
        was = is;
    }
    unreachable!("it had a minute")
}

/// A scene in which one alone stopped: the size of cells, whether the grid has
/// diagonal neighbours, the boxes, and from where to where it goes.
type Scene<'a> = (f64, bool, &'a [[f32; 4]], [f32; 2], [f32; 2]);

fn all_come_there(scenes: &[Scene]) {
    // A goal asks for 0.3 m; some lie a little nearer a wall than one stands.
    const NEAR: f32 = 0.6;
    let mut stuck = Vec::new();
    for &(cell, diagonals, boxes, from, to) in scenes {
        let walk = alone(&mut among(boxes, cell, diagonals), from, to);
        if walk.stuck || walk.left > NEAR || walk.behind(boxes, to) {
            let at = walk.walker.position;
            stuck.push(format!(
                "cells of {cell} {diagonals} {boxes:?}, {from:?} to {to:?}: {:?} at {:.3} {:.3}",
                walk.walker.state, at.x, at.z
            ));
        }
        assert!(
            walk.leap() < 0.2,
            "{} m in a step of {from:?} to {to:?}",
            walk.leap()
        );
    }
    assert!(stuck.is_empty(), "{stuck:#?}");
}

#[test]
fn one_alone_goes_round_the_end_of_a_wall() {
    all_come_there(&[
        (1.0, true, &[[0.0, 4.3, 0.3, 5.7]], [6.3, 0.2], [-1.2, 5.7]),
        (1.0, true, &[[0.5, 2.2, 5.2, 2.6]], [0.7, 6.9], [7.7, -6.3]),
        (
            1.0,
            true,
            &[[3.5, -3.2, 7.6, -2.5]],
            [3.9, -6.5],
            [7.9, 7.8],
        ),
        (1.0, true, &[[1.5, 4.3, 1.9, 8.8]], [-1.9, 7.6], [7.2, 1.6]),
        (
            1.0,
            true,
            &[[-3.3, -2.0, 0.6, -1.7]],
            [6.9, -7.2],
            [-6.9, 2.6],
        ),
        (
            0.8,
            true,
            &[[-2.6735115, -3.5241182, 0.4868784, -2.902103]],
            [6.4047394, -6.7649007],
            [-3.9727898, -0.013865948],
        ),
        (
            0.8,
            false,
            &[[-5.0, 1.2, -2.7, 1.7]],
            [-7.6, -3.3],
            [2.8, 6.4],
        ),
    ]);
}

/// Without diagonal steps a wall sitting over a corner of four open cells must
/// not be cut through (#13061).
#[test]
fn nobody_walks_through_a_wall_over_a_corner() {
    for (wall, from, to) in [
        (
            [2.4638, -0.1034, 3.5611, 0.2567],
            [-0.925, 1.766],
            [3.904, -0.101],
        ),
        (
            [2.7580, 0.5601, 3.0951, 1.5727],
            [-2.615, 3.933],
            [3.666, 1.224],
        ),
    ] {
        let walk = alone(&mut among(&[wall], 1.0, false), from, to);
        let near = walk.nearest(&[wall]);
        assert!(
            !walk.stuck && walk.left < 0.6 && !walk.behind(&[wall], to) && near > 0.28,
            "{wall:?}: {:?} at {:?}, left {:.3}, nearest {:.3} m",
            walk.walker.state,
            walk.walker.position,
            walk.left,
            near
        );
    }
}

/// Two walls with 70 cm to a metre between them.
#[test]
fn one_alone_goes_through_a_gap() {
    all_come_there(&[
        // Between two corners with 3 cm to spare: no cell beside the step is open.
        (
            0.25,
            true,
            &[[-7.0, 1.0, -1.665, 2.219], [-1.213, 2.66, 4.0, 4.18]],
            [-2.5, 3.5],
            [-0.5, 1.5],
        ),
        (
            0.25,
            true,
            &[[-7.0, 1.0, -1.665, 2.219], [-1.213, 2.66, 4.0, 4.18]],
            [-0.5, 1.5],
            [-2.5, 3.5],
        ),
        (
            0.5,
            true,
            &[
                [2.342927, 1.7762852, 3.6262174, 5.996169],
                [4.3395233, 0.3934312, 4.894181, 2.0735419],
            ],
            [7.534584, 5.0502014],
            [-7.930166, -0.9523144],
        ),
        (
            0.5,
            true,
            &[
                [0.8767214, -3.9395351, 4.915942, -2.46772],
                [2.342927, 1.7762852, 3.6262174, 5.996169],
                [4.3395233, 0.3934312, 4.894181, 2.0735419],
            ],
            [-0.40797853, -7.6709056],
            [6.1332808, 3.2185316],
        ),
        (
            0.8,
            true,
            &[
                [-3.6564026, 1.2624149, -0.45427084, 2.4790652],
                [0.3983078, 0.61328983, 4.5401583, 1.9357245],
            ],
            [3.6177197, -7.74333],
            [-2.9227943, 3.1687307],
        ),
        (
            1.0,
            true,
            &[[-3.7, 1.3, -0.5, 2.5], [0.4, 0.6, 4.5, 1.9]],
            [3.6, -7.7],
            [-2.9, 3.2],
        ),
        (
            1.0,
            true,
            &[[-1.6, 5.2, -1.4, 7.7], [-1.4, 4.3, 3.1, 4.5]],
            [1.1, 5.3],
            [-5.7, -4.4],
        ),
        (
            1.0,
            true,
            &[
                [-1.1, 6.1, -0.7, 9.5],
                [2.1, 2.0, 3.5, 6.2],
                [0.1, 4.5, 0.6, 8.7],
            ],
            [-2.0, 7.1],
            [6.1, 6.4],
        ),
        (
            1.0,
            true,
            &[
                [2.1325397, -1.5080929, 5.5868473, -0.28855205],
                [3.4546585, -3.2262583, 7.6341076, -2.5284336],
            ],
            [7.123598, -6.7444215],
            [5.3076725, -2.1862092],
        ),
        (
            1.0,
            true,
            &[[1.5, -3.8, 5.0, -3.5], [3.5, -2.7, 7.2, -1.7]],
            [7.6, -2.1],
            [1.3, -4.1],
        ),
        (
            1.0,
            true,
            &[[1.5, -3.8, 5.0, -3.5], [3.5, -2.7, 7.2, -1.7]],
            [0.0, -0.4],
            [6.2, -3.6],
        ),
        (
            1.0,
            true,
            &[[5.5, -0.2, 8.7, 1.2], [0.7, -2.0, 4.6, -0.7]],
            [7.2, -1.6],
            [3.3, 5.6],
        ),
        (
            1.0,
            true,
            &[
                [0.1, 0.6, 1.2, 5.4],
                [-1.8, -0.8, -0.7, -0.2],
                [-3.8, -0.5, -1.1, 0.5],
            ],
            [4.0, -1.1],
            [-1.0, 4.0],
        ),
        (
            1.0,
            false,
            &[[-3.5, -5.4, 0.6, -4.4], [-6.6, -3.5, -1.6, -2.4]],
            [-0.2, 2.2],
            [-7.3, -6.1],
        ),
        (
            1.0,
            false,
            &[
                [2.1, -1.5, 5.6, -0.3],
                [5.5, 4.9, 6.0, 8.6],
                [3.5, -3.2, 7.6, -2.5],
            ],
            [3.9, -6.5],
            [7.9, 7.8],
        ),
        (
            1.0,
            false,
            &[
                [1.4265118, -6.097478, 4.5176554, -5.402583],
                [-1.6188602, -4.893253, 0.5500045, -3.6532712],
            ],
            [-7.7353525, -6.3270683],
            [5.1030884, -4.028142],
        ),
    ]);
}

/// The numbers .NET's `Random` gives for a seed, so that this walks where a
/// game's own test does.
struct DotNetRandom {
    seeds: [i32; 56],
    next: usize,
}

impl DotNetRandom {
    fn new(seed: i32) -> Self {
        let mut seeds = [0i32; 56];
        let (mut last, mut one) = (161_803_398 - seed, 1);
        seeds[55] = last;
        let mut index = 0;
        for _ in 1..55 {
            index = (index + 21) % 55;
            seeds[index] = one;
            one = last - one;
            if one < 0 {
                one += i32::MAX;
            }
            last = seeds[index];
        }
        for _ in 1..5 {
            for index in 1..56 {
                let other = seeds[1 + (index + 30) % 55];
                seeds[index] = seeds[index].wrapping_sub(other);
                if seeds[index] < 0 {
                    seeds[index] += i32::MAX;
                }
            }
        }
        Self { seeds, next: 0 }
    }

    fn unit(&mut self) -> f64 {
        self.next = self.next % 55 + 1;
        let other = (self.next + 20) % 55 + 1;
        let mut drawn = self.seeds[self.next].wrapping_sub(self.seeds[other]);
        if drawn == i32::MAX {
            drawn -= 1;
        }
        if drawn < 0 {
            drawn += i32::MAX;
        }
        self.seeds[self.next] = drawn;
        f64::from(drawn) * (1.0 / f64::from(i32::MAX))
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + self.unit() as f32 * (high - low)
    }

    fn point(&mut self) -> [f32; 2] {
        [(); 2].map(|_| self.between(-8.0, 8.0))
    }
}

/// A floor with one wall on it from x and z to x and z, 3 m high and without
/// thickness, and a grid for one of that radius.
fn by_a_sheet([a, b]: [[f32; 2]; 2], radius: f32, cell: f64, diagonals: bool) -> Place {
    let up = |[x, z]: [f32; 2], y: f32| [x, y, z];
    let sheet = [up(a, -1.0), up(b, -1.0), up(b, 3.0), up(a, 3.0)];
    let mut faces = block([-20.0, -0.5, -20.0], [20.0, 0.0, 20.0]).to_vec();
    faces.extend([sheet, [sheet[3], sheet[2], sheet[1], sheet[0]]]);
    let (place, _) = laid_from(&faces, [-16.0; 2], [16.0; 2], |config| {
        config.cell_size = cell;
        config.diagonal_neighbors = diagonals;
        config.character.shape.radius = radius;
    });
    place
}

/// Metres from a point to the line between two.
fn off_line([a, b]: [[f32; 2]; 2], at: [f32; 2]) -> f32 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let to = [at[0] - a[0], at[1] - a[1]];
    let share = (to[0] * along[0] + to[1] * along[1]) / (along[0].powi(2) + along[1].powi(2));
    let share = share.clamp(0.0, 1.0);
    (to[0] - along[0] * share).hypot(to[1] - along[1] * share)
}

/// Metres from the line of a wall at which a walk across it ends.
const ANYWHERE: [f32; 2] = [0.5, 4.0];
const CLOSE_BY: [f32; 2] = [0.31, 0.66];

/// A wall of 2 to 6 m, at any angle if it is askew or else along the grid, and a walk
/// from one side of it to the other.
fn across_a_sheet(
    random: &mut DotNetRandom,
    ends: [f32; 2],
    askew: bool,
) -> ([[f32; 2]; 2], [f32; 2], [f32; 2]) {
    let (yaw, half) = (
        random.between(0.0, std::f32::consts::PI),
        random.between(1.0, 3.0),
    );
    let middle = [(); 2].map(|_| random.between(-1.0, 1.0));
    let (sin, cos) = match askew {
        true => yaw.sin_cos(),
        false if yaw < std::f32::consts::FRAC_PI_2 => (0.0, 1.0),
        false => (1.0, 0.0),
    };
    let mut beside = |side: f32, [least, most]: [f32; 2]| {
        let (along, off) = (
            random.between(-1.2, 1.2) * half,
            random.between(least, most) * side,
        );
        [
            middle[0] + cos * along - sin * off,
            middle[1] + sin * along + cos * off,
        ]
    };
    let (from, to) = (beside(1.0, ANYWHERE), beside(-1.0, ends));
    let end = |way: f32| [middle[0] + cos * half * way, middle[1] + sin * half * way];
    ([end(-1.0), end(1.0)], from, to)
}

/// Round the end of a wall at any angle, no nearer to it than it fits (#13033).
#[test]
fn one_alone_goes_round_the_end_of_a_wall_at_any_angle() {
    // What it is held off a wall without getting nearer than one who steps from
    // way point to way point.
    const NEAREST: f32 = 0.28;
    let mut random = DotNetRandom::new(7);
    let mut plots: Vec<_> = (0..300)
        .map(|_| across_a_sheet(&mut random, ANYWHERE, true))
        .collect();
    let mut random = DotNetRandom::new(11);
    plots.extend((0..1500).map(|_| across_a_sheet(&mut random, ANYWHERE, true)));
    // From another count: its look went over a corner of a cell, and it did not.
    plots.push((
        [[-2.575909, -2.167399], [1.6900747, 1.3501956]],
        [0.95896626, 2.8794293],
        [0.29947752, -2.3686838],
    ));
    // Those are the ones that stepped to and fro there or cut the end.
    let known: [(f64, &[usize]); 3] = [
        (0.5, &[300 + 1162]),
        (
            0.8,
            &[
                23,
                30,
                300 + 47,
                300 + 76,
                300 + 386,
                300 + 443,
                300 + 1019,
                300 + 1449,
            ],
        ),
        (
            1.0,
            &[
                85,
                139,
                162,
                226,
                238,
                239,
                245,
                300 + 174,
                300 + 200,
                300 + 330,
                300 + 399,
                300 + 471,
                300 + 558,
                300 + 691,
                300 + 865,
                300 + 1079,
                1800,
            ],
        ),
    ];
    let mut bad = Vec::new();
    for (cell, known) in known {
        for plot in known.iter().copied().chain(0..12) {
            let (wall, from, to) = plots[plot];
            let mut place = by_a_sheet(wall, 0.3, cell, true);
            for pace in PACES {
                let radius = 0.3;
                let (near, walk) = round_a_sheet(&mut place, pace, radius, wall, from, to);
                if walk.stuck || walk.left > 0.9 || near < NEAREST || walk.leap() > pace[0] * 0.02 {
                    let at = walk.walker.position;
                    bad.push(format!(
                        "{plot}, cells of {cell}, {pace:?}: {:?} at {:.3} {:.3}, {near:.3} m from the wall, {:.3} m in a step",
                        walk.walker.state, at.x, at.z, walk.leap()
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// A slim one gets further into a cell whose middle is behind a wall (#13085).
#[test]
fn a_slim_one_goes_round_the_end_of_a_wall() {
    const RADIUS: f32 = 0.2;
    let scenes = [
        (
            [[-2.809, -0.522], [0.948, -0.418]],
            [-2.388, 0.135],
            [1.239, -1.771],
        ),
        (
            [[-0.64, -1.004], [-0.588, 2.906]],
            [-1.221, 2.341],
            [1.344, -0.712],
        ),
        (
            [[-1.966, -0.472], [0.343, -0.472]],
            [-0.1, 1.585],
            [-1.125, -1.446],
        ),
        (
            [[-0.574, -1.936], [-0.574, 1.517]],
            [-2.978, 0.75],
            [0.258, -1.788],
        ),
        (
            [[-0.845, 0.614], [2.561, 0.614]],
            [2.144, 2.661],
            [-0.156, -0.559],
        ),
        (
            [[-1.868, -0.449], [1.961, -0.449]],
            [0.143, 0.41],
            [0.072, -2.715],
        ),
        (
            [[-0.637, -2.609], [-0.637, 2.862]],
            [-2.046, 0.156],
            [1.026, 3.374],
        ),
    ];
    let mut bad = Vec::new();
    for (wall, from, to) in scenes {
        let mut place = by_a_sheet(wall, RADIUS, 1.0, true);
        for pace in PACES {
            let (near, walk) = round_a_sheet(&mut place, pace, RADIUS, wall, from, to);
            if walk.stuck || walk.left > 0.9 || near < RADIUS - 0.02 {
                let at = walk.walker.position;
                bad.push(format!(
                    "{wall:?} {pace:?}: {:?} at {:.3} {:.3}, {near:.3} m from the wall",
                    walk.walker.state, at.x, at.z
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Goals close beside the end of a wall are reached on their own side, and a
/// slim body rounds a wall end on half-metre cells without sticking (#13082).
#[test]
fn one_alone_reaches_a_goal_close_beside_a_walls_end() {
    let close_scenes = [
        (
            [[-2.1236653, -0.6761764], [1.1724862, 1.4860243]],
            [-1.7147518, 0.29307985],
            [-1.9968033, -0.98574495],
        ),
        (
            [[2.2795167, 0.48396638], [-1.3992217, 1.1435351]],
            [0.35069716, -1.2038],
            [2.0278437, 0.91571903],
        ),
        (
            [[2.257986, -0.48532897], [-1.8755832, 0.28444725]],
            [-0.15126817, -1.9824109],
            [2.2337651, -0.07495952],
        ),
        (
            [[2.3848975, -0.44059646], [-2.7752588, 1.8515109]],
            [-0.9451971, -1.7876176],
            [2.1896186, -0.007704228],
        ),
        (
            [[1.6089512, -3.2204626], [-0.785735, 1.3088114]],
            [-2.4235787, -3.171074],
            [1.9460611, -3.0826955],
        ),
    ];
    let mut bad = Vec::new();
    for diagonals in [true, false] {
        for (wall, from, to) in close_scenes {
            let mut place = by_a_sheet(wall, 0.3, 1.0, diagonals);
            for pace in PACES {
                let (near, walk) = round_a_sheet(&mut place, pace, 0.3, wall, from, to);
                if walk.stuck || walk.left > 0.9 || near < 0.28 {
                    let at = walk.walker.position;
                    bad.push(format!(
                        "close {diagonals} {pace:?} {wall:?}: {:?} at {:.3} {:.3}, left {:.3}, near {:.3}",
                        walk.walker.state, at.x, at.z, walk.left, near
                    ));
                }
            }
        }
    }
    let slim_wall = [[-0.6625, -3.3583], [-0.6625, 1.6423]];
    for diagonals in [true, false] {
        let mut place = by_a_sheet(slim_wall, 0.2, 0.5, diagonals);
        for pace in PACES {
            let (near, walk) = round_a_sheet(
                &mut place,
                pace,
                0.2,
                slim_wall,
                [-4.4303, -3.6879],
                [-0.1167, -0.4840],
            );
            if walk.stuck || walk.left > 0.9 || near < 0.18 {
                let at = walk.walker.position;
                bad.push(format!(
                    "slim 0.5m {diagonals} {pace:?}: {:?} at {:.3} {:.3}, left {:.3}, near {:.3}",
                    walk.walker.state, at.x, at.z, walk.left, near
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Product-stepped 20 cm body with tight arrival (`within = 0.05`) and one
/// going at full speed for somebody round a wall's end (#13082).
#[test]
fn a_slim_one_arrives_tightly_and_strikes_round_a_walls_end() {
    let sheet_place = |wall: [[f32; 2]; 2]| -> Place {
        let up = |[x, z]: [f32; 2], y: f32| [x, y, z];
        let floor = [
            [-20.0, 0.0, -20.0],
            [-20.0, 0.0, 20.0],
            [20.0, 0.0, 20.0],
            [20.0, 0.0, -20.0],
        ];
        let sheet = [
            up(wall[0], -1.0),
            up(wall[1], -1.0),
            up(wall[1], 3.0),
            up(wall[0], 3.0),
        ];
        let faces = [floor, sheet, [sheet[3], sheet[2], sheet[1], sheet[0]]];
        let (place, _) = laid_in(
            Place::stepped_by(NativeCrowdStepping::Product),
            &faces,
            [-10.0, -2.0, -10.0],
            [10.0, 4.0, 10.0],
            |config| {
                config.cell_size = 1.0;
                config.diagonal_neighbors = true;
                config.character.shape.radius = 0.2;
                config.character.shape.standing_height = 1.8;
            },
        );
        place
    };

    for (wall, from, to) in [
        (
            [[-0.845, 0.614], [2.561, 0.614]],
            [2.144, 2.661],
            [-0.156, -0.559],
        ),
        (
            [[-0.637, -2.609], [-0.637, 2.862]],
            [-2.046, 0.156],
            [1.026, 3.374],
        ),
    ] {
        for at_full_speed in [false, true] {
            let mut place = sheet_place(wall);
            let walker = NativeCrowdBody {
                grid_id: 2,
                radius: 0.2,
                height: 1.8,
                speed: 1.3,
                acceleration: 30.0,
                room: 0.1,
                narrows: 0.9,
                ..body(1, from[0], from[1])
            };
            let goal = NativeCrowdGoal {
                distance: 0.05,
                at_full_speed,
                ..go(1, to[0], to[1])
            };
            place.set(&[walker], &[goal]);
            let mut near = f32::INFINITY;
            let mut last = place.read()[0];
            for _ in 0..(60 * 30) {
                last = place.steps(1)[0];
                near = near.min(off_line(wall, [last.position.x, last.position.z]));
                if last.state == NativeCrowdState::Stands {
                    break;
                }
            }
            let dist = (last.position.x - to[0]).hypot(last.position.z - to[1]);
            assert!(
                last.state == NativeCrowdState::Stands && dist < 0.1 && near >= 0.175,
                "full={at_full_speed} {wall:?}: {:?} at ({:.3}, {:.3}), dist {dist:.3}, near {near:.3}",
                last.state,
                last.position.x,
                last.position.z
            );
        }
    }

    // Going for somebody at full speed must not freeze in the goal's cell behind the wall.
    let wall = [[1.7641, -2.3975], [-1.6170, 0.5583]];
    let target = [-1.7244, 0.0549];
    let from = [4.3975, -0.0261];
    for speed in [1.3, 3.0, 4.0] {
        let mut place = sheet_place(wall);
        let victim = NativeCrowdBody {
            grid_id: 2,
            mover: NativeCrowdMover::Product,
            radius: 0.35,
            height: 1.8,
            ..body(1, target[0], target[1])
        };
        let attacker = NativeCrowdBody {
            grid_id: 2,
            radius: 0.2,
            height: 1.8,
            speed,
            acceleration: 30.0,
            room: 0.1,
            narrows: 0.9,
            ..body(2, from[0], from[1])
        };
        let goal = NativeCrowdGoal {
            distance: 0.05,
            whom: 1,
            at_full_speed: true,
            ..go(2, target[0], target[1])
        };
        place.set(&[victim, attacker], &[goal]);
        let walkers = place.steps(60 * 15);
        let one = walkers.into_iter().find(|w| w.id == 2).unwrap();
        let dist = (one.position.x - target[0]).hypot(one.position.z - target[1]);
        assert!(
            dist < 0.65,
            "speed {speed}: {:?} at ({:.3}, {:.3}), dist {dist:.3}",
            one.state,
            one.position.x,
            one.position.z
        );
    }
}

/// The speeds and accelerations one walks at round a sheet.
const PACES: [[f32; 2]; 4] = [[1.3, 30.0], [1.3, 4.0], [4.0, 30.0], [4.0, 4.0]];

/// Walks one from one side of a sheet to the other. Gives the least metres to it on
/// the way too; it is stuck if it says it is there and the wall is between.
fn round_a_sheet(
    place: &mut Place,
    pace: [f32; 2],
    radius: f32,
    wall: [[f32; 2]; 2],
    from: [f32; 2],
    to: [f32; 2],
) -> (f32, Walk) {
    let mut walk = alone_at(pace, radius, place, from, to);
    let is = [walk.walker.position.x, walk.walker.position.z];
    let side = |[a, b]: [[f32; 2]; 2], at: [f32; 2]| {
        (b[0] - a[0]) * (at[1] - a[1]) - (b[1] - a[1]) * (at[0] - a[0])
    };
    let parts = |line: [[f32; 2]; 2], by| side(by, line[0]) * side(by, line[1]) < 0.0;
    walk.stuck |= parts([is, to], wall) && parts(wall, [is, to]);
    let near = walk.trail.iter().map(|at| off_line(wall, *at));
    (near.fold(f32::INFINITY, f32::min), walk)
}

/// How many walks round a wall at any angle end on their way, and how near the
/// wall they go. One who steps from way point to way point keeps 29 cm off.
#[test]
#[ignore = "a measurement"]
fn measure_one_alone_round_a_sheet() {
    for (seed, plots, ends, askew, radius) in [
        (7, 300, ANYWHERE, true, 0.3),
        (11, 1500, ANYWHERE, true, 0.3),
        (12, 1500, CLOSE_BY, true, 0.3),
        (13, 1500, ANYWHERE, true, 0.2),
        (15, 1500, ANYWHERE, false, 0.2),
        (16, 1500, ANYWHERE, false, 0.3),
        (14, 1500, ANYWHERE, true, 0.45),
    ] {
        let mut random = DotNetRandom::new(seed);
        let plots: Vec<_> = (0..plots)
            .map(|_| across_a_sheet(&mut random, ends, askew))
            .collect();
        for (cell, diagonals) in [0.25, 0.5, 0.8, 1.0]
            .into_iter()
            .flat_map(|cell| [(cell, true), (cell, false)])
        {
            let walks: Vec<_> = std::thread::scope(|scope| {
                let plots = &plots;
                let parts = [0, 1, 2, 3, 4, 5].map(|part| {
                    scope.spawn(move || {
                        let mine = (0..plots.len()).filter(|plot| plot % 6 == part);
                        mine.map(|plot| {
                            let (wall, from, to) = plots[plot];
                            let mut place = by_a_sheet(wall, radius, cell, diagonals);
                            let walks = PACES.map(|pace| {
                                round_a_sheet(&mut place, pace, radius, wall, from, to)
                            });
                            (plot, walks)
                        })
                        .collect::<Vec<_>>()
                    })
                });
                (parts.into_iter())
                    .flat_map(|part| part.join().unwrap())
                    .collect()
            });
            for (at, pace) in PACES.iter().enumerate() {
                let walks: Vec<_> = walks.iter().map(|(plot, all)| (plot, &all[at])).collect();
                let count = |is: &dyn Fn(&(f32, Walk)) -> bool| {
                    walks.iter().filter(|(_, walk)| is(walk)).count()
                };
                let no_way = |walk: &Walk| walk.walker.state == NativeCrowdState::NoWay;
                println!(
                    "round a sheet, radius {radius} m, seed {seed}, ends {ends:?} off, askew {askew}, cells of {cell} m, diagonals {diagonals}, {pace:?}: {} of {} stuck, {} no way, {} cut it, {:.3} m to the wall at least, {:.3} m in a step at most",
                    count(&|(_, walk)| !no_way(walk) && (walk.stuck || walk.left > 0.9)),
                    walks.len(),
                    count(&|(_, walk)| no_way(walk)),
                    count(&|(near, _)| *near < radius - 0.02),
                    walks.iter().map(|(_, walk)| walk.0).fold(f32::INFINITY, f32::min),
                    walks.iter().map(|(_, walk)| walk.1.leap()).fold(0.0, f32::max),
                );
                let bad = walks.iter().filter(|(_, (near, walk))| {
                    !no_way(walk) && (walk.stuck || walk.left > 0.9 || *near < radius - 0.02)
                });
                for (plot, (near, walk)) in bad.take(6) {
                    let (wall, from, to) = plots[**plot];
                    let at = walk.walker.position;
                    println!(
                        "  ({cell:?}, {diagonals}, {pace:?}, {wall:?}, {from:?}, {to:?}), // {plot}: {:?} {:.3} {:.3}, {near:.3} m",
                        walk.walker.state, at.x, at.z
                    );
                }
            }
        }
    }
}

/// Nobody can stand outside the grid, though there is floor (#13033).
#[test]
fn one_whose_goal_is_beside_the_grid_stands_as_near_as_it_can() {
    for cell in [0.25, 0.8] {
        let mut place = among(&[], cell, true);
        for (from, to) in [
            ([3.0, 4.0], [3.05, 10.6]),
            ([-2.0, 9.0], [3.05, 10.6]),
            ([3.0, -4.0], [-10.7, -10.9]),
        ] {
            place.remove(&[1]);
            place.set(&[body(1, from[0], from[1])], &[go(1, to[0], to[1])]);
            let there = place.run(25.0)[0];
            assert_eq!(there.state, NativeCrowdState::Stands, "{there:?}");
            let left = (there.position.x - to[0]).hypot(there.position.z - to[1]);
            assert!(left < 1.7, "{left} m from {to:?}");
            for _ in 0..120 {
                let on = place.run(1.0 / 60.0)[0];
                assert_eq!(on.state, NativeCrowdState::Stands, "{on:?}");
                assert_eq!(on.position.x, there.position.x);
                assert_eq!(on.position.z, there.position.z);
            }
        }
    }
}

#[test]
fn one_alone_goes_on_along_a_wall_to_its_end() {
    all_come_there(&[
        (
            1.0,
            true,
            &[[-2.35, 1.35, 1.05, 1.55]],
            [-2.7, -3.0],
            [-0.3, 1.9],
        ),
        (
            1.0,
            true,
            &[[-2.5, 2.55, 1.8, 2.7]],
            [3.9, 4.5],
            [0.55, 2.2],
        ),
        (
            1.0,
            true,
            &[[-2.55, 1.45, 0.35, 1.55]],
            [0.8, 4.5],
            [-1.25, 1.1],
        ),
        (
            0.8,
            true,
            &[[-2.3800406, 2.5181932, 2.0629582, 2.6731267]],
            [3.4444122, 0.746274],
            [-0.9864397, 3.219476],
        ),
        (
            1.0,
            true,
            &[[-0.29678655, -0.662884, -0.14121613, 2.5318074]],
            [1.2239628, -3.7941675],
            [-0.6418036, 1.3769219],
        ),
        (
            1.0,
            true,
            &[[1.5371752, 1.3553634, 5.5546436, 1.5052466]],
            [-6.6185927, -6.001545],
            [2.2311335, 1.9027467],
        ),
        (
            1.0,
            true,
            &[[0.5404773, -0.19124532, 0.6606508, 2.4367208]],
            [3.049694, 4.2819204],
            [0.21874389, 0.65732974],
        ),
        (
            1.0,
            true,
            &[[0.44578385, 1.3169851, 2.766855, 1.4644024]],
            [-6.507926, -2.1046214],
            [2.0087357, 1.8309047],
        ),
        (
            1.0,
            true,
            &[[2.3343458, 0.7302127, 2.5097623, 2.5288177]],
            [2.3183994, 6.2154474],
            [1.9886847, 0.3127966],
        ),
        (
            1.0,
            true,
            &[[0.59024143, -1.5623289, 5.5387583, -1.4400079]],
            [-6.463417, 4.256035],
            [3.0985367, -2.0363002],
        ),
        (
            1.0,
            true,
            &[[2.129983, -0.20760965, 2.269684, 1.6484236]],
            [-7.1426487, 2.8014326],
            [2.6388206, 0.30525213],
        ),
        (
            1.0,
            true,
            &[[2.9174824, 1.6351128, 5.8862395, 1.7372694]],
            [-6.5107355, -0.13477325],
            [5.2486744, 2.125289],
        ),
        (
            1.0,
            false,
            &[[2.9174824, 1.6351128, 5.8862395, 1.7372694]],
            [-6.5107355, -0.13477325],
            [5.2486744, 2.125289],
        ),
        (
            1.0,
            true,
            &[[2.234817, -2.5276198, 3.3923204, -2.3564985]],
            [4.2448893, 0.10958958],
            [3.2098484, -3.1434486],
        ),
        (
            1.0,
            true,
            &[[-1.0891217, -1.27167, 0.65863943, -1.110094]],
            [3.073739, -0.8290472],
            [-1.5505812, -1.5986264],
        ),
        (
            1.0,
            true,
            &[[-2.6042154, -1.1399777, -2.3067389, 3.6974614]],
            [-1.9801378, -6.934873],
            [-2.9442122, 3.9944181],
        ),
        (
            1.0,
            true,
            &[[-2.4, 2.3, 1.8, 2.5]],
            [3.1, -3.0],
            [-1.6, 2.85],
        ),
        (
            1.0,
            false,
            &[[-2.4, 2.3, 1.8, 2.5]],
            [3.1, -3.0],
            [-1.6, 2.85],
        ),
        (
            1.0,
            true,
            &[[-2.1, 2.3, 0.8, 2.55]],
            [3.6, -3.0],
            [-1.25, 2.9],
        ),
        (
            1.0,
            false,
            &[[-2.1, 2.3, 0.8, 2.55]],
            [3.6, -3.0],
            [-1.25, 2.9],
        ),
        (
            1.0,
            true,
            &[[-2.35, 1.35, 1.05, 1.55]],
            [-2.7, -3.0],
            [-0.3, 1.9],
        ),
        (
            1.0,
            false,
            &[[-2.35, 1.35, 1.05, 1.55]],
            [-2.7, -3.0],
            [-0.3, 1.9],
        ),
        (
            1.0,
            true,
            &[[-1.85, 1.35, 1.25, 1.5]],
            [2.0, -3.0],
            [-0.3, 1.85],
        ),
        (
            1.0,
            false,
            &[[-1.85, 1.35, 1.25, 1.5]],
            [2.0, -3.0],
            [-0.3, 1.85],
        ),
        (
            1.0,
            true,
            &[[-1.25, 2.35, 1.45, 2.45]],
            [-1.9, -3.0],
            [0.25, 2.8],
        ),
        (
            1.0,
            false,
            &[[-1.25, 2.35, 1.45, 2.45]],
            [-1.9, -3.0],
            [0.25, 2.8],
        ),
        (
            1.0,
            true,
            &[[-2.5, 2.55, 1.8, 2.7]],
            [3.9, 4.5],
            [0.55, 2.2],
        ),
        (
            1.0,
            false,
            &[[-2.5, 2.55, 1.8, 2.7]],
            [3.9, 4.5],
            [0.55, 2.2],
        ),
        (
            1.0,
            true,
            &[[-2.55, 1.45, 0.35, 1.55]],
            [0.8, 4.5],
            [-1.25, 1.1],
        ),
        (
            1.0,
            false,
            &[[-2.55, 1.45, 0.35, 1.55]],
            [0.8, 4.5],
            [-1.25, 1.1],
        ),
        (
            1.0,
            true,
            &[[-1.35, 1.35, 0.85, 1.5]],
            [-4.0, -3.0],
            [0.1, 1.85],
        ),
        (
            1.0,
            false,
            &[[-1.35, 1.35, 0.85, 1.5]],
            [-4.0, -3.0],
            [0.1, 1.85],
        ),
        (
            1.0,
            true,
            &[[-2.5, 1.35, 0.45, 1.55]],
            [0.45, -3.0],
            [0.35, 1.0],
        ),
        (
            1.0,
            false,
            &[[-2.5, 1.35, 0.45, 1.55]],
            [0.45, -3.0],
            [0.35, 1.0],
        ),
        (
            1.0,
            true,
            &[[-2.3, 2.4, 1.5, 2.55]],
            [-3.9, -3.0],
            [1.85, 2.3],
        ),
        (
            1.0,
            false,
            &[[-2.3, 2.4, 1.5, 2.55]],
            [-3.9, -3.0],
            [1.85, 2.3],
        ),
        (
            1.0,
            true,
            &[[1.5366211, 0.53484774, 5.263749, 0.6820369]],
            [-0.9386449, -5.767905],
            [4.20444, 1.0671253],
        ),
        (
            1.0,
            true,
            &[[1.4477024, -1.8786709, 1.6448472, 2.5280926]],
            [1.2466078, 4.9693155],
            [2.0241308, -0.17108154],
        ),
        (
            1.0,
            true,
            &[[1.4578438, -2.6904502, 4.8591824, -2.4346414]],
            [-7.5714045, -2.150395],
            [4.266948, -3.0330133],
        ),
        (
            1.0,
            true,
            &[[-0.08579373, 0.50095415, 2.7261465, 0.6990173]],
            [5.163496, -5.693549],
            [0.33564144, 1.0233116],
        ),
        (
            1.0,
            true,
            &[[-0.5336735, 0.84070635, -0.35493797, 2.7676895]],
            [-5.446957, 3.1243935],
            [0.24969697, 1.4641771],
        ),
        (
            1.0,
            true,
            &[[-0.48390937, -0.5303774, 3.7636244, -0.3494943]],
            [5.7390995, 1.4836655],
            [-0.8866503, -0.63315696],
        ),
        (
            1.0,
            true,
            &[[1.8859959, -0.58612823, 4.4734817, -0.42562595]],
            [-6.522258, 3.4689379],
            [4.322282, -0.92320913],
        ),
        (
            1.0,
            false,
            &[[1.8859959, -0.58612823, 4.4734817, -0.42562595]],
            [-6.522258, 3.4689379],
            [4.322282, -0.92320913],
        ),
    ]);
}

#[test]
fn one_whose_goal_is_behind_a_gap_too_narrow_for_it_does_not_walk_on_for_good() {
    let mut ends = Vec::new();
    for gap in [0.2, 0.3, 0.4, 0.5, 0.55] {
        // A room that is closed but for the gap.
        let room = [
            [-2.5, 1.35, 0.45, 1.55],
            [-2.5, -2.0, -2.3, 1.55],
            [-2.5, -2.0, 2.5, -1.8],
            [2.3, -2.0, 2.5, 1.55],
            [0.45 + gap, 1.35, 2.5, 1.55],
        ];
        for diagonals in [true, false] {
            for to in [[0.35, 1.0], [0.2, 1.0], [0.35, 1.02], [0.6, 1.0]] {
                let walk = alone(&mut among(&room, 1.0, diagonals), [0.45, 5.0], to);
                let at = walk.walker.position;
                if ![NativeCrowdState::Stands, NativeCrowdState::NoWay].contains(&walk.walker.state)
                {
                    ends.push(format!("{gap} {diagonals} {to:?}: {at:?}"));
                }
            }
        }
    }
    assert!(ends.is_empty(), "{ends:#?}");
}

/// How many walks to a goal close by a single wall end on their way.
#[test]
#[ignore = "a measurement"]
fn measure_one_alone_by_a_wall() {
    const PLOTS: i32 = 1000;
    for (cell, diagonals) in [0.25, 0.5, 0.8, 1.0]
        .into_iter()
        .flat_map(|cell| [(cell, true), (cell, false)])
    {
        let plot = |seed: i32| {
            let mut random = DotNetRandom::new(seed);
            let [x, z] = [(); 2].map(|_| random.between(-3.0, 3.0));
            let sides = [random.between(1.0, 5.0), random.between(0.1, 0.4)];
            let [wide, deep] = match random.unit() < 0.5 {
                true => sides,
                false => [sides[1], sides[0]],
            };
            let wall = [x, z, x + wide, z + deep];
            let mut place = among(&[wall], cell, diagonals);
            let mut stuck = Vec::new();
            let (mut walks, mut leap, mut near) = (0, 0.0f32, f32::INFINITY);
            while walks < 6 {
                let from = random.point();
                let to = [0, 1].map(|axis| random.between(wall[axis] - 0.7, wall[axis + 2] + 0.7));
                let off = |at: [f32; 2]| {
                    let off =
                        [0, 1].map(|axis| at[axis] - at[axis].clamp(wall[axis], wall[axis + 2]));
                    off[0].hypot(off[1])
                };
                if off(from) < 0.31 || !(0.31..0.66).contains(&off(to)) {
                    continue;
                }
                walks += 1;
                let walk = alone(&mut place, from, to);
                leap = leap.max(walk.leap());
                near = near.min(walk.nearest(&[wall]));
                if walk.stuck || walk.behind(&[wall], to) {
                    let at = walk.walker.position;
                    stuck.push(format!(
                        "  ({cell:?}, {diagonals}, &[{wall:?}], {from:?}, {to:?}), // {:?} {:.3} {:.3}",
                        walk.walker.state, at.x, at.z
                    ));
                }
            }
            (stuck, leap, near)
        };
        let plots: Vec<(Vec<String>, f32, f32)> = std::thread::scope(|scope| {
            let plot = &plot;
            let parts = [0, 1, 2, 3, 4, 5].map(|part| {
                scope.spawn(move || {
                    let mine = (0..PLOTS).filter(|seed| seed % 6 == part);
                    mine.map(plot).collect::<Vec<_>>()
                })
            });
            (parts.into_iter())
                .flat_map(|part| part.join().unwrap())
                .collect()
        });
        let stuck: Vec<&String> = plots.iter().flat_map(|plot| &plot.0).collect();
        println!(
            "by a wall, cells of {cell} m, diagonals {diagonals}: {} of {} stuck, {:.3} m in a step at most, {:.3} m to the wall at least",
            stuck.len(),
            PLOTS * 6,
            plots.iter().map(|plot| plot.1).fold(0.0, f32::max),
            plots.iter().map(|plot| plot.2).fold(f32::INFINITY, f32::min),
        );
        stuck.iter().take(8).for_each(|line| println!("{line}"));
    }
}

/// How many of some 600 walks among seven random boxes end at a wall. No goal is
/// where a body cannot stand.
#[test]
#[ignore = "a measurement"]
fn measure_one_alone_among_boxes() {
    for (cell, diagonals) in [0.25, 0.5, 0.8, 1.0]
        .into_iter()
        .flat_map(|cell| [(cell, true), (cell, false)])
    {
        let plot = |seed: i32| {
            let mut random = DotNetRandom::new(seed);
            let boxes = [(); 7].map(|_| {
                let [x, z] = [(); 2].map(|_| random.between(-7.0, 7.0));
                let along = random.unit() < 0.5;
                let mut side = |long: bool| match long {
                    true => random.between(1.0, 5.0),
                    false => random.between(0.2, 1.5),
                };
                let [wide, deep] = [side(along), side(!along)];
                [x, z, x + wide, z + deep]
            });
            let mut place = among(&boxes, cell, diagonals);
            let mut stuck = Vec::new();
            let mut walks = 0;
            for turn in 0..12 {
                let (from, to) = (random.point(), random.point());
                if boxes.iter().any(|wall| {
                    let off =
                        [0, 1].map(|axis| to[axis] - to[axis].clamp(wall[axis], wall[axis + 2]));
                    off[0].hypot(off[1]) < 0.3
                }) {
                    continue;
                }
                let walk = alone(&mut place, from, to);
                if walk.walker.state == NativeCrowdState::NoWay {
                    continue;
                }
                walks += 1;
                if walk.stuck {
                    let at = walk.walker.position;
                    stuck.push(format!(
                        "  seed {seed} t {turn}: {from:?} to {to:?} {:?} at {:.3} {:.3}, {:.1} m left",
                        walk.walker.state, at.x, at.z, walk.left
                    ));
                }
            }
            (walks, stuck)
        };
        let plots: Vec<(usize, Vec<String>)> = std::thread::scope(|scope| {
            let quarter = |part: i32| move || (0..60).filter(move |seed| seed % 4 == part);
            let parts = [0, 1, 2, 3].map(|part| {
                let plot = &plot;
                scope.spawn(move || quarter(part)().map(plot).collect::<Vec<_>>())
            });
            parts
                .into_iter()
                .flat_map(|part| part.join().unwrap())
                .collect()
        });
        let walks: usize = plots.iter().map(|plot| plot.0).sum();
        let stuck: Vec<&String> = plots.iter().flat_map(|plot| &plot.1).collect();
        println!(
            "cells of {cell} m, diagonals {diagonals}: {} of {walks} stuck",
            stuck.len()
        );
        stuck.iter().for_each(|line| println!("{line}"));
    }
}

#[test]
fn who_is_pressed_against_a_shut_leaf_stays_out_of_it() {
    // A leaf of 2 m in the middle of the floor, at any angle.
    let (middle, half) = ([3.6f32, 4.3f32], [1.0f32, 0.03f32]);
    for cell in [0.5, 0.25] {
        for turn in [0.0f32, 0.3, 0.8, 1.2] {
            let mut place = walled_in(cell, &[], [7.0, 9.0]);
            place.call(|place, api| {
                let door = NativeNavigationArea {
                    id: 1,
                    min: at(middle[0] - half[0], middle[1] - half[1]),
                    max: NativeVec3 {
                        y: 2.0,
                        ..at(middle[0] + half[0], middle[1] + half[1])
                    },
                    turn,
                    kind: NativeNavigationAreaKind::Solid,
                    ..Default::default()
                };
                let request = NativeNavigationAreasRequest {
                    session: place.session,
                    areas: &door,
                    areas_len: 1,
                    removed: std::ptr::null(),
                    removed_len: 0,
                    grid_id: 2,
                };
                ask!(api.spatial, set_navigation_areas, &request);
            });
            // From the middle of the leaf to a point beside it, and back.
            let (sin, cos) = turn.sin_cos();
            let of = |[x, z]: [f32; 2]| {
                let [x, z] = [x - middle[0], z - middle[1]];
                [x * cos - z * sin, x * sin + z * cos]
            };
            let ends = [0.0, -0.95, 0.95, 1.05].map(|along| [-1.0, 1.0].map(|side| (along, side)));
            for (along, side) in ends.into_iter().flatten() {
                let far = side * (half[1] + SLIM + 0.05);
                let middle = [middle[0] + along * cos, middle[1] - along * sin];
                let from = [middle[0] + far * sin, middle[1] + far * cos];
                let (least, whose) = pressed(&mut place, [from, middle], |point| {
                    let [along, off] = of(point).map(f32::abs);
                    (along - half[0]).max(0.0).hypot((off - half[1]).max(0.0))
                });
                assert!(
                    least > SIDEWAYS,
                    "{cell} {turn} {along} {side} {least} {whose:?}"
                );
            }
        }
    }
}

/// Microseconds the call and the step after it take in which a thousand
/// bodies are put down, each with its own goal: in the open, and each beside a
/// thin wall that cuts its cell.
#[test]
#[ignore = "a measurement"]
fn measure_putting_a_thousand_down() {
    const ROWS: usize = 25;
    let walls: Vec<f32> = (0..ROWS).map(|row| row as f32 * 2.0 + 0.7).collect();
    for (name, off) in [("open", 1.5), ("beside walls", 0.97)] {
        let mut place = walled(&walls, [60.0, 50.0]);
        let spot = |id: usize| {
            let id = id % 1000;
            let (column, row) = (id / ROWS, id % ROWS);
            [6.0 + column as f32 * 1.3, row as f32 * 2.0 + off]
        };
        let ids: Vec<u64> = (1..=1000).collect();
        let bodies: Vec<_> = (0..1000)
            .map(|index| slim(ids[index], spot(index)))
            .collect();
        let goals: Vec<_> = (0..1000)
            .map(|index| {
                let [x, z] = spot(index + 501);
                go(ids[index], x, z)
            })
            .collect();
        place.set(&bodies[..1], &[]);
        place.run(0.5);
        let mut times: Vec<[u128; 3]> = (0..101)
            .map(|_| {
                place.remove(&ids);
                place.run(0.1);
                let mut last = std::time::Instant::now();
                let mut lap = || std::mem::replace(&mut last, std::time::Instant::now());
                let mut lap = || lap().elapsed().as_micros();
                place.set(&bodies, &goals);
                let set = lap();
                place.run(1.0 / 60.0);
                let first = lap();
                place.run(1.0 / 60.0);
                [set, first, lap()]
            })
            .collect();
        for (part, step) in ["set", "first step", "second step"].iter().enumerate() {
            times.sort_by_key(|time| time[part]);
            println!("PUT {name}, {step}: {} us", times[times.len() / 2][part]);
        }
    }
}

/// How many of a hundred come through a door of 1.4 m in a thin wall in each
/// ten seconds, and what an update takes in which a thousand walk by walls.
#[test]
#[ignore = "a measurement"]
fn measure_walking_by_thin_walls() {
    for cell in [0.5, 0.25] {
        let mut place = walled_in(cell, &[8.2], [12.0, 20.0]);
        let ids: Vec<u64> = (1..=100).collect();
        let row = |id: u64| [0.6 + (id % 20) as f32 * 0.55, (id / 20) as f32 * 0.6];
        let bodies: Vec<_> = (ids.iter())
            .map(|id| slim(*id, [row(*id)[0], 3.0 + row(*id)[1]]))
            .collect();
        let goals: Vec<_> = (ids.iter())
            .map(|id| go(*id, row(*id)[0], 14.0 + row(*id)[1]))
            .collect();
        place.set(&bodies, &goals);
        let through = [(); 6].map(|_| {
            let there = place.run(10.0);
            there.iter().filter(|one| one.position.z > 8.2).count()
        });
        println!("DOOR {cell} m cells: through after each ten seconds {through:?}");

        let walls: Vec<f32> = (0..25).map(|row| row as f32 * 2.0 + 0.7).collect();
        let mut place = walled_in(cell, &walls, [60.0, 50.0]);
        let spot = |id: u64| {
            let id = id % 1000;
            [1.0 + (id / 25) as f32 * 1.45, (id % 25) as f32 * 2.0 + 1.4]
        };
        let bodies: Vec<_> = (1..=1000).map(|id| slim(id, spot(id))).collect();
        let goals: Vec<_> = (1..=1000)
            .map(|id| {
                let [x, z] = spot(id * 7 + 501);
                go(id, x, z)
            })
            .collect();
        place.set(&bodies, &goals);
        let mut times: Vec<f64> = (0..600)
            .map(|_| {
                let start = std::time::Instant::now();
                place.run(1.0 / 60.0);
                start.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        let first = times[..60].iter().sum::<f64>() / 60.0;
        times.sort_by(f64::total_cmp);
        println!(
            "WALK {cell} m cells: an update {:.3} ms, {first:.3} in the first second, {:.3} at the worst",
            times[300], times[599]
        );
    }
}

/// A character controller that goes as the crowd says and knows only its own
/// floor, wall and gravity. Gives where it first stood after its leap.
fn steer(
    place: &mut Place,
    before: f32,
    after: f32,
    gravity: f32,
) -> (NativeCrowdWalker, [f32; 3]) {
    const DT: f32 = 1.0 / 60.0;
    const RADIUS: f32 = 0.3;
    let mut at = [3.0, before, 3.0];
    let (mut rise, mut told, mut landed) = (None::<f32>, None, None);
    for _ in 0..60 * 12 {
        let walker = place.run(DT)[0];
        if walker.state == NativeCrowdState::Leaps && told.is_none() {
            told = Some(walker);
            rise = Some(walker.velocity.y);
        }
        let mut x = at[0] + walker.velocity.x * DT;
        if at[1] < after - 0.01 {
            x = x.min(6.0 - RADIUS);
        }
        at = [x, at[1], at[2] + walker.velocity.z * DT];
        let floor = if x > 6.0 { after } else { before };
        if rise.is_none() && at[1] > floor + 0.01 {
            rise = Some(0.0);
        }
        if let Some(speed) = &mut rise {
            at[1] += *speed * DT - gravity * DT * DT * 0.5;
            *speed -= gravity * DT;
            if *speed < 0.0 && at[1] <= floor {
                at[1] = floor;
                rise = None;
                landed = Some(at);
            }
        }
        let to = NativeCrowdPlace {
            id: 1,
            position: NativeVec3 {
                x: at[0],
                y: at[1],
                z: at[2],
            },
            velocity: walker.velocity,
            yaw_radians: 0.0,
        };
        place.call(|place, api| {
            let request = NativeCrowdPlacesRequest {
                crowd: place.crowd,
                places: &to,
                places_len: 1,
            };
            ask!(api.crowd, place, &request);
        });
    }
    let end = place.read()[0];
    assert_eq!(end.state, NativeCrowdState::Stands, "{end:?} {told:?}");
    assert!((end.position.y - after).abs() < 0.01, "{end:?}");
    (told.expect("told to leap"), landed.expect("landed"))
}

fn on_ledge(id: u64, y: f32, z: f32, leaps: bool) -> NativeCrowdBody {
    let mut body = NativeCrowdBody {
        grid_id: 2,
        leaps,
        ..body(id, 3.0, z)
    };
    body.position.y = y;
    body
}

fn steered(before: f32, after: f32) -> (NativeCrowdWalker, [f32; 3]) {
    let (mut place, gravity) = ledge(before, after);
    let body = NativeCrowdBody {
        mover: NativeCrowdMover::Steered,
        ..on_ledge(1, before, 3.0, true)
    };
    let mut goal = go(1, 10.0, 3.0);
    goal.point.y = after;
    place.set(&[body], &[goal]);
    steer(&mut place, before, after, gravity)
}

#[test]
fn a_steered_one_jumps_up_a_ledge_as_it_is_told() {
    let (told, landed) = steered(0.5, 1.5);
    // It rises first, beside the ledge.
    assert!(told.velocity.y > 4.0 && told.velocity.x == 0.0, "{told:?}");
    // On the edge of the ledge and not further in than the grid's cells there.
    assert!(
        landed[1] == 1.5 && (6.0..6.9).contains(&landed[0]),
        "{landed:?}"
    );
}

#[test]
fn a_steered_one_drops_as_it_is_told() {
    let (told, landed) = steered(2.0, 0.5);
    assert!(told.velocity.x > 0.5, "{told:?}");
    assert!(
        landed[1] == 0.5 && (6.0..7.2).contains(&landed[0]),
        "{landed:?}"
    );
}

#[test]
fn who_leaps_drops_off_a_ledge_and_who_does_not_has_no_way() {
    let (mut place, _) = ledge(2.0, 0.5);
    let mut goals = [go(1, 10.0, 1.0), go(2, 10.0, 3.0)];
    goals.iter_mut().for_each(|goal| goal.point.y = 0.5);
    place.set(
        &[on_ledge(1, 2.0, 1.0, true), on_ledge(2, 2.0, 3.0, false)],
        &goals,
    );
    let mut falls = 0.0f32;
    for _ in 0..60 * 12 {
        let all = place.run(1.0 / 60.0);
        falls = falls.min(all[0].velocity.y);
        assert_eq!(all[1].state, NativeCrowdState::NoWay);
    }
    let all = place.read();
    assert_eq!(all[0].state, NativeCrowdState::Stands, "{:?}", all[0]);
    assert!((all[0].position.y - 0.5).abs() < 0.01, "{:?}", all[0]);
    assert!(falls < -4.0, "{falls}");
}

/// Microseconds the walls of a cell by a statue of many triangles take.
#[test]
#[ignore = "a measurement"]
fn measure_walls_by_a_statue() {
    for sides in [16, 64, 256] {
        let mut faces = block([0.0, -0.5, 0.0], [6.0, 0.0, 6.0]).to_vec();
        let corner = |turn: usize, up: usize| {
            let (sin, cos) = (turn as f32 / sides as f32 * std::f32::consts::TAU).sin_cos();
            let wide = 0.4 + 0.1 * (up as f32 * 1.7).sin();
            [3.0 + wide * sin, up as f32 * 2.0 / 16.0, 3.0 + wide * cos]
        };
        for (turn, up) in (0..sides).flat_map(|turn| (0..16).map(move |up| (turn, up))) {
            faces.push([
                corner(turn, up),
                corner(turn + 1, up),
                corner(turn + 1, up + 1),
                corner(turn, up + 1),
            ]);
        }
        let (mut place, _) = laid(&faces, [6.0, 6.0], |config| {
            config.cell_size = 0.5;
            config.character.shape.radius = SLIM;
        });
        for id in 1..=12u64 {
            let (sin, cos) = (id as f32 / 12.0 * std::f32::consts::TAU).sin_cos();
            place.set(&[slim(id, [3.0 + 0.8 * sin, 3.0 + 0.8 * cos])], &[]);
        }
        let before = std::time::Instant::now();
        place.run(1.0 / 60.0);
        let first = before.elapsed().as_micros();
        let before = std::time::Instant::now();
        place.run(1.0 / 60.0);
        let then = before.elapsed().as_micros();
        eprintln!("STATUE {} triangles: {first} us, then {then}", sides * 32);
    }
}

/// How many seconds it takes until the first of `count` that cannot turn is
/// through a doorway. They stand left and right of it, close by the wall, and
/// further ones behind, and go for somebody on the other side.
fn through_a_doorway([cell, wide, shift]: [f32; 3], count: usize, jitter: f32) -> Option<f32> {
    let middle = 12.0 + shift;
    let mut faces = block([0.0, -0.5, 0.0], [24.0, 0.0, 24.0]).to_vec();
    faces.extend(block([0.0, 0.0, 11.6], [middle - wide * 0.5, 3.0, 12.0]));
    faces.extend(block([middle + wide * 0.5, 0.0, 11.6], [24.0, 3.0, 12.0]));
    let (mut place, _) = laid(&faces, [24.0, 24.0], |config| {
        config.cell_size = f64::from(cell);
    });
    let player = [middle, 10.08];
    let mut bodies = vec![NativeCrowdBody {
        mover: NativeCrowdMover::Product,
        radius: 0.35,
        ..slim(1, player)
    }];
    let mut goals = Vec::new();
    let stand = [
        [middle - 0.8 - jitter, 12.59],
        [middle + 1.1 - jitter, 12.59],
        [middle + jitter, 14.0],
        [middle - 1.6, 14.0 + jitter],
        [middle + 1.7, 14.3 - jitter],
    ];
    for (id, at) in (2..).zip(stand).take(count) {
        bodies.push(NativeCrowdBody {
            radius: 0.58,
            height: 0.86,
            speed: 3.0,
            room: 0.1,
            narrows: 1.0,
            acceleration: 30.0,
            ..slim(id, at)
        });
        goals.push(NativeCrowdGoal {
            distance: 0.05,
            whom: 1,
            at_full_speed: true,
            ..go(id, player[0], player[1])
        });
    }
    place.set(&bodies, &goals);
    (1..=600).find_map(|step| {
        let mut walkers = place.run(1.01 / 60.0).into_iter();
        let through = walkers.any(|one| one.id != 1 && one.position.z < 11.6);
        through.then_some(step as f32 / 60.0)
    })
}

#[test]
fn one_of_those_beside_a_free_doorway_goes_at_once() {
    // They stood there for seconds, each a little in the way of the other.
    for cell in [0.8, 0.5] {
        for wide in [1.3, 1.6] {
            for shift in [0.0, 0.4] {
                for count in [1, 2, 3, 5] {
                    for jitter in [0.05, 0.15, 0.25] {
                        let took = through_a_doorway([cell, wide, shift], count, jitter);
                        assert!(
                            took.is_some_and(|took| took < 0.9),
                            "{count} at a door {wide} m wide, cells {cell}, {shift}: {took:?}"
                        );
                    }
                }
            }
        }
    }
}

/// Where each of them is after every step.
type Fight = Vec<Vec<[f32; 2]>>;

/// How six wide ones pass one another at a doorway, each going in to bite somebody
/// behind it and out again: compare a change of the crowd with what was before (#13092).
#[test]
#[ignore = "a measurement"]
fn measure_a_fight_at_a_doorway() {
    const FIGHTS: u64 = 64;
    const STEPS: usize = 1200;
    const RATS: usize = 6;
    for (wide, thin, presses) in [1.3, 1.6, 2.4].into_iter().flat_map(|wide| {
        [(false, false), (true, false), (false, true), (true, true)]
            .map(|(thin, presses)| (wide, thin, presses))
    }) {
        let fights: Vec<_> = std::thread::scope(|scope| {
            let parts = [0, 1, 2, 3, 4, 5, 6, 7].map(|part| {
                let mine = (0..FIGHTS).filter(move |fight| fight % 8 == part);
                scope.spawn(move || {
                    mine.map(|fight| a_fight(fight, wide, thin, presses))
                        .collect::<Vec<_>>()
                })
            });
            (parts.into_iter())
                .flat_map(|part| part.join().unwrap())
                .collect()
        });
        let mean = |of: &dyn Fn(&Fight) -> f32| {
            let each: Vec<_> = fights.iter().map(of).collect();
            let mean = each.iter().sum::<f32>() / each.len() as f32;
            let off = each.iter().map(|one| (one - mean).powi(2)).sum::<f32>();
            (
                mean,
                (off / each.len() as f32).sqrt() / (each.len() as f32).sqrt(),
            )
        };
        let gap = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let pairs = || (0..RATS).flat_map(|one| (0..one).map(move |other| (one, other)));
        // Who is nearer to the one they bite changes by half a metre.
        let swaps = mean(&|fight| {
            let swaps = pairs().map(|(one, other)| {
                let (mut first, mut swaps) = (0.0, 0);
                for at in fight {
                    let ahead = at[one][1] - at[other][1];
                    if ahead.abs() > 0.5 && ahead.signum() != first {
                        swaps += usize::from(first != 0.0);
                        first = ahead.signum();
                    }
                }
                swaps
            });
            swaps.sum::<usize>() as f32
        });
        let near = mean(&|fight| {
            let near = pairs().map(|(one, other)| {
                let gaps = fight.iter().map(|at| gap(at[one], at[other]));
                gaps.fold(f32::INFINITY, f32::min)
            });
            near.sum::<f32>() / pairs().count() as f32
        });
        let still = mean(&|fight| {
            let still = fight.windows(2).flat_map(|at| {
                (0..RATS)
                    .map(move |rat| f32::from(u8::from(gap(at[0][rat], at[1][rat]) < 0.2 / 60.0)))
            });
            still.sum::<f32>() / ((STEPS - 1) * RATS) as f32 * 100.0
        });
        // The same number for the same steps, so that versions compare.
        let marks = fights.iter().map(|fight| {
            let bits = fight.iter().flatten().flatten().map(|at| at.to_bits());
            bits.fold(7u32, |mark, bits| mark.rotate_left(5) ^ bits)
        });
        println!(
            "FIGHT {wide} m thin {thin} presses {presses}: {:.1} swaps +- {:.1}, {:.3} m apart at the nearest +- {:.3}, still {:.1} % +- {:.1}",
            swaps.0, swaps.1, near.0, near.1, still.0, still.1
        );
        println!(
            "MARKS {wide}/{thin}/{presses} {:08x?}",
            marks.collect::<Vec<_>>()
        );
    }
}

/// A fight of six at a doorway: they press on, or bite and go out again by turns.
fn a_fight(seed: u64, wide: f32, thin: bool, presses: bool) -> Fight {
    let middle = 12.0 + (seed % 4) as f32 * 0.2;
    let mut faces = block([0.0, -0.5, 0.0], [24.0, 0.0, 24.0]).to_vec();
    let back = if thin { 11.95 } else { 11.6 };
    faces.extend(block([0.0, 0.0, back], [middle - wide * 0.5, 3.0, 12.0]));
    faces.extend(block([middle + wide * 0.5, 0.0, back], [24.0, 3.0, 12.0]));
    let (mut place, _) = laid(&faces, [24.0, 24.0], |config| {
        config.cell_size = 0.8;
        config.character.shape.radius = 0.25;
    });
    let mut random = DotNetRandom::new(seed as i32 + 40);
    let player = [middle, 9.6];
    let mut bodies = vec![NativeCrowdBody {
        mover: NativeCrowdMover::Product,
        radius: 0.35,
        ..slim(1, player)
    }];
    let mut outside = |id: u64| {
        let row = (id % 2) as f32;
        let across = (id / 2) as f32 * 1.4 - 2.8;
        [
            middle + across + random.between(-0.1, 0.1),
            13.4 + row * 1.4 + random.between(-0.1, 0.1),
        ]
    };
    let rats: Vec<_> = (2..8).map(|id| (id, outside(id))).collect();
    let bites = |id: u64| NativeCrowdGoal {
        distance: if presses { 0.05 } else { 0.3 },
        whom: 1,
        at_full_speed: true,
        ..go(id, player[0], player[1] + if presses { 0.0 } else { 0.9 })
    };
    bodies.extend(rats.iter().map(|(id, at)| NativeCrowdBody {
        radius: 0.58,
        height: 0.86,
        speed: 3.0,
        room: 0.1,
        narrows: 0.9,
        acceleration: 30.0,
        ..slim(*id, *at)
    }));
    let goals: Vec<_> = rats.iter().map(|(id, _)| bites(*id)).collect();
    place.set(&bodies, &goals);
    let mut waits = [0; 6];
    let mut inside = [true; 6];
    let steps = (0..1200).map(|_| {
        let walkers = place.run(1.01 / 60.0);
        let mut goals = Vec::new();
        for (rat, (id, home)) in rats.iter().enumerate() {
            let walker = walkers.iter().find(|walker| walker.id == *id).unwrap();
            if walker.state == NativeCrowdState::Stands {
                waits[rat] += 1;
            }
            if waits[rat] > 30 && !presses {
                waits[rat] = 0;
                inside[rat] = !inside[rat];
                goals.push(match inside[rat] {
                    true => bites(*id),
                    false => go(*id, home[0], home[1]),
                });
            }
        }
        if !goals.is_empty() {
            place.set(&[], &goals);
        }
        let at = (2..8).map(|id| walkers.iter().find(|walker| walker.id == id).unwrap());
        at.map(|walker| [walker.position.x, walker.position.z])
            .collect()
    });
    steps.collect()
}

/// What six wide ones do who wait before a shut door until it opens, and then go
/// through to strike somebody behind it, over many fights.
struct Waits {
    /// Changes in a fight of which of two is nearer to the one they strike, while
    /// they are side by side.
    swaps: [f32; 2],
    /// Metres between two of them at the nearest.
    near: [f32; 2],
    /// Of a hundred steps, those in which one stands still.
    still: [f32; 2],
}

/// Those of 384 fights, each with the standard error of 64 fights.
const WAITS: Waits = Waits {
    swaps: [9.14, 0.31],
    near: [1.326, 0.008],
    still: [30.7, 0.9],
};

impl Waits {
    /// Fights by their seeds. While the six wait, one after another tries a place
    /// beside the others, as Rusty Worlds' rats do. Each fight begins differently: 32
    /// that all began alike once told of a quarter fewer changes of place, and it was
    /// one rat that stood half a metre further on as the door opened (#13286).
    fn of(seeds: std::ops::Range<u64>) -> Self {
        let fights: Vec<_> = std::thread::scope(|scope| {
            let parts = [0, 1, 2, 3, 4, 5, 6, 7].map(|lane| {
                let mine = seeds.clone().filter(move |seed| seed % 8 == lane);
                scope.spawn(move || {
                    let said = |seed| {
                        let (player, fight) = a_wait_before_a_door(seed);
                        said_of(player, &fight)
                    };
                    mine.map(said).collect::<Vec<_>>()
                })
            });
            (parts.into_iter())
                .flat_map(|part| part.join().unwrap())
                .collect()
        });
        let count = fights.len() as f32;
        let [swaps, near, still] = [0, 1, 2].map(|which| {
            let mean = fights.iter().map(|said| said[which]).sum::<f32>() / count;
            let off = fights.iter().map(|said| (said[which] - mean).powi(2));
            [mean, (off.sum::<f32>() / count).sqrt() / count.sqrt()]
        });
        Self { swaps, near, still }
    }

    /// Whether they squeeze past one another as in [`WAITS`]. The bounds are half of
    /// what Rusty Worlds reported as a fault: a quarter fewer changes of place, and
    /// middles that come 13 cm less near.
    fn as_before(&self) -> bool {
        (self.swaps[0] / WAITS.swaps[0] - 1.0).abs() < 0.13
            && (self.near[0] - WAITS.near[0]).abs() < 0.065
    }
}

impl std::fmt::Display for Waits {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { swaps, near, still } = self;
        write!(
            to,
            "{:.2} swaps +- {:.2}, {:.3} m at the nearest +- {:.3}, still {:.1} % +- {:.1}",
            swaps[0], swaps[1], near[0], near[1], still[0], still[1]
        )
    }
}

/// A change of the crowd that is meant to alter this measures 384 fights again, by
/// `measure_a_wait_before_a_door`, and puts what they give into [`WAITS`].
#[test]
fn wide_ones_squeeze_past_one_another_at_a_door_as_before() {
    let waits = Waits::of(0..64);
    assert!(waits.as_before(), "{waits}, and before {WAITS}");
    // What was reported would not pass.
    let fewer = [waits.swaps[0] * (6.4 / 8.6), waits.swaps[1]];
    let wider = [waits.near[0] + 0.13, waits.near[1]];
    assert!(!Waits {
        swaps: fewer,
        ..waits
    }
    .as_before());
    assert!(!Waits {
        near: wider,
        ..waits
    }
    .as_before());
}

#[test]
#[ignore = "a measurement"]
fn measure_a_wait_before_a_door() {
    for part in 0..6 {
        println!("WAIT {part}: {}", Waits::of(part * 64..(part + 1) * 64));
    }
    println!("WAIT all: {}", Waits::of(0..384));
}

/// The changes of place, nearest metres and still steps of one fight, as [`Waits`]
/// has them.
fn said_of(player: [f32; 2], fight: &Fight) -> [f32; 3] {
    let gap = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let (mut swaps, mut near, mut still) = (0, 0.0, 0);
    let count = fight[0].len();
    for one in 0..count {
        for other in 0..one {
            let mut first = 0.0;
            for at in fight {
                let ahead = gap(at[one], player) - gap(at[other], player);
                if ahead.abs() > 0.3 && ahead.signum() != first {
                    swaps += usize::from(first != 0.0 && gap(at[one], at[other]) < 1.8);
                    first = ahead.signum();
                }
            }
            let gaps = fight.iter().map(|at| gap(at[one], at[other]));
            near += gaps.fold(f32::INFINITY, f32::min);
        }
        let steps = fight.windows(2);
        still += steps
            .filter(|at| gap(at[0][one], at[1][one]) < 0.005)
            .count();
    }
    let pairs = (count * (count - 1) / 2) as f32;
    let steps = ((fight.len() - 1) * count) as f32;
    [swaps as f32, near / pairs, still as f32 / steps * 100.0]
}

/// Where the one they strike is, and where the six are in the fifteen seconds after
/// the door opens.
fn a_wait_before_a_door(seed: u64) -> ([f32; 2], Fight) {
    let mut random = DotNetRandom::new(seed as i32 + 900);
    let middle = 12.0 + random.between(-0.4, 0.4);
    let mut faces = block([0.0, -0.5, 0.0], [24.0, 0.0, 24.0]).to_vec();
    faces.extend(block([0.0, 0.0, 11.6], [middle - 0.8, 3.0, 12.0]));
    faces.extend(block([middle + 0.8, 0.0, 11.6], [24.0, 3.0, 12.0]));
    let (mut place, _) = laid(&faces, [24.0, 24.0], |config| {
        config.cell_size = 0.8;
        config.character.shape.radius = 0.25;
    });
    let door = NativeNavigationArea {
        id: 1,
        min: at(middle - 1.0, 11.5),
        max: NativeVec3 {
            y: 3.0,
            ..at(middle + 1.0, 12.1)
        },
        ..Default::default()
    };
    place.set_areas(2, &[door], &[]);
    let player = [middle, 4.3];
    let before = [middle, 12.75];
    let strikes = |id: u64, at: [f32; 2]| NativeCrowdGoal {
        distance: 0.05,
        whom: 1,
        at_full_speed: true,
        ..go(id, at[0], at[1])
    };
    let mut bodies = vec![NativeCrowdBody {
        mover: NativeCrowdMover::Product,
        radius: 0.35,
        ..slim(1, player)
    }];
    bodies.extend((0..6).map(|rat| NativeCrowdBody {
        radius: 0.58,
        height: 0.86,
        speed: 3.0,
        room: 0.1,
        narrows: 0.9,
        acceleration: 30.0,
        ..slim(
            rat + 2,
            [
                middle + (rat % 3) as f32 * 2.2 - 2.2 + random.between(-0.5, 0.5),
                15.0 + (rat / 3) as f32 * 3.0 + random.between(-0.8, 0.8),
            ],
        )
    }));
    let goals: Vec<_> = (2..8).map(|id| strikes(id, before)).collect();
    place.set(&bodies, &goals);
    place.run(200.5 / 60.0);
    for _ in 0..4 {
        let rat = 2 + random.between(0.0, 5.99) as u64;
        let to = [
            before[0] + random.between(-2.2, 2.2),
            before[1] + random.between(-0.1, 1.2),
        ];
        place.set(&[], &[strikes(rat, to)]);
        place.run(random.between(12.0, 40.0) / 60.0);
    }
    place.set_areas(2, &[], &[1]);
    let goals: Vec<_> = (2..8).map(|id| strikes(id, player)).collect();
    place.set(&[], &goals);
    let steps = (0..900).map(|_| {
        let walkers = place.run(1.01 / 60.0);
        let at = (2..8).map(|id| walkers.iter().find(|walker| walker.id == id).unwrap());
        at.map(|walker| [walker.position.x, walker.position.z])
            .collect()
    });
    (player, steps.collect())
}

impl Place {
    fn set_areas(&mut self, grid_id: u64, areas: &[NativeNavigationArea], removed: &[u64]) {
        self.call(|place, api| {
            let request = NativeNavigationAreasRequest {
                session: place.session,
                areas: areas.as_ptr(),
                areas_len: areas.len(),
                removed: removed.as_ptr(),
                removed_len: removed.len(),
                grid_id,
            };
            ask!(api.spatial, set_navigation_areas, &request);
        });
    }

    fn set_ignored_areas(&mut self, id: u64, areas: &[u64]) {
        self.call(|place, api| {
            let request = NativeCrowdIgnoredAreasRequest {
                crowd: place.crowd,
                id,
                areas: areas.as_ptr(),
                areas_len: areas.len(),
            };
            ask!(api.crowd, set_ignored_areas, &request);
        });
    }
}

#[test]
fn crowd_bodies_can_leave_out_dear_and_closed_navigation_areas() {
    // 16 m × 10 m floor with a physical divider wall at x = 3..13 m, z = 3..6 m:
    // straight top corridor z = 6..10 m, longer bottom detour z = 0..3 m.
    let mut faces = block([0.0, -0.5, 0.0], [16.0, 0.0, 10.0]).to_vec();
    faces.extend(block([3.0, 0.0, 3.0], [13.0, 2.5, 6.0]));
    let (mut place, _) = laid(&faces, [16.0, 10.0], |config| {
        config.cell_size = 0.5;
        config.character.shape.radius = SLIM;
    });
    const GRID: u64 = 2;

    const AREA: u64 = 21;
    const OTHER: u64 = 22;
    let zone = |id: u64, kind: NativeNavigationAreaKind, cost: u64| NativeNavigationArea {
        id,
        min: NativeVec3 {
            x: 6.0,
            y: -0.5,
            z: 6.0,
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

    for (label, area) in [
        ("dear", zone(AREA, NativeNavigationAreaKind::Dear, 20)),
        ("closed", zone(AREA, NativeNavigationAreaKind::Closed, 1)),
    ] {
        place.set_areas(GRID, &[area], &[AREA, OTHER]);
        place.remove(&[1, 2]);
        place.set(
            &[slim(1, [1.5, 8.2]), slim(2, [1.5, 7.4])],
            &[go(1, 14.5, 8.0), go(2, 14.5, 8.0)],
        );
        place.set_ignored_areas(1, &[AREA]);

        // Advance in 0.25 s slices so we observe their actual trajectories and
        // separation while both walk.
        let (mut min_z_1, mut min_z_2, mut min_gap) = (f32::INFINITY, f32::INFINITY, f32::INFINITY);
        for _ in 0..100 {
            let walkers = place.run(0.25);
            let w1 = walkers.iter().find(|w| w.id == 1).unwrap();
            let w2 = walkers.iter().find(|w| w.id == 2).unwrap();
            min_z_1 = min_z_1.min(w1.position.z);
            min_z_2 = min_z_2.min(w2.position.z);
            let gap = (w1.position.x - w2.position.x).hypot(w1.position.z - w2.position.z);
            min_gap = min_gap.min(gap);
        }
        let end = place.read();
        let w1 = end.iter().find(|w| w.id == 1).unwrap();
        let w2 = end.iter().find(|w| w.id == 2).unwrap();
        assert_eq!(w1.state, NativeCrowdState::Stands, "{label}: {w1:?}");
        assert_eq!(w2.state, NativeCrowdState::Stands, "{label}: {w2:?}");
        assert!(
            (w1.position.x - 14.5).hypot(w1.position.z - 8.0) < 1.2,
            "{label}: {w1:?}"
        );
        assert!(
            (w2.position.x - 14.5).hypot(w2.position.z - 8.0) < 1.2,
            "{label}: {w2:?}"
        );
        assert!(
            min_z_1 > 5.8,
            "{label}: ignored walker detoured (z={min_z_1})"
        );
        assert!(
            min_z_2 < 3.0,
            "{label}: default walker did not detour (z={min_z_2})"
        );
        assert!(
            min_gap > 0.48,
            "{label}: bodies clipped (min_gap={min_gap})"
        );

        // Head-on on the shared corridor: both make way for each other.
        place.remove(&[1, 2]);
        place.set(
            &[slim(1, [1.5, 8.0]), slim(2, [4.8, 8.0])],
            &[go(1, 14.5, 8.0), go(2, 1.5, 8.0)],
        );
        place.set_ignored_areas(1, &[AREA]);
        let (mut min_gap, mut max_lateral) = (f32::INFINITY, 0.0f32);
        for _ in 0..80 {
            let walkers = place.run(0.2);
            let w1 = walkers.iter().find(|w| w.id == 1).unwrap();
            let w2 = walkers.iter().find(|w| w.id == 2).unwrap();
            let gap = (w1.position.x - w2.position.x).hypot(w1.position.z - w2.position.z);
            min_gap = min_gap.min(gap);
            max_lateral = max_lateral
                .max((w1.position.z - 8.0).abs())
                .max((w2.position.z - 8.0).abs());
        }
        let end = place.read();
        let w1 = end.iter().find(|w| w.id == 1).unwrap();
        let w2 = end.iter().find(|w| w.id == 2).unwrap();
        assert_eq!(
            w1.state,
            NativeCrowdState::Stands,
            "{label} head-on: {w1:?}"
        );
        assert_eq!(
            w2.state,
            NativeCrowdState::Stands,
            "{label} head-on: {w2:?}"
        );
        assert!(
            min_gap > 0.5 && max_lateral > 0.2,
            "{label} head-on: min_gap={min_gap}, max_lateral={max_lateral}"
        );
    }

    // Waiting before a sealed Closed area, then beginning to leave it out
    // (including an overlapping second Closed area).
    let faces = block([0.0, -0.5, 0.0], [16.0, 0.0, 4.0]).to_vec();
    let (mut corridor, _) = laid(&faces, [16.0, 4.0], |config| {
        config.cell_size = 0.5;
        config.character.shape.radius = SLIM;
    });
    let seal = |id: u64| NativeNavigationArea {
        id,
        min: NativeVec3 {
            x: 6.0,
            y: -0.5,
            z: 0.0,
        },
        max: NativeVec3 {
            x: 10.0,
            y: 2.0,
            z: 4.0,
        },
        kind: NativeNavigationAreaKind::Closed,
        traversal_cost: 1,
        ..Default::default()
    };
    corridor.set_areas(GRID, &[seal(AREA), seal(OTHER)], &[]);
    corridor.set(&[slim(1, [2.0, 2.0])], &[go(1, 14.0, 2.0)]);

    let waiting = corridor.run(2.5);
    assert_eq!(waiting[0].state, NativeCrowdState::NoWay, "{waiting:?}");
    assert!(waiting[0].position.x < 6.0, "{waiting:?}");

    // Leaving out only one of the two overlapping Closed areas still blocks it.
    corridor.set_ignored_areas(1, &[AREA]);
    let still_waiting = corridor.run(2.0);
    assert_eq!(
        still_waiting[0].state,
        NativeCrowdState::NoWay,
        "{still_waiting:?}"
    );
    assert!(still_waiting[0].position.x < 6.0, "{still_waiting:?}");

    // Leaving out both lets the waiting body walk straight through to its goal.
    corridor.set_ignored_areas(1, &[AREA, OTHER]);
    let arrived = corridor.run(14.0);
    assert_eq!(arrived[0].state, NativeCrowdState::Stands, "{arrived:?}");
    assert!(
        (arrived[0].position.x - 14.0).hypot(arrived[0].position.z - 2.0) < 0.5,
        "{arrived:?}"
    );
}

#[test]
fn an_ignoring_walker_follows_traversal_row_changes_beneath_a_closed_area() {
    let mut place = Place::new();
    // Replace grid 1 with a single 1-cell-wide corridor (16 × 1, 1 m cells).
    place.call(|place, api| {
        let cells: Vec<_> = (0..16i64)
            .map(|x| NativePlanarNavCell { x, y: 0, z: 0 })
            .collect();
        let request = NativeNavigationReplaceRequest {
            session: place.session,
            config: NativePlanarNavConfig {
                grid_id: 1,
                cell_size: 1.0,
                chunk_size: 16,
                max_step_cells: 1,
                steps: NativeNavigationSteps::Straight,
            },
            cells: cells.as_ptr(),
            cells_len: cells.len(),
            edges: std::ptr::null(),
            edges_len: 0,
        };
        let mut receipt = NativeNavigationReplaceReceipt::default();
        ask!(api.spatial, replace_navigation, &request, &mut receipt);
    });

    const AREA: u64 = 41;
    let closed_area = NativeNavigationArea {
        id: AREA,
        min: NativeVec3 {
            x: 6.0,
            y: -1.0,
            z: 0.0,
        },
        max: NativeVec3 {
            x: 10.0,
            y: 2.0,
            z: 1.0,
        },
        kind: NativeNavigationAreaKind::Closed,
        traversal_cost: 1,
        ..Default::default()
    };
    place.set_areas(1, &[closed_area], &[]);

    let b1 = NativeCrowdBody {
        grid_id: 1,
        ..body(1, 1.5, 0.5)
    };
    let b2 = NativeCrowdBody {
        grid_id: 1,
        ..body(2, 2.5, 0.5)
    };
    place.set(&[b1, b2], &[go(1, 14.5, 0.5), go(2, 14.5, 0.5)]);
    place.set_ignored_areas(1, &[AREA]);

    // Body 1 walks through the ignored Closed area; body 2 stays NoWay.
    let walkers = place.run(14.0);
    let w1 = walkers.iter().find(|w| w.id == 1).unwrap();
    let w2 = walkers.iter().find(|w| w.id == 2).unwrap();
    assert_eq!(w1.state, NativeCrowdState::Stands, "{w1:?}");
    assert!(w1.position.x > 13.5, "{w1:?}");
    assert_eq!(w2.state, NativeCrowdState::NoWay, "{w2:?}");
    assert!(w2.position.x < 6.0, "{w2:?}");

    // Put body 1 back at the start and close an underlying cell (x = 8) beneath
    // the Closed area via ReplaceNavigationTraversal. Default costs and area
    // list stay identical, so the refresh must still detect base_cost changed.
    place.put(1, [1.5, 0.5]);
    place.call(|place, api| {
        let cell = NativeNavigationTraversalCell {
            cell: NativePlanarNavCell { x: 8, y: 0, z: 0 },
            allowed: false,
            traversal_cost: 1,
        };
        let request = NativeNavigationTraversalReplaceRequest {
            session: place.session,
            grid_id: 1,
            cells: &cell,
            cells_len: 1,
        };
        let mut receipt = NativeNavigationTraversalReplaceReceipt::default();
        ask!(
            api.spatial,
            replace_navigation_traversal,
            &request,
            &mut receipt
        );
    });
    let blocked = place.run(2.5);
    let w1 = blocked.iter().find(|w| w.id == 1).unwrap();
    let w2 = blocked.iter().find(|w| w.id == 2).unwrap();
    assert_eq!(w1.state, NativeCrowdState::NoWay, "{w1:?}");
    assert!(w1.position.x < 8.0, "{w1:?}");
    assert_eq!(w2.state, NativeCrowdState::NoWay, "{w2:?}");
    assert!(w2.position.x < 6.0, "{w2:?}");

    // Removing the underlying row closure reopens the ignoring walker's route
    // while the default route remains Closed.
    place.call(|place, api| {
        let request = NativeNavigationTraversalReplaceRequest {
            session: place.session,
            grid_id: 1,
            cells: std::ptr::null(),
            cells_len: 0,
        };
        let mut receipt = NativeNavigationTraversalReplaceReceipt::default();
        ask!(
            api.spatial,
            replace_navigation_traversal,
            &request,
            &mut receipt
        );
    });
    let reopened = place.run(15.0);
    let w1 = reopened.iter().find(|w| w.id == 1).unwrap();
    let w2 = reopened.iter().find(|w| w.id == 2).unwrap();
    assert_eq!(w1.state, NativeCrowdState::Stands, "{w1:?}");
    assert!(w1.position.x > 13.5, "{w1:?}");
    assert_eq!(w2.state, NativeCrowdState::NoWay, "{w2:?}");
    assert!(w2.position.x < 6.0, "{w2:?}");
}

/// A press on both sides of a door that a solid shuts: the solid goes, and comes back.
/// For each stretch of time the fastest step in m/s, and the nearest a middle comes to
/// the wall that stays.
#[test]
#[ignore = "a measurement"]
fn measure_a_press_at_a_door_that_opens() {
    const RUNS: u64 = 48;
    let cases = [0.25, 0.5].into_iter().flat_map(|cell| {
        [0.05f32, 0.2].into_iter().flat_map(move |half| {
            [1.0f32, 1.25, 1.5]
                .into_iter()
                .flat_map(move |wide| [24usize, 40].map(|many| (cell, half, wide, many)))
        })
    });
    for (cell, half, wide, many) in cases {
        let runs: Vec<[[f32; 2]; 4]> = std::thread::scope(|scope| {
            let parts = [0, 1, 2, 3, 4, 5, 6, 7].map(|part| {
                scope.spawn(move || {
                    (0..RUNS)
                        .filter(|run| run % 8 == part)
                        .map(|run| a_press(run, cell, half, wide, many))
                        .collect::<Vec<_>>()
                })
            });
            parts
                .into_iter()
                .flat_map(|part| part.join().unwrap())
                .collect()
        });
        let said: Vec<String> = ["shut", "opens", "shuts", "opens again"]
            .iter()
            .enumerate()
            .map(|(at, name)| {
                let worst = runs.iter().map(|run| run[at][0]).fold(0.0, f32::max);
                let mean = runs.iter().map(|run| run[at][0]).sum::<f32>() / RUNS as f32;
                let near = runs
                    .iter()
                    .map(|run| run[at][1])
                    .fold(f32::INFINITY, f32::min);
                let nears = runs.iter().map(|run| run[at][1]).sum::<f32>() / RUNS as f32;
                format!("{name} {worst:.2} ({mean:.2}) m/s {near:.3} ({nears:.3}) m")
            })
            .collect();
        println!(
            "PRESS cell {cell} wall {} door {wide} of {many}: {}",
            half * 2.0,
            said.join("; ")
        );
    }
}

fn a_press(seed: u64, cell: f64, half: f32, wide: f32, many: usize) -> [[f32; 2]; 4] {
    const LONG: f32 = 12.0;
    let mut random = DotNetRandom::new(seed as i32 + 90);
    let middle = [
        6.0 + random.between(-0.25, 0.25),
        6.0 + random.between(-0.25, 0.25),
    ];
    let walls = [
        [0.0, middle[0] - wide * 0.5],
        [middle[0] + wide * 0.5, LONG],
    ];
    let mut faces = block([0.0, -0.5, 0.0], [LONG, 0.0, LONG]).to_vec();
    for [low, high] in walls {
        faces.extend(block(
            [low, 0.0, middle[1] - half],
            [high, 2.5, middle[1] + half],
        ));
    }
    let (mut place, _) = laid(&faces, [LONG, LONG], |config| {
        config.cell_size = cell;
        config.diagonal_neighbors = true;
        config.character.shape.radius = 0.3;
    });
    let door = NativeNavigationArea {
        id: 1,
        min: at(walls[0][1], middle[1] - half),
        max: NativeVec3 {
            y: 2.0,
            ..at(walls[1][0], middle[1] + half)
        },
        kind: NativeNavigationAreaKind::Solid,
        ..Default::default()
    };
    place.set_areas(2, &[door], &[]);
    let side = |id: u64| if id.is_multiple_of(2) { 1.0f32 } else { -1.0 };
    let bodies: Vec<_> = (1..=many as u64)
        .map(|id| {
            let (row, column) = ((id - 1) / 2 / 5, (id - 1) / 2 % 5);
            let x = middle[0] + (column as f32 - 2.0) * 0.7 + random.between(-0.04, 0.04);
            let z = middle[1] + side(id) * (0.8 + row as f32 * 0.7 + random.between(-0.04, 0.04));
            body(id, x, z)
        })
        .collect();
    let goals = |across: f32, far: f32| -> Vec<_> {
        bodies
            .iter()
            .map(|one| NativeCrowdGoal {
                distance: 0.05,
                at_full_speed: true,
                ..go(one.id, middle[0], middle[1] + side(one.id) * across * far)
            })
            .collect()
    };
    place.set(&bodies, &goals(1.0, half + 0.35));
    place.run(3.0);
    let mut was = place.read();
    let mut watch = |place: &mut Place, seconds: f32| {
        let (mut fast, mut near) = (0.0f32, f32::INFINITY);
        for _ in 0..(seconds * 60.0) as u32 {
            let now = place.run(1.0 / 60.0);
            for (one, was) in now.iter().zip(&was) {
                let [x, z] = [one.position.x, one.position.z];
                fast = fast.max((x - was.position.x).hypot(z - was.position.z) * 60.0);
                for [low, high] in walls {
                    let off = [
                        (low - x).max(x - high).max(0.0),
                        ((z - middle[1]).abs() - half).max(0.0),
                    ];
                    near = near.min(off[0].hypot(off[1]));
                }
            }
            was = now;
        }
        [fast, near]
    };
    let shut = watch(&mut place, 1.0);
    place.set_areas(2, &[], &[1]);
    place.set(&[], &goals(-1.0, 4.0));
    let opens = watch(&mut place, 5.0);
    place.set_areas(2, &[door], &[]);
    let shuts = watch(&mut place, 5.0);
    place.set_areas(2, &[], &[1]);
    [shut, opens, shuts, watch(&mut place, 5.0)]
}

/// A solid of `half` metres to each side of a point.
fn solid([x, z]: [f32; 2], [across, along]: [f32; 2]) -> NativeNavigationArea {
    NativeNavigationArea {
        id: 1,
        min: at(x - across, z - along),
        max: NativeVec3 {
            y: 2.0,
            ..at(x + across, z + along)
        },
        kind: NativeNavigationAreaKind::Solid,
        ..Default::default()
    }
}

/// How far a point is outside of such a solid, less than nothing inside.
fn outside([x, z]: [f32; 2], [across, along]: [f32; 2], one: &NativeCrowdWalker) -> f32 {
    let off = [
        (one.position.x - x).abs() - across,
        (one.position.z - z).abs() - along,
    ];
    let out = off[0].max(0.0).hypot(off[1].max(0.0));
    out + off[0].max(off[1]).min(0.0)
}

fn metres(one: &NativeCrowdWalker, was: &NativeCrowdWalker) -> f32 {
    (one.position.x - was.position.x).hypot(one.position.z - was.position.z)
}

/// The way of one for some steps, from where it is.
fn way(place: &mut Place, steps: u32) -> Vec<NativeCrowdWalker> {
    let was = place.read()[0];
    let after = (0..steps).map(|_| place.run(1.0 / 60.0)[0]);
    std::iter::once(was).chain(after).collect()
}

#[test]
fn who_a_solid_is_put_down_on_comes_out_of_it_at_a_pace_that_can_be_drawn() {
    const PACE: f32 = 2.8;
    let barrel = [0.3, 0.3];
    for (off, walks) in [
        ([0.1, 0.05], false),
        ([0.0, 0.0], false),
        ([0.1, 0.05], true),
    ] {
        let floor = block([0.0, -0.5, 0.0], [12.0, 0.0, 12.0]);
        let (mut place, _) = laid(&floor, [12.0, 12.0], |config| {
            config.cell_size = 0.25;
            config.character.shape.radius = 0.3;
        });
        let to = if walks { 10.0 } else { 6.0 };
        place.set(&[body(1, 6.0, 6.0)], &[go(1, to, 6.0)]);
        let one = place.run(0.5)[0].position;
        let on = [one.x + off[0], one.z + off[1]];
        place.set_areas(2, &[solid(on, barrel)], &[]);
        let went = way(&mut place, 60);
        for pair in went.windows(2) {
            assert!(metres(&pair[1], &pair[0]) * 60.0 < PACE + 0.01, "{pair:?}");
        }
        let there = &went[40..];
        assert!(
            there.iter().all(|one| outside(on, barrel, one) > 0.17),
            "{there:?}"
        );
        if !walks {
            // It did not keep that pace.
            assert!(metres(&there[0], &there[20]) < 0.01, "{there:?}");
        }
        // Who is put somewhere is there at once.
        place.put(1, [2.0, 2.0]);
        let one = place.run(1.0 / 60.0)[0];
        assert!(
            (one.position.x - 2.0).hypot(one.position.z - 2.0) < 0.05,
            "{one:?}"
        );
    }
}

#[test]
fn who_stands_beside_a_leaf_that_shuts_leaves_it_on_the_side_it_is_on() {
    const LEAF: [f32; 2] = [0.6, 0.05];
    for middle in [6.0f32, 6.06, 6.12, 6.18] {
        for cell in [0.25, 0.5] {
            for side in [-0.12f32, -0.08, 0.08, 0.12] {
                let mut faces = block([0.0, -0.5, 0.0], [12.0, 0.0, 12.0]).to_vec();
                for [low, high] in [[0.0, 5.4], [6.6, 12.0]] {
                    faces.extend(block(
                        [low, 0.0, middle - LEAF[1]],
                        [high, 2.5, middle + LEAF[1]],
                    ));
                }
                let (mut place, _) = laid(&faces, [12.0, 12.0], |config| {
                    config.cell_size = cell;
                    config.diagonal_neighbors = true;
                    config.character.shape.radius = 0.3;
                });
                place.set(&[body(1, 6.0, middle + side)], &[]);
                place.run(0.2);
                place.set_areas(2, &[solid([6.0, middle], LEAF)], &[]);
                for one in way(&mut place, 60) {
                    let off = one.position.z - middle;
                    assert!(
                        off * side > 0.0,
                        "{side} by {middle}, cells {cell}: {one:?}"
                    );
                }
                let off = place.read()[0].position.z - middle;
                assert!(off.abs() > 0.2, "{side} by {middle}, cells {cell}: {off}");
            }
        }
    }
}

#[test]
fn who_is_knocked_goes_on_faster_than_one_comes_out_of_a_solid() {
    let mut place = Place::new();
    place.set(&[body(1, 6.0, 6.0)], &[]);
    place.run(0.2);
    let to = NativeCrowdPlace {
        id: 1,
        position: at(6.0, 6.0),
        velocity: at(6.0, 0.0),
        yaw_radians: 0.0,
    };
    place.call(|place, api| {
        let request = NativeCrowdPlacesRequest {
            crowd: place.crowd,
            places: &to,
            places_len: 1,
        };
        ask!(api.crowd, place, &request);
    });
    let went = way(&mut place, 4);
    let fast = (went.windows(2)).map(|pair| metres(&pair[1], &pair[0]) * 60.0);
    assert!(fast.fold(0.0, f32::max) > 4.0, "{went:?}");
}

/// A barrel put down on people who stand or walk about, and a door shut on people who
/// come through it: the fastest step, how long somebody is still in there, and how many
/// leave a door on the side they were not on.
#[test]
#[ignore = "a measurement"]
fn measure_what_is_put_down_on_people() {
    const RUNS: u64 = 64;
    std::thread::scope(|scope| {
        for cell in [0.25, 0.5] {
            for half in [0.15f32, 0.3, 0.5, 1.0] {
                for (many, walks) in [(1usize, false), (1, true), (12, false), (12, true)] {
                    scope.spawn(move || {
                let (mut fast, mut long, mut deeper) = (0.0f32, 0.0f32, 0.0f32);
                for seed in 0..RUNS {
                    let mut random = DotNetRandom::new(seed as i32 + 7);
                    let floor = block([0.0, -0.5, 0.0], [12.0, 0.0, 12.0]);
                    let (mut place, _) = laid(&floor, [12.0, 12.0], |config| {
                        config.cell_size = cell;
                        config.diagonal_neighbors = true;
                        config.character.shape.radius = 0.3;
                    });
                    let bodies: Vec<_> = (0..many as u64)
                        .map(|id| {
                            let (x, z) = ((id % 4) as f32 * 0.7, (id / 4) as f32 * 0.7);
                            let off = [0; 2].map(|_| random.between(-0.2, 0.2));
                            body(id + 1, 5.0 + x + off[0], 5.0 + z + off[1])
                        })
                        .collect();
                    let to = |id: u64| match walks {
                        true => go(id, if id.is_multiple_of(2) { 1.0 } else { 11.0 }, 6.0),
                        false => go(
                            id,
                            bodies[id as usize - 1].position.x,
                            bodies[id as usize - 1].position.z,
                        ),
                    };
                    let goals: Vec<_> = bodies.iter().map(|one| to(one.id)).collect();
                    place.set(&bodies, &goals);
                    let mut was = place.run(0.5 + random.between(0.0, 0.5));
                    let on = was[seed as usize % many].position;
                    let on = [
                        on.x + random.between(-half, half),
                        on.z + random.between(-half, half),
                    ];
                    place.set_areas(2, &[solid(on, [half, half])], &[]);
                    let mut least = vec![f32::NEG_INFINITY; many];
                    for step in 1..=180 {
                        let now = place.run(1.0 / 60.0);
                        for (index, (one, was)) in now.iter().zip(&was).enumerate() {
                            fast = fast.max(metres(one, was) * 60.0);
                            let out = outside(on, [half, half], one);
                            // The grid's change counts after some steps.
                            if step > 8 && out < 0.17 {
                                long = long.max((step - 8) as f32 / 60.0);
                                deeper = deeper.max(least[index].min(0.17) - out);
                            }
                            if step > 8 {
                                least[index] = least[index].max(out);
                            }
                        }
                        was = now;
                    }
                }
                println!(
                    "PUT cell {cell} box {:.1} on {many} {}: {fast:.2} m/s, in there {long:.2} s, back in by {deeper:.3} m",
                    half * 2.0,
                    if walks { "who walk" } else { "who stand" },
                );
                });
                }
            }
            for thin in [0.05f32, 0.2] {
                scope.spawn(move || {
            let (mut fast, mut long, mut caught, mut across, mut far, mut beside) =
                (0.0f32, 0.0f32, 0, 0, 0.0f32, 0u32);
            for seed in 0..RUNS * 2 {
                let mut random = DotNetRandom::new(seed as i32 + 7);
                let middle = [6.0, 6.0].map(|at: f32| at + random.between(-0.25, 0.25));
                let mut faces = block([0.0, -0.5, 0.0], [12.0, 0.0, 12.0]).to_vec();
                for [low, high] in [[0.0, middle[0] - 0.6], [middle[0] + 0.6, 12.0]] {
                    faces.extend(block(
                        [low, 0.0, middle[1] - thin],
                        [high, 2.5, middle[1] + thin],
                    ));
                }
                let (mut place, _) = laid(&faces, [12.0, 12.0], |config| {
                    config.cell_size = cell;
                    config.diagonal_neighbors = true;
                    config.character.shape.radius = 0.3;
                });
                let side = |id: u64| if id.is_multiple_of(2) { 1.0f32 } else { -1.0 };
                let bodies: Vec<_> = (1..=8u64)
                    .map(|id| {
                        body(
                            id,
                            middle[0],
                            middle[1] + side(id) * (1.0 + id as f32 * 0.35),
                        )
                    })
                    .collect();
                let goals: Vec<_> = bodies
                    .iter()
                    .map(|one| go(one.id, middle[0], middle[1] - side(one.id) * 4.0))
                    .collect();
                place.set(&bodies, &goals);
                let mut was = place.run(1.0 + random.between(0.0, 3.0));
                place.set_areas(2, &[solid(middle, [0.6, thin])], &[]);
                let mut stood = was.clone();
                for step in 1..=180 {
                    let now = place.run(1.0 / 60.0);
                    for (one, was) in now.iter().zip(&was) {
                        fast = fast.max(metres(one, was) * 60.0);
                        if step > 8 && outside(middle, [0.6, thin], one) < 0.17 {
                            long = long.max((step - 8) as f32 / 60.0);
                        }
                    }
                    if step == 8 {
                        stood.clone_from(&now);
                    }
                    was = now;
                }
                for (one, stood) in was.iter().zip(&stood) {
                    let off = [one, stood].map(|one| one.position.z - middle[1]);
                    if outside(middle, [0.6, thin], stood) < 0.3 {
                        caught += 1;
                        if off[0] * off[1] < 0.0 {
                            beside += u32::from(off[1].abs() > thin);
                            across += 1;
                            far = far.max(off[1].abs());
                        }
                    }
                }
            }
            println!(
                "SHUT cell {cell} leaf {:.1}: {fast:.2} m/s, in there {long:.2} s, {caught} caught, {across} leave on the other side, from {far:.3} m off its middle at most, {beside} of them not in the leaf",
                thin * 2.0
            );
            });
            }
        }
    });
}
