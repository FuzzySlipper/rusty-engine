//! A character among the bodies of a Dynamics world, met by their own shapes
//! while they still move (#12319).

use std::f64::consts::FRAC_PI_2;

use core_math::{Vec2, Vec3};
use core_space::{ChunkDims, WorldPos};
use core_voxel::VoxelValue;
use engine_spatial::{
    CharacterBodyTouch, CharacterBodyTouchKind, CharacterCollisionSource,
    CharacterControllerCommand, CharacterControllerConfig, CharacterControllerReceipt,
    CharacterControllerService, CharacterDynamics, CharacterMotion, CharacterStepSubject,
    CharacterSupporter, CharacterSurroundings, DynamicsBodyId, DynamicsRayFilter, DynamicsSolver,
    DynamicsVoxelBodyInput, MaterialVoxel, SurfaceMeshOptions, VoxelBody, VoxelBodyPose,
    VoxelCollisionScene,
};

const CELL: f64 = 0.125;
const TICK: f64 = 1.0 / 60.0;
const PIECE: DynamicsBodyId = DynamicsBodyId(7);
const UPRIGHT: [f64; 4] = [0.0, 0.0, 0.0, 1.0];
/// Of stone, in kilograms per cubic metre.
const DENSITY: f64 = 2_400.0;

/// Ground with its top at 0 and what else is solid on it, in cells.
fn ground(solid: impl Fn([i64; 3]) -> bool) -> VoxelCollisionScene {
    const HALF: i64 = 32;
    let mut voxels = Vec::new();
    for x in -HALF..HALF {
        for z in -HALF..HALF {
            for y in (-4..24).filter(|&y| y < 0 || solid([x, y, z])) {
                voxels.push(MaterialVoxel {
                    address: [x, y, z],
                    material_slot: 1,
                    state: 0,
                });
            }
        }
    }
    let options = SurfaceMeshOptions::default();
    VoxelCollisionScene::from_material_voxels_with_mesh_options(CELL, 32, voxels, options).unwrap()
}

/// A turn about x that leans the top of what stands towards +z.
fn leaning(degrees: f64) -> [f64; 4] {
    let half = degrees.to_radians() * 0.5;
    [half.sin(), 0.0, 0.0, half.cos()]
}

struct Stage {
    scene: VoxelCollisionScene,
    solver: DynamicsSolver,
    service: CharacterControllerService,
    config: CharacterControllerConfig,
    filter: DynamicsRayFilter,
    solid_mass: f64,
    position: Vec3,
    motion: CharacterMotion,
    sequence: u64,
}

impl Stage {
    /// A character with its feet at `feet`.
    fn new(scene: VoxelCollisionScene, feet: Vec3) -> Self {
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        scene.bind_dynamics_environment(&mut solver);
        let config = CharacterControllerConfig::responsive_fps();
        let up = config.shape.standing_height * 0.5 + config.shape.contact_skin;
        let position = Vec3::new(feet.x, feet.y + up, feet.z);
        Self {
            scene,
            solver,
            service: CharacterControllerService::default(),
            config,
            filter: DynamicsRayFilter::default(),
            solid_mass: 20.0,
            position,
            motion: CharacterMotion::at_rest(position.y),
            sequence: 0,
        }
    }

    /// A piece of `dims` cells, its lowest corner at `at` before it is turned
    /// about it.
    fn piece(&mut self, dims: [u32; 3], at: [f64; 3], turn: [f64; 4], velocity: [f64; 3]) {
        let [x, y, z] = dims;
        let mut pose = VoxelBodyPose::at(WorldPos::new(at[0], at[1], at[2]));
        pose.rotation = turn;
        let cells = vec![VoxelValue::solid_raw(1); (x * y * z) as usize];
        let body = VoxelBody::new(ChunkDims::new(x, y, z).unwrap(), CELL, &cells)
            .unwrap()
            .with_pose(pose);
        let mut input = DynamicsVoxelBodyInput::new(PIECE, DENSITY);
        input.linear_velocity = velocity;
        self.solver.insert_voxel_body(input, &body).unwrap();
    }

