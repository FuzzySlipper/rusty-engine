use super::*;
use crate::composition::native_quat_value;
use core_math::Vec2;
use engine_spatial::{
    CharacterBodyTouch, CharacterBodyTouchKind, CharacterConfigError, CharacterContactFact,
    CharacterContactKind, CharacterControllerCommand, CharacterGroundFact,
    CharacterMeshInstance as SpatialCharacterMeshInstance, CharacterMotion,
    CharacterRequestPerception, CharacterStepSubject, CharacterSupporter, CharacterSurroundings,
    DynamicsBodyId, EntityTransform, Quat,
};

enum SpatialCharacterValidationError {
    Service(CsharpEngineServicesError),
    Controller(CharacterControllerError),
}

impl From<SpatialCharacterValidationError> for Refusal {
    fn from(error: SpatialCharacterValidationError) -> Self {
        match error {
            SpatialCharacterValidationError::Service(error) => error.into(),
            SpatialCharacterValidationError::Controller(error) => {
                std::iter::once(RefusalDiagnostic {
                    code: error.code().to_owned(),
                    message: error.to_string(),
                    source: match &error {
                        CharacterControllerError::InvalidConfig(error) => error.field.to_owned(),
                        CharacterControllerError::InvalidCommand => "command".to_owned(),
                        _ => String::new(),
                    },
                })
                .collect()
            }
        }
    }
}

impl RuntimeSpatialBridge {
    fn record_character_step_attribution(
        &mut self,
        duration_us: u64,
        cast_count: u64,
        query_stats: CharacterCollisionQueryStats,
    ) {
        self.update_attribution.character_step_calls = self
            .update_attribution
            .character_step_calls
            .saturating_add(1);
        self.update_attribution.character_step_duration_us = self
            .update_attribution
            .character_step_duration_us
            .saturating_add(duration_us);
        self.update_attribution.character_step_cast_count = self
            .update_attribution
            .character_step_cast_count
            .saturating_add(cast_count);
        self.update_attribution.character_step_candidate_count = self
            .update_attribution
            .character_step_candidate_count
            .saturating_add(query_stats.candidate_count());
        self.update_attribution.character_step_narrow_phase_count = self
            .update_attribution
            .character_step_narrow_phase_count
            .saturating_add(query_stats.narrow_phase_count());
    }
}

impl RuntimeSpatialBridge {
    pub(super) fn propose_character(
        &mut self,
        request: NativeCharacterStepRequest,
    ) -> Result<NativeCharacterStepReceipt, CsharpEngineServicesError> {
        self.last_character_query_stats = CharacterCollisionQueryStats::default();
        let obstacle_values = unsafe {
            borrowed_slice(
                request.obstacles,
                request.obstacles_len,
                "character obstacles",
            )
        }?;
        let mesh_values = unsafe {
            borrowed_slice(
                request.mesh_instances,
                request.mesh_instances_len,
                "character mesh instances",
            )
        }?;
        // SAFETY: bind_dynamics points at the sibling owner retained by
        // EngineServiceSet, which this call only reads.
        let dynamics = self.sibling_dynamics.map(|bridge| unsafe { &*bridge });
        let dynamics = match dynamics.filter(|_| request.dynamics.world.value != 0) {
            Some(bridge) => Some(bridge.character_dynamics(&request.dynamics)?),
            None => None,
        };
        let session = self.session_mut(request.session)?;
        let position = native_vec3_value(request.position);
        let motion = character_motion(request.motion)?;
        let subject = CharacterStepSubject { position, motion };
        let (mesh_poses, mesh_instances) = character_mesh_instances(&session.scene, mesh_values)?;
        let mesh_entities = mesh_values
            .iter()
            .map(|value| (value.instance, value.entity))
            .collect::<BTreeMap<_, _>>();
        // A mesh admission's retained pose comes first, so it is the pose the
        // controller reads for an entity also listed as a box obstacle, whose
        // box the controller drops in favour of the mesh.
        let (obstacle_poses, obstacles) = character_obstacles(obstacle_values);
        let mut poses = mesh_poses;
        poses.extend(obstacle_poses);
        apply_character_support(&mut poses, request.motion, request.support);
        let surroundings = CharacterSurroundings {
            obstacles: &obstacles,
            mesh_instances: &mesh_instances,
            poses: &poses,
            dynamics,
        };
        let (config, narrowed) = character_config_saturating(request.config);
        let receipt = session
            .controller
            .step(
                &session.scene,
                &config,
                subject,
                CharacterControllerCommand {
                    tether: character_tether(request.tether),
                    ..character_command(request.command)
                },
                surroundings,
            )
            .map_err(|error| CsharpEngineServicesError::new(error.code(), error.to_string()))?;
        session.last_character_receipt = Some(receipt.clone());
        session.last_character_config = Some(request.config);
        session.last_character_mesh_entities = mesh_entities;
        session.last_character_obstacles = surroundings.effective_obstacles();
        let query_stats = receipt.collision_query_stats;
        let mut native_receipt =
            native_character_receipt(&receipt, &session.last_character_mesh_entities);
        native_receipt.tether.reaction = NativeDynamicsAnchorReaction {
            present: request.tether.dynamic && receipt.tether.reaction_impulse != Vec3::ZERO,
            anchor: request.tether.dynamic_anchor,
            impulse: native_vec3(receipt.tether.reaction_impulse),
        };
        self.last_character_query_stats = query_stats;
        self.warn_character_perceived(narrowed, receipt.perceived);
        Ok(native_receipt)
    }

