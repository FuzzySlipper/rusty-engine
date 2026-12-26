use super::*;

fn continuation_step(
    config: NativeCharacterControllerConfig,
    session: NativeSpatialSessionHandle,
    position: NativeVec3,
    motion: NativeCharacterMotion,
    sequence: u64,
) -> NativeCharacterStepRequest {
    NativeCharacterStepRequest {
        dynamics: NativeCharacterDynamics::default(),
        tether: NativeCharacterTetherRequest::default(),
        session,
        position,
        motion,
        support: NativeCharacterSupport::default(),
        obstacles: std::ptr::null(),
        obstacles_len: 0,
        mesh_instances: std::ptr::null(),
        mesh_instances_len: 0,
        config,
        command: NativeCharacterControllerCommand {
            movement: Default::default(),
            planar_intent: NativeVec2::default(),
            heading_yaw_radians: 0.0,
            jump_pressed: false,
            jump_held: false,
            crouch_requested: false,
            external_velocity: NativeVec3::default(),
            external_impulse: NativeVec3::default(),
            step_seconds: 1.0 / 60.0,
            sequence,
        },
    }
}

fn continuation_motion_at(y: f32) -> NativeCharacterMotion {
    NativeCharacterMotion {
        stance: NativeCharacterStance::Standing,
        fall_origin_y: y,
        peak_y: y,
        ..Default::default()
    }
}

fn set_continuation_floor(bridge: &mut RuntimeSpatialBridge, session: NativeSpatialSessionHandle) {
    let edits = (-2..=2)
        .flat_map(|x| (-2..=2).map(move |z| (x, z)))
        .map(|(x, z)| NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x, y: 0, z },
            material_slot: 1,
        })
        .collect::<Vec<_>>();
    let voxel_api = crate::voxel::api(bridge);
    let mut receipt = NativeVoxelEditReceipt::default();
    let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (voxel_api.apply_edits)(
                voxel_api.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                },
                &mut receipt,
                &mut error,
            )
        },
        ABI_OK
    );
}

#[test]
fn character_continuation_capture_takes_only_the_named_step() {
    let mut bridge = RuntimeSpatialBridge::new();
    let config = bridge.default_character_controller_config();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 16,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .expect("session creates");
    let player = bridge
        .propose_character(continuation_step(
            config,
            session,
            NativeVec3 {
                x: 0.0,
                y: 3.0,
                z: 0.0,
            },
            continuation_motion_at(3.0),
            1,
        ))
        .expect("player step succeeds");
    assert!(bridge
        .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
            session,
            expected_generation: player.generation + 1,
        })
        .is_err());

    // An edit between the step and the capture leaves the captured motion
    // what the next step starts from.
    set_continuation_floor(&mut bridge, session);
    let checkpoint = bridge
        .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
            session,
            expected_generation: player.generation,
        })
        .expect("the latest step captures after an edit");
    assert_eq!(checkpoint.source_generation, player.generation);
    assert_eq!(checkpoint.motion.last_command_sequence, 1);
    assert_eq!(
        checkpoint.motion.collision_world_hash,
        player.motion.collision_world_hash
    );

    // The session's latest step is now another character's: capturing the
    // player's generation must not return that character's motion.
    let other = bridge
        .propose_character(continuation_step(
            config,
            session,
            NativeVec3 {
                x: 0.0,
                y: 8.0,
                z: 0.0,
            },
            continuation_motion_at(8.0),
            7,
        ))
        .expect("another character's step succeeds");
    assert_ne!(other.generation, player.generation);
    assert!(bridge
        .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
            session,
            expected_generation: player.generation,
        })
        .is_err());
}

#[test]
fn character_continuation_checkpoint_resumes_airborne_motion_in_a_new_session() {
    let mut bridge = RuntimeSpatialBridge::new();
    let config = bridge.default_character_controller_config();
    let session_config = NativeSpatialSessionConfig {
        collision_voxel_size: 1.0,
        collision_chunk_size: 16,
        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
    };
    let source = bridge
        .create(session_config)
        .expect("source session creates");
    let start = NativeVec3 {
        x: 0.0,
        y: 3.0,
        z: 0.0,
    };
    let first = bridge
        .propose_character(continuation_step(
            config,
            source,
            start,
            continuation_motion_at(3.0),
            1,
        ))
        .expect("airborne source step succeeds");
    assert!(!first.motion.grounded);
    let checkpoint = bridge
        .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
            session: source,
            expected_generation: first.generation,
        })
        .expect("latest admitted continuation captures");

    let target = bridge
        .create(session_config)
        .expect("target session creates");
    let uninterrupted = bridge
        .propose_character(continuation_step(
            config,
            source,
            first.transform.translation,
            first.motion,
            2,
        ))
        .expect("uninterrupted airborne continuation succeeds");
    let resumed = bridge
        .propose_character(continuation_step(
            checkpoint.config,
            target,
            first.transform.translation,
            checkpoint.motion,
            2,
        ))
        .expect("resumed airborne continuation succeeds");
    assert_eq!(resumed.motion.grounded, uninterrupted.motion.grounded);
    assert_eq!(resumed.motion.last_command_sequence, 2);
    assert!(
        (resumed.motion.controlled_velocity.y - uninterrupted.motion.controlled_velocity.y).abs()
            < 1.0e-5
    );
    assert!(
        (resumed.transform.translation.y - uninterrupted.transform.translation.y).abs() < 1.0e-5
    );
}

