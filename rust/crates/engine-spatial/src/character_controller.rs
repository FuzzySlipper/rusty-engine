use std::collections::BTreeSet;

use core_ids::EntityId;
use core_math::{Vec2, Vec3};
use core_space::{WorldPos, WorldVec};
use serde::{Deserialize, Serialize};
use svc_collision::{
    cast_character_capsule_against_bodies, cast_character_capsule_against_obstacles_with_stats,
    character_capsule_overlap_bodies, character_capsule_overlap_obstacles_with_stats,
    CharacterBody, CharacterCapsule, CharacterCapsuleCastHit, CharacterCapsuleOverlap,
    CharacterCollisionQueryError, CharacterCollisionQueryStats, CharacterCollisionSource,
    CharacterObstacle, CollisionProjection, DynamicsBodyId, SolidBox, StaticMeshInstanceId,
    Surroundings,
};

use crate::character_bodies::{body_of, note_passed, stands_still, Touches};
use crate::character_tether::CharacterTetherSolve;
use crate::{
    CharacterBodyTouch, CharacterBodyTouchKind, CharacterDynamics, CharacterMotion,
    CharacterStance, CharacterTetherFact, CharacterTetherRequest, EntityTransform, Quat,
    VoxelCollisionScene,
};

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

/// How often a character is moved out of the bodies it is in without those it
/// had no room beside, before none of them holds it.
const ATTEMPTS_AMONG_BODIES: u32 = 2;

/// The radius of the probe that looks for a tread behind an edge, as a share of
/// the body's.
const TREAD_EDGE_PROBE_FRACTION: f64 = 0.03;

/// How far off what stops it a capsule is left, in metres.
const CLEAR: f64 = 1.0e-3;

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
                rail_body: None,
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
    pub support: CharacterSupporter,
    pub carried_displacement: Vec3,
    pub point_velocity: Vec3,
    pub departed: bool,
}

/// What moves with a character on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterSupporter {
    Entity(EntityId),
    Body(DynamicsBodyId),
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

/// Everything besides its own character one step reads: the caller's values,
/// borrowed for the call.
#[derive(Debug, Clone, Copy, Default)]
pub struct CharacterSurroundings<'a> {
    /// The box colliders around the character, without its own.
    pub obstacles: &'a [CharacterObstacle],
    /// Retained scene meshes that move or carry as an entity. Its mesh is the
    /// entity's whole shape: a box obstacle of the same entity is left out.
    pub mesh_instances: &'a [CharacterMeshInstance],
    /// Where every entity that may support the character is now, at unit
    /// scale. A support without a pose is gone, and the character departs it.
    pub poses: &'a [(EntityId, EntityTransform)],
    /// The bodies of a Dynamics world, where they are now.
    pub dynamics: Option<CharacterDynamics<'a>>,
}

impl CharacterSurroundings<'_> {
    /// The boxes a step collides with: the obstacles no mesh instance stands
    /// for.
    pub fn effective_obstacles(&self) -> Vec<CharacterObstacle> {
        self.obstacles
            .iter()
            .filter(|obstacle| {
                !self
                    .mesh_instances
                    .iter()
                    .any(|mesh| mesh.entity.raw() == obstacle.id)
            })
            .copied()
            .collect()
    }

    fn pose(&self, support: CharacterSupporter) -> Option<EntityTransform> {
        match support {
            CharacterSupporter::Entity(entity) => self
                .poses
                .iter()
                .find(|(candidate, _)| *candidate == entity)
                .map(|(_, transform)| *transform),
            CharacterSupporter::Body(body) => self.dynamics?.pose(body),
        }
    }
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
    pub command_sequence: u64,
    pub position_before: Vec3,
    pub position_after: Vec3,
    pub motion_before: CharacterMotion,
    pub motion_after: CharacterMotion,
    pub wish_velocity: Vec3,
    pub displacement: Vec3,
    pub ground: Option<CharacterGroundFact>,
    pub floor_probe: Option<CharacterFloorProbeFact>,
    pub contacts: Vec<CharacterContactFact>,
    pub blocks: Vec<CharacterBlockKind>,
    pub stance: CharacterStanceFact,
    pub step: Option<CharacterStepFact>,
    pub platform: Option<CharacterPlatformFact>,
    /// The Dynamics bodies it touched, each once, hardest first.
    pub touches: Vec<CharacterBodyTouch>,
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
    DisplacementEnvelopeExceeded {
        requested: f32,
        maximum: f32,
    },
    /// The character came to rest on an entity the caller gave no pose for.
    UnknownEntity {
        entity: EntityId,
    },
    InvalidMeshMotion {
        instance: StaticMeshInstanceId,
    },
    Collision(CharacterCollisionQueryError),
    UnresolvedPenetration {
        depth: f32,
    },
    PlatformCrush {
        depth: f32,
        tolerance: f32,
    },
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
            Self::InvalidMeshMotion { .. } => "invalid-character-controller-mesh-motion",
            Self::Collision(_) => "character-controller-collision-query-failed",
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
#[derive(Clone)]
struct CharacterStepSolution {
    movement: crate::CharacterMovementFact,
    tether: CharacterTetherFact,
    position_before: Vec3,
    position_after: Vec3,
    motion_before: CharacterMotion,
    motion_after: CharacterMotion,
    wish_velocity: Vec3,
    contacts: Vec<CharacterContactFact>,
    blocks: Vec<CharacterBlockKind>,
    ground: Option<CharacterGroundFact>,
    floor_probe: Option<CharacterFloorProbeFact>,
    stance: CharacterStanceFact,
    step: Option<CharacterStepFact>,
    platform: Option<CharacterPlatformFact>,
    touches: Touches,
    cast_count: u16,
    collision_query_stats: CharacterCollisionQueryStats,
    recovery_passes: u8,
    recovery_distance: f32,
    /// Whether its support has moved it for all of the command.
    carried: Carried,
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
        let mut touches = self.touches;
        touches.extend(next.touches);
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
            position_before: self.position_before,
            position_after: next.position_after,
            motion_before: self.motion_before,
            motion_after: next.motion_after,
            wish_velocity: next.wish_velocity,
            contacts,
            blocks,
            ground: next.ground,
            floor_probe: next.floor_probe,
            touches,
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
                (Some(earlier), Some(later)) if earlier.support == later.support => {
                    Some(CharacterPlatformFact {
                        carried_displacement: earlier.carried_displacement
                            + later.carried_displacement,
                        departed: earlier.departed || later.departed,
                        ..later
                    })
                }
                (earlier, later) => later.or(earlier),
            },
            cast_count: self.cast_count.saturating_add(next.cast_count),
            collision_query_stats: stats(self.collision_query_stats, next.collision_query_stats),
            recovery_passes: self.recovery_passes.saturating_add(next.recovery_passes),
            recovery_distance: self.recovery_distance + next.recovery_distance,
            carried: next.carried,
            perceived: self.perceived,
        }
    }
}

/// The character one step moves. The caller owns these values between steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterStepSubject {
    pub position: Vec3,
    pub motion: CharacterMotion,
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

/// A scene, and boxes that stand in it for a character though its collision
/// does not have them.
#[derive(Clone, Copy)]
pub struct CharacterGround<'a> {
    pub scene: &'a VoxelCollisionScene,
    pub boxes: &'a [SolidBox],
    bodies: &'a [&'a CharacterBody<'a>],
    near: Option<&'a Surroundings>,
    around: Option<&'a Surroundings>,
}

impl<'a> From<&'a VoxelCollisionScene> for CharacterGround<'a> {
    fn from(scene: &'a VoxelCollisionScene) -> Self {
        Self {
            scene,
            boxes: &[],
            bodies: &[],
            near: None,
            around: None,
        }
    }
}

impl<'a> CharacterGround<'a> {
    /// Gives `ask` the scene with `boxes` in it.
    pub fn with_boxes<T>(
        scene: &VoxelCollisionScene,
        boxes: &[SolidBox],
        ask: impl FnOnce(CharacterGround<'_>) -> T,
    ) -> T {
        let bodies: Vec<_> = boxes.iter().map(SolidBox::body).collect();
        let bodies: Vec<_> = bodies.iter().collect();
        ask(CharacterGround {
            scene,
            boxes,
            bodies: &bodies,
            near: None,
            around: None,
        })
    }

    /// The same, where what the scene has near is known already.
    pub fn knowing<'b>(self, near: &'b Surroundings) -> CharacterGround<'b>
    where
        'a: 'b,
    {
        CharacterGround {
            near: Some(near),
            ..self
        }
    }

