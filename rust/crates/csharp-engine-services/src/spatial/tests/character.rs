use super::*;

#[test]
fn character_validation_uses_proposal_rules_without_mutating_session_state() {
    let mut bridge = RuntimeSpatialBridge::new();
    let api = api(&mut bridge);
    let mut config: NativeCharacterControllerConfig = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { (api.default_character_controller_config)(api.context, &mut config) },
        ABI_OK
    );

    let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { (api.validate_character_controller_config)(api.context, &config, &mut receipt) },
        ABI_OK
    );
    let command = NativeCharacterControllerCommand {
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
    };
    let mut request = NativeCharacterControllerValidationRequest { config, command };
    assert_eq!(
        unsafe { (api.validate_character_controller_command)(api.context, &request, &mut receipt) },
        ABI_OK
    );
    assert!(bridge.sessions.is_empty());

    let assert_rejected = |receipt: &mut NativeOperationErrorReceipt,
                           status: i32,
                           expected_code: &str,
                           expected_source: &str| {
        assert_eq!(status, 0);
        assert_eq!(receipt.diagnostics_len, 1);
        let diagnostic = unsafe { *receipt.diagnostics };
        assert_eq!(copied_utf8(diagnostic.code), expected_code);
        assert_eq!(copied_utf8(diagnostic.source), expected_source);
        *receipt = unsafe { std::mem::zeroed() };
    };

    let mut invalid_config = config;
    invalid_config.shape.crouched_height = invalid_config.shape.radius;
    let status = unsafe {
        (api.validate_character_controller_config)(api.context, &invalid_config, &mut receipt)
    };
    assert_rejected(
        &mut receipt,
        status,
        "invalid-character-controller-config",
        "shape.crouchedHeight",
    );

    request.command.planar_intent.x = 1.01;
    let status =
        unsafe { (api.validate_character_controller_command)(api.context, &request, &mut receipt) };
    assert_rejected(
        &mut receipt,
        status,
        "invalid-character-controller-command",
        "command",
    );

    // A slow fixed step is solved as sub-steps; past the slowest the
    // runtime admits (1 s), a step is refused.
    request.command.planar_intent.x = 0.0;
    request.command.step_seconds = 0.5;
    assert_eq!(
        unsafe { (api.validate_character_controller_command)(api.context, &request, &mut receipt) },
        ABI_OK
    );
    request.command.step_seconds = 1.5;
    let status =
        unsafe { (api.validate_character_controller_command)(api.context, &request, &mut receipt) };
    assert_rejected(
        &mut receipt,
        status,
        "invalid-character-controller-command",
        "command",
    );
    assert!(bridge.sessions.is_empty());
}

#[test]
fn character_step_accepts_empty_borrowed_obstacle_span() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .expect("character session creates");
    let receipt = bridge
        .propose_character(NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            tether: NativeCharacterTetherRequest::default(),
            session,
            position: NativeVec3 {
                x: 0.0,
                y: 2.0,
                z: 0.0,
            },
            motion: NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 2.0,
                peak_y: 2.0,
                ..Default::default()
            },
            support: NativeCharacterSupport::default(),
            obstacles: std::ptr::null(),
            obstacles_len: 0,
            mesh_instances: std::ptr::null(),
            mesh_instances_len: 0,
            config: bridge.default_character_controller_config(),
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
        .expect("empty obstacle input is a valid borrowed span");

    assert_eq!(receipt.command_sequence, 1);
}

