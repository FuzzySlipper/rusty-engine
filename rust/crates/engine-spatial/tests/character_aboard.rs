//! A character aboard a ship in a storm (#12347): one body of many parts that
//! rolls, pitches, heaves and runs, with decks, a hatch, a hold and a house.

use std::f64::consts::TAU;
use std::sync::Arc;

use core_math::{Vec2, Vec3};
use engine_spatial::{
    CharacterControllerCommand, CharacterControllerConfig, CharacterControllerReceipt,
    CharacterControllerService, CharacterDynamics, CharacterMotion, CharacterMovementMode,
    CharacterMovementRequest, CharacterStepSubject, CharacterSurroundings, DynamicsBodyId,
    DynamicsBodyInput, DynamicsCompound, DynamicsConvex, DynamicsPart, DynamicsRayFilter,
    DynamicsShape, DynamicsSleep, DynamicsSolver, MaterialVoxel, SurfaceMeshOptions,
    VoxelCollisionScene,
};

const TICK: f64 = 1.0 / 60.0;
const SHIP: DynamicsBodyId = DynamicsBodyId(1);
const LEVEL: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

const DECK: f64 = 1.25;
const FLOOR: f64 = -2.0;
const RAIL: f64 = 2.2;
const COAMING: f64 = 0.45;
/// Half the width of the house.
const HOUSE: f64 = 1.9;
const HATCH: (f64, f64, f64) = (1.7, -5.0, 5.5);

/// How she moves: swings in radians and metres, each with its period.
#[derive(Clone, Copy)]
struct Sea {
    roll: f64,
    pitch: f64,
    yaw: f64,
    heave: f64,
    speed: f64,
}

const STORM: Sea = Sea {
    roll: 0.35,
    pitch: 0.12,
    yaw: 0.1,
    heave: 2.0,
    speed: 5.0,
};
const RUNS: Sea = Sea { speed: 5.0, ..CALM };
const CALM: Sea = Sea {
    roll: 0.0,
    pitch: 0.0,
    yaw: 0.0,
    heave: 0.0,
    speed: 0.0,
};

impl Sea {
    fn pose(self, time: f64) -> ([f64; 3], [f64; 4]) {
        // It builds up from nothing, so that a trial starts at rest.
        let up = (time / 3.0).min(1.0);
        let swing = |most: f64, seconds: f64| most * up * (TAU * time / seconds).sin();
        let turn = |axis: usize, angle: f64| {
            let mut turn = [0.0, 0.0, 0.0, (angle / 2.0).cos()];
            turn[axis] = (angle / 2.0).sin();
            turn
        };
        let turned = product(
            turn(1, swing(self.yaw, 23.0)),
            product(
                turn(0, swing(self.pitch, 6.1)),
                turn(2, swing(self.roll, 7.3)),
            ),
        );
        let on = self.speed * (time - 1.5 * (1.0 - (-time / 1.5).exp()));
        ([0.0, swing(self.heave, 8.0), on], turned)
    }
}

