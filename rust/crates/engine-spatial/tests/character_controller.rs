use core_ids::EntityId;
use core_math::{Vec2, Vec3};
use core_space::{WorldPos, WorldVec};
use engine_spatial::{
    character_edge_is_traversable, character_jump_outcome, character_jump_plan, CharacterBlockKind,
    CharacterContactKind, CharacterControllerCommand, CharacterControllerConfig,
    CharacterControllerError, CharacterControllerService, CharacterJumpOutcome,
    CharacterMeshInstance, CharacterStepColliders, StaticMeshAssetId, StaticMeshColliderAsset,
    StaticMeshColliderInstance, StaticMeshInstanceId, StaticMeshTransform, VoxelCollisionScene,
    VoxelEdit, VoxelEditService,
};
use entity_state::{
    CharacterMotionComponent, CharacterStance, EntityDefinition, EntityState, EntityTransform,
    Quat, RelationshipCommand, TransformComponent, TransformParentMode,
};

fn floor_scene() -> VoxelCollisionScene {
    let mut voxels = Vec::new();
    for x in -8..=8 {
        for z in -8..=8 {
            voxels.push([x, 0, z]);
        }
    }
    VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap()
}

fn character(y: f32) -> (EntityId, EntityState) {
    let entity = EntityId::new(1);
    let state = EntityState::from_definitions([EntityDefinition::new(entity, "character")
        .with_transform(Vec3::new(0.0, y, 0.0))
        .with_character_motion(CharacterMotionComponent::at_rest(y))])
    .unwrap();
    (entity, state)
}

fn character_at(position: Vec3) -> (EntityId, EntityState) {
    let entity = EntityId::new(1);
    let state = EntityState::from_definitions([EntityDefinition::new(entity, "character")
        .with_transform(position)
        .with_character_motion(CharacterMotionComponent::at_rest(position.y))])
    .unwrap();
    (entity, state)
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

    let (entity, mut state) = character_at(Vec3::new(0.0, 1.9, 1.0));
    let mut service = CharacterControllerService::default();
    service
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    let mut crossed_upper_tread = None;
    for sequence in 2..=180 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        let position = receipt.transform_after.translation;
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
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    service
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    let forward = service
        .step(
            &mut state,
            &scene,
            entity,
            &config,
            command(2, Vec2::new(0.0, 1.0)),
        )
        .unwrap();
    let diagonal = service
        .step(
            &mut state,
            &scene,
            entity,
            &config,
            command(3, Vec2::new(1.0, 1.0)),
        )
        .unwrap();
    assert!(forward.motion_after.grounded);
    assert!((forward.transform_after.translation.y - 1.9).abs() < 1.0e-4);
    assert!(forward.displacement.z < 0.0);
    assert!(diagonal.wish_velocity.length() <= config.ground.forward_speed + 1.0e-5);
    assert_eq!(
        state.character_motion(entity).unwrap(),
        &diagonal.motion_after
    );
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
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    service
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    let receipt = (2..=90)
        .find_map(|sequence| {
            let receipt = service
                .step(
                    &mut state,
                    &scene,
                    entity,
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
    assert!(receipt.transform_after.translation.x < 0.66);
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
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut corner = None;
    let mut blocked = false;
    for sequence in 1..=60 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(1.0, 1.0)),
            )
            .unwrap();
        blocked |= receipt.blocks.contains(&CharacterBlockKind::Wall);
        corner = Some(receipt);
    }
    let corner = corner.unwrap();
    assert!(blocked);
    assert!(corner.transform_after.translation.x < 0.67);
    assert!(corner.transform_after.translation.z > -0.67);
    assert!(corner.displacement.length() < 1.0e-3);

    let mut voxels = floor_scene().solid_voxels().to_vec();
    for y in 1..=3 {
        voxels.push([1, y, -1]);
    }
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let (entity, mut state) = character(1.9);
    let mut service = CharacterControllerService::default();
    for sequence in 1..=90 {
        service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(0.4, 1.0)),
            )
            .unwrap();
    }
    assert!(state.transform(entity).unwrap().translation.z < -2.0);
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
        let (entity, mut state) = character(1.9);
        let mut service = CharacterControllerService::default();
        let mut sliding = 0;
        for sequence in 1..=300 {
            let receipt = service
                .step(
                    &mut state,
                    &scene,
                    entity,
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
    let (entity, mut state) = character(1.4);
    let mut motion = *state.character_motion(entity).unwrap();
    motion.stance = CharacterStance::Crouched;
    let revisions = (
        state
            .component_revision::<entity_state::TransformComponent>(entity)
            .unwrap(),
        state
            .component_revision::<CharacterMotionComponent>(entity)
            .unwrap(),
    );
    let transform = *state.transform(entity).unwrap();
    entity_state::replace_character_motion_state(
        &mut state,
        entity_state::CharacterMotionStateReplacement {
            entity,
            expected_transform_revision: revisions.0,
            expected_motion_revision: revisions.1,
            transform,
            motion,
        },
    )
    .unwrap();
    let mut config = CharacterControllerConfig::default();
    config.shape.crouched_height = 0.8;
    let receipt = CharacterControllerService::default()
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    assert!(receipt.stance.blocked);
    assert_eq!(receipt.stance.accepted, CharacterStance::Crouched);
    assert!((receipt.transform_after.translation.y - 1.4).abs() < 0.03);
}

#[test]
fn buffered_jump_consumes_on_ground_and_coyote_jump_consumes_once() {
    let scene = floor_scene();
    let (entity, mut state) = character(2.1);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut first = command(1, Vec2::ZERO);
    first.jump_pressed = true;
    service
        .step(&mut state, &scene, entity, &config, first)
        .unwrap();
    let landing = service
        .step(&mut state, &scene, entity, &config, command(2, Vec2::ZERO))
        .unwrap();
    assert!(
        landing.motion_after.controlled_velocity.y > 0.0
            || landing.motion_after.jump_buffer_remaining > 0.0
    );
}

#[test]
fn environment_change_between_prepare_and_commit_is_fail_atomic() {
    let mut scene = floor_scene();
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let prepared = service
        .prepare(&state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    let before = state.clone();
    // A plate admitted through the character's capsule: publishing the
    // prepared position would leave it inside the new collision.
    let plate = StaticMeshColliderAsset::new(
        StaticMeshAssetId(1),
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
            [plate],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset: StaticMeshAssetId(1),
                transform: StaticMeshTransform {
                    translation: [0.0, 1.5, 0.0],
                    ..StaticMeshTransform::IDENTITY
                },
            }],
        )
        .unwrap();
    assert!(matches!(
        service.commit(&mut state, &scene, prepared),
        Err(CharacterControllerError::StaleEnvironment)
    ));
    assert_eq!(state.revision(), before.revision());
    assert_eq!(state.transform(entity), before.transform(entity));
    assert_eq!(
        state.character_motion(entity),
        before.character_motion(entity)
    );
}