    /// The same, with what the scene has where a body steps to from here.
    pub fn amid<'b>(self, around: &'b Surroundings) -> CharacterGround<'b>
    where
        'a: 'b,
    {
        CharacterGround {
            around: Some(around),
            ..self
        }
    }

    fn surfaces(self) -> Surfaces<'a> {
        Surfaces {
            projection: &self.scene.projection,
            obstacles: &[],
            bodies: self.bodies,
            near: self.near,
            around: self.around,
        }
    }

    /// Whether a capsule overlaps anything.
    pub fn intersects(
        self,
        capsule: CharacterCapsule,
    ) -> Result<bool, CharacterCollisionQueryError> {
        // The few boxes are asked sooner than the scene.
        Ok(self.boxes_stop(capsule, WorldVec::ZERO)
            || match self.near.and_then(|near| {
                near.collision(&self.scene.projection)
                    .meets(capsule, WorldVec::ZERO)
            }) {
                Some(meets) => meets,
                None => self.scene.character_capsule_intersects(capsule)?,
            })
    }

    /// Whether a capsule meets anything on its way.
    pub fn stops(
        mut self,
        capsule: CharacterCapsule,
        translation: WorldVec,
    ) -> Result<bool, CharacterControllerError> {
        if translation.y == 0.0 {
            if self.boxes_stop(capsule, translation) {
                return Ok(true);
            }
            self.bodies = &[];
        }
        let mut stats = CharacterCollisionQueryStats::default();
        is_met(self.surfaces(), capsule, translation, &mut stats)
    }

    /// Whether one of the boxes overlaps all of some capsules that differ only
    /// in where they are. A box is convex, so it overlaps any between them too.
    pub fn box_fills(self, capsules: impl Iterator<Item = CharacterCapsule> + Clone) -> bool {
        let fills = |solid: &SolidBox| {
            (capsules.clone()).all(|capsule| solid.is_met(capsule, WorldVec::ZERO))
        };
        self.boxes.iter().any(fills)
    }

    /// Whether a capsule meets one of the boxes on its way, which leads neither
    /// up nor down.
    fn boxes_stop(self, capsule: CharacterCapsule, way: WorldVec) -> bool {
        self.boxes.iter().any(|solid| solid.is_met(capsule, way))
    }

    /// Whether the boxes, whatever the scene has, keep a character of a shape
    /// from going straight from over one place to over another with its feet no
    /// lower than `low` and no higher than `high` anywhere on its way.
    pub fn boxes_bar(
        self,
        config: &CharacterControllerConfig,
        from: WorldPos,
        to: WorldPos,
        heights: [f64; 2],
    ) -> bool {
        let height = stance_height(config, CharacterStance::Standing);
        let across = WorldVec::new(to.x - from.x, 0.0, to.z - from.z);
        let capsules = heights.map(|feet| {
            let start = standing_center(config, height, WorldPos::new(from.x, feet, from.z));
            capsule_at(start, height, config.shape.radius)
        });
        // What a box takes of the ways and heights is convex: one that is in
        // the way of the lowest and of the highest leaves no way between.
        let bars = |solid: &SolidBox| {
            capsules
                .iter()
                .all(|capsule| solid.is_met(*capsule, across))
        };
        self.boxes.iter().any(bars)
    }

    /// The first thing a capsule meets on its way.
    pub fn cast(
        self,
        capsule: CharacterCapsule,
        translation: WorldVec,
        skin: f64,
    ) -> Result<Option<CharacterCapsuleCastHit>, CharacterControllerError> {
        let mut stats = CharacterCollisionQueryStats::default();
        cast_world(self.surfaces(), capsule, translation, skin, &mut stats)
    }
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
pub fn character_edge_outcome<'a>(
    ground: impl Into<CharacterGround<'a>>,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
) -> Result<CharacterEdgeOutcome, CharacterControllerError> {
    edge_outcome(
        ground.into().surfaces(),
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
pub fn character_edge_outcome_between_clear_supports<'a>(
    ground: impl Into<CharacterGround<'a>>,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
) -> Result<CharacterEdgeOutcome, CharacterControllerError> {
    edge_outcome(
        ground.into().surfaces(),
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
    surfaces: Surfaces<'_>,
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
        if overlap_world(surfaces, capsule(start), &mut stats)?.is_some() {
            return Ok(CharacterEdgeOutcome::StartOverlap);
        }
        if overlap_world(surfaces, capsule(end), &mut stats)?.is_some() {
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
            if follow_ground(
                surfaces,
                &capsule,
                start,
                end,
                config,
                maximum_drop,
                &mut stats,
            )? {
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
    // rise-forward-drop solver would reject. That solver refuses a tread within
    // the skin of the capsule's foot, itself a skin over its support, as no
    // higher one. So a rise of less than both is walked: level floor (mesh
    // floors differ by float noise between columns), or the last of a riser
    // whose edge the body rests on.
    let level_or_down =
        end_support.y <= start_support.y + tolerance + f64::from(config.shape.contact_skin);
    if level_or_down
        && !is_met(
            surfaces,
            capsule(start),
            WorldVec::new(translation.x, translation.y.max(0.0), translation.z),
            &mut stats,
        )?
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
        let landed = cast_world(surfaces, capsule(horizontal_end), descent, 0.0, &mut stats)?
            .is_none_or(|hit| hit.time_of_impact >= 1.0 - nudge);
        return Ok(if landed {
            CharacterEdgeOutcome::Traversable
        } else {
            CharacterEdgeOutcome::DescentBlocked
        });
    }

    // What is in the way of all that the step and the walk would have in
    // common, however high or low the ground leads, is a wall to them.
    if let (true, Some(near)) = (level_or_down, surfaces.near) {
        let near = near.collision(surfaces.projection);
        let skin = f64::from(config.shape.contact_skin);
        let slope = run * f64::from(config.surface.maximum_slope_radians).tan();
        let climb = slope.max(f64::from(config.surface.maximum_step_height)) + 2.0 * skin;
        let body = capsule(start);
        let left = 2.0 * body.half_height - climb - slope;
        let across = WorldVec::new(translation.x, 0.0, translation.z);
        let common = CharacterCapsule {
            center: WorldPos::new(
                start.x,
                start.y - body.half_height + climb + left * 0.5,
                start.z,
            ),
            half_height: left * 0.5,
            radius: body.radius,
        };
        if left >= 0.0 && near.meets(common, across) == Some(true) {
            return Ok(CharacterEdgeOutcome::HorizontalSweepBlocked);
        }
    }

    // A direct capsule sweep correctly rejects a wall, but an ordinary
    // character is allowed to convert that contact into the bounded
    // rise-forward-drop maneuver below. Reuse that exact solver path so a
    // navigation edge cannot claim a step that normal controls cannot take.
    let horizontal = Vec3::new(translation.x as f32, 0.0, translation.z as f32);
    let (landing, _) = try_step(surfaces, start, &capsule, horizontal, config, &mut stats)?;
    // Beside a riser the step lands level with its tread, and the capsule then
    // settles to where it rests against the edge. Settling no farther than its
    // cylinder is long, it passes only through where it landed and rests.
    let settles = 2.0 * capsule(end).half_height;
    let landed = landing.is_some_and(|landing| {
        (landing.center.x - end.x).abs() <= tolerance
            && (-tolerance..=settles.max(tolerance)).contains(&(landing.center.y - end.y))
            && (landing.center.z - end.z).abs() <= tolerance
    });
    if landed && !over_step {
        return Ok(CharacterEdgeOutcome::Traversable);
    }
    // A bump on a rough floor blocks the straight sweep of a level move as a
    // riser would, yet the controller walks over it as it walks a slope.
    if slope_grade
        && follow_ground(
            surfaces,
            &capsule,
            start,
            end,
            config,
            maximum_drop,
            &mut stats,
        )?
    {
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
pub fn character_jump_outcome<'a>(
    ground: impl Into<CharacterGround<'a>>,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
) -> Result<CharacterJumpOutcome, CharacterControllerError> {
    character_jump_plan(ground, config, start_support, end_support, maximum_drop)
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
pub fn character_jump_plan<'a>(
    ground: impl Into<CharacterGround<'a>>,
    config: &CharacterControllerConfig,
    start_support: WorldPos,
    end_support: WorldPos,
    maximum_drop: f64,
) -> Result<CharacterJumpPlan, CharacterControllerError> {
    let surfaces = ground.into().surfaces();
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
    if overlap_world(surfaces, capsule(start), &mut stats)?.is_some() {
        return Ok(CharacterJumpPlan::refused(
            CharacterJumpOutcome::StartOverlap,
        ));
    }
    if overlap_world(surfaces, capsule(end), &mut stats)?.is_some() {
        return Ok(CharacterJumpPlan::refused(CharacterJumpOutcome::EndOverlap));
    }
    if cast_world(
        surfaces,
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
            if let Some(hit) = cast_world(surfaces, capsule(from), sweep, 0.0, &mut stats)? {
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
                if let Some(hit) = cast_world(surfaces, capsule(below), sweep, skin, &mut stats)? {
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
                surfaces,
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

/// Follow the ground from `start` to `end` (centres) as the controller does:
/// level where nothing is in the way, up what it meets where that is no
/// steeper than the maximum slope there, and else by the step manoeuvre. It
/// goes as far as the capsule is wide at a time, and where something is in the
/// way of that a short way, no higher than that takes. So a body gets over a
/// sill under a lintel, and over nothing that the controller stops at. Where it
/// goes down more steeply than a slope, that is a drop, and none may be higher
/// than a step or `maximum_drop`.
fn follow_ground(
    surfaces: Surfaces<'_>,
    capsule: &impl Fn(WorldPos) -> CharacterCapsule,
    start: WorldPos,
    end: WorldPos,
    config: &CharacterControllerConfig,
    maximum_drop: f64,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<bool, CharacterControllerError> {
    const MAXIMUM_MOVES: f64 = 64.0;
    let skin = f64::from(config.shape.contact_skin);
    let radius = f64::from(config.shape.radius);
    let slope = f64::from(config.surface.maximum_slope_radians).tan();
    let drop = maximum_drop.min(f64::from(config.surface.maximum_step_height));
    let run = (end.x - start.x).hypot(end.z - start.z);
    let short = (radius * 0.5).max(run / MAXIMUM_MOVES);
    let along = |way: f64, rise: f64| {
        let part = way / run;
        WorldVec::new((end.x - start.x) * part, rise, (end.z - start.z) * part)
    };
    let climb = |way: f64| way * slope + skin;
    // How far the ground may go down in a move. At a slope's foot what the
    // capsule rests on is lower by its curve too.
    let curve = radius * (1.0 - f64::from(config.surface.maximum_slope_radians).cos());
    let fall = drop.max(short * slope + curve) + 2.0 * skin;
    let mut center = start;
    // The height of the last ground that held it.
    let mut held = start.y - capsule(start).half_height - radius - skin;
    let mut left = run;
    while left > skin {
        let (long, short) = (left.min(4.0 * short), left.min(short));
        let met = cast_world(surfaces, capsule(center), along(long, 0.0), 0.0, stats)?;
        let near = met.is_some_and(|met| met.time_of_impact * long < short);
        // How far and how high it may go, the first that is clear.
        let moves = match met {
            None => [(long, 0.0), (short, climb(short)), (short, climb(short))],
            Some(met) if standable(vec3_from_world(met.normal)?, config) => {
                let grade = met.normal.x.hypot(met.normal.z) / met.normal.y;
                let needed = if near { short * grade + skin } else { 0.0 };
                [(long, climb(long)), (short, needed), (short, climb(short))]
            }
            Some(met) if !near => {
                let up_to = (met.time_of_impact * long - skin).clamp(short * 0.5, short);
                [(up_to, 0.0), (short, climb(short)), (short, climb(short))]
            }
            Some(_) => {
                let across = along(short, 0.0);
                let across = Vec3::new(across.x as f32, 0.0, across.z as f32);
                match try_step(surfaces, center, capsule, across, config, stats)?.0 {
                    Some(landing) => {
                        center = landing.center;
                        held = f64::from(landing.support.point.y);
                    }
                    None => return Ok(false),
                }
                left -= short;
                continue;
            }
        };
        let mut landed = false;
        for (way, rise) in moves {
            let onward = along(way, rise);
            if rise > 0.0 && is_met(surfaces, capsule(center), onward, stats)? {
                continue;
            }
            let over = add_world(center, onward);
            let down = WorldVec::new(0.0, -rise - climb(way) - fall, 0.0);
            let Some(ground) = cast_world(surfaces, capsule(over), down, 0.0, stats)? else {
                return Ok(false);
            };
            // A level move may graze the ground it goes along.
            if ground.start_solid {
                continue;
            }
            // What it went up onto holds it, unless it slides on down as it
            // leaves. What is steep below a level move is met by the next.
            let normal = ground.normal;
            let leaves = normal.x * onward.x + normal.z * onward.z > 0.0;
            let holds = standable(vec3_from_world(normal)?, config);
            if rise > 0.0 && !leaves && !holds || held - ground.point.y > fall {
                continue;
            }
            if holds {
                held = ground.point.y;
            }
            let down = WorldVec::new(0.0, down.y * ground.time_of_impact + skin, 0.0);
            center = add_world(over, down);
            left -= way;
            landed = true;
            break;
        }
        if !landed {
            return Ok(false);
        }
    }
    Ok((center.y - end.y).abs() <= climb(short) + skin)
}

impl CharacterControllerService {
    pub fn readout(&self) -> Option<CharacterControllerReadout> {
        self.last_readout
    }

    /// Solve one step. Nothing is retained: the receipt carries the accepted
    /// position and motion for the caller to keep.
    ///
    /// The caller resolves each mesh instance from the scene and poses its
    /// entity.
    pub fn step(
        &mut self,
        scene: &VoxelCollisionScene,
        config: &CharacterControllerConfig,
        subject: CharacterStepSubject,
        command: CharacterControllerCommand,
        surroundings: CharacterSurroundings<'_>,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        let config_perceived = self.admit_config(config)?;
        let mut solution = self.solve(scene, config, subject, command, surroundings)?;
        solution.perceived.config = config_perceived;
        solution.perceived.mesh_motion = mesh_motion_perceived(surroundings.mesh_instances);
        let touches = std::mem::take(&mut solution.touches);
        let mut receipt = self.finish(solution)?;
        receipt.touches = surroundings
            .dynamics
            .map_or_else(Vec::new, |dynamics| touches.told(dynamics.solver, config));
        Ok(receipt)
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
        scene: &VoxelCollisionScene,
        config: &CharacterControllerConfig,
        subject: CharacterStepSubject,
        command: CharacterControllerCommand,
        surroundings: CharacterSurroundings<'_>,
    ) -> Result<CharacterStepSolution, CharacterControllerError> {
        let (command, perceived) = admit_command(command)?;
        let (count, seconds) = solver_steps(command.step_seconds);
        let whole = capsule_at(
            vec3_f64(subject.position),
            stance_height(config, subject.motion.stance),
            config.shape.radius,
        );
        // As far as the solver may take it, and as the queries look past that.
        let reach = config.solver.maximum_displacement_per_step * count as f32
            + config.surface.maximum_step_height
            + config.surface.floor_snap_distance
            + config.recovery.maximum_distance;
        let bodies = surroundings.dynamics.map_or_else(Vec::new, |dynamics| {
            dynamics.solver.character_bodies(
                whole,
                f64::from(reach),
                f64::from(command.step_seconds),
                command.movement.rail_body,
                dynamics.filter,
                dynamics.solid_mass,
            )
        });
        let environment = StepEnvironment {
            bodies: &bodies,
            surroundings: CharacterSurroundings {
                obstacles: &surroundings.effective_obstacles(),
                ..surroundings
            },
            world_hash: collision_world_hash(scene, surroundings.mesh_instances),
        };
        let first = CharacterControllerCommand {
            step_seconds: seconds,
            ..command
        };
        let mut solution = self.solve_step(
            scene,
            config,
            subject,
            first,
            Carry::For(command.step_seconds),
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
                position: solution.position_after,
                motion: solution.motion_after,
            };
            let carry = Carry::Over(solution.carried);
            let next = self.solve_step(scene, config, subject, rest, carry, &environment)?;
            last_tether = next.tether;
            solution = solution.then(next, config);
        }
        note_passed(
            &mut solution.touches,
            &bodies,
            whole,
            solution.position_after - solution.position_before,
            command.step_seconds,
            &mut solution.collision_query_stats,
        )?;
        solution.perceived = perceived;
        Ok(solution)
    }

    /// Solves one sub-step.
    fn solve_step(
        &self,
        scene: &VoxelCollisionScene,
        config: &CharacterControllerConfig,
        subject: CharacterStepSubject,
        command: CharacterControllerCommand,
        carry: Carry,
        environment: &StepEnvironment<'_>,
    ) -> Result<CharacterStepSolution, CharacterControllerError> {
        let bodies = environment.bodies;
        let mut solid: Vec<_> = bodies.iter().filter(|body| body.solid).collect();
        let bodiless = Surfaces {
            obstacles: environment.surroundings.obstacles,
            ..Surfaces::of(&scene.projection)
        };
        let mut surfaces = Surfaces {
            bodies: &solid,
            ..bodiless
        };
        let mut touches = Touches::default();
        let world_hash = environment.world_hash;
        let position_before = subject.position;
        let motion_before = subject.motion;
        let dt = command.step_seconds;
        let mut motion = motion_before;
        // The scene says where an entity's mesh is. It says nothing of a body.
        let scene_changed =
            motion.collision_world_hash != 0 && motion.collision_world_hash != world_hash;
        if scene_changed && motion.support_entity.is_some() {
            clear_support(&mut motion);
        }
        if motion.grounded && supporter(&motion).is_none() {
            motion.support_point_velocity = Vec3::ZERO;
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
        let mut center = vec3_f64(position_before);
        let mut query_stats = CharacterCollisionQueryStats::default();
        let (mut platform, mut carried) = match carry {
            Carry::For(seconds) => {
                let platform = apply_platform_carry(
                    &environment.surroundings,
                    &scene.projection,
                    &mut motion,
                    &mut center,
                    seconds,
                    config,
                    &mut query_stats,
                )?;
                let whole = platform.is_some_and(|fact| !fact.departed);
                let left_at = Vec3::ZERO;
                (platform, Carried { whole, left_at })
            }
            Carry::Over(carried) => (None, carried),
        };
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
                && overlap_world(surfaces, candidate, &mut query_stats)?.is_some()
            {
                stance_blocked = true;
            } else {
                // Its feet stay where they are, and so does where it was held.
                motion.fall_origin_y += (new_height - old_height) * 0.5;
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
        let mut start = Recovery {
            center,
            seconds: match carry {
                Carry::For(seconds) => seconds.max(dt),
                Carry::Over(_) => dt,
            },
            velocity: motion.velocity(),
        };
        let mut attempts = 0;
        loop {
            let recovered = recover(
                surfaces,
                bodies,
                start,
                &capsule,
                dt,
                config,
                &mut touches,
                &mut query_stats,
            )?;
            recovery_passes = recovery_passes.saturating_add(recovered.passes);
            blocks.extend(std::iter::repeat_n(
                CharacterBlockKind::StartSolid,
                recovered.passes.into(),
            ));
            let Some(depth) = recovered.left else {
                center = recovered.center;
                recovery_distance += recovered.distance;
                break;
            };
            // There is no room beside the bodies it is in: they go through it
            // this step, and it stays where it was. In a heap of them all do.
            let buried = attempts == ATTEMPTS_AMONG_BODIES;
            attempts += 1;
            let stuck = solid
                .iter()
                .map(|body| body.id)
                .filter(|&body| buried || touches.has(body))
                .collect::<Vec<_>>();
            if stuck.is_empty() {
                if platform.is_some() && depth > config.platform.crush_tolerance {
                    return Err(CharacterControllerError::PlatformCrush {
                        depth,
                        tolerance: config.platform.crush_tolerance,
                    });
                }
                return Err(CharacterControllerError::UnresolvedPenetration { depth });
            }
            for &body in &stuck {
                touches.crush(body);
            }
            solid = solid
                .iter()
                .filter(|body| !stuck.contains(&body.id))
                .copied()
                .collect();
            surfaces = Surfaces {
                bodies: &solid,
                ..bodiless
            };
            if let Some(CharacterPlatformFact {
                support: CharacterSupporter::Body(_),
                carried_displacement,
                ..
            }) = &mut platform
            {
                start.center = add_world(start.center, vec3_world(*carried_displacement * -1.0));
                *carried_displacement = Vec3::ZERO;
            }
        }

        let local_anchor = command
            .tether
            .map_or(motion.tether_local_anchor, |request| request.local_anchor);
        let mut tether = CharacterTetherSolve::prepare(
            &mut motion,
            command.tether,
            vec3_from_pos(center)?,
            local_anchor,
            dt,
            config.external_motion.authored_mass,
            config.external_motion.maximum_dynamic_impulse,
        )?;
        if tether.fact.attached && !motion.grounded {
            // Existing external motion is the inertial lane. Planar control is
            // an acceleration contribution while attached, not a replacement
            // or planar speed clamp on swing momentum.
            motion.external_velocity =
                motion.external_velocity + motion.controlled_velocity + brought(&motion);
            motion.controlled_velocity = Vec3::ZERO;
            // The rope has a say in all of it, so none of it is a support's.
            if supporter(&motion).is_none() {
                motion.support_point_velocity = Vec3::ZERO;
            }
        }
        let input = normalized_intent(command.planar_intent);
        let wish_velocity = wish_velocity(input, command.heading_yaw_radians, &config.ground);
        let mut controlled = motion.controlled_velocity;
        let rail = command.movement.rail_body.map(|body| {
            let support = CharacterSupporter::Body(body);
            (body, environment.surroundings.pose(support))
        });
        let request = match rail {
            Some((_, Some(pose))) => command.movement.on(pose),
            // There is nothing to hold on to where a body is gone.
            Some((_, None)) => crate::CharacterMovementRequest::default(),
            None => command.movement,
        };
        let movement = request.observe(vec3_from_pos(center)?, height);
        let free_mode = movement.mode != crate::CharacterMovementMode::Walking;
        // The body whose rail it climbs.
        let holds = rail
            .filter(|_| movement.climb_attached)
            .and_then(|(id, _)| bodies.iter().find(|body| body.id == id));
        if free_mode {
            // Water and wings slow down what it brings from a support. A rail
            // is where it is, whatever it came with.
            if movement.mode != crate::CharacterMovementMode::Climbing {
                if supporter(&motion).is_some() {
                    carried.leave(&mut motion, config);
                    if let Some(fact) = &mut platform {
                        fact.departed = true;
                    }
                }
                controlled = controlled + motion.support_point_velocity;
            }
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
            controlled = request.velocity(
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
            let stands = motion.grounded || motion.coyote_remaining > 0.0;
            let jump_speed = if stands {
                config.vertical.jump_speed
            } else if motion.wedged {
                wedged_jump_speed(center.y as f32 - motion.fall_origin_y, config)
            } else {
                0.0
            };
            let jump_available = stands || jump_speed > 0.0;
            let jump_requested = motion.jump_buffer_remaining > 0.0
                || (config.jump.held_input_retriggers && command.jump_held);
            if jump_available && jump_requested && motion.landing_lockout_remaining <= 0.0 {
                if supporter(&motion).is_some() {
                    carried.leave(&mut motion, config);
                    if let Some(fact) = &mut platform {
                        fact.departed = true;
                    }
                }
                controlled.y = jump_speed;
                motion.jump_buffer_remaining = 0.0;
                motion.coyote_remaining = 0.0;
                motion.grounded = false;
                motion.wedged = false;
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
            if supporter(&motion).is_none() {
                motion.support_point_velocity = Vec3::ZERO;
            }
        }
        motion.external_velocity = decayed(motion.external_velocity, config, dt);
        if supporter(&motion).is_none() {
            motion.support_point_velocity = decayed(motion.support_point_velocity, config, dt);
        }
        // What moves it that is not its own doing.
        let given = motion.external_velocity + brought(&motion);
        let total_velocity = tether.constrain_velocity(vec3_from_pos(center)?, controlled + given);
        // The support it left moved it for all of this command already.
        let moved = match supporter(&motion) {
            Some(_) => Vec3::ZERO,
            None => carried.left_at,
        };
        let mut requested = (total_velocity - moved) * dt;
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
        let was_grounded = motion.grounded;
        let (aboard, rides) = match holds {
            Some(body) => (Some(body.id), vec3_from_world(body.velocity_at(center))?),
            None if supporter(&motion).is_some() => {
                (motion.support_body, motion.support_point_velocity)
            }
            None => (None, moved),
        };
        let solve = move_and_slide(MoveSolveInput {
            surfaces,
            bodies,
            touches: &mut touches,
            seconds: dt,
            center,
            capsule: &capsule,
            requested,
            velocity: total_velocity,
            rides,
            aboard,
            may_step: motion.grounded,
            // Only where it walks: what slides it down its faces would take it up
            // onto the rim by itself, again and again.
            steps_out: motion.wedged && !free_mode && wish_velocity != Vec3::ZERO,
            config,
            query_stats: &mut query_stats,
        })?;
        cast_count = cast_count.saturating_add(solve.casts);
        center = solve.center;
        blocks.extend(solve.blocks);
        controlled = solve.velocity - given;
        let contacts = solve.contacts;
        let step = solve.step;
        let wedged = solve.wedged;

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
        // Tethered airborne momentum is outside the controlled velocity. Snapping
        // from only the controlled gravity contribution would pull an ascending
        // character back onto the floor, then turn each rope correction into
        // another launch impulse.
        let floor_probe_vertical_speed = if tether.fact.attached {
            controlled.y + given.y
        } else {
            controlled.y
        };
        let snaps = !free_mode
            && floor_probe_vertical_speed <= 0.0
            && floor_probe_vertical_speed.abs() <= config.surface.floor_snap_speed_limit
            && ground.is_none()
            && config.surface.floor_snap_distance > 0.0;
        // What a body that comes down out of the air has met and walks at.
        let edge = contacts.iter().rev().find(|contact| {
            contact.kind == CharacterContactKind::SteepSlope
                && wish_velocity.dot(contact.normal) < 0.0
        });
        if let Some(edge) = edge.filter(|_| {
            let queries = cast_count.saturating_add(EDGE_CASTS);
            snaps && !was_grounded && queries <= config.solver.maximum_queries_per_step
        }) {
            let (support, casts) =
                held_by_edge(surfaces, capsule(center), edge, config, &mut query_stats)?;
            cast_count += casts;
            if support.is_some() {
                controlled.y = if tether.fact.attached { -given.y } else { 0.0 };
                ground = support;
                floor_probe = Some(CharacterFloorProbeFact {
                    rejected_hit: Some(*edge),
                    accepted_support: support,
                });
            }
        }
        if snaps && ground.is_none() && cast_count < config.solver.maximum_queries_per_step {
            cast_count = cast_count.saturating_add(1);
            let broad_hit = cast_world(
                surfaces,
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
                        controlled.y = if tether.fact.attached { -given.y } else { 0.0 };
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
                            surfaces,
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
                                let (snapped_center, casts) = lowered(
                                    surfaces,
                                    center,
                                    &capsule,
                                    snap,
                                    wish_velocity,
                                    config.solver.maximum_queries_per_step - cast_count,
                                    config,
                                    &mut query_stats,
                                )?;
                                cast_count = cast_count.saturating_add(casts);
                                if tether.admits_floor_snap(vec3_from_pos(snapped_center)?) {
                                    let snap = finite_f32(center.y - snapped_center.y)?;
                                    center = snapped_center;
                                    controlled.y =
                                        if tether.fact.attached { -given.y } else { 0.0 };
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
                surfaces,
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
            controlled = tether.accept_correction(accepted, controlled + given) - given;
            if accepted.y > config.recovery.normal_nudge {
                ground = None;
            }
        }
        if free_mode {
            ground = None;
        }
        motion.grounded = ground.is_some();
        motion.wedged = wedged && !motion.grounded && !free_mode;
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
        if let Some((ground, body)) = ground
            .as_ref()
            .and_then(|ground| Some((ground, body_of(bodies, ground.source)?)))
        {
            // What it lands on within the reach of its floor probe, no move met.
            if !was_grounded && !touches.has(body.id) {
                touches.note(
                    body,
                    CharacterBodyTouchKind::Met,
                    vec3_f64(ground.point),
                    vec3_world(ground.normal),
                    total_velocity,
                    0.0,
                );
            }
            // Sideways: up and down it only follows its floor.
            let over = Vec3::new(controlled.x, 0.0, controlled.z);
            let rests = motion_before.support_body == Some(body.id) && stands_still(over);
            touches.stand(body, ground.point, ground.normal, rests, dt);
        }
        let in_the_air = brought(&motion);
        if let Some(body) = holds {
            let hand = vec3_from_pos(center)?;
            let rests = motion_before.support_body == Some(body.id) && stands_still(controlled);
            touches.stand(body, hand, Vec3::new(0.0, 1.0, 0.0), rests, dt);
            let velocity = vec3_from_world(body.velocity_at(center))?;
            let (_, pose) = rail.expect("a rail's body holds it");
            let pose = pose.expect("a rail's body is somewhere");
            motion.held_by(CharacterSupporter::Body(body.id), pose, hand, velocity);
        } else {
            update_platform_support(
                &environment.surroundings,
                bodies,
                &mut motion,
                &ground,
                &mut platform,
                &mut carried,
                config,
            )?;
        }
        if motion.grounded {
            // What it brings from the support it left is over: what it has of
            // that over the ground it came to is its own, for the ground's
            // friction. A knock goes on by its own decay.
            if supporter(&motion).is_none() {
                motion.support_point_velocity = Vec3::ZERO;
            }
            if in_the_air != Vec3::ZERO {
                let own = in_the_air - motion.support_point_velocity;
                controlled = controlled + Vec3::new(own.x, 0.0, own.z);
            }
        }
        let accepted_velocity = tether.finish(
            vec3_from_pos(center)?,
            controlled + motion.external_velocity + brought(&motion),
            &mut motion,
        );
        if tether.fact.attached && !motion.grounded {
            motion.external_velocity = accepted_velocity;
            controlled = Vec3::ZERO;
            if supporter(&motion).is_none() {
                motion.support_point_velocity = Vec3::ZERO;
            }
        } else if tether.fact.attached {
            // Landing hands accepted momentum back to ordinary ground control,
            // so friction/braking continue to apply while the rope is slack.
            controlled = accepted_velocity;
            motion.external_velocity = Vec3::ZERO;
        } else {
            controlled = accepted_velocity - motion.external_velocity - brought(&motion);
        }
        motion.controlled_velocity = controlled;
        if center.y as f32 > motion.peak_y {
            motion.peak_y = center.y as f32;
        }
        if motion.grounded {
            motion.fall_origin_y = center.y as f32;
            motion.peak_y = center.y as f32;
        }
        if motion.wedged {
            let above = center.y as f32 - motion.fall_origin_y;
            let jump = config.vertical.jump_speed * config.vertical.jump_speed;
            // Well above where a jump goes, something else has brought it here.
            // A game may let it jump less high crouched, so that says nothing.
            let brought = motion.stance == CharacterStance::Standing
                && 2.0 * config.vertical.gravity * above > BROUGHT_HIGHER * jump;
            if above < 0.0 || brought {
                motion.fall_origin_y = center.y as f32;
            }
        }
        let position_after = vec3_from_pos(center)?;
        Ok(CharacterStepSolution {
            movement: request.observe(position_after, height),
            tether: tether.fact,
            position_before,
            position_after,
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
            touches,
            cast_count,
            collision_query_stats: query_stats,
            recovery_passes,
            recovery_distance,
            carried,
            perceived: CharacterRequestPerception::default(),
        })
    }

    fn finish(
        &mut self,
        solution: CharacterStepSolution,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(CharacterControllerError::GenerationExhausted)?;
        let displacement = solution.position_after - solution.position_before;
        self.last_readout = Some(CharacterControllerReadout {
            generation: self.generation,
            command_sequence: solution.motion_after.last_command_sequence,
            grounded: solution.motion_after.grounded,
            contact_count: solution.contacts.len(),
            collision_world_hash: solution.motion_after.collision_world_hash,
        });
        Ok(CharacterControllerReceipt {
            movement: solution.movement,
            tether: solution.tether,
            generation: self.generation,
            command_sequence: solution.motion_after.last_command_sequence,
            position_before: solution.position_before,
            position_after: solution.position_after,
            motion_before: solution.motion_before,
            motion_after: solution.motion_after,
            wish_velocity: solution.wish_velocity,
            displacement,
            ground: solution.ground,
            floor_probe: solution.floor_probe,
            contacts: solution.contacts,
            blocks: solution.blocks,
            stance: solution.stance,
            step: solution.step,
            platform: solution.platform,
            touches: Vec::new(),
            cast_count: solution.cast_count,
            collision_query_stats: solution.collision_query_stats,
            recovery_passes: solution.recovery_passes,
            recovery_distance: solution.recovery_distance,
            perceived: solution.perceived,
        })
    }
}

/// What a moving support does for one sub-step.
#[derive(Clone, Copy)]
enum Carry {
    /// It carries the character for the whole command, in seconds, on the
    /// command's first sub-step.
    For(f32),
    /// The later sub-steps see a support that has not moved.
    Over(Carried),
}

/// What a support did for one command.
#[derive(Clone, Copy)]
struct Carried {
    /// It moved the character for the whole command.
    whole: bool,
    /// How fast it did, where the character left it since: a velocity it has
    /// covered already.
    left_at: Vec3,
}

impl Carried {
    fn leave(&mut self, motion: &mut CharacterMotion, config: &CharacterControllerConfig) {
        leave_support(motion, config);
        if self.whole {
            self.left_at = motion.support_point_velocity;
        }
    }
}

/// The world one command's sub-steps all read.
struct StepEnvironment<'a> {
    /// The colliders of Dynamics bodies anywhere near.
    bodies: &'a [CharacterBody<'a>],
    /// With only the obstacles a step collides with.
    surroundings: CharacterSurroundings<'a>,
    world_hash: u64,
}

struct MoveSolveInput<'a, F> {
    surfaces: Surfaces<'a>,
    bodies: &'a [CharacterBody<'a>],
    touches: &'a mut Touches,
    seconds: f32,
    center: WorldPos,
    capsule: &'a F,
    requested: Vec3,
    velocity: Vec3,
    /// What its support adds to that, seen from the world.
    rides: Vec3,
    /// The body that holds it up. What it does to that from there, its feet or
    /// hands undo.
    aboard: Option<DynamicsBodyId>,
    may_step: bool,
    /// Steep faces hold it, and it may step up from there.
    steps_out: bool,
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
    /// It was to go down, and the steep faces it met left it no way.
    wedged: bool,
}

/// How many skins aside a move may look ahead from: further off it would see
/// past what is in its way. Between faces some 40 degrees apart it is that many.
const LONGEST_ASIDE: f64 = 3.0;
/// How many times as far as it is deep a body is moved out of what it is in.
/// Between two faces less than ten degrees apart the way is longer.
const LONGEST_WAY_OUT: f64 = 12.0;

fn move_and_slide<F>(
    input: MoveSolveInput<'_, F>,
) -> Result<MoveSolveOutput, CharacterControllerError>
where
    F: Fn(WorldPos) -> CharacterCapsule,
{
    let MoveSolveInput {
        surfaces,
        bodies,
        touches,
        seconds,
        mut center,
        capsule,
        requested,
        mut velocity,
        rides,
        aboard,
        may_step,
        steps_out,
        config,
        query_stats,
    } = input;
    let mut remaining = requested;
    let mut moving = requested * (1.0 / seconds);
    let mut contacts: Vec<CharacterContactFact> = Vec::new();
    let mut blocks = Vec::new();
    let mut casts = 0u16;
    let mut planes = Vec::new();
    // The faces themselves where `planes` has a steep one upright: a move that
    // is not led up a steep face must not lead into it either.
    let mut faces = Vec::new();
    let mut step_attempted = false;
    let mut query_offset = WorldVec::ZERO;
    let mut touched = Faces::default();
    let mut slim = 0.0;
    // Off everything it touches together: off one side of a groove alone leads
    // into the other. In a gap of just its own width nothing leads off both
    // sides: there it looks ahead a little slimmer, from where it is.
    let mut leave = |normal: WorldVec, query_offset: &mut WorldVec, slim: &mut f64| {
        let gap = f64::from(config.shape.contact_skin + config.recovery.normal_nudge);
        if let Some(way) = touched.way_out(normal, gap, LONGEST_ASIDE) {
            touched.moved(way);
            *query_offset = *query_offset + way;
        } else {
            *query_offset = WorldVec::ZERO;
            *slim = f64::from(config.recovery.unresolved_tolerance);
        }
    };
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
        let mut shape = capsule(add_world(center, query_offset));
        shape.radius -= slim;
        let skin = if slim > 0.0 {
            0.0
        } else {
            f64::from(config.shape.contact_skin)
        };
        let translation = vec3_world(remaining);
        let Some(hit) = cast_world(surfaces, shape, translation, skin, query_stats)? else {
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
            if slim > 0.0 {
                break;
            }
            leave(hit.normal, &mut query_offset, &mut slim);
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
        if (may_step || (steps_out && !step_attempted))
            && config.solver.maximum_step_attempts > 0
            && casts.saturating_add(STEP_CASTS) <= config.solver.maximum_queries_per_step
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
                surfaces,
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
                    wedged: false,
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
        if let Some(body) = body_of(bodies, hit.source) {
            // Walking up a body's slope turns it aside each step anew: that is
            // no blow.
            let walks = may_step && kind == CharacterContactKind::Ground;
            let walks = walks || aboard == Some(body.id);
            touches.note(
                body,
                CharacterBodyTouchKind::Met,
                hit.point,
                hit.normal,
                if walks {
                    vec3_from_world(body.velocity_at(hit.point))?
                } else {
                    moving + rides
                },
                0.0,
            );
        }
        if planes.len() < usize::from(config.solver.maximum_slide_planes)
            && !planes
                .iter()
                .any(|plane: &Vec3| plane.dot(solve_normal) > 0.999)
        {
            planes.push(solve_normal);
        }
        if faces.len() < usize::from(config.solver.maximum_slide_planes)
            && !faces.iter().any(|face: &Vec3| face.dot(normal) > 0.999)
        {
            faces.push(normal);
        }
        let remainder = remaining * (1.0 - toi);
        remaining = clip_against_planes(clip_against_planes(remainder, &planes), &faces);
        velocity = clip_against_planes(velocity, &planes);
        // Down one steep face it keeps its fall, which `steep_slide_speed`
        // rules. Wedged between several it has stopped.
        if velocity.y < 0.0 && clip_against_planes(velocity, &faces).y > -1.0e-4 {
            velocity.y = 0.0;
        }
        moving = clip_against_planes(moving, &planes);
        if hit.start_solid && slim == 0.0 {
            leave(hit.normal, &mut query_offset, &mut slim);
        }
    }
    let jammed = remaining.length_squared() > 1.0e-8
        && (center - start_center).length() < f64::from(config.recovery.normal_nudge);
    if remaining.length_squared() > 1.0e-8 {
        blocks.push(CharacterBlockKind::SolverBudget);
    }
    let down = Vec3::new(0.0, -1.0, 0.0);
    let no_way_down = !faces.is_empty() && clip_against_planes(down, &faces).y > -1.0e-4;
    let wedged = requested_start.y < 0.0 && (jammed || no_way_down);
    if wedged {
        velocity.y = velocity.y.max(0.0);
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
        wedged,
    })
}

/// How many times as high as a jump goes a wedged body must be to have come there
/// by something else. At just that height each hop would be a new beginning.
const BROUGHT_HIGHER: f32 = 1.1;

/// How fast a body held `above` the lowest place that has held it since it last
/// stood on the ground may jump: as fast as a jump from there would still be at
/// this height. So however often it hops from one hold to the next, it gets no
/// higher than by one jump.
fn wedged_jump_speed(above: f32, config: &CharacterControllerConfig) -> f32 {
    let vertical = &config.vertical;
    (vertical.jump_speed * vertical.jump_speed - 2.0 * vertical.gravity * above.max(0.0))
        .max(0.0)
        .sqrt()
}

/// Lowers a body towards a support that a narrower probe found `by` metres down:
/// along what is steep on the way, until it rests on something it can stand on.
/// The edge of a tread it walks onto holds it as well, or it would slide down
/// each step it has just gone up. Where it ends, and how many casts that took:
/// after `budget` of them it stays where it has got to.
#[allow(clippy::too_many_arguments)]
fn lowered(
    surfaces: Surfaces<'_>,
    mut center: WorldPos,
    capsule: &impl Fn(WorldPos) -> CharacterCapsule,
    by: f32,
    wish: Vec3,
    budget: u16,
    config: &CharacterControllerConfig,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<(WorldPos, u16), CharacterControllerError> {
    let mut remaining = Vec3::new(0.0, -by, 0.0);
    let mut planes = Vec::new();
    let mut casts = 0;
    let most = u16::from(config.solver.maximum_slide_planes).min(budget);
    while casts < most && remaining.length_squared() > 1.0e-10 {
        casts += 1;
        let translation = vec3_world(remaining);
        let Some(hit) = cast_world(surfaces, capsule(center), translation, 0.0, stats)? else {
            center = add_world(center, translation);
            break;
        };
        let normal = vec3_from_world(hit.normal)?;
        let length = remaining.length();
        let rests = standable(normal, config);
        // It rests a contact skin above the floor, as the broad probe leaves it.
        let clear = if rests {
            config.shape.contact_skin * length / -remaining.dot(normal).min(-1.0e-6)
        } else {
            CLEAR as f32
        };
        let share = (hit.time_of_impact - f64::from(clear / length)).max(0.0);
        center = add_world(center, scale_world(translation, share));
        if rests {
            break;
        }
        if wish.dot(normal) < 0.0 {
            if casts >= budget {
                break;
            }
            casts += 1;
            if is_tread_edge(surfaces, hit.point, normal, config, stats)? {
                break;
            }
        }
        planes.push(normal);
        remaining = clip_against_planes(remaining * (1.0 - share as f32), &planes);
    }
    Ok((center, casts))
}

/// The most casts `held_by_edge` takes.
const EDGE_CASTS: u16 = 2;

/// The floor under a body that met `edge`, if that is the edge of a tread and the
/// floor is within the snap: it stands there, held by the edge, and goes up next.
/// Lowered to the floor it would slip past the edge and be too low for the step.
/// And how many casts that took.
fn held_by_edge(
    surfaces: Surfaces<'_>,
    capsule: CharacterCapsule,
    edge: &CharacterContactFact,
    config: &CharacterControllerConfig,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<(Option<CharacterGroundFact>, u16), CharacterControllerError> {
    if !is_tread_edge(surfaces, vec3_f64(edge.point), edge.normal, config, stats)? {
        return Ok((None, 1));
    }
    let floor = cast_world(
        surfaces,
        bounded_support_probe(capsule, config),
        WorldVec::new(0.0, -f64::from(config.surface.floor_snap_distance), 0.0),
        f64::from(config.shape.contact_skin),
        stats,
    )?;
    let Some(floor) = floor else {
        return Ok((None, EDGE_CASTS));
    };
    let normal = vec3_from_world(floor.normal)?;
    let support = CharacterGroundFact {
        source: floor.source,
        point: vec3_from_pos(floor.point)?,
        normal,
        snapped_distance: 0.0,
    };
    Ok((standable(normal, config).then_some(support), EDGE_CASTS))
}

/// Whether there is ground to stand on just past what a body hit, no higher than
/// that: the edge of a tread rather than a face that goes on up.
fn is_tread_edge(
    surfaces: Surfaces<'_>,
    point: WorldPos,
    normal: Vec3,
    config: &CharacterControllerConfig,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<bool, CharacterControllerError> {
    let radius = f64::from(config.shape.radius) * TREAD_EDGE_PROBE_FRACTION;
    let level = Vec3::new(normal.x, 0.0, normal.z);
    let past = scale_world(
        vec3_world(level * (1.0 / level.length().max(1.0e-6))),
        -2.0 * radius,
    );
    let probe = CharacterCapsule {
        center: point + past + WorldVec::new(0.0, 5.0 * radius, 0.0),
        half_height: 0.0,
        radius,
    };
    let down = WorldVec::new(0.0, -6.0 * radius, 0.0);
    let tread = cast_world(surfaces, probe, down, 0.0, stats)?.filter(|tread| !tread.start_solid);
    Ok(match tread {
        Some(tread) => standable(vec3_from_world(tread.normal)?, config),
        None => false,
    })
}

struct StepLanding {
    center: WorldPos,
    rise: f32,
    support: CharacterContactFact,
}

/// How often a step's sweep forward is lowered under a ceiling ahead.
const STEP_LOWERINGS: u16 = 2;
/// The most casts a step takes: up, forward with each lowering, down, and three
/// for its tread.
const STEP_CASTS: u16 = 6 + STEP_LOWERINGS;

fn try_step(
    surfaces: Surfaces<'_>,
    start: WorldPos,
    capsule: &impl Fn(WorldPos) -> CharacterCapsule,
    requested: Vec3,
    config: &CharacterControllerConfig,
    query_stats: &mut CharacterCollisionQueryStats,
) -> Result<(Option<StepLanding>, u16), CharacterControllerError> {
    let mut casts = 0;
    let mut cast_step = |capsule, translation, skin| {
        casts += 1;
        cast_world(surfaces, capsule, translation, skin, query_stats)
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
    // A ceiling ahead, such as a lintel over a raised floor, can stop the
    // forward sweep at a lift the riser does not need. A contact on the upper
    // half of the raised capsule is that ceiling: sweep again with the
    // capsule's top clear of it by twice the skin. The capsule's straight side
    // meets a lintel's face anywhere above its edge, so the first contact may
    // not be the edge; the one after it, on the rounded top, is.
    let mut lowerings = 0;
    while let Some(blocked) = cast_step(capsule(raised), vec3_world(horizontal), forward_skin)? {
        if blocked.point.y <= raised.y || lowerings == STEP_LOWERINGS {
            return Ok((None, casts));
        }
        lowerings += 1;
        let raised_capsule = capsule(raised);
        let top = raised.y + raised_capsule.half_height + raised_capsule.radius;
        lift -= top - (blocked.point.y - 2.0 * f64::from(skin));
        if lift <= f64::from(departure) {
            return Ok((None, casts));
        }
        raised = add_world(start, WorldVec::new(0.0, lift, 0.0));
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
    let mut on_ramp = false;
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
        let mut tread = cast_step(
            tread_probe,
            WorldVec::new(0.0, -f64::from(downward_distance), 0.0),
            0.0,
        )?;
        // A tilted tread touches the probe off its centre, by the offset its
        // normal implies, but so does a rim, or the edge of a stair's next
        // step. The tread must also lie under the probe's centre: a thin probe
        // there meets its plane where the plane predicts. Where it does not,
        // the tread is what the thin probe meets.
        let nudge = f64::from(config.recovery.normal_nudge);
        if tread.is_none_or(|tread| {
            tread.start_solid
                || (tread.point.x - tread_probe.center.x).abs() > nudge
                || (tread.point.z - tread_probe.center.z).abs() > nudge
        }) {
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
            let predicted = tread.filter(|tread| !tread.start_solid).map(|tread| {
                tread.point.y
                    - (tread.normal.x * (under.point.x - tread.point.x)
                        + tread.normal.z * (under.point.z - tread.point.z))
                        / tread.normal.y
            });
            let apart = f64::from(config.shape.contact_skin) + centre.radius;
            if predicted.is_none_or(|predicted| (under.point.y - predicted).abs() > apart) {
                tread = Some(under);
            }
        }
        let Some(tread) = tread.filter(|tread| !tread.start_solid) else {
            return Ok((None, casts));
        };
        // A landing on a steep face is the riser's side, not a tread: a
        // reconstructed riser leans, so the sweep down meets it below the
        // edge. Its tread is then the face's top, at or above the contact.
        let landed_on_riser = !standable(vec3_from_world(landing.normal)?, config);
        let above = tread.point.y - landing.point.y;
        let level = f64::from(landing_height_tolerance);
        // Landed on a ramp's face, its tread is as much higher as that face
        // rises on the way there.
        let face = (landing.normal.x * (landing.point.x - tread.point.x)
            + landing.normal.z * (landing.point.z - tread.point.z))
            / landing.normal.y;
        on_ramp = !landed_on_riser && above > level && above <= face + level;
        let level_with_it = above >= -level && (landed_on_riser || above <= level);
        if !standable(vec3_from_world(tread.normal)?, config) || !(level_with_it || on_ramp) {
            return Ok((None, casts));
        }
        tread
    };
    // On a ramp's face it rests where it landed. Elsewhere it is level with its
    // tread.
    let (accepted_support, landed_y) = if on_ramp {
        let down = f64::from(downward_distance) * landing.time_of_impact;
        (landing, forward.y - down)
    } else {
        let feet = accepted_support.point.y + f64::from(config.shape.contact_skin);
        let offset = start_capsule.half_height + start_capsule.radius;
        (accepted_support, feet + offset)
    };
    let landed = WorldPos::new(forward.x, landed_y, forward.z);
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

/// What `planes` leave of a move: the nearest to it that enters none of them.
/// That is the move itself, or it slides along one plane, or, where every
/// such slide enters another, along the crease of two.
fn clip_against_planes(value: Vec3, planes: &[Vec3]) -> Vec3 {
    let entering = -1.0e-6 * value.length().max(1.0);
    let clear = |moved: &Vec3| planes.iter().all(|normal| moved.dot(*normal) >= entering);
    if clear(&value) {
        return value;
    }
    let slides = planes.iter().map(|normal| remove_inward(value, *normal));
    let creases = planes.iter().enumerate().flat_map(|(index, first)| {
        planes[..index].iter().filter_map(move |second| {
            let crease = first.cross(*second);
            let length = crease.length();
            (length > 1.0e-5).then(|| {
                let direction = crease * (1.0 / length);
                direction * value.dot(direction)
            })
        })
    });
    // Each is the move less what a plane or a crease takes, so the longest
    // left is the nearest.
    slides
        .chain(creases)
        .filter(clear)
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .unwrap_or(Vec3::ZERO)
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

/// All that a capsule is asked against.
#[derive(Clone, Copy)]
struct Surfaces<'a> {
    projection: &'a CollisionProjection,
    obstacles: &'a [CharacterObstacle],
    bodies: &'a [&'a CharacterBody<'a>],
    /// What the scene has where most is asked, if that is known.
    near: Option<&'a Surroundings>,
    /// What it has in a wider room, where the steps lead.
    around: Option<&'a Surroundings>,
}

impl<'a> Surfaces<'a> {
    /// The scene alone.
    fn of(projection: &'a CollisionProjection) -> Self {
        Self {
            projection,
            obstacles: &[],
            bodies: &[],
            near: None,
            around: None,
        }
    }
}

/// Whether a capsule meets anything on its way.
fn is_met(
    surfaces: Surfaces<'_>,
    capsule: CharacterCapsule,
    translation: WorldVec,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<bool, CharacterControllerError> {
    let near = surfaces.near.and_then(|near| {
        near.collision(surfaces.projection)
            .meets(capsule, translation)
    });
    let scene = match near {
        Some(meets) => Some(meets),
        None => (surfaces.projection).character_capsule_meets(capsule, translation)?,
    };
    Ok(match scene.filter(|_| surfaces.obstacles.is_empty()) {
        Some(true) => true,
        Some(false) => {
            let bodies = surfaces.bodies.iter().copied();
            cast_character_capsule_against_bodies(capsule, translation, 0.0, bodies, stats)?
                .is_some()
        }
        None => cast_world(surfaces, capsule, translation, 0.0, stats)?.is_some(),
    })
}

fn cast_world(
    surfaces: Surfaces<'_>,
    capsule: CharacterCapsule,
    translation: WorldVec,
    skin: f64,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<Option<CharacterCapsuleCastHit>, CharacterControllerError> {
    let around = (surfaces.around).map(|around| around.collision(surfaces.projection));
    let around = around.and_then(|around| around.cast(capsule, translation, skin));
    let (world, world_stats) = match around {
        Some(hit) => (hit, CharacterCollisionQueryStats::default()),
        None => {
            (surfaces.projection).cast_character_capsule_with_stats(capsule, translation, skin)?
        }
    };
    let (entities, obstacle_stats) = cast_character_capsule_against_obstacles_with_stats(
        capsule,
        translation,
        skin,
        surfaces.obstacles,
    )?;
    stats.saturating_add_assign(world_stats);
    stats.saturating_add_assign(obstacle_stats);
    let bodies = cast_character_capsule_against_bodies(
        capsule,
        translation,
        skin,
        surfaces.bodies.iter().copied(),
        stats,
    )?;
    // Of two as near, the scene's, then an obstacle's.
    Ok([world, entities, bodies]
        .into_iter()
        .flatten()
        .reduce(|best, hit| {
            if hit.time_of_impact < best.time_of_impact {
                hit
            } else {
                best
            }
        }))
}

fn overlap_world(
    surfaces: Surfaces<'_>,
    capsule: CharacterCapsule,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<Option<CharacterCapsuleOverlap>, CharacterControllerError> {
    let (world, world_stats) = surfaces
        .projection
        .character_capsule_overlap_with_stats(capsule)?;
    let (entities, obstacle_stats) =
        character_capsule_overlap_obstacles_with_stats(capsule, surfaces.obstacles)?;
    stats.saturating_add_assign(world_stats);
    stats.saturating_add_assign(obstacle_stats);
    let bodies = character_capsule_overlap_bodies(capsule, surfaces.bodies.iter().copied(), stats)?;
    Ok([world, entities, bodies]
        .into_iter()
        .flatten()
        .reduce(|best, hit| {
            if hit.penetration_depth > best.penetration_depth {
                hit
            } else {
                best
            }
        }))
}

/// Where a character is before it is moved out of what it is in, how long ago
/// that was elsewhere, and how the character was moving.
#[derive(Clone, Copy)]
struct Recovery {
    center: WorldPos,
    seconds: f32,
    velocity: Vec3,
}

struct Recovered {
    center: WorldPos,
    passes: u8,
    distance: f32,
    /// How deep it still is in something, if that is too deep.
    left: Option<f32>,
}

/// Move a character out of what it is in, out of several things together: out of
/// one alone may lead back into another. A body may move it as far as the body
/// itself came, but not through the scene.
#[allow(clippy::too_many_arguments)]
fn recover(
    surfaces: Surfaces<'_>,
    bodies: &[CharacterBody<'_>],
    start: Recovery,
    capsule: &impl Fn(WorldPos) -> CharacterCapsule,
    dt: f32,
    config: &CharacterControllerConfig,
    touches: &mut Touches,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<Recovered, CharacterControllerError> {
    let limits = &config.recovery;
    let mut center = start.center;
    let (mut passes, mut distance) = (0, 0.0);
    let mut farthest = limits.maximum_distance;
    let mut faces = Faces::default();
    for _ in 0..config.solver.maximum_recovery_passes {
        let Some(overlap) = overlap_world(surfaces, capsule(center), stats)? else {
            break;
        };
        passes += 1;
        let depth = overlap.penetration_depth + f64::from(limits.normal_nudge);
        // Where no way leads out of all of them, out of this one alone.
        let way = (faces.way_out(overlap.normal, depth, LONGEST_WAY_OUT))
            .unwrap_or_else(|| scale_world(overlap.normal, depth));
        let wanted = finite_f32(dot_world(way, way).sqrt())?;
        let mut fastest = limits.maximum_speed * dt;
        let body = body_of(bodies, overlap.source);
        if let Some(body) = body {
            touches.note(
                body,
                CharacterBodyTouchKind::Pushed,
                overlap.point,
                overlap.normal,
                start.velocity,
                overlap.penetration_depth,
            );
            let came = dot_world(body.velocity_at(overlap.point), overlap.normal).max(0.0) as f32
                * start.seconds;
            fastest += came;
            farthest += came;
        }
        let correction = wanted.min(fastest).min(farthest - distance);
        if correction <= 0.0 {
            break;
        }
        let moved = if body.is_some() {
            let out = scale_world(way, 1.0 / f64::from(wanted));
            pushed_out(surfaces, center, capsule, out, correction, stats)?
        } else {
            scale_world(way, f64::from(correction / wanted))
        };
        center = add_world(center, moved);
        distance += finite_f32(dot_world(moved, moved).sqrt())?;
        faces.moved(moved);
    }
    let left = match overlap_world(surfaces, capsule(center), stats)? {
        Some(overlap) => Some(finite_f32(overlap.penetration_depth)?)
            .filter(|&d| d > limits.unresolved_tolerance),
        None => None,
    };
    Ok(Recovered {
        center,
        passes,
        distance,
        left,
    })
}

/// The faces a character has moved off together, and how far it is still to go
/// along each one's normal: less than nothing where it is past that.
#[derive(Default)]
struct Faces(Vec<(WorldVec, f64)>);

impl Faces {
    /// The shortest way that leads `depth` out of one more face and back into
    /// none of these, if there is one no longer than `longest` times that.
    fn way_out(&mut self, normal: WorldVec, depth: f64, longest: f64) -> Option<WorldVec> {
        const PARALLEL: f64 = 1.0e-6;
        const CLOSE: f64 = 1.0e-9;
        let alone = scale_world(normal, depth);
        let mut shortest = None;
        let mut least = (longest * depth).powi(2);
        let mut offer = |way: WorldVec| {
            let length = dot_world(way, way);
            if length < least
                && (self.0.iter()).all(|&(other, left)| dot_world(way, other) >= left - CLOSE)
            {
                (shortest, least) = (Some(way), length);
            }
        };
        offer(alone);
        for (index, &(a, a_left)) in self.0.iter().enumerate() {
            // Along the edge between two faces.
            let lean = dot_world(normal, a);
            let opening = 1.0 - lean * lean;
            if opening > PARALLEL {
                offer(
                    scale_world(normal, (depth - lean * a_left) / opening)
                        + scale_world(a, (a_left - lean * depth) / opening),
                );
            }
            // To the corner of three.
            for &(b, b_left) in &self.0[..index] {
                let edge = cross_world(a, b);
                let volume = dot_world(normal, edge);
                if volume.abs() > PARALLEL {
                    let way = scale_world(edge, depth)
                        + scale_world(cross_world(b, normal), a_left)
                        + scale_world(cross_world(normal, a), b_left);
                    offer(scale_world(way, 1.0 / volume));
                }
            }
        }
        self.0.push((normal, depth));
        shortest
    }

    fn moved(&mut self, by: WorldVec) {
        for (normal, left) in &mut self.0 {
            *left -= dot_world(by, *normal);
        }
    }
}

/// How a body moves a character by `depth` along `out`: up to what stands there,
/// and then along that until it is as far out of the body.
fn pushed_out(
    surfaces: Surfaces<'_>,
    center: WorldPos,
    capsule: &impl Fn(WorldPos) -> CharacterCapsule,
    out: WorldVec,
    depth: f32,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<WorldVec, CharacterControllerError> {
    /// Along a surface this near square to the way out, it would be moved many
    /// times as far as the body is deep.
    const LEAST_LEVER: f64 = 0.2;
    let depth = f64::from(depth);
    let by = scale_world(out, depth);
    let (moved, stopped) = moved_in_scene(surfaces.projection, capsule(center), by, stats)?;
    let Some(wall) = stopped else {
        return Ok(moved);
    };
    let along = out - scale_world(wall, dot_world(out, wall));
    let lever = dot_world(along, along).sqrt();
    if lever < LEAST_LEVER {
        return Ok(moved);
    }
    // `along / lever` leads out of the body `lever` as fast as `out` does.
    let left = depth - dot_world(moved, out);
    let aside = scale_world(along, left / (lever * lever));
    let start = capsule(add_world(center, moved));
    let (aside, _) = moved_in_scene(surfaces.projection, start, aside, stats)?;
    Ok(moved + aside)
}

/// How far of `by` a capsule comes in the scene, and the normal of what stops it.
fn moved_in_scene(
    projection: &CollisionProjection,
    capsule: CharacterCapsule,
    by: WorldVec,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<(WorldVec, Option<WorldVec>), CharacterControllerError> {
    let (hit, cast) = projection.cast_character_capsule_with_stats(capsule, by, 0.0)?;
    stats.saturating_add_assign(cast);
    let Some(hit) = hit else {
        return Ok((by, None));
    };
    if hit.start_solid && dot_world(by, hit.normal) >= 0.0 {
        return Ok((by, None));
    }
    let length = dot_world(by, by).sqrt();
    let share = (hit.time_of_impact - CLEAR / length).max(0.0);
    Ok((scale_world(by, share), Some(hit.normal)))
}

fn supporter(motion: &CharacterMotion) -> Option<CharacterSupporter> {
    let entity = motion.support_entity.map(CharacterSupporter::Entity);
    entity.or(motion.support_body.map(CharacterSupporter::Body))
}

fn apply_platform_carry(
    surroundings: &CharacterSurroundings<'_>,
    projection: &CollisionProjection,
    motion: &mut CharacterMotion,
    center: &mut WorldPos,
    dt: f32,
    config: &CharacterControllerConfig,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<Option<CharacterPlatformFact>, CharacterControllerError> {
    let Some(support) = supporter(motion) else {
        return Ok(None);
    };
    let Some(current) = surroundings.pose(support) else {
        let fact = CharacterPlatformFact {
            support,
            carried_displacement: Vec3::ZERO,
            point_velocity: motion.support_point_velocity,
            departed: true,
        };
        leave_support(motion, config);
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
    let mut carry = translation_carry + rotation_carry;
    // A body goes where physics takes it, past walls its rider does not fit by.
    if matches!(support, CharacterSupporter::Body(_)) {
        let height = stance_height(config, motion.stance);
        let capsule = capsule_at(*center, height, config.shape.radius);
        let (moved, _) = moved_in_scene(projection, capsule, vec3_world(carry), stats)?;
        carry = vec3_from_world(moved)?;
    }
    let physical_point_velocity = (current_point - previous_point) * (1.0 / dt);
    *center = add_world(*center, vec3_world(carry));
    motion.support_point_velocity = physical_point_velocity;
    motion.support_previous_translation = current.translation;
    motion.support_previous_rotation = current.rotation;
    Ok(Some(CharacterPlatformFact {
        support,
        carried_displacement: carry,
        point_velocity: motion.support_point_velocity,
        departed: false,
    }))
}

fn update_platform_support(
    surroundings: &CharacterSurroundings<'_>,
    bodies: &[CharacterBody<'_>],
    motion: &mut CharacterMotion,
    ground: &Option<CharacterGroundFact>,
    platform: &mut Option<CharacterPlatformFact>,
    carried: &mut Carried,
    config: &CharacterControllerConfig,
) -> Result<(), CharacterControllerError> {
    let next = ground.as_ref().and_then(|ground| match ground.source {
        CharacterCollisionSource::ActiveEntity(raw) => {
            Some((CharacterSupporter::Entity(EntityId::new(raw)), ground.point))
        }
        CharacterCollisionSource::DynamicsBody(body) => {
            Some((CharacterSupporter::Body(body), ground.point))
        }
        CharacterCollisionSource::StaticMesh { instance, .. } => surroundings
            .mesh_instances
            .iter()
            .find(|mesh| mesh.instance == instance)
            .map(|mesh| (CharacterSupporter::Entity(mesh.entity), ground.point)),
        _ => None,
    });
    if let Some((support, point)) = next {
        let entity = match support {
            CharacterSupporter::Entity(entity) => Some(entity),
            CharacterSupporter::Body(_) => None,
        };
        let transform = match (surroundings.pose(support), entity) {
            (Some(transform), _) => transform,
            (None, Some(entity)) => return Err(CharacterControllerError::UnknownEntity { entity }),
            (None, None) => return Ok(()),
        };
        let linear = surroundings
            .obstacles
            .iter()
            .find(|obstacle| Some(obstacle.id) == entity.map(EntityId::raw))
            .and_then(|obstacle| vec3_from_world(obstacle.linear_velocity).ok())
            .or_else(|| {
                surroundings
                    .mesh_instances
                    .iter()
                    .find(|mesh| Some(mesh.entity) == entity)
                    .and_then(|mesh| {
                        let anchor = point - transform.translation;
                        let linear = vec3_from_world(mesh.linear_velocity).ok()?;
                        let angular = vec3_from_world(mesh.angular_velocity).ok()?;
                        Some(linear + angular.cross(anchor))
                    })
            })
            .or_else(|| {
                let body = body_of(bodies, ground.as_ref()?.source)?;
                vec3_from_world(body.velocity_at(vec3_f64(point))).ok()
            })
            .unwrap_or(Vec3::ZERO);
        motion.held_by(support, transform, point, linear);
        motion.coyote_remaining = motion
            .coyote_remaining
            .max(config.platform.support_loss_grace_seconds);
        if platform.is_none() {
            *platform = Some(CharacterPlatformFact {
                support,
                carried_displacement: Vec3::ZERO,
                point_velocity: linear,
                departed: false,
            });
        }
    } else if let Some(support) = supporter(motion) {
        if config.platform.support_loss_grace_seconds > 0.0 && motion.coyote_remaining > 0.0 {
            return Ok(());
        }
        *platform = Some(CharacterPlatformFact {
            support,
            carried_displacement: platform
                .as_ref()
                .map_or(Vec3::ZERO, |fact| fact.carried_displacement),
            point_velocity: motion.support_point_velocity,
            departed: true,
        });
        carried.leave(motion, config);
    }
    Ok(())
}

fn inverse_rotate(rotation: Quat, vector: Vec3) -> Vec3 {
    let inverse_axis = Vec3::new(-rotation.x, -rotation.y, -rotation.z);
    let twice_cross = inverse_axis.cross(vector) * 2.0;
    vector + twice_cross * rotation.w + inverse_axis.cross(twice_cross)
}

impl CharacterMotion {
    /// It moves with what holds it there, from here on.
    fn held_by(
        &mut self,
        support: CharacterSupporter,
        pose: EntityTransform,
        point: Vec3,
        velocity: Vec3,
    ) {
        (self.support_entity, self.support_body) = match support {
            CharacterSupporter::Entity(entity) => (Some(entity), None),
            CharacterSupporter::Body(body) => (None, Some(body)),
        };
        self.support_local_anchor = inverse_rotate(pose.rotation, point - pose.translation);
        self.support_previous_translation = pose.translation;
        self.support_previous_rotation = pose.rotation;
        self.support_point_velocity = velocity;
    }
}

/// The character goes on with the speed of the support it leaves, until it lands.
fn leave_support(motion: &mut CharacterMotion, config: &CharacterControllerConfig) {
    let speed = if config.platform.inherit_departure_velocity {
        motion.support_point_velocity * config.platform.departure_velocity_factor
    } else {
        Vec3::ZERO
    };
    clear_support(motion);
    motion.support_point_velocity = speed;
}

/// What a character in the air has from the support it left.
fn brought(motion: &CharacterMotion) -> Vec3 {
    match supporter(motion) {
        Some(_) => Vec3::ZERO,
        None => motion.support_point_velocity,
    }
}

/// A velocity that is not the character's own doing, after `dt` seconds more.
fn decayed(velocity: Vec3, config: &CharacterControllerConfig, dt: f32) -> Vec3 {
    let speed = velocity.length();
    if speed == 0.0 {
        return velocity;
    }
    let next = (speed - config.external_motion.external_decay_per_second * dt)
        .max(0.0)
        .min(config.external_motion.maximum_external_speed);
    velocity * (next / speed)
}

fn clear_support(motion: &mut CharacterMotion) {
    motion.support_entity = None;
    motion.support_body = None;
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
fn dot_world(a: WorldVec, b: WorldVec) -> f64 {
    a.x * b.x + a.y * b.y + a.z * b.z
}
fn cross_world(a: WorldVec, b: WorldVec) -> WorldVec {
    WorldVec::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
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

    #[test]
    fn a_slope_beside_level_ground_is_climbed_not_only_followed() {
        // Both triangles of a dip touch a capsule that starts up the slope.
        let level = Vec3::new(0.04, 1.0, -0.03) * (1.0 / 1.00125);
        let slope = Vec3::new(0.26, 0.93, -0.26) * (1.0 / 1.0);
        let ahead = Vec3::new(-2.08, 0.0, 2.30);
        let climbed = clip_against_planes(ahead, &[level, slope]);
        assert!(climbed.y > 0.5, "{climbed:?} rises with the slope");
        assert!(climbed.length() > 0.9 * ahead.length());
        // Down into the dip, both hold and only their crease is left.
        let into = Vec3::new(0.0, -1.0, 0.0);
        assert!(clip_against_planes(into, &[level, slope]).length() < 0.1);
    }

    use super::*;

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
        let mut subject = CharacterStepSubject {
            position: Vec3::new(0.0, 1.9, 0.0),
            motion: CharacterMotion::at_rest(1.9),
        };
        let idle = |sequence| CharacterControllerCommand::idle(1.0 / 60.0, sequence);
        let mut service = CharacterControllerService::default();
        let config = CharacterControllerConfig::default();
        for sequence in 1..=3 {
            let receipt = service
                .step(
                    &scene,
                    &config,
                    subject,
                    idle(sequence),
                    CharacterSurroundings::default(),
                )
                .unwrap();
            subject = CharacterStepSubject {
                position: receipt.position_after,
                motion: receipt.motion_after,
            };
            assert_eq!(service.admitted_config, Some((config.clone(), None)));
        }
        let mut invalid = config.clone();
        invalid.vertical.terminal_fall_speed = f32::NAN;
        assert!(matches!(
            service.step(&scene, &invalid, subject, idle(4), CharacterSurroundings::default()),
            Err(CharacterControllerError::InvalidConfig(error))
                if error.field == "vertical.terminalFallSpeed"
        ));
        assert_eq!(service.admitted_config, Some((config.clone(), None)));
        let mut faster = config.clone();
        faster.ground.forward_speed = 7.0;
        service
            .step(
                &scene,
                &faster,
                subject,
                idle(4),
                CharacterSurroundings::default(),
            )
            .unwrap();
        assert_eq!(service.admitted_config, Some((faster.clone(), None)));
        // A field outside its documented range is admitted, remembered and
        // reported on every receipt; validation still names it.
        let mut narrow = faster.clone();
        narrow.shape.crouched_height = narrow.shape.standing_height;
        let receipt = service
            .step(
                &scene,
                &narrow,
                subject,
                idle(5),
                CharacterSurroundings::default(),
            )
            .unwrap();
        assert_eq!(receipt.perceived.config, Some("shape.crouchedHeight"));
        let receipt = service
            .step(
                &scene,
                &narrow,
                subject,
                idle(6),
                CharacterSurroundings::default(),
            )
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
                service.step(&scene, &broken, subject, idle(7), CharacterSurroundings::default()),
                Err(CharacterControllerError::InvalidConfig(error)) if error.field == field
            ));
        }
        // A negative acceleration, or a speed so large that its wish
        // overflows, goes on: the acceleration step adds nothing.
        let mut reckless = config.clone();
        reckless.ground.acceleration = -1.0;
        let receipt = service
            .step(
                &scene,
                &reckless,
                subject,
                idle(8),
                CharacterSurroundings::default(),
            )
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
            service.step(
                &scene,
                &huge,
                subject,
                forward,
                CharacterSurroundings::default()
            ),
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
