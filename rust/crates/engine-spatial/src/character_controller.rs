use std::collections::BTreeSet;

use core_ids::EntityId;
use core_math::{Vec2, Vec3};
use core_space::{WorldPos, WorldVec};
use entity_state::{
    replace_character_motion_state, CharacterMotionComponent, CharacterMotionPublicationError,
    CharacterMotionStateReplacement, CharacterStance, ComponentRevision, EntityLifecycle,
    EntityState, EntityTransform, Quat, RigidBodyComponent, TransformComponent,
};
use serde::{Deserialize, Serialize};
use svc_collision::{
    cast_character_capsule_against_obstacles_with_stats,
    character_capsule_overlap_obstacles_with_stats, CharacterCapsule, CharacterCapsuleCastHit,
    CharacterCapsuleOverlap, CharacterCollisionQueryError, CharacterCollisionQueryStats,
    CharacterCollisionSource, CharacterObstacle, StaticMeshInstanceId,
};

use crate::character_tether::CharacterTetherSolve;
use crate::{CharacterTetherFact, CharacterTetherRequest, VoxelCollisionScene};

const PITCH_EPSILON: f32 = 0.001;
/// The longest interval the solver integrates at once. A longer step is
/// solved as equal sub-steps no longer than this, so jump arcs, friction and
/// the displacement envelope behave as they do at ordinary rates.
const SOLVER_STEP_SECONDS: f32 = 1.0 / 15.0;
/// The longest step a command may ask for: the runtime's slowest fixed step
/// (1 Hz), fifteen sub-steps.
const MAXIMUM_STEP_SECONDS: f32 = 1.0;
/// The radius of the probe dropped at a step's tread probe centre, as a
/// fraction of the support radius: thin enough to find what lies under the
/// centre, still a valid capsule however the recovery nudge is set.
const TREAD_CENTRE_PROBE_FRACTION: f64 = 0.01;

macro_rules! defaulted_config {
    ($name:ident { $($field:ident : $ty:ty = $value:expr),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        #[non_exhaustive]
        pub struct $name { $(pub $field: $ty),+ }

        impl Default for $name {
            fn default() -> Self { Self { $($field: $value),+ } }
        }
    };
}

defaulted_config!(CharacterShapeConfig {
    standing_height: f32 = 1.8,
    crouched_height: f32 = 1.1,
    radius: f32 = 0.35,
    contact_skin: f32 = 0.02,
    clearance_padding: f32 = 0.01,
});

defaulted_config!(CharacterGroundConfig {
    forward_speed: f32 = 5.0,
    backward_speed: f32 = 4.5,
    strafe_speed: f32 = 5.0,
    acceleration: f32 = 35.0,
    braking: f32 = 45.0,
    friction: f32 = 8.0,
    stop_speed: f32 = 2.0,
    direction_change_multiplier: f32 = 1.0,
});

defaulted_config!(CharacterAirConfig {
    maximum_speed: f32 = 5.0,
    acceleration: f32 = 12.0,
    braking: f32 = 0.0,
    wish_speed_cap: f32 = 5.0,
    lateral_control: f32 = 1.0,
    drag: f32 = 0.0,
});

defaulted_config!(CharacterVerticalConfig {
    gravity: f32 = 20.0,
    terminal_rise_speed: f32 = 55.0,
    terminal_fall_speed: f32 = 55.0,
    jump_speed: f32 = 7.0,
    grounded_downward_bias: f32 = 0.5,
});

defaulted_config!(CharacterJumpConfig {
    buffer_seconds: f32 = 0.12,
    coyote_seconds: f32 = 0.10,
    landing_lockout_seconds: f32 = 0.0,
    held_input_retriggers: bool = false,
});

defaulted_config!(CharacterSurfaceConfig {
    maximum_slope_radians: f32 = 50.0_f32.to_radians(),
    slope_hysteresis_radians: f32 = 1.0_f32.to_radians(),
    steep_slide_acceleration: f32 = 20.0,
    steep_slide_speed: f32 = 12.0,
    maximum_step_height: f32 = 0.4,
    minimum_step_width: f32 = 0.05,
    floor_snap_distance: f32 = 0.25,
    floor_snap_speed_limit: f32 = 10.0,
    ledge_support_fraction: f32 = 0.25,
});

defaulted_config!(CharacterRecoveryConfig {
    maximum_distance: f32 = 0.5,
    maximum_speed: f32 = 20.0,
    normal_nudge: f32 = 0.001,
    unresolved_tolerance: f32 = 0.002,
});

defaulted_config!(CharacterPlatformConfig {
    carry_translation: bool = true,
    carry_rotation: bool = true,
    inherit_departure_velocity: bool = true,
    departure_velocity_factor: f32 = 1.0,
    support_loss_grace_seconds: f32 = 0.0,
    crush_tolerance: f32 = 0.02,
});

defaulted_config!(CharacterExternalMotionConfig {
    impulse_scale: f32 = 1.0,
    external_decay_per_second: f32 = 0.0,
    maximum_external_speed: f32 = 50.0,
    authored_mass: f32 = 80.0,
    dynamic_impulse_factor: f32 = 1.0,
    maximum_dynamic_impulse: f32 = 500.0,
});

defaulted_config!(CharacterSolverConfig {
    maximum_slide_planes: u8 = 5,
    maximum_cast_iterations: u8 = 8,
    maximum_recovery_passes: u8 = 4,
    maximum_contacts: u16 = 32,
    maximum_step_attempts: u8 = 1,
    maximum_displacement_per_step: f32 = 10.0,
    maximum_queries_per_step: u16 = 64,
});

/// Forward-compatible character-controller policy.
///
/// External callers construct this through [`Default`], mutate public nested
/// fields, or decode a sparse document. The non-exhaustive shape prevents an
/// exhaustive external literal from turning a newly defaulted field into a
/// source break.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
#[non_exhaustive]
pub struct CharacterControllerConfig {
    pub shape: CharacterShapeConfig,
    pub ground: CharacterGroundConfig,
    pub air: CharacterAirConfig,
    pub vertical: CharacterVerticalConfig,
    pub jump: CharacterJumpConfig,
    pub surface: CharacterSurfaceConfig,
    pub recovery: CharacterRecoveryConfig,
    pub platform: CharacterPlatformConfig,
    pub external_motion: CharacterExternalMotionConfig,
    pub solver: CharacterSolverConfig,
}

impl CharacterControllerConfig {
    pub fn responsive_fps() -> Self {
        Self::default()
    }

    /// Every rule the configuration documents: the product's own validation
    /// (`ValidateCharacterControllerConfig`). A step refuses less; see
    /// [`Self::admit`].
    pub fn validate(&self) -> Result<(), CharacterConfigError> {
        match self.rules().first {
            Some(broken) => Err(broken),
            None => Ok(()),
        }
    }

    /// What a step needs of a trusted configuration. It refuses a value
    /// that is not finite, which would stay in the motion the step returns
    /// or refuse every step at its collision query, and an authored mass
    /// that is not positive, which the tether divides by. Otherwise it
    /// returns the first other documented rule the configuration breaks, if
    /// any, which the step goes on past with the value as given.
    pub fn admit(&self) -> Result<Option<CharacterConfigError>, CharacterConfigError> {
        let rules = self.rules();
        match rules.refused {
            Some(refused) => Err(refused),
            None => Ok(rules.first),
        }
    }

    /// Every rule, in order.
    fn rules(&self) -> ConfigRules {
        let mut rules = ConfigRules::default();
        rules.positive("shape.standingHeight", self.shape.standing_height);
        rules.positive("shape.crouchedHeight", self.shape.crouched_height);
        rules.positive("shape.radius", self.shape.radius);
        rules.documents(
            "shape.crouchedHeight",
            self.shape.standing_height > self.shape.crouched_height
                && self.shape.crouched_height >= self.shape.radius * 2.0,
        );
        for (field, value) in [
            ("shape.contactSkin", self.shape.contact_skin),
            ("shape.clearancePadding", self.shape.clearance_padding),
            ("ground.forwardSpeed", self.ground.forward_speed),
            ("ground.backwardSpeed", self.ground.backward_speed),
            ("ground.strafeSpeed", self.ground.strafe_speed),
            ("ground.acceleration", self.ground.acceleration),
            ("ground.braking", self.ground.braking),
            ("ground.friction", self.ground.friction),
            ("ground.stopSpeed", self.ground.stop_speed),
            ("air.maximumSpeed", self.air.maximum_speed),
            ("air.acceleration", self.air.acceleration),
            ("air.braking", self.air.braking),
            ("air.wishSpeedCap", self.air.wish_speed_cap),
            ("air.drag", self.air.drag),
            ("vertical.gravity", self.vertical.gravity),
            (
                "vertical.terminalRiseSpeed",
                self.vertical.terminal_rise_speed,
            ),
            (
                "vertical.terminalFallSpeed",
                self.vertical.terminal_fall_speed,
            ),
            ("vertical.jumpSpeed", self.vertical.jump_speed),
            (
                "vertical.groundedDownwardBias",
                self.vertical.grounded_downward_bias,
            ),
            ("jump.bufferSeconds", self.jump.buffer_seconds),
            ("jump.coyoteSeconds", self.jump.coyote_seconds),
            (
                "jump.landingLockoutSeconds",
                self.jump.landing_lockout_seconds,
            ),
            (
                "surface.steepSlideAcceleration",
                self.surface.steep_slide_acceleration,
            ),
            ("surface.steepSlideSpeed", self.surface.steep_slide_speed),
            (
                "surface.maximumStepHeight",
                self.surface.maximum_step_height,
            ),
            ("surface.minimumStepWidth", self.surface.minimum_step_width),
            (
                "surface.floorSnapDistance",
                self.surface.floor_snap_distance,
            ),
            (
                "surface.floorSnapSpeedLimit",
                self.surface.floor_snap_speed_limit,
            ),
            ("recovery.maximumDistance", self.recovery.maximum_distance),
            ("recovery.maximumSpeed", self.recovery.maximum_speed),
            ("recovery.normalNudge", self.recovery.normal_nudge),
            (
                "recovery.unresolvedTolerance",
                self.recovery.unresolved_tolerance,
            ),
            (
                "platform.departureVelocityFactor",
                self.platform.departure_velocity_factor,
            ),
            (
                "platform.supportLossGraceSeconds",
                self.platform.support_loss_grace_seconds,
            ),
            ("platform.crushTolerance", self.platform.crush_tolerance),
            (
                "externalMotion.impulseScale",
                self.external_motion.impulse_scale,
            ),
            (
                "externalMotion.externalDecayPerSecond",
                self.external_motion.external_decay_per_second,
            ),
            (
                "externalMotion.maximumExternalSpeed",
                self.external_motion.maximum_external_speed,
            ),
            (
                "externalMotion.dynamicImpulseFactor",
                self.external_motion.dynamic_impulse_factor,
            ),
            (
                "externalMotion.maximumDynamicImpulse",
                self.external_motion.maximum_dynamic_impulse,
            ),
            (
                "solver.maximumDisplacementPerStep",
                self.solver.maximum_displacement_per_step,
            ),
        ] {
            rules.nonnegative(field, value);
        }
        rules.range(
            "ground.directionChangeMultiplier",
            self.ground.direction_change_multiplier,
            0.0,
            10.0,
        );
        rules.range("air.lateralControl", self.air.lateral_control, 0.0, 10.0);
        rules.range(
            "surface.maximumSlopeRadians",
            self.surface.maximum_slope_radians,
            0.0,
            std::f32::consts::FRAC_PI_2,
        );
        rules.range(
            "surface.slopeHysteresisRadians",
            self.surface.slope_hysteresis_radians,
            0.0,
            0.25,
        );
        rules.range(
            "surface.ledgeSupportFraction",
            self.surface.ledge_support_fraction,
            0.0,
            1.0,
        );
        // The tether divides by the mass and by one plus it times an inverse
        // mass (`character_tether.rs`): it must be finite and positive.
        rules.refuses_unless(
            "externalMotion.authoredMass",
            self.external_motion.authored_mass.is_finite()
                && self.external_motion.authored_mass > 0.0,
        );
        // The move's collision cast is what refuses a velocity the step made
        // not finite; with no cast it would stay in the returned motion.
        rules.refuses_unless(
            "solver",
            self.solver.maximum_cast_iterations != 0 && self.solver.maximum_queries_per_step != 0,
        );
        rules.documents(
            "solver",
            self.solver.maximum_slide_planes >= 3
                && self.solver.maximum_recovery_passes != 0
                && self.solver.maximum_contacts != 0
                && self.solver.maximum_step_attempts != 0,
        );
        rules
    }
}

/// The configuration's rules walked in order: the first it breaks, and the
/// first it breaks that a step cannot go on past.
#[derive(Default)]
struct ConfigRules {
    first: Option<CharacterConfigError>,
    refused: Option<CharacterConfigError>,
}

impl ConfigRules {
    fn documents(&mut self, field: &'static str, holds: bool) {
        if !holds && self.first.is_none() {
            self.first = Some(CharacterConfigError::new(field));
        }
    }

    fn refuses_unless(&mut self, field: &'static str, holds: bool) {
        self.documents(field, holds);
        if !holds && self.refused.is_none() {
            self.refused = Some(CharacterConfigError::new(field));
        }
    }

    /// Every value must be finite: one that is not stays in the motion the
    /// step returns, or refuses every step at its collision query.
    fn finite(&mut self, field: &'static str, value: f32, holds: bool) {
        self.refuses_unless(field, value.is_finite());
        self.documents(field, holds);
    }

    fn positive(&mut self, field: &'static str, value: f32) {
        self.finite(field, value, value > 0.0);
    }

    fn nonnegative(&mut self, field: &'static str, value: f32) {
        self.finite(field, value, value >= 0.0);
    }

    fn range(&mut self, field: &'static str, value: f32, min: f32, max: f32) {
        self.finite(field, value, (min..=max).contains(&value));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterConfigError {
    pub field: &'static str,
}

impl CharacterConfigError {
    const fn new(field: &'static str) -> Self {
        Self { field }
    }
}

impl std::fmt::Display for CharacterConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "invalid character controller config field {}",
            self.field
        )
    }
}

impl std::error::Error for CharacterConfigError {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterControllerCommand {
    pub movement: crate::CharacterMovementRequest,
    pub tether: Option<CharacterTetherRequest>,
    pub planar_intent: Vec2,
    pub heading_yaw_radians: f32,
    pub jump_pressed: bool,
    pub jump_held: bool,
    pub crouch_requested: bool,
    pub external_velocity: Vec3,
    pub external_impulse: Vec3,
    /// The interval this command covers, from 1 ms to 1 s, so any fixed step
    /// the runtime admits. A step longer than 1/15 s is solved as equal
    /// sub-steps; the receipt reports the whole command. A step must be
    /// finite, above zero and at most 1 s; a shorter one than 1 ms is solved
    /// as given.
    pub step_seconds: f32,
    pub sequence: u64,
}

impl CharacterControllerCommand {
    pub const fn idle(step_seconds: f32, sequence: u64) -> Self {
        Self {
            movement: crate::CharacterMovementRequest {
                mode: crate::CharacterMovementMode::Walking,
                vertical_intent: 0.0,
                speed: 0.0,
                acceleration: 0.0,
                drag: 0.0,
                minimum: Vec3::ZERO,
                maximum: Vec3::ZERO,
                gravity_scale: 0.0,
                buoyancy: 0.0,
                climb_reach: 0.0,
            },
            tether: None,
            planar_intent: Vec2::ZERO,
            heading_yaw_radians: 0.0,
            jump_pressed: false,
            jump_held: false,
            crouch_requested: false,
            external_velocity: Vec3::ZERO,
            external_impulse: Vec3::ZERO,
            step_seconds,
            sequence,
        }
    }

