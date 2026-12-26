use core_ids::EntityId;
use core_math::{Vec2, Vec3};
use core_space::{WorldPos, WorldVec};
use engine_spatial::{
    character_edge_is_traversable, character_edge_outcome, character_jump_outcome,
    character_jump_plan, CharacterBlockKind, CharacterCapsule, CharacterContactKind,
    CharacterControllerCommand, CharacterControllerConfig, CharacterControllerError,
    CharacterControllerService, CharacterEdgeOutcome, CharacterJumpOutcome, CharacterMeshInstance,
    CharacterMotion, CharacterStance, CharacterSupporter, Quat, StaticMeshAssetId,
    StaticMeshColliderAsset, StaticMeshColliderInstance, StaticMeshInstanceId, StaticMeshTransform,
    VoxelCollisionScene, VoxelEdit, VoxelEditService,
};

#[path = "support/walker.rs"]
mod walker;
use walker::Walker;

fn floor_scene() -> VoxelCollisionScene {
    let mut voxels = Vec::new();
    for x in -8..=8 {
        for z in -8..=8 {
            voxels.push([x, 0, z]);
        }
    }
    VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap()
}

fn character(y: f32) -> Walker {
    Walker::at(Vec3::new(0.0, y, 0.0))
}

fn floor_wall_lip_scene() -> VoxelCollisionScene {
    let mut voxels = Vec::new();
    for x in -2..=2 {
        for z in 1..=4 {
            voxels.push([x, 0, z]);
        }
        voxels.push([x, 1, 0]);
    }
    VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap()
}

fn craftsurvive_trench_scene() -> VoxelCollisionScene {
    let mut voxels = Vec::new();
    for x in -3..=3 {
        for z in 2..=10 {
            for y in 0..=3 {
                let removed_trench_cell =
                    (-1..=1).contains(&x) && ((y == 3 && z == 5) || (y == 2 && z == 4));
                if !removed_trench_cell {
                    voxels.push([x, y, z]);
                }
            }
        }
    }
    for x in -1..=1 {
        for y in 4..=6 {
            voxels.push([x, y, 3]);
        }
    }
    VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap()
}

fn command(sequence: u64, intent: Vec2) -> CharacterControllerCommand {
    CharacterControllerCommand {
        planar_intent: intent,
        ..CharacterControllerCommand::idle(1.0 / 60.0, sequence)
    }
}

fn ramp_scene(rise: f64) -> VoxelCollisionScene {
    let mut scene = floor_scene();
    let asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(1),
        vec![
            [-2.0, 1.0, 0.0],
            [2.0, 1.0, 0.0],
            [-2.0, 1.0 + rise, -4.0],
            [2.0, 1.0 + rise, -4.0],
        ],
        vec![[0, 1, 2], [1, 3, 2]],
    )
    .unwrap();
    scene
        .replace_static_mesh_colliders(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

fn quarter_step_scene(with_low_ceiling: bool) -> VoxelCollisionScene {
    let mut scene = floor_scene();
    let mut positions = vec![
        [-2.0, 1.25, -0.25],
        [2.0, 1.25, -0.25],
        [2.0, 1.25, -3.0],
        [-2.0, 1.25, -3.0],
        [-2.0, 1.0, -0.25],
        [2.0, 1.0, -0.25],
    ];
    let mut triangles = vec![[0, 1, 2], [0, 2, 3], [4, 5, 1], [4, 1, 0]];
    if with_low_ceiling {
        let first = positions.len() as u32;
        positions.extend([
            [-2.0, 2.75, -0.35],
            [2.0, 2.75, -0.35],
            [2.0, 2.75, -2.9],
            [-2.0, 2.75, -2.9],
        ]);
        triangles.extend([[first, first + 2, first + 1], [first, first + 3, first + 2]]);
    }
    let asset = StaticMeshColliderAsset::new(StaticMeshAssetId(41), positions, triangles).unwrap();
    scene
        .replace_static_mesh_colliders(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(41),
                asset: StaticMeshAssetId(41),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

fn moving_mesh_scene(translation_x: f64) -> VoxelCollisionScene {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(101),
        vec![
            [-1.5, 0.0, -1.5],
            [1.5, 0.0, -1.5],
            [-1.5, 0.0, 1.5],
            [1.5, 0.0, 1.5],
        ],
        vec![[0, 2, 1], [1, 2, 3]],
    )
    .unwrap();
    scene
        .replace_static_mesh_colliders(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(101),
                asset: StaticMeshAssetId(101),
                transform: StaticMeshTransform {
                    translation: [translation_x, 1.0, 0.0],
                    ..StaticMeshTransform::IDENTITY
                },
            }],
        )
        .unwrap();
    scene
}

fn hollow_frame_scene() -> VoxelCollisionScene {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    let mut add_bar = |min_x: f64, max_x: f64, min_z: f64, max_z: f64| {
        let start = positions.len() as u32;
        positions.extend([
            [min_x, 0.0, min_z],
            [max_x, 0.0, min_z],
            [min_x, 0.0, max_z],
            [max_x, 0.0, max_z],
        ]);
        triangles.extend([
            [start, start + 2, start + 1],
            [start + 1, start + 2, start + 3],
        ]);
    };
    add_bar(-1.5, 1.5, -1.5, -0.7);
    add_bar(-1.5, 1.5, 0.7, 1.5);
    add_bar(-1.5, -0.7, -0.7, 0.7);
    add_bar(0.7, 1.5, -0.7, 0.7);
    let asset = StaticMeshColliderAsset::new(StaticMeshAssetId(102), positions, triangles).unwrap();
    scene
        .replace_static_mesh_colliders(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(102),
                asset: StaticMeshAssetId(102),
                transform: StaticMeshTransform {
                    translation: [0.0, 1.0, 0.0],
                    ..StaticMeshTransform::IDENTITY
                },
            }],
        )
        .unwrap();
    scene
}

#[test]
fn character_capsule_edge_and_ordinary_controls_cross_a_quarter_meter_step() {
    let scene = quarter_step_scene(false);
    let config = CharacterControllerConfig::default();
    let lower = WorldPos::new(0.0, 1.0, 0.5);
    let upper = WorldPos::new(0.0, 1.25, -0.5);
    assert!(character_edge_is_traversable(&scene, &config, lower, upper).unwrap());
    assert!(character_edge_is_traversable(&scene, &config, upper, lower).unwrap());

    let mut walker = Walker::at(Vec3::new(0.0, 1.9, 1.0));
    let mut service = CharacterControllerService::default();
    walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    let mut crossed_upper_tread = None;
    for sequence in 2..=180 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        let position = receipt.position_after;
        if receipt.step.is_some_and(|step| step.accepted) {
            assert!(
                position.y > 2.1,
                "accepted step lands on the upper tread: {position:?}"
            );
        }
        if position.y > 2.1 && position.z < -0.3 {
            crossed_upper_tread = Some(position);
            break;
        }
    }
    let position = crossed_upper_tread.expect("ordinary forward controls cross the upper tread");
    assert!(
        position.z < -0.25 && position.y > 2.1,
        "character crossed the upper tread: {position:?}"
    );

    let low_ceiling = quarter_step_scene(true);
    assert!(!character_edge_is_traversable(&low_ceiling, &config, lower, upper).unwrap());
    assert!(!character_edge_is_traversable(&low_ceiling, &config, upper, lower).unwrap());
}

#[test]
fn a_floor_rising_by_float_noise_is_level_for_an_edge() {
    // Mesh floors differ by float noise between columns (#8865); a rise that
    // small is no step, so the step solver must not be asked to climb it.
    let rise = 1.0e-5;
    let scene = ramp_scene(rise);
    let config = CharacterControllerConfig::default();
    let at = |z: f64| WorldPos::new(0.0, 1.0 - rise * z / 4.0, z);
    assert!(character_edge_is_traversable(&scene, &config, at(-1.0), at(-1.5)).unwrap());
    assert!(character_edge_is_traversable(&scene, &config, at(-1.5), at(-1.0)).unwrap());
}

#[test]
fn level_motion_normalizes_diagonal_and_receipt_owns_continuation() {
    let scene = floor_scene();
    let mut walker = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    let forward = walker
        .step(
            &mut service,
            &scene,
            &config,
            command(2, Vec2::new(0.0, 1.0)),
        )
        .unwrap();
    let diagonal = walker
        .step(
            &mut service,
            &scene,
            &config,
            command(3, Vec2::new(1.0, 1.0)),
        )
        .unwrap();
    assert!(forward.motion_after.grounded);
    assert!((forward.position_after.y - 1.9).abs() < 1.0e-4);
    assert!(forward.displacement.z < 0.0);
    assert!(diagonal.wish_velocity.length() <= config.ground.forward_speed + 1.0e-5);
    assert_eq!(service.readout().unwrap().command_sequence, 3);
}

#[test]
fn wall_slide_preserves_tangent_motion_and_reports_contact() {
    let mut voxels = floor_scene().solid_voxels().to_vec();
    for y in 1..=3 {
        for z in -4..=4 {
            voxels.push([1, y, z]);
        }
    }
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let mut walker = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    let receipt = (2..=90)
        .find_map(|sequence| {
            let receipt = walker
                .step(
                    &mut service,
                    &scene,
                    &config,
                    command(sequence, Vec2::new(1.0, 1.0)),
                )
                .unwrap();
            receipt
                .blocks
                .contains(&CharacterBlockKind::Wall)
                .then_some(receipt)
        })
        .expect("controller should reach the wall");
    assert!(receipt.displacement.z < 0.0);
    assert!(receipt.position_after.x < 0.66);
    assert!(receipt.blocks.contains(&CharacterBlockKind::Wall));
}

#[test]
fn inside_corner_stops_inward_motion_and_outside_corner_preserves_progress() {
    let mut voxels = floor_scene().solid_voxels().to_vec();
    for y in 1..=3 {
        for z in -4..=1 {
            voxels.push([1, y, z]);
        }
        for x in -1..=4 {
            voxels.push([x, y, -2]);
        }
    }
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let mut walker = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut corner = None;
    let mut blocked = false;
    for sequence in 1..=60 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(1.0, 1.0)),
            )
            .unwrap();
        blocked |= receipt.blocks.contains(&CharacterBlockKind::Wall);
        corner = Some(receipt);
    }
    let corner = corner.unwrap();
    assert!(blocked);
    assert!(corner.position_after.x < 0.67);
    assert!(corner.position_after.z > -0.67);
    assert!(corner.displacement.length() < 1.0e-3);

    let mut voxels = floor_scene().solid_voxels().to_vec();
    for y in 1..=3 {
        voxels.push([1, y, -1]);
    }
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let mut walker = character(1.9);
    let mut service = CharacterControllerService::default();
    for sequence in 1..=90 {
        walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.4, 1.0)),
            )
            .unwrap();
    }
    assert!(walker.position.z < -2.0);
}

#[test]
fn sustained_input_into_a_wall_slides_no_faster_than_the_requested_speed() {
    // #9887: ground acceleration only caps speed along the wish direction,
    // so a wall clipping away the inward part each step let the tangent
    // speed build to 5.66 m/s from a 4.16 m/s walk.
    const WALK_SPEED: f32 = 4.164557;
    const STEP_SECONDS: f32 = 1.0 / 60.0;
    let mut voxels = Vec::new();
    for x in -40..=40 {
        for z in -4..=4 {
            voxels.push([x, 0, z]);
        }
        for y in 1..=3 {
            voxels.push([x, y, 1]);
        }
    }
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let mut config = CharacterControllerConfig::default();
    config.shape.radius = 0.25;
    config.ground.forward_speed = WALK_SPEED;
    config.ground.backward_speed = WALK_SPEED;
    config.ground.strafe_speed = WALK_SPEED;
    for (yaw_degrees, slide_sign) in [(160.0_f32, 1.0), (200.0, -1.0)] {
        let mut walker = character(1.9);
        let mut service = CharacterControllerService::default();
        let mut sliding = 0;
        for sequence in 1..=300 {
            let receipt = walker
                .step(
                    &mut service,
                    &scene,
                    &config,
                    CharacterControllerCommand {
                        heading_yaw_radians: yaw_degrees.to_radians(),
                        ..command(sequence, Vec2::new(0.0, 1.0))
                    },
                )
                .unwrap();
            let velocity = receipt.motion_after.controlled_velocity;
            let planar = Vec2::new(velocity.x, velocity.z).length();
            let moved = Vec2::new(receipt.displacement.x, receipt.displacement.z).length();
            assert!(
                planar <= WALK_SPEED * 1.001 && moved <= WALK_SPEED * STEP_SECONDS * 1.001,
                "yaw {yaw_degrees}, step {sequence}: {planar} m/s, {moved} m"
            );
            if receipt.blocks.contains(&CharacterBlockKind::Wall) {
                assert!(receipt.motion_after.grounded);
                sliding += 1;
            }
            if sequence == 300 {
                assert!(
                    velocity.x * slide_sign > 0.9 * WALK_SPEED * 20.0_f32.to_radians().sin(),
                    "yaw {yaw_degrees}: still slides along the wall at {velocity:?}"
                );
            }
        }
        assert!(sliding > 200, "yaw {yaw_degrees}: slid for {sliding} steps");
    }
}

#[test]
fn crouch_preserves_feet_and_standing_waits_for_clearance() {
    let mut voxels = floor_scene().solid_voxels().to_vec();
    voxels.push([0, 2, 0]);
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let mut walker = character(1.4);
    walker.motion.stance = CharacterStance::Crouched;
    let mut config = CharacterControllerConfig::default();
    config.shape.crouched_height = 0.8;
    let receipt = walker
        .step(
            &mut CharacterControllerService::default(),
            &scene,
            &config,
            command(1, Vec2::ZERO),
        )
        .unwrap();
    assert!(receipt.stance.blocked);
    assert_eq!(receipt.stance.accepted, CharacterStance::Crouched);
    assert!((receipt.position_after.y - 1.4).abs() < 0.03);
}

#[test]
fn buffered_jump_consumes_on_ground_and_coyote_jump_consumes_once() {
    let scene = floor_scene();
    let mut walker = character(2.1);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut first = command(1, Vec2::ZERO);
    first.jump_pressed = true;
    walker.step(&mut service, &scene, &config, first).unwrap();
    let landing = walker
        .step(&mut service, &scene, &config, command(2, Vec2::ZERO))
        .unwrap();
    assert!(
        landing.motion_after.controlled_velocity.y > 0.0
            || landing.motion_after.jump_buffer_remaining > 0.0
    );
}