fn product(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let ([ax, ay, az, aw], [bx, by, bz, bw]) = (a, b);
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn turned(turn: [f64; 4], [x, y, z]: [f64; 3]) -> [f64; 3] {
    let [i, j, k, w] = turn;
    let [a, b, c, _] = product(product(turn, [x, y, z, 0.0]), [-i, -j, -k, w]);
    [a, b, c]
}

/// Half her beam inside her planks.
fn beam(y: f64, z: f64) -> f64 {
    let along = (z / 15.0).clamp(-1.0, 1.0);
    let end = if along > 0.0 { 0.1 } else { 0.75 };
    3.8 * (1.0 - (1.0 - end) * along * along) * (0.6 + 0.4 * (y + 2.0) / 4.2)
}

fn slab(center: [f64; 3], half_extents: [f64; 3]) -> DynamicsPart {
    DynamicsPart {
        translation: center,
        rotation: LEVEL,
        shape: DynamicsShape::Cuboid { half_extents },
    }
}

fn hull(points: &[[f64; 3]]) -> DynamicsPart {
    DynamicsPart {
        translation: [0.0; 3],
        rotation: LEVEL,
        shape: DynamicsShape::Convex(Arc::new(DynamicsConvex::of(points).unwrap())),
    }
}

/// The parts of the voyage's coaster that a character meets.
fn ship() -> Vec<DynamicsPart> {
    let mut parts = vec![slab([0.0, FLOOR - 0.1, 0.0], [3.0, 0.1, 15.0])];
    let deck = |from: f64, to: f64, inner: Option<f64>| {
        let mut strips = Vec::new();
        for side in if inner.is_some() {
            vec![-1.0, 1.0]
        } else {
            vec![1.0]
        } {
            let mut points = Vec::new();
            for station in 0..=8 {
                let z = from + (to - from) * f64::from(station) / 8.0;
                for y in [DECK, DECK - 0.12] {
                    let edge = beam(DECK, z);
                    points.push([side * edge, y, z]);
                    points.push([inner.map_or(-edge, |inner| side * inner), y, z]);
                }
            }
            strips.push(hull(&points));
        }
        strips
    };
    parts.extend(deck(-14.8, HATCH.1, None));
    parts.extend(deck(HATCH.1, HATCH.2, Some(HATCH.0)));
    parts.extend(deck(HATCH.2, 14.8, None));
    for side in [-1.0, 1.0] {
        for section in 0..12 {
            let (aft, fore) = (
                -15.0 + 2.5 * f64::from(section),
                -12.5 + 2.5 * f64::from(section),
            );
            let mut points = Vec::new();
            for z in [aft, fore] {
                for y in [FLOOR, RAIL] {
                    points.push([side * beam(y, z), y, z]);
                    points.push([side * (beam(y, z) + 0.2), y, z]);
                }
            }
            parts.push(hull(&points));
        }
        for rib in 0..12 {
            let z = -7.25 + 1.5 * f64::from(rib);
            let mut points = Vec::new();
            for y in [FLOOR, DECK - 0.12] {
                for z in [z - 0.09, z + 0.09] {
                    points.push([side * beam(y, z), y, z]);
                    points.push([side * (beam(y, z) - 0.14), y, z]);
                }
            }
            parts.push(hull(&points));
        }
        let (middle, reach) = ((HATCH.1 + HATCH.2) / 2.0, (HATCH.2 - HATCH.1) / 2.0);
        let (tall, at) = (0.285, DECK + COAMING - 0.285);
        parts.push(slab(
            [side * HATCH.0, at, middle],
            [0.06, tall, reach + 0.3],
        ));
        parts.push(slab(
            [0.0, at, middle + side * (reach + 0.25)],
            [HATCH.0, tall, 0.06],
        ));
        // The ladder's sides.
        parts.push(slab([side * 0.25, -0.15, 5.4], [0.035, 1.85, 0.035]));
        // The house, with its door to port.
        let doors = if side > 0.0 {
            vec![(-12.6, -11.7), (-10.8, -8.6)]
        } else {
            vec![(-12.6, -8.6)]
        };
        for (from, to) in doors {
            parts.push(slab(
                [side * HOUSE, DECK + 0.49, (from + to) / 2.0],
                [0.07, 0.49, (to - from) / 2.0],
            ));
        }
        parts.push(slab([side * HOUSE, 3.59, -10.6], [0.07, 0.16, 2.0]));
    }
    for z in [-12.6, -8.6] {
        parts.push(slab([0.0, DECK + 0.49, z], [HOUSE, 0.49, 0.07]));
    }
    for post in [-11.7, -10.8] {
        parts.push(slab([HOUSE, 2.5, post], [0.09, 1.25, 0.05]));
    }
    parts.push(slab([0.0, 3.8, -10.6], [HOUSE + 0.25, 0.06, 2.3]));
    parts
}

/// What a character does for a step.
#[derive(Clone, Copy, Default)]
struct Does {
    /// Across the ship and along her, 1 at full speed.
    walks: [f64; 2],
    jumps: bool,
    climbs: CharacterMovementRequest,
}

struct Aboard {
    scene: VoxelCollisionScene,
    solver: DynamicsSolver,
    service: CharacterControllerService,
    config: CharacterControllerConfig,
    sea: Sea,
    time: f64,
    position: Vec3,
    motion: CharacterMotion,
    sequence: u64,
}

impl Aboard {
    /// With the feet at a place in the ship.
    fn new(sea: Sea, feet: [f64; 3]) -> Self {
        let far = MaterialVoxel {
            address: [0, -4000, 0],
            material_slot: 1,
            state: 0,
        };
        let options = SurfaceMeshOptions::default();
        let scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            0.125,
            32,
            vec![far],
            options,
        )
        .unwrap();
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        let shape = DynamicsShape::Compound(Arc::new(DynamicsCompound::new(ship())));
        solver.insert_body(body(SHIP, shape, 200_000.0)).unwrap();
        let mut config = CharacterControllerConfig::responsive_fps();
        config.shape.radius = 0.25;
        config.ground.forward_speed = 3.1;
        config.ground.backward_speed = 3.1;
        config.ground.strafe_speed = 3.1;
        let up = config.shape.standing_height * 0.5 + config.shape.contact_skin;
        let [x, y, z] = feet.map(|value| value as f32);
        let position = Vec3::new(x, y + up, z);
        let mut aboard = Self {
            scene,
            solver,
            service: CharacterControllerService::default(),
            config,
            sea,
            time: 0.0,
            position,
            motion: CharacterMotion::at_rest(position.y),
            sequence: 0,
        };
        // Until the sea is as high as it gets.
        aboard.waits(4.0);
        aboard
    }

    fn tick(&mut self, does: Does) -> CharacterControllerReceipt {
        self.time += TICK;
        let pose = self.sea.pose(self.time);
        self.solver.set_body_kinematic(SHIP, Some(pose)).unwrap();
        self.solver.step(TICK, 1, &[]).unwrap();
        let [x, _, z] = turned(pose.1, [does.walks[0], 0.0, does.walks[1]]);
        self.step(CharacterControllerCommand {
            planar_intent: Vec2::new(0.0, x.hypot(z) as f32),
            heading_yaw_radians: (std::f64::consts::PI - x.atan2(z)) as f32,
            jump_pressed: does.jumps,
            movement: does.climbs,
            ..CharacterControllerCommand::idle(TICK as f32, self.sequence + 1)
        })
    }

    fn step(&mut self, command: CharacterControllerCommand) -> CharacterControllerReceipt {
        self.sequence += 1;
        let subject = CharacterStepSubject {
            position: self.position,
            motion: self.motion,
        };
        let surroundings = CharacterSurroundings {
            dynamics: Some(CharacterDynamics {
                solver: &self.solver,
                filter: DynamicsRayFilter::default(),
                solid_mass: 20.0,
            }),
            ..CharacterSurroundings::default()
        };
        let receipt = self
            .service
            .step(&self.scene, &self.config, subject, command, surroundings)
            .unwrap();
        self.position = receipt.position_after;
        self.motion = receipt.motion_after;
        receipt
    }

    fn waits(&mut self, seconds: f64) {
        for _ in 0..(seconds / TICK) as u32 {
            self.tick(Does::default());
        }
    }

    /// Where the feet are in the ship.
    fn feet(&self) -> [f64; 3] {
        let body = self.solver.body(SHIP).unwrap();
        let half = self.config.shape.standing_height * 0.5 + self.config.shape.contact_skin;
        let feet = [self.position.x, self.position.y - half, self.position.z].map(f64::from);
        let [i, j, k, w] = body.rotation;
        let away = std::array::from_fn(|axis| feet[axis] - body.translation[axis]);
        turned([-i, -j, -k, w], away)
    }

    fn walks_to(&mut self, to: [f64; 2]) {
        let from = self.time;
        loop {
            let at = self.feet();
            let way = [to[0] - at[0], to[1] - at[2]];
            let left = way[0].hypot(way[1]);
            if left < 0.15 {
                return;
            }
            assert!(
                self.time - from < 15.0,
                "stuck at {at:.2?} on the way to {to:?}"
            );
            let walks = way.map(|value| value / left * 0.6);
            self.tick(Does {
                walks,
                ..Does::default()
            });
        }
    }

    /// From one end of a rail of the ship to the other.
    fn climbs(&mut self, from: [f64; 3], to: [f64; 3]) {
        let start = self.time;
        let end = |[x, y, z]: [f64; 3]| Vec3::new(x as f32, y as f32, z as f32);
        loop {
            let receipt = self.tick(Does {
                climbs: CharacterMovementRequest {
                    mode: CharacterMovementMode::Climbing,
                    minimum: end(from),
                    maximum: end(to),
                    rail_body: Some(SHIP),
                    vertical_intent: 1.0,
                    speed: 1.0,
                    climb_reach: 0.9,
                    ..CharacterMovementRequest::default()
                },
                ..Does::default()
            });
            let (at, fact) = (self.feet(), receipt.movement);
            assert!(fact.climb_attached, "lost the rail at {at:.2?}");
            assert!(self.time - start < 12.0, "stuck on the rail at {at:.2?}");
            if fact.climb_at_top {
                return;
            }
        }
    }
}