    /// Validates this complete command against every rule the command and
    /// configuration document, and the admission envelope: the product's own
    /// validation (`ValidateCharacterControllerCommand`). A step refuses
    /// less and goes on past the rest. This performs no scene lookup and
    /// mutates no controller state.
    pub fn validate_against(
        self,
        config: &CharacterControllerConfig,
    ) -> Result<(), CharacterControllerError> {
        config
            .validate()
            .map_err(CharacterControllerError::InvalidConfig)?;
        let (_, perceived) = admit_command(self)?;
        if perceived.command.is_some() {
            return Err(CharacterControllerError::InvalidCommand);
        }
        if perceived.tether.is_some() {
            return Err(CharacterControllerError::InvalidTether);
        }
        if (self.external_velocity + self.external_impulse).length()
            > config.solver.maximum_displacement_per_step / solver_steps(self.step_seconds).1
        {
            return Err(CharacterControllerError::InvalidCommand);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterContactKind {
    Ground,
    SteepSlope,
    Wall,
    Ceiling,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterContactFact {
    pub source: CharacterCollisionSource,
    pub point: Vec3,
    pub normal: Vec3,
    pub time_of_impact: f32,
    pub kind: CharacterContactKind,
    pub start_solid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterGroundFact {
    pub source: CharacterCollisionSource,
    pub point: Vec3,
    pub normal: Vec3,
    pub snapped_distance: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterFloorProbeFact {
    pub rejected_hit: Option<CharacterContactFact>,
    pub accepted_support: Option<CharacterGroundFact>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterStanceFact {
    pub requested: CharacterStance,
    pub accepted: CharacterStance,
    pub blocked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterStepFact {
    pub attempted: bool,
    pub accepted: bool,
    pub rise: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterPlatformFact {
    pub entity: EntityId,
    pub carried_displacement: Vec3,
    pub point_velocity: Vec3,
    pub departed: bool,
}

/// One retained collision-resident mesh admitted as a moving character
/// support for a single controller call. The mesh shape and pose remain owned
/// by the Spatial collision projection; this value supplies only the product
/// entity identity and current motion needed for typed support/carry facts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterMeshInstance {
    pub instance: StaticMeshInstanceId,
    pub entity: EntityId,
    pub linear_velocity: WorldVec,
    pub angular_velocity: WorldVec,
}

/// Call-local collision authorities supplied to a character step.
///
/// The slices are borrowed for the duration of prepare/commit. Keeping the
/// box overrides and admitted retained meshes together makes it explicit that
/// they are one collision input, while the controller can still remove a
/// duplicate box authority for an admitted mesh entity.
#[derive(Debug, Clone, Copy)]
pub struct CharacterStepColliders<'a> {
    pub obstacles: &'a [CharacterObstacle],
    pub mesh_instances: &'a [CharacterMeshInstance],
}

impl<'a> CharacterStepColliders<'a> {
    pub const fn new(
        obstacles: &'a [CharacterObstacle],
        mesh_instances: &'a [CharacterMeshInstance],
    ) -> Self {
        Self {
            obstacles,
            mesh_instances,
        }
    }

    pub const fn empty() -> Self {
        Self {
            obstacles: &[],
            mesh_instances: &[],
        }
    }

    /// The obstacle boxes a step of `controlled` collides with: these and
    /// the world's, without the controlled entity's own and without any
    /// entity a mesh instance represents.
    pub fn effective_obstacles(
        &self,
        entities: &dyn CharacterStepWorld,
        controlled: EntityId,
    ) -> Vec<CharacterObstacle> {
        character_obstacles_with_mesh_instances(
            entities,
            controlled,
            self.obstacles,
            self.mesh_instances,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicImpulseProposal {
    pub entity: EntityId,
    pub point: Vec3,
    pub impulse: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterBlockKind {
    Wall,
    Ceiling,
    SteepSlope,
    StartSolid,
    SolverBudget,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CharacterControllerReceipt {
    pub movement: crate::CharacterMovementFact,
    pub tether: CharacterTetherFact,
    pub generation: u64,
    pub revision_before: u64,
    pub revision_after: u64,
    pub entity: EntityId,
    pub command_sequence: u64,
    pub transform_before: EntityTransform,
    pub transform_after: EntityTransform,
    pub motion_before: CharacterMotionComponent,
    pub motion_after: CharacterMotionComponent,
    pub wish_velocity: Vec3,
    pub displacement: Vec3,
    pub ground: Option<CharacterGroundFact>,
    pub floor_probe: Option<CharacterFloorProbeFact>,
    pub contacts: Vec<CharacterContactFact>,
    pub blocks: Vec<CharacterBlockKind>,
    pub stance: CharacterStanceFact,
    pub step: Option<CharacterStepFact>,
    pub platform: Option<CharacterPlatformFact>,
    pub dynamic_impulses: Vec<DynamicImpulseProposal>,
    pub cast_count: u16,
    /// Internal collision fan-out facts for host diagnostics. They are not
    /// copied into the generated product receipt/ABI.
    pub collision_query_stats: CharacterCollisionQueryStats,
    pub recovery_passes: u8,
    pub recovery_distance: f32,
    /// What the step perceived about its trusted request and went on past.
    /// Not copied into the generated product receipt/ABI; the C# bridge warns
    /// of it.
    pub perceived: CharacterRequestPerception,
}

/// The first documented rule each part of a step's request broke, where the
/// step went on past it with the value as given (or clamped as named on the
/// rule). Nothing here was refused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CharacterRequestPerception {
    /// The configuration field, as [`CharacterConfigError::field`].
    pub config: Option<&'static str>,
    /// The command or its movement request.
    pub command: Option<&'static str>,
    /// The tether request.
    pub tether: Option<&'static str>,
    /// A mesh instance whose velocity is not finite; the support it gives
    /// moves at the rigid body's velocity or none.
    pub mesh_motion: Option<StaticMeshInstanceId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacterControllerReadout {
    pub generation: u64,
    pub entity: EntityId,
    pub command_sequence: u64,
    pub grounded: bool,
    pub contact_count: usize,
    pub collision_world_hash: u64,
}

#[derive(Debug)]
pub enum CharacterControllerError {
    InvalidTether,
    TetherOutOfReach,
    InvalidConfig(CharacterConfigError),
    InvalidCommand,
    DisplacementEnvelopeExceeded { requested: f32, maximum: f32 },
    UnknownEntity { entity: EntityId },
    InactiveEntity { entity: EntityId },
    MissingTransform { entity: EntityId },
    MissingMotion { entity: EntityId },
    ParentedEntity { entity: EntityId },
    NonUnitScale { entity: EntityId },
    InvalidMeshInstance { instance: StaticMeshInstanceId },
    DuplicateMeshInstance { instance: StaticMeshInstanceId },
    DuplicateMeshEntity { entity: EntityId },
    InvalidMeshMotion { instance: StaticMeshInstanceId },
    Collision(CharacterCollisionQueryError),
    Publication(CharacterMotionPublicationError),
    StaleEnvironment,
    UnresolvedPenetration { depth: f32 },
    PlatformCrush { depth: f32, tolerance: f32 },
    OutputOutOfRange,
    GenerationExhausted,
}

impl CharacterControllerError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidTether => "invalid-character-tether",
            Self::TetherOutOfReach => "character-tether-out-of-reach",
            Self::InvalidConfig(_) => "invalid-character-controller-config",
            Self::InvalidCommand => "invalid-character-controller-command",
            Self::DisplacementEnvelopeExceeded { .. } => {
                "character-controller-displacement-envelope-exceeded"
            }
            Self::UnknownEntity { .. } => "unknown-character-controller-entity",
            Self::InactiveEntity { .. } => "inactive-character-controller-entity",
            Self::MissingTransform { .. } => "missing-character-controller-transform",
            Self::MissingMotion { .. } => "missing-character-motion-component",
            Self::ParentedEntity { .. } => "parented-character-controller-entity",
            Self::NonUnitScale { .. } => "scaled-character-controller-entity",
            Self::InvalidMeshInstance { .. } => "invalid-character-controller-mesh-instance",
            Self::DuplicateMeshInstance { .. } => "duplicate-character-controller-mesh-instance",
            Self::DuplicateMeshEntity { .. } => "duplicate-character-controller-mesh-entity",
            Self::InvalidMeshMotion { .. } => "invalid-character-controller-mesh-motion",
            Self::Collision(_) => "character-controller-collision-query-failed",
            Self::Publication(error) => error.code(),
            Self::StaleEnvironment => "stale-character-controller-environment",
            Self::UnresolvedPenetration { .. } => "unresolved-character-controller-penetration",
            Self::PlatformCrush { .. } => "character-controller-platform-crush",
            Self::OutputOutOfRange => "character-controller-output-out-of-range",
            Self::GenerationExhausted => "character-controller-generation-exhausted",
        }
    }
}

impl std::fmt::Display for CharacterControllerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {self:?}", self.code())
    }
}

impl std::error::Error for CharacterControllerError {}

impl From<CharacterCollisionQueryError> for CharacterControllerError {
    fn from(value: CharacterCollisionQueryError) -> Self {
        Self::Collision(value)
    }
}
impl From<CharacterMotionPublicationError> for CharacterControllerError {
    fn from(value: CharacterMotionPublicationError) -> Self {
        Self::Publication(value)
    }
}

/// What a prepared step read of the world besides its own character. The
/// caller holds the world between `prepare` and `commit` and may change it;
/// the controlled character's revisions do not see another entity move or a
/// collision edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PreparedEnvironment {
    collision_world_hash: u64,
    obstacle_hash: u64,
}

impl PreparedEnvironment {
    fn read(entities: &EntityState, scene: &VoxelCollisionScene, entity: EntityId) -> Self {
        Self {
            collision_world_hash: collision_world_hash(scene, &[]),
            obstacle_hash: hash_obstacles(&character_obstacles(entities, entity)),
        }
    }
}

#[derive(Clone)]
pub struct PreparedCharacterControllerStep {
    step: EntityCharacterStep,
    environment: PreparedEnvironment,
}

/// A step solved for a character an [`EntityState`] holds, with the revisions
/// its publication expects.
#[derive(Clone)]
struct EntityCharacterStep {
    transform_revision: ComponentRevision,
    motion_revision: ComponentRevision,
    solution: CharacterStepSolution,
}

#[derive(Clone)]
struct CharacterStepSolution {
    movement: crate::CharacterMovementFact,
    tether: CharacterTetherFact,
    entity: EntityId,
    transform_before: TransformComponent,
    transform_after: TransformComponent,
    motion_before: CharacterMotionComponent,
    motion_after: CharacterMotionComponent,
    wish_velocity: Vec3,
    contacts: Vec<CharacterContactFact>,
    blocks: Vec<CharacterBlockKind>,
    ground: Option<CharacterGroundFact>,
    floor_probe: Option<CharacterFloorProbeFact>,
    stance: CharacterStanceFact,
    step: Option<CharacterStepFact>,
    platform: Option<CharacterPlatformFact>,
    dynamic_impulses: Vec<DynamicImpulseProposal>,
    cast_count: u16,
    collision_query_stats: CharacterCollisionQueryStats,
    recovery_passes: u8,
    recovery_distance: f32,
    perceived: CharacterRequestPerception,
}

impl CharacterStepSolution {
    /// Folds the next sub-step of the same command into this solution. The
    /// state is the later sub-step's; events, work and pushes accumulate.
    fn then(self, next: Self, config: &CharacterControllerConfig) -> Self {
        let mut contacts = self.contacts;
        contacts.extend(next.contacts);
        contacts.truncate(usize::from(config.solver.maximum_contacts));
        let mut blocks = self.blocks;
        blocks.extend(next.blocks);
        let mut dynamic_impulses = self.dynamic_impulses;
        dynamic_impulses.extend(next.dynamic_impulses);
        let stats = |a: CharacterCollisionQueryStats, b: CharacterCollisionQueryStats| {
            CharacterCollisionQueryStats {
                voxel_candidates: a.voxel_candidates.saturating_add(b.voxel_candidates),
                voxel_narrow_phase_queries: a
                    .voxel_narrow_phase_queries
                    .saturating_add(b.voxel_narrow_phase_queries),
                static_mesh_candidates: a
                    .static_mesh_candidates
                    .saturating_add(b.static_mesh_candidates),
                static_mesh_narrow_phase_queries: a
                    .static_mesh_narrow_phase_queries
                    .saturating_add(b.static_mesh_narrow_phase_queries),
                active_obstacle_candidates: a
                    .active_obstacle_candidates
                    .saturating_add(b.active_obstacle_candidates),
                active_obstacle_narrow_phase_queries: a
                    .active_obstacle_narrow_phase_queries
                    .saturating_add(b.active_obstacle_narrow_phase_queries),
            }
        };
        Self {
            movement: next.movement,
            tether: CharacterTetherFact {
                released: self.tether.released || next.tether.released,
                invalidated: self.tether.invalidated || next.tether.invalidated,
                caught: self.tether.caught || next.tether.caught,
                saturated: self.tether.saturated || next.tether.saturated,
                unresolved: self.tether.unresolved || next.tether.unresolved,
                correction: self.tether.correction + next.tether.correction,
                reaction_impulse: self.tether.reaction_impulse + next.tether.reaction_impulse,
                ..next.tether
            },
            entity: self.entity,
            transform_before: self.transform_before,
            transform_after: next.transform_after,
            motion_before: self.motion_before,
            motion_after: next.motion_after,
            wish_velocity: next.wish_velocity,
            contacts,
            blocks,
            ground: next.ground,
            floor_probe: next.floor_probe,
            stance: next.stance,
            // An accepted climb stays reported when a later sub-step's
            // attempt is refused.
            step: match (self.step, next.step) {
                (Some(earlier), Some(later)) if earlier.accepted && !later.accepted => {
                    Some(earlier)
                }
                (earlier, later) => later.or(earlier),
            },
            platform: match (self.platform, next.platform) {
                (Some(earlier), Some(later)) if earlier.entity == later.entity => {
                    Some(CharacterPlatformFact {
                        carried_displacement: earlier.carried_displacement
                            + later.carried_displacement,
                        departed: earlier.departed || later.departed,
                        ..later
                    })
                }
                (earlier, later) => later.or(earlier),
            },
            dynamic_impulses,
            cast_count: self.cast_count.saturating_add(next.cast_count),
            collision_query_stats: stats(self.collision_query_stats, next.collision_query_stats),
            recovery_passes: self.recovery_passes.saturating_add(next.recovery_passes),
            recovery_distance: self.recovery_distance + next.recovery_distance,
            perceived: self.perceived,
        }
    }
}

/// The controlled character's own transform and motion for one step. A host
/// that owns these values between steps submits them directly instead of
/// staging them in an [`EntityState`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterStepSubject {
    pub entity: EntityId,
    pub transform: TransformComponent,
    pub motion: CharacterMotionComponent,
}

/// Read-only facts one character step consults about entities other than the
/// controlled character. [`EntityState`] answers from retained components; an
/// embedding host answers from the typed facts it already holds for the call.
pub trait CharacterStepWorld {
    /// Active box colliders other than `controlled`, with their current motion.
    fn obstacles(&self, controlled: EntityId) -> Vec<CharacterObstacle>;
    fn world_transform(&self, entity: EntityId) -> Option<EntityTransform>;
    /// Linear velocity when `entity` is a simulated rigid body.
    fn rigid_body_linear_velocity(&self, entity: EntityId) -> Option<Vec3>;
}

impl CharacterStepWorld for EntityState {
    fn obstacles(&self, controlled: EntityId) -> Vec<CharacterObstacle> {
        character_obstacles(self, controlled)
    }

    fn world_transform(&self, entity: EntityId) -> Option<EntityTransform> {
        EntityState::world_transform(self, entity)
    }

    fn rigid_body_linear_velocity(&self, entity: EntityId) -> Option<Vec3> {
        self.rigid_body(entity).map(|body| body.free_velocities().0)
    }
}

#[derive(Debug, Default)]
pub struct CharacterControllerService {
    generation: u64,
    last_readout: Option<CharacterControllerReadout>,
    /// The configuration this service last admitted, with the field it
    /// perceived outside its documented range. A step admits its
    /// configuration only when it differs from this one, so an unchanged
    /// configuration is checked once rather than on every command.
    admitted_config: Option<(CharacterControllerConfig, Option<&'static str>)>,
}

/// Why a directed support-to-support surface edge is or is not traversable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterEdgeOutcome {
    Traversable,
    /// The two supports share an X/Z position.
    NoHorizontalMove,
    RiseOverStep,
    DropOverMaximum,
    StartOverlap,
    EndOverlap,
    /// A level or downward move is blocked at the start height, and neither
    /// the step manoeuvre nor a walk over ground within the maximum slope
    /// clears it.
    HorizontalSweepBlocked,
    /// The fall onto the lower support is blocked.
    DescentBlocked,
    /// The rise-forward-drop step manoeuvre found no landing on the target.
    StepManeuverFailed,
}

/// Admit one directed, support-to-support surface edge using the same capsule
/// casts and step solver as ordinary character movement, with a downward edge
/// falling at most `step_height` (the configured maximum step height).
pub fn character_edge_is_traversable(
    scene: &VoxelCollisionScene,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
) -> Result<bool, CharacterControllerError> {
    let maximum_drop = f64::from(config.surface.maximum_step_height);
    Ok(
        character_edge_outcome(scene, config, start_support, end_support, maximum_drop)?
            == CharacterEdgeOutcome::Traversable,
    )
}

/// Evaluate one directed, support-to-support surface edge using the same
/// capsule casts and step solver as ordinary character movement. An upward
/// edge rises at most the configured maximum step height; a downward edge
/// falls at most `maximum_drop`.
///
/// This is intentionally a geometry query rather than a controller update: it
/// owns no entity state, does not advance timers, and does not publish motion.
/// Collision-derived navigation uses it when deciding whether two already
/// supported columns may be connected. Callers remain responsible for proving
/// both endpoint supports are standable before asking for the edge.
pub fn character_edge_outcome(
    scene: &VoxelCollisionScene,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
) -> Result<CharacterEdgeOutcome, CharacterControllerError> {
    edge_outcome(
        scene,
        config,
        start_support,
        end_support,
        maximum_drop,
        true,
    )
}

/// [`character_edge_outcome`] between two supports where the caller already
/// knows the standing capsule overlaps nothing (collision-derived navigation
/// admits only such supports): the same edge without testing either end.
pub fn character_edge_outcome_between_clear_supports(
    scene: &VoxelCollisionScene,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
) -> Result<CharacterEdgeOutcome, CharacterControllerError> {
    edge_outcome(
        scene,
        config,
        start_support,
        end_support,
        maximum_drop,
        false,
    )
}

/// The standing capsule's centre over `support`.
fn standing_center(config: &CharacterControllerConfig, height: f32, support: WorldPos) -> WorldPos {
    let center_offset =
        f64::from((height * 0.5).max(config.shape.radius) + config.shape.contact_skin);
    WorldPos::new(support.x, support.y + center_offset, support.z)
}

fn edge_outcome(
    scene: &VoxelCollisionScene,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
    test_ends: bool,
) -> Result<CharacterEdgeOutcome, CharacterControllerError> {
    let height = stance_height(config, CharacterStance::Standing);
    let capsule = |center| capsule_at(center, height, config.shape.radius);
    let start = standing_center(config, height, start_support);
    let end = standing_center(config, height, end_support);
    let nudge = f64::from(config.recovery.normal_nudge);
    let rise = end_support.y - start_support.y;
    let over_step = rise > f64::from(config.surface.maximum_step_height) + nudge;
    // A rise no steeper than the maximum slope may be a slope, which the
    // controller walks rather than steps.
    let run = (end_support.x - start_support.x).hypot(end_support.z - start_support.z);
    let slope_grade = rise.abs() <= run * f64::from(config.surface.maximum_slope_radians).tan();
    if over_step && !slope_grade {
        return Ok(CharacterEdgeOutcome::RiseOverStep);
    }
    let over_drop = -rise > maximum_drop + nudge;
    if over_drop && !slope_grade {
        return Ok(CharacterEdgeOutcome::DropOverMaximum);
    }

    let mut stats = CharacterCollisionQueryStats::default();
    if test_ends {
        if overlap_world(&scene.projection, &[], capsule(start), &mut stats)?.is_some() {
            return Ok(CharacterEdgeOutcome::StartOverlap);
        }
        if overlap_world(&scene.projection, &[], capsule(end), &mut stats)?.is_some() {
            return Ok(CharacterEdgeOutcome::EndOverlap);
        }
    }

    let translation = WorldVec::new(end.x - start.x, end.y - start.y, end.z - start.z);
    if translation.x.abs() <= f64::EPSILON && translation.z.abs() <= f64::EPSILON {
        return Ok(CharacterEdgeOutcome::NoHorizontalMove);
    }
    // Farther down than a drop, only a walkable slope gets there.
    if over_drop {
        return Ok(
            if walk_slope(&scene.projection, &capsule, start, end, config, &mut stats)? {
                CharacterEdgeOutcome::Traversable
            } else {
                CharacterEdgeOutcome::DropOverMaximum
            },
        );
    }
    let tolerance = f64::from(
        config
            .shape
            .contact_skin
            .max(config.recovery.normal_nudge)
            .max(0.001),
    );
    // An upward edge must always run the step maneuver. A diagonal sweep could
    // otherwise cut through a riser in a way that the controller's
    // rise-forward-drop solver would reject. A rise within the capsule's skin
    // is level floor (mesh floors differ by float noise between columns), and
    // the step solver refuses it as no higher tread.
    let level_or_down = end_support.y <= start_support.y + tolerance;
    if level_or_down
        && cast_world(
            &scene.projection,
            &[],
            capsule(start),
            WorldVec::new(translation.x, 0.0, translation.z),
            0.0,
            &mut stats,
        )?
        .is_none()
    {
        let descent = WorldVec::new(0.0, translation.y, 0.0);
        if descent.y >= 0.0 {
            return Ok(CharacterEdgeOutcome::Traversable);
        }
        // Lowered along its own axis by no more than its cylinder, the capsule
        // sweeps only where it stood above (clear: the forward sweep ended
        // there) and where it lands (clear: tested above or by the caller).
        if -descent.y <= 2.0 * capsule(end).half_height {
            return Ok(CharacterEdgeOutcome::Traversable);
        }
        let horizontal_end = WorldPos::new(end.x, start.y, end.z);
        let landed = cast_world(
            &scene.projection,
            &[],
            capsule(horizontal_end),
            descent,
            0.0,
            &mut stats,
        )?
        .is_none_or(|hit| hit.time_of_impact >= 1.0 - nudge);
        return Ok(if landed {
            CharacterEdgeOutcome::Traversable
        } else {
            CharacterEdgeOutcome::DescentBlocked
        });
    }

    // A direct capsule sweep correctly rejects a wall, but an ordinary
    // character is allowed to convert that contact into the bounded
    // rise-forward-drop maneuver below. Reuse that exact solver path so a
    // navigation edge cannot claim a step that normal controls cannot take.
    let horizontal = Vec3::new(translation.x as f32, 0.0, translation.z as f32);
    let (landing, _) = try_step(
        &scene.projection,
        &[],
        start,
        &capsule,
        horizontal,
        config,
        &mut stats,
    )?;
    let landed = landing.is_some_and(|landing| {
        (landing.center.x - end.x).abs() <= tolerance
            && (landing.center.y - end.y).abs() <= tolerance
            && (landing.center.z - end.z).abs() <= tolerance
    });
    if landed && !over_step {
        return Ok(CharacterEdgeOutcome::Traversable);
    }
    // A bump on a rough floor blocks the straight sweep of a level move as a
    // riser would, yet the controller walks over it as it walks a slope.
    if slope_grade && walk_slope(&scene.projection, &capsule, start, end, config, &mut stats)? {
        return Ok(CharacterEdgeOutcome::Traversable);
    }
    Ok(if over_step {
        CharacterEdgeOutcome::RiseOverStep
    } else if level_or_down {
        CharacterEdgeOutcome::HorizontalSweepBlocked
    } else {
        CharacterEdgeOutcome::StepManeuverFailed
    })
}

/// What a jump from one support to another meets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterJumpOutcome {
    Traversable,
    /// The landing is higher than the jump's peak, less the contact skin and
    /// recovery nudge.
    RiseOverJump,
    /// The landing is farther down than the maximum drop.
    DropOverMaximum,
    /// The landing is farther than the arc carries at the maximum air speed.
    GapTooWide,
    StartOverlap,
    EndOverlap,
    /// The capsule cannot rise straight up to the jump's peak.
    HeadroomBlocked,
    /// The capsule meets collision along the arc, or comes down on the start
    /// or another floor before the landing however soon it moves across.
    ArcBlocked,
}

/// Evaluate one directed jump from `start_support` to `end_support` with the
/// character's own jump: it leaves the ground standing still at
/// `vertical.jump_speed`, no faster than `vertical.terminal_rise_speed`,
/// slows under `vertical.gravity` to a peak `speed² / (2 gravity)` above the
/// start, and falls back no faster than `vertical.terminal_fall_speed`. It
/// lands as it falls to the end support, or, falling no faster than
/// `surface.floor_snap_speed_limit`, to `surface.floor_snap_distance` above
/// it, where the controller snaps it down. Across, it holds toward the landing
/// as late as still lands it on the end support, so it rises clear of a ledge
/// before moving over it. If that would land it back on the start or on
/// another floor on the way, it holds toward the landing as late as avoids
/// that instead, overshooting the end support's centre but landing on it.
/// The controller's air control then gains
/// `air.acceleration × air.lateral_control × wish` metres per second each
/// second up to the wish speed `ground.forward_speed` capped by
/// `air.wish_speed_cap`, and no faster than `air.maximum_speed`. `air.drag`
/// is not modelled. The capsule must rise clear to the peak above the start
/// and sweep clear along that path.
///
/// Moving across no later than that, the controller, which moves each step
/// at the velocity it ends with, goes at least as high and as far as this
/// continuous arc.
///
/// A geometry query like [`character_edge_outcome`]: it owns no entity state
/// and does not advance time. Callers prove both supports are standable.
pub fn character_jump_outcome(
    scene: &VoxelCollisionScene,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
) -> Result<CharacterJumpOutcome, CharacterControllerError> {
    character_jump_plan(scene, config, start_support, end_support, maximum_drop)
        .map(|plan| plan.outcome)
}

/// A jump [`character_jump_outcome`] evaluates, and when its character
/// starts holding toward the landing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterJumpPlan {
    pub outcome: CharacterJumpOutcome,
    /// Seconds after the launch; meaningful when the jump is traversable.
    pub departure: f64,
}

impl CharacterJumpPlan {
    fn refused(outcome: CharacterJumpOutcome) -> Self {
        Self {
            outcome,
            departure: 0.0,
        }
    }
}

/// [`character_jump_outcome`] with the departure a mover follows.
pub fn character_jump_plan(
    scene: &VoxelCollisionScene,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
) -> Result<CharacterJumpPlan, CharacterControllerError> {
    let gravity = f64::from(config.vertical.gravity);
    // The controller caps vertical speed from the step after the launch on.
    let launch = f64::from(
        config
            .vertical
            .jump_speed
            .min(config.vertical.terminal_rise_speed),
    );
    let fall = f64::from(config.vertical.terminal_fall_speed);
    if gravity <= 0.0 || launch <= 0.0 || fall <= 0.0 {
        return Ok(CharacterJumpPlan::refused(
            CharacterJumpOutcome::RiseOverJump,
        ));
    }
    let peak = launch * launch / (2.0 * gravity);
    // Height above the start `t` seconds after the launch: a parabola until
    // the fall reaches its terminal speed, then a straight fall.
    let terminal_time = (launch + fall) / gravity;
    let terminal_height = launch * terminal_time - 0.5 * gravity * terminal_time * terminal_time;
    let height_at = |t: f64| {
        if t <= terminal_time {
            launch * t - 0.5 * gravity * t * t
        } else {
            terminal_height - fall * (t - terminal_time)
        }
    };
    let nudge = f64::from(config.recovery.normal_nudge);
    let margin = f64::from(config.shape.contact_skin) + nudge;
    let rise = end_support.y - start_support.y;
    if rise > peak - margin {
        return Ok(CharacterJumpPlan::refused(
            CharacterJumpOutcome::RiseOverJump,
        ));
    }
    if -rise > maximum_drop + nudge {
        return Ok(CharacterJumpPlan::refused(
            CharacterJumpOutcome::DropOverMaximum,
        ));
    }
    // When the fall passes back down through `height` above the start.
    let falls_to = |height: f64| {
        if height >= terminal_height {
            (launch + (launch * launch - 2.0 * gravity * height).max(0.0).sqrt()) / gravity
        } else {
            terminal_time + (terminal_height - height) / fall
        }
    };
    // It lands as the fall passes back through `rise`, or, falling no faster
    // than the floor snap's speed limit, as soon as the floor is within its
    // distance below, where the controller snaps down onto it.
    let snapped =
        falls_to((rise + f64::from(config.surface.floor_snap_distance.max(0.0))).min(peak));
    let airtime = if (gravity * snapped - launch).min(fall)
        <= f64::from(config.surface.floor_snap_speed_limit)
    {
        snapped
    } else {
        falls_to(rise)
    };
    let across = (end_support.x - start_support.x).hypot(end_support.z - start_support.z);
    let wish = f64::from(config.ground.forward_speed.min(config.air.wish_speed_cap));
    let top = wish.min(f64::from(config.air.maximum_speed));
    let rate = f64::from(config.air.acceleration * config.air.lateral_control) * wish;
    // Distance covered `u` seconds after it starts moving across from rest:
    // gaining speed at `rate` until it reaches `top`, then at `top`.
    let ramp = if rate > 0.0 {
        top / rate
    } else {
        f64::INFINITY
    };
    let covered = |u: f64| {
        if u <= ramp {
            0.5 * rate * u * u
        } else {
            top * (u - 0.5 * ramp)
        }
    };
    if across > 0.0 && (top <= 0.0 || rate <= 0.0 || across > covered(airtime)) {
        return Ok(CharacterJumpPlan::refused(CharacterJumpOutcome::GapTooWide));
    }
    // When it starts moving across, to arrive as it lands.
    let late = if across <= 0.0 {
        airtime
    } else if across <= 0.5 * top * ramp {
        (airtime - (2.0 * across / rate).sqrt()).max(0.0)
    } else {
        (airtime - across / top - 0.5 * ramp).max(0.0)
    };

    let height = stance_height(config, CharacterStance::Standing);
    let capsule = |center| capsule_at(center, height, config.shape.radius);
    let center_offset =
        f64::from((height * 0.5).max(config.shape.radius) + config.shape.contact_skin);
    let start = WorldPos::new(
        start_support.x,
        start_support.y + center_offset,
        start_support.z,
    );
    let end = WorldPos::new(end_support.x, end_support.y + center_offset, end_support.z);
    let mut stats = CharacterCollisionQueryStats::default();
    if overlap_world(&scene.projection, &[], capsule(start), &mut stats)?.is_some() {
        return Ok(CharacterJumpPlan::refused(
            CharacterJumpOutcome::StartOverlap,
        ));
    }
    if overlap_world(&scene.projection, &[], capsule(end), &mut stats)?.is_some() {
        return Ok(CharacterJumpPlan::refused(CharacterJumpOutcome::EndOverlap));
    }
    if cast_world(
        &scene.projection,
        &[],
        capsule(start),
        WorldVec::new(0.0, peak, 0.0),
        0.0,
        &mut stats,
    )?
    .is_some()
    {
        return Ok(CharacterJumpPlan::refused(
            CharacterJumpOutcome::HeadroomBlocked,
        ));
    }
    let snap_distance = f64::from(config.surface.floor_snap_distance.max(0.0));
    let snap_speed = f64::from(config.surface.floor_snap_speed_limit);
    let skin = f64::from(config.shape.contact_skin);
    let (toward_x, toward_z) = if across > 0.0 {
        ((end.x - start.x) / across, (end.z - start.z) / across)
    } else {
        (0.0, 0.0)
    };
    // The arc in short straight sweeps, about one every twentieth of a second.
    const SWEEP_SECONDS: f64 = 0.05;
    let segments = (airtime / SWEEP_SECONDS).ceil().clamp(4.0, 64.0) as u32;
    // Fly the arc holding toward the landing from `departure`.
    let mut fly = |departure: f64| -> Result<Flight, CharacterControllerError> {
        let on_time = departure >= late;
        let carried = |t: f64| {
            let carried = covered((t - departure).max(0.0));
            if on_time {
                carried.min(across)
            } else {
                carried
            }
        };
        let at = |t: f64| {
            let carried = carried(t);
            WorldPos::new(
                start.x + toward_x * carried,
                start.y + height_at(t),
                start.z + toward_z * carried,
            )
        };
        let landing = if on_time {
            end
        } else {
            WorldPos::new(at(airtime).x, end.y, at(airtime).z)
        };
        // A floor it comes down on is the end support when it is at the end's
        // height and the character is past halfway; any other floor stops the
        // jump short.
        let lands_on = |floor: f64, t: f64| {
            if (floor - end_support.y).abs() <= snap_distance && 2.0 * carried(t) >= across {
                Flight::Lands
            } else {
                Flight::LandsShort
            }
        };
        let mut from = start;
        for step in 1..=segments {
            let t = airtime * f64::from(step) / f64::from(segments);
            let to = if step == segments { landing } else { at(t) };
            let sweep = WorldVec::new(to.x - from.x, to.y - from.y, to.z - from.z);
            if let Some(hit) = cast_world(
                &scene.projection,
                &[],
                capsule(from),
                sweep,
                0.0,
                &mut stats,
            )? {
                return Ok(
                    if sweep.y < 0.0 && standable(vec3_from_world(hit.normal)?, config) {
                        lands_on(hit.point.y, t)
                    } else {
                        Flight::Blocked
                    },
                );
            }
            // Falling slowly enough, the controller snaps down onto a floor
            // within its reach below the path.
            let falling = gravity * airtime * f64::from(step - 1) / f64::from(segments) - launch;
            if sweep.y < 0.0
                && falling >= 0.0
                && falling.min(fall) <= snap_speed
                && snap_distance > 0.0
            {
                let below = WorldPos::new(from.x, from.y - snap_distance, from.z);
                if let Some(hit) = cast_world(
                    &scene.projection,
                    &[],
                    capsule(below),
                    sweep,
                    skin,
                    &mut stats,
                )? {
                    if standable(vec3_from_world(hit.normal)?, config) {
                        return Ok(lands_on(hit.point.y, t));
                    }
                }
            }
            from = to;
        }
        if on_time {
            return Ok(Flight::Lands);
        }
        // Leaving sooner than on time carries it past the end support's
        // centre; wherever that is, it must come down on ground at the end's
        // height.
        Ok(
            match cast_world(
                &scene.projection,
                &[],
                capsule(landing),
                WorldVec::new(0.0, -snap_distance, 0.0),
                skin,
                &mut stats,
            )? {
                Some(hit) if standable(vec3_from_world(hit.normal)?, config) => {
                    lands_on(hit.point.y, airtime)
                }
                _ => Flight::Blocked,
            },
        )
    };
    let landed = |departure| CharacterJumpPlan {
        outcome: CharacterJumpOutcome::Traversable,
        departure,
    };
    match fly(late)? {
        Flight::Lands => return Ok(landed(late)),
        Flight::Blocked => {
            return Ok(CharacterJumpPlan::refused(CharacterJumpOutcome::ArcBlocked));
        }
        Flight::LandsShort => {}
    }
    // Holding toward the landing sooner carries it off the start before it
    // comes back down; find about the latest departure that does.
    const SEARCH_STEPS: u32 = 8;
    let mut sooner = 0.0;
    let mut flight = fly(sooner)?;
    if flight == Flight::LandsShort {
        return Ok(CharacterJumpPlan::refused(CharacterJumpOutcome::ArcBlocked));
    }
    let mut short = late;
    for _ in 0..SEARCH_STEPS {
        let middle = 0.5 * (sooner + short);
        match fly(middle)? {
            Flight::LandsShort => short = middle,
            other => {
                sooner = middle;
                flight = other;
            }
        }
    }
    Ok(if flight == Flight::Lands {
        landed(sooner)
    } else {
        CharacterJumpPlan::refused(CharacterJumpOutcome::ArcBlocked)
    })
}

/// How one planned jump arc ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flight {
    Lands,
    /// It comes down on the start or another floor before the end support.
    LandsShort,
    Blocked,
}

/// Walk a capsule from `start` to `end` (centres) over ground the way the
/// controller slides along a walkable slope: in segments up to the capsule's
/// width long, each sweeping forward while rising what a slope at the maximum
/// rises over it, then landing on standable ground no farther down than such
/// a slope falls. A riser higher than that blocks the sweep,
/// and a cliff or gap leaves nothing to land on.
fn walk_slope(
    projection: &svc_collision::CollisionProjection,
    capsule: &impl Fn(WorldPos) -> CharacterCapsule,
    start: WorldPos,
    end: WorldPos,
    config: &CharacterControllerConfig,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<bool, CharacterControllerError> {
    const MAXIMUM_SEGMENTS: f64 = 64.0;
    let skin = f64::from(config.shape.contact_skin);
    let grade = f64::from(config.surface.maximum_slope_radians).tan();
    let run = (end.x - start.x).hypot(end.z - start.z);
    // Each rising sweep follows the steepest walkable grade, so a riser
    // steeper than that blocks it at any segment length; a segment as long
    // as the capsule is wide still lands on every tread it could stand on.
    let segment = 2.0 * f64::from(config.shape.radius);
    let segments = (run / segment).ceil().clamp(1.0, MAXIMUM_SEGMENTS);
    let advance = WorldVec::new(
        (end.x - start.x) / segments,
        0.0,
        (end.z - start.z) / segments,
    );
    // What a slope at the maximum rises or falls over a segment, plus the
    // capsule's skin measured vertically on such a slope.
    let allowance =
        run / segments * grade + skin / f64::from(config.surface.maximum_slope_radians).cos();
    let up = WorldVec::new(0.0, allowance, 0.0);
    let down = WorldVec::new(0.0, -2.0 * allowance, 0.0);
    let mut center = start;
    // Each segment rises and moves forward in one sweep, as along a slope at
    // the maximum grade, then lands.
    let rise_ahead = WorldVec::new(advance.x, up.y, advance.z);
    for _ in 0..segments as u32 {
        if cast_world(projection, &[], capsule(center), rise_ahead, 0.0, stats)?.is_some() {
            return Ok(false);
        }
        let ahead = add_world(center, rise_ahead);
        let Some(ground) = cast_world(projection, &[], capsule(ahead), down, 0.0, stats)? else {
            return Ok(false);
        };
        if ground.start_solid || !standable(vec3_from_world(ground.normal)?, config) {
            return Ok(false);
        }
        center = WorldPos::new(
            ahead.x,
            ahead.y + down.y * ground.time_of_impact + skin,
            ahead.z,
        );
    }
    Ok((center.y - end.y).abs() <= allowance)
}

impl CharacterControllerService {
    pub fn readout(&self) -> Option<CharacterControllerReadout> {
        self.last_readout
    }

    pub fn step(
        &mut self,
        entities: &mut EntityState,
        scene: &VoxelCollisionScene,
        entity: EntityId,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        self.step_with_obstacles_and_mesh_instances(
            entities,
            scene,
            entity,
            config,
            command,
            CharacterStepColliders::empty(),
        )
    }

    /// Solves one character step against the call-local active EntityState plus
    /// typed obstacle motion supplied by an embedding host. The Engine does not
    /// retain these obstacle facts; callers must submit their current values on
    /// every step that needs them.
    pub fn step_with_obstacles(
        &mut self,
        entities: &mut EntityState,
        scene: &VoxelCollisionScene,
        entity: EntityId,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
        obstacle_overrides: &[CharacterObstacle],
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        self.step_with_obstacles_and_mesh_instances(
            entities,
            scene,
            entity,
            config,
            command,
            CharacterStepColliders::new(obstacle_overrides, &[]),
        )
    }

    /// Solve one character step against call-local box obstacles and admitted
    /// collision-resident mesh instances. A mesh instance supplies the exact
    /// retained collision shape; callers must not also submit a duplicate box
    /// obstacle for the same entity.
    pub fn step_with_obstacles_and_mesh_instances(
        &mut self,
        entities: &mut EntityState,
        scene: &VoxelCollisionScene,
        entity: EntityId,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
        colliders: CharacterStepColliders<'_>,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        // The exclusive borrow spans solving and publishing, so the
        // environment the step solved against cannot change in between.
        let step = self.solve_entity(entities, scene, entity, config, command, colliders)?;
        self.publish(entities, step)
    }

    /// Solve one step for a character whose transform and motion the caller
    /// owns, reading other entities through `world`. Nothing is retained or
    /// published; the receipt carries the accepted transform and motion. Its
    /// entity revisions are zero because no entity store is involved.
    ///
    /// The caller resolves each mesh instance from the scene, poses its entity
    /// in `world` with unit scale, and names the controlled character
    /// nowhere among the colliders.
    pub fn step_subject(
        &mut self,
        world: &dyn CharacterStepWorld,
        scene: &VoxelCollisionScene,
        subject: CharacterStepSubject,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
        colliders: CharacterStepColliders<'_>,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        let config_perceived = self.admit_config(config)?;
        let mut solution = self.solve(world, scene, subject, config, command, colliders)?;
        solution.perceived.config = config_perceived;
        solution.perceived.mesh_motion = mesh_motion_perceived(colliders.mesh_instances);
        self.finish(solution, 0, 0)
    }

    /// Solve one step without publishing it. [`Self::commit`] publishes it if
    /// neither the character nor the world it read has changed since.
    pub fn prepare(
        &mut self,
        entities: &EntityState,
        scene: &VoxelCollisionScene,
        entity: EntityId,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
    ) -> Result<PreparedCharacterControllerStep, CharacterControllerError> {
        let step = self.solve_entity(
            entities,
            scene,
            entity,
            config,
            command,
            CharacterStepColliders::empty(),
        )?;
        Ok(PreparedCharacterControllerStep {
            step,
            environment: PreparedEnvironment::read(entities, scene, entity),
        })
    }

    fn solve_entity(
        &mut self,
        entities: &EntityState,
        scene: &VoxelCollisionScene,
        entity: EntityId,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
        colliders: CharacterStepColliders<'_>,
    ) -> Result<EntityCharacterStep, CharacterControllerError> {
        let config_perceived = self.admit_config(config)?;
        let core = entities
            .core(entity)
            .ok_or(CharacterControllerError::UnknownEntity { entity })?;
        if core.lifecycle != EntityLifecycle::Active {
            return Err(CharacterControllerError::InactiveEntity { entity });
        }
        if entities.transform_parent(entity).is_some() {
            return Err(CharacterControllerError::ParentedEntity { entity });
        }
        let transform = *entities
            .transform(entity)
            .ok_or(CharacterControllerError::MissingTransform { entity })?;
        let motion = *entities
            .character_motion(entity)
            .ok_or(CharacterControllerError::MissingMotion { entity })?;
        let transform_revision = entities
            .component_revision::<TransformComponent>(entity)
            .expect("built-in transform registration");
        let motion_revision = entities
            .component_revision::<CharacterMotionComponent>(entity)
            .expect("built-in character-motion registration");
        validate_mesh_instances(entities, scene, entity, colliders.mesh_instances)?;
        let subject = CharacterStepSubject {
            entity,
            transform,
            motion,
        };
        let mut solution = self.solve(entities, scene, subject, config, command, colliders)?;
        solution.perceived.config = config_perceived;
        solution.perceived.mesh_motion = mesh_motion_perceived(colliders.mesh_instances);
        Ok(EntityCharacterStep {
            transform_revision,
            motion_revision,
            solution,
        })
    }

    /// Admit `config` unless it is the configuration this service already
    /// admitted, and return the field it perceived outside its range.
    fn admit_config(
        &mut self,
        config: &CharacterControllerConfig,
    ) -> Result<Option<&'static str>, CharacterControllerError> {
        match &self.admitted_config {
            Some((admitted, perceived)) if admitted == config => Ok(*perceived),
            _ => {
                let perceived = config
                    .admit()
                    .map_err(CharacterControllerError::InvalidConfig)?
                    .map(|error| error.field);
                self.admitted_config = Some((config.clone(), perceived));
                Ok(perceived)
            }
        }
    }

    /// Solves one command, as sub-steps when it is longer than the solver
    /// integrates at once. The caller has admitted `config` and the mesh
    /// instances. Every sub-step reads the same world, so its obstacles and
    /// collision identity are derived once here.
    fn solve(
        &self,
        entities: &dyn CharacterStepWorld,
        scene: &VoxelCollisionScene,
        subject: CharacterStepSubject,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
        colliders: CharacterStepColliders<'_>,
    ) -> Result<CharacterStepSolution, CharacterControllerError> {
        let (command, perceived) = admit_command(command)?;
        if subject.transform.scale != Vec3::ONE {
            return Err(CharacterControllerError::NonUnitScale {
                entity: subject.entity,
            });
        }
        let environment = StepEnvironment {
            obstacles: &colliders.effective_obstacles(entities, subject.entity),
            mesh_instances: colliders.mesh_instances,
            world_hash: collision_world_hash(scene, colliders.mesh_instances),
        };
        let (count, seconds) = solver_steps(command.step_seconds);
        let first = CharacterControllerCommand {
            step_seconds: seconds,
            ..command
        };
        let mut solution = self.solve_step(
            entities,
            scene,
            subject,
            config,
            first,
            Some(command.step_seconds),
            &environment,
        )?;
        // A jump press and an impulse happen once per command, so only the
        // first sub-step takes them.
        let rest = CharacterControllerCommand {
            jump_pressed: false,
            external_impulse: Vec3::ZERO,
            ..first
        };
        let mut rest = rest;
        let mut last_tether = solution.tether;
        for _ in 1..count {
            // A moving anchor keeps moving through the sub-steps: each starts
            // where the last left it, at the velocity the tether's reaction
            // has given it.
            if let Some(request) = rest.tether.as_mut().filter(|_| last_tether.attached) {
                request.anchor_point = last_tether.anchor_point;
                request.anchor_velocity = request.anchor_velocity
                    + request.anchor_response[0] * last_tether.reaction_impulse.x
                    + request.anchor_response[1] * last_tether.reaction_impulse.y
                    + request.anchor_response[2] * last_tether.reaction_impulse.z;
            }
            let subject = CharacterStepSubject {
                entity: subject.entity,
                transform: solution.transform_after,
                motion: solution.motion_after,
            };
            let next =
                self.solve_step(entities, scene, subject, config, rest, None, &environment)?;
            last_tether = next.tether;
            solution = solution.then(next, config);
        }
        solution.perceived = perceived;
        Ok(solution)
    }

    /// Solves one sub-step. `carry_seconds` is the whole command's length on
    /// its first sub-step, which carries the character with a moving support
    /// over that interval; later sub-steps see a support that has not moved.
    #[allow(clippy::too_many_arguments)]
    fn solve_step(
        &self,
        entities: &dyn CharacterStepWorld,
        scene: &VoxelCollisionScene,
        subject: CharacterStepSubject,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
        carry_seconds: Option<f32>,
        environment: &StepEnvironment<'_>,
    ) -> Result<CharacterStepSolution, CharacterControllerError> {
        let obstacles = environment.obstacles;
        let mesh_instances = environment.mesh_instances;
        let world_hash = environment.world_hash;
        let entity = subject.entity;
        let transform_before = subject.transform;
        let motion_before = subject.motion;
        let dt = command.step_seconds;
        let mut motion = motion_before;
        if motion.collision_world_hash != 0 && motion.collision_world_hash != world_hash {
            clear_support(&mut motion);
        }
        motion.collision_world_hash = world_hash;
        motion.last_command_sequence = command.sequence;
        motion.jump_buffer_remaining = countdown(motion.jump_buffer_remaining, dt);
        motion.coyote_remaining = countdown(motion.coyote_remaining, dt);
        motion.landing_lockout_remaining = countdown(motion.landing_lockout_remaining, dt);
        if command.jump_pressed {
            motion.jump_buffer_remaining = config.jump.buffer_seconds;
        }

        let requested_stance = if command.crouch_requested {
            CharacterStance::Crouched
        } else {
            CharacterStance::Standing
        };
        let mut center = vec3_f64(transform_before.translation);
        let mut platform = match carry_seconds {
            Some(seconds) => {
                apply_platform_carry(entities, &mut motion, &mut center, seconds, config)?
            }
            None => None,
        };
        let mut query_stats = CharacterCollisionQueryStats::default();
        let mut stance_blocked = false;
        let old_height = stance_height(config, motion.stance);
        if requested_stance != motion.stance {
            let new_height = stance_height(config, requested_stance);
            let candidate_center = WorldPos::new(
                center.x,
                center.y + f64::from((new_height - old_height) * 0.5),
                center.z,
            );
            let candidate = capsule_at(candidate_center, new_height, config.shape.radius);
            if requested_stance == CharacterStance::Standing
                && overlap_world(&scene.projection, obstacles, candidate, &mut query_stats)?
                    .is_some()
            {
                stance_blocked = true;
            } else {
                center = candidate_center;
                motion.stance = requested_stance;
            }
        }

        let mut cast_count = 0u16;
        let mut recovery_passes = 0u8;
        let mut recovery_distance = 0.0f32;
        let height = stance_height(config, motion.stance);
        let capsule = |center| capsule_at(center, height, config.shape.radius);
        let mut blocks = Vec::new();
        for _ in 0..config.solver.maximum_recovery_passes {
            let Some(overlap) = overlap_world(
                &scene.projection,
                obstacles,
                capsule(center),
                &mut query_stats,
            )?
            else {
                break;
            };
            recovery_passes += 1;
            blocks.push(CharacterBlockKind::StartSolid);
            let requested_correction =
                finite_f32(overlap.penetration_depth)? + config.recovery.normal_nudge;
            let remaining_distance = config.recovery.maximum_distance - recovery_distance;
            let correction = requested_correction
                .min(config.recovery.maximum_speed * dt)
                .min(remaining_distance);
            if correction <= 0.0 {
                break;
            }
            center = add_world(center, scale_world(overlap.normal, f64::from(correction)));
            recovery_distance += correction;
        }
        if let Some(overlap) = overlap_world(
            &scene.projection,
            obstacles,
            capsule(center),
            &mut query_stats,
        )? {
            let depth = finite_f32(overlap.penetration_depth)?;
            if depth > config.recovery.unresolved_tolerance {
                if platform.is_some() && depth > config.platform.crush_tolerance {
                    return Err(CharacterControllerError::PlatformCrush {
                        depth,
                        tolerance: config.platform.crush_tolerance,
                    });
                }
                return Err(CharacterControllerError::UnresolvedPenetration { depth });
            }
        }

        let local_anchor = command
            .tether
            .map_or(motion.tether_local_anchor, |request| request.local_anchor);
        let offset = transform_before
            .transform()
            .transform_direction(local_anchor);
        let mut tether = CharacterTetherSolve::prepare(
            &mut motion,
            command.tether,
            vec3_from_pos(center)?,
            offset,
            dt,
            config.external_motion.authored_mass,
            config.external_motion.maximum_dynamic_impulse,
        )?;
        if tether.fact.attached && !motion.grounded {
            // Existing external motion is the inertial lane. Planar control is
            // an acceleration contribution while attached, not a replacement
            // or planar speed clamp on swing momentum.
            motion.external_velocity = motion.external_velocity + motion.controlled_velocity;
            motion.controlled_velocity = Vec3::ZERO;
        }
        let input = normalized_intent(command.planar_intent);
        let wish_velocity = wish_velocity(input, command.heading_yaw_radians, &config.ground);
        let mut controlled = motion.controlled_velocity;
        let movement = command.movement.observe(vec3_from_pos(center)?, height);
        let free_mode = movement.mode != crate::CharacterMovementMode::Walking;
        if free_mode {
            clear_support(&mut motion);
            motion.grounded = false;
            motion.jump_buffer_remaining = 0.0;
            motion.coyote_remaining = 0.0;
            let direction = self::wish_velocity(
                input,
                command.heading_yaw_radians,
                &crate::CharacterGroundConfig {
                    forward_speed: 1.0,
                    backward_speed: 1.0,
                    strafe_speed: 1.0,
                    ..config.ground
                },
            );
            controlled = command.movement.velocity(
                movement,
                vec3_from_pos(center)?,
                controlled,
                direction,
                config.vertical.gravity,
                dt,
            );
        } else {
            if motion.grounded {
                controlled = ground_velocity(controlled, wish_velocity, config, dt);
                motion.coyote_remaining = config.jump.coyote_seconds;
            } else {
                controlled = air_velocity(controlled, wish_velocity, config, dt);
            }
            let jump_available = motion.grounded || motion.coyote_remaining > 0.0;
            let jump_requested = motion.jump_buffer_remaining > 0.0
                || (config.jump.held_input_retriggers && command.jump_held);
            if jump_available && jump_requested && motion.landing_lockout_remaining <= 0.0 {
                if config.platform.inherit_departure_velocity && motion.support_entity.is_some() {
                    motion.external_velocity = motion.external_velocity
                        + motion.support_point_velocity * config.platform.departure_velocity_factor;
                    if let Some(fact) = &mut platform {
                        fact.departed = true;
                    }
                }
                controlled.y = config.vertical.jump_speed;
                motion.jump_buffer_remaining = 0.0;
                motion.coyote_remaining = 0.0;
                motion.grounded = false;
                clear_support(&mut motion);
            } else if !motion.grounded || controlled.y > 0.0 {
                // Written as max then min, not `clamp`: a fall speed whose
                // negation is above the rise speed limits to the rise speed
                // rather than panicking.
                controlled.y = (controlled.y - config.vertical.gravity * dt)
                    .max(-config.vertical.terminal_fall_speed)
                    .min(config.vertical.terminal_rise_speed);
            } else {
                controlled.y = -config.vertical.grounded_downward_bias;
            }
        }
        motion.external_velocity = motion.external_velocity
            + command.external_impulse * config.external_motion.impulse_scale;
        if command.external_velocity != Vec3::ZERO {
            motion.external_velocity = command.external_velocity;
        }
        let external_speed = motion.external_velocity.length();
        if external_speed > 0.0 {
            let next_speed = (external_speed
                - config.external_motion.external_decay_per_second * dt)
                .max(0.0)
                .min(config.external_motion.maximum_external_speed);
            motion.external_velocity = motion.external_velocity * (next_speed / external_speed);
        }
        let total_velocity = tether.constrain_velocity(
            vec3_from_pos(center)?,
            controlled + motion.external_velocity,
        );
        let mut requested = total_velocity * dt;
        if motion.grounded && requested.y < 0.0 {
            requested.y = 0.0;
        }
        let requested_distance = requested.length();
        if requested_distance > config.solver.maximum_displacement_per_step {
            return Err(CharacterControllerError::DisplacementEnvelopeExceeded {
                requested: requested_distance,
                maximum: config.solver.maximum_displacement_per_step,
            });
        }
        let solve = move_and_slide(MoveSolveInput {
            projection: &scene.projection,
            obstacles,
            center,
            capsule: &capsule,
            requested,
            velocity: total_velocity,
            may_step: motion.grounded,
            config,
            query_stats: &mut query_stats,
        })?;
        cast_count = cast_count.saturating_add(solve.casts);
        center = solve.center;
        blocks.extend(solve.blocks);
        controlled = solve.velocity - motion.external_velocity;
        let contacts = solve.contacts;
        let step = solve.step;

        if let Some(contact) = contacts
            .iter()
            .find(|contact| !free_mode && contact.kind == CharacterContactKind::SteepSlope)
        {
            let down = Vec3::new(0.0, -1.0, 0.0);
            let tangent = down - contact.normal * down.dot(contact.normal);
            let length = tangent.length();
            if length > 1.0e-5 {
                let downhill = tangent * (1.0 / length);
                controlled = clamp_length(
                    controlled + downhill * config.surface.steep_slide_acceleration * dt,
                    config.surface.steep_slide_speed,
                );
            }
        }

        let mut ground = contacts
            .iter()
            .rev()
            .find(|contact| contact.kind == CharacterContactKind::Ground)
            .map(|contact| CharacterGroundFact {
                source: contact.source,
                point: contact.point,
                normal: contact.normal,
                snapped_distance: 0.0,
            });
        let mut floor_probe = None;
        // Tethered airborne momentum lives in external_velocity. Snapping from
        // only the controlled gravity contribution would pull an ascending
        // character back onto the floor, then turn each rope correction into
        // another launch impulse.
        let floor_probe_vertical_speed = if tether.fact.attached {
            controlled.y + motion.external_velocity.y
        } else {
            controlled.y
        };
        if !free_mode
            && floor_probe_vertical_speed <= 0.0
            && floor_probe_vertical_speed.abs() <= config.surface.floor_snap_speed_limit
            && ground.is_none()
            && config.surface.floor_snap_distance > 0.0
            && cast_count < config.solver.maximum_queries_per_step
        {
            cast_count = cast_count.saturating_add(1);
            let broad_hit = cast_world(
                &scene.projection,
                obstacles,
                capsule(center),
                WorldVec::new(0.0, -f64::from(config.surface.floor_snap_distance), 0.0),
                f64::from(config.shape.contact_skin),
                &mut query_stats,
            )?;
            let mut rejected_hit = None;
            let mut accepted_support = None;
            if let Some(hit) = broad_hit {
                let normal = vec3_from_world(hit.normal)?;
                if standable(normal, config) {
                    let snap = config.surface.floor_snap_distance * finite_f32(hit.time_of_impact)?;
                    let snapped_center =
                        add_world(center, WorldVec::new(0.0, -f64::from(snap), 0.0));
                    if tether.admits_floor_snap(vec3_from_pos(snapped_center)?) {
                        center = snapped_center;
                        controlled.y = if tether.fact.attached {
                            -motion.external_velocity.y
                        } else {
                            0.0
                        };
                        accepted_support = Some(CharacterGroundFact {
                            source: hit.source,
                            point: vec3_from_pos(hit.point)?,
                            normal,
                            snapped_distance: snap,
                        });
                    }
                } else {
                    rejected_hit = Some(contact_fact(
                        hit,
                        normal,
                        contact_kind(normal, config.surface.maximum_slope_radians.cos()),
                    )?);
                    if cast_count < config.solver.maximum_queries_per_step {
                        cast_count = cast_count.saturating_add(1);
                        if let Some(support) = cast_world(
                            &scene.projection,
                            obstacles,
                            bounded_support_probe(capsule(center), config),
                            WorldVec::new(0.0, -f64::from(config.surface.floor_snap_distance), 0.0),
                            // The support rests a contact skin above the
                            // floor, as the broad probe leaves it.
                            f64::from(config.shape.contact_skin),
                            &mut query_stats,
                        )? {
                            let support_normal = vec3_from_world(support.normal)?;
                            if standable(support_normal, config) {
                                let snap = config.surface.floor_snap_distance
                                    * finite_f32(support.time_of_impact)?;
                                let snapped_center =
                                    add_world(center, WorldVec::new(0.0, -f64::from(snap), 0.0));
                                if tether.admits_floor_snap(vec3_from_pos(snapped_center)?) {
                                    center = snapped_center;
                                    controlled.y = if tether.fact.attached {
                                        -motion.external_velocity.y
                                    } else {
                                        0.0
                                    };
                                    accepted_support = Some(CharacterGroundFact {
                                        source: support.source,
                                        point: vec3_from_pos(support.point)?,
                                        normal: support_normal,
                                        snapped_distance: snap,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            ground = accepted_support;
            floor_probe = Some(CharacterFloorProbeFact {
                rejected_hit,
                accepted_support,
            });
        }
        let correction = tether.requested_correction(
            vec3_from_pos(center)?,
            (config.solver.maximum_displacement_per_step - requested_distance).max(0.0),
        );
        if correction.length_squared() > 1.0e-10
            && cast_count < config.solver.maximum_queries_per_step
        {
            cast_count += 1;
            let fraction = cast_world(
                &scene.projection,
                obstacles,
                capsule(center),
                vec3_world(correction),
                f64::from(config.shape.contact_skin),
                &mut query_stats,
            )?
            .map(|hit| finite_f32(hit.time_of_impact))
            .transpose()?
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
            let accepted = correction * fraction;
            center = add_world(center, vec3_world(accepted));
            controlled = tether.accept_correction(accepted, controlled + motion.external_velocity)
                - motion.external_velocity;
            if accepted.y > config.recovery.normal_nudge {
                ground = None;
            }
        }
        if free_mode {
            ground = None;
        }
        motion.grounded = ground.is_some();
        if motion.grounded {
            // Ground-plane clipping can turn horizontal travel into an upward
            // tangent. It follows the surface this tick; it is not a launch
            // velocity to retain after input stops.
            controlled.y = controlled.y.min(0.0);
            motion.coyote_remaining = config.jump.coyote_seconds;
            if !motion_before.grounded {
                motion.landing_lockout_remaining = config.jump.landing_lockout_seconds;
            }
        }
        update_platform_support(
            entities,
            obstacles,
            mesh_instances,
            &mut motion,
            &ground,
            &mut platform,
            config,
        )?;
        let accepted_velocity = tether.finish(
            vec3_from_pos(center)?,
            controlled + motion.external_velocity,
            &mut motion,
        );
        if tether.fact.attached && !motion.grounded {
            motion.external_velocity = accepted_velocity;
            controlled = Vec3::ZERO;
        } else if tether.fact.attached {
            // Landing hands accepted momentum back to ordinary ground control,
            // so friction/braking continue to apply while the rope is slack.
            controlled = accepted_velocity;
            motion.external_velocity = Vec3::ZERO;
        } else {
            controlled = accepted_velocity - motion.external_velocity;
        }
        let dynamic_impulses = dynamic_impulse_proposals(
            entities,
            &contacts,
            controlled + motion.external_velocity,
            config,
        );
        motion.controlled_velocity = controlled;
        if center.y as f32 > motion.peak_y {
            motion.peak_y = center.y as f32;
        }
        if motion.grounded {
            motion.fall_origin_y = center.y as f32;
            motion.peak_y = center.y as f32;
        }
        let translation = vec3_from_pos(center)?;
        let transform_after = TransformComponent {
            translation,
            ..transform_before
        };
        Ok(CharacterStepSolution {
            movement: command.movement.observe(translation, height),
            tether: tether.fact,
            entity,
            transform_before,
            transform_after,
            motion_before,
            motion_after: motion,
            wish_velocity,
            contacts,
            blocks,
            ground,
            floor_probe,
            stance: CharacterStanceFact {
                requested: requested_stance,
                accepted: motion.stance,
                blocked: stance_blocked,
            },
            step,
            platform,
            dynamic_impulses,
            cast_count,
            collision_query_stats: query_stats,
            recovery_passes,
            recovery_distance,
            perceived: CharacterRequestPerception::default(),
        })
    }

    /// Publish a prepared step. It is refused when, since `prepare`, the
    /// character's transform or motion changed or it gained a transform
    /// parent, or the world the step read changed: another entity's collider,
    /// the voxel projection or the static-mesh collision.
    pub fn commit(
        &mut self,
        entities: &mut EntityState,
        scene: &VoxelCollisionScene,
        prepared: PreparedCharacterControllerStep,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        let entity = prepared.step.solution.entity;
        if PreparedEnvironment::read(entities, scene, entity) != prepared.environment {
            return Err(CharacterControllerError::StaleEnvironment);
        }
        self.publish(entities, prepared.step)
    }

    fn publish(
        &mut self,
        entities: &mut EntityState,
        step: EntityCharacterStep,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        let publication = replace_character_motion_state(
            entities,
            CharacterMotionStateReplacement {
                entity: step.solution.entity,
                expected_transform_revision: step.transform_revision,
                expected_motion_revision: step.motion_revision,
                transform: step.solution.transform_after,
                motion: step.solution.motion_after,
            },
        )?;
        self.finish(
            step.solution,
            publication.revision_before,
            publication.revision_after,
        )
    }

    fn finish(
        &mut self,
        prepared: CharacterStepSolution,
        revision_before: u64,
        revision_after: u64,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(CharacterControllerError::GenerationExhausted)?;
        let displacement =
            prepared.transform_after.translation - prepared.transform_before.translation;
        self.last_readout = Some(CharacterControllerReadout {
            generation: self.generation,
            entity: prepared.entity,
            command_sequence: prepared.motion_after.last_command_sequence,
            grounded: prepared.motion_after.grounded,
            contact_count: prepared.contacts.len(),
            collision_world_hash: prepared.motion_after.collision_world_hash,
        });
        Ok(CharacterControllerReceipt {
            movement: prepared.movement,
            tether: prepared.tether,
            generation: self.generation,
            revision_before,
            revision_after,
            entity: prepared.entity,
            command_sequence: prepared.motion_after.last_command_sequence,
            transform_before: prepared.transform_before.transform(),
            transform_after: prepared.transform_after.transform(),
            motion_before: prepared.motion_before,
            motion_after: prepared.motion_after,
            wish_velocity: prepared.wish_velocity,
            displacement,
            ground: prepared.ground,
            floor_probe: prepared.floor_probe,
            contacts: prepared.contacts,
            blocks: prepared.blocks,
            stance: prepared.stance,
            step: prepared.step,
            platform: prepared.platform,
            dynamic_impulses: prepared.dynamic_impulses,
            cast_count: prepared.cast_count,
            collision_query_stats: prepared.collision_query_stats,
            recovery_passes: prepared.recovery_passes,
            recovery_distance: prepared.recovery_distance,
            perceived: prepared.perceived,
        })
    }
}

/// The world one command's sub-steps all read.
struct StepEnvironment<'a> {
    obstacles: &'a [CharacterObstacle],
    mesh_instances: &'a [CharacterMeshInstance],
    world_hash: u64,
}

struct MoveSolveInput<'a, F> {
    projection: &'a svc_collision::CollisionProjection,
    obstacles: &'a [CharacterObstacle],
    center: WorldPos,
    capsule: &'a F,
    requested: Vec3,
    velocity: Vec3,
    may_step: bool,
    config: &'a CharacterControllerConfig,
    query_stats: &'a mut CharacterCollisionQueryStats,
}

struct MoveSolveOutput {
    center: WorldPos,
    velocity: Vec3,
    contacts: Vec<CharacterContactFact>,
    blocks: Vec<CharacterBlockKind>,
    step: Option<CharacterStepFact>,
    casts: u16,
}

fn move_and_slide<F>(
    input: MoveSolveInput<'_, F>,
) -> Result<MoveSolveOutput, CharacterControllerError>
where
    F: Fn(WorldPos) -> CharacterCapsule,
{
    let MoveSolveInput {
        projection,
        obstacles,
        mut center,
        capsule,
        requested,
        mut velocity,
        may_step,
        config,
        query_stats,
    } = input;
    let mut remaining = requested;
    let mut contacts: Vec<CharacterContactFact> = Vec::new();
    let mut blocks = Vec::new();
    let mut casts = 0u16;
    let mut planes = Vec::new();
    let mut step_attempted = false;
    let mut query_offset = Vec3::ZERO;
    let requested_start = requested;
    let start_center = center;
    let slope_limit = config.surface.maximum_slope_radians
        + if may_step {
            config.surface.slope_hysteresis_radians
        } else {
            0.0
        };
    let slope_cos = slope_limit.min(std::f32::consts::FRAC_PI_2).cos();
    let cast_budget = u16::from(config.solver.maximum_cast_iterations)
        .min(config.solver.maximum_queries_per_step);
    for _ in 0..cast_budget {
        if remaining.length_squared() <= 1.0e-10 || casts >= config.solver.maximum_queries_per_step
        {
            break;
        }
        casts = casts.saturating_add(1);
        let Some(hit) = cast_world(
            projection,
            obstacles,
            capsule(add_world(center, vec3_world(query_offset))),
            vec3_world(remaining),
            f64::from(config.shape.contact_skin),
            query_stats,
        )?
        else {
            center = add_world(center, vec3_world(remaining));
            remaining = Vec3::ZERO;
            break;
        };
        let toi = finite_f32(hit.time_of_impact)?.clamp(0.0, 1.0);
        center = add_world(center, vec3_world(remaining * toi));
        let normal = vec3_from_world(hit.normal)?;
        if hit.start_solid && remaining.dot(normal) >= -1.0e-6 {
            // Skin-width floor/wall contacts are intentionally reported as
            // start-solid. A contact that the requested displacement is
            // separating from (or merely tangent to) must not become a slide
            // plane: doing so clips the escape motion and can trap the
            // character at a rejected step. Offset only the bounded query and
            // recast so later obstacles remain visible while authority stays
            // at the original center until movement is accepted.
            query_offset =
                query_offset + normal * (config.shape.contact_skin + config.recovery.normal_nudge);
            continue;
        }
        let kind = contact_kind(normal, slope_cos);
        let solve_normal = if kind == CharacterContactKind::SteepSlope {
            let horizontal = Vec3::new(normal.x, 0.0, normal.z);
            let length = horizontal.length();
            if length > 1.0e-5 {
                horizontal * (1.0 / length)
            } else {
                normal
            }
        } else {
            normal
        };
        if may_step
            && config.solver.maximum_step_attempts > 0
            && casts.saturating_add(5) <= config.solver.maximum_queries_per_step
            && contacts
                .iter()
                .all(|contact| contact.kind == CharacterContactKind::Ground)
            && matches!(
                kind,
                CharacterContactKind::Wall | CharacterContactKind::SteepSlope
            )
        {
            step_attempted = true;
            let (landing, step_casts) = try_step(
                projection,
                obstacles,
                start_center,
                &capsule,
                requested_start,
                config,
                query_stats,
            )?;
            casts = casts.saturating_add(step_casts);
            if let Some(landing) = landing {
                contacts.push(landing.support);
                return Ok(MoveSolveOutput {
                    center: landing.center,
                    velocity: Vec3::new(velocity.x, 0.0, velocity.z),
                    contacts,
                    blocks,
                    step: Some(CharacterStepFact {
                        attempted: true,
                        accepted: true,
                        rise: landing.rise,
                    }),
                    casts,
                });
            }
        }
        if let Some(block) = match kind {
            CharacterContactKind::Ground => None,
            CharacterContactKind::SteepSlope => Some(CharacterBlockKind::SteepSlope),
            CharacterContactKind::Wall => Some(CharacterBlockKind::Wall),
            CharacterContactKind::Ceiling => Some(CharacterBlockKind::Ceiling),
        } {
            blocks.push(block);
        }
        if contacts.len() < usize::from(config.solver.maximum_contacts) {
            contacts.push(contact_fact(hit, normal, kind)?);
        }
        if planes.len() < usize::from(config.solver.maximum_slide_planes)
            && !planes
                .iter()
                .any(|plane: &Vec3| plane.dot(solve_normal) > 0.999)
        {
            planes.push(solve_normal);
        }
        let remainder = remaining * (1.0 - toi);
        remaining = clip_against_planes(remainder, &planes);
        velocity = clip_against_planes(velocity, &planes);
        if hit.start_solid {
            query_offset =
                query_offset + normal * (config.shape.contact_skin + config.recovery.normal_nudge);
        }
    }
    if remaining.length_squared() > 1.0e-8 {
        blocks.push(CharacterBlockKind::SolverBudget);
    }
    Ok(MoveSolveOutput {
        center,
        velocity,
        contacts,
        blocks,
        step: step_attempted.then_some(CharacterStepFact {
            attempted: true,
            accepted: false,
            rise: 0.0,
        }),
        casts,
    })
}

struct StepLanding {
    center: WorldPos,
    rise: f32,
    support: CharacterContactFact,
}

fn try_step(
    projection: &svc_collision::CollisionProjection,
    obstacles: &[CharacterObstacle],
    start: WorldPos,
    capsule: &impl Fn(WorldPos) -> CharacterCapsule,
    requested: Vec3,
    config: &CharacterControllerConfig,
    query_stats: &mut CharacterCollisionQueryStats,
) -> Result<(Option<StepLanding>, u16), CharacterControllerError> {
    let mut casts = 0;
    let mut cast_step = |capsule, translation, skin| {
        casts += 1;
        cast_world(
            projection,
            obstacles,
            capsule,
            translation,
            skin,
            query_stats,
        )
    };
    let rise = config.surface.maximum_step_height;
    if rise <= 0.0 || requested.x * requested.x + requested.z * requested.z <= 1.0e-8 {
        return Ok((None, casts));
    }
    // Lift until the capsule clears a riser of the full step height by its
    // skin, which the forward sweep below keeps clear, or as far as the
    // headroom allows: a lower riser still fits under a ceiling that stops
    // the full lift.
    let skin = config.shape.contact_skin;
    let full_lift = rise + skin;
    // A grounded capsule can be within the query skin of its support. Begin the
    // upward clearance cast just beyond that skin so the separating floor does
    // not mask a real ceiling farther along the probe. Sweep actual geometry:
    // inflating by skin also reports a parallel nearby riser as an obstruction
    // at time zero, masking the clear upward path.
    let departure = (skin + config.recovery.normal_nudge).min(full_lift);
    let upward_start = add_world(start, WorldVec::new(0.0, f64::from(departure), 0.0));
    let upward = f64::from(full_lift - departure);
    let lift = match cast_step(capsule(upward_start), WorldVec::new(0.0, upward, 0.0), 0.0)? {
        Some(ceiling) => {
            f64::from(departure) + (ceiling.time_of_impact * upward - f64::from(skin)).max(0.0)
        }
        None => f64::from(full_lift),
    };
    if lift <= f64::from(departure) {
        return Ok((None, casts));
    }
    let mut lift = lift;
    let mut raised = add_world(start, WorldVec::new(0.0, lift, 0.0));
    let horizontal = Vec3::new(requested.x, 0.0, requested.z);
    let forward_skin = f64::from(config.shape.contact_skin);
    if let Some(blocked) = cast_step(capsule(raised), vec3_world(horizontal), forward_skin)? {
        // A ceiling ahead, such as a lintel over a raised floor, can stop the
        // forward sweep at a lift the riser does not need. A contact on the
        // upper half of the raised capsule is that ceiling: sweep once more
        // with the capsule's top clear of it by twice the skin.
        if blocked.point.y <= raised.y {
            return Ok((None, casts));
        }
        let raised_capsule = capsule(raised);
        let top = raised.y + raised_capsule.half_height + raised_capsule.radius;
        lift -= top - (blocked.point.y - 2.0 * f64::from(skin));
        if lift <= f64::from(departure) {
            return Ok((None, casts));
        }
        raised = add_world(start, WorldVec::new(0.0, lift, 0.0));
        if cast_step(capsule(raised), vec3_world(horizontal), forward_skin)?.is_some() {
            return Ok((None, casts));
        }
    }
    let forward = add_world(raised, vec3_world(horizontal));
    let downward_distance = lift as f32 + config.surface.floor_snap_distance;
    let Some(landing) = cast_step(
        capsule(forward),
        WorldVec::new(0.0, -f64::from(downward_distance), 0.0),
        f64::from(config.shape.contact_skin),
    )?
    else {
        return Ok((None, casts));
    };
    let start_capsule = capsule(start);
    let departure_floor = start.y - start_capsule.half_height - start_capsule.radius;
    // Recontacting the departure floor across a trench is not an up-step.
    // The candidate needs an actually higher tread, not merely skin clearance.
    if landing.point.y <= departure_floor + f64::from(config.shape.contact_skin) {
        return Ok((None, casts));
    }
    // The bounded central footprint must witness the same tread as the full
    // capsule. A different lower floor cannot legitimize a lip contact.
    let support_probe = bounded_support_probe(capsule(forward), config);
    let support = cast_step(
        support_probe,
        WorldVec::new(0.0, -f64::from(downward_distance), 0.0),
        0.0,
    )?;
    let landing_height_tolerance = config.shape.contact_skin
        + config
            .surface
            .minimum_step_width
            .max(config.recovery.normal_nudge);
    let central_supported = match support {
        Some(support) => {
            standable(vec3_from_world(support.normal)?, config)
                && (support.point.y - landing.point.y).abs() <= f64::from(landing_height_tolerance)
        }
        None => false,
    };
    let accepted_support = if central_supported {
        support.expect("central support was checked above")
    } else {
        // Verify a tread patch into the obstacle, not a millimetre-wide rim.
        // The witness has the configured support radius and its center lies
        // that far beyond the first contact in the travel direction.
        let radius = support_probe.radius;
        let length = f64::from(horizontal.length());
        let tread_probe = CharacterCapsule {
            center: WorldPos::new(
                landing.point.x + f64::from(horizontal.x) / length * radius,
                support_probe.center.y,
                landing.point.z + f64::from(horizontal.z) / length * radius,
            ),
            ..support_probe
        };
        let Some(tread) = cast_step(
            tread_probe,
            WorldVec::new(0.0, -f64::from(downward_distance), 0.0),
            0.0,
        )?
        else {
            return Ok((None, casts));
        };
        // A landing on a steep face is the riser's side, not a tread: a
        // reconstructed riser leans, so the sweep down meets it below the
        // edge. Its tread is then the face's top, at or above the contact.
        let landed_on_riser = !standable(vec3_from_world(landing.normal)?, config);
        let tread_matches_landing = if landed_on_riser {
            tread.point.y >= landing.point.y - f64::from(landing_height_tolerance)
        } else {
            (tread.point.y - landing.point.y).abs() <= f64::from(landing_height_tolerance)
        };
        let tread_normal = vec3_from_world(tread.normal)?;
        if !standable(tread_normal, config) || !tread_matches_landing {
            return Ok((None, casts));
        }
        // A tilted tread touches the probe off its centre, by the offset its
        // normal implies, but so does a rim. The tread must also lie under the
        // probe's centre: a thin probe there meets its plane where the plane
        // predicts, where a rim's leaves it to the floor below.
        let nudge = f64::from(config.recovery.normal_nudge);
        if (tread.point.x - tread_probe.center.x).abs() > nudge
            || (tread.point.z - tread_probe.center.z).abs() > nudge
        {
            let centre = CharacterCapsule {
                radius: radius * TREAD_CENTRE_PROBE_FRACTION,
                ..tread_probe
            };
            let Some(under) = cast_step(
                centre,
                WorldVec::new(0.0, -f64::from(downward_distance) - radius, 0.0),
                0.0,
            )?
            else {
                return Ok((None, casts));
            };
            let predicted = tread.point.y
                - (f64::from(tread_normal.x) * (under.point.x - tread.point.x)
                    + f64::from(tread_normal.z) * (under.point.z - tread.point.z))
                    / f64::from(tread_normal.y);
            if (under.point.y - predicted).abs()
                > f64::from(config.shape.contact_skin) + centre.radius
            {
                return Ok((None, casts));
            }
        }
        tread
    };
    let landed = WorldPos::new(
        forward.x,
        accepted_support.point.y
            + start_capsule.half_height
            + start_capsule.radius
            + f64::from(config.shape.contact_skin),
        forward.z,
    );
    let actual_rise = (landed.y - start.y).max(0.0) as f32;
    let support_fact = contact_fact(
        accepted_support,
        vec3_from_world(accepted_support.normal)?,
        CharacterContactKind::Ground,
    )?;
    if actual_rise > rise + config.recovery.normal_nudge {
        return Ok((None, casts));
    }
    Ok((
        Some(StepLanding {
            center: landed,
            rise: actual_rise,
            support: support_fact,
        }),
        casts,
    ))
}

fn contact_fact(
    hit: CharacterCapsuleCastHit,
    normal: Vec3,
    kind: CharacterContactKind,
) -> Result<CharacterContactFact, CharacterControllerError> {
    Ok(CharacterContactFact {
        source: hit.source,
        point: vec3_from_pos(hit.point)?,
        normal,
        time_of_impact: finite_f32(hit.time_of_impact)?,
        kind,
        start_solid: hit.start_solid,
    })
}

fn normalized_intent(input: Vec2) -> Vec2 {
    let length = input.length();
    if !length.is_finite() || length <= 1.0 {
        input
    } else {
        input * (1.0 / length)
    }
}

fn wish_velocity(input: Vec2, yaw: f32, config: &CharacterGroundConfig) -> Vec3 {
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let right = Vec3::new(cos_yaw, 0.0, sin_yaw);
    let forward = Vec3::new(sin_yaw, 0.0, -cos_yaw);
    let forward_speed = if input.y >= 0.0 {
        config.forward_speed
    } else {
        config.backward_speed
    };
    right * (input.x * config.strafe_speed) + forward * (input.y * forward_speed)
}

fn ground_velocity(
    mut current: Vec3,
    wish: Vec3,
    config: &CharacterControllerConfig,
    dt: f32,
) -> Vec3 {
    let planar = Vec3::new(current.x, 0.0, current.z);
    let speed = planar.length();
    if speed > 0.0 {
        let drop = config.ground.friction * speed.max(config.ground.stop_speed) * dt;
        let retained = ((speed - drop).max(0.0) / speed).min(1.0);
        current.x *= retained;
        current.z *= retained;
    }
    let direction_change = if planar.dot(wish) < 0.0 {
        config.ground.direction_change_multiplier
    } else {
        1.0
    };
    let held = Vec3::new(current.x, 0.0, current.z).length();
    let mut next = accelerate(
        current,
        wish,
        config.ground.acceleration * direction_change,
        config.ground.braking,
        dt,
    );
    // Acceleration caps only the speed along the wish, so a wall clipping
    // the inward part away each step would let the speed along it grow past
    // the requested speed. Acceleration never raises planar speed past the
    // requested speed or the speed already held.
    let limit = Vec3::new(wish.x, 0.0, wish.z).length().max(held);
    let speed = Vec3::new(next.x, 0.0, next.z).length();
    if speed > limit {
        let scale = limit / speed;
        next.x *= scale;
        next.z *= scale;
    }
    next
}

fn air_velocity(current: Vec3, wish: Vec3, config: &CharacterControllerConfig, dt: f32) -> Vec3 {
    let wish = clamp_planar(wish, config.air.wish_speed_cap);
    let mut next = accelerate(
        current,
        wish,
        config.air.acceleration * config.air.lateral_control,
        config.air.braking,
        dt,
    );
    let drag = (1.0 - config.air.drag * dt).max(0.0);
    next.x *= drag;
    next.z *= drag;
    let planar = Vec3::new(next.x, 0.0, next.z);
    let speed = planar.length();
    if speed > config.air.maximum_speed && speed > 0.0 {
        let scale = config.air.maximum_speed / speed;
        next.x *= scale;
        next.z *= scale;
    }
    next
}

fn accelerate(mut current: Vec3, wish: Vec3, acceleration: f32, braking: f32, dt: f32) -> Vec3 {
    let speed = wish.length();
    if speed <= 0.0 {
        let planar = Vec3::new(current.x, 0.0, current.z);
        let length = planar.length();
        if length > 0.0 && braking > 0.0 {
            let retained = ((length - braking * dt).max(0.0) / length).min(1.0);
            current.x *= retained;
            current.z *= retained;
        }
        return current;
    }
    let direction = wish * (1.0 / speed);
    let current_along = current.dot(direction);
    // Written as min then max, not `clamp`: a negative acceleration, or a
    // speed so large that `0 * inf` makes the bound NaN, adds nothing
    // rather than panicking.
    let add = (speed - current_along)
        .min(acceleration * speed * dt)
        .max(0.0);
    current + direction * add
}

fn clamp_planar(value: Vec3, maximum: f32) -> Vec3 {
    let length = Vec3::new(value.x, 0.0, value.z).length();
    if length > maximum && length > 0.0 {
        value * (maximum / length)
    } else {
        value
    }
}

fn clamp_length(value: Vec3, maximum: f32) -> Vec3 {
    let length = value.length();
    if length > maximum && length > 0.0 {
        value * (maximum / length)
    } else {
        value
    }
}

fn remove_inward(value: Vec3, normal: Vec3) -> Vec3 {
    let inward = value.dot(normal);
    if inward < 0.0 {
        value - normal * inward
    } else {
        value
    }
}

fn clip_against_planes(mut value: Vec3, planes: &[Vec3]) -> Vec3 {
    for normal in planes {
        value = remove_inward(value, *normal);
    }
    if planes.len() >= 2 {
        let crease = planes[0].cross(planes[1]);
        let length = crease.length();
        if length > 1.0e-5 {
            let direction = crease * (1.0 / length);
            value = direction * value.dot(direction);
        }
    }
    // Three contacts can still leave a shared escape direction (for example,
    // several side faces around a vertical seam). Stop only when the crease
    // motion violates another plane, rather than counting contacts as axes.
    if planes.len() >= 3 && planes.iter().any(|normal| value.dot(*normal) < -1.0e-6) {
        Vec3::ZERO
    } else {
        value
    }
}

fn standable(normal: Vec3, config: &CharacterControllerConfig) -> bool {
    normal.y >= config.surface.maximum_slope_radians.cos()
}

fn contact_kind(normal: Vec3, slope_cos: f32) -> CharacterContactKind {
    if normal.y >= slope_cos {
        CharacterContactKind::Ground
    } else if normal.y <= -0.5 {
        CharacterContactKind::Ceiling
    } else if normal.y > 0.01 {
        CharacterContactKind::SteepSlope
    } else {
        CharacterContactKind::Wall
    }
}

fn bounded_support_probe(
    full_capsule: CharacterCapsule,
    config: &CharacterControllerConfig,
) -> CharacterCapsule {
    let support_radius = f64::from(
        (config.shape.radius * config.surface.ledge_support_fraction.sqrt())
            .max(config.surface.minimum_step_width)
            .min(config.shape.radius),
    );
    CharacterCapsule {
        center: WorldPos::new(
            full_capsule.center.x,
            full_capsule.center.y - full_capsule.half_height - full_capsule.radius + support_radius,
            full_capsule.center.z,
        ),
        half_height: 0.0,
        radius: support_radius,
    }
}

fn capsule_at(center: WorldPos, total_height: f32, radius: f32) -> CharacterCapsule {
    CharacterCapsule {
        center,
        half_height: f64::from((total_height * 0.5 - radius).max(0.0)),
        radius: f64::from(radius),
    }
}

fn stance_height(config: &CharacterControllerConfig, stance: CharacterStance) -> f32 {
    match stance {
        CharacterStance::Standing => config.shape.standing_height,
        CharacterStance::Crouched => config.shape.crouched_height,
    }
}

/// Admits a trusted command: the command a step solves, and what it
/// perceived outside the documented ranges.
///
/// It refuses only what the solver cannot go on past: a step that is not
/// finite, at or below zero or so short that its reciprocal overflows (the
/// solver divides by it) or over 1 s (the sub-step count would be
/// unbounded), and a planar intent, heading, external velocity or impulse
/// that is not finite (it would stay in the motion the step returns or
/// reach the collision cast), plus the movement and tether requests' own
/// refusals. A step under 1 ms is solved as given and an intent axis outside
/// -1..1 is clamped to it. The admission envelope is checked on the
/// displacement each sub-step actually requests.
fn admit_command(
    mut command: CharacterControllerCommand,
) -> Result<(CharacterControllerCommand, CharacterRequestPerception), CharacterControllerError> {
    let mut perceived = CharacterRequestPerception {
        command: command.movement.admit()?,
        ..Default::default()
    };
    if let Some(tether) = command.tether.as_mut() {
        perceived.tether = tether.admit()?;
    }
    // A value that is not finite would stay in the motion the step returns
    // or reach the collision cast.
    if ![
        command.planar_intent.x,
        command.planar_intent.y,
        command.heading_yaw_radians,
        command.step_seconds,
    ]
    .into_iter()
    .chain(command.external_velocity.to_array())
    .chain(command.external_impulse.to_array())
    .all(f32::is_finite)
        || command.step_seconds <= 0.0
        // The tether correction and platform carry divide by the step.
        || !(1.0 / command.step_seconds).is_finite()
        || command.step_seconds > MAXIMUM_STEP_SECONDS
    {
        return Err(CharacterControllerError::InvalidCommand);
    }
    if command.planar_intent.x.abs() > 1.0 || command.planar_intent.y.abs() > 1.0 {
        perceived.command = perceived.command.or(Some("planarIntent"));
        command.planar_intent = Vec2::new(
            command.planar_intent.x.clamp(-1.0, 1.0),
            command.planar_intent.y.clamp(-1.0, 1.0),
        );
    }
    if command.step_seconds < 0.001 {
        perceived.command = perceived.command.or(Some("stepSeconds"));
    }
    Ok((command, perceived))
}

/// How a step is solved: the number of sub-steps and the length of each.
fn solver_steps(step_seconds: f32) -> (u32, f32) {
    let count = (step_seconds / SOLVER_STEP_SECONDS).ceil().max(1.0) as u32;
    (count, step_seconds / count as f32)
}

/// Identity of the collision world a support was acquired in. A support
/// does not carry across a change to it. Admitted moving mesh instances count
/// by identity, not by pose or motion, so moving a platform keeps its riders.
fn collision_world_hash(
    scene: &VoxelCollisionScene,
    mesh_instances: &[CharacterMeshInstance],
) -> u64 {
    let moving_instances = mesh_instances
        .iter()
        .map(|mesh| mesh.instance)
        .collect::<BTreeSet<_>>();
    let mut hash = 0xcbf29ce484222325u64;
    for value in [
        scene.source_revision().raw(),
        scene.projection_version(),
        scene.static_mesh_collision_topology_hash_excluding_pose(&moving_instances),
        hash_mesh_instances(mesh_instances),
    ] {
        for byte in value.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

fn hash_mesh_instances(values: &[CharacterMeshInstance]) -> u64 {
    let mut sorted = values
        .iter()
        .map(|mesh| (mesh.instance.0, mesh.entity.raw()))
        .collect::<Vec<_>>();
    sorted.sort_unstable();
    let mut identity = 0xcbf29ce484222325u64;
    for byte in (sorted.len() as u64).to_le_bytes() {
        identity ^= u64::from(byte);
        identity = identity.wrapping_mul(0x100000001b3);
    }
    for (instance, entity) in sorted {
        for byte in instance
            .to_le_bytes()
            .into_iter()
            .chain(entity.to_le_bytes())
        {
            identity ^= u64::from(byte);
            identity = identity.wrapping_mul(0x100000001b3);
        }
    }
    identity
}

fn character_obstacles(entities: &EntityState, controlled: EntityId) -> Vec<CharacterObstacle> {
    crate::active_collision::active_entity_colliders(entities)
        .filter(|collider| collider.entity != controlled)
        .map(|collider| {
            let center = (collider.bounds.min + collider.bounds.max) * 0.5;
            let half = (collider.bounds.max - collider.bounds.min) * 0.5;
            let (linear, angular) = entities
                .rigid_body(collider.entity)
                .map(RigidBodyComponent::free_velocities)
                .or_else(|| {
                    entities.character_motion(collider.entity).map(|motion| {
                        (
                            motion.controlled_velocity + motion.external_velocity,
                            Vec3::ZERO,
                        )
                    })
                })
                .unwrap_or((Vec3::ZERO, Vec3::ZERO));
            CharacterObstacle {
                id: collider.entity.raw(),
                center: vec3_f64(center),
                half_extents: vec3_world(half),
                linear_velocity: vec3_world(linear),
                angular_velocity: vec3_world(angular),
            }
        })
        .collect()
}

fn character_obstacles_with_overrides(
    entities: &dyn CharacterStepWorld,
    controlled: EntityId,
    overrides: &[CharacterObstacle],
) -> Vec<CharacterObstacle> {
    let mut obstacles = entities.obstacles(controlled);
    if obstacles.is_empty() {
        // Nothing to merge with: the caller's list is the whole set.
        obstacles.extend(
            overrides
                .iter()
                .filter(|obstacle| obstacle.id != controlled.raw()),
        );
        return obstacles;
    }
    for override_value in overrides {
        if override_value.id == controlled.raw() {
            continue;
        }
        if let Some(existing) = obstacles
            .iter_mut()
            .find(|existing| existing.id == override_value.id)
        {
            *existing = *override_value;
        } else {
            obstacles.push(*override_value);
        }
    }
    obstacles
}

fn character_obstacles_with_mesh_instances(
    entities: &dyn CharacterStepWorld,
    controlled: EntityId,
    overrides: &[CharacterObstacle],
    mesh_instances: &[CharacterMeshInstance],
) -> Vec<CharacterObstacle> {
    let mut obstacles = character_obstacles_with_overrides(entities, controlled, overrides);
    if !mesh_instances.is_empty() {
        obstacles.retain(|obstacle| {
            !mesh_instances
                .iter()
                .any(|mesh| mesh.entity.raw() == obstacle.id)
        });
    }
    obstacles
}

/// Admit mesh instances named by a caller that holds an [`EntityState`]: each
/// is a retained scene instance whose entity is posed at unit scale, named
/// once, and is not the controlled character.
fn validate_mesh_instances(
    entities: &EntityState,
    scene: &VoxelCollisionScene,
    controlled: EntityId,
    mesh_instances: &[CharacterMeshInstance],
) -> Result<(), CharacterControllerError> {
    let mut instances = BTreeSet::new();
    let mut entities_seen = BTreeSet::new();
    for mesh in mesh_instances {
        if mesh.entity == controlled {
            return Err(CharacterControllerError::DuplicateMeshEntity {
                entity: mesh.entity,
            });
        }
        if !instances.insert(mesh.instance) {
            return Err(CharacterControllerError::DuplicateMeshInstance {
                instance: mesh.instance,
            });
        }
        if !entities_seen.insert(mesh.entity) {
            return Err(CharacterControllerError::DuplicateMeshEntity {
                entity: mesh.entity,
            });
        }
        if scene.static_mesh_instance(mesh.instance).is_none() {
            return Err(CharacterControllerError::InvalidMeshInstance {
                instance: mesh.instance,
            });
        }
        let transform = entities.world_transform(mesh.entity).ok_or(
            CharacterControllerError::UnknownEntity {
                entity: mesh.entity,
            },
        )?;
        if transform.scale != Vec3::ONE {
            return Err(CharacterControllerError::NonUnitScale {
                entity: mesh.entity,
            });
        }
    }
    Ok(())
}

/// The first mesh instance whose velocity is not finite. Its support gives
/// the character the rigid body's velocity or none instead
/// (`update_platform_support`'s `vec3_from_world(..).ok()?`), so none persists in its
/// motion.
fn mesh_motion_perceived(mesh_instances: &[CharacterMeshInstance]) -> Option<StaticMeshInstanceId> {
    mesh_instances
        .iter()
        .find(|mesh| {
            ![
                mesh.linear_velocity.x,
                mesh.linear_velocity.y,
                mesh.linear_velocity.z,
                mesh.angular_velocity.x,
                mesh.angular_velocity.y,
                mesh.angular_velocity.z,
            ]
            .into_iter()
            .all(f64::is_finite)
        })
        .map(|mesh| mesh.instance)
}

fn hash_obstacles(obstacles: &[CharacterObstacle]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for obstacle in obstacles {
        for value in [
            obstacle.id,
            obstacle.center.x.to_bits(),
            obstacle.center.y.to_bits(),
            obstacle.center.z.to_bits(),
            obstacle.half_extents.x.to_bits(),
            obstacle.half_extents.y.to_bits(),
            obstacle.half_extents.z.to_bits(),
            obstacle.linear_velocity.x.to_bits(),
            obstacle.linear_velocity.y.to_bits(),
            obstacle.linear_velocity.z.to_bits(),
            obstacle.angular_velocity.x.to_bits(),
            obstacle.angular_velocity.y.to_bits(),
            obstacle.angular_velocity.z.to_bits(),
        ] {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
    }
    hash
}

fn cast_world(
    projection: &svc_collision::CollisionProjection,
    obstacles: &[CharacterObstacle],
    capsule: CharacterCapsule,
    translation: WorldVec,
    skin: f64,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<Option<CharacterCapsuleCastHit>, CharacterControllerError> {
    let (world, world_stats) =
        projection.cast_character_capsule_with_stats(capsule, translation, skin)?;
    let (entities, obstacle_stats) =
        cast_character_capsule_against_obstacles_with_stats(capsule, translation, skin, obstacles)?;
    stats.saturating_add_assign(world_stats);
    stats.saturating_add_assign(obstacle_stats);
    Ok(match (world, entities) {
        (Some(world), Some(entity)) if entity.time_of_impact < world.time_of_impact => Some(entity),
        (Some(world), Some(_)) => Some(world),
        (Some(hit), None) | (None, Some(hit)) => Some(hit),
        (None, None) => None,
    })
}

fn overlap_world(
    projection: &svc_collision::CollisionProjection,
    obstacles: &[CharacterObstacle],
    capsule: CharacterCapsule,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<Option<CharacterCapsuleOverlap>, CharacterControllerError> {
    let (world, world_stats) = projection.character_capsule_overlap_with_stats(capsule)?;
    let (entities, obstacle_stats) =
        character_capsule_overlap_obstacles_with_stats(capsule, obstacles)?;
    stats.saturating_add_assign(world_stats);
    stats.saturating_add_assign(obstacle_stats);
    Ok(match (world, entities) {
        (Some(world), Some(entity)) if entity.penetration_depth > world.penetration_depth => {
            Some(entity)
        }
        (Some(world), Some(_)) => Some(world),
        (Some(hit), None) | (None, Some(hit)) => Some(hit),
        (None, None) => None,
    })
}

fn apply_platform_carry(
    entities: &dyn CharacterStepWorld,
    motion: &mut CharacterMotionComponent,
    center: &mut WorldPos,
    dt: f32,
    config: &CharacterControllerConfig,
) -> Result<Option<CharacterPlatformFact>, CharacterControllerError> {
    let Some(entity) = motion.support_entity else {
        return Ok(None);
    };
    let Some(current) = entities.world_transform(entity) else {
        if config.platform.inherit_departure_velocity {
            motion.external_velocity = motion.external_velocity
                + motion.support_point_velocity * config.platform.departure_velocity_factor;
        }
        let fact = CharacterPlatformFact {
            entity,
            carried_displacement: Vec3::ZERO,
            point_velocity: motion.support_point_velocity,
            departed: true,
        };
        clear_support(motion);
        return Ok(Some(fact));
    };
    let previous = EntityTransform {
        translation: motion.support_previous_translation,
        rotation: motion.support_previous_rotation,
        scale: Vec3::ONE,
    };
    let previous_point = previous.transform_point(motion.support_local_anchor);
    let current_point = current.transform_point(motion.support_local_anchor);
    let translation_carry = if config.platform.carry_translation {
        current.translation - previous.translation
    } else {
        Vec3::ZERO
    };
    let rotation_carry = if config.platform.carry_rotation {
        (current_point - current.translation) - (previous_point - previous.translation)
    } else {
        Vec3::ZERO
    };
    let carry = translation_carry + rotation_carry;
    let physical_point_velocity = (current_point - previous_point) * (1.0 / dt);
    *center = add_world(*center, vec3_world(carry));
    motion.support_point_velocity = physical_point_velocity;
    motion.support_previous_translation = current.translation;
    motion.support_previous_rotation = current.rotation;
    Ok(Some(CharacterPlatformFact {
        entity,
        carried_displacement: carry,
        point_velocity: motion.support_point_velocity,
        departed: false,
    }))
}

fn update_platform_support(
    entities: &dyn CharacterStepWorld,
    obstacles: &[CharacterObstacle],
    mesh_instances: &[CharacterMeshInstance],
    motion: &mut CharacterMotionComponent,
    ground: &Option<CharacterGroundFact>,
    platform: &mut Option<CharacterPlatformFact>,
    config: &CharacterControllerConfig,
) -> Result<(), CharacterControllerError> {
    let next = ground.as_ref().and_then(|ground| match ground.source {
        CharacterCollisionSource::ActiveEntity(raw) => Some((EntityId::new(raw), ground.point)),
        CharacterCollisionSource::StaticMesh { instance, .. } => mesh_instances
            .iter()
            .find(|mesh| mesh.instance == instance)
            .map(|mesh| (mesh.entity, ground.point)),
        _ => None,
    });
    if let Some((entity, point)) = next {
        let transform = entities
            .world_transform(entity)
            .ok_or(CharacterControllerError::UnknownEntity { entity })?;
        motion.support_entity = Some(entity);
        motion.support_local_anchor =
            inverse_rotate(transform.rotation, point - transform.translation);
        motion.support_previous_translation = transform.translation;
        motion.support_previous_rotation = transform.rotation;
        let linear = obstacles
            .iter()
            .find(|obstacle| obstacle.id == entity.raw())
            .and_then(|obstacle| vec3_from_world(obstacle.linear_velocity).ok())
            .or_else(|| {
                mesh_instances
                    .iter()
                    .find(|mesh| mesh.entity == entity)
                    .and_then(|mesh| {
                        let anchor = point - transform.translation;
                        let linear = vec3_from_world(mesh.linear_velocity).ok()?;
                        let angular = vec3_from_world(mesh.angular_velocity).ok()?;
                        Some(linear + angular.cross(anchor))
                    })
            })
            .or_else(|| entities.rigid_body_linear_velocity(entity))
            .unwrap_or(Vec3::ZERO);
        motion.support_point_velocity = linear;
        motion.coyote_remaining = motion
            .coyote_remaining
            .max(config.platform.support_loss_grace_seconds);
        if platform.is_none() {
            *platform = Some(CharacterPlatformFact {
                entity,
                carried_displacement: Vec3::ZERO,
                point_velocity: linear,
                departed: false,
            });
        }
    } else if let Some(entity) = motion.support_entity {
        if config.platform.support_loss_grace_seconds > 0.0 && motion.coyote_remaining > 0.0 {
            return Ok(());
        }
        if config.platform.inherit_departure_velocity {
            motion.external_velocity = motion.external_velocity
                + motion.support_point_velocity * config.platform.departure_velocity_factor;
        }
        *platform = Some(CharacterPlatformFact {
            entity,
            carried_displacement: platform
                .as_ref()
                .map_or(Vec3::ZERO, |fact| fact.carried_displacement),
            point_velocity: motion.support_point_velocity,
            departed: true,
        });
        clear_support(motion);
    }
    Ok(())
}

fn dynamic_impulse_proposals(
    entities: &dyn CharacterStepWorld,
    contacts: &[CharacterContactFact],
    velocity: Vec3,
    config: &CharacterControllerConfig,
) -> Vec<DynamicImpulseProposal> {
    contacts
        .iter()
        .filter_map(|contact| {
            let CharacterCollisionSource::ActiveEntity(raw) = contact.source else {
                return None;
            };
            let entity = EntityId::new(raw);
            entities.rigid_body_linear_velocity(entity)?;
            let closing = (-velocity.dot(contact.normal)).max(0.0);
            if closing <= 0.0 {
                return None;
            }
            let magnitude = (closing
                * config.external_motion.authored_mass
                * config.external_motion.dynamic_impulse_factor)
                .min(config.external_motion.maximum_dynamic_impulse);
            Some(DynamicImpulseProposal {
                entity,
                point: contact.point,
                impulse: contact.normal * -magnitude,
            })
        })
        .collect()
}

fn inverse_rotate(rotation: Quat, vector: Vec3) -> Vec3 {
    let inverse_axis = Vec3::new(-rotation.x, -rotation.y, -rotation.z);
    let twice_cross = inverse_axis.cross(vector) * 2.0;
    vector + twice_cross * rotation.w + inverse_axis.cross(twice_cross)
}

fn clear_support(motion: &mut CharacterMotionComponent) {
    motion.support_entity = None;
    motion.support_local_anchor = Vec3::ZERO;
    motion.support_previous_translation = Vec3::ZERO;
    motion.support_previous_rotation = Quat::IDENTITY;
    motion.support_point_velocity = Vec3::ZERO;
}

fn countdown(value: f32, dt: f32) -> f32 {
    (value - dt).max(0.0)
}
fn vec3_f64(value: Vec3) -> WorldPos {
    WorldPos::new(f64::from(value.x), f64::from(value.y), f64::from(value.z))
}
fn vec3_world(value: Vec3) -> WorldVec {
    WorldVec::new(f64::from(value.x), f64::from(value.y), f64::from(value.z))
}
fn add_world(point: WorldPos, vector: WorldVec) -> WorldPos {
    WorldPos::new(point.x + vector.x, point.y + vector.y, point.z + vector.z)
}
fn scale_world(value: WorldVec, scalar: f64) -> WorldVec {
    WorldVec::new(value.x * scalar, value.y * scalar, value.z * scalar)
}
fn finite_f32(value: f64) -> Result<f32, CharacterControllerError> {
    let value = value as f32;
    value
        .is_finite()
        .then_some(value)
        .ok_or(CharacterControllerError::OutputOutOfRange)
}
fn vec3_from_world(value: WorldVec) -> Result<Vec3, CharacterControllerError> {
    Ok(Vec3::new(
        finite_f32(value.x)?,
        finite_f32(value.y)?,
        finite_f32(value.z)?,
    ))
}
fn vec3_from_pos(value: WorldPos) -> Result<Vec3, CharacterControllerError> {
    Ok(Vec3::new(
        finite_f32(value.x)?,
        finite_f32(value.y)?,
        finite_f32(value.z)?,
    ))
}

defaulted_config!(FirstPersonLookConfig {
    horizontal_radians_per_unit: f32 = 1.0,
    vertical_radians_per_unit: f32 = 1.0,
    invert_horizontal: bool = false,
    invert_vertical: bool = false,
    minimum_pitch_radians: f32 = -std::f32::consts::FRAC_PI_2 + PITCH_EPSILON,
    maximum_pitch_radians: f32 = std::f32::consts::FRAC_PI_2 - PITCH_EPSILON,
    wrap_yaw: bool = true,
    maximum_delta_radians: f32 = std::f32::consts::PI,
});

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FirstPersonLookState {
    pub yaw_radians: f32,
    pub pitch_radians: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FirstPersonLookCommand {
    pub delta: Vec2,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstPersonLookReceipt {
    pub before: FirstPersonLookState,
    pub after: FirstPersonLookState,
    pub orientation: Quat,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstPersonLookError {
    InvalidConfig,
    InvalidState,
    InvalidCommand,
    DeltaLimitExceeded,
}

/// A stable, product-readable classification of a rejected look request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstPersonLookDiagnostic {
    Accepted,
    InvalidConfig,
    InvalidState,
    InvalidCommand,
    DeltaLimitExceeded,
}

impl From<FirstPersonLookError> for FirstPersonLookDiagnostic {
    fn from(value: FirstPersonLookError) -> Self {
        match value {
            FirstPersonLookError::InvalidConfig => Self::InvalidConfig,
            FirstPersonLookError::InvalidState => Self::InvalidState,
            FirstPersonLookError::InvalidCommand => Self::InvalidCommand,
            FirstPersonLookError::DeltaLimitExceeded => Self::DeltaLimitExceeded,
        }
    }
}

impl std::fmt::Display for FirstPersonLookError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "first-person look rejected: {self:?}")
    }
}

impl std::error::Error for FirstPersonLookError {}

#[derive(Debug, Clone, Copy, Default)]
pub struct FirstPersonLookService;

impl FirstPersonLookService {
    pub fn integrate(
        self,
        config: &FirstPersonLookConfig,
        state: FirstPersonLookState,
        command: FirstPersonLookCommand,
    ) -> Result<FirstPersonLookReceipt, FirstPersonLookError> {
        validate_look_config(config)?;
        validate_look_state(state)?;
        validate_look_command(command)?;
        let yaw_delta = command.delta.x
            * config.horizontal_radians_per_unit
            * if config.invert_horizontal { -1.0 } else { 1.0 };
        let pitch_delta = command.delta.y
            * config.vertical_radians_per_unit
            * if config.invert_vertical { -1.0 } else { 1.0 };
        if yaw_delta.abs() > config.maximum_delta_radians
            || pitch_delta.abs() > config.maximum_delta_radians
        {
            return Err(FirstPersonLookError::DeltaLimitExceeded);
        }
        Ok(look_receipt(
            state,
            normalize_look_state(
                config,
                FirstPersonLookState {
                    yaw_radians: state.yaw_radians + yaw_delta,
                    pitch_radians: state.pitch_radians + pitch_delta,
                },
            ),
        ))
    }

    /// Resets product-held look state to the Engine's neutral orientation.
    ///
    /// Reset deliberately accepts a previous state without validating it so a
    /// product can recover from a corrupted local accumulator.
    pub fn reset(self, state: FirstPersonLookState) -> FirstPersonLookReceipt {
        look_receipt(state, FirstPersonLookState::default())
    }

    /// Replaces product-held look state while preserving Engine yaw wrapping,
    /// pitch clamping, and basis construction semantics.
    pub fn rebase(
        self,
        config: &FirstPersonLookConfig,
        state: FirstPersonLookState,
        target: FirstPersonLookState,
    ) -> Result<FirstPersonLookReceipt, FirstPersonLookError> {
        validate_look_config(config)?;
        validate_look_state(state)?;
        validate_look_state(target)?;
        Ok(look_receipt(state, normalize_look_state(config, target)))
    }

    /// Classifies a request without making a product-held state transition.
    pub fn diagnose(
        self,
        config: &FirstPersonLookConfig,
        state: FirstPersonLookState,
        command: FirstPersonLookCommand,
    ) -> FirstPersonLookDiagnostic {
        self.integrate(config, state, command)
            .map(|_| FirstPersonLookDiagnostic::Accepted)
            .unwrap_or_else(FirstPersonLookDiagnostic::from)
    }
}

fn look_receipt(
    before: FirstPersonLookState,
    after: FirstPersonLookState,
) -> FirstPersonLookReceipt {
    let yaw = after.yaw_radians;
    let pitch = after.pitch_radians;
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    let forward = Vec3::new(sin_yaw * cos_pitch, sin_pitch, -cos_yaw * cos_pitch);
    let right = Vec3::new(cos_yaw, 0.0, sin_yaw);
    let up = right.cross(forward);
    let (sy, cy) = (yaw * 0.5).sin_cos();
    let (sp, cp) = (pitch * 0.5).sin_cos();
    FirstPersonLookReceipt {
        before,
        after,
        orientation: Quat::new(-sp * sy, sp * cy, cp * sy, cp * cy),
        forward,
        right,
        up,
    }
}

fn normalize_look_state(
    config: &FirstPersonLookConfig,
    state: FirstPersonLookState,
) -> FirstPersonLookState {
    FirstPersonLookState {
        yaw_radians: if config.wrap_yaw {
            wrap_radians(state.yaw_radians)
        } else {
            state.yaw_radians
        },
        pitch_radians: state
            .pitch_radians
            .clamp(config.minimum_pitch_radians, config.maximum_pitch_radians),
    }
}

fn validate_look_state(state: FirstPersonLookState) -> Result<(), FirstPersonLookError> {
    (state.yaw_radians.is_finite() && state.pitch_radians.is_finite())
        .then_some(())
        .ok_or(FirstPersonLookError::InvalidState)
}

fn validate_look_command(command: FirstPersonLookCommand) -> Result<(), FirstPersonLookError> {
    (command.delta.x.is_finite() && command.delta.y.is_finite())
        .then_some(())
        .ok_or(FirstPersonLookError::InvalidCommand)
}

fn validate_look_config(config: &FirstPersonLookConfig) -> Result<(), FirstPersonLookError> {
    let finite = [
        config.horizontal_radians_per_unit,
        config.vertical_radians_per_unit,
        config.minimum_pitch_radians,
        config.maximum_pitch_radians,
        config.maximum_delta_radians,
    ]
    .into_iter()
    .all(f32::is_finite);
    if !finite
        || config.horizontal_radians_per_unit < 0.0
        || config.vertical_radians_per_unit < 0.0
        || config.minimum_pitch_radians >= config.maximum_pitch_radians
        || config.minimum_pitch_radians < -std::f32::consts::FRAC_PI_2
        || config.maximum_pitch_radians > std::f32::consts::FRAC_PI_2
        || config.maximum_delta_radians <= 0.0
    {
        Err(FirstPersonLookError::InvalidConfig)
    } else {
        Ok(())
    }
}

fn wrap_radians(value: f32) -> f32 {
    (value + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

#[cfg(test)]
mod tests {
    #[test]
    fn multiple_side_contacts_preserve_vertical_escape() {
        let down = Vec3::new(0.0, -0.5, 0.0);
        let sides = [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(
                std::f32::consts::FRAC_1_SQRT_2,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
            ),
        ];
        assert_eq!(
            clip_against_planes(down, &sides),
            down,
            "a third side contact must not cancel the free vertical direction"
        );
        let enclosed = [sides[0], sides[1], Vec3::new(0.0, 1.0, 0.0)];
        assert_eq!(
            clip_against_planes(down, &enclosed),
            Vec3::ZERO,
            "a real floor constraint still blocks downward movement"
        );
    }

    use super::*;

    #[test]
    fn a_rigid_body_carries_no_velocity_along_a_locked_axis() {
        use entity_state::{
            EntityAuthoringService, EntityDefinition, RigidBodyComponent, RigidBodyShape,
        };
        let entity = EntityId::new(7);
        let mut state = EntityState::from_definitions([
            EntityDefinition::new(entity, "slider").with_transform(Vec3::ZERO)
        ])
        .expect("entity fixture");
        let mut body = RigidBodyComponent::dynamic(RigidBodyShape::Sphere { radius: 0.5 }, 1.0);
        body.locked_translation_axes = [false, true, false];
        body.linear_velocity = Vec3::new(1.0, 3.0, 0.0);
        let revision = state
            .component_revision::<RigidBodyComponent>(entity)
            .expect("built-in registration");
        EntityAuthoringService
            .attach_component(&mut state, revision, entity, body)
            .expect("a locked-axis velocity admits");
        assert_eq!(
            CharacterStepWorld::rigid_body_linear_velocity(&state, entity),
            Some(Vec3::new(1.0, 0.0, 0.0))
        );
    }

    #[test]
    fn sparse_config_documents_inherit_defaults() {
        let config: CharacterControllerConfig =
            serde_json::from_str(r#"{"ground":{"forwardSpeed":7.5}}"#).unwrap();
        assert_eq!(config.ground.forward_speed, 7.5);
        assert_eq!(
            config.ground.strafe_speed,
            CharacterGroundConfig::default().strafe_speed
        );
        assert_eq!(config.shape, CharacterShapeConfig::default());
        assert_eq!(config.solver, CharacterSolverConfig::default());
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn steps_validate_only_a_config_the_service_has_not_admitted() {
        let mut voxels = Vec::new();
        for x in -4..=4 {
            for z in -4..=4 {
                voxels.push([x, 0, z]);
            }
        }
        let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, voxels).unwrap();
        let entity = EntityId::new(1);
        let mut state = EntityState::from_definitions([entity_state::EntityDefinition::new(
            entity,
            "character",
        )
        .with_transform(Vec3::new(0.0, 1.9, 0.0))
        .with_character_motion(CharacterMotionComponent::at_rest(1.9))])
        .unwrap();
        let idle = |sequence| CharacterControllerCommand::idle(1.0 / 60.0, sequence);
        let mut service = CharacterControllerService::default();
        let config = CharacterControllerConfig::default();
        for sequence in 1..=3 {
            service
                .step(&mut state, &scene, entity, &config, idle(sequence))
                .unwrap();
            assert_eq!(service.admitted_config, Some((config.clone(), None)));
        }
        let mut invalid = config.clone();
        invalid.vertical.terminal_fall_speed = f32::NAN;
        assert!(matches!(
            service.step(&mut state, &scene, entity, &invalid, idle(4)),
            Err(CharacterControllerError::InvalidConfig(error))
                if error.field == "vertical.terminalFallSpeed"
        ));
        assert_eq!(service.admitted_config, Some((config.clone(), None)));
        let mut faster = config.clone();
        faster.ground.forward_speed = 7.0;
        service
            .step(&mut state, &scene, entity, &faster, idle(4))
            .unwrap();
        assert_eq!(service.admitted_config, Some((faster.clone(), None)));
        // A field outside its documented range is admitted, remembered and
        // reported on every receipt; validation still names it.
        let mut narrow = faster.clone();
        narrow.shape.crouched_height = narrow.shape.standing_height;
        let receipt = service
            .step(&mut state, &scene, entity, &narrow, idle(5))
            .unwrap();
        assert_eq!(receipt.perceived.config, Some("shape.crouchedHeight"));
        let receipt = service
            .step(&mut state, &scene, entity, &narrow, idle(6))
            .unwrap();
        assert_eq!(receipt.perceived.config, Some("shape.crouchedHeight"));
        assert_eq!(narrow.validate().unwrap_err().field, "shape.crouchedHeight");
        // Every value must be finite, and the authored mass positive: the
        // solver runs with none of these.
        for (field, broken) in [
            (
                "surface.steepSlideAcceleration",
                CharacterControllerConfig {
                    surface: CharacterSurfaceConfig {
                        steep_slide_acceleration: f32::NAN,
                        ..config.surface
                    },
                    ..config.clone()
                },
            ),
            (
                "platform.departureVelocityFactor",
                CharacterControllerConfig {
                    platform: CharacterPlatformConfig {
                        departure_velocity_factor: f32::INFINITY,
                        ..config.platform
                    },
                    ..config.clone()
                },
            ),
            (
                "externalMotion.authoredMass",
                CharacterControllerConfig {
                    external_motion: CharacterExternalMotionConfig {
                        authored_mass: -1.0,
                        ..config.external_motion
                    },
                    ..config.clone()
                },
            ),
            (
                "solver",
                CharacterControllerConfig {
                    solver: CharacterSolverConfig {
                        maximum_cast_iterations: 0,
                        ..config.solver
                    },
                    ..config.clone()
                },
            ),
            (
                "solver",
                CharacterControllerConfig {
                    solver: CharacterSolverConfig {
                        maximum_queries_per_step: 0,
                        ..config.solver
                    },
                    ..config.clone()
                },
            ),
        ] {
            assert!(matches!(
                service.step(&mut state, &scene, entity, &broken, idle(7)),
                Err(CharacterControllerError::InvalidConfig(error)) if error.field == field
            ));
        }
        // A negative acceleration, or a speed so large that its wish
        // overflows, goes on: the acceleration step adds nothing.
        let mut reckless = config.clone();
        reckless.ground.acceleration = -1.0;
        let receipt = service
            .step(&mut state, &scene, entity, &reckless, idle(8))
            .unwrap();
        assert_eq!(receipt.perceived.config, Some("ground.acceleration"));
        let mut huge = config.clone();
        huge.ground.forward_speed = 1.0e20;
        huge.ground.acceleration = 0.0;
        let mut forward = idle(9);
        forward.planar_intent = Vec2::new(0.0, 1.0);
        // It no longer panics; its overflowing speed is refused where the
        // move reaches collision.
        assert!(matches!(
            service.step(&mut state, &scene, entity, &huge, forward),
            Err(CharacterControllerError::Collision(_))
        ));
    }

    #[test]
    fn validation_names_invalid_field() {
        let mut config = CharacterControllerConfig::default();
        config.shape.radius = f32::NAN;
        assert_eq!(config.validate().unwrap_err().field, "shape.radius");
    }

    #[test]
    fn look_uses_engine_heading_convention() {
        let receipt = FirstPersonLookService
            .integrate(
                &FirstPersonLookConfig::default(),
                FirstPersonLookState::default(),
                FirstPersonLookCommand {
                    delta: Vec2::new(std::f32::consts::FRAC_PI_2, 0.0),
                },
            )
            .unwrap();
        assert!((receipt.forward.x - 1.0).abs() < 1.0e-5);
        assert!(receipt.forward.y.abs() < 1.0e-5);
        assert!(receipt.forward.z.abs() < 1.0e-5);
    }

    #[test]
    fn look_clamps_pitch_and_bounds_delta() {
        let config = FirstPersonLookConfig::default();
        let receipt = FirstPersonLookService
            .integrate(
                &config,
                FirstPersonLookState::default(),
                FirstPersonLookCommand {
                    delta: Vec2::new(0.0, 2.0),
                },
            )
            .unwrap();
        assert_eq!(receipt.after.pitch_radians, config.maximum_pitch_radians);
        assert_eq!(
            FirstPersonLookService.integrate(
                &config,
                FirstPersonLookState::default(),
                FirstPersonLookCommand {
                    delta: Vec2::new(4.0, 0.0)
                },
            ),
            Err(FirstPersonLookError::DeltaLimitExceeded)
        );
    }

    #[test]
    fn look_rebase_and_reset_preserve_explicit_product_state_semantics() {
        let config = FirstPersonLookConfig {
            minimum_pitch_radians: -0.5,
            maximum_pitch_radians: 0.5,
            ..FirstPersonLookConfig::default()
        };
        let state = FirstPersonLookState {
            yaw_radians: 0.25,
            pitch_radians: -0.25,
        };
        let receipt = FirstPersonLookService
            .rebase(
                &config,
                state,
                FirstPersonLookState {
                    yaw_radians: std::f32::consts::TAU + 0.5,
                    pitch_radians: 2.0,
                },
            )
            .unwrap();
        assert_eq!(receipt.before, state);
        assert!((receipt.after.yaw_radians - 0.5).abs() < 1.0e-5);
        assert_eq!(receipt.after.pitch_radians, config.maximum_pitch_radians);
        assert!((receipt.forward.length() - 1.0).abs() < 1.0e-5);
        assert!((receipt.right.length() - 1.0).abs() < 1.0e-5);
        assert!((receipt.up.length() - 1.0).abs() < 1.0e-5);

        let reset = FirstPersonLookService.reset(receipt.after);
        assert_eq!(reset.before, receipt.after);
        assert_eq!(reset.after, FirstPersonLookState::default());
    }

    #[test]
    fn look_diagnostic_retains_rejection_cause() {
        assert_eq!(
            FirstPersonLookService.diagnose(
                &FirstPersonLookConfig::default(),
                FirstPersonLookState::default(),
                FirstPersonLookCommand {
                    delta: Vec2::new(4.0, 0.0),
                },
            ),
            FirstPersonLookDiagnostic::DeltaLimitExceeded
        );
    }
}
