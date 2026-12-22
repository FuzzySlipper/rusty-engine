use core_math::Vec3;

use crate::Quat;

/// The shape of a dynamic rigid body. Triangle meshes are static environment
/// collision only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RigidBodyShape {
    Sphere { radius: f32 },
    Cuboid { half_extents: Vec3 },
    CapsuleY { half_height: f32, radius: f32 },
}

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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigidBody {
    pub shape: RigidBodyShape,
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
    pub const fn dynamic(shape: RigidBodyShape, mass: f32) -> Self {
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
    /// The mass properties the solver uses for this body, or `None` for a
    /// capsule with derived inertia, which has no readout yet.
    pub fn mass_properties(&self) -> Option<RigidBodyMassProperties> {
        let mass = self.mass;
        let principal_inertia = match (self.inertia, self.shape) {
            (
                RigidBodyInertiaPolicy::Explicit {
                    center_of_mass,
                    principal_inertia,
                    principal_inertia_local_frame,
                },
                _,
            ) => {
                return Some(RigidBodyMassProperties {
                    mass,
                    center_of_mass,
                    principal_inertia,
                    principal_inertia_local_frame,
                })
            }
            // Ixx = m / 12 * ((2hy)^2 + (2hz)^2), and cyclic permutations.
            (_, RigidBodyShape::Cuboid { half_extents }) => {
                let scale = mass / 3.0;
                Vec3::new(
                    scale * (half_extents.y * half_extents.y + half_extents.z * half_extents.z),
                    scale * (half_extents.x * half_extents.x + half_extents.z * half_extents.z),
                    scale * (half_extents.x * half_extents.x + half_extents.y * half_extents.y),
                )
            }
            (_, RigidBodyShape::Sphere { radius }) => Vec3::splat(0.4 * mass * radius * radius),
            (_, RigidBodyShape::CapsuleY { .. }) => return None,
        };
        Some(RigidBodyMassProperties {
            mass,
            center_of_mass: Vec3::ZERO,
            principal_inertia,
            principal_inertia_local_frame: Quat::IDENTITY,
        })
    }
}

/// The mass, centre and inertia of one body, reported so that a product does
/// not copy the inertia formulas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigidBodyMassProperties {
    pub mass: f32,
    pub center_of_mass: Vec3,
    pub principal_inertia: Vec3,
    pub principal_inertia_local_frame: Quat,
}