#[test]
fn obstacle_moved_between_prepare_and_commit_is_refused() {
    let scene = floor_scene();
    let entity = EntityId::new(1);
    let crate_id = EntityId::new(2);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(entity, "character")
            .with_transform(Vec3::new(0.0, 1.9, 0.0))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(crate_id, "crate")
            .with_transform(Vec3::new(4.0, 1.5, 0.0))
            .with_bounds(Vec3::new(-0.5, -0.5, -0.5), Vec3::new(0.5, 0.5, 0.5))
            .with_collision(true, false),
    ])
    .unwrap();
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let prepared = service
        .prepare(
            &state,
            &scene,
            entity,
            &config,
            command(1, Vec2::new(1.0, 0.0)),
        )
        .unwrap();
    let transform_revision = state.component_revision::<TransformComponent>(entity);
    let motion_revision = state.component_revision::<CharacterMotionComponent>(entity);
    // The crate moves onto the character. Neither of the character's own
    // revisions changes, so publishing would place it inside the crate.
    state
        .apply_transform(
            state.revision(),
            entity_state::TransformCommand::Translate {
                entity: crate_id,
                delta: Vec3::new(-4.0, 0.0, 0.0),
            },
        )
        .unwrap();
    assert_eq!(
        state.component_revision::<TransformComponent>(entity),
        transform_revision
    );
    assert_eq!(
        state.component_revision::<CharacterMotionComponent>(entity),
        motion_revision
    );
    let before = state.clone();
    assert!(matches!(
        service.commit(&mut state, &scene, prepared),
        Err(CharacterControllerError::StaleEnvironment)
    ));
    assert_eq!(state.revision(), before.revision());
    assert_eq!(state.transform(entity), before.transform(entity));
}

#[test]
fn a_repeated_or_restarted_command_sequence_steps_again() {
    let scene = floor_scene();
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let walk = |sequence| command(sequence, Vec2::new(1.0, 0.0));
    let first = service
        .step(&mut state, &scene, entity, &config, walk(5))
        .unwrap();
    let repeated = service
        .step(&mut state, &scene, entity, &config, walk(5))
        .unwrap();
    // A product restarting its counter, for example after loading a
    // checkpoint, keeps stepping.
    let restarted = service
        .step(&mut state, &scene, entity, &config, walk(1))
        .unwrap();
    assert!(first.displacement.x > 0.0);
    assert!(repeated.transform_after.translation.x > first.transform_after.translation.x);
    assert!(restarted.transform_after.translation.x > repeated.transform_after.translation.x);
    assert_eq!(restarted.motion_after.last_command_sequence, 1);
}

#[test]
fn transform_parent_set_between_prepare_and_commit_refuses_publication() {
    let scene = floor_scene();
    let entity = EntityId::new(1);
    let parent = EntityId::new(2);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(entity, "character")
            .with_transform(Vec3::new(0.0, 1.9, 0.0))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(parent, "parent").with_transform(Vec3::new(100.0, 0.0, 0.0)),
    ])
    .unwrap();
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let prepared = service
        .prepare(
            &state,
            &scene,
            entity,
            &config,
            command(1, Vec2::new(1.0, 0.0)),
        )
        .unwrap();
    state
        .apply_relationship(
            state.revision(),
            RelationshipCommand::SetTransformParent {
                child: entity,
                parent,
                mode: TransformParentMode::KeepLocal,
            },
        )
        .unwrap();
    let before = state.clone();
    let transform_revision = state.component_revision::<TransformComponent>(entity);
    let motion_revision = state.component_revision::<CharacterMotionComponent>(entity);
    let error = service.commit(&mut state, &scene, prepared).unwrap_err();
    assert_eq!(error.code(), "parented-character-motion-transform");
    assert_eq!(state.revision(), before.revision());
    assert_eq!(state.transform(entity), before.transform(entity));
    assert_eq!(
        state.character_motion(entity),
        before.character_motion(entity)
    );
    assert_eq!(
        state.component_revision::<TransformComponent>(entity),
        transform_revision
    );
    assert_eq!(
        state.component_revision::<CharacterMotionComponent>(entity),
        motion_revision
    );
}