#[test]
fn character_continuation_in_a_differently_sized_session_probes_its_collision() {
    // The same cells at another voxel size are other collision. Nothing in
    // the checkpoint's motion is counted in cells, and the next step
    // probes the ground it finds.
    let mut bridge = RuntimeSpatialBridge::new();
    let config = bridge.default_character_controller_config();
    let session_config = NativeSpatialSessionConfig {
        collision_voxel_size: 1.0,
        collision_chunk_size: 16,
        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
    };
    let source = bridge
        .create(session_config)
        .expect("source session creates");
    set_continuation_floor(&mut bridge, source);
    // Standing on the 1 m floor, whose top is at y = 1.
    let standing = NativeVec3 {
        x: 0.0,
        y: 1.9,
        z: 0.0,
    };
    let first = bridge
        .propose_character(continuation_step(
            config,
            source,
            standing,
            continuation_motion_at(1.9),
            1,
        ))
        .expect("source step succeeds");
    assert!(first.motion.grounded);
    let checkpoint = bridge
        .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
            session: source,
            expected_generation: first.generation,
        })
        .expect("grounded continuation captures");

    let resume_in = |bridge: &mut RuntimeSpatialBridge, session_config| {
        let target = bridge.create(session_config).expect("target creates");
        set_continuation_floor(bridge, target);
        bridge
            .propose_character(continuation_step(
                checkpoint.config,
                target,
                first.transform.translation,
                checkpoint.motion,
                2,
            ))
            .expect("resumed step succeeds")
    };
    let same = resume_in(&mut bridge, session_config);
    assert!(same.motion.grounded);
    // At 0.5 m the floor's top is at y = 0.5, beyond the floor snap.
    let smaller = resume_in(
        &mut bridge,
        NativeSpatialSessionConfig {
            collision_voxel_size: 0.5,
            ..session_config
        },
    );
    assert!(!smaller.motion.grounded);
}

#[test]
fn character_continuation_checkpoint_resumes_grounded_support_motion() {
    let mut bridge = RuntimeSpatialBridge::new();
    let config = bridge.default_character_controller_config();
    let session_config = NativeSpatialSessionConfig {
        collision_voxel_size: 1.0,
        collision_chunk_size: 16,
        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
    };
    let source = bridge
        .create(session_config)
        .expect("source session creates");
    let target = bridge
        .create(session_config)
        .expect("target session creates");
    let platform = NativeCharacterObstacle {
        entity: 2,
        transform: NativeTransform {
            translation: NativeVec3 {
                x: 0.0,
                y: 0.75,
                z: 0.0,
            },
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
        bounds_min: NativeVec3 {
            x: -1.0,
            y: -0.25,
            z: -1.0,
        },
        bounds_max: NativeVec3 {
            x: 1.0,
            y: 0.25,
            z: 1.0,
        },
        collision_enabled: true,
        linear_velocity: NativeVec3::default(),
        angular_velocity: NativeVec3::default(),
    };
    let obstacles = [platform];
    let first = bridge
        .propose_character(NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            tether: NativeCharacterTetherRequest::default(),
            session: source,
            position: NativeVec3 {
                x: 0.0,
                y: 1.9,
                z: 0.0,
            },
            motion: NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 1.9,
                peak_y: 1.9,
                ..Default::default()
            },
            support: NativeCharacterSupport::default(),
            obstacles: obstacles.as_ptr(),
            obstacles_len: obstacles.len(),
            mesh_instances: std::ptr::null(),
            mesh_instances_len: 0,
            config,
            command: NativeCharacterControllerCommand {
                movement: Default::default(),
                planar_intent: NativeVec2::default(),
                heading_yaw_radians: 0.0,
                jump_pressed: false,
                jump_held: false,
                crouch_requested: false,
                external_velocity: NativeVec3::default(),
                external_impulse: NativeVec3::default(),
                step_seconds: 1.0 / 60.0,
                sequence: 1,
            },
        })
        .expect("source lands on support");
    assert!(first.motion.grounded && first.motion.support_entity_present);
    let checkpoint = bridge
        .capture_character_continuation(NativeCharacterContinuationCaptureRequest {
            session: source,
            expected_generation: first.generation,
        })
        .expect("grounded continuation captures");
    let support = NativeCharacterSupport {
        present: true,
        lifecycle: NativeCharacterSupportLifecycle::Active,
        entity: 2,
        transform: platform.transform,
    };
    let next = |session, motion| NativeCharacterStepRequest {
        dynamics: NativeCharacterDynamics::default(),
        tether: NativeCharacterTetherRequest::default(),
        session,
        position: first.transform.translation,
        motion,
        support,
        obstacles: obstacles.as_ptr(),
        obstacles_len: obstacles.len(),
        mesh_instances: std::ptr::null(),
        mesh_instances_len: 0,
        config,
        command: NativeCharacterControllerCommand {
            movement: Default::default(),
            planar_intent: NativeVec2::default(),
            heading_yaw_radians: 0.0,
            jump_pressed: false,
            jump_held: false,
            crouch_requested: false,
            external_velocity: NativeVec3::default(),
            external_impulse: NativeVec3::default(),
            step_seconds: 1.0 / 60.0,
            sequence: 2,
        },
    };
    let uninterrupted = bridge
        .propose_character(next(source, first.motion))
        .expect("uninterrupted grounded continuation succeeds");
    let resumed = bridge
        .propose_character(next(target, checkpoint.motion))
        .expect("resumed grounded continuation succeeds");
    assert!(resumed.motion.grounded && resumed.motion.support_entity_present);
    assert_eq!(
        resumed.motion.support_entity,
        uninterrupted.motion.support_entity
    );
    assert_eq!(
        resumed.motion.last_command_sequence,
        uninterrupted.motion.last_command_sequence
    );
    assert!(
        (resumed.transform.translation.y - uninterrupted.transform.translation.y).abs() < 1.0e-5
    );
}