    /// Warns once per code of what an applied character step went on past.
    fn warn_character_perceived(
        &mut self,
        narrowed: Option<(&'static str, &'static str)>,
        perceived: CharacterRequestPerception,
    ) {
        if let Some((field, kind)) = narrowed {
            self.request_warnings.warn("CSHARP_CHARACTER_CONFIG", || {
                format!("{field} exceeded {kind}; the solver used the largest it holds")
            });
        }
        if let Some(field) = perceived.config {
            self.request_warnings.warn(
                CharacterControllerError::InvalidConfig(CharacterConfigError { field }).code(),
                || format!("character controller config field {field} is outside its documented range; the step used it as given"),
            );
        }
        if let Some(what) = perceived.command {
            self.request_warnings
                .warn(CharacterControllerError::InvalidCommand.code(), || {
                    format!("character controller command {what} is outside its documented range; the step went on past it")
                });
        }
        if let Some(what) = perceived.tether {
            self.request_warnings
                .warn(CharacterControllerError::InvalidTether.code(), || {
                    format!("character {what} request is outside its documented range; the step went on past it")
                });
        }
        if let Some(instance) = perceived.mesh_motion {
            self.request_warnings.warn(
                CharacterControllerError::InvalidMeshMotion { instance }.code(),
                || format!("character mesh instance {instance:?} has a non-finite velocity; its support carried the character without it"),
            );
        }
    }

    fn take_character_query_stats(&mut self) -> CharacterCollisionQueryStats {
        std::mem::take(&mut self.last_character_query_stats)
    }

    pub(super) fn capture_character_continuation(
        &mut self,
        request: NativeCharacterContinuationCaptureRequest,
    ) -> Result<NativeCharacterContinuationCheckpoint, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let receipt = session.last_character_receipt.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_CHARACTER_CONTINUATION",
                "character continuation capture requires an admitted character step",
            )
        })?;
        if receipt.generation != request.expected_generation {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_CHARACTER_CONTINUATION",
                "character continuation capture used a stale controller generation",
            ));
        }
        let config = session.last_character_config.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_CHARACTER_CONTINUATION",
                "character continuation capture had no admitted controller configuration",
            )
        })?;
        let mut motion = native_character_motion(receipt.motion_after);
        if motion.support_body.value != 0 {
            motion.support_body = NativeDynamicsBodyReference::default();
            motion.support_point_velocity = NativeVec3::default();
        }
        Ok(NativeCharacterContinuationCheckpoint {
            source_session_identity: request.session.value,
            source_generation: receipt.generation,
            config,
            motion,
        })
    }

    pub(super) fn default_character_controller_config(&self) -> NativeCharacterControllerConfig {
        native_character_config(CharacterControllerConfig::responsive_fps())
    }

    fn validate_character_controller_config(
        &self,
        value: NativeCharacterControllerConfig,
    ) -> Result<(), SpatialCharacterValidationError> {
        character_config(value)
            .map_err(SpatialCharacterValidationError::Service)?
            .validate()
            .map_err(|error| {
                SpatialCharacterValidationError::Controller(
                    CharacterControllerError::InvalidConfig(error),
                )
            })
    }

    fn validate_character_controller_command(
        &self,
        request: NativeCharacterControllerValidationRequest,
    ) -> Result<(), SpatialCharacterValidationError> {
        let config =
            character_config(request.config).map_err(SpatialCharacterValidationError::Service)?;
        character_command(request.command)
            .validate_against(&config)
            .map_err(SpatialCharacterValidationError::Controller)
    }

    pub(super) fn read_character_controller(
        &mut self,
        request: NativeCharacterControllerReadRequest,
    ) -> Result<NativeCharacterControllerResult, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let readout = session.controller.readout();
        let receipt = session.last_character_receipt.as_ref();
        let contacts = receipt
            .map(|value| {
                value
                    .contacts
                    .iter()
                    .map(|contact| {
                        native_character_contact(*contact, &session.last_character_mesh_entities)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
            .into_boxed_slice();
        let touches: Box<[_]> = (receipt.iter())
            .flat_map(|value| &value.touches)
            .map(native_character_body_touch)
            .collect();
        let result = NativeCharacterControllerResult {
            contacts: contacts.as_ptr(),
            contacts_len: contacts.len(),
            body_touches: touches.as_ptr(),
            body_touches_len: touches.len(),
            present: readout.is_some(),
            generation: readout.map_or(0, |value| value.generation),
            // As in the receipt, the proposal's own identity is not reported.
            entity: 0,
            command_sequence: readout.map_or(0, |value| value.command_sequence),
            grounded: readout.is_some_and(|value| value.grounded),
            block_count: receipt.map_or(0, |value| value.blocks.len() as u32),
            collision_world_hash: readout.map_or(0, |value| value.collision_world_hash),
            recovery_distance: receipt.map_or(0.0, |value| value.recovery_distance),
        };
        self.borrowed.hold((contacts, touches));
        Ok(result)
    }
}

/// The carry-anchor pose of a retained mesh instance. Collision admission
/// already refused non-finite values and a zero rotation, so the stored pose
/// only needs its rotation normalized.
fn retained_mesh_entity_transform(value: StaticMeshTransform) -> EntityTransform {
    let [x, y, z, w] = value.rotation;
    let inverse_length = (x * x + y * y + z * z + w * w).sqrt().recip();
    EntityTransform {
        translation: Vec3::new(
            value.translation[0] as f32,
            value.translation[1] as f32,
            value.translation[2] as f32,
        ),
        rotation: Quat::new(
            (x * inverse_length) as f32,
            (y * inverse_length) as f32,
            (z * inverse_length) as f32,
            (w * inverse_length) as f32,
        ),
        // The synthetic support entity is a rigid pose used only for carry
        // anchors. Retained mesh scale remains owned by the collision
        // projection and participates in its topology identity.
        scale: Vec3::ONE,
    }
}

fn character_motion(
    value: NativeCharacterMotion,
) -> Result<CharacterMotion, CsharpEngineServicesError> {
    let stance = match value.stance {
        NativeCharacterStance::Standing => CharacterStance::Standing,
        NativeCharacterStance::Crouched => CharacterStance::Crouched,
    };
    Ok(CharacterMotion {
        tether_attached: value.tether_attached,
        tether_id: value.tether_id,
        tether_length: value.tether_length,
        tether_taut: value.tether_taut,
        tether_anchor_id: value.tether_anchor_id,
        tether_anchor_point: native_vec3_value(value.tether_anchor_point),
        tether_local_anchor: native_vec3_value(value.tether_local_anchor),
        controlled_velocity: native_vec3_value(value.controlled_velocity),
        external_velocity: native_vec3_value(value.external_velocity),
        stance,
        grounded: value.grounded,
        wedged: value.wedged,
        jump_buffer_remaining: value.jump_buffer_remaining,
        coyote_remaining: value.coyote_remaining,
        landing_lockout_remaining: value.landing_lockout_remaining,
        support_entity: value
            .support_entity_present
            .then_some(EntityId::new(value.support_entity)),
        support_body: (value.support_body.value != 0)
            .then_some(DynamicsBodyId(value.support_body.value)),
        support_local_anchor: native_vec3_value(value.support_local_anchor),
        support_previous_translation: native_vec3_value(value.support_previous_translation),
        support_previous_rotation: if !value.support_entity_present && value.support_body.value == 0
        {
            Quat::IDENTITY
        } else {
            native_quat_value(value.support_previous_rotation)
        },
        support_point_velocity: native_vec3_value(value.support_point_velocity),
        fall_origin_y: value.fall_origin_y,
        peak_y: value.peak_y,
        last_command_sequence: value.last_command_sequence,
        collision_world_hash: value.collision_world_hash,
    })
}

/// Where each entity a character step names is.
type EntityPoses = Vec<(EntityId, EntityTransform)>;

/// Add the support pose the product reports, or remove it when the product
/// reports the support destroyed. A pose the call already has for that entity
/// (a retained mesh admission or a box obstacle) stays the support pose, so
/// the product may pass an empty support value for mesh support. Without a
/// pose for the continuation's support entity the controller observes
/// support loss and departs cleanly.
fn apply_character_support(
    poses: &mut EntityPoses,
    motion: NativeCharacterMotion,
    support: NativeCharacterSupport,
) {
    if !motion.support_entity_present || !support.present {
        return;
    }
    let entity = EntityId::new(support.entity);
    match support.lifecycle {
        NativeCharacterSupportLifecycle::Destroyed => {
            poses.retain(|(candidate, _)| *candidate != entity);
        }
        NativeCharacterSupportLifecycle::Active | NativeCharacterSupportLifecycle::Disabled => {
            if !poses.iter().any(|(candidate, _)| *candidate == entity) {
                poses.push((entity, native_entity_transform(support.transform)));
            }
        }
    }
}

fn character_mesh_instances(
    scene: &VoxelCollisionScene,
    values: &[NativeCharacterMeshInstance],
) -> Result<(EntityPoses, Vec<SpatialCharacterMeshInstance>), CsharpEngineServicesError> {
    let mut poses = Vec::with_capacity(values.len());
    let mut admitted = Vec::with_capacity(values.len());
    for value in values {
        let linear_velocity = native_vec3_value(value.linear_velocity);
        let angular_velocity = native_vec3_value(value.angular_velocity);
        let Some((_, retained_transform)) =
            scene.static_mesh_instance(StaticMeshInstanceId(value.instance))
        else {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_CHARACTER_MESH_INSTANCE",
                "C# mesh admission named a static instance absent from retained Spatial collision",
            ));
        };
        poses.push((
            EntityId::new(value.entity),
            retained_mesh_entity_transform(retained_transform),
        ));
        admitted.push(SpatialCharacterMeshInstance {
            instance: StaticMeshInstanceId(value.instance),
            entity: EntityId::new(value.entity),
            linear_velocity: core_space::WorldVec::new(
                f64::from(linear_velocity.x),
                f64::from(linear_velocity.y),
                f64::from(linear_velocity.z),
            ),
            angular_velocity: core_space::WorldVec::new(
                f64::from(angular_velocity.x),
                f64::from(angular_velocity.y),
                f64::from(angular_velocity.z),
            ),
        });
    }
    Ok((poses, admitted))
}

