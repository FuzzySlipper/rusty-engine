use core_ids::EntityId;
use core_math::Vec3;
use svc_collision::DynamicsBodyId;

use crate::Quat;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterStance {
    Standing,
    Crouched,
}

/// What one character carries from a step to the next. The caller keeps it:
/// each step takes the last receipt's value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterMotion {
    pub tether_attached: bool,
    pub tether_id: u64,
    pub tether_length: f32,
    pub tether_taut: bool,
    pub tether_anchor_id: u64,
    pub tether_anchor_point: Vec3,
    pub tether_local_anchor: Vec3,
    pub controlled_velocity: Vec3,
    pub external_velocity: Vec3,
    pub stance: CharacterStance,
    pub grounded: bool,
    /// Steep faces hold it with no ground in reach, as in a groove or on the rims
    /// of a hole: it does not fall, and may jump or step up from there. Never
    /// together with `grounded`.
    pub wedged: bool,
    pub jump_buffer_remaining: f32,
    pub coyote_remaining: f32,
    pub landing_lockout_remaining: f32,
    pub support_entity: Option<EntityId>,
    /// The Dynamics body it stands on, which is no entity.
    pub support_body: Option<DynamicsBodyId>,
    pub support_local_anchor: Vec3,
    pub support_previous_translation: Vec3,
    pub support_previous_rotation: Quat,
    /// How fast the place that holds it moves. In the air, what it still has of
    /// that from the support it left, until it lands.
    pub support_point_velocity: Vec3,
    /// The height of the ground it last stood on, or of the lowest place since
    /// where it was wedged.
    pub fall_origin_y: f32,
    pub peak_y: f32,
    pub last_command_sequence: u64,
    pub collision_world_hash: u64,
}

impl CharacterMotion {
    /// How fast it moves, seen from the world.
    pub fn velocity(&self) -> Vec3 {
        self.controlled_velocity + self.external_velocity + self.support_point_velocity
    }

    pub const fn at_rest(height: f32) -> Self {
        Self {
            tether_attached: false,
            tether_id: 0,
            tether_length: 0.0,
            tether_taut: false,
            tether_anchor_id: 0,
            tether_anchor_point: Vec3::ZERO,
            tether_local_anchor: Vec3::ZERO,
            controlled_velocity: Vec3::ZERO,
            external_velocity: Vec3::ZERO,
            stance: CharacterStance::Standing,
            grounded: false,
            wedged: false,
            jump_buffer_remaining: 0.0,
            coyote_remaining: 0.0,
            landing_lockout_remaining: 0.0,
            support_entity: None,
            support_body: None,
            support_local_anchor: Vec3::ZERO,
            support_previous_translation: Vec3::ZERO,
            support_previous_rotation: Quat::IDENTITY,
            support_point_velocity: Vec3::ZERO,
            fall_origin_y: height,
            peak_y: height,
            last_command_sequence: 0,
            collision_world_hash: 0,
        }
    }
}