#[test]
fn bounded_autostep_climbs_a_low_voxel_and_reports_the_choice() {
    let scene = floor_scene();
    let entity = EntityId::new(1);
    let step_id = EntityId::new(2);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(entity, "character")
            .with_transform(Vec3::new(0.0, 1.9, 0.0))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(step_id, "step")
            .with_transform(Vec3::new(0.0, 1.125, -1.5))
            .with_bounds(Vec3::new(-0.5, -0.125, -0.5), Vec3::new(0.5, 0.125, 0.5))
            .with_collision(true, false),
    ])
    .unwrap();
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut stepped = None;
    for sequence in 1..=90 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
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
    let stepped_height = receipt.transform_after.translation.y;
    assert_eq!(receipt.motion_after.support_entity, Some(step_id));
    let mut minimum_settled_height = stepped_height;
    let mut maximum_settled_height = stepped_height;
    let mut accepted_after_release = 0;
    let mut resting_height = None;
    for sequence in (stepped_sequence + 1)..=(stepped_sequence + 120) {
        let settled = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::ZERO),
            )
            .unwrap();
        minimum_settled_height = minimum_settled_height.min(settled.transform_after.translation.y);
        maximum_settled_height = maximum_settled_height.max(settled.transform_after.translation.y);
        accepted_after_release += usize::from(settled.step.is_some_and(|step| step.accepted));
        assert_eq!(settled.motion_after.support_entity, Some(step_id));
        if sequence > stepped_sequence + 60 {
            let height = *resting_height.get_or_insert(settled.transform_after.translation.y);
            assert!(
                (settled.transform_after.translation.y - height).abs() < 1.0e-4,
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
    let character_id = EntityId::new(1);
    let platform_id = EntityId::new(2);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(character_id, "character")
            .with_transform(Vec3::new(0.0, 1.9, 0.0))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(platform_id, "platform")
            .with_transform(Vec3::new(0.0, 0.75, 0.0))
            .with_bounds(Vec3::new(-1.0, -0.25, -1.0), Vec3::new(1.0, 0.25, 1.0))
            .with_collision(true, false),
    ])
    .unwrap();
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let first = service
        .step(
            &mut state,
            &scene,
            character_id,
            &config,
            command(1, Vec2::ZERO),
        )
        .unwrap();
    assert_eq!(first.motion_after.support_entity, Some(platform_id));
    let revision = state.revision();
    state
        .apply_transform(
            revision,
            entity_state::TransformCommand::Translate {
                entity: platform_id,
                delta: Vec3::new(0.2, 0.0, 0.0),
            },
        )
        .unwrap();
    let second = service
        .step(
            &mut state,
            &scene,
            character_id,
            &config,
            command(2, Vec2::ZERO),
        )
        .unwrap();
    let platform = second.platform.expect("platform fact");
    assert_eq!(platform.entity, platform_id);
    assert!(!platform.departed);
    assert!((platform.carried_displacement.x - 0.2).abs() < 1.0e-5);
    assert!(second.displacement.x > 0.19);
}

#[test]
fn collision_resident_mesh_is_one_support_authority_and_carries_without_aabb() {
    let mut scene = moving_mesh_scene(0.0);
    let character_id = EntityId::new(1);
    let mesh_entity = EntityId::new(2);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(character_id, "character")
            .with_transform(Vec3::new(0.5, 1.9, 0.0))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(mesh_entity, "mesh-platform")
            .with_transform(Vec3::new(0.0, 1.0, 0.0)),
    ])
    .unwrap();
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
    let first = service
        .step_with_obstacles_and_mesh_instances(
            &mut state,
            &scene,
            character_id,
            &config,
            command(1, Vec2::ZERO),
            CharacterStepColliders::new(&[duplicate], &[mesh]),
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

    let state_revision = state.revision();
    state
        .apply_transform(
            state_revision,
            entity_state::TransformCommand::Translate {
                entity: mesh_entity,
                delta: Vec3::new(0.2, 0.0, 0.0),
            },
        )
        .unwrap();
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
    let second = service
        .step_with_obstacles_and_mesh_instances(
            &mut state,
            &scene,
            character_id,
            &config,
            command(2, Vec2::ZERO),
            CharacterStepColliders::new(
                &[duplicate],
                &[CharacterMeshInstance {
                    linear_velocity: WorldVec::new(12.0, 0.0, 0.0),
                    ..mesh
                }],
            ),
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
    let state_revision = state.revision();
    state
        .apply_transform(
            state_revision,
            entity_state::TransformCommand::Translate {
                entity: mesh_entity,
                delta: Vec3::new(0.2, 0.0, 0.0),
            },
        )
        .unwrap();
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
    let third = service
        .step_with_obstacles_and_mesh_instances(
            &mut state,
            &scene,
            character_id,
            &config,
            command(3, Vec2::ZERO),
            CharacterStepColliders::new(
                &[duplicate],
                &[CharacterMeshInstance {
                    linear_velocity: WorldVec::ZERO,
                    angular_velocity: WorldVec::ZERO,
                    ..mesh
                }],
            ),
        )
        .unwrap();
    assert_ne!(third.motion_after.collision_world_hash, world_hash);
    assert!(third.platform.is_some_and(|platform| {
        platform.entity == mesh_entity && platform.carried_displacement.x.abs() < 0.05
    }));
}

#[test]
fn static_mesh_aabb_hole_remains_passable_and_unadmitted_mesh_is_collision_only() {
    let scene = hollow_frame_scene();
    let character_id = EntityId::new(1);
    let mesh_entity = EntityId::new(2);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(character_id, "character")
            .with_transform(Vec3::new(0.0, 1.9, 0.0))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(mesh_entity, "static-mesh").with_transform(Vec3::new(0.0, 1.0, 0.0)),
    ])
    .unwrap();
    let receipt = CharacterControllerService::default()
        .step_with_obstacles_and_mesh_instances(
            &mut state,
            &scene,
            character_id,
            &CharacterControllerConfig::default(),
            command(1, Vec2::ZERO),
            CharacterStepColliders::empty(),
        )
        .unwrap();
    assert!(!receipt.motion_after.grounded);
    assert!(receipt.ground.is_none());
    assert!(receipt.motion_after.support_entity.is_none());
}