/// Poses for every product obstacle plus the collision-enabled boxes, in
/// entity order. A box is the obstacle's bounds placed at its translation:
/// the bounds already carry any scale, so the pose is the rigid translation
/// and rotation the controller carries a supported character with. Box values
/// are validated where collision consumes them.
fn character_obstacles(
    values: &[NativeCharacterObstacle],
) -> (EntityPoses, Vec<CharacterObstacle>) {
    let mut poses = Vec::with_capacity(values.len());
    let mut obstacles = Vec::with_capacity(values.len());
    for value in values {
        let transform = EntityTransform {
            scale: Vec3::ONE,
            ..native_entity_transform(value.transform)
        };
        poses.push((EntityId::new(value.entity), transform));
        if !value.collision_enabled {
            continue;
        }
        let min = native_vec3_value(value.bounds_min);
        let max = native_vec3_value(value.bounds_max);
        let center = transform.translation + (min + max) * 0.5;
        let half_extents = (max - min) * 0.5;
        let linear_velocity = native_vec3_value(value.linear_velocity);
        let angular_velocity = native_vec3_value(value.angular_velocity);
        obstacles.push(CharacterObstacle {
            id: value.entity,
            center: core_space::WorldPos::new(
                f64::from(center.x),
                f64::from(center.y),
                f64::from(center.z),
            ),
            half_extents: core_space::WorldVec::new(
                f64::from(half_extents.x),
                f64::from(half_extents.y),
                f64::from(half_extents.z),
            ),
            linear_velocity: core_space::WorldVec::new(
                f64::from(linear_velocity.x),
                f64::from(linear_velocity.y),
                f64::from(linear_velocity.z),
            ),
            angular_velocity: core_space::WorldVec::new(
                f64::from(angular_velocity.x),
                f64::from(angular_velocity.y),
                f64::from(angular_velocity.z),
            ),
        });
    }
    obstacles.sort_by_key(|obstacle| obstacle.id);
    (poses, obstacles)
}

/// The configuration, refusing a solver count that does not fit the
/// controller's field: for validation and the services that refuse it.
pub(super) fn character_config(
    value: NativeCharacterControllerConfig,
) -> Result<CharacterControllerConfig, CsharpEngineServicesError> {
    match character_config_saturating(value) {
        (config, None) => Ok(config),
        (_, Some((field, kind))) => Err(CsharpEngineServicesError::new(
            "CSHARP_CHARACTER_CONFIG",
            format!("{field} exceeded {kind}"),
        )),
    }
}