#[test]
fn a_character_step_goes_on_past_a_perceived_request_and_warns_once_per_code() {
    let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
        .expect("diagnostics sink");
    let mut bridge = RuntimeSpatialBridge::new();
    bridge.bind_diagnostics_sink(sink.clone());
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .expect("character session creates");
    let mut config = bridge.default_character_controller_config();
    config.shape.crouched_height = config.shape.standing_height;
    config.solver.maximum_contacts = u32::MAX;
    let request = |config, intent: f32, step_seconds: f32, sequence| NativeCharacterStepRequest {
        dynamics: NativeCharacterDynamics::default(),
        tether: NativeCharacterTetherRequest::default(),
        session,
        position: NativeVec3 {
            x: 0.0,
            y: 2.0,
            z: 0.0,
        },
        motion: NativeCharacterMotion {
            stance: NativeCharacterStance::Standing,
            fall_origin_y: 2.0,
            peak_y: 2.0,
            ..Default::default()
        },
        support: NativeCharacterSupport::default(),
        obstacles: std::ptr::null(),
        obstacles_len: 0,
        mesh_instances: std::ptr::null(),
        mesh_instances_len: 0,
        config,
        command: NativeCharacterControllerCommand {
            movement: Default::default(),
            planar_intent: NativeVec2 { x: intent, y: 0.0 },
            heading_yaw_radians: 0.0,
            jump_pressed: false,
            jump_held: false,
            crouch_requested: false,
            external_velocity: NativeVec3::default(),
            external_impulse: NativeVec3::default(),
            step_seconds,
            sequence,
        },
    };
    // A refused step warns of nothing.
    assert!(bridge
        .propose_character(request(config, 1.5, 1.5, 1))
        .is_err());
    assert!(sink.snapshot().events.is_empty());
    for sequence in 2..=3 {
        bridge
            .propose_character(request(config, 1.5, 1.0 / 60.0, sequence))
            .expect("a perceived request is solved");
    }
    let codes = sink
        .snapshot()
        .events
        .iter()
        .map(|event| event.code().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        codes,
        [
            "CSHARP_CHARACTER_CONFIG",
            "invalid-character-controller-config",
            "invalid-character-controller-command",
        ],
        "one warning per code"
    );
}

#[test]
fn embedded_character_failure_has_a_retained_native_reason() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .unwrap();
    let mut solids = Vec::new();
    for x in -2..=2 {
        for y in 0..=4 {
            for z in -2..=2 {
                solids.push([x, y, z]);
            }
        }
    }
    bridge.session_mut(session).unwrap().scene =
        Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 8, solids).unwrap());
    let request = NativeCharacterStepRequest {
        dynamics: NativeCharacterDynamics::default(),
        tether: NativeCharacterTetherRequest::default(),
        session,
        position: NativeVec3 {
            x: 0.0,
            y: 2.0,
            z: 0.0,
        },
        motion: NativeCharacterMotion {
            stance: NativeCharacterStance::Standing,
            fall_origin_y: 2.0,
            peak_y: 2.0,
            ..Default::default()
        },
        support: NativeCharacterSupport::default(),
        obstacles: std::ptr::null(),
        obstacles_len: 0,
        mesh_instances: std::ptr::null(),
        mesh_instances_len: 0,
        config: bridge.default_character_controller_config(),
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
    };
    let api = api(&mut bridge);
    let mut output: NativeCharacterStepReceipt = unsafe { std::mem::zeroed() };
    let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { (api.propose_character_step)(api.context, &request, &mut output, &mut error) },
        0
    );
    assert_ne!(error.diagnostics_len, 0);
    let diagnostic = unsafe { &*error.diagnostics };
    let code = unsafe { std::slice::from_raw_parts(diagnostic.code.bytes, diagnostic.code.len) };
    assert_eq!(code, b"unresolved-character-controller-penetration");
    assert!(bridge
        .session_mut(session)
        .unwrap()
        .last_character_receipt
        .is_none());
}