#[test]
fn a_repeated_or_restarted_command_sequence_steps_again() {
    let scene = floor_scene();
    let mut walker = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let walk = |sequence| command(sequence, Vec2::new(1.0, 0.0));
    let first = walker.step(&mut service, &scene, &config, walk(5)).unwrap();
    let repeated = walker.step(&mut service, &scene, &config, walk(5)).unwrap();
    // A product restarting its counter, for example after loading a
    // checkpoint, keeps stepping.
    let restarted = walker.step(&mut service, &scene, &config, walk(1)).unwrap();
    assert!(first.displacement.x > 0.0);
    assert!(repeated.position_after.x > first.position_after.x);
    assert!(restarted.position_after.x > repeated.position_after.x);
    assert_eq!(restarted.motion_after.last_command_sequence, 1);
}

#[test]
fn bounded_autostep_climbs_a_low_voxel_and_reports_the_choice() {
    let scene = floor_scene();
    let step_id = EntityId::new(2);
    let mut walker = Walker::at(Vec3::new(0.0, 1.9, 0.0)).with_box(
        step_id,
        Vec3::new(0.0, 1.125, -1.5),
        Vec3::new(-0.5, -0.125, -0.5),
        Vec3::new(0.5, 0.125, 0.5),
    );
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut stepped = None;
    for sequence in 1..=90 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        if receipt.step.is_some_and(|step| step.accepted) {
            stepped = Some(receipt);
            break;
        }
    }
    let receipt = stepped.expect("controller should accept low step candidate");
    let step = receipt.step.unwrap();
    assert!(step.rise > 0.0);
    assert!(step.rise <= config.surface.maximum_step_height);
    let horizontal = Vec2::new(receipt.displacement.x, receipt.displacement.z).length();
    assert!(horizontal <= config.ground.forward_speed / 60.0 + 1.0e-4);

    let stepped_sequence = receipt.command_sequence;
    let stepped_height = receipt.position_after.y;
    assert_eq!(receipt.motion_after.support_entity, Some(step_id));
    let mut minimum_settled_height = stepped_height;
    let mut maximum_settled_height = stepped_height;
    let mut accepted_after_release = 0;
    let mut resting_height = None;
    for sequence in (stepped_sequence + 1)..=(stepped_sequence + 120) {
        let settled = walker
            .step(&mut service, &scene, &config, command(sequence, Vec2::ZERO))
            .unwrap();
        minimum_settled_height = minimum_settled_height.min(settled.position_after.y);
        maximum_settled_height = maximum_settled_height.max(settled.position_after.y);
        accepted_after_release += usize::from(settled.step.is_some_and(|step| step.accepted));
        assert_eq!(settled.motion_after.support_entity, Some(step_id));
        if sequence > stepped_sequence + 60 {
            let height = *resting_height.get_or_insert(settled.position_after.y);
            assert!(
                (settled.position_after.y - height).abs() < 1.0e-4,
                "released step keeps bouncing after settling: {settled:?}"
            );
        }
        assert!(
            settled.motion_after.grounded,
            "released low-step landing lost support: {settled:?}"
        );
    }
    assert_eq!(
        accepted_after_release, 0,
        "release must not manufacture repeated steps"
    );
    assert!(
        minimum_settled_height > 1.9 + config.shape.contact_skin,
        "accepted low step fell back to the lower floor: {minimum_settled_height}"
    );
    assert!(
        maximum_settled_height <= stepped_height + 1.0e-4,
        "accepted low step gained unexpected height: {maximum_settled_height} > {stepped_height}"
    );
}

#[test]
fn moving_platform_support_is_retained_and_carries_next_step() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let platform_id = EntityId::new(2);
    let mut walker = Walker::at(Vec3::new(0.0, 1.9, 0.0)).with_box(
        platform_id,
        Vec3::new(0.0, 0.75, 0.0),
        Vec3::new(-1.0, -0.25, -1.0),
        Vec3::new(1.0, 0.25, 1.0),
    );
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let first = walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    assert_eq!(first.motion_after.support_entity, Some(platform_id));
    walker.translate(platform_id, Vec3::new(0.2, 0.0, 0.0));
    let second = walker
        .step(&mut service, &scene, &config, command(2, Vec2::ZERO))
        .unwrap();
    let platform = second.platform.expect("platform fact");
    assert_eq!(platform.support, CharacterSupporter::Entity(platform_id));
    assert!(!platform.departed);
    assert!((platform.carried_displacement.x - 0.2).abs() < 1.0e-5);
    assert!(second.displacement.x > 0.19);
}

/// Jumps straight up from a raft that goes 6 m/s along x, over still ground.
/// Returns how far along the raft it went, and its motion, a second after it
/// lands.
fn jumps_from_a_raft(half_length: f64, impulse: Vec3) -> (f32, CharacterMotion) {
    const SPEED: f32 = 6.0;
    let floor = (-4..40).flat_map(|x| (-3..3).map(move |z| [x, 0, z]));
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, floor).unwrap();
    let raft = EntityId::new(2);
    let mut walker = Walker::at(Vec3::new(0.0, 2.42, 0.0)).with_entity(raft, Vec3::ZERO);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let (mut landed, mut start) = (0, 0.0);
    for sequence in 1..600 {
        walker.translate(raft, Vec3::new(SPEED / 60.0, 0.0, 0.0));
        let at = walker.pose(raft).translation;
        let obstacle = engine_spatial::CharacterObstacle {
            id: raft.raw(),
            center: WorldPos::new(f64::from(at.x), 1.25, 0.0),
            half_extents: WorldVec::new(half_length, 0.25, 1.0),
            linear_velocity: WorldVec::new(f64::from(SPEED), 0.0, 0.0),
            angular_velocity: WorldVec::ZERO,
        };
        let command = CharacterControllerCommand {
            jump_pressed: sequence == 30,
            external_impulse: if sequence == 35 { impulse } else { Vec3::ZERO },
            ..command(sequence, Vec2::ZERO)
        };
        let receipt = walker
            .step_among(&mut service, &scene, &config, command, &[obstacle], &[])
            .unwrap();
        if sequence == 29 {
            start = walker.position.x - at.x;
        }
        landed += u32::from(sequence > 40 && receipt.motion_after.grounded);
        if landed == 60 {
            return (walker.position.x - at.x - start, walker.motion);
        }
    }
    panic!("it never landed: {:?}", walker.motion);
}

#[test]
fn a_jump_on_a_moving_raft_lands_where_it_left_and_stays() {
    let (at, motion) = jumps_from_a_raft(3.0, Vec3::ZERO);
    assert_eq!(motion.support_entity, Some(EntityId::new(2)));
    assert!(at.abs() < 0.05, "it went {at:.2} m along the raft");
    assert_eq!(motion.external_velocity, Vec3::ZERO);
}

#[test]
fn a_raft_s_speed_ends_on_still_ground_by_the_ground_s_friction() {
    let scene = VoxelCollisionScene::from_solid_voxels(
        1.0,
        8,
        (-4..40).flat_map(|x| (-3..3).map(move |z| [x, 0, z])),
    )
    .unwrap();
    let mut walker = Walker::at(Vec3::new(0.0, 2.5, 0.0));
    // As it is in the air after it left the raft.
    walker.motion.grounded = false;
    walker.motion.support_point_velocity = Vec3::new(6.0, 0.0, 0.0);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    for sequence in 1..=120 {
        walker
            .step(&mut service, &scene, &config, command(sequence, Vec2::ZERO))
            .unwrap();
    }
    assert!(walker.motion.grounded);
    assert!(walker.position.x > 1.0, "{:?}", walker.position);
    assert_eq!(walker.motion.external_velocity, Vec3::ZERO);
    assert!(walker.motion.controlled_velocity.length() < 0.01);
}

#[test]
fn a_knock_outlives_a_landing_and_the_raft_s_speed_does_not() {
    // Along the raft's way, against it, and as hard against it as the raft goes.
    for knock in [2.0, -2.0, -6.0] {
        let (at, motion) = jumps_from_a_raft(16.0, Vec3::new(knock, 0.0, 0.0));
        assert_eq!(motion.support_entity, Some(EntityId::new(2)));
        assert!(
            at / knock > 1.0,
            "{knock}: it went {at:.2} m along the raft"
        );
        assert!((motion.external_velocity.x - knock).abs() < 1.0e-3);
        assert!(motion.controlled_velocity.length() < 0.01, "{motion:?}");
    }
}

#[test]
fn collision_resident_mesh_is_one_support_authority_and_carries_without_aabb() {
    let mut scene = moving_mesh_scene(0.0);
    let mesh_entity = EntityId::new(2);
    let mut walker =
        Walker::at(Vec3::new(0.5, 1.9, 0.0)).with_entity(mesh_entity, Vec3::new(0.0, 1.0, 0.0));
    let config = CharacterControllerConfig::default();
    let mesh = CharacterMeshInstance {
        instance: StaticMeshInstanceId(101),
        entity: mesh_entity,
        linear_velocity: WorldVec::ZERO,
        angular_velocity: WorldVec::new(0.0, 1.0, 0.0),
    };
    // This intentionally overlaps the character. The admitted mesh identity
    // removes the duplicate box authority before the shared solver runs.
    let duplicate = engine_spatial::CharacterObstacle {
        id: mesh_entity.raw(),
        center: WorldPos::new(0.0, 1.0, 0.0),
        half_extents: WorldVec::new(2.0, 2.0, 2.0),
        linear_velocity: WorldVec::ZERO,
        angular_velocity: WorldVec::ZERO,
    };
    let mut service = CharacterControllerService::default();
    let first = walker
        .step_among(
            &mut service,
            &scene,
            &config,
            command(1, Vec2::ZERO),
            &[duplicate],
            &[mesh],
        )
        .unwrap();
    assert!(first.motion_after.grounded);
    assert_eq!(first.motion_after.support_entity, Some(mesh_entity));
    assert!(matches!(
        first.ground.unwrap().source,
        engine_spatial::CharacterCollisionSource::StaticMesh { instance, .. }
            if instance == StaticMeshInstanceId(101)
    ));
    assert!(first.motion_after.support_point_velocity.z.abs() > 0.1);
    let world_hash = first.motion_after.collision_world_hash;

    walker.translate(mesh_entity, Vec3::new(0.2, 0.0, 0.0));
    let asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(101),
        vec![
            [-1.5, 0.0, -1.5],
            [1.5, 0.0, -1.5],
            [-1.5, 0.0, 1.5],
            [1.5, 0.0, 1.5],
        ],
        vec![[0, 2, 1], [1, 2, 3]],
    )
    .unwrap();
    scene
        .apply_static_mesh_residency(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(101),
                asset: StaticMeshAssetId(101),
                transform: StaticMeshTransform {
                    translation: [0.2, 1.0, 0.0],
                    ..StaticMeshTransform::IDENTITY
                },
            }],
            [],
            [],
        )
        .unwrap();
    let second = walker
        .step_among(
            &mut service,
            &scene,
            &config,
            command(2, Vec2::ZERO),
            &[duplicate],
            &[CharacterMeshInstance {
                linear_velocity: WorldVec::new(12.0, 0.0, 0.0),
                ..mesh
            }],
        )
        .unwrap();
    assert_eq!(second.motion_after.support_entity, Some(mesh_entity));
    assert_eq!(second.motion_after.collision_world_hash, world_hash);
    assert!((second.platform.unwrap().carried_displacement.x - 0.2).abs() < 1.0e-4);
    assert!(second.displacement.x > 0.19);

    // A geometry replacement is a topology change even when the same retained
    // instance remains admitted. It must clear the old support continuation;
    // the current mesh can then be reacquired without carrying the old pose
    // delta as if it were a platform movement.
    walker.translate(mesh_entity, Vec3::new(0.2, 0.0, 0.0));
    let changed_asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(101),
        vec![
            [-1.4, 0.0, -1.5],
            [1.5, 0.0, -1.5],
            [-1.5, 0.0, 1.5],
            [1.5, 0.0, 1.5],
        ],
        vec![[0, 2, 1], [1, 2, 3]],
    )
    .unwrap();
    scene
        .apply_static_mesh_residency(
            [changed_asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(101),
                asset: StaticMeshAssetId(101),
                transform: StaticMeshTransform {
                    translation: [0.4, 1.0, 0.0],
                    ..StaticMeshTransform::IDENTITY
                },
            }],
            [],
            [],
        )
        .unwrap();
    let third = walker
        .step_among(
            &mut service,
            &scene,
            &config,
            command(3, Vec2::ZERO),
            &[duplicate],
            &[CharacterMeshInstance {
                linear_velocity: WorldVec::ZERO,
                angular_velocity: WorldVec::ZERO,
                ..mesh
            }],
        )
        .unwrap();
    assert_ne!(third.motion_after.collision_world_hash, world_hash);
    assert!(third.platform.is_some_and(|platform| {
        platform.support == CharacterSupporter::Entity(mesh_entity)
            && platform.carried_displacement.x.abs() < 0.05
    }));
}

#[test]
fn static_mesh_aabb_hole_remains_passable_and_unadmitted_mesh_is_collision_only() {
    let scene = hollow_frame_scene();
    let mesh_entity = EntityId::new(2);
    let mut walker =
        Walker::at(Vec3::new(0.0, 1.9, 0.0)).with_entity(mesh_entity, Vec3::new(0.0, 1.0, 0.0));
    let receipt = walker
        .step_among(
            &mut CharacterControllerService::default(),
            &scene,
            &CharacterControllerConfig::default(),
            command(1, Vec2::ZERO),
            &[],
            &[],
        )
        .unwrap();
    assert!(!receipt.motion_after.grounded);
    assert!(receipt.ground.is_none());
    assert!(receipt.motion_after.support_entity.is_none());
}