/// The configuration as a step reads it, with a solver count too large for
/// the controller's field saturated to the largest it holds (a count only
/// bounds a loop), and the first such count's field and type.
fn character_config_saturating(
    value: NativeCharacterControllerConfig,
) -> (
    CharacterControllerConfig,
    Option<(&'static str, &'static str)>,
) {
    let mut narrowed = None;
    let mut u8_field = |value: u32, field| {
        u8::try_from(value).unwrap_or_else(|_| {
            narrowed = narrowed.or(Some((field, "u8")));
            u8::MAX
        })
    };
    let mut config = CharacterControllerConfig::responsive_fps();
    config.shape.standing_height = value.shape.standing_height;
    config.shape.crouched_height = value.shape.crouched_height;
    config.shape.radius = value.shape.radius;
    config.shape.contact_skin = value.shape.contact_skin;
    config.shape.clearance_padding = value.shape.clearance_padding;
    config.ground.forward_speed = value.ground.forward_speed;
    config.ground.backward_speed = value.ground.backward_speed;
    config.ground.strafe_speed = value.ground.strafe_speed;
    config.ground.acceleration = value.ground.acceleration;
    config.ground.braking = value.ground.braking;
    config.ground.friction = value.ground.friction;
    config.ground.stop_speed = value.ground.stop_speed;
    config.ground.direction_change_multiplier = value.ground.direction_change_multiplier;
    config.air.maximum_speed = value.air.maximum_speed;
    config.air.acceleration = value.air.acceleration;
    config.air.braking = value.air.braking;
    config.air.wish_speed_cap = value.air.wish_speed_cap;
    config.air.lateral_control = value.air.lateral_control;
    config.air.drag = value.air.drag;
    config.vertical.gravity = value.vertical.gravity;
    config.vertical.terminal_rise_speed = value.vertical.terminal_rise_speed;
    config.vertical.terminal_fall_speed = value.vertical.terminal_fall_speed;
    config.vertical.jump_speed = value.vertical.jump_speed;
    config.vertical.grounded_downward_bias = value.vertical.grounded_downward_bias;
    config.jump.buffer_seconds = value.jump.buffer_seconds;
    config.jump.coyote_seconds = value.jump.coyote_seconds;
    config.jump.landing_lockout_seconds = value.jump.landing_lockout_seconds;
    config.jump.held_input_retriggers = value.jump.held_input_retriggers;
    config.surface.maximum_slope_radians = value.surface.maximum_slope_radians;
    config.surface.slope_hysteresis_radians = value.surface.slope_hysteresis_radians;
    config.surface.steep_slide_acceleration = value.surface.steep_slide_acceleration;
    config.surface.steep_slide_speed = value.surface.steep_slide_speed;
    config.surface.maximum_step_height = value.surface.maximum_step_height;
    config.surface.minimum_step_width = value.surface.minimum_step_width;
    config.surface.floor_snap_distance = value.surface.floor_snap_distance;
    config.surface.floor_snap_speed_limit = value.surface.floor_snap_speed_limit;
    config.surface.ledge_support_fraction = value.surface.ledge_support_fraction;
    config.recovery.maximum_distance = value.recovery.maximum_distance;
    config.recovery.maximum_speed = value.recovery.maximum_speed;
    config.recovery.normal_nudge = value.recovery.normal_nudge;
    config.recovery.unresolved_tolerance = value.recovery.unresolved_tolerance;
    config.platform.carry_translation = value.platform.carry_translation;
    config.platform.carry_rotation = value.platform.carry_rotation;
    config.platform.inherit_departure_velocity = value.platform.inherit_departure_velocity;
    config.platform.departure_velocity_factor = value.platform.departure_velocity_factor;
    config.platform.support_loss_grace_seconds = value.platform.support_loss_grace_seconds;
    config.platform.crush_tolerance = value.platform.crush_tolerance;
    config.external_motion.impulse_scale = value.external_motion.impulse_scale;
    config.external_motion.external_decay_per_second =
        value.external_motion.external_decay_per_second;
    config.external_motion.maximum_external_speed = value.external_motion.maximum_external_speed;
    config.external_motion.authored_mass = value.external_motion.authored_mass;
    config.external_motion.maximum_dynamic_impulse = value.external_motion.maximum_dynamic_impulse;
    config.solver.maximum_slide_planes =
        u8_field(value.solver.maximum_slide_planes, "maximumSlidePlanes");
    config.solver.maximum_cast_iterations = u8_field(
        value.solver.maximum_cast_iterations,
        "maximumCastIterations",
    );
    config.solver.maximum_recovery_passes = u8_field(
        value.solver.maximum_recovery_passes,
        "maximumRecoveryPasses",
    );
    config.solver.maximum_step_attempts =
        u8_field(value.solver.maximum_step_attempts, "maximumStepAttempts");
    let mut u16_field = |value: u32, field| {
        u16::try_from(value).unwrap_or_else(|_| {
            narrowed = narrowed.or(Some((field, "u16")));
            u16::MAX
        })
    };
    config.solver.maximum_contacts = u16_field(value.solver.maximum_contacts, "maximumContacts");
    config.solver.maximum_displacement_per_step = value.solver.maximum_displacement_per_step;
    config.solver.maximum_queries_per_step = u16_field(
        value.solver.maximum_queries_per_step,
        "maximumQueriesPerStep",
    );
    (config, narrowed)
}