#[test]
fn character_step_rejects_a_malformed_obstacle_span_and_admits_scaled_bounds() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .expect("character session creates");
    let config = bridge.default_character_controller_config();
    let request = |obstacles: *const NativeCharacterObstacle, obstacles_len: usize| {
        NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            tether: NativeCharacterTetherRequest::default(),
            session,
            position: NativeVec3 {
                x: 0.0,
                y: 2.0,
                z: 0.0,
            },
            motion: NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 2.0,
                peak_y: 2.0,
                ..Default::default()
            },
            support: NativeCharacterSupport::default(),
            obstacles,
            obstacles_len,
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
        }
    };

    let pointer_error = bridge
        .propose_character(request(std::ptr::null(), 1))
        .expect_err("a non-empty borrowed span requires a pointer");
    assert_eq!(pointer_error.code(), "CSHARP_SPATIAL_POINTER");
    assert_eq!(
        pointer_error.detail(),
        "C# character obstacles had length without a pointer"
    );

    // Bounds already carry the obstacle's scale: the box is admitted as
    // given, and a supported character is not carried by the scale.
    let scaled = [NativeCharacterObstacle {
        entity: 2,
        transform: NativeTransform {
            translation: NativeVec3 {
                x: 0.0,
                y: 0.85,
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
                y: 2.0,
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
    }];
    let first = bridge
        .propose_character(request(scaled.as_ptr(), scaled.len()))
        .expect("a scaled obstacle is admitted");
    assert!(first.ground.present);
    assert_eq!(first.motion.support_entity, 2);
    assert!((first.transform.translation.y - 2.0).abs() < 0.05);
    let base = request(scaled.as_ptr(), scaled.len());
    let second = bridge
        .propose_character(NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            position: first.transform.translation,
            motion: first.motion,
            support: NativeCharacterSupport {
                present: true,
                lifecycle: NativeCharacterSupportLifecycle::Active,
                entity: 2,
                transform: scaled[0].transform,
            },
            command: NativeCharacterControllerCommand {
                sequence: 2,
                ..base.command
            },
            ..base
        })
        .expect("the character stays on the scaled obstacle");
    assert!(second.platform.present && !second.platform.departed);
    assert_eq!(second.platform.carried_displacement.y, 0.0);
    assert!((second.transform.translation.y - first.transform.translation.y).abs() < 1.0e-4);
}

#[test]
fn character_mesh_admission_rejects_an_unknown_instance_without_advancing_generation() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .expect("character session creates");
    let asset = StaticMeshColliderAsset::new(
        StaticMeshAssetId(7),
        vec![
            [-1.0, 0.0, -1.0],
            [1.0, 0.0, -1.0],
            [1.0, 0.0, 1.0],
            [-1.0, 0.0, 1.0],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )
    .expect("mesh geometry is valid");
    let instances = [
        StaticMeshColliderInstance {
            id: StaticMeshInstanceId(9),
            asset: StaticMeshAssetId(7),
            transform: StaticMeshTransform::IDENTITY,
        },
        StaticMeshColliderInstance {
            id: StaticMeshInstanceId(10),
            asset: StaticMeshAssetId(7),
            transform: StaticMeshTransform::IDENTITY,
        },
    ];
    let next_scene = {
        let current = bridge.sessions.get(&session.value).unwrap().scene.as_ref();
        let mut candidate = current.clone();
        candidate
            .replace_static_mesh_colliders([asset], instances)
            .expect("mesh residency admits");
        Arc::new(candidate)
    };
    bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::clone(&next_scene);
    bridge.publish_scene(session, next_scene);

    let config = bridge.default_character_controller_config();
    let base = |meshes: &[NativeCharacterMeshInstance],
                obstacles: &[NativeCharacterObstacle],
                motion: NativeCharacterMotion,
                position: NativeVec3,
                sequence: u64| NativeCharacterStepRequest {
        dynamics: NativeCharacterDynamics::default(),
        tether: NativeCharacterTetherRequest::default(),
        session,
        position,
        motion,
        support: NativeCharacterSupport::default(),
        obstacles: obstacles.as_ptr(),
        obstacles_len: obstacles.len(),
        mesh_instances: meshes.as_ptr(),
        mesh_instances_len: meshes.len(),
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
    };
    let first = bridge
        .propose_character(base(
            &[],
            &[],
            NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 2.0,
                peak_y: 2.0,
                ..Default::default()
            },
            NativeVec3 {
                x: 0.0,
                y: 2.0,
                z: 0.0,
            },
            1,
        ))
        .expect("baseline proposal succeeds");
    assert_eq!(
        bridge
            .sessions
            .get(&session.value)
            .unwrap()
            .controller
            .readout()
            .unwrap()
            .generation,
        1
    );

    let mut invalid = |meshes: &[NativeCharacterMeshInstance],
                       obstacles: &[NativeCharacterObstacle]| {
        bridge.propose_character(base(
            meshes,
            obstacles,
            first.motion,
            first.transform.translation,
            2,
        ))
    };
    let unknown = [NativeCharacterMeshInstance {
        instance: 999,
        entity: 2,
        linear_velocity: NativeVec3::default(),
        angular_velocity: NativeVec3::default(),
    }];
    let error = invalid(&unknown, &[]).expect_err("unknown mesh instance is rejected");
    assert_eq!(error.code(), "CSHARP_CHARACTER_MESH_INSTANCE");

    assert_eq!(
        bridge
            .sessions
            .get(&session.value)
            .unwrap()
            .controller
            .readout()
            .unwrap()
            .generation,
        1,
        "an unknown mesh instance must not advance controller generation"
    );
}