#[test]
fn platform_translation_and_rotation_carry_flags_are_independent() {
    let setup = || {
        let platform = EntityId::new(2);
        let walker = Walker::at(Vec3::new(0.5, 1.9, 0.0)).with_box(
            platform,
            Vec3::new(0.0, 0.75, 0.0),
            Vec3::new(-1.0, -0.25, -1.0),
            Vec3::new(1.0, 0.25, 1.0),
        );
        (platform, walker)
    };
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();

    let (platform, mut walker) = setup();
    let mut service = CharacterControllerService::default();
    let mut config = CharacterControllerConfig::default();
    config.platform.carry_translation = false;
    config.platform.carry_rotation = true;
    walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    walker.translate(platform, Vec3::new(0.2, 0.0, 0.0));
    let receipt = walker
        .step(&mut service, &scene, &config, command(2, Vec2::ZERO))
        .unwrap();
    assert!(receipt.platform.unwrap().carried_displacement.length() < 1.0e-5);

    let (platform, mut walker) = setup();
    let mut service = CharacterControllerService::default();
    let mut config = CharacterControllerConfig::default();
    config.platform.carry_translation = false;
    config.platform.carry_rotation = true;
    walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    let half = std::f32::consts::FRAC_PI_4;
    walker.pose(platform).rotation = Quat {
        x: 0.0,
        y: half.sin(),
        z: 0.0,
        w: half.cos(),
    };
    let receipt = walker
        .step(&mut service, &scene, &config, command(2, Vec2::ZERO))
        .unwrap();
    assert!(receipt.platform.unwrap().carried_displacement.length() > 0.4);
}

#[test]
fn external_impulse_remains_separate_from_controlled_velocity() {
    let scene = floor_scene();
    let mut walker = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    let mut impulse = command(2, Vec2::new(0.0, 1.0));
    impulse.external_impulse = Vec3::new(2.0, 0.0, 0.0);
    let receipt = walker.step(&mut service, &scene, &config, impulse).unwrap();
    assert!(receipt.motion_after.external_velocity.x > 1.9);
    assert!(receipt.motion_after.controlled_velocity.z < 0.0);
    assert!(receipt.displacement.x > 0.0);
}

#[test]
fn ceiling_stops_upward_velocity_without_bounce() {
    let mut voxels = floor_scene().solid_voxels().to_vec();
    voxels.push([0, 3, 0]);
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let mut walker = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    let mut hit = None;
    for sequence in 2..=90 {
        let mut input = command(sequence, Vec2::ZERO);
        input.jump_pressed = sequence == 2;
        let receipt = walker.step(&mut service, &scene, &config, input).unwrap();
        if receipt.blocks.contains(&CharacterBlockKind::Ceiling) {
            hit = Some(receipt);
            break;
        }
    }
    let receipt = hit.expect("jump should reach the low ceiling");
    assert!(receipt.motion_after.controlled_velocity.y <= 0.0);
    assert!(receipt.position_after.y <= 2.1 + 1.0e-4);
}

#[test]
fn unresolved_deep_overlap_is_refused() {
    let scene = floor_scene();
    let blocker = EntityId::new(2);
    let mut walker = Walker::at(Vec3::new(0.0, 1.9, 0.0)).with_box(
        blocker,
        Vec3::new(0.0, 1.9, 0.0),
        Vec3::new(-2.0, -2.0, -2.0),
        Vec3::new(2.0, 2.0, 2.0),
    );
    let mut config = CharacterControllerConfig::default();
    config.recovery.maximum_distance = 0.05;
    config.recovery.maximum_speed = 1.0;
    config.solver.maximum_recovery_passes = 1;
    let error = walker
        .step(
            &mut CharacterControllerService::default(),
            &scene,
            &config,
            command(1, Vec2::ZERO),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        CharacterControllerError::UnresolvedPenetration { .. }
    ));
}

#[test]
fn generated_commands_remain_finite_and_within_solver_bounds() {
    let mut voxels = floor_scene().solid_voxels().to_vec();
    for y in 1..=4 {
        for z in -5..=5 {
            voxels.push([3, y, z]);
        }
    }
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let mut walker = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut seed = 0x9e37_79b9u32;
    for sequence in 1..=512 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let x = ((seed & 0xffff) as f32 / 32767.5) - 1.0;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let y = ((seed & 0xffff) as f32 / 32767.5) - 1.0;
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(x, y)),
            )
            .unwrap();
        let p = receipt.position_after;
        let v = receipt.motion_after.controlled_velocity + receipt.motion_after.external_velocity;
        assert!([p.x, p.y, p.z, v.x, v.y, v.z]
            .into_iter()
            .all(f32::is_finite));
        assert!(receipt.cast_count <= config.solver.maximum_queries_per_step);
        assert!(receipt.contacts.len() <= usize::from(config.solver.maximum_contacts));
        assert!(receipt.recovery_passes <= config.solver.maximum_recovery_passes);
        assert!(
            receipt.displacement.length() <= config.solver.maximum_displacement_per_step + 1.0e-4
        );
    }
}

#[test]
fn standable_ramp_climbs_while_over_limit_ramp_blocks_and_slides() {
    let run = |scene: VoxelCollisionScene, mut config: CharacterControllerConfig| {
        config.surface.maximum_step_height = 0.0;
        let mut walker = character(1.9);
        let mut service = CharacterControllerService::default();
        let mut receipts = Vec::new();
        for sequence in 1..=90 {
            receipts.push(
                walker
                    .step(
                        &mut service,
                        &scene,
                        &config,
                        command(sequence, Vec2::new(0.0, 1.0)),
                    )
                    .unwrap(),
            );
        }
        receipts
    };
    let below = run(ramp_scene(2.0), CharacterControllerConfig::default());
    assert!(below.iter().any(|receipt| receipt.position_after.y > 2.1));
    assert!(below.iter().any(|receipt| receipt.ground.is_some()));

    let at_limit_rise = 4.0
        * CharacterControllerConfig::default()
            .surface
            .maximum_slope_radians
            .tan();
    let at_limit = run(
        ramp_scene(f64::from(at_limit_rise)),
        CharacterControllerConfig::default(),
    );
    assert!(at_limit
        .iter()
        .any(|receipt| receipt.position_after.y > 2.1));

    let above = run(ramp_scene(7.0), CharacterControllerConfig::default());
    assert!(above
        .iter()
        .any(|receipt| receipt.blocks.contains(&CharacterBlockKind::SteepSlope)));
    assert!(above.iter().all(|receipt| receipt.position_after.y < 2.2));
}

/// Hilly ground in metre squares: a hollow whose far side climbs at 22 to 30
/// degrees, so a capsule on it touches two or three triangles at once.
fn hollow_scene() -> VoxelCollisionScene {
    const HEIGHTS: [[f64; 15]; 11] = [
        [
            13.1, 12.6, 12.2, 11.7, 11.2, 10.8, 10.4, 10.0, 9.6, 9.3, 9.1, 9.0, 9.0, 9.0, 9.2,
        ],
        [
            13.3, 12.8, 12.3, 11.8, 11.4, 11.0, 10.6, 10.2, 9.8, 9.4, 9.3, 9.2, 9.1, 9.2, 9.3,
        ],
        [
            13.5, 13.0, 12.5, 12.0, 11.6, 11.1, 10.8, 10.4, 10.0, 9.6, 9.5, 9.4, 9.3, 9.3, 9.4,
        ],
        [
            13.7, 13.2, 12.7, 12.2, 11.8, 11.4, 11.0, 10.6, 10.2, 9.9, 9.8, 9.7, 9.6, 9.6, 9.6,
        ],
        [
            13.9, 13.5, 13.0, 12.5, 12.1, 11.7, 11.3, 11.0, 10.6, 10.4, 10.2, 10.0, 9.9, 9.9, 9.9,
        ],
        [
            14.2, 13.7, 13.3, 12.8, 12.4, 12.1, 11.7, 11.3, 11.0, 10.8, 10.6, 10.5, 10.4, 10.3,
            10.3,
        ],
        [
            14.5, 14.0, 13.6, 13.3, 12.9, 12.5, 12.1, 11.7, 11.5, 11.3, 11.1, 11.0, 10.8, 10.7,
            10.7,
        ],
        [
            14.7, 14.4, 14.0, 13.7, 13.3, 12.9, 12.5, 12.2, 12.0, 11.8, 11.7, 11.5, 11.3, 11.2,
            11.1,
        ],
        [
            15.1, 14.7, 14.4, 14.1, 13.8, 13.4, 13.0, 12.7, 12.5, 12.4, 12.2, 12.0, 11.8, 11.6,
            11.5,
        ],
        [
            15.4, 15.1, 14.8, 14.5, 14.2, 13.8, 13.4, 13.2, 13.0, 12.9, 12.7, 12.5, 12.3, 12.0,
            11.8,
        ],
        [
            15.7, 15.4, 15.1, 14.8, 14.5, 14.1, 13.8, 13.7, 13.5, 13.3, 13.1, 12.9, 12.7, 12.4,
            12.1,
        ],
    ];
    let corner = |row: usize, column: usize| (row * 15 + column) as u32;
    let mut scene = floor_scene();
    let asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(1),
        (0..11)
            .flat_map(|row| (0..15).map(move |column| (row, column)))
            .map(|(row, column)| [column as f64, HEIGHTS[row][column], row as f64])
            .collect(),
        (0..10)
            .flat_map(|row| (0..14).map(move |column| (row, column)))
            .flat_map(|(row, column)| {
                let [a, b, c, d] = [
                    corner(row, column),
                    corner(row, column + 1),
                    corner(row + 1, column),
                    corner(row + 1, column + 1),
                ];
                [[a, c, b], [b, c, d]]
            })
            .collect(),
    )
    .unwrap();
    scene
        .replace_static_mesh_colliders(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

#[test]
fn a_walk_out_of_a_hollow_is_not_held_by_the_ground_it_leaves() {
    let scene = hollow_scene();
    let config = CharacterControllerConfig::default();
    // Up the far side, in every direction that climbs it, from low in it.
    for heading in [-0.2_f32, 0.0, 0.2, 0.4, 0.6, 0.8] {
        let mut walker = Walker::at(Vec3::new(11.0, 10.6, 2.5));
        let mut service = CharacterControllerService::default();
        let mut step = |walker: &mut Walker, sequence, ahead| {
            walker
                .step(
                    &mut service,
                    &scene,
                    &config,
                    CharacterControllerCommand {
                        heading_yaw_radians: std::f32::consts::PI + heading,
                        ..command(sequence, Vec2::new(0.0, ahead))
                    },
                )
                .unwrap()
        };
        for sequence in 1..=30 {
            step(&mut walker, sequence, 0.0);
        }
        let from = walker.position;
        let mut slowest = f32::INFINITY;
        for sequence in 31..=90 {
            let receipt = step(&mut walker, sequence, 1.0);
            let moved = receipt.position_after - receipt.position_before;
            if sequence > 50 {
                slowest = slowest.min(moved.x.hypot(moved.z) * 60.0);
            }
        }
        assert!(walker.position.y > from.y + 0.5, "{heading}: climbed");
        assert!(
            slowest > 0.6 * config.ground.forward_speed,
            "{heading}: held at {slowest} m/s"
        );
    }
}

#[test]
fn live_voxel_edit_beneath_character_invalidates_support_and_continues() {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, [[0, 0, 0]]).unwrap();
    let mut walker = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let grounded = walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();
    assert!(grounded.motion_after.grounded);
    VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [0, 0, 0] }]).unwrap();
    let falling = walker
        .step(&mut service, &scene, &config, command(2, Vec2::ZERO))
        .unwrap();
    assert!(!falling.motion_after.grounded);
    assert!(falling.motion_after.controlled_velocity.y < 0.0);
    assert_ne!(
        grounded.motion_after.collision_world_hash,
        falling.motion_after.collision_world_hash
    );
}

#[test]
fn fixed_step_partitions_are_repeatable_and_near_equivalent() {
    let simulate = |dt: f32, count: u64| {
        let scene = floor_scene();
        let mut walker = character(1.9);
        let config = CharacterControllerConfig::default();
        let mut service = CharacterControllerService::default();
        for sequence in 1..=count {
            let mut input = command(sequence, Vec2::new(0.0, 1.0));
            input.step_seconds = dt;
            walker.step(&mut service, &scene, &config, input).unwrap();
        }
        walker.position
    };
    let sixty_a = simulate(1.0 / 60.0, 60);
    let sixty_b = simulate(1.0 / 60.0, 60);
    assert_eq!(sixty_a, sixty_b);
    // Slower than the solver integrates at once (1/15 s), a step is solved
    // as sub-steps, so every fixed rate the runtime admits walks alike.
    for (hz, count) in [(30.0, 30), (10.0, 10), (4.0, 4), (1.0, 1)] {
        let slower = simulate(1.0 / hz, count);
        assert!(
            (sixty_a.z - slower.z).abs() < 0.2,
            "60 Hz {sixty_a:?}, {hz} Hz {slower:?}"
        );
        assert!(
            (sixty_a.y - slower.y).abs() < 0.05,
            "60 Hz {sixty_a:?}, {hz} Hz {slower:?}"
        );
    }
}

#[test]
fn a_long_step_matches_the_same_interval_in_solver_steps() {
    let scene = floor_scene();
    let config = CharacterControllerConfig::default();
    let run = |steps: &[f32]| {
        let mut walker = character(1.9);
        let mut service = CharacterControllerService::default();
        let mut receipts = Vec::new();
        for (index, seconds) in steps.iter().enumerate() {
            let mut input = command(index as u64 + 1, Vec2::new(0.3, 1.0));
            input.step_seconds = *seconds;
            input.jump_pressed = index == 0;
            receipts.push(walker.step(&mut service, &scene, &config, input).unwrap());
        }
        receipts
    };
    let long = run(&[0.2]);
    let short = run(&[0.2 / 3.0; 3]);
    let (long, last) = (&long[0], short.last().unwrap());
    assert!((long.position_after - last.position_after).length() < 1.0e-4);
    assert!(
        (long.motion_after.controlled_velocity - last.motion_after.controlled_velocity).length()
            < 1.0e-4
    );
    // The receipt covers the whole command: from before its first sub-step
    // to after its last, with the work of all of them.
    assert_eq!(long.position_before, short[0].position_before);
    assert_eq!(long.motion_before, short[0].motion_before);
    assert_eq!(
        long.displacement,
        long.position_after - long.position_before
    );
    assert_eq!(
        long.cast_count,
        short.iter().map(|receipt| receipt.cast_count).sum::<u16>()
    );
    assert_eq!(long.motion_after.last_command_sequence, 1);
}