pub(super) fn native_character_config(
    value: CharacterControllerConfig,
) -> NativeCharacterControllerConfig {
    NativeCharacterControllerConfig {
        shape: NativeCharacterShapeConfig {
            standing_height: value.shape.standing_height,
            crouched_height: value.shape.crouched_height,
            radius: value.shape.radius,
            contact_skin: value.shape.contact_skin,
            clearance_padding: value.shape.clearance_padding,
        },
        ground: NativeCharacterGroundConfig {
            forward_speed: value.ground.forward_speed,
            backward_speed: value.ground.backward_speed,
            strafe_speed: value.ground.strafe_speed,
            acceleration: value.ground.acceleration,
            braking: value.ground.braking,
            friction: value.ground.friction,
            stop_speed: value.ground.stop_speed,
            direction_change_multiplier: value.ground.direction_change_multiplier,
        },
        air: NativeCharacterAirConfig {
            maximum_speed: value.air.maximum_speed,
            acceleration: value.air.acceleration,
            braking: value.air.braking,
            wish_speed_cap: value.air.wish_speed_cap,
            lateral_control: value.air.lateral_control,
            drag: value.air.drag,
        },
        vertical: NativeCharacterVerticalConfig {
            gravity: value.vertical.gravity,
            terminal_rise_speed: value.vertical.terminal_rise_speed,
            terminal_fall_speed: value.vertical.terminal_fall_speed,
            jump_speed: value.vertical.jump_speed,
            grounded_downward_bias: value.vertical.grounded_downward_bias,
        },
        jump: NativeCharacterJumpConfig {
            buffer_seconds: value.jump.buffer_seconds,
            coyote_seconds: value.jump.coyote_seconds,
            landing_lockout_seconds: value.jump.landing_lockout_seconds,
            held_input_retriggers: value.jump.held_input_retriggers,
        },
        surface: NativeCharacterSurfaceConfig {
            maximum_slope_radians: value.surface.maximum_slope_radians,
            slope_hysteresis_radians: value.surface.slope_hysteresis_radians,
            steep_slide_acceleration: value.surface.steep_slide_acceleration,
            steep_slide_speed: value.surface.steep_slide_speed,
            maximum_step_height: value.surface.maximum_step_height,
            minimum_step_width: value.surface.minimum_step_width,
            floor_snap_distance: value.surface.floor_snap_distance,
            floor_snap_speed_limit: value.surface.floor_snap_speed_limit,
            ledge_support_fraction: value.surface.ledge_support_fraction,
        },
        recovery: NativeCharacterRecoveryConfig {
            maximum_distance: value.recovery.maximum_distance,
            maximum_speed: value.recovery.maximum_speed,
            normal_nudge: value.recovery.normal_nudge,
            unresolved_tolerance: value.recovery.unresolved_tolerance,
        },
        platform: NativeCharacterPlatformConfig {
            carry_translation: value.platform.carry_translation,
            carry_rotation: value.platform.carry_rotation,
            inherit_departure_velocity: value.platform.inherit_departure_velocity,
            departure_velocity_factor: value.platform.departure_velocity_factor,
            support_loss_grace_seconds: value.platform.support_loss_grace_seconds,
            crush_tolerance: value.platform.crush_tolerance,
        },
        external_motion: NativeCharacterExternalMotionConfig {
            impulse_scale: value.external_motion.impulse_scale,
            external_decay_per_second: value.external_motion.external_decay_per_second,
            maximum_external_speed: value.external_motion.maximum_external_speed,
            authored_mass: value.external_motion.authored_mass,
            maximum_dynamic_impulse: value.external_motion.maximum_dynamic_impulse,
        },
        solver: NativeCharacterSolverConfig {
            maximum_slide_planes: u32::from(value.solver.maximum_slide_planes),
            maximum_cast_iterations: u32::from(value.solver.maximum_cast_iterations),
            maximum_recovery_passes: u32::from(value.solver.maximum_recovery_passes),
            maximum_contacts: u32::from(value.solver.maximum_contacts),
            maximum_step_attempts: u32::from(value.solver.maximum_step_attempts),
            maximum_displacement_per_step: value.solver.maximum_displacement_per_step,
            maximum_queries_per_step: u32::from(value.solver.maximum_queries_per_step),
        },
    }
}

fn character_command(value: NativeCharacterControllerCommand) -> CharacterControllerCommand {
    CharacterControllerCommand {
        movement: engine_spatial::CharacterMovementRequest {
            mode: match value.movement.mode {
                NativeCharacterMovementMode::Walking => {
                    engine_spatial::CharacterMovementMode::Walking
                }
                NativeCharacterMovementMode::Swimming => {
                    engine_spatial::CharacterMovementMode::Swimming
                }
                NativeCharacterMovementMode::Climbing => {
                    engine_spatial::CharacterMovementMode::Climbing
                }
                NativeCharacterMovementMode::Flying => {
                    engine_spatial::CharacterMovementMode::Flying
                }
            },
            vertical_intent: value.movement.vertical_intent,
            speed: value.movement.speed,
            acceleration: value.movement.acceleration,
            drag: value.movement.drag,
            minimum: native_vec3_value(value.movement.minimum),
            maximum: native_vec3_value(value.movement.maximum),
            gravity_scale: value.movement.gravity_scale,
            buoyancy: value.movement.buoyancy,
            climb_reach: value.movement.climb_reach,
            rail_body: (value.movement.rail_body.value != 0)
                .then_some(DynamicsBodyId(value.movement.rail_body.value)),
        },
        tether: None,
        planar_intent: Vec2::new(value.planar_intent.x, value.planar_intent.y),
        heading_yaw_radians: value.heading_yaw_radians,
        jump_pressed: value.jump_pressed,
        jump_held: value.jump_held,
        crouch_requested: value.crouch_requested,
        external_velocity: native_vec3_value(value.external_velocity),
        external_impulse: native_vec3_value(value.external_impulse),
        step_seconds: value.step_seconds,
        sequence: value.sequence,
    }
}

fn native_character_motion(value: CharacterMotion) -> NativeCharacterMotion {
    NativeCharacterMotion {
        tether_attached: value.tether_attached,
        tether_id: value.tether_id,
        tether_length: value.tether_length,
        tether_taut: value.tether_taut,
        tether_anchor_id: value.tether_anchor_id,
        tether_anchor_point: native_vec3(value.tether_anchor_point),
        tether_local_anchor: native_vec3(value.tether_local_anchor),
        controlled_velocity: native_vec3(value.controlled_velocity),
        external_velocity: native_vec3(value.external_velocity),
        grounded: value.grounded,
        wedged: value.wedged,
        stance: match value.stance {
            CharacterStance::Standing => NativeCharacterStance::Standing,
            CharacterStance::Crouched => NativeCharacterStance::Crouched,
        },
        jump_buffer_remaining: value.jump_buffer_remaining,
        coyote_remaining: value.coyote_remaining,
        landing_lockout_remaining: value.landing_lockout_remaining,
        support_entity_present: value.support_entity.is_some(),
        support_entity: value.support_entity.map_or(0, EntityId::raw),
        support_body: body_reference(value.support_body),
        support_local_anchor: native_vec3(value.support_local_anchor),
        support_previous_translation: native_vec3(value.support_previous_translation),
        support_previous_rotation: native_quat(value.support_previous_rotation),
        support_point_velocity: native_vec3(value.support_point_velocity),
        fall_origin_y: value.fall_origin_y,
        peak_y: value.peak_y,
        last_command_sequence: value.last_command_sequence,
        collision_world_hash: value.collision_world_hash,
    }
}