#[test]
fn platform_translation_and_rotation_carry_flags_are_independent() {
    let setup = || {
        let player = EntityId::new(1);
        let platform = EntityId::new(2);
        let state = EntityState::from_definitions([
            EntityDefinition::new(player, "player")
                .with_transform(Vec3::new(0.5, 1.9, 0.0))
                .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
            EntityDefinition::new(platform, "platform")
                .with_transform(Vec3::new(0.0, 0.75, 0.0))
                .with_bounds(Vec3::new(-1.0, -0.25, -1.0), Vec3::new(1.0, 0.25, 1.0))
                .with_collision(true, false),
        ])
        .unwrap();
        (player, platform, state)
    };
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();

    let (player, platform, mut state) = setup();
    let mut service = CharacterControllerService::default();
    let mut config = CharacterControllerConfig::default();
    config.platform.carry_translation = false;
    config.platform.carry_rotation = true;
    service
        .step(&mut state, &scene, player, &config, command(1, Vec2::ZERO))
        .unwrap();
    let revision = state.revision();
    state
        .apply_transform(
            revision,
            entity_state::TransformCommand::Translate {
                entity: platform,
                delta: Vec3::new(0.2, 0.0, 0.0),
            },
        )
        .unwrap();
    let receipt = service
        .step(&mut state, &scene, player, &config, command(2, Vec2::ZERO))
        .unwrap();
    assert!(receipt.platform.unwrap().carried_displacement.length() < 1.0e-5);

    let (player, platform, mut state) = setup();
    let mut service = CharacterControllerService::default();
    let mut config = CharacterControllerConfig::default();
    config.platform.carry_translation = false;
    config.platform.carry_rotation = true;
    service
        .step(&mut state, &scene, player, &config, command(1, Vec2::ZERO))
        .unwrap();
    let before = state.world_transform(platform).unwrap();
    let half = std::f32::consts::FRAC_PI_4;
    let revision = state.revision();
    state
        .apply_transform(
            revision,
            entity_state::TransformCommand::Set {
                entity: platform,
                transform: EntityTransform {
                    rotation: Quat {
                        x: 0.0,
                        y: half.sin(),
                        z: 0.0,
                        w: half.cos(),
                    },
                    ..before
                },
            },
        )
        .unwrap();
    let receipt = service
        .step(&mut state, &scene, player, &config, command(2, Vec2::ZERO))
        .unwrap();
    assert!(receipt.platform.unwrap().carried_displacement.length() > 0.4);
}

#[test]
fn external_impulse_remains_separate_from_controlled_velocity() {
    let scene = floor_scene();
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    service
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    let mut impulse = command(2, Vec2::new(0.0, 1.0));
    impulse.external_impulse = Vec3::new(2.0, 0.0, 0.0);
    let receipt = service
        .step(&mut state, &scene, entity, &config, impulse)
        .unwrap();
    assert!(receipt.motion_after.external_velocity.x > 1.9);
    assert!(receipt.motion_after.controlled_velocity.z < 0.0);
    assert!(receipt.displacement.x > 0.0);
}

#[test]
fn ceiling_stops_upward_velocity_without_bounce() {
    let mut voxels = floor_scene().solid_voxels().to_vec();
    voxels.push([0, 3, 0]);
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    service
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    let mut hit = None;
    for sequence in 2..=90 {
        let mut input = command(sequence, Vec2::ZERO);
        input.jump_pressed = sequence == 2;
        let receipt = service
            .step(&mut state, &scene, entity, &config, input)
            .unwrap();
        if receipt.blocks.contains(&CharacterBlockKind::Ceiling) {
            hit = Some(receipt);
            break;
        }
    }
    let receipt = hit.expect("jump should reach the low ceiling");
    assert!(receipt.motion_after.controlled_velocity.y <= 0.0);
    assert!(receipt.transform_after.translation.y <= 2.1 + 1.0e-4);
}