#[test]
fn one_hertz_steps_fall_land_and_jump_within_the_solver_envelope() {
    let scene = floor_scene();
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    // Falling for a second reaches 20 m/s, so one unsplit second would ask
    // for 20 m, beyond the 10 m displacement envelope.
    let mut walker = character(60.0);
    let mut sequence = 0;
    let landed = loop {
        sequence += 1;
        let mut input = command(sequence, Vec2::ZERO);
        input.step_seconds = 1.0;
        let receipt = walker.step(&mut service, &scene, &config, input).unwrap();
        if receipt.motion_after.grounded || sequence == 5 {
            break receipt;
        }
    };
    assert!(landed.motion_after.grounded, "{landed:?}");
    assert_eq!(sequence, 3, "58 m takes about 2.4 s at 20 m/s²");
    assert!((landed.position_after.y - 1.9).abs() < 0.05);
    // A jump over a slow step follows its arc: an unsplit half second would
    // rise at the full jump speed (7 m/s) for all of it, 3.5 m.
    let mut jump = command(sequence + 1, Vec2::ZERO);
    jump.step_seconds = 0.5;
    jump.jump_pressed = true;
    let rising = walker.step(&mut service, &scene, &config, jump).unwrap();
    let rise = rising.position_after.y - 1.92;
    assert!(!rising.motion_after.grounded);
    assert!((0.8..1.6).contains(&rise), "{rise} m");
    assert!(
        rising.motion_after.controlled_velocity.y < 0.0,
        "past the peak"
    );
    let mut fall = command(sequence + 2, Vec2::ZERO);
    fall.step_seconds = 1.0;
    let landed = walker.step(&mut service, &scene, &config, fall).unwrap();
    assert!(landed.motion_after.grounded);
}

#[test]
fn steps_are_solved_up_to_a_second_and_under_a_millisecond_with_a_perception() {
    let scene = floor_scene();
    let config = CharacterControllerConfig::default();
    for (seconds, admitted, perceived) in [
        (0.0, false, None),
        (-0.01, false, None),
        (f32::NAN, false, None),
        // Its reciprocal overflows: the step divides by it.
        (1.0e-39, false, None),
        (0.0005, true, Some("stepSeconds")),
        (0.001, true, None),
        (1.0 / 15.0 + 0.01, true, None),
        (1.0, true, None),
        (1.01, false, None),
    ] {
        let mut walker = character(1.9);
        let mut service = CharacterControllerService::default();
        let mut input = command(1, Vec2::ZERO);
        input.step_seconds = seconds;
        let result = walker.step(&mut service, &scene, &config, input);
        assert_eq!(result.is_ok(), admitted, "{seconds} s: {result:?}");
        match result {
            Ok(receipt) => assert_eq!(receipt.perceived.command, perceived, "{seconds} s"),
            Err(error) => assert!(matches!(error, CharacterControllerError::InvalidCommand)),
        }
    }
}

#[test]
fn an_intent_past_one_is_clamped_and_perceived() {
    let scene = floor_scene();
    let config = CharacterControllerConfig::default();
    let solve = |intent| {
        let mut walker = character(1.9);
        walker
            .step(
                &mut CharacterControllerService::default(),
                &scene,
                &config,
                command(1, intent),
            )
            .unwrap()
    };
    let within = solve(Vec2::new(0.0, 1.0));
    let past = solve(Vec2::new(0.0, 1.01));
    assert_eq!(within.perceived.command, None);
    assert_eq!(past.perceived.command, Some("planarIntent"));
    assert_eq!(past.wish_velocity, within.wish_velocity);
    assert_eq!(past.motion_after, within.motion_after);
    assert!(matches!(
        command(1, Vec2::new(0.0, 1.01)).validate_against(&config),
        Err(CharacterControllerError::InvalidCommand)
    ));
    let mut walker = character(1.9);
    assert!(matches!(
        walker.step(
            &mut CharacterControllerService::default(),
            &scene,
            &config,
            command(1, Vec2::new(f32::NAN, 0.0))
        ),
        Err(CharacterControllerError::InvalidCommand)
    ));
}

#[test]
fn floor_snap_and_open_ledge_have_distinct_support_outcomes() {
    let scene = floor_scene();
    let mut walker = character(2.05);
    let config = CharacterControllerConfig::default();
    let snapped = walker
        .step(
            &mut CharacterControllerService::default(),
            &scene,
            &config,
            command(1, Vec2::ZERO),
        )
        .unwrap();
    assert!(snapped.motion_after.grounded);
    assert!(snapped.ground.unwrap().snapped_distance > 0.1);
    assert!(snapped.position_after.y < 1.93);

    let ledge_scene = VoxelCollisionScene::from_solid_voxels(
        1.0,
        8,
        (-4..=4).flat_map(|x| (0..=4).map(move |z| [x, 0, z])),
    )
    .unwrap();
    let mut walker = character(1.9);
    let mut service = CharacterControllerService::default();
    let mut airborne = None;
    for sequence in 1..=90 {
        let receipt = walker
            .step(
                &mut service,
                &ledge_scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        if !receipt.motion_after.grounded {
            airborne = Some(receipt);
            break;
        }
    }
    let airborne = airborne.expect("walking beyond finite floor should leave support");
    assert!(airborne.ground.is_none());
    assert!(airborne.motion_after.controlled_velocity.y <= 0.0);
}

#[test]
fn floor_wall_lip_retains_stable_support_at_rest_and_under_pressure() {
    let scene = floor_wall_lip_scene();
    let mut walker = Walker::at(Vec3::new(0.5, 1.9, 1.350_6));
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();

    let mut previous_grounded = None;
    let mut grounded_transitions = 0;
    let mut saw_rejected_wall_with_accepted_support = false;
    for sequence in 1..=120 {
        let receipt = walker
            .step(&mut service, &scene, &config, command(sequence, Vec2::ZERO))
            .unwrap();
        if previous_grounded.is_some_and(|grounded| grounded != receipt.motion_after.grounded) {
            grounded_transitions += 1;
        }
        previous_grounded = Some(receipt.motion_after.grounded);
        if let Some(probe) = receipt.floor_probe {
            if let Some(rejected) = probe.rejected_hit {
                assert_eq!(rejected.kind, CharacterContactKind::Wall);
                assert!(probe.accepted_support.is_some());
                saw_rejected_wall_with_accepted_support = true;
            }
        }
        assert!(
            receipt.motion_after.grounded,
            "floor support was lost at idle sequence {sequence}: {receipt:?}"
        );
        assert!((receipt.position_after.y - 1.9).abs() < 1.0e-4);
    }
    assert_eq!(grounded_transitions, 0);
    assert!(saw_rejected_wall_with_accepted_support);

    let pressure_start = walker.position;
    let mut saw_wall = false;
    for sequence in 121..=240 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        saw_wall |= receipt.blocks.contains(&CharacterBlockKind::Wall);
        assert!(
            receipt.motion_after.grounded,
            "floor support was lost under wall pressure at sequence {sequence}: {receipt:?}"
        );
        assert!((receipt.position_after.y - pressure_start.y).abs() < 1.0e-4);
        assert!(receipt.motion_after.controlled_velocity.y.abs() < 1.0e-4);
        assert!(receipt.position_after.z >= 1.349);
        assert!(receipt.step.is_none_or(|step| !step.accepted));
    }
    assert!(saw_wall);
}

#[test]
fn trench_ledge_within_step_limit_climbs_to_real_upper_support() {
    let scene = craftsurvive_trench_scene();
    let mut walker = Walker::at(Vec3::new(0.5, 3.875, 5.307_7));
    let mut config = CharacterControllerConfig::default();
    config.shape.standing_height = 1.75;
    config.shape.crouched_height = 1.0;
    config.shape.radius = 0.3;
    config.shape.contact_skin = 0.015;
    config.ground.forward_speed = 7.0;
    config.ground.backward_speed = 7.0;
    config.ground.strafe_speed = 7.0;
    config.ground.acceleration = 48.0;
    config.ground.braking = 58.0;
    config.ground.friction = 9.0;
    config.surface.maximum_step_height = 1.05;
    config.surface.floor_snap_distance = 0.25;

    let mut service = CharacterControllerService::default();
    let mut minimum_y = f32::INFINITY;
    let mut maximum_y = f32::NEG_INFINITY;
    let mut accepted_steps = 0;
    for sequence in 1..=240 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        minimum_y = minimum_y.min(receipt.position_after.y);
        maximum_y = maximum_y.max(receipt.position_after.y);
        accepted_steps += usize::from(receipt.step.is_some_and(|step| step.accepted));
    }
    let final_position = walker.position;
    assert_eq!(accepted_steps, 1, "one supported climb onto the 1 m ledge");
    assert!(
        (final_position.y - 4.89).abs() < 0.002,
        "must settle on the real upper tread, not bounce back to the trench: {final_position:?}"
    );
    assert!(
        maximum_y < 5.0,
        "unexpected vertical excursion: {maximum_y}"
    );
    assert!(
        minimum_y >= 3.87,
        "trench pressure dropped to y={minimum_y}"
    );
    assert!(final_position.z < 5.0);
    assert!(walker.motion.grounded);
}

/// A built floor 0.4 m above the ground whose edge lies under a doorway's
/// lintel, 2.25 m above the floor's top.
fn ledge_under_lintel_scene() -> VoxelCollisionScene {
    const GROUND: f64 = 1.0;
    const LEDGE_TOP: f64 = GROUND + 0.4;
    const LINTEL_BOTTOM: f64 = LEDGE_TOP + 2.25;
    let mut scene = floor_scene();
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    let mut add_box = |min: [f64; 3], max: [f64; 3]| {
        let first = positions.len() as u32;
        for corner in 0..8 {
            positions.push([
                if corner & 1 == 0 { min[0] } else { max[0] },
                if corner & 2 == 0 { min[1] } else { max[1] },
                if corner & 4 == 0 { min[2] } else { max[2] },
            ]);
        }
        for [a, b, c, d] in [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ] {
            triangles.push([first + a, first + b, first + c]);
            triangles.push([first + a, first + c, first + d]);
        }
    };
    add_box([-2.0, GROUND, -3.0], [2.0, LEDGE_TOP, -0.25]);
    add_box(
        [-2.0, LINTEL_BOTTOM, -0.45],
        [2.0, LINTEL_BOTTOM + 0.5, -0.15],
    );
    let asset = StaticMeshColliderAsset::new(StaticMeshAssetId(43), positions, triangles).unwrap();
    scene
        .replace_static_mesh_colliders(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(43),
                asset: StaticMeshAssetId(43),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

#[test]
fn a_low_step_under_a_lintel_lifts_only_as_far_as_the_headroom_allows() {
    let scene = ledge_under_lintel_scene();
    let mut config = CharacterControllerConfig::default();
    config.shape.standing_height = 1.75;
    config.shape.radius = 0.3;
    config.shape.contact_skin = 0.015;
    config.surface.maximum_step_height = 1.05;
    let lower = WorldPos::new(0.0, 1.0, 0.5);
    let upper = WorldPos::new(0.0, 1.4, -0.8);
    assert!(character_edge_is_traversable(&scene, &config, lower, upper).unwrap());

    let mut walker = Walker::at(Vec3::new(0.0, 1.89, 1.0));
    let mut service = CharacterControllerService::default();
    let mut accepted_steps = 0;
    for sequence in 1..=120 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        accepted_steps += usize::from(receipt.step.is_some_and(|step| step.accepted));
        if receipt.position_after.z < -1.0 {
            break;
        }
    }
    let position = walker.position;
    assert_eq!(accepted_steps, 1, "one step onto the floor");
    assert!(
        position.z < -1.0 && (position.y - 2.29).abs() < 0.002,
        "walked in through the doorway onto the floor: {position:?}"
    );
}

#[test]
fn thin_trailing_ledge_cannot_manufacture_an_upward_step() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let floor = EntityId::new(2);
    let edge = EntityId::new(3);
    let mut walker = Walker::at(Vec3::new(0.0, 1.9, 0.6))
        .with_box(
            floor,
            Vec3::new(0.0, 0.5, 0.0),
            Vec3::new(-4.0, -0.5, -4.0),
            Vec3::new(4.0, 0.5, 4.0),
        )
        // A 4 cm-deep raised strip has a vertical riser but no tread at the
        // raised endpoint. The broad capsule can brush its trailing top edge
        // while the central and leading footprint remain over the lower floor.
        .with_box(
            edge,
            Vec3::new(0.0, 1.5, 0.0),
            Vec3::new(-2.0, -0.5, -0.02),
            Vec3::new(2.0, 0.5, 0.02),
        );
    let mut config = CharacterControllerConfig::default();
    config.surface.maximum_step_height = 1.05;
    let mut service = CharacterControllerService::default();
    walker
        .step(&mut service, &scene, &config, command(1, Vec2::ZERO))
        .unwrap();

    let mut attempted = false;
    for sequence in 2..=120 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        attempted |= receipt.step.is_some();
        assert!(
            receipt.step.is_none_or(|step| !step.accepted),
            "an unsupported trailing edge must not authorize an up-step: {receipt:?}"
        );
        assert!(
            receipt.position_after.y <= 1.901,
            "the raised edge must not manufacture height: {receipt:?}"
        );
    }
    assert!(
        attempted,
        "the controller should evaluate the raised edge as a step candidate"
    );
}

#[test]
fn character_can_retreat_from_rejected_trench_step() {
    let scene = craftsurvive_trench_scene();
    let mut walker = Walker::at(Vec3::new(0.5, 3.875, 5.307_7));
    let mut config = CharacterControllerConfig::default();
    config.shape.standing_height = 1.75;
    config.shape.crouched_height = 1.0;
    config.shape.radius = 0.3;
    config.shape.contact_skin = 0.015;
    config.ground.forward_speed = 7.0;
    config.ground.backward_speed = 7.0;
    config.ground.strafe_speed = 7.0;
    config.ground.acceleration = 48.0;
    config.ground.braking = 58.0;
    config.ground.friction = 9.0;
    config.surface.maximum_step_height = 1.05;
    config.surface.floor_snap_distance = 0.25;

    let mut service = CharacterControllerService::default();
    for sequence in 1..=120 {
        walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
    }
    let pressed = walker.position;
    let mut first_retreat = None;
    for sequence in 121..=180 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, -1.0)),
            )
            .unwrap();
        first_retreat.get_or_insert((receipt.displacement, receipt.step));
    }
    let retreated = walker.position;
    assert!(
        retreated.z > pressed.z + 0.25,
        "character remained trapped at the trench lip: pressed={pressed:?}, retreated={retreated:?}"
    );
    let (first_displacement, first_step) = first_retreat.unwrap();
    assert!(
        first_displacement.z > 0.0 && first_step.is_none(),
        "the first separating command must move without retrying the rejected step: displacement={first_displacement:?}, step={first_step:?}"
    );
}