#[test]
fn character_step_carries_with_a_moving_retained_mesh_over_a_same_entity_box() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .expect("character session creates");
    let place = |bridge: &mut RuntimeSpatialBridge, x: f64| {
        let asset = StaticMeshColliderAsset::new(
            StaticMeshAssetId(7),
            vec![
                [-2.0, 0.0, -2.0],
                [2.0, 0.0, -2.0],
                [2.0, 0.0, 2.0],
                [-2.0, 0.0, 2.0],
            ],
            vec![[0, 2, 1], [0, 3, 2]],
        )
        .expect("mesh geometry is valid");
        let mut candidate = bridge
            .sessions
            .get(&session.value)
            .unwrap()
            .scene
            .as_ref()
            .clone();
        candidate
            .replace_static_mesh_colliders(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(9),
                    asset: StaticMeshAssetId(7),
                    transform: StaticMeshTransform {
                        translation: [x, 0.0, 0.0],
                        ..StaticMeshTransform::IDENTITY
                    },
                }],
            )
            .expect("mesh residency admits");
        let next = Arc::new(candidate);
        bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::clone(&next);
        bridge.publish_scene(session, next);
    };
    place(&mut bridge, 0.0);
    let meshes = [NativeCharacterMeshInstance {
        instance: 9,
        entity: 2,
        linear_velocity: NativeVec3::default(),
        angular_velocity: NativeVec3::default(),
    }];
    // The same entity listed as a box far away: the mesh is its collision
    // and support pose.
    let boxes = [NativeCharacterObstacle {
        entity: 2,
        transform: NativeTransform {
            translation: NativeVec3 {
                x: 6.0,
                y: 0.0,
                z: 0.0,
            },
            ..NativeTransform::default()
        },
        bounds_min: NativeVec3 {
            x: -0.5,
            y: -0.5,
            z: -0.5,
        },
        bounds_max: NativeVec3 {
            x: 0.5,
            y: 0.5,
            z: 0.5,
        },
        collision_enabled: true,
        ..Default::default()
    }];
    let config = bridge.default_character_controller_config();
    let request = |position: NativeVec3, motion: NativeCharacterMotion, sequence: u64| {
        NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            tether: NativeCharacterTetherRequest::default(),
            session,
            position,
            motion,
            support: NativeCharacterSupport::default(),
            obstacles: boxes.as_ptr(),
            obstacles_len: boxes.len(),
            mesh_instances: meshes.as_ptr(),
            mesh_instances_len: meshes.len(),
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
    };
    let landed = bridge
        .propose_character(request(
            NativeVec3 {
                x: 0.0,
                y: 0.92,
                z: 0.0,
            },
            NativeCharacterMotion {
                stance: NativeCharacterStance::Standing,
                fall_origin_y: 0.92,
                peak_y: 0.92,
                ..Default::default()
            },
            1,
        ))
        .expect("the character lands on the retained mesh");
    assert!(landed.ground.present);
    assert!(landed.motion.support_entity_present);
    assert_eq!(landed.motion.support_entity, 2);

    place(&mut bridge, 0.2);
    let carried = bridge
        .propose_character(request(landed.transform.translation, landed.motion, 2))
        .expect("the character rides the moved mesh");
    assert!(carried.platform.present && !carried.platform.departed);
    assert_eq!(carried.platform.entity, 2);
    assert!((carried.platform.carried_displacement.x - 0.2).abs() < 1.0e-4);
    assert!(
        (carried.transform.translation.x - landed.transform.translation.x - 0.2).abs() < 1.0e-3
    );
}