    /// The bodies move, then the character does.
    fn tick(&mut self, intent: Vec2) -> CharacterControllerReceipt {
        self.solver.step(TICK, 1, &[]).unwrap();
        self.walk(intent)
    }

    fn walk(&mut self, intent: Vec2) -> CharacterControllerReceipt {
        self.sequence += 1;
        let receipt = self
            .service
            .step(
                &self.scene,
                &self.config,
                CharacterStepSubject {
                    position: self.position,
                    motion: self.motion,
                },
                CharacterControllerCommand {
                    planar_intent: intent,
                    ..CharacterControllerCommand::idle(TICK as f32, self.sequence)
                },
                CharacterSurroundings {
                    dynamics: Some(CharacterDynamics {
                        solver: &self.solver,
                        filter: self.filter,
                        solid_mass: self.solid_mass,
                    }),
                    ..CharacterSurroundings::default()
                },
            )
            .unwrap();
        self.position = receipt.position_after;
        self.motion = receipt.motion_after;
        receipt
    }

    /// Give the piece what the character gave it.
    fn answer(&mut self, touch: &CharacterBodyTouch) {
        let [x, y, z] = [touch.impulse.x, touch.impulse.y, touch.impulse.z].map(f64::from);
        self.solver
            .apply_impulse_at_point(touch.body, touch.anchor.point, [x, y, z])
            .unwrap();
    }

    fn feet(&self) -> f32 {
        self.position.y - self.config.shape.standing_height * 0.5
    }

    fn sleeping(&self) -> bool {
        self.solver.body(PIECE).unwrap().sleeping
    }
}

fn touched(receipt: &CharacterControllerReceipt) -> Option<&CharacterBodyTouch> {
    assert!(receipt.touches.len() <= 1, "one body: {receipt:?}");
    receipt.touches.first()
}

const STAY: Vec2 = Vec2::ZERO;
/// Towards -z.
const FORWARD: Vec2 = Vec2::new(0.0, 1.0);

#[test]
fn a_leaning_slab_that_is_still_falling_stops_a_character() {
    // Its foot at z = -1, its top leaning away from who comes, 25 degrees and
    // falling: a box round it would begin at the same place at any height.
    let mut stage = Stage::new(ground(|_| false), Vec3::new(0.0, 0.0, 0.6));
    stage.piece([16, 20, 2], [-1.0, 0.06, -1.0], leaning(-25.0), [0.0; 3]);
    let mut stopped = 0;
    for _ in 0..40 {
        let receipt = stage.tick(FORWARD);
        assert!(!stage.sleeping(), "it is still falling");
        // Once its face is no steeper than the maximum slope, it is a ramp.
        let [x, _, _, w] = stage.solver.body(PIECE).unwrap().rotation;
        let face = FRAC_PI_2 - 2.0 * x.abs().atan2(w);
        if face <= f64::from(stage.config.surface.maximum_slope_radians) {
            break;
        }
        if let Some(touch) = touched(&receipt) {
            assert_eq!(touch.body, PIECE);
            assert!(touch.normal.z > 0.5, "{touch:?}");
            assert!(touch.depth < 0.01, "{touch:?}");
            stopped += 1;
        }
        let nearest = stage.position.z - stage.config.shape.radius;
        assert!(nearest > -1.2, "it came through to {nearest}");
    }
    assert!(stopped > 10, "{stopped}");
}