#[test]
fn buffered_jump_fires_after_landing_and_coyote_jump_fires_once() {
    let scene = floor_scene();
    let mut walker = character(2.25);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut jumped = false;
    for sequence in 1..=60 {
        let mut input = command(sequence, Vec2::ZERO);
        input.jump_pressed = sequence == 1;
        let receipt = walker.step(&mut service, &scene, &config, input).unwrap();
        if receipt.motion_after.controlled_velocity.y > 1.0 {
            jumped = true;
            assert_eq!(receipt.motion_after.jump_buffer_remaining, 0.0);
            break;
        }
    }
    assert!(jumped, "buffered input should be consumed after landing");

    let ledge_scene = VoxelCollisionScene::from_solid_voxels(
        1.0,
        8,
        (-4..=4).flat_map(|x| (0..=4).map(move |z| [x, 0, z])),
    )
    .unwrap();
    let mut walker = character(1.9);
    let mut service = CharacterControllerService::default();
    let mut sequence = 0;
    loop {
        sequence += 1;
        let receipt = walker
            .step(
                &mut service,
                &ledge_scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        if !receipt.motion_after.grounded {
            break;
        }
        assert!(sequence < 90);
    }
    sequence += 1;
    let mut input = command(sequence, Vec2::new(0.0, 1.0));
    input.jump_pressed = true;
    let jumped = walker
        .step(&mut service, &ledge_scene, &config, input)
        .unwrap();
    assert!(jumped.motion_after.controlled_velocity.y > 0.0);
    sequence += 1;
    let held = CharacterControllerCommand {
        jump_held: true,
        ..command(sequence, Vec2::new(0.0, 1.0))
    };
    let after = walker
        .step(&mut service, &ledge_scene, &config, held)
        .unwrap();
    assert!(after.motion_after.controlled_velocity.y < jumped.motion_after.controlled_velocity.y);
}

/// A standing jump across a gap gains air speed at the controller's air
/// acceleration and lands when the floor snap reaches the floor: 7 m/s under
/// 20 m/s² is 0.7 s back to the floor, which at an instant 5 m/s would carry
/// 3.5 m, but it snaps onto the floor from 0.25 m above 0.66 s in, and gaining
/// 60 m/s each second it carries 3.1 m by then. The controller makes the jump
/// it admits at any step rate.
#[test]
fn a_standing_jump_carries_only_what_air_acceleration_reaches() {
    // Floors 1 m high from z = 0 to 4 and from z = -8 to -2.
    let scene = VoxelCollisionScene::from_solid_voxels(
        1.0,
        8,
        (-2..=2).flat_map(|x| {
            (-8..=3)
                .filter(|z| !(-2..0).contains(z))
                .map(move |z| [x, 0, z])
        }),
    )
    .unwrap();
    let config = CharacterControllerConfig::default();
    let start = WorldPos::new(0.5, 1.0, 0.5);
    let near = WorldPos::new(0.5, 1.0, -2.5);
    let far = WorldPos::new(0.5, 1.0, -2.7);
    assert_eq!(
        character_jump_outcome(&scene, &config, start, far, 1.0).unwrap(),
        CharacterJumpOutcome::GapTooWide
    );
    assert_eq!(
        character_jump_outcome(&scene, &config, start, near, 1.0).unwrap(),
        CharacterJumpOutcome::Traversable
    );

    // It jumps standing still and holds toward the landing from the step that
    // ends after the model's departure, the landing less (3 / 5 + 1 / 24) s.
    let landing = (7.0 + (49.0f32 - 10.0).sqrt()) / 20.0;
    let departure = landing - (3.0 / 5.0 + 1.0 / 24.0);
    for hz in [30.0f32, 60.0, 240.0] {
        let dt = 1.0 / hz;
        let mut walker = Walker::at(Vec3::new(0.5, 1.92, 0.5));
        let mut service = CharacterControllerService::default();
        let mut step = |walker: &mut Walker, sequence: u64, intent: Vec2, jump: bool| {
            let input = CharacterControllerCommand {
                planar_intent: intent,
                jump_pressed: jump,
                ..CharacterControllerCommand::idle(dt, sequence)
            };
            walker.step(&mut service, &scene, &config, input).unwrap()
        };
        assert!(
            step(&mut walker, 1, Vec2::ZERO, false)
                .motion_after
                .grounded
        );
        assert!(!step(&mut walker, 2, Vec2::ZERO, true).motion_after.grounded);
        let mut landed = None;
        for tick in 1..(3.0 * hz) as u64 {
            let ends = (tick + 1) as f32 * dt;
            let intent = if ends > departure {
                Vec2::new(0.0, 1.0)
            } else {
                Vec2::ZERO
            };
            let receipt = step(&mut walker, tick + 2, intent, false);
            if receipt.motion_after.grounded {
                landed = Some(receipt.position_after);
                break;
            }
        }
        let landed = landed.unwrap_or_else(|| panic!("{hz} Hz: never landed"));
        assert!(
            landed.y > 1.9 && f64::from(landed.z) <= near.z,
            "{hz} Hz: landed at {landed:?}"
        );
    }
}

#[test]
fn a_long_drop_moves_across_soon_enough_to_leave_the_start() {
    // A floor 1 m high from z = 0 to 4, and one 5 m lower from z = -8 to -1.
    let scene = VoxelCollisionScene::from_solid_voxels(
        1.0,
        8,
        (-2..=2).flat_map(|x| {
            (0..4)
                .map(move |z| [x, 0, z])
                .chain((-8..-1).map(move |z| [x, -5, z]))
        }),
    )
    .unwrap();
    let config = CharacterControllerConfig::default();
    let start = WorldPos::new(0.5, 1.0, 0.5);
    let end = WorldPos::new(0.5, -4.0, -1.5);
    let plan = character_jump_plan(&scene, &config, start, end, 5.5).unwrap();
    assert_eq!(plan.outcome, CharacterJumpOutcome::Traversable);
    // Arriving over the end as it lands means holding toward it from when it
    // falls 5 m, less (2 / 5 + 1 / 24) s: after it is back down at the start.
    let late = (7.0 + 249.0f64.sqrt()) / 20.0 - (2.0 / 5.0 + 1.0 / 24.0);
    assert!(plan.departure < late, "{plan:?}");

    let fly = |hz: f32, departure: f64| {
        let dt = 1.0 / hz;
        let mut walker = Walker::at(Vec3::new(0.5, 1.92, 0.5));
        let mut service = CharacterControllerService::default();
        let mut step = |walker: &mut Walker, sequence: u64, intent: Vec2, jump: bool| {
            let input = CharacterControllerCommand {
                planar_intent: intent,
                jump_pressed: jump,
                ..CharacterControllerCommand::idle(dt, sequence)
            };
            walker.step(&mut service, &scene, &config, input).unwrap()
        };
        assert!(
            step(&mut walker, 1, Vec2::ZERO, false)
                .motion_after
                .grounded
        );
        assert!(!step(&mut walker, 2, Vec2::ZERO, true).motion_after.grounded);
        for tick in 1..(3.0 * hz) as u64 {
            let ends = f64::from((tick + 1) as f32 * dt);
            let intent = if ends > departure {
                Vec2::new(0.0, 1.0)
            } else {
                Vec2::ZERO
            };
            let receipt = step(&mut walker, tick + 2, intent, false);
            if receipt.motion_after.grounded {
                return receipt.position_after;
            }
        }
        panic!("{hz} Hz: never landed");
    };
    for hz in [30.0f32, 60.0, 240.0] {
        // Landing short of the end's centre would take holding from later
        // still, which only keeps it over the start longer.
        for later in [0.0, 0.05, 0.1, 0.2] {
            let back = fly(hz, late + later);
            assert!(
                back.y > 1.5,
                "{hz} Hz: holding from {} landed at {back:?}",
                late + later
            );
        }
        let landed = fly(hz, plan.departure);
        assert!(
            landed.y < -3.0 && landed.z < -1.0,
            "{hz} Hz: holding from {} landed at {landed:?}",
            plan.departure
        );
    }
}

#[test]
fn descending_step_uses_floor_snap_without_manufacturing_an_up_step() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let upper = EntityId::new(2);
    let lower = EntityId::new(3);
    let mut walker = Walker::at(Vec3::new(0.0, 1.9, 0.5))
        .with_box(
            upper,
            Vec3::new(0.0, 0.5, 0.5),
            Vec3::new(-2.0, -0.5, -0.5),
            Vec3::new(2.0, 0.5, 0.5),
        )
        .with_box(
            lower,
            Vec3::new(0.0, 0.3, -0.5),
            Vec3::new(-2.0, -0.5, -0.5),
            Vec3::new(2.0, 0.5, 0.5),
        );
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut descended = None;
    for sequence in 1..=60 {
        let receipt = walker
            .step(
                &mut service,
                &scene,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        if receipt.position_after.y < 1.8 {
            descended = Some(receipt);
            break;
        }
    }
    let receipt = descended.expect("controller should adhere to the lower surface");
    assert!(receipt.motion_after.grounded);
    assert!(receipt.ground.unwrap().snapped_distance > 0.0);
    assert!(receipt.step.is_none_or(|step| !step.accepted));
}

#[test]
#[ignore = "performance probe; run with scripts/measure-character-controller.sh"]
fn representative_character_controller_performance_budget() {
    let mut voxels = Vec::new();
    for x in -32..=32 {
        for z in -32..=32 {
            voxels.push([x, 0, z]);
        }
    }
    for y in 1..=4 {
        for z in -16..=16 {
            voxels.push([8, y, z]);
        }
    }
    let voxel_scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let static_scene = ramp_scene(2.0);
    let config = CharacterControllerConfig::default();
    let iterations = 5_000u64;
    let measure = |label: &str, scene: &VoxelCollisionScene, mut walker: Walker| {
        let mut service = CharacterControllerService::default();
        let started = std::time::Instant::now();
        for sequence in 1..=iterations {
            walker
                .step(&mut service, scene, &config, command(sequence, Vec2::ZERO))
                .unwrap();
        }
        let elapsed = started.elapsed();
        let nanos_per_step = elapsed.as_nanos() / u128::from(iterations);
        println!(
            "character_controller scene={label} steps={iterations} elapsed_ms={} ns_per_step={nanos_per_step}",
            elapsed.as_millis()
        );
        assert!(
            nanos_per_step < 1_000_000,
            "1 ms fixed-step budget exceeded for {label}"
        );
    };
    measure("voxel", &voxel_scene, character(1.9));
    measure("static_mesh", &static_scene, character(1.9));

    let crowded = (2..=129).fold(character(1.9), |walker, raw| {
        walker.with_box(
            EntityId::new(raw),
            Vec3::new(12.0 + raw as f32, 1.0, 0.0),
            Vec3::splat(-0.5),
            Vec3::splat(0.5),
        )
    });
    measure("mixed_128_active", &static_scene, crowded);
}

#[test]
fn noncollidable_material_layer_preserves_cells_but_rays_and_characters_reach_floor() {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    scene.set_noncollidable_materials([11].into());
    let mut edits = Vec::new();
    for x in -2..=2 {
        for z in -2..=2 {
            for y in 0..=3 {
                edits.push(VoxelEdit::Set {
                    address: [x, y, z],
                    material_slot: if y == 0 { 1 } else { 11 },
                });
            }
        }
    }
    VoxelEditService::apply(&mut scene, &edits).unwrap();
    assert_eq!(scene.material_voxels().len(), 100);
    assert!(scene.mesh_chunks().len() != 0);
    assert_eq!(
        scene
            .raycast([0.5, 8.0, 0.5], [0.0, -1.0, 0.0], 10.0)
            .unwrap()
            .voxel,
        [0, 0, 0]
    );
    let mut walker = Walker::at(Vec3::new(0.5, 6.0, 0.5));
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    for tick in 1..=180 {
        let receipt = walker
            .step(&mut service, &scene, &config, command(tick, Vec2::ZERO))
            .unwrap();
        if tick == 180 {
            assert!(receipt.motion_after.grounded);
            assert!(
                (receipt.position_after.y - 1.9).abs() < 0.05,
                "character must rest on floor, not passable layer: {:?}",
                receipt.position_after
            );
        }
    }
}

#[test]
fn airborne_character_landing_on_steep_ramp_keeps_sliding_down() {
    let angle = -2.229_f64;
    let (sin, cos) = angle.sin_cos();
    let transform =
        |x: f64, y: f64, z: f64| [52.0 + x * cos + z * sin, y, -15.0 - x * sin + z * cos];
    let mut scene = floor_scene();
    let asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(10),
        vec![
            transform(-2.0, 1.0, 0.0),
            transform(2.0, 1.0, 0.0),
            transform(-2.0, 85.0, -4.0),
            transform(2.0, 85.0, -4.0),
        ],
        vec![[0, 1, 2], [1, 3, 2]],
    )
    .unwrap();
    scene
        .replace_static_mesh_colliders(
            [asset],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(10),
                asset: StaticMeshAssetId(10),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    let mut config = CharacterControllerConfig::default();
    config.shape.radius = 0.25;
    config.vertical.gravity = 24.0;
    let p = transform(0.0, 6.2, -0.2);
    let mut walker = Walker::at(Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32));
    let mut service = CharacterControllerService::default();
    let mut first_slope = None;
    let mut end = Vec3::ZERO;
    for sequence in 1..=180 {
        let receipt = walker
            .step(&mut service, &scene, &config, command(sequence, Vec2::ZERO))
            .unwrap();
        end = receipt.position_after;
        if first_slope.is_none()
            && receipt
                .contacts
                .iter()
                .any(|c| c.kind == CharacterContactKind::SteepSlope)
        {
            first_slope = Some(end);
        }
    }
    let start = first_slope.expect("fall should contact steep ramp");
    assert!(
        end.y < start.y - 0.5,
        "steep contact must permit gravity-driven descent: first={start:?} final={end:?}"
    );
}