#[test]
fn character_step_borrows_moving_obstacle_for_support_and_next_call_carry() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .expect("character session creates");
    let config = bridge.default_character_controller_config();
    // Entity 1, the first an EntityStore allocates, is the product's.
    let platform = |x| NativeCharacterObstacle {
        entity: 1,
        transform: NativeTransform {
            translation: NativeVec3 { x, y: 0.75, z: 0.0 },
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
        linear_velocity: NativeVec3 {
            x: 12.0,
            y: 0.0,
            z: 0.0,
        },
        angular_velocity: NativeVec3::default(),
    };
    let first_obstacles = [platform(0.0)];
    let first = bridge
        .propose_character(NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            tether: NativeCharacterTetherRequest::default(),
            session,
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
            obstacles: first_obstacles.as_ptr(),
            obstacles_len: first_obstacles.len(),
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
        .expect("first proposal lands on the borrowed platform");
    assert!(first.ground.present);
    assert_eq!(first.ground.source_entity, 1);
    assert!(first.motion.support_entity_present);
    assert_eq!(first.motion.support_entity, 1);
    assert!((first.motion.support_point_velocity.x - 12.0).abs() < 1.0e-4);
    // One borrowed result carries the last proposal's contacts; copy it
    // before the next call, as generated C# does.
    let latest = bridge
        .read_character_controller(NativeCharacterControllerReadRequest { session })
        .unwrap();
    let contacts =
        unsafe { std::slice::from_raw_parts(latest.contacts, latest.contacts_len) }.to_vec();
    assert!(latest.present && latest.generation == first.generation);
    assert_eq!(contacts.len(), first.contact_count as usize);
    assert_eq!(contacts.len(), 1);
    if let Some(contact) = contacts.first() {
        assert_eq!(contact.source_entity, first.contact.source_entity);
        assert_eq!(contact.kind as u32, first.contact.kind as u32);
    }

    let second_obstacles = [platform(0.2)];
    let second = bridge
        .propose_character(NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            tether: NativeCharacterTetherRequest::default(),
            session,
            position: first.transform.translation,
            motion: first.motion,
            support: NativeCharacterSupport {
                present: true,
                lifecycle: NativeCharacterSupportLifecycle::Active,
                entity: 1,
                transform: second_obstacles[0].transform,
            },
            obstacles: second_obstacles.as_ptr(),
            obstacles_len: second_obstacles.len(),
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
        })
        .expect("second proposal carries with the moved obstacle");
    assert!(second.platform.present);
    assert_eq!(second.platform.entity, 1);
    assert!(!second.platform.departed);
    assert!((second.platform.carried_displacement.x - 0.2).abs() < 1.0e-4);
    assert!(second.displacement.x > 0.19);

    // A destroyed support leaves no pose to carry from: the character
    // departs with the support's point velocity instead of failing.
    let destroyed = NativeCharacterStepRequest {
        dynamics: NativeCharacterDynamics::default(),
        tether: NativeCharacterTetherRequest::default(),
        session,
        position: first.transform.translation,
        motion: first.motion,
        support: NativeCharacterSupport {
            present: true,
            lifecycle: NativeCharacterSupportLifecycle::Destroyed,
            entity: 1,
            transform: second_obstacles[0].transform,
        },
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
            sequence: 2,
        },
    };
    let departed = bridge
        .propose_character(destroyed)
        .expect("a destroyed support departs");
    assert!(departed.platform.present);
    assert_eq!(departed.platform.entity, 1);
    assert!(departed.platform.departed);
    assert!(!departed.motion.support_entity_present);

    // A support fact naming another entity supplies no pose for the
    // continuation's support either, so the character leaves it the same
    // way.
    let mismatched = bridge
        .propose_character(NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            support: NativeCharacterSupport {
                present: true,
                lifecycle: NativeCharacterSupportLifecycle::Active,
                entity: 7,
                transform: second_obstacles[0].transform,
            },
            ..destroyed
        })
        .expect("a support fact for another entity departs");
    assert!(mismatched.platform.present);
    assert_eq!(mismatched.platform.entity, 1);
    assert!(mismatched.platform.departed);
    assert!(!mismatched.motion.support_entity_present);
}