fn body(id: DynamicsBodyId, shape: DynamicsShape, mass: f64) -> DynamicsBodyInput {
    DynamicsBodyInput {
        id,
        translation: [0.0; 3],
        rotation: LEVEL,
        shape,
        mass,
        mass_properties: None,
        linear_velocity: [0.0; 3],
        angular_velocity: [0.0; 3],
        locked_translation_axes: [false; 3],
        locked_rotation_axes: [false; 3],
        linear_damping: 0.0,
        angular_damping: 0.0,
        gravity_scale: 1.0,
        friction: 0.5,
        restitution: 0.0,
        collision_groups: u32::MAX,
        collision_mask: u32::MAX,
        enabled: true,
        sleeping: false,
        continuous_collision: false,
        sleep: DynamicsSleep::default(),
    }
}

#[test]
fn who_stands_on_a_deck_in_a_storm_stays_where_they_stand() {
    let mut on = Aboard::new(STORM, [2.6, DECK, 0.0]);
    for _ in 0..60 * 30 {
        assert!(on.tick(Does::default()).motion_after.grounded);
        let [x, y, z] = on.feet();
        assert!((x - 2.6).hypot(z) < 0.05, "slid to {x:.3}, {z:.3}");
        assert!((y - DECK).abs() < 0.05, "{y:.3} is off the deck");
    }
}