/// Six 0.3 m risers, each followed by a 0.38 m tread that rises 15 degrees
/// away from the approach, then a flat landing; the flight climbs toward -z
/// from the voxel floor at y = 1.
fn tilted_tread_stair_scene() -> (VoxelCollisionScene, f64) {
    const RISER: f64 = 0.3;
    const TREAD_DEPTH: f64 = 0.38;
    const STEPS: usize = 6;
    const FIRST_RISER_Z: f64 = -0.6;
    const LANDING_DEPTH: f64 = 40.0;
    const HALF_WIDTH: f64 = 2.0;
    let tread_rise = TREAD_DEPTH * 15.0_f64.to_radians().tan();
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    let mut quad = |corners: [[f64; 3]; 4]| {
        let base = positions.len() as u32;
        positions.extend(corners);
        triangles.extend([[base, base + 1, base + 2], [base, base + 2, base + 3]]);
    };
    let mut bottom = 1.0;
    for step in 0..=STEPS {
        let z = FIRST_RISER_Z - step as f64 * TREAD_DEPTH;
        let top = bottom + RISER;
        quad([
            [-HALF_WIDTH, bottom, z],
            [HALF_WIDTH, bottom, z],
            [HALF_WIDTH, top, z],
            [-HALF_WIDTH, top, z],
        ]);
        let (depth, far) = if step == STEPS {
            (LANDING_DEPTH, top)
        } else {
            (TREAD_DEPTH, top + tread_rise)
        };
        quad([
            [-HALF_WIDTH, top, z],
            [HALF_WIDTH, top, z],
            [HALF_WIDTH, far, z - depth],
            [-HALF_WIDTH, far, z - depth],
        ]);
        bottom = far;
    }
    let mut scene = floor_scene();
    let asset = StaticMeshColliderAsset::new(StaticMeshAssetId(1), positions, triangles).unwrap();
    scene
        .replace_static_mesh_colliders(
            vec![asset],
            vec![StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    (scene, bottom)
}

#[test]
fn a_walk_climbs_a_stair_whose_treads_tilt_toward_the_climber() {
    let (scene, landing) = tilted_tread_stair_scene();
    // Recovery nudging off is a valid config and climbs the same flight.
    for normal_nudge in [
        CharacterControllerConfig::default().recovery.normal_nudge,
        0.0,
    ] {
        let mut walker = character(1.9);
        let mut config = CharacterControllerConfig::default();
        config.shape.standing_height = 1.8;
        config.shape.radius = 0.25;
        config.surface.maximum_step_height = 0.75;
        config.recovery.normal_nudge = normal_nudge;
        let mut service = CharacterControllerService::default();
        for sequence in 1..=480 {
            walker
                .step(
                    &mut service,
                    &scene,
                    &config,
                    command(sequence, Vec2::new(0.0, 1.0)),
                )
                .unwrap();
        }
        let position = walker.position;
        assert!(
            position.z < -4.0 && (f64::from(position.y) - (landing + 0.9)).abs() < 0.05,
            "nudge {normal_nudge}: walked up the flight onto the landing at {landing}: \
             {position:?}"
        );
    }
}

#[test]
fn a_thin_strip_at_riser_height_is_a_rim_not_a_tread() {
    // The tread probe beyond a 6 cm strip rests on its far edge with a
    // standable contact normal; the floor under the probe's centre is lower.
    // Recovery nudging off is a valid config and refuses the strip the same.
    for normal_nudge in [
        CharacterControllerConfig::default().recovery.normal_nudge,
        0.0,
    ] {
        let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
        let mut walker = Walker::at(Vec3::new(0.0, 1.9, 0.6))
            .with_box(
                EntityId::new(2),
                Vec3::new(0.0, 0.5, 0.0),
                Vec3::new(-4.0, -0.5, -4.0),
                Vec3::new(4.0, 0.5, 4.0),
            )
            .with_box(
                EntityId::new(3),
                Vec3::new(0.0, 1.15, 0.0),
                Vec3::new(-2.0, -0.15, -0.03),
                Vec3::new(2.0, 0.15, 0.03),
            );
        let mut config = CharacterControllerConfig::default();
        config.shape.standing_height = 1.8;
        config.shape.radius = 0.25;
        config.surface.maximum_step_height = 0.75;
        config.recovery.normal_nudge = normal_nudge;
        let mut service = CharacterControllerService::default();
        let mut attempted = false;
        for sequence in 1..=120 {
            let receipt = walker
                .step(
                    &mut service,
                    &scene,
                    &config,
                    command(sequence, Vec2::new(0.0, 1.0)),
                )
                .unwrap();
            attempted |= receipt.step.is_some();
            assert!(
                receipt.step.is_none_or(|step| !step.accepted) && receipt.position_after.y <= 1.901,
                "nudge {normal_nudge}: a strip without a tread must not authorize an up-step: \
                 {receipt:?}"
            );
        }
        assert!(
            attempted,
            "nudge {normal_nudge}: the strip should be evaluated as a step candidate"
        );
    }
}

/// A level floor with its top at 0, and across it from `x` on a wall `deep`
/// thick, or a sheet, that is open from `sill` up to `lintel`.
fn sill_scene(x: f64, deep: f64, sill: f64, lintel: f64) -> VoxelCollisionScene {
    let floor = (-4..5).flat_map(|x| (-2..2).map(move |z| [x, -1, z]));
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, floor).unwrap();
    let mut positions: Vec<[f64; 3]> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    let mut quad = |corners: [[f64; 3]; 4]| {
        let first = positions.len() as u32;
        positions.extend(corners);
        for [a, b, c] in [[0, 1, 2], [0, 2, 3], [2, 1, 0], [3, 2, 0]] {
            triangles.push([first + a, first + b, first + c]);
        }
    };
    for (low, high) in [(0.0, sill), (lintel, 3.0)] {
        if high <= low {
            continue;
        }
        for face in [x, x + deep] {
            quad([
                [face, low, -2.0],
                [face, high, -2.0],
                [face, high, 2.0],
                [face, low, 2.0],
            ]);
        }
        if deep > 0.0 {
            for y in [low, high] {
                quad([
                    [x, y, -2.0],
                    [x, y, 2.0],
                    [x + deep, y, 2.0],
                    [x + deep, y, -2.0],
                ]);
            }
        }
    }
    scene
        .replace_static_mesh_colliders(
            [StaticMeshColliderAsset::new(StaticMeshAssetId(1), positions, triangles).unwrap()],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

/// Two places on a level floor with a sill and a lintel between them are an
/// edge where the controller walks a body from one to the other, and only
/// there: not into a lintel with no room under it, nor over a thin sill too
/// high for its rounded foot.
#[test]
fn a_sill_under_a_lintel_is_an_edge_where_the_controller_walks_over_it() {
    const BODY: (f32, f32) = (0.25, 1.8);
    let mut config = CharacterControllerConfig::default();
    (config.shape.radius, config.shape.standing_height) = BODY;
    let at = |x: f64| WorldPos::new(x, 0.0, 0.0);
    let (mut open, mut shut) = (0, 0);
    for step in [0.3, 0.75] {
        config.surface.maximum_step_height = step;
        for (deep, sill) in [0.0, 0.1, 0.3]
            .into_iter()
            .flat_map(|deep| [0.05, 0.1, 0.2, 0.28].map(|sill| (deep, sill)))
        {
            for room in [0.0, 0.1, 0.2, 0.4, 0.8] {
                for place in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let lintel = f64::from(BODY.1) + sill + room;
                    // Clear of the body at either end.
                    let x = 0.26 + place * (0.48 - deep);
                    let scene = sill_scene(x, deep, sill, lintel);
                    let mut service = CharacterControllerService::default();
                    let mut walker = Walker::at(Vec3::new(0.0, BODY.1 * 0.5 + 0.02, 0.0));
                    for sequence in 1..=60 {
                        let ahead = command(sequence, Vec2::new(1.0, 0.0));
                        walker.step(&mut service, &scene, &config, ahead).unwrap();
                    }
                    let walks = walker.position.x > 1.0;
                    for (from, to) in [(at(0.0), at(1.0)), (at(1.0), at(0.0))] {
                        assert_eq!(
                            character_edge_is_traversable(&scene, &config, from, to).unwrap(),
                            walks,
                            "a sill of {sill} by {deep} at {x}, a lintel at {lintel}, a step of \
                             {step}, from {from:?}"
                        );
                    }
                    *(if walks { &mut open } else { &mut shut }) += 1;
                }
            }
        }
    }
    assert!(open > 200 && shut > 200, "{open} open, {shut} shut");
}

/// A floor with its top at 0 up to `x`, from there down over `run` to one with
/// its top at `-drop`, in as many `steps`, or as a slope with none.
fn descent_scene(x: f64, run: f64, drop: f64, steps: usize) -> VoxelCollisionScene {
    let floor = (-4..5).flat_map(|x| (-2..2).map(move |z| [x, -5, z]));
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, floor).unwrap();
    let mut line = vec![(-3.0, 0.0), (x, 0.0)];
    for step in 1..=steps {
        let part = |step: usize| step as f64 / steps as f64;
        line.push((x + run * part(step - 1), -drop * part(step)));
        line.push((x + run * part(step), -drop * part(step)));
    }
    line.extend([(x + run, -drop), (4.0, -drop)]);
    let positions: Vec<_> = (line.iter())
        .flat_map(|&(x, y)| [[x, y, -2.0], [x, y, 2.0]])
        .collect();
    let triangles: Vec<_> = (0..line.len() as u32 - 1)
        .map(|part| part * 2)
        .flat_map(|a| [[a, a + 1, a + 3], [a, a + 3, a + 2]])
        .filter(|triangle| {
            let [a, b, c] = triangle.map(|corner| positions[corner as usize]);
            a != b && b != c && a != c
        })
        .collect();
    scene
        .replace_static_mesh_colliders(
            [StaticMeshColliderAsset::new(StaticMeshAssetId(1), positions, triangles).unwrap()],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

/// Farther down than the maximum drop leads a slope, and stairs of lower steps,
/// but no ledge and no face too steep to walk, wherever it stands.
#[test]
fn a_ledge_over_the_maximum_drop_is_no_slope_wherever_it_stands() {
    const MAXIMUM_DROP: f64 = 0.4;
    let mut config = CharacterControllerConfig::default();
    config.shape.radius = 0.25;
    config.surface.maximum_step_height = MAXIMUM_DROP as f32;
    config.surface.maximum_slope_radians = 45.0f32.to_radians();
    let outcome = |scene: &VoxelCollisionScene, drop: f64| {
        let ends = [(0.0, 0.0), (1.0, -drop)].map(|(x, y)| WorldPos::new(x, y, 0.0));
        character_edge_outcome(scene, &config, ends[0], ends[1], MAXIMUM_DROP).unwrap()
    };
    for place in 0..=10 {
        let part = f64::from(place) / 10.0;
        for drop in [0.5, 0.6, 0.8, 0.95] {
            for run in [0.0, 0.2] {
                let x = 0.02 + part * (0.71 - run);
                assert_eq!(
                    outcome(&descent_scene(x, run, drop, 0), drop),
                    CharacterEdgeOutcome::DropOverMaximum,
                    "{drop} down over {run} from {x}"
                );
            }
        }
        // Slopes of 40 and 43 degrees, and stairs.
        for (drop, run, steps) in [(0.5, 0.6, 0), (0.65, 0.7, 0), (0.6, 0.6, 3), (0.72, 0.7, 4)] {
            let x = 0.02 + part * (0.71 - run);
            assert_eq!(
                outcome(&descent_scene(x, run, drop, steps), drop),
                CharacterEdgeOutcome::Traversable,
                "{drop} down over {run} from {x} in {steps} steps"
            );
        }
    }
}

/// A slab with its top at 0.8, whose edge slopes at 45 degrees down to 0 at
/// `edge`, then a `gap`, then an upright `face` whose top is the foot of a ramp
/// rising by `grade`.
fn ramp_foot_scene(edge: f64, gap: f64, face: f64, grade: f64) -> VoxelCollisionScene {
    const END: f64 = 5.0;
    let floor = (-4..6).flat_map(|x| (-2..2).map(move |z| [x, -3, z]));
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, floor).unwrap();
    let foot = edge + gap;
    let lines = [
        vec![(-3.0, 0.8), (edge - 0.8, 0.8), (edge, 0.0), (edge, -2.0)],
        vec![
            (foot, -2.0),
            (foot, face),
            (END, face + (END - foot) * grade),
        ],
    ];
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    for line in lines {
        let first = positions.len() as u32;
        positions.extend((line.iter()).flat_map(|&(x, y)| [[x, y, -2.0], [x, y, 2.0]]));
        for a in (0..line.len() as u32 - 1).map(|part| first + part * 2) {
            triangles.extend([[a, a + 1, a + 3], [a, a + 3, a + 2]]);
        }
    }
    scene
        .replace_static_mesh_colliders(
            [StaticMeshColliderAsset::new(StaticMeshAssetId(1), positions, triangles).unwrap()],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

/// Out of a groove at a ramp's foot, a body steps up onto the ramp wherever the
/// foot is no higher than its step, and the edge there says so.
#[test]
fn a_body_steps_onto_the_foot_of_a_ramp_and_so_does_an_edge() {
    const RADIUS: f64 = 0.25;
    let mut config = CharacterControllerConfig::default();
    (config.shape.radius, config.shape.standing_height) = (RADIUS as f32, 1.8);
    config.surface.maximum_slope_radians = 50.0f32.to_radians();
    // How much higher a rounded foot stands on a slope than the slope under it.
    let lift = |grade: f64| RADIUS * (grade.hypot(1.0) - 1.0);
    let mut stepped = 0;
    for (step, grade, edge, gap, face) in [0.3, 0.75].into_iter().flat_map(|step| {
        [0.3, 0.6, 1.016].into_iter().flat_map(move |grade| {
            [0.2, 0.3, 0.4].into_iter().flat_map(move |edge| {
                [0.1, 0.15, 0.2].into_iter().flat_map(move |gap| {
                    (2..=7).map(move |face| (step, grade, edge, gap, f64::from(face) * 0.1))
                })
            })
        })
    }) {
        config.surface.maximum_step_height = step as f32;
        let foot = edge + gap;
        let start = WorldPos::new(0.0, edge + lift(1.0), 0.0);
        let end = WorldPos::new(0.8, face + (0.8 - foot) * grade + lift(grade), 0.0);
        let scene = ramp_foot_scene(edge, gap, face, grade);
        let says = character_edge_outcome(&scene, &config, start, end, step).unwrap();
        if says == CharacterEdgeOutcome::StartOverlap {
            continue;
        }
        let named = format!("a step of {step}, {edge} and {gap} to a foot at {face} of {grade}");
        let mut service = CharacterControllerService::default();
        let mut walker = Walker::at(Vec3::new(0.0, start.y as f32 + 0.92, 0.0));
        for sequence in 1..=90 {
            let ahead = command(sequence, Vec2::new(1.0, 0.0));
            walker.step(&mut service, &scene, &config, ahead).unwrap();
        }
        let walks = walker.position.x > 1.0;
        // Where it stands on the slab's slope as it meets the face.
        let groove = RADIUS - gap + lift(1.0);
        if face - groove < step - 0.15 {
            assert!(walks, "{named}: it stops at {:?}", walker.position);
            stepped += 1;
        }
        if walks && end.y - start.y <= step {
            assert_eq!(says, CharacterEdgeOutcome::Traversable, "{named}");
        }
    }
    assert!(stepped > 100, "{stepped}");
}

/// Lowered into the groove at a ramp's foot, a body spends no more casts than its
/// step has, and stays clear of the faces when they run out.
#[test]
fn a_body_lowered_into_a_groove_keeps_to_its_queries() {
    let scene = ramp_foot_scene(0.3, 0.1, 0.6, 0.3);
    let mut config = CharacterControllerConfig::default();
    (config.shape.radius, config.shape.standing_height) = (0.25, 1.8);
    config.surface.maximum_slope_radians = 50.0f32.to_radians();
    config.surface.maximum_step_height = 0.3;
    let mut spent = 0;
    for (queries, iterations) in (1..=12).flat_map(|queries| [1, 2, 8].map(|most| (queries, most)))
    {
        config.solver.maximum_queries_per_step = queries;
        config.solver.maximum_cast_iterations = iterations;
        let mut service = CharacterControllerService::default();
        let mut walker = Walker::at(Vec3::new(0.0, 1.33, 0.0));
        for sequence in 1..=90 {
            let ahead = command(sequence, Vec2::new(1.0, 0.0));
            let receipt = walker.step(&mut service, &scene, &config, ahead).unwrap();
            let named = format!("step {sequence} with {queries} queries, {iterations} casts");
            assert!(
                receipt.cast_count <= queries,
                "{named}: {}",
                receipt.cast_count
            );
            let probed = receipt.floor_probe.is_some_and(|probe| {
                probe.rejected_hit.is_some() && probe.accepted_support.is_some()
            });
            spent += u32::from(probed && receipt.cast_count == queries);
            let deep = depth_in(&scene, &config, walker.position);
            assert!(deep < 0.01, "{named}: {deep} deep");
        }
    }
    assert!(spent > 100, "{spent}");
}

/// Steps of `rise` by `depth` from `x` = 0 up to a level top.
fn stair_scene(rise: f64, depth: f64, steps: usize) -> VoxelCollisionScene {
    let floor = (-4..12).flat_map(|x| (-2..2).map(move |z| [x, -1, z]));
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, floor).unwrap();
    let mut line = vec![(-3.0, 0.0), (0.0, 0.0)];
    for step in 0..steps {
        let top = (step + 1) as f64 * rise;
        line.extend([(step as f64 * depth, top), ((step + 1) as f64 * depth, top)]);
    }
    line.push((10.0, steps as f64 * rise));
    let positions: Vec<_> = (line.iter())
        .flat_map(|&(x, y)| [[x, y, -2.0], [x, y, 2.0]])
        .collect();
    let triangles: Vec<_> = (0..line.len() as u32 - 1)
        .map(|part| part * 2)
        .flat_map(|a| [[a, a + 1, a + 3], [a, a + 3, a + 2]])
        .collect();
    scene
        .replace_static_mesh_colliders(
            [StaticMeshColliderAsset::new(StaticMeshAssetId(1), positions, triangles).unwrap()],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

/// A body gets up a stair whose steps are less deep than it is wide, wherever
/// it starts, and edges lead up there.
#[test]
fn a_body_climbs_a_stair_less_deep_than_its_radius() {
    const STEPS: usize = 8;
    const CELL: f64 = 0.5;
    let mut config = CharacterControllerConfig::default();
    for (rise, depth) in [
        (0.1, 0.1),
        (0.15, 0.2),
        (0.17, 0.28),
        (0.2, 0.2),
        (0.2, 0.3),
        (0.3, 0.3),
        (0.3, 0.4),
    ] {
        let scene = stair_scene(rise, depth, STEPS);
        let far = STEPS as f64 * depth;
        let top = STEPS as f64 * rise;
        for (radius, speed, start) in [0.25, 0.3, 0.35].into_iter().flat_map(|radius| {
            [1.5, 3.0].into_iter().flat_map(move |speed| {
                (0..5).map(move |start| (radius, speed, -1.0 - f64::from(start) * 0.0137))
            })
        }) {
            config.shape.radius = radius;
            config.ground.forward_speed = speed;
            let named = format!("{rise} by {depth}, {radius} wide at {speed} from {start}");
            let half = config.shape.standing_height * 0.5 + config.shape.contact_skin;
            let mut service = CharacterControllerService::default();
            let mut walker = Walker::at(Vec3::new(start as f32, half, 0.0));
            for sequence in 1..=300 {
                let ahead = command(sequence, Vec2::new(1.0, 0.0));
                walker.step(&mut service, &scene, &config, ahead).unwrap();
                if f64::from(walker.position.x) > far + 0.5 {
                    break;
                }
            }
            let feet = f64::from(walker.position.y - half);
            assert!((feet - top).abs() < 0.05, "{named}: {:?}", walker.position);
        }
        // Edges between places the body stands in, up to the step's height.
        let stands = |x: f64| ((x / depth).floor() + 1.0).clamp(0.0, STEPS as f64) * rise;
        for place in 0..((far + 1.0) / CELL) as usize {
            let ends = [place, place + 1].map(|place| {
                let x = place as f64 * CELL - 0.75;
                WorldPos::new(x, stands(x), 0.0)
            });
            let says = character_edge_outcome(&scene, &config, ends[0], ends[1], 0.4).unwrap();
            if ends[1].y - ends[0].y <= f64::from(config.surface.maximum_step_height)
                && !matches!(
                    says,
                    CharacterEdgeOutcome::StartOverlap | CharacterEdgeOutcome::EndOverlap
                )
            {
                let named = format!("{rise} by {depth} from {:?}", ends[0]);
                assert_eq!(says, CharacterEdgeOutcome::Traversable, "{named}");
            }
        }
    }
}

/// Faces along z over `line` in x and y, and one across it at `wall` in z.
fn groove_scene(line: impl AsRef<[(f64, f64)]>, wall: Option<f64>) -> VoxelCollisionScene {
    let far = [[0, -40, 0]];
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, far).unwrap();
    let line = line.as_ref();
    let mut positions: Vec<_> = (line.iter())
        .flat_map(|&(x, y)| [[x, y, -40.0], [x, y, 30.0]])
        .collect();
    let faces = (0..line.len() as u32 - 1).map(|face| face * 2);
    let mut triangles: Vec<_> = faces
        .flat_map(|a| [[a, a + 1, a + 3], [a, a + 3, a + 2]])
        .collect();
    if let Some(z) = wall {
        let a = positions.len() as u32;
        positions
            .extend([[-9.0, -9.0], [9.0, -9.0], [9.0, 9.0], [-9.0, 9.0]].map(|[x, y]| [x, y, z]));
        triangles.extend([[a, a + 1, a + 2], [a, a + 2, a + 3]]);
    }
    scene
        .replace_static_mesh_colliders(
            [StaticMeshColliderAsset::new(StaticMeshAssetId(1), positions, triangles).unwrap()],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        )
        .unwrap();
    scene
}

fn depth_in(scene: &VoxelCollisionScene, config: &CharacterControllerConfig, at: Vec3) -> f64 {
    let radius = f64::from(config.shape.radius);
    let capsule = CharacterCapsule {
        center: WorldPos::new(at.x.into(), at.y.into(), at.z.into()),
        half_height: f64::from(config.shape.standing_height) * 0.5 - radius,
        radius,
    };
    let overlap = scene.character_capsule_overlap(capsule).unwrap();
    overlap.map_or(0.0, |overlap| overlap.penetration_depth)
}

/// Down a face too steep to stand on a body slides at `steep_slide_speed`, along
/// the face and never in it, whether or not it walks at it.
#[test]
fn a_body_slides_down_a_steep_face_and_not_into_it() {
    let config = CharacterControllerConfig::default();
    for (slope, ahead) in [55.0f64, 65.0, 75.0, 85.0]
        .into_iter()
        .flat_map(|slope| [0.0, 1.0].map(move |ahead| (slope, ahead)))
    {
        let named = format!("{slope} degrees, {ahead} ahead");
        let grade = slope.to_radians().tan();
        let scene = groove_scene([(-9.0, 0.0), (0.0, 0.0), (12.0 / grade, 12.0)], None);
        let start = Vec3::new((9.0 / grade) as f32, 11.0, 0.0);
        let mut walker = Walker::at(start);
        let mut service = CharacterControllerService::default();
        let mut slid = Vec3::ZERO;
        for sequence in 1..=45 {
            let step = command(sequence, Vec2::new(ahead, 0.0));
            let before = walker.position;
            let receipt = walker.step(&mut service, &scene, &config, step).unwrap();
            let deep = depth_in(&scene, &config, walker.position);
            assert!(deep < 0.002, "{named}, step {sequence}: {deep} deep");
            assert!(
                !receipt.blocks.contains(&CharacterBlockKind::SolverBudget),
                "{named}, step {sequence}"
            );
            slid = (walker.position - before) * 60.0;
        }
        let speed = slid.length() / config.surface.steep_slide_speed;
        assert!((0.8..1.05).contains(&speed), "{named}: {slid:?}");
    }
}

/// A jump that comes down against the edge of a ledge a little higher than a step
/// ends on the ledge while the edge is still within a step of the body.
#[test]
fn a_jump_that_meets_the_edge_of_a_ledge_gets_up() {
    let mut config = CharacterControllerConfig::default();
    // Of 240 jumps. Bodies that slip past the edge lose about ten of these.
    for (radius, least) in [(0.25f32, 205), (0.35, 216), (0.45, 225)] {
        config.shape.radius = radius;
        let mut up = 0;
        for height in [0.45, 0.5, 0.55, 0.6] {
            let scene = stair_scene(height, 9.0, 1);
            for start in 0..60 {
                let mut walker = Walker::at(Vec3::new(-0.5 - start as f32 * 0.053, 0.92, 1.7));
                let mut service = CharacterControllerService::default();
                for sequence in 1..=75 {
                    let mut step = command(sequence, Vec2::new(0.88, 0.48));
                    step.jump_pressed = sequence == 3;
                    step.jump_held = (3..20).contains(&sequence);
                    walker.step(&mut service, &scene, &config, step).unwrap();
                    let deep = depth_in(&scene, &config, walker.position);
                    assert!(
                        deep < 0.002,
                        "{radius} wide, {height} from {start}: {deep} deep"
                    );
                }
                up += u32::from(f64::from(walker.position.y) > height + 0.85);
            }
        }
        assert!(up >= least, "{radius} wide: {up} of 240");
    }
}

/// Between two faces too steep to stand on a body comes to rest, in neither, and
/// falls no more: it finds the floor within its snap below, and walks away.
#[test]
fn a_body_wedged_between_steep_faces_has_stopped_falling() {
    let mut config = CharacterControllerConfig::default();
    for (left, right) in [55.0f64, 65.0, 80.0]
        .into_iter()
        .flat_map(|left| [60.0f64, 75.0, 85.0].map(move |right| (left, right)))
    {
        let side = |slope: f64| (3.0 / slope.to_radians().tan(), 3.0);
        let line = [(-side(left).0, 3.0), (0.0, 0.0), side(right)];
        let scene = groove_scene(line, None);
        let mut walker = Walker::at(Vec3::new(0.0, 6.0, 0.0));
        let mut service = CharacterControllerService::default();
        for sequence in 1..=180 {
            let along = if sequence > 120 { 1.0 } else { 0.0 };
            let step = command(sequence, Vec2::new(0.0, along));
            let receipt = walker.step(&mut service, &scene, &config, step).unwrap();
            let named = format!("{left} and {right}, step {sequence}");
            let deep = depth_in(&scene, &config, walker.position);
            assert!(deep < 0.002, "{named}: {deep} deep");
            if (100..=120).contains(&sequence) {
                let falls = receipt.motion_after.controlled_velocity.y;
                assert!(falls > -1.0, "{named}: {falls}");
                assert!(receipt.displacement.length() < 0.001, "{named}");
            }
        }
        let gone = walker.position.z.abs();
        assert!(gone > 3.0, "{left} and {right}: {gone}");
    }

    // Over a hole narrower than it is, fallen fast.
    config.shape.radius = 0.3;
    let ground = (-20..20).flat_map(|x| (-20..20).map(move |z| [x, 0, z]));
    let floor = ground.clone().map(|[x, y, z]| [x, y - 1, z]);
    let ground = ground.filter(|&[x, _, z]| !((-1..1).contains(&x) && (-1..1).contains(&z)));
    let scene = VoxelCollisionScene::from_solid_voxels(0.25, 16, ground.chain(floor)).unwrap();
    let mut walker = Walker::at(Vec3::new(0.02, 6.0, 0.03));
    let mut service = CharacterControllerService::default();
    let mut step = |walker: &mut Walker, sequence, ahead| {
        let step = command(sequence, Vec2::new(ahead, 0.0));
        walker.step(&mut service, &scene, &config, step).unwrap()
    };
    let landed = (1..=90)
        .map(|sequence| step(&mut walker, sequence, 0.0))
        .last();
    assert!(
        landed.unwrap().motion_after.grounded,
        "{:?}",
        walker.position
    );
    for sequence in 91..=150 {
        step(&mut walker, sequence, 1.0);
    }
    assert!(walker.position.x > 2.0, "{:?}", walker.position);
}

/// Drops a body into a groove or hole at x = 0 and lets it come to rest.
fn dropped(scene: &VoxelCollisionScene, config: &CharacterControllerConfig) -> Walker {
    let mut walker = Walker::at(Vec3::new(0.0, 4.0, 0.0));
    let mut service = CharacterControllerService::default();
    for sequence in 1..=120 {
        let step = command(sequence, Vec2::ZERO);
        walker.step(&mut service, scene, config, step).unwrap();
    }
    walker
}

/// Steep faces that hold a body are no ground to it, but it steps up from there
/// onto what is near, and jumps onto what is higher.
#[test]
fn a_wedged_body_steps_or_jumps_out() {
    let config = CharacterControllerConfig::default();
    let run = |high: f64| high / 65.0f64.to_radians().tan();
    // Its feet rest 0.48 m above the bottom, out of the snap's reach.
    for (bank, jumps) in [(0.75, false), (0.85, false), (1.3, true), (1.6, true)] {
        let line = [
            (-run(4.0), 4.0),
            (0.0, 0.0),
            (run(bank), bank),
            (30.0, bank),
        ];
        let scene = groove_scene(line, None);
        let mut walker = dropped(&scene, &config);
        let named = format!("a bank of {bank}, from {:?}", walker.position);
        assert!(walker.motion.wedged && !walker.motion.grounded, "{named}");
        let mut service = CharacterControllerService::default();
        for sequence in 121..=180 {
            let mut step = command(sequence, Vec2::new(1.0, 0.0));
            step.jump_pressed = jumps && sequence == 121;
            walker.step(&mut service, &scene, &config, step).unwrap();
            let motion = walker.motion;
            assert!(!(motion.wedged && motion.grounded), "{named}");
        }
        assert!(walker.motion.grounded, "{named} to {:?}", walker.position);
        assert!(walker.position.x > 1.5, "{named} to {:?}", walker.position);
    }
}

/// Up a rough chimney of just its own width nobody hops: what holds a body gives
/// it no new jump, only what is left of the one from the lowest hold.
#[test]
fn hopping_in_a_chimney_does_not_climb() {
    let mut config = CharacterControllerConfig::default();
    config.shape.radius = 0.25;
    // Two walls 0.5 m apart, 12 m high, with niches here and there.
    let walls = (-1..48).flat_map(|y| (-12..=12).map(move |z| (y, z)));
    let solid = walls.flat_map(|(y, z)| {
        let near = |side: i64| 1 + i64::from((side + y * 7 + z * 11).rem_euclid(13) < 6);
        let (right, left) = (near(0), near(5));
        let ends = (-1..1).filter(move |_| z.abs() == 12);
        let sides = (right..5).chain(-5..=-1 - left);
        sides.chain(ends).map(move |x| [x, y, z])
    });
    let scene = VoxelCollisionScene::from_solid_voxels(0.25, 16, solid).unwrap();
    for start in 0..12 {
        let at = Vec3::new(0.0, 3.0, start as f32 * 0.31 - 1.7);
        let mut walker = Walker::at(at);
        let mut service = CharacterControllerService::default();
        let mut lowest = None;
        for sequence in 1..=1800 {
            let turn = (sequence / 20) as f32 * 2.4;
            let mut step = command(sequence, Vec2::new(turn.cos(), turn.sin()));
            step.jump_pressed = true;
            walker.step(&mut service, &scene, &config, step).unwrap();
            let height = walker.position.y;
            if walker.motion.grounded {
                lowest = Some(height);
            } else if walker.motion.wedged {
                lowest = Some(lowest.map_or(height, |low: f32| low.min(height)));
            }
            let above = height - lowest.unwrap_or(height);
            assert!(above < 1.3, "from {start}, step {sequence}: {above} up");
        }
    }
}

/// The higher a body is held above where it was last held or stood, the slower it
/// jumps. Higher than it can have jumped it begins anew: a blast threw it there.
#[test]
fn a_wedged_jump_has_what_is_left_of_one_from_below() {
    let config = CharacterControllerConfig::default();
    let run = |high: f64| high / 65.0f64.to_radians().tan();
    let scene = groove_scene([(-run(4.0), 4.0), (0.0, 0.0), (run(4.0), 4.0)], None);
    let rest = dropped(&scene, &config);
    let full = config.vertical.jump_speed;
    let left = (full * full - 2.0 * config.vertical.gravity).sqrt();
    let jumped = |walker: &mut Walker, config: &CharacterControllerConfig| {
        let mut service = CharacterControllerService::default();
        let mut step = command(200, Vec2::ZERO);
        step.jump_pressed = true;
        walker.step(&mut service, &scene, config, step).unwrap();
        walker.motion.controlled_velocity.y
    };
    for (above, speed) in [(0.0, full), (1.0, left), (5.0, full)] {
        let mut walker = rest.clone();
        walker.motion.fall_origin_y = walker.position.y - above;
        let mut service = CharacterControllerService::default();
        let wait = command(199, Vec2::ZERO);
        walker.step(&mut service, &scene, &config, wait).unwrap();
        let speeds = (jumped(&mut walker, &config), speed);
        assert!((speeds.0 - speeds.1).abs() < 0.05, "{above} up: {speeds:?}");
    }

    // Crouched, where a game lets it jump less high, and up again: no new jump.
    let mut walker = rest.clone();
    walker.motion.fall_origin_y = walker.position.y - 1.0;
    let mut low = config.clone();
    low.vertical.jump_speed = 3.0;
    let mut service = CharacterControllerService::default();
    for (sequence, crouch) in [(199, true), (200, true), (201, false), (202, false)] {
        let mut step = command(sequence, Vec2::ZERO);
        step.crouch_requested = crouch;
        let config = if crouch { &low } else { &config };
        walker.step(&mut service, &scene, config, step).unwrap();
    }
    let speed = jumped(&mut walker, &config);
    assert!((speed - left).abs() < 0.2, "{speed} of {left}");
}

/// Over a hole of just its own width a body touches all four sides. It is still
/// there, held by the rims, until it walks or jumps out.
#[test]
fn a_body_over_a_hole_as_wide_as_itself_gets_out() {
    let mut config = CharacterControllerConfig::default();
    let ground = (-20..20).flat_map(|x| (-20..20).map(move |z| (x, z)));
    let solid = ground.flat_map(|(x, z)| {
        let high = if (x, z) == (0, 0) { 0 } else { 2 };
        (-1..high).map(move |y| [x, y, z])
    });
    let scene = VoxelCollisionScene::from_solid_voxels(0.5, 16, solid).unwrap();
    for (radius, off, jumps) in [0.245f32, 0.25, 0.26].into_iter().flat_map(|radius| {
        let offs = [0.0f32, 0.0005, 0.002, 0.01].into_iter();
        offs.flat_map(move |off| [(radius, off, false), (radius, off, true)])
    }) {
        config.shape.radius = radius;
        let named = format!("{radius} wide, {off} off the middle");
        let mut walker = Walker::at(Vec3::new(0.25 + off, 2.5, 0.25 - off));
        let mut service = CharacterControllerService::default();
        for sequence in 1..=200 {
            let ahead = if sequence > 120 { 1.0 } else { 0.0 };
            let mut step = command(sequence, Vec2::new(ahead, 0.0));
            step.jump_pressed = jumps && sequence == 121;
            let receipt = walker.step(&mut service, &scene, &config, step).unwrap();
            let deep = depth_in(&scene, &config, walker.position);
            assert!(deep < 0.002, "{named}, step {sequence}: {deep} deep");
            if (60..=120).contains(&sequence) {
                assert!(walker.motion.wedged, "{named}, step {sequence}");
                assert!(receipt.displacement.length() < 0.001, "{named}");
            }
        }
        let grounded = walker.motion.grounded;
        assert!(
            grounded && walker.position.x > 1.5,
            "{named}: {:?}",
            walker.position
        );
    }
}

/// Pressed into a groove between a slope and another face, sharp or wide, and
/// into the corner where a third closes it, a body comes to rest, in neither
/// face, and walks out again.
#[test]
fn a_body_pressed_into_a_groove_rests_there_and_walks_out() {
    let mut config = CharacterControllerConfig::default();
    for (slope, other) in [10.0f64, 30.0, 45.0, 49.0]
        .into_iter()
        .flat_map(|slope| [20.0f64, 49.0, 65.0, 75.0, 85.0, 90.0].map(move |other| (slope, other)))
    {
        let grade = slope.to_radians().tan();
        let side = match other {
            90.0 => (0.0, 9.0),
            _ => (4.0, 4.0 * other.to_radians().tan()),
        };
        for (radius, wall) in [0.25f32, 0.35, 0.45]
            .into_iter()
            .flat_map(|radius| [None, Some(-1.3)].map(move |wall| (radius, wall)))
        {
            config.shape.radius = radius;
            let scene = groove_scene([(-4.0, 4.0 * grade), (0.0, 0.0), side], wall);
            let lift = f64::from(radius) * (grade.hypot(1.0) - 1.0) + 0.93;
            for across in [0.0, 0.6] {
                let named = format!("{slope} and {other}, {radius} wide, {wall:?}, {across}");
                let mut service = CharacterControllerService::default();
                let mut walker = Walker::at(Vec3::new(-1.0, (grade + lift) as f32, 0.0));
                let mut sequence = 0;
                let mut walk = |walker: &mut Walker, way: Vec2, steps: u32| {
                    for _ in 0..steps {
                        sequence += 1;
                        let step = command(sequence, way);
                        if let Err(error) = walker.step(&mut service, &scene, &config, step) {
                            panic!("{named}, step {sequence}: {error}");
                        }
                        let deep = depth_in(&scene, &config, walker.position);
                        assert!(deep < 0.002, "{named}, step {sequence}: {deep} deep");
                    }
                };
                let ahead = Vec2::new(0.8, across);
                walk(&mut walker, ahead, 150);
                let before = walker.position;
                walk(&mut walker, ahead, 1);
                let moved = walker.position - before;
                let along = if wall.is_some() { moved.z } else { 0.0 };
                let still = Vec3::new(moved.x, moved.y, along).length();
                // Up the other side, if it can be walked.
                assert!(other < 50.0 || still < 0.001, "{named}: moves {still}");
                let rest = walker.position;
                walk(&mut walker, Vec2::new(-1.0, 0.0), 30);
                let out = rest.x - walker.position.x;
                assert!(out > 0.5, "{named}: out by {out} from {rest:?}");
            }
        }
    }
}

/// A wall that closes on a body on a slope pushes it up that, and leaves it
/// there as it goes.
#[test]
fn a_wall_that_moves_in_pushes_a_body_up_a_slope() {
    let wall = EntityId::new(7);
    let mut config = CharacterControllerConfig::default();
    for (slope, speed) in [20.0f64, 40.0, 49.0]
        .into_iter()
        .flat_map(|slope| [0.5f32, 2.0, 4.0].map(move |speed| (slope, speed)))
    {
        let grade = slope.to_radians().tan();
        let scene = groove_scene([(-4.0, 4.0 * grade), (0.0, 0.0), (4.0, 0.0)], None);
        for (radius, way) in [0.25f32, 0.35, 0.45]
            .into_iter()
            .flat_map(|radius| [0.0, 1.0].map(move |way| (radius, way)))
        {
            config.shape.radius = radius;
            let named = format!("{slope} at {speed}, {radius} wide, {way}");
            let lift = f64::from(radius) * (grade.hypot(1.0) - 1.0) + 0.93;
            let start = Vec3::new(-0.5, (0.5 * grade + lift) as f32, 0.0);
            let mut walker = Walker::at(start).with_box(
                wall,
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, -1.0, -3.0),
                Vec3::new(1.0, 6.0, 3.0),
            );
            let mut service = CharacterControllerService::default();
            let there = (2.0 / speed * 60.0) as u32;
            let mut sequence = 0;
            for (steps, way_of_wall) in [(there, -1.0), (20, 0.0), (there, 1.0)] {
                for _ in 0..steps {
                    sequence += 1;
                    walker.translate(wall, Vec3::new(way_of_wall * speed / 60.0, 0.0, 0.0));
                    let step = command(sequence, Vec2::new(way, 0.0));
                    if let Err(error) = walker.step(&mut service, &scene, &config, step) {
                        panic!("{named}, step {sequence}: {error}");
                    }
                    let deep = depth_in(&scene, &config, walker.position);
                    assert!(deep < 0.002, "{named}, step {sequence}: {deep} deep");
                }
                if way_of_wall == 0.0 {
                    let room = walker.pose(wall).translation.x - walker.position.x - radius;
                    assert!(room.abs() < 0.05, "{named}: {room} from the wall");
                }
            }
        }
    }
}

/// The edge of the tread a body has stepped on holds it, however slowly and
/// askew it goes on: sliding down that, it would step up there for good.
#[test]
fn a_slow_walk_askew_climbs_a_stair() {
    let scene = stair_scene(0.216, 0.342, 5);
    let mut config = CharacterControllerConfig::default();
    config.shape.radius = 0.25;
    let mut service = CharacterControllerService::default();
    let mut walker = Walker::at(Vec3::new(-0.6, 0.92, 1.0));
    for sequence in 1..=300 {
        let ahead = command(sequence, Vec2::new(0.225, 0.1));
        walker.step(&mut service, &scene, &config, ahead).unwrap();
    }
    let top = 5.0 * 0.216 + 0.92;
    assert!(
        (walker.position.y - top).abs() < 0.01,
        "{:?}",
        walker.position
    );
}

/// A body dropped between columns closer than it is wide hangs on their edges:
/// the way out of all three together is up.
#[test]
fn a_body_falls_between_three_columns_too_close_for_it() {
    let columns = [[-1, 0], [0, -1], [1, 1]];
    let solid = (-1..4).flat_map(|y| columns.map(|[x, z]| [x, y, z]));
    let scene = VoxelCollisionScene::from_solid_voxels(0.5, 16, solid).unwrap();
    let mut config = CharacterControllerConfig::default();
    for radius in [0.3, 0.35, 0.45] {
        config.shape.radius = radius;
        for (place, way) in (0..25).flat_map(|place| [0.0, 0.4].map(|way| (place, way))) {
            let (x, z) = ((place % 5) as f32 * 0.05, (place / 5) as f32 * 0.05);
            let mut service = CharacterControllerService::default();
            let mut walker = Walker::at(Vec3::new(0.15 + x, 3.2, 0.15 + z));
            for sequence in 1..=60 {
                let ahead = command(sequence, Vec2::new(way, -way));
                let stepped = walker.step(&mut service, &scene, &config, ahead);
                assert!(stepped.is_ok(), "{radius} wide from {x}, {z}: {stepped:?}");
            }
        }
    }
}