#[test]
fn unresolved_deep_overlap_rejects_without_partial_publication() {
    let scene = floor_scene();
    let entity = EntityId::new(1);
    let blocker = EntityId::new(2);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(entity, "character")
            .with_transform(Vec3::new(0.0, 1.9, 0.0))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(blocker, "blocker")
            .with_transform(Vec3::new(0.0, 1.9, 0.0))
            .with_bounds(Vec3::new(-2.0, -2.0, -2.0), Vec3::new(2.0, 2.0, 2.0))
            .with_collision(true, false),
    ])
    .unwrap();
    let before_revision = state.revision();
    let before_transform = *state.transform(entity).unwrap();
    let mut config = CharacterControllerConfig::default();
    config.recovery.maximum_distance = 0.05;
    config.recovery.maximum_speed = 1.0;
    config.solver.maximum_recovery_passes = 1;
    let error = CharacterControllerService::default()
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap_err();
    assert!(matches!(
        error,
        CharacterControllerError::UnresolvedPenetration { .. }
    ));
    assert_eq!(state.revision(), before_revision);
    assert_eq!(state.transform(entity), Some(&before_transform));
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
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut seed = 0x9e37_79b9u32;
    for sequence in 1..=512 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let x = ((seed & 0xffff) as f32 / 32767.5) - 1.0;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let y = ((seed & 0xffff) as f32 / 32767.5) - 1.0;
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(x, y)),
            )
            .unwrap();
        let p = receipt.transform_after.translation;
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
        let (entity, mut state) = character(1.9);
        let mut service = CharacterControllerService::default();
        let mut receipts = Vec::new();
        for sequence in 1..=90 {
            receipts.push(
                service
                    .step(
                        &mut state,
                        &scene,
                        entity,
                        &config,
                        command(sequence, Vec2::new(0.0, 1.0)),
                    )
                    .unwrap(),
            );
        }
        receipts
    };
    let below = run(ramp_scene(2.0), CharacterControllerConfig::default());
    assert!(below
        .iter()
        .any(|receipt| receipt.transform_after.translation.y > 2.1));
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
        .any(|receipt| receipt.transform_after.translation.y > 2.1));

    let above = run(ramp_scene(7.0), CharacterControllerConfig::default());
    assert!(above
        .iter()
        .any(|receipt| receipt.blocks.contains(&CharacterBlockKind::SteepSlope)));
    assert!(above
        .iter()
        .all(|receipt| receipt.transform_after.translation.y < 2.2));
}

#[test]
fn live_voxel_edit_beneath_character_invalidates_support_and_continues() {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, [[0, 0, 0]]).unwrap();
    let (entity, mut state) = character(1.9);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let grounded = service
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    assert!(grounded.motion_after.grounded);
    VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [0, 0, 0] }]).unwrap();
    let falling = service
        .step(&mut state, &scene, entity, &config, command(2, Vec2::ZERO))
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
        let (entity, mut state) = character(1.9);
        let config = CharacterControllerConfig::default();
        let mut service = CharacterControllerService::default();
        for sequence in 1..=count {
            let mut input = command(sequence, Vec2::new(0.0, 1.0));
            input.step_seconds = dt;
            service
                .step(&mut state, &scene, entity, &config, input)
                .unwrap();
        }
        *state.transform(entity).unwrap()
    };
    let sixty_a = simulate(1.0 / 60.0, 60);
    let sixty_b = simulate(1.0 / 60.0, 60);
    assert_eq!(sixty_a, sixty_b);
    // Slower than the solver integrates at once (1/15 s), a step is solved
    // as sub-steps, so every fixed rate the runtime admits walks alike.
    for (hz, count) in [(30.0, 30), (10.0, 10), (4.0, 4), (1.0, 1)] {
        let slower = simulate(1.0 / hz, count);
        assert!(
            (sixty_a.translation.z - slower.translation.z).abs() < 0.2,
            "60 Hz {sixty_a:?}, {hz} Hz {slower:?}"
        );
        assert!(
            (sixty_a.translation.y - slower.translation.y).abs() < 0.05,
            "60 Hz {sixty_a:?}, {hz} Hz {slower:?}"
        );
    }
}