pub(super) fn native_character_source(
    source: CharacterCollisionSource,
    mesh_entities: &BTreeMap<u64, u64>,
) -> (
    NativeCharacterCollisionSourceKind,
    u64,
    u64,
    u64,
    i64,
    i64,
    i64,
) {
    match source {
        CharacterCollisionSource::VoxelChunk(chunk) => (
            NativeCharacterCollisionSourceKind::VoxelChunk,
            0,
            0,
            0,
            chunk.x,
            chunk.y,
            chunk.z,
        ),
        CharacterCollisionSource::StaticMesh { instance, asset } => {
            mesh_entities.get(&instance.0).map_or(
                (
                    NativeCharacterCollisionSourceKind::StaticMesh,
                    0,
                    instance.0,
                    asset.0,
                    0,
                    0,
                    0,
                ),
                |entity| {
                    (
                        NativeCharacterCollisionSourceKind::ActiveEntity,
                        *entity,
                        instance.0,
                        asset.0,
                        0,
                        0,
                        0,
                    )
                },
            )
        }
        CharacterCollisionSource::ActiveEntity(entity) => (
            NativeCharacterCollisionSourceKind::ActiveEntity,
            entity,
            0,
            0,
            0,
            0,
            0,
        ),
        CharacterCollisionSource::DynamicsBody(_) => (
            NativeCharacterCollisionSourceKind::DynamicsBody,
            0,
            0,
            0,
            0,
            0,
            0,
        ),
    }
}

fn body_reference(body: Option<DynamicsBodyId>) -> NativeDynamicsBodyReference {
    NativeDynamicsBodyReference {
        value: body.map_or(0, |body| body.0),
    }
}

/// The Dynamics body a surface is of, if it is of one.
fn source_body(source: CharacterCollisionSource) -> NativeDynamicsBodyReference {
    body_reference(match source {
        CharacterCollisionSource::DynamicsBody(body) => Some(body),
        _ => None,
    })
}

fn native_character_body_touch(value: &CharacterBodyTouch) -> NativeCharacterBodyTouch {
    NativeCharacterBodyTouch {
        present: true,
        kind: match value.kind {
            CharacterBodyTouchKind::Passed => NativeCharacterBodyTouchKind::Passed,
            CharacterBodyTouchKind::Met => NativeCharacterBodyTouchKind::Met,
            CharacterBodyTouchKind::Pushed => NativeCharacterBodyTouchKind::Pushed,
            CharacterBodyTouchKind::Crushed => NativeCharacterBodyTouchKind::Crushed,
        },
        anchor: crate::dynamics::native_anchor_observation(
            body_reference(Some(value.body)),
            native_vec3(value.local_anchor),
            value.anchor,
        ),
        normal: native_vec3(value.normal),
        approach_speed: value.approach_speed,
        depth: value.depth,
        impulse: native_vec3(value.impulse),
    }
}

fn native_character_block_flags(mask: u32) -> NativeCharacterBlockFlags {
    match mask {
        0 => NativeCharacterBlockFlags::None,
        1 => NativeCharacterBlockFlags::Wall,
        2 => NativeCharacterBlockFlags::Ceiling,
        3 => NativeCharacterBlockFlags::WallCeiling,
        4 => NativeCharacterBlockFlags::SteepSlope,
        5 => NativeCharacterBlockFlags::WallSteepSlope,
        6 => NativeCharacterBlockFlags::CeilingSteepSlope,
        7 => NativeCharacterBlockFlags::WallCeilingSteepSlope,
        8 => NativeCharacterBlockFlags::StartSolid,
        9 => NativeCharacterBlockFlags::WallStartSolid,
        10 => NativeCharacterBlockFlags::CeilingStartSolid,
        11 => NativeCharacterBlockFlags::WallCeilingStartSolid,
        12 => NativeCharacterBlockFlags::SteepSlopeStartSolid,
        13 => NativeCharacterBlockFlags::WallSteepSlopeStartSolid,
        14 => NativeCharacterBlockFlags::CeilingSteepSlopeStartSolid,
        15 => NativeCharacterBlockFlags::WallCeilingSteepSlopeStartSolid,
        16 => NativeCharacterBlockFlags::SolverBudget,
        17 => NativeCharacterBlockFlags::WallSolverBudget,
        18 => NativeCharacterBlockFlags::CeilingSolverBudget,
        19 => NativeCharacterBlockFlags::WallCeilingSolverBudget,
        20 => NativeCharacterBlockFlags::SteepSlopeSolverBudget,
        21 => NativeCharacterBlockFlags::WallSteepSlopeSolverBudget,
        22 => NativeCharacterBlockFlags::CeilingSteepSlopeSolverBudget,
        23 => NativeCharacterBlockFlags::WallCeilingSteepSlopeSolverBudget,
        24 => NativeCharacterBlockFlags::StartSolidSolverBudget,
        25 => NativeCharacterBlockFlags::WallStartSolidSolverBudget,
        26 => NativeCharacterBlockFlags::CeilingStartSolidSolverBudget,
        27 => NativeCharacterBlockFlags::WallCeilingStartSolidSolverBudget,
        28 => NativeCharacterBlockFlags::SteepSlopeStartSolidSolverBudget,
        29 => NativeCharacterBlockFlags::WallSteepSlopeStartSolidSolverBudget,
        30 => NativeCharacterBlockFlags::CeilingSteepSlopeStartSolidSolverBudget,
        31 => NativeCharacterBlockFlags::WallCeilingSteepSlopeStartSolidSolverBudget,
        _ => unreachable!("character block mask only contains five owner bits"),
    }
}