#[test]
fn a_character_is_met_where_a_slab_leans_over_it() {
    // The slab leans towards who comes: its foot is at z = -1.4, and it meets
    // the head well before the feet are there.
    let mut stage = Stage::new(ground(|_| false), Vec3::new(0.0, 0.0, 1.5));
    stage.piece([16, 20, 2], [-1.0, 0.06, -1.6], leaning(35.0), [0.0; 3]);
    let touch = (0..60)
        .find_map(|_| touched(&stage.tick(FORWARD)).copied())
        .expect("it met the slab");
    assert!(!stage.sleeping());
    assert!(touch.anchor.point[1] > 1.2, "{touch:?}");
    assert!(touch.normal.y < 0.0 && touch.normal.z > 0.5, "{touch:?}");
    // The top comes down on it, and it was running.
    let [_, y, z] = touch.anchor.point_velocity;
    assert!(y < -0.1 && z > 0.1, "{touch:?}");
    assert!(touch.approach_speed > 4.0, "{touch:?}");
}

#[test]
fn a_character_stands_on_a_sliding_slab_and_goes_with_it() {
    let mut stage = Stage::new(ground(|_| false), Vec3::new(0.0, 0.26, 0.0));
    stage.piece([16, 2, 16], [-1.0, 0.005, -1.0], UPRIGHT, [1.5, 0.0, 0.0]);
    let mut was = -1.0;
    for tick in 0..20 {
        let receipt = stage.tick(STAY);
        assert!(!stage.sleeping());
        let ground = receipt.ground.expect("it stands");
        assert_eq!(ground.source, CharacterCollisionSource::DynamicsBody(PIECE));
        assert!((stage.feet() - 0.25).abs() < 0.03, "{}", stage.feet());
        let at = stage.solver.body(PIECE).unwrap().translation[0];
        let came = at - std::mem::replace(&mut was, at);
        if tick == 0 {
            continue;
        }
        let platform = receipt.platform.expect("it is carried");
        assert_eq!(platform.support, CharacterSupporter::Body(PIECE));
        assert!((f64::from(receipt.displacement.x) - came).abs() < 1.0e-3);
        // Its weight, and nothing else.
        let touch = touched(&receipt).unwrap();
        let weight = 80.0 * stage.config.vertical.gravity * TICK as f32;
        assert!((touch.impulse.y + weight).abs() < 0.01, "{touch:?}");
        assert_eq!(touch.kind, CharacterBodyTouchKind::Met);
    }
    assert!(stage.position.x > 0.1, "{:?}", stage.position);
}

/// A character that picks up what it stands on, say, is not carried by it.
#[test]
fn a_slab_that_no_longer_holds_a_character_does_not_carry_it() {
    let ignored = |stage: &mut Stage| stage.filter.ignore = Some(PIECE);
    let masked = |stage: &mut Stage| stage.filter.collision_mask = 0;
    let light = |stage: &mut Stage| stage.solid_mass = f64::INFINITY;
    for leave_out in [ignored, masked, light] {
        let mut stage = Stage::new(ground(|_| false), Vec3::new(0.0, 0.26, 0.0));
        stage.config.platform.inherit_departure_velocity = false;
        stage.piece([16, 2, 16], [-1.0, 0.005, -1.0], UPRIGHT, [1.5, 0.0, 0.0]);
        for _ in 0..5 {
            stage.tick(STAY);
        }
        assert_eq!(stage.motion.support_body, Some(PIECE));

        leave_out(&mut stage);
        let receipt = stage.tick(STAY);
        let platform = receipt.platform.expect("it tells of leaving");
        assert!(platform.departed, "{platform:?}");
        assert_eq!(platform.carried_displacement, Vec3::ZERO);
        assert_eq!(receipt.displacement.x, 0.0);
        assert_eq!(stage.motion.support_body, None);
        assert_eq!(stage.motion.external_velocity, Vec3::ZERO);
    }
}

#[test]
fn a_piece_that_comes_moves_a_character_but_not_into_a_wall() {
    // A wall behind it, and a block sliding at it at 4 m/s.
    let wall = ground(|[_, _, z]| z >= 8);
    let mut stage = Stage::new(wall, Vec3::new(0.0, 0.0, 0.3));
    stage.piece([8, 12, 8], [-0.5, 0.005, -1.4], UPRIGHT, [0.0, 0.0, 4.0]);
    let mut kinds = Vec::new();
    for _ in 0..60 {
        let receipt = stage.tick(STAY);
        kinds.extend(touched(&receipt).map(|touch| touch.kind));
        let back = stage.position.z + stage.config.shape.radius;
        assert!(back < 1.0, "it is in the wall: {back}");
    }
    assert_eq!(kinds.first(), Some(&CharacterBodyTouchKind::Pushed));
    assert!(
        kinds.contains(&CharacterBodyTouchKind::Crushed),
        "{kinds:?}"
    );
}