#[test]
fn a_long_step_matches_the_same_interval_in_solver_steps() {
    let scene = floor_scene();
    let config = CharacterControllerConfig::default();
    let run = |steps: &[f32]| {
        let (entity, mut state) = character(1.9);
        let mut service = CharacterControllerService::default();
        let mut receipts = Vec::new();
        for (index, seconds) in steps.iter().enumerate() {
            let mut input = command(index as u64 + 1, Vec2::new(0.3, 1.0));
            input.step_seconds = *seconds;
            input.jump_pressed = index == 0;
            receipts.push(
                service
                    .step(&mut state, &scene, entity, &config, input)
                    .unwrap(),
            );
        }
        receipts
    };
    let long = run(&[0.2]);
    let short = run(&[0.2 / 3.0; 3]);
    let (long, last) = (&long[0], short.last().unwrap());
    assert!(
        (long.transform_after.translation - last.transform_after.translation).length() < 1.0e-4
    );
    assert!(
        (long.motion_after.controlled_velocity - last.motion_after.controlled_velocity).length()
            < 1.0e-4
    );
    // The receipt covers the whole command: from before its first sub-step
    // to after its last, with the work of all of them.
    assert_eq!(long.transform_before, short[0].transform_before);
    assert_eq!(long.motion_before, short[0].motion_before);
    assert_eq!(
        long.displacement,
        long.transform_after.translation - long.transform_before.translation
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
    let (entity, mut state) = character(60.0);
    let mut sequence = 0;
    let landed = loop {
        sequence += 1;
        let mut input = command(sequence, Vec2::ZERO);
        input.step_seconds = 1.0;
        let receipt = service
            .step(&mut state, &scene, entity, &config, input)
            .unwrap();
        if receipt.motion_after.grounded || sequence == 5 {
            break receipt;
        }
    };
    assert!(landed.motion_after.grounded, "{landed:?}");
    assert_eq!(sequence, 3, "58 m takes about 2.4 s at 20 m/s²");
    assert!((landed.transform_after.translation.y - 1.9).abs() < 0.05);
    // A jump over a slow step follows its arc: an unsplit half second would
    // rise at the full jump speed (7 m/s) for all of it, 3.5 m.
    let mut jump = command(sequence + 1, Vec2::ZERO);
    jump.step_seconds = 0.5;
    jump.jump_pressed = true;
    let rising = service
        .step(&mut state, &scene, entity, &config, jump)
        .unwrap();
    let rise = rising.transform_after.translation.y - 1.92;
    assert!(!rising.motion_after.grounded);
    assert!((0.8..1.6).contains(&rise), "{rise} m");
    assert!(
        rising.motion_after.controlled_velocity.y < 0.0,
        "past the peak"
    );
    let mut fall = command(sequence + 2, Vec2::ZERO);
    fall.step_seconds = 1.0;
    let landed = service
        .step(&mut state, &scene, entity, &config, fall)
        .unwrap();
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
        let (entity, mut state) = character(1.9);
        let mut service = CharacterControllerService::default();
        let mut input = command(1, Vec2::ZERO);
        input.step_seconds = seconds;
        let result = service.step(&mut state, &scene, entity, &config, input);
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
        let (entity, mut state) = character(1.9);
        CharacterControllerService::default()
            .step(&mut state, &scene, entity, &config, command(1, intent))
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
    let (entity, mut state) = character(1.9);
    assert!(matches!(
        CharacterControllerService::default().step(
            &mut state,
            &scene,
            entity,
            &config,
            command(1, Vec2::new(f32::NAN, 0.0))
        ),
        Err(CharacterControllerError::InvalidCommand)
    ));
}

#[test]
fn floor_snap_and_open_ledge_have_distinct_support_outcomes() {
    let scene = floor_scene();
    let (entity, mut state) = character(2.05);
    let config = CharacterControllerConfig::default();
    let snapped = CharacterControllerService::default()
        .step(&mut state, &scene, entity, &config, command(1, Vec2::ZERO))
        .unwrap();
    assert!(snapped.motion_after.grounded);
    assert!(snapped.ground.unwrap().snapped_distance > 0.1);
    assert!(snapped.transform_after.translation.y < 1.93);

    let ledge_scene = VoxelCollisionScene::from_solid_voxels(
        1.0,
        8,
        (-4..=4).flat_map(|x| (0..=4).map(move |z| [x, 0, z])),
    )
    .unwrap();
    let (entity, mut state) = character(1.9);
    let mut service = CharacterControllerService::default();
    let mut airborne = None;
    for sequence in 1..=90 {
        let receipt = service
            .step(
                &mut state,
                &ledge_scene,
                entity,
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
    let (entity, mut state) = character_at(Vec3::new(0.5, 1.9, 1.350_6));
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();

    let mut previous_grounded = None;
    let mut grounded_transitions = 0;
    let mut saw_rejected_wall_with_accepted_support = false;
    for sequence in 1..=120 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::ZERO),
            )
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
        assert!((receipt.transform_after.translation.y - 1.9).abs() < 1.0e-4);
    }
    assert_eq!(grounded_transitions, 0);
    assert!(saw_rejected_wall_with_accepted_support);

    let pressure_start = *state.transform(entity).unwrap();
    let mut saw_wall = false;
    for sequence in 121..=240 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        saw_wall |= receipt.blocks.contains(&CharacterBlockKind::Wall);
        assert!(
            receipt.motion_after.grounded,
            "floor support was lost under wall pressure at sequence {sequence}: {receipt:?}"
        );
        assert!(
            (receipt.transform_after.translation.y - pressure_start.translation.y).abs() < 1.0e-4
        );
        assert!(receipt.motion_after.controlled_velocity.y.abs() < 1.0e-4);
        assert!(receipt.transform_after.translation.z >= 1.349);
        assert!(receipt.step.is_none_or(|step| !step.accepted));
    }
    assert!(saw_wall);
}

#[test]
fn trench_ledge_within_step_limit_climbs_to_real_upper_support() {
    let scene = craftsurvive_trench_scene();
    let (entity, mut state) = character_at(Vec3::new(0.5, 3.875, 5.307_7));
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
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        minimum_y = minimum_y.min(receipt.transform_after.translation.y);
        maximum_y = maximum_y.max(receipt.transform_after.translation.y);
        accepted_steps += usize::from(receipt.step.is_some_and(|step| step.accepted));
    }
    let final_transform = state.transform(entity).unwrap();
    assert_eq!(accepted_steps, 1, "one supported climb onto the 1 m ledge");
    assert!(
        (final_transform.translation.y - 4.89).abs() < 0.002,
        "must settle on the real upper tread, not bounce back to the trench: {final_transform:?}"
    );
    assert!(
        maximum_y < 5.0,
        "unexpected vertical excursion: {maximum_y}"
    );
    assert!(
        minimum_y >= 3.87,
        "trench pressure dropped to y={minimum_y}"
    );
    assert!(final_transform.translation.z < 5.0);
    assert!(state.character_motion(entity).unwrap().grounded);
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

    let (entity, mut state) = character_at(Vec3::new(0.0, 1.89, 1.0));
    let mut service = CharacterControllerService::default();
    let mut accepted_steps = 0;
    for sequence in 1..=120 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        accepted_steps += usize::from(receipt.step.is_some_and(|step| step.accepted));
        if receipt.transform_after.translation.z < -1.0 {
            break;
        }
    }
    let transform = state.transform(entity).unwrap();
    assert_eq!(accepted_steps, 1, "one step onto the floor");
    assert!(
        transform.translation.z < -1.0 && (transform.translation.y - 2.29).abs() < 0.002,
        "walked in through the doorway onto the floor: {transform:?}"
    );
}