fn native_character_contact(
    value: CharacterContactFact,
    mesh_entities: &BTreeMap<u64, u64>,
) -> NativeCharacterContact {
    let (
        source_kind,
        source_entity,
        source_instance,
        source_asset,
        source_voxel_x,
        source_voxel_y,
        source_voxel_z,
    ) = native_character_source(value.source, mesh_entities);
    NativeCharacterContact {
        present: true,
        kind: match value.kind {
            CharacterContactKind::Ground => NativeCharacterContactKind::Ground,
            CharacterContactKind::SteepSlope => NativeCharacterContactKind::SteepSlope,
            CharacterContactKind::Wall => NativeCharacterContactKind::Wall,
            CharacterContactKind::Ceiling => NativeCharacterContactKind::Ceiling,
        },
        start_solid: value.start_solid,
        point: native_vec3(value.point),
        normal: native_vec3(value.normal),
        time_of_impact: value.time_of_impact,
        source_kind,
        source_entity,
        source_body: source_body(value.source),
        source_instance,
        source_asset,
        source_voxel_x,
        source_voxel_y,
        source_voxel_z,
    }
}

fn native_character_ground(
    value: CharacterGroundFact,
    mesh_entities: &BTreeMap<u64, u64>,
) -> NativeCharacterGround {
    let (
        source_kind,
        source_entity,
        source_instance,
        source_asset,
        source_voxel_x,
        source_voxel_y,
        source_voxel_z,
    ) = native_character_source(value.source, mesh_entities);
    NativeCharacterGround {
        present: true,
        point: native_vec3(value.point),
        normal: native_vec3(value.normal),
        snapped_distance: value.snapped_distance,
        source_kind,
        source_entity,
        source_body: source_body(value.source),
        source_instance,
        source_asset,
        source_voxel_x,
        source_voxel_y,
        source_voxel_z,
    }
}

fn native_character_receipt(
    receipt: &engine_spatial::CharacterControllerReceipt,
    mesh_entities: &BTreeMap<u64, u64>,
) -> NativeCharacterStepReceipt {
    let contact = receipt
        .contacts
        .first()
        .copied()
        .map(|contact| native_character_contact(contact, mesh_entities))
        .unwrap_or_default();
    let ground = receipt
        .ground
        .map(|ground| native_character_ground(ground, mesh_entities))
        .unwrap_or_default();
    let floor_probe = receipt
        .floor_probe
        .map(|probe| NativeCharacterFloorProbe {
            present: true,
            rejected_hit: probe
                .rejected_hit
                .map(|contact| native_character_contact(contact, mesh_entities))
                .unwrap_or_default(),
            accepted_support: probe
                .accepted_support
                .map(|ground| native_character_ground(ground, mesh_entities))
                .unwrap_or_default(),
        })
        .unwrap_or_default();
    let stance = NativeCharacterStanceFact {
        requested: match receipt.stance.requested {
            CharacterStance::Standing => NativeCharacterStance::Standing,
            CharacterStance::Crouched => NativeCharacterStance::Crouched,
        },
        accepted: match receipt.stance.accepted {
            CharacterStance::Standing => NativeCharacterStance::Standing,
            CharacterStance::Crouched => NativeCharacterStance::Crouched,
        },
        blocked: receipt.stance.blocked,
    };
    let step = receipt
        .step
        .map(|value| NativeCharacterStep {
            present: true,
            attempted: value.attempted,
            accepted: value.accepted,
            rise: value.rise,
        })
        .unwrap_or_default();
    let platform = receipt
        .platform
        .map(|value| NativeCharacterPlatform {
            present: true,
            entity: match value.support {
                CharacterSupporter::Entity(entity) => entity.raw(),
                CharacterSupporter::Body(_) => 0,
            },
            body: body_reference(match value.support {
                CharacterSupporter::Entity(_) => None,
                CharacterSupporter::Body(body) => Some(body),
            }),
            carried_displacement: native_vec3(value.carried_displacement),
            point_velocity: native_vec3(value.point_velocity),
            departed: value.departed,
        })
        .unwrap_or_default();
    let block_mask = receipt.blocks.iter().fold(0u32, |mask, block| {
        mask | match block {
            engine_spatial::CharacterBlockKind::Wall => 1,
            engine_spatial::CharacterBlockKind::Ceiling => 2,
            engine_spatial::CharacterBlockKind::SteepSlope => 4,
            engine_spatial::CharacterBlockKind::StartSolid => 8,
            engine_spatial::CharacterBlockKind::SolverBudget => 16,
        }
    });
    NativeCharacterStepReceipt {
        movement: NativeCharacterMovementFact {
            mode: match receipt.movement.mode {
                engine_spatial::CharacterMovementMode::Walking => {
                    NativeCharacterMovementMode::Walking
                }
                engine_spatial::CharacterMovementMode::Swimming => {
                    NativeCharacterMovementMode::Swimming
                }
                engine_spatial::CharacterMovementMode::Climbing => {
                    NativeCharacterMovementMode::Climbing
                }
                engine_spatial::CharacterMovementMode::Flying => {
                    NativeCharacterMovementMode::Flying
                }
            },
            immersion: receipt.movement.immersion,
            head_submerged: receipt.movement.head_submerged,
            climb_attached: receipt.movement.climb_attached,
            climb_at_bottom: receipt.movement.climb_at_bottom,
            climb_at_top: receipt.movement.climb_at_top,
        },
        tether: native_character_tether_fact(receipt.tether),
        generation: receipt.generation,
        // The product owns its character's identity; the proposal's own is
        // call-local and not reported.
        entity: 0,
        command_sequence: receipt.command_sequence,
        transform_before: native_transform_at(receipt.position_before),
        transform: native_transform_at(receipt.position_after),
        motion: native_character_motion(receipt.motion_after),
        wish_velocity: native_vec3(receipt.wish_velocity),
        displacement: native_vec3(receipt.displacement),
        contact,
        ground,
        floor_probe,
        stance,
        step,
        platform,
        block_flags: native_character_block_flags(block_mask),
        contact_count: receipt.contacts.len() as u32,
        cast_count: receipt.cast_count as u32,
        recovery_passes: receipt.recovery_passes as u32,
        recovery_distance: receipt.recovery_distance,
        body_touch: (receipt.touches.first())
            .map(native_character_body_touch)
            .unwrap_or_default(),
        body_touch_count: receipt.touches.len() as u32,
    }
}

