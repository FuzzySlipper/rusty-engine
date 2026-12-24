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
                },
                cells: cells.as_ptr(),
                cells_len: cells.len(),
            };
            let mut receipt = NativeNavigationReplaceReceipt::default();
            ask!(api.spatial, replace_navigation, &request, &mut receipt);
            let request = NativeCrowdCreateRequest {
                session: place.session,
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

    fn run(&mut self, seconds: f32) -> Vec<NativeCrowdWalker> {
        for _ in 0..(seconds * 60.0) as u32 {
            self.step += 1;
            let facts = crate::ocean::tests::update(self.step, 1);
            self.services.begin_update_call(binding(), facts);
            self.services.finish_call().expect("a call");
        }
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
    place.call(|place, api| {
        let request = NativeWorldOriginPrepareRequest {
            session: place.session,
            target_cell_x: 100,
            target_cell_y: 3,
            target_cell_z: -40,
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

#[test]
fn who_leaps_drops_off_a_ledge_and_a_steered_one_is_told_to() {
    let mut place = Place::new();
    // Floor half a metre high, two metres to x = 6, and no stairs.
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
        let floor = |y: f32, from: f32, to: f32| {
            [[from, y, 0.0], [from, y, 6.0], [to, y, 6.0], [to, y, 0.0]]
        };
        face(floor(2.0, 0.0, 6.0));
        face(floor(0.5, 6.0, 12.0));
        face([
            [6.0, 0.5, 0.0],
            [6.0, 2.0, 0.0],
            [6.0, 2.0, 6.0],
            [6.0, 0.5, 6.0],
        ]);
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
    let config = NativeCollisionNavigationConfig {
        grid_id: 2,
        cell_size: 0.25,
        maximum_drop: 1.6,
        vertical_search_cells: 7,
        diagonal_neighbors: true,
        ..unsafe { config.assume_init() }
    };
    place.call(|place, api| {
        let request = NativeCollisionNavigationReplaceRequest {
            session: place.session,
            world_min: at(0.0, 0.0),
            world_max: NativeVec3 {
                x: 12.0,
                y: 5.0,
                z: 6.0,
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
    let up = |id: u64, z: f32, leaps: bool| {
        let mut body = NativeCrowdBody {
            grid_id: 2,
            leaps,
            ..body(id, 3.0, z)
        };
        body.position.y = 2.0;
        body
    };
    let steered = NativeCrowdBody {
        mover: NativeCrowdMover::Steered,
        ..up(3, 5.0, true)
    };
    let mut goals = [go(1, 10.0, 1.0), go(2, 10.0, 3.0), go(3, 10.0, 5.0)];
    goals.iter_mut().for_each(|goal| goal.point.y = 0.5);
    place.set(&[up(1, 1.0, true), up(2, 3.0, false), steered], &goals);
    let (mut falls, mut told) = (0.0f32, None);
    for _ in 0..60 * 12 {
        let all = place.run(1.0 / 60.0);
        falls = falls.min(all[0].velocity.y);
        assert_eq!(all[1].state, NativeCrowdState::NoWay);
        let steered = all[2];
        if steered.state == NativeCrowdState::Leaps {
            told.get_or_insert(steered);
            continue;
        }
        // Its own controller takes it along the floor.
        if told.is_none() {
            let step = |at: f32, velocity: f32| at + velocity / 60.0;
            let to = NativeCrowdPlace {
                id: 3,
                position: NativeVec3 {
                    x: step(steered.position.x, steered.velocity.x),
                    y: 2.0,
                    z: step(steered.position.z, steered.velocity.z),
                },
                velocity: steered.velocity,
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
    }
    let all = place.read();
    assert_eq!(all[0].state, NativeCrowdState::Stands, "{:?}", all[0]);
    assert!((all[0].position.y - 0.5).abs() < 0.01, "{:?}", all[0]);
    assert!(falls < -4.0, "{falls}");
    let told = told.expect("told to drop");
    assert!(told.position.x > 5.5 && told.velocity.x > 0.5, "{told:?}");
}