#[test]
fn a_character_walks_from_the_wheel_to_the_bow_through_the_door_against_the_roll() {
    let mut on = Aboard::new(STORM, [0.0, DECK, -10.2]);
    let (inside, outside) = ([0.0, -11.25], [2.65, -11.25]);
    let bow = [outside, [2.6, -7.0], [2.6, 4.0], [0.0, 7.0], [-1.0, 10.4]];
    for _ in 0..4 {
        on.walks_to(inside);
        bow.iter().for_each(|&to| on.walks_to(to));
        bow.iter().rev().for_each(|&to| on.walks_to(to));
    }
}

#[test]
fn a_jump_on_a_deck_in_a_storm_lands_as_on_a_still_one() {
    for walks in [[0.0, 0.0], [0.0, 1.0], [0.0, -1.0], [-1.0, 0.0]] {
        for wait in [0.0, 1.7, 3.4, 5.1] {
            let lands = |sea: Sea| {
                let mut on = Aboard::new(sea, [0.0, DECK, 10.0]);
                on.waits(wait);
                let start = on.feet();
                on.tick(Does {
                    walks,
                    jumps: true,
                    ..Does::default()
                });
                while !on.motion.grounded {
                    on.tick(Does {
                        walks,
                        ..Does::default()
                    });
                }
                let there = on.feet();
                on.waits(2.0);
                let later = on.feet();
                let slid = (later[0] - there[0]).hypot(later[2] - there[2]);
                assert!(slid < 0.3, "slid {slid:.2} m after a jump {walks:?}");
                [there[0] - start[0], there[2] - start[2]]
            };
            let (still, storm) = (lands(CALM), lands(STORM));
            let off = (still[0] - storm[0]).hypot(still[1] - storm[1]);
            assert!(
                off < 0.5,
                "landed {off:.2} m off: {still:.2?} but {storm:.2?}"
            );
        }
    }
}

