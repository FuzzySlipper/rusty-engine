use core_math::Vec3;

use crate::{DynamicsShape, Quat};

/// Where a body's inertia comes from. [`RigidBody::mass`] is its total mass
/// either way; the explicit branch gives the rest in the body's local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RigidBodyInertiaPolicy {
    DeriveFromShapeAndMass,
    Explicit {
        center_of_mass: Vec3,
        principal_inertia: Vec3,
        principal_inertia_local_frame: Quat,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RigidBody {
    pub shape: DynamicsShape,
    pub mass: f32,
    pub inertia: RigidBodyInertiaPolicy,
    pub linear_velocity: Vec3,
    pub angular_velocity: Vec3,
    /// X, Y and Z axes along which the body cannot move in world space.
    pub locked_translation_axes: [bool; 3],
    /// X, Y and Z axes about which the body cannot turn in world space.
    pub locked_rotation_axes: [bool; 3],
    pub linear_damping: f32,
    pub angular_damping: f32,
    pub gravity_scale: f32,
    pub friction: f32,
    pub restitution: f32,
    pub collision_groups: u32,
    pub collision_mask: u32,
    pub enabled: bool,
    pub sleeping: bool,
    pub continuous_collision: bool,
}

impl RigidBody {
    pub const fn dynamic(shape: DynamicsShape, mass: f32) -> Self {
        Self {
            shape,
            mass,
            inertia: RigidBodyInertiaPolicy::DeriveFromShapeAndMass,
            linear_velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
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
        }
    }
}