#[test]
fn a_body_with_the_first_entity_identity_blocks_a_proposal() {
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 16,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .unwrap();
    let mut config = bridge.default_character_controller_config();
    config.ground.strafe_speed = 20.0;
    let wall = [NativeCharacterObstacle {
        entity: 1,
        transform: NativeTransform {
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
            ..Default::default()
        },
        bounds_min: NativeVec3 {
            x: -0.5,
            y: -1.0,
            z: -0.5,
        },
        bounds_max: NativeVec3 {
            x: 0.5,
            y: 1.0,
            z: 0.5,
        },
        collision_enabled: true,
        ..Default::default()
    }];
    // From either side, the proposal stops at entity 1's body.
    for direction in [1.0f32, -1.0] {
        let mut position = NativeVec3 {
            x: -1.5 * direction,
            y: 0.95,
            z: 0.0,
        };
        let mut motion = NativeCharacterMotion {
            stance: NativeCharacterStance::Standing,
            fall_origin_y: 0.95,
            peak_y: 0.95,
            ..Default::default()
        };
        let mut blocked = false;
        for sequence in 1..=20 {
            let step = bridge
                .propose_character(NativeCharacterStepRequest {
                    dynamics: NativeCharacterDynamics::default(),
                    tether: NativeCharacterTetherRequest::default(),
                    session,
                    position,
                    motion,
                    support: NativeCharacterSupport::default(),
                    obstacles: wall.as_ptr(),
                    obstacles_len: 1,
                    mesh_instances: std::ptr::null(),
                    mesh_instances_len: 0,
                    config,
                    command: NativeCharacterControllerCommand {
                        movement: Default::default(),
                        planar_intent: NativeVec2 {
                            x: direction,
                            y: 0.0,
                        },
                        heading_yaw_radians: 0.0,
                        jump_pressed: false,
                        jump_held: false,
                        crouch_requested: false,
                        external_velocity: NativeVec3::default(),
                        external_impulse: NativeVec3::default(),
                        step_seconds: 1.0 / 60.0,
                        sequence,
                    },
                })
                .unwrap();
            position = step.transform.translation;
            motion = step.motion;
            blocked |= step.contact.present && step.contact.source_entity == 1;
        }
        assert!(blocked, "met entity 1's body moving {direction}");
        assert!(
            position.x.abs() > 0.5,
            "passed entity 1's body: {}",
            position.x
        );
    }
}