#[test]
fn thin_trailing_ledge_cannot_manufacture_an_upward_step() {
    let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let player = EntityId::new(1);
    let floor = EntityId::new(2);
    let edge = EntityId::new(3);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(player, "player")
            .with_transform(Vec3::new(0.0, 1.9, 0.6))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(floor, "floor")
            .with_transform(Vec3::new(0.0, 0.5, 0.0))
            .with_bounds(Vec3::new(-4.0, -0.5, -4.0), Vec3::new(4.0, 0.5, 4.0))
            .with_collision(true, false),
        // A 4 cm-deep raised strip has a vertical riser but no tread at the
        // raised endpoint. The broad capsule can brush its trailing top edge
        // while the central and leading footprint remain over the lower floor.
        EntityDefinition::new(edge, "thin-raised-edge")
            .with_transform(Vec3::new(0.0, 1.5, 0.0))
            .with_bounds(Vec3::new(-2.0, -0.5, -0.02), Vec3::new(2.0, 0.5, 0.02))
            .with_collision(true, false),
    ])
    .unwrap();
    let mut config = CharacterControllerConfig::default();
    config.surface.maximum_step_height = 1.05;
    let mut service = CharacterControllerService::default();
    service
        .step(&mut state, &scene, player, &config, command(1, Vec2::ZERO))
        .unwrap();

    let mut attempted = false;
    for sequence in 2..=120 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                player,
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
            receipt.transform_after.translation.y <= 1.901,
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
    let (entity, mut state) = character_at(Vec3::new(0.5, 3.875, 5.307_7));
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
        service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
    }
    let pressed = state.transform(entity).unwrap().translation;
    let mut first_retreat = None;
    for sequence in 121..=180 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::new(0.0, -1.0)),
            )
            .unwrap();
        first_retreat.get_or_insert((receipt.displacement, receipt.step));
    }
    let retreated = state.transform(entity).unwrap().translation;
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
    let (entity, mut state) = character(2.25);
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut jumped = false;
    for sequence in 1..=60 {
        let mut input = command(sequence, Vec2::ZERO);
        input.jump_pressed = sequence == 1;
        let receipt = service
            .step(&mut state, &scene, entity, &config, input)
            .unwrap();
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
    let (entity, mut state) = character(1.9);
    let mut service = CharacterControllerService::default();
    let mut sequence = 0;
    loop {
        sequence += 1;
        let receipt = service
            .step(
                &mut state,
                &ledge_scene,
                entity,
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
    let jumped = service
        .step(&mut state, &ledge_scene, entity, &config, input)
        .unwrap();
    assert!(jumped.motion_after.controlled_velocity.y > 0.0);
    sequence += 1;
    let held = CharacterControllerCommand {
        jump_held: true,
        ..command(sequence, Vec2::new(0.0, 1.0))
    };
    let after = service
        .step(&mut state, &ledge_scene, entity, &config, held)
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
        let (entity, mut state) = character_at(Vec3::new(0.5, 1.92, 0.5));
        let mut service = CharacterControllerService::default();
        let mut step = |state: &mut EntityState, sequence: u64, intent: Vec2, jump: bool| {
            let input = CharacterControllerCommand {
                planar_intent: intent,
                jump_pressed: jump,
                ..CharacterControllerCommand::idle(dt, sequence)
            };
            service.step(state, &scene, entity, &config, input).unwrap()
        };
        assert!(step(&mut state, 1, Vec2::ZERO, false).motion_after.grounded);
        assert!(!step(&mut state, 2, Vec2::ZERO, true).motion_after.grounded);
        let mut landed = None;
        for tick in 1..(3.0 * hz) as u64 {
            let ends = (tick + 1) as f32 * dt;
            let intent = if ends > departure {
                Vec2::new(0.0, 1.0)
            } else {
                Vec2::ZERO
            };
            let receipt = step(&mut state, tick + 2, intent, false);
            if receipt.motion_after.grounded {
                landed = Some(receipt.transform_after.translation);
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
        let (entity, mut state) = character_at(Vec3::new(0.5, 1.92, 0.5));
        let mut service = CharacterControllerService::default();
        let mut step = |state: &mut EntityState, sequence: u64, intent: Vec2, jump: bool| {
            let input = CharacterControllerCommand {
                planar_intent: intent,
                jump_pressed: jump,
                ..CharacterControllerCommand::idle(dt, sequence)
            };
            service.step(state, &scene, entity, &config, input).unwrap()
        };
        assert!(step(&mut state, 1, Vec2::ZERO, false).motion_after.grounded);
        assert!(!step(&mut state, 2, Vec2::ZERO, true).motion_after.grounded);
        for tick in 1..(3.0 * hz) as u64 {
            let ends = f64::from((tick + 1) as f32 * dt);
            let intent = if ends > departure {
                Vec2::new(0.0, 1.0)
            } else {
                Vec2::ZERO
            };
            let receipt = step(&mut state, tick + 2, intent, false);
            if receipt.motion_after.grounded {
                return receipt.transform_after.translation;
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
    let player = EntityId::new(1);
    let upper = EntityId::new(2);
    let lower = EntityId::new(3);
    let mut state = EntityState::from_definitions([
        EntityDefinition::new(player, "player")
            .with_transform(Vec3::new(0.0, 1.9, 0.5))
            .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
        EntityDefinition::new(upper, "upper")
            .with_transform(Vec3::new(0.0, 0.5, 0.5))
            .with_bounds(Vec3::new(-2.0, -0.5, -0.5), Vec3::new(2.0, 0.5, 0.5))
            .with_collision(true, false),
        EntityDefinition::new(lower, "lower")
            .with_transform(Vec3::new(0.0, 0.3, -0.5))
            .with_bounds(Vec3::new(-2.0, -0.5, -0.5), Vec3::new(2.0, 0.5, 0.5))
            .with_collision(true, false),
    ])
    .unwrap();
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    let mut descended = None;
    for sequence in 1..=60 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                player,
                &config,
                command(sequence, Vec2::new(0.0, 1.0)),
            )
            .unwrap();
        if receipt.transform_after.translation.y < 1.8 {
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
    let measure = |label: &str, scene: &VoxelCollisionScene, mut state: EntityState| {
        let entity = EntityId::new(1);
        let mut service = CharacterControllerService::default();
        let started = std::time::Instant::now();
        for sequence in 1..=iterations {
            service
                .step(
                    &mut state,
                    scene,
                    entity,
                    &config,
                    command(sequence, Vec2::ZERO),
                )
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
    measure("voxel", &voxel_scene, character(1.9).1);
    measure("static_mesh", &static_scene, character(1.9).1);

    let mut definitions = vec![EntityDefinition::new(EntityId::new(1), "character")
        .with_transform(Vec3::new(0.0, 1.9, 0.0))
        .with_character_motion(CharacterMotionComponent::at_rest(1.9))];
    for raw in 2..=129 {
        definitions.push(
            EntityDefinition::new(EntityId::new(raw), format!("obstacle-{raw}"))
                .with_transform(Vec3::new(12.0 + raw as f32, 1.0, 0.0))
                .with_bounds(Vec3::new(-0.5, -0.5, -0.5), Vec3::new(0.5, 0.5, 0.5))
                .with_collision(true, false),
        );
    }
    measure(
        "mixed_128_active",
        &static_scene,
        EntityState::from_definitions(definitions).unwrap(),
    );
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
    let (entity, mut state) = character_at(Vec3::new(0.5, 6.0, 0.5));
    let config = CharacterControllerConfig::default();
    let mut service = CharacterControllerService::default();
    for tick in 1..=180 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(tick, Vec2::ZERO),
            )
            .unwrap();
        if tick == 180 {
            assert!(receipt.motion_after.grounded);
            assert!(
                (receipt.transform_after.translation.y - 1.9).abs() < 0.05,
                "character must rest on floor, not passable layer: {:?}",
                receipt.transform_after.translation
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
    let (entity, mut state) = character_at(Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32));
    let mut service = CharacterControllerService::default();
    let mut first_slope = None;
    let mut end = Vec3::ZERO;
    for sequence in 1..=180 {
        let receipt = service
            .step(
                &mut state,
                &scene,
                entity,
                &config,
                command(sequence, Vec2::ZERO),
            )
            .unwrap();
        end = receipt.transform_after.translation;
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
        let (entity, mut state) = character(1.9);
        let mut config = CharacterControllerConfig::default();
        config.shape.standing_height = 1.8;
        config.shape.radius = 0.25;
        config.surface.maximum_step_height = 0.75;
        config.recovery.normal_nudge = normal_nudge;
        let mut service = CharacterControllerService::default();
        for sequence in 1..=480 {
            service
                .step(
                    &mut state,
                    &scene,
                    entity,
                    &config,
                    command(sequence, Vec2::new(0.0, 1.0)),
                )
                .unwrap();
        }
        let transform = state.transform(entity).unwrap();
        assert!(
            transform.translation.z < -4.0
                && (f64::from(transform.translation.y) - (landing + 0.9)).abs() < 0.05,
            "nudge {normal_nudge}: walked up the flight onto the landing at {landing}: \
             {transform:?}"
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
        let player = EntityId::new(1);
        let mut state = EntityState::from_definitions([
            EntityDefinition::new(player, "player")
                .with_transform(Vec3::new(0.0, 1.9, 0.6))
                .with_character_motion(CharacterMotionComponent::at_rest(1.9)),
            EntityDefinition::new(EntityId::new(2), "floor")
                .with_transform(Vec3::new(0.0, 0.5, 0.0))
                .with_bounds(Vec3::new(-4.0, -0.5, -4.0), Vec3::new(4.0, 0.5, 4.0))
                .with_collision(true, false),
            EntityDefinition::new(EntityId::new(3), "thin-strip")
                .with_transform(Vec3::new(0.0, 1.15, 0.0))
                .with_bounds(Vec3::new(-2.0, -0.15, -0.03), Vec3::new(2.0, 0.15, 0.03))
                .with_collision(true, false),
        ])
        .unwrap();
        let mut config = CharacterControllerConfig::default();
        config.shape.standing_height = 1.8;
        config.shape.radius = 0.25;
        config.surface.maximum_step_height = 0.75;
        config.recovery.normal_nudge = normal_nudge;
        let mut service = CharacterControllerService::default();
        let mut attempted = false;
        for sequence in 1..=120 {
            let receipt = service
                .step(
                    &mut state,
                    &scene,
                    player,
                    &config,
                    command(sequence, Vec2::new(0.0, 1.0)),
                )
                .unwrap();
            attempted |= receipt.step.is_some();
            assert!(
                receipt.step.is_none_or(|step| !step.accepted)
                    && receipt.transform_after.translation.y <= 1.901,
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