#[test]
fn a_slab_that_falls_on_a_character_crushes_it_and_says_how_fast_it_came() {
    let mut stage = Stage::new(ground(|_| false), Vec3::ZERO);
    stage.piece([12, 4, 12], [-0.75, 2.5, -0.75], UPRIGHT, [0.0, -3.0, 0.0]);
    let first = (0..60)
        .find_map(|_| touched(&stage.tick(STAY)).copied())
        .expect("it fell on it");
    assert_eq!(first.kind, CharacterBodyTouchKind::Crushed);
    assert!(first.normal.y < -0.9, "{first:?}");
    assert!((4.0..7.0).contains(&first.approach_speed), "{first:?}");
    // Under it, it is not stuck.
    for _ in 0..90 {
        stage.tick(FORWARD);
    }
    assert!(stage.position.z < -1.5, "{:?}", stage.position);
}

#[test]
fn a_character_goes_through_a_light_chip_and_may_kick_it() {
    let mut stage = Stage::new(ground(|_| false), Vec3::ZERO);
    // 14 kg.
    stage.piece([1, 3, 1], [0.0, 0.005, -1.2], UPRIGHT, [0.0; 3]);
    let touch = (0..30)
        .find_map(|_| touched(&stage.tick(FORWARD)).copied())
        .expect("it came to the chip");
    assert_eq!(touch.kind, CharacterBodyTouchKind::Passed);
    assert!(touch.approach_speed > 3.0, "{touch:?}");
    assert!(stage.motion.controlled_velocity.z < -4.5);
    stage.answer(&touch);
    let [_, _, z] = stage.solver.body(PIECE).unwrap().linear_velocity;
    assert!((-5.5..-0.5).contains(&z), "it flies ahead: {z}");
}

#[test]
fn a_piece_too_fast_to_be_met_is_told_of_once() {
    let mut stage = Stage::new(ground(|_| false), Vec3::ZERO);
    stage.piece([4, 4, 4], [-4.0, 0.8, -0.25], UPRIGHT, [90.0, 0.0, 0.0]);
    let touches: Vec<_> = (0..10).flat_map(|_| stage.tick(STAY).touches).collect();
    assert_eq!(touches.len(), 1, "{touches:?}");
    assert_eq!(touches[0].kind, CharacterBodyTouchKind::Passed);
    assert!(touches[0].approach_speed > 60.0, "{touches:?}");
}

#[test]
fn a_character_tips_a_plank_it_walks_out_on_and_leaves_it_asleep_at_rest() {
    // A plank on a block, two fifths of it over the edge.
    let block = ground(|[x, y, z]| (-6..6).contains(&x) && (0..8).contains(&y) && z >= 0);
    for walks in [false, true] {
        let mut stage = Stage::new(block.clone(), Vec3::new(0.0, 1.15, 0.6));
        stage.piece([4, 1, 20], [-0.25, 1.001, -1.0], UPRIGHT, [0.0; 3]);
        let mut fell = false;
        for tick in 0..150 {
            let goes = walks && tick > 60 && stage.position.z > -0.8;
            let intent = if goes { FORWARD } else { STAY };
            let receipt = stage.tick(intent);
            if let Some(touch) = touched(&receipt).copied() {
                if touch.impulse != Vec3::ZERO {
                    stage.answer(&touch);
                }
            }
            let [x, _, _, w] = stage.solver.body(PIECE).unwrap().rotation;
            fell |= 2.0 * (x * w).abs() > 0.2;
        }
        assert_eq!(fell, walks);
        assert!(walks || stage.sleeping());
    }
}