/// What product-held character motion needs after a far world-origin
/// rebase (#8806). The product shifts its own positions by the commit
/// receipt's cell delta; each case steps once with the motion left as it
/// was and once with the frame-dependent values that C#
/// `CharacterMotion.Rebased` moves shifted too.
#[test]
fn rebased_character_motion_needs_the_origin_delta() {
    const FAR: f32 = 4096.0;
    let mut bridge = RuntimeSpatialBridge::new();
    let session = bridge
        .create(NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        })
        .unwrap();
    let config = bridge.default_character_controller_config();
    let v = |x, y, z| NativeVec3 { x, y, z };
    let command = |sequence| NativeCharacterControllerCommand {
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
    };
    let platform = |x: f32, y: f32| NativeCharacterObstacle {
        entity: 2,
        transform: NativeTransform {
            translation: v(x, y, 0.0),
            rotation: NativeQuat {
                w: 1.0,
                ..Default::default()
            },
            scale: v(1.0, 1.0, 1.0),
        },
        bounds_min: v(-1.0, -0.25, -1.0),
        bounds_max: v(1.0, 0.25, 1.0),
        collision_enabled: true,
        linear_velocity: v(12.0, 0.0, 0.0),
        angular_velocity: NativeVec3::default(),
    };
    let step = |bridge: &mut RuntimeSpatialBridge,
                position: NativeVec3,
                motion: NativeCharacterMotion,
                obstacle: Option<NativeCharacterObstacle>,
                tether: NativeCharacterTetherRequest,
                sequence| {
        let obstacles: Vec<_> = obstacle.into_iter().collect();
        bridge.propose_character(NativeCharacterStepRequest {
            dynamics: NativeCharacterDynamics::default(),
            tether,
            session,
            position,
            motion,
            support: obstacle
                .filter(|_| motion.support_entity_present)
                .map(|value| NativeCharacterSupport {
                    present: true,
                    lifecycle: NativeCharacterSupportLifecycle::Active,
                    entity: value.entity,
                    transform: value.transform,
                })
                .unwrap_or_default(),
            obstacles: obstacles.as_ptr(),
            obstacles_len: obstacles.len(),
            mesh_instances: std::ptr::null(),
            mesh_instances_len: 0,
            config,
            command: command(sequence),
        })
    };
    let add = |a: NativeVec3, b: NativeVec3| v(a.x + b.x, a.y + b.y, a.z + b.z);
    let shift_motion = |mut motion: NativeCharacterMotion, delta: NativeVec3| {
        motion.support_previous_translation = add(motion.support_previous_translation, delta);
        motion.tether_anchor_point = add(motion.tether_anchor_point, delta);
        motion.fall_origin_y += delta.y;
        motion.peak_y += delta.y;
        motion
    };
    let rebase = |bridge: &mut RuntimeSpatialBridge, target: [i64; 3]| {
        let world_origin = crate::world_origin::api(bridge);
        let request = NativeWorldOriginPrepareRequest {
            session,
            target_cell_x: target[0],
            target_cell_y: target[1],
            target_cell_z: target[2],
            entities: std::ptr::null(),
            entities_len: 0,
            exclude_outside_envelope: false,
        };
        let mut prepared = NativeWorldOriginPreparedHandle::default();
        assert_eq!(
            unsafe {
                (world_origin.prepare)(
                    world_origin.context,
                    &request,
                    &mut prepared,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut receipt = NativeWorldOriginCommitReceipt::default();
        assert_eq!(
            unsafe {
                (world_origin.commit)(
                    world_origin.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        // The same delta rusty-dagger derives: before cell minus after cell.
        v(
            (receipt.origin_before_cell_x - receipt.origin_after_cell_x) as f32,
            (receipt.origin_before_cell_y - receipt.origin_after_cell_y) as f32,
            (receipt.origin_before_cell_z - receipt.origin_after_cell_z) as f32,
        )
    };

    // Support carry: stand on a platform far out, rebase, then the
    // platform moves 0.2 in the new frame.
    let landed = step(
        &mut bridge,
        v(FAR, 1.9, 0.0),
        NativeCharacterMotion {
            stance: NativeCharacterStance::Standing,
            fall_origin_y: 1.9,
            peak_y: 1.9,
            ..Default::default()
        },
        Some(platform(FAR, 0.75)),
        NativeCharacterTetherRequest::default(),
        1,
    )
    .unwrap();
    assert!(landed.motion.support_entity_present);
    let delta = rebase(&mut bridge, [FAR as i64, 0, 0]);
    assert_eq!((delta.x, delta.y, delta.z), (-FAR, 0.0, 0.0));
    let moved = Some(platform(0.2, 0.75));
    let position = add(landed.transform.translation, delta);
    let unshifted = step(
        &mut bridge,
        position,
        landed.motion,
        moved,
        Default::default(),
        2,
    )
    .unwrap();
    let shifted = step(
        &mut bridge,
        position,
        shift_motion(landed.motion, delta),
        moved,
        Default::default(),
        2,
    )
    .unwrap();
    eprintln!(
        "support: world hash {} -> {}; unshifted carry {:?} displacement {:?}; shifted carry {:?} displacement {:?}",
        landed.motion.collision_world_hash,
        unshifted.motion.collision_world_hash,
        unshifted.platform.carried_displacement,
        unshifted.displacement,
        shifted.platform.carried_displacement,
        shifted.displacement,
    );
    assert!((shifted.platform.carried_displacement.x - 0.2).abs() < 1.0e-3);
    assert!(
        unshifted.displacement.x.abs() > 1_000.0,
        "an unshifted support anchor carries the character by the whole origin delta"
    );

    // Fixed tether with no support: reel in, rebase another FAR, keep reeling.
    let anchor = |x| NativeCharacterTetherRequest {
        enabled: true,
        id: 7,
        fixed_anchor: v(x, 4.0, 0.0),
        maximum_length: 3.0,
        target_length: 2.0,
        reel_speed: 6.0,
        ..Default::default()
    };
    let hanging = NativeCharacterMotion {
        stance: NativeCharacterStance::Standing,
        fall_origin_y: 1.9,
        peak_y: 1.9,
        ..Default::default()
    };
    let mut reeled = step(&mut bridge, v(0.0, 1.9, 0.0), hanging, None, anchor(0.0), 3).unwrap();
    for sequence in 4..8 {
        let (position, motion) = (reeled.transform.translation, reeled.motion);
        reeled = step(&mut bridge, position, motion, None, anchor(0.0), sequence).unwrap();
    }
    assert!(reeled.motion.tether_length < 2.6);
    let delta = rebase(&mut bridge, [2 * FAR as i64, 0, 0]);
    let position = add(reeled.transform.translation, delta);
    let unshifted = step(
        &mut bridge,
        position,
        reeled.motion,
        None,
        anchor(delta.x),
        8,
    )
    .unwrap();
    let shifted = step(
        &mut bridge,
        position,
        shift_motion(reeled.motion, delta),
        None,
        anchor(delta.x),
        8,
    )
    .unwrap();
    eprintln!(
        "tether: reeled {} -> unshifted {} shifted {}",
        reeled.motion.tether_length, unshifted.motion.tether_length, shifted.motion.tether_length,
    );
    assert!(shifted.motion.tether_length < reeled.motion.tether_length);
    assert!(
        unshifted.motion.tether_length > reeled.motion.tether_length,
        "an unshifted anchor reattaches the rope at full length"
    );

    // Falling: airborne 8 above the old frame, rebase one cell up in Y.
    let falling = step(
        &mut bridge,
        v(0.0, 12.0, 0.0),
        NativeCharacterMotion {
            stance: NativeCharacterStance::Standing,
            fall_origin_y: 12.0,
            peak_y: 12.0,
            ..Default::default()
        },
        None,
        Default::default(),
        9,
    )
    .unwrap();
    let delta = rebase(&mut bridge, [2 * FAR as i64, 8, 0]);
    let position = add(falling.transform.translation, delta);
    let unshifted = step(
        &mut bridge,
        position,
        falling.motion,
        None,
        Default::default(),
        10,
    )
    .unwrap();
    let shifted = step(
        &mut bridge,
        position,
        shift_motion(falling.motion, delta),
        None,
        Default::default(),
        10,
    )
    .unwrap();
    eprintln!(
        "fall: y {} peak unshifted {} shifted {}",
        unshifted.transform.translation.y, unshifted.motion.peak_y, shifted.motion.peak_y,
    );
    assert!((shifted.motion.peak_y - 4.0).abs() < 1.0e-3);
    assert!(
        (unshifted.motion.peak_y - 12.0).abs() < 1.0e-3,
        "an unshifted peak overstates the landing fall by the Y delta"
    );
}