#[test]
fn a_character_climbs_a_ladder_from_the_hold_and_back_in_a_storm() {
    let mut on = Aboard::new(STORM, [-1.0, FLOOR, 2.0]);
    // Of the center, before the ladder, and over the sill of the hatch.
    let (low, high, out) = (
        [0.0, FLOOR + 0.92, 4.8],
        [0.0, DECK + COAMING + 1.0, 4.8],
        [0.0, DECK + COAMING + 1.0, 6.4],
    );
    for _ in 0..4 {
        on.walks_to([0.0, 4.7]);
        on.climbs(low, high);
        on.climbs(high, out);
        on.waits(1.0);
        assert!(on.motion.grounded && (on.feet()[1] - DECK).abs() < 0.05);
        on.walks_to([-1.0, 10.0]);
        on.walks_to([0.0, 6.5]);
        on.climbs(out, high);
        on.climbs(high, low);
        on.waits(1.0);
        assert!(on.motion.grounded && (on.feet()[1] - FLOOR).abs() < 0.05);
        on.walks_to([-1.0, -3.0]);
    }
}

#[test]
fn a_ship_feels_the_weight_of_who_climbs_her_ladder() {
    let mut on = Aboard::new(STORM, [0.0, FLOOR, 4.8]);
    for _ in 0..60 {
        let receipt = on.tick(Does {
            climbs: CharacterMovementRequest {
                mode: CharacterMovementMode::Climbing,
                minimum: Vec3::new(0.0, FLOOR as f32 + 0.92, 4.8),
                maximum: Vec3::new(0.0, DECK as f32 + 1.0, 4.8),
                rail_body: Some(SHIP),
                vertical_intent: 1.0,
                speed: 1.0,
                climb_reach: 0.9,
                ..CharacterMovementRequest::default()
            },
            ..Does::default()
        });
        let [touch] = receipt.touches.as_slice() else {
            panic!("{:?}", receipt.touches);
        };
        let weight = 80.0 * on.config.vertical.gravity * TICK as f32;
        assert_eq!(touch.body, SHIP);
        assert!((touch.impulse.y + weight).abs() < 0.01, "{touch:?}");
        assert_eq!(touch.approach_speed, 0.0);
    }
}

#[test]
fn a_rail_of_a_body_that_is_gone_lets_go() {
    let mut on = Aboard::new(CALM, [0.0, FLOOR, 4.8]);
    let receipt = on.tick(Does {
        climbs: CharacterMovementRequest {
            mode: CharacterMovementMode::Climbing,
            maximum: Vec3::new(0.0, 3.0, 0.0),
            rail_body: Some(DynamicsBodyId(99)),
            vertical_intent: 1.0,
            speed: 1.0,
            climb_reach: 100.0,
            ..CharacterMovementRequest::default()
        },
        ..Does::default()
    });
    assert!(!receipt.movement.climb_attached);
    assert!(receipt.motion_after.grounded);
}

/// Aboard a ship that runs, what else is aboard runs with her.
#[test]
fn who_walks_against_her_rail_strikes_no_blow_and_who_walks_into_a_crate_strikes_one_at_a_walk() {
    let mut on = Aboard::new(RUNS, [2.6, DECK, 0.0]);
    let aside = Does {
        walks: [1.0, 0.0],
        ..Does::default()
    };
    for _ in 0..120 {
        for touch in on.tick(aside).touches {
            assert!(touch.approach_speed < 1.0e-4, "{touch:?}");
            assert!(touch.impulse.x.hypot(touch.impulse.z) < 0.01, "{touch:?}");
        }
    }
    let crate_of = DynamicsShape::Cuboid {
        half_extents: [0.4; 3],
    };
    let [_, _, z] = on.solver.body(SHIP).unwrap().translation;
    on.solver
        .insert_body(DynamicsBodyInput {
            translation: [2.6, DECK + 0.41, z - 3.0],
            linear_velocity: [0.0, 0.0, RUNS.speed],
            ..body(DynamicsBodyId(2), crate_of, 200.0)
        })
        .unwrap();
    on.waits(1.0);
    let aft = Does {
        walks: [0.0, -1.0],
        ..Does::default()
    };
    let hardest = (0..120)
        .flat_map(|_| on.tick(aft).touches)
        .filter(|touch| touch.body != SHIP)
        .map(|touch| touch.approach_speed)
        .fold(0.0, f32::max);
    assert!((2.0..4.0).contains(&hardest), "met at {hardest:.1} m/s");
}