fn native_transform_at(position: Vec3) -> NativeTransform {
    NativeTransform {
        translation: native_vec3(position),
        rotation: native_quat(Quat::IDENTITY),
        scale: native_vec3(Vec3::ONE),
    }
}

fn native_entity_transform(value: NativeTransform) -> EntityTransform {
    EntityTransform {
        translation: native_vec3_value(value.translation),
        rotation: native_quat_value(value.rotation),
        scale: native_vec3_value(value.scale),
    }
}

pub(super) unsafe extern "C" fn propose_character_step(
    context: *mut c_void,
    request: *const NativeCharacterStepRequest,
    receipt: *mut NativeCharacterStepReceipt,
    error_receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error_receipt,
        |bridge: &mut RuntimeSpatialBridge| {
            let started = Instant::now();
            let result = bridge.propose_character(*request);
            let duration_us = started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
            let cast_count = result
                .as_ref()
                .map_or(0, |receipt| u64::from(receipt.cast_count));
            let query_stats = bridge.take_character_query_stats();
            bridge.record_character_step_attribution(duration_us, cast_count, query_stats);
            result
        },
    )
}

pub(super) unsafe extern "C" fn capture_character_continuation(
    context: *mut c_void,
    request: NativeCharacterContinuationCaptureRequest,
    checkpoint: *mut NativeCharacterContinuationCheckpoint,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        checkpoint,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.capture_character_continuation(request),
    )
}

pub(super) unsafe extern "C" fn default_character_controller_config(
    context: *mut c_void,
    config: *mut NativeCharacterControllerConfig,
) -> i32 {
    let bridge = unsafe { &mut *context.cast::<RuntimeSpatialBridge>() };
    unsafe { *config = bridge.default_character_controller_config() };
    ABI_OK
}

pub(super) unsafe extern "C" fn validate_character_controller_config(
    context: *mut c_void,
    config: *const NativeCharacterControllerConfig,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.validate_character_controller_config(*config),
    )
}

pub(super) unsafe extern "C" fn validate_character_controller_command(
    context: *mut c_void,
    request: *const NativeCharacterControllerValidationRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        receipt,
        |bridge: &mut RuntimeSpatialBridge| bridge.validate_character_controller_command(*request),
    )
}

pub(super) unsafe extern "C" fn read_character_controller(
    context: *mut c_void,
    request: NativeCharacterControllerReadRequest,
    result: *mut NativeCharacterControllerResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_character_controller(request),
    )
}

pub(super) fn character_obstacle(
    value: NativeSpatialEntityCollider,
) -> Result<CharacterObstacle, CsharpEngineServicesError> {
    let (min, max) = collider_bounds(value);
    Ok(CharacterObstacle {
        id: value.entity,
        center: core_space::WorldPos::new(
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        ),
        half_extents: core_space::WorldVec::new(
            (max[0] - min[0]) * 0.5,
            (max[1] - min[1]) * 0.5,
            (max[2] - min[2]) * 0.5,
        ),
        linear_velocity: core_space::WorldVec::ZERO,
        angular_velocity: core_space::WorldVec::ZERO,
    })
}

pub(super) fn native_character_collision_source(
    value: engine_spatial::CharacterCollisionSource,
) -> NativeSpatialHit {
    match value {
        engine_spatial::CharacterCollisionSource::VoxelChunk(_) => NativeSpatialHit {
            kind: NativeSpatialHitKind::Voxel,
            ..Default::default()
        },
        engine_spatial::CharacterCollisionSource::StaticMesh { instance, asset } => {
            NativeSpatialHit {
                kind: NativeSpatialHitKind::StaticMesh,
                instance: instance.0,
                asset: asset.0,
                ..Default::default()
            }
        }
        engine_spatial::CharacterCollisionSource::ActiveEntity(entity) => NativeSpatialHit {
            kind: NativeSpatialHitKind::Entity,
            entity,
            ..Default::default()
        },
        // Queries of a session's own collision meet none.
        engine_spatial::CharacterCollisionSource::DynamicsBody(_) => NativeSpatialHit::default(),
    }
}

fn character_tether(
    value: NativeCharacterTetherRequest,
) -> Option<engine_spatial::CharacterTetherRequest> {
    value
        .enabled
        .then_some(engine_spatial::CharacterTetherRequest {
            id: value.id,
            local_anchor: native_vec3_value(value.local_anchor),
            anchor_id: if value.dynamic {
                value.dynamic_anchor.body.value
            } else {
                0
            },
            anchor_valid: !value.dynamic
                || (value.dynamic_anchor.valid && value.dynamic_anchor.body.value != 0),
            anchor_point: native_vec3_value(if value.dynamic {
                value.dynamic_anchor.point
            } else {
                value.fixed_anchor
            }),
            anchor_velocity: if value.dynamic {
                native_vec3_value(value.dynamic_anchor.point_velocity)
            } else {
                Vec3::ZERO
            },
            anchor_response: if value.dynamic {
                [
                    native_vec3_value(value.dynamic_anchor.response_x),
                    native_vec3_value(value.dynamic_anchor.response_y),
                    native_vec3_value(value.dynamic_anchor.response_z),
                ]
            } else {
                [Vec3::ZERO; 3]
            },
            maximum_length: value.maximum_length,
            target_length: value.target_length,
            reel_speed: value.reel_speed,
        })
}

fn native_character_tether_fact(
    value: engine_spatial::CharacterTetherFact,
) -> NativeCharacterTetherFact {
    NativeCharacterTetherFact {
        id: value.id,
        attached: value.attached,
        released: value.released,
        invalidated: value.invalidated,
        taut: value.taut,
        caught: value.caught,
        saturated: value.saturated,
        unresolved: value.unresolved,
        character_point: native_vec3(value.character_point),
        anchor_point: native_vec3(value.anchor_point),
        maximum_length: value.maximum_length,
        distance: value.distance,
        radial_velocity: value.radial_velocity,
        tangential_velocity: native_vec3(value.tangential_velocity),
        correction: native_vec3(value.correction),
        reaction: NativeDynamicsAnchorReaction::default(),
    }
}
