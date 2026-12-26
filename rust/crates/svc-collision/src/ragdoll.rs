//! Ragdolls: one body per chosen bone, linked by limited joints, spawned at
//! an animated pose with its velocities, and read back as joint placements a
//! skeleton can follow.
//!
//! A bone's body spans from its joint to its tip. Joint frames come from the
//! rest pose, so a limit means the same turn whatever pose the ragdoll
//! spawns in.
//!
//! A driven ragdoll's links carry motors that turn each child bone toward
//! its turn from its parent in a target pose, and its root can follow the
//! target kinematically. Animated bones always follow it: the body a cape,
//! tail or hair hangs from, or shapes that push cloth aside.

use rapier3d_f64::prelude::{GenericJoint, Pose, Rotation, Vector};

use crate::dynamics::{DynamicsBodyId, DynamicsBodyInput, DynamicsSolver};
use crate::joint::{DynamicsJoint, DynamicsJointFrame, DynamicsJointLimit, DynamicsJointMotor};
use crate::shape::DynamicsShape;
use crate::DynamicsError;

/// The shortest capsule core, so a bone shorter than its diameter still has
/// a defined axis.
const MINIMUM_HALF_HEIGHT: f64 = 1.0e-3;
/// Bones shorter than this have no direction.
const MINIMUM_BONE_LENGTH: f64 = 1.0e-4;
/// How many small steps a step a ragdoll is solved in, with what it touches.
/// Its bones weigh much the same, so it holds together in fewer than a loaded
/// rope needs. In 8, some heaps of ragdolls never came to rest (#12786).
pub(crate) const SMALL_STEPS: usize = 12;

/// A rigid world placement of a joint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsPlacement {
    pub translation: [f64; 3],
    /// Quaternion in x/y/z/w order.
    pub rotation: [f64; 4],
}

impl DynamicsPlacement {
    /// `point` (world) in this placement's frame: a bone's tip from where its
    /// end joint is at rest.
    pub fn local_point(self, point: [f64; 3]) -> [f64; 3] {
        self.pose()
            .inverse_transform_point(Vector::from_array(point))
            .to_array()
    }

    /// This placement carried on by the motion it made since `before`:
    /// `factor` 1 moves and turns it as far again.
    pub fn carried(self, before: Self, factor: f64) -> Self {
        let (now, before) = (self.pose(), before.pose());
        let turn = now.rotation * before.rotation.inverse();
        // The short way round.
        let turn = if turn.w < 0.0 { -turn } else { turn };
        Self::of(Pose::from_parts(
            now.translation + (now.translation - before.translation) * factor,
            Rotation::from_scaled_axis(turn.to_scaled_axis() * factor) * now.rotation,
        ))
    }

    fn pose(self) -> Pose {
        Pose::from_parts(
            Vector::from_array(self.translation),
            Rotation::from_array(self.rotation).normalize(),
        )
    }

    fn of(pose: Pose) -> Self {
        Self {
            translation: pose.translation.to_array(),
            rotation: pose.rotation.normalize().to_array(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RagdollShape {
    Capsule {
        radius: f64,
    },
    /// The box's length is the bone's; these are its other half extents.
    Box {
        half_width: f64,
        half_depth: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollBone {
    pub body: DynamicsBodyId,
    /// The far end of the bone in its joint's frame at rest, in metres.
    pub tip: [f64; 3],
    pub shape: RagdollShape,
    pub mass: f64,
    /// Moved kinematically to the target pose rather than simulated.
    pub animated: bool,
}

/// A limited joint at the child bone's joint. `axis` is the hinge or twist
/// axis in the child joint's frame at rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollLink {
    pub joint: u64,
    pub parent: usize,
    pub child: usize,
    pub axis: [f64; 3],
    pub limit: DynamicsJointLimit,
    pub damping: f64,
}

/// How strongly a link turns its child bone toward the target pose: a
/// spring of `stiffness` (N·m per radian) with `damping` (N·m·s per radian),
/// never with more than `max_torque` (N·m) about each axis. All zero leaves
/// the link limp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollDrive {
    pub stiffness: f64,
    pub damping: f64,
    pub max_torque: f64,
}

/// What every body of a ragdoll shares.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollMaterial {
    pub collision_groups: u32,
    pub collision_mask: u32,
    pub friction: f64,
    pub restitution: f64,
    pub linear_damping: f64,
    pub angular_damping: f64,
}

/// The joint placements a ragdoll spawns from, per bone: at rest, now, and
/// `elapsed` seconds before now (for the pose's velocities).
#[derive(Debug, Clone, PartialEq)]
pub struct RagdollSpawn {
    pub rest: Vec<DynamicsPlacement>,
    pub current: Vec<DynamicsPlacement>,
    pub previous: Option<(Vec<DynamicsPlacement>, f64)>,
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn at_least(value: f64, minimum: f64) -> bool {
    value.is_finite() && value >= minimum
}

/// The body frame relative to its bone's joint: halfway to the tip, with
/// the body's Y axis along the bone.
fn bone_offset(bone: &RagdollBone) -> Pose {
    let tip = Vector::from_array(bone.tip);
    Pose::from_parts(
        tip * 0.5,
        Rotation::from_rotation_arc(Vector::Y, tip.normalize()),
    )
}

fn bone_shape(bone: &RagdollBone) -> DynamicsShape {
    let half_length = Vector::from_array(bone.tip).length() * 0.5;
    match bone.shape {
        RagdollShape::Capsule { radius } => DynamicsShape::CapsuleY {
            half_height: (half_length - radius).max(MINIMUM_HALF_HEIGHT),
            radius,
        },
        RagdollShape::Box {
            half_width,
            half_depth,
        } => DynamicsShape::Cuboid {
            half_extents: [half_width, half_length, half_depth],
        },
    }
}

impl DynamicsSolver {
    /// Insert a ragdoll's bodies at `spawn.current`, moving as the pose
    /// moved, and link them. Every bone needs a placement in each pose. On a
    /// refusal nothing stays inserted.
    pub fn insert_ragdoll(
        &mut self,
        bones: &[RagdollBone],
        links: &[RagdollLink],
        material: RagdollMaterial,
        spawn: &RagdollSpawn,
    ) -> Result<crate::dynamics::DynamicsPerceived, DynamicsError> {
        let invalid = || DynamicsError::InvalidBody {
            body: bones.first().map_or(DynamicsBodyId(0), |bone| bone.body),
        };
        let complete = |placements: &[DynamicsPlacement]| placements.len() == bones.len();
        if !complete(&spawn.rest)
            || !complete(&spawn.current)
            || spawn
                .previous
                .as_ref()
                .is_some_and(|(previous, elapsed)| !complete(previous) || !positive(*elapsed))
            || bones
                .iter()
                .any(|bone| !at_least(Vector::from_array(bone.tip).length(), MINIMUM_BONE_LENGTH))
            || links.iter().any(|link| {
                link.parent >= bones.len()
                    || link.child >= bones.len()
                    || !positive(Vector::from_array(link.axis).length())
            })
        {
            return Err(invalid());
        }
        let offsets: Vec<Pose> = bones.iter().map(bone_offset).collect();
        let body_pose =
            |placements: &[DynamicsPlacement], bone: usize| placements[bone].pose() * offsets[bone];
        let mut inserted = Vec::new();
        let mut perceived = None;
        let mut result = Ok(None);
        for (index, bone) in bones.iter().enumerate() {
            let pose = body_pose(&spawn.current, index);
            let (linear, angular) = match &spawn.previous {
                Some((previous, elapsed)) => {
                    let before = body_pose(previous, index);
                    let turn = pose.rotation * before.rotation.inverse();
                    // The short way round.
                    let turn = if turn.w < 0.0 { -turn } else { turn };
                    (
                        (pose.translation - before.translation) / *elapsed,
                        turn.to_scaled_axis() / *elapsed,
                    )
                }
                None => (Vector::ZERO, Vector::ZERO),
            };
            result = self.insert_body(DynamicsBodyInput {
                id: bone.body,
                translation: pose.translation.to_array(),
                rotation: pose.rotation.normalize().to_array(),
                shape: bone_shape(bone),
                mass: bone.mass,
                mass_properties: None,
                linear_velocity: linear.to_array(),
                angular_velocity: angular.to_array(),
                locked_translation_axes: [false; 3],
                locked_rotation_axes: [false; 3],
                linear_damping: material.linear_damping,
                angular_damping: material.angular_damping,
                gravity_scale: 1.0,
                friction: material.friction,
                restitution: material.restitution,
                collision_groups: material.collision_groups,
                collision_mask: material.collision_mask,
                enabled: true,
                sleeping: false,
                continuous_collision: false,
                sleep: Default::default(),
            });
            match result {
                Ok(body) => perceived = perceived.or(body),
                Err(_) => break,
            }
            inserted.push(bone.body);
        }
        let mut joined = Vec::new();
        if result.is_ok() {
            for link in links {
                let frame = {
                    let rest = spawn.rest[link.child].pose();
                    let axis = Vector::from_array(link.axis).normalize();
                    Pose::from_parts(
                        rest.translation,
                        rest.rotation * GenericJoint::complete_ang_frame(axis),
                    )
                };
                let local = |bone: usize| {
                    DynamicsJointFrame::of(body_pose(&spawn.rest, bone).inverse() * frame)
                };
                result = self.set_joint(DynamicsJoint {
                    id: link.joint,
                    first: bones[link.parent].body,
                    second: bones[link.child].body,
                    first_frame: local(link.parent),
                    second_frame: local(link.child),
                    limit: link.limit,
                    damping: link.damping,
                    contacts_enabled: false,
                });
                match result {
                    Ok(joint) => perceived = perceived.or(joint),
                    Err(_) => break,
                }
                self.solve_as_ragdoll(link.joint);
                joined.push(link.joint);
            }
        }
        if result.is_ok() {
            let bodies = bones.iter().map(|bone| self.bodies[&bone.body]);
            self.wedged.spawned(bodies.collect());
        } else {
            for joint in joined {
                self.remove_joint(joint);
            }
            for body in inserted {
                self.remove_body(body);
            }
        }
        result.map(|_| perceived)
    }

    /// Drive each link toward the turn its child bone has from its parent
    /// in `target` (each bone's joint placement), with `drives`, one per
    /// link. Animated bones move kinematically to their place in `target`,
    /// and so do root bones (bones no link has as its child) when
    /// `kinematic_root`; other bones are simulated. A bone whose body is
    /// gone is skipped.
    pub fn drive_ragdoll(
        &mut self,
        bones: &[RagdollBone],
        links: &[RagdollLink],
        drives: &[RagdollDrive],
        target: &[DynamicsPlacement],
        kinematic_root: bool,
    ) -> Result<crate::dynamics::DynamicsPerceived, DynamicsError> {
        if target.len() != bones.len() {
            return Err(DynamicsError::InvalidBody {
                body: bones.first().map_or(DynamicsBodyId(0), |bone| bone.body),
            });
        }
        // Links past the drives given go undriven.
        let mut perceived = (drives.len() != links.len()).then_some("drives");
        let body_pose = |bone: usize| target[bone].pose() * bone_offset(&bones[bone]);
        for (link, drive) in links.iter().zip(drives) {
            let Some(joint) = self.joint(link.joint) else {
                continue;
            };
            let limp = drive.max_torque == 0.0
                || (drive.stiffness == 0.0 && drive.damping == 0.0)
                || bones[link.child].animated;
            let motor = (!limp).then(|| {
                let first = body_pose(link.parent) * joint.first_frame.pose();
                let second = body_pose(link.child) * joint.second_frame.pose();
                let [x, y, z, w] = (first.rotation.inverse() * second.rotation).to_array();
                // A hinge reaches only the turn about its axis.
                let target = match link.limit {
                    DynamicsJointLimit::Hinge { .. } => [x, 0.0, 0.0, w],
                    DynamicsJointLimit::Cone { .. } => [x, y, z, w],
                };
                DynamicsJointMotor {
                    target,
                    stiffness: drive.stiffness,
                    damping: drive.damping,
                    max_torque: drive.max_torque,
                }
            });
            perceived = perceived.or(self.set_joint_motor(link.joint, motor)?);
        }
        for (index, bone) in bones.iter().enumerate() {
            let root = !links.iter().any(|link| link.child == index);
            if !(root || bone.animated) || self.body(bone.body).is_none() {
                continue;
            }
            let pose = body_pose(index);
            let placement = (bone.animated || kinematic_root).then(|| {
                (
                    pose.translation.to_array(),
                    pose.rotation.normalize().to_array(),
                )
            });
            self.set_body_kinematic(bone.body, placement)?;
        }
        Ok(perceived)
    }

    /// Where each bone's joint is, from its body. `None` for a bone whose
    /// body is gone.
    pub fn ragdoll_placements(&self, bones: &[RagdollBone]) -> Vec<Option<DynamicsPlacement>> {
        bones
            .iter()
            .map(|bone| {
                let body = self.body(bone.body)?;
                let pose = Pose::from_parts(
                    Vector::from_array(body.translation),
                    Rotation::from_array(body.rotation),
                );
                Some(DynamicsPlacement::of(pose * bone_offset(bone).inverse()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
    use core_voxel::VoxelValue;
    use svc_spatial::VoxelWorld;
    use svc_volume::VoxelChunk;

    use super::*;
    use crate::CollisionProjection;

    const TICK: f64 = 1.0 / 60.0;
    const GRAVITY: [f64; 3] = [0.0, -9.81, 0.0];
    const KNEE: u64 = 12;
    const ELBOW: u64 = 15;
    const KNEE_LIMIT: [f64; 2] = [0.0, 2.4];
    const ELBOW_LIMIT: [f64; 2] = [0.0, 2.5];
    /// Allowed overshoot of a limit while bodies collide (radians).
    const LIMIT_TOLERANCE: f64 = 0.05;

    /// A floor whose top is y = 0 over x and z in 0..16.
    fn floor() -> CollisionProjection {
        let spec = VoxelGridSpec::new(GridId::new(0), 1.0, ChunkDims::cubic(8).unwrap()).unwrap();
        let mut world = VoxelWorld::new(spec);
        for (cx, cz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let mut chunk = VoxelChunk::from_spec(&spec);
            for x in 0..8 {
                for z in 0..8 {
                    chunk
                        .set(LocalVoxelCoord::new(x, 7, z), VoxelValue::solid_raw(1))
                        .unwrap();
                }
            }
            world.insert(ChunkCoord::new(cx, -1, cz), chunk);
        }
        CollisionProjection::build(&world)
    }

    fn placement(translation: [f64; 3], rotation: Rotation) -> DynamicsPlacement {
        DynamicsPlacement {
            translation,
            rotation: rotation.to_array(),
        }
    }

    /// A standing figure: torso up from the hips, legs down, one arm out
    /// along -X. Joint frames have their bone along +Y.
    fn figure() -> (Vec<RagdollBone>, Vec<RagdollLink>, Vec<DynamicsPlacement>) {
        let up = Rotation::IDENTITY;
        let down = Rotation::from_rotation_z(std::f64::consts::PI);
        let out = Rotation::from_rotation_z(std::f64::consts::FRAC_PI_2);
        let capsule = |id: u64, length: f64, radius: f64, mass: f64| RagdollBone {
            body: DynamicsBodyId(id),
            tip: [0.0, length, 0.0],
            shape: RagdollShape::Capsule { radius },
            mass,
            animated: false,
        };
        let bones = vec![
            RagdollBone {
                shape: RagdollShape::Box {
                    half_width: 0.18,
                    half_depth: 0.1,
                },
                ..capsule(1, 0.6, 0.0, 30.0)
            },
            capsule(2, 0.45, 0.07, 8.0),
            capsule(3, 0.45, 0.06, 4.0),
            capsule(4, 0.45, 0.07, 8.0),
            capsule(5, 0.45, 0.06, 4.0),
            capsule(6, 0.3, 0.05, 2.0),
            capsule(7, 0.28, 0.045, 1.5),
        ];
        let rest = vec![
            placement([8.0, 1.0, 8.0], up),
            placement([7.88, 1.0, 8.0], down),
            placement([7.88, 0.55, 8.0], down),
            placement([8.12, 1.0, 8.0], down),
            placement([8.12, 0.55, 8.0], down),
            placement([7.75, 1.5, 8.0], out),
            placement([7.45, 1.5, 8.0], out),
        ];
        let cone = |joint: u64, parent: usize, child: usize, swing: f64| RagdollLink {
            joint,
            parent,
            child,
            axis: [0.0, 1.0, 0.0],
            limit: DynamicsJointLimit::Cone {
                swing,
                twist_min: -0.3,
                twist_max: 0.3,
            },
            damping: 0.5,
        };
        let hinge = |joint: u64, parent: usize, child: usize, [min, max]: [f64; 2]| RagdollLink {
            joint,
            parent,
            child,
            axis: [0.0, 0.0, 1.0],
            limit: DynamicsJointLimit::Hinge { min, max },
            damping: 0.5,
        };
        let links = vec![
            cone(11, 0, 1, 0.8),
            hinge(KNEE, 1, 2, KNEE_LIMIT),
            cone(13, 0, 3, 0.8),
            hinge(KNEE + 2, 3, 4, KNEE_LIMIT),
            cone(16, 0, 5, 1.4),
            hinge(ELBOW, 5, 6, ELBOW_LIMIT),
        ];
        (bones, links, rest)
    }

    fn material() -> RagdollMaterial {
        RagdollMaterial {
            collision_groups: 1,
            collision_mask: u32::MAX,
            friction: 0.8,
            restitution: 0.0,
            linear_damping: 0.05,
            angular_damping: 0.5,
        }
    }

    /// The hinge's turn about its axis, from its two body frames.
    fn hinge_angle(solver: &DynamicsSolver, id: u64) -> f64 {
        let joint = solver.joint(id).unwrap();
        let frame = |body: DynamicsBodyId, frame: DynamicsJointFrame| {
            let body = solver.body(body).unwrap();
            Pose::from_parts(
                Vector::from_array(body.translation),
                Rotation::from_array(body.rotation),
            ) * frame.pose()
        };
        let first = frame(joint.first, joint.first_frame);
        let second = frame(joint.second, joint.second_frame);
        let relative = first.rotation.inverse() * second.rotation;
        2.0 * relative.x.atan2(relative.w)
    }

    struct Fall {
        bodies: Vec<[f64; 7]>,
        worst_limit: f64,
        lowest_surface: f64,
        resting_after: Option<usize>,
    }

    /// Spawn the figure, hit its chest sideways, and let it fall for
    /// `ticks`, watching the knee and elbow limits and the floor.
    fn fall(ticks: usize) -> Fall {
        let (bones, links, rest) = figure();
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&floor());
        let spawn = RagdollSpawn {
            rest: rest.clone(),
            current: rest,
            previous: None,
        };
        solver
            .insert_ragdoll(&bones, &links, material(), &spawn)
            .unwrap();
        solver
            .apply_impulse_at_point(DynamicsBodyId(1), [8.0, 1.5, 8.0], [-60.0, 0.0, 25.0])
            .unwrap();
        let mut worst_limit = 0.0_f64;
        let mut lowest_surface = f64::MAX;
        let mut resting_after = None;
        for tick in 0..ticks {
            solver.step(TICK, 1, &[]).unwrap();
            for (joint, [min, max]) in [(KNEE, KNEE_LIMIT), (ELBOW, ELBOW_LIMIT)] {
                let angle = hinge_angle(&solver, joint);
                worst_limit = worst_limit.max(min - angle).max(angle - max);
            }
            for bone in &bones {
                let body = solver.body(bone.body).unwrap();
                let pose = Pose::from_parts(
                    Vector::from_array(body.translation),
                    Rotation::from_array(body.rotation),
                );
                let half = Vector::from_array(bone.tip).length() * 0.5;
                // The lowest point of the bone's segment, less its radius.
                let (radius, ends) = match bone.shape {
                    RagdollShape::Capsule { radius } => (radius, half - radius),
                    RagdollShape::Box { half_width, .. } => (half_width.min(0.1), half),
                };
                let low = [-ends, ends]
                    .into_iter()
                    .map(|y| pose.transform_point(Vector::new(0.0, y, 0.0)).y)
                    .fold(f64::MAX, f64::min);
                lowest_surface = lowest_surface.min(low - radius);
            }
            let resting = bones
                .iter()
                .all(|bone| solver.body(bone.body).unwrap().sleeping);
            if resting && resting_after.is_none() {
                resting_after = Some(tick);
            }
        }
        let bodies = bones
            .iter()
            .map(|bone| {
                let body = solver.body(bone.body).unwrap();
                let [x, y, z] = body.translation;
                let [qx, qy, qz, qw] = body.rotation;
                [x, y, z, qx, qy, qz, qw]
            })
            .collect();
        Fall {
            bodies,
            worst_limit,
            lowest_surface,
            resting_after,
        }
    }

    #[test]
    fn a_hit_figure_falls_rests_on_the_floor_within_its_limits_and_repeats_exactly() {
        let ticks = 60 * 8;
        let first = fall(ticks);
        assert!(
            first.worst_limit < LIMIT_TOLERANCE,
            "a hinge passed its limit by {} rad",
            first.worst_limit
        );
        assert!(
            first.lowest_surface > -0.03,
            "a bone sank {} m into the floor",
            -first.lowest_surface
        );
        let rest = first.resting_after.expect("the figure comes to rest");
        assert!(rest < ticks, "rested after {rest} ticks");
        assert!(
            first.bodies.iter().all(|body| body[1] < 0.5),
            "it fell: {:?}",
            first.bodies
        );
        let second = fall(ticks);
        assert_eq!(first.bodies, second.bodies, "same inputs, same fall");
    }

    /// Each bone's turn from where `target` places it, in radians.
    fn drift(
        solver: &DynamicsSolver,
        bones: &[RagdollBone],
        target: &[DynamicsPlacement],
    ) -> Vec<f64> {
        solver
            .ragdoll_placements(bones)
            .iter()
            .zip(target)
            .map(|(placed, target)| {
                let placed = Rotation::from_array(placed.unwrap().rotation);
                let target = Rotation::from_array(target.rotation);
                placed.angle_between(target)
            })
            .collect()
    }

    /// A capsule walked kinematically at walking pace through the limp arm
    /// of a figure held by its hips swings it aside without passing into it,
    /// and the arm settles back.
    #[test]
    fn a_kinematic_capsule_walks_through_a_hanging_figures_arm() {
        use crate::dynamics::walking::{capsule, to_axis, walk, RADIUS};
        const HALF_HEIGHT: f64 = 0.3;
        const LIFT: f64 = 1.0;
        let (bones, links, mut rest) = figure();
        for placement in &mut rest {
            placement.translation[1] += LIFT;
        }
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&floor());
        let spawn = RagdollSpawn {
            rest: rest.clone(),
            current: rest.clone(),
            previous: None,
        };
        solver
            .insert_ragdoll(&bones, &links, material(), &spawn)
            .unwrap();
        // Held by its hips; the rest of it hangs.
        let hips = rest[0];
        solver
            .set_body_kinematic(bones[0].body, Some((hips.translation, hips.rotation)))
            .unwrap();
        for _ in 0..240 {
            solver.step(TICK, 1, &[]).unwrap();
        }
        // Points along both arm bones: each one's joint, middle and tip.
        let arm = |solver: &DynamicsSolver| {
            solver
                .ragdoll_placements(&bones)
                .iter()
                .zip(&bones)
                .skip(5)
                .take(2)
                .flat_map(|(placed, bone)| {
                    let placed = placed.unwrap();
                    let pose = Pose::from_parts(
                        Vector::from_array(placed.translation),
                        Rotation::from_array(placed.rotation),
                    );
                    let RagdollShape::Capsule { radius } = bone.shape else {
                        unreachable!("arm bones are capsules")
                    };
                    [0.0, 0.5, 1.0].map(|along| {
                        let point = pose * (Vector::from_array(bone.tip) * along);
                        (point.to_array(), radius)
                    })
                })
                .collect::<Vec<_>>()
        };
        let hanging = arm(&solver);
        // Clear of the legs, its top below the shoulder: it meets the
        // forearm and the elbow.
        solver
            .insert_body(capsule(99, [7.45, 0.4 + LIFT, 7.0], HALF_HEIGHT))
            .unwrap();
        let (mut closest, mut widest) = (f64::INFINITY, 0.0_f64);
        let last = walk(&mut solver, 99, [0.0, 0.0, 1.0], 80, |solver, centre| {
            for ((point, radius), (rest, _)) in arm(solver).into_iter().zip(&hanging) {
                closest = closest.min(to_axis(point, centre, HALF_HEIGHT) - radius);
                widest = widest.max((point[2] - rest[2]).abs());
            }
        });
        assert!(
            closest > RADIUS - 0.05,
            "the arm came {closest} m from the axis"
        );
        assert!(widest > 0.2, "the arm swung only {widest} m");
        assert_eq!(solver.body(DynamicsBodyId(99)).unwrap().translation, last);

        // It hangs free again: a pendulum that comes back through its rest and
        // swings less each time.
        let mut swings = [0.0_f64; 3];
        let mut back = f64::INFINITY;
        for step in 0..360 {
            solver.step(TICK, 1, &[]).unwrap();
            let off = arm(&solver)
                .into_iter()
                .zip(&hanging)
                .map(|((point, _), (rest, _))| {
                    Vector::from_array(point).distance(Vector::from_array(*rest))
                })
                .fold(0.0, f64::max);
            back = back.min(off);
            swings[step / 120] = swings[step / 120].max(off);
        }
        assert!(back < 0.1, "the arm came no nearer than {back} m to rest");
        assert!(
            swings[0] > swings[1] && swings[1] > swings[2],
            "it swings {swings:?} m"
        );
    }

    /// Rapier turned a twist limit about the first bone's axis alone, though
    /// the twist it measures changes with the swing as well. A weight resting
    /// on the limit of a limb swung far out was pushed on for ever.
    #[test]
    fn a_bent_arm_comes_to_rest_on_its_limits_whichever_way_it_hangs() {
        const SIDES: usize = 12;
        let up = Rotation::IDENTITY;
        let bone = |id: usize, animated: bool| RagdollBone {
            body: DynamicsBodyId(id as u64),
            tip: [0.0, 0.3, 0.0],
            shape: RagdollShape::Capsule { radius: 0.06 },
            mass: 3.0,
            animated,
        };
        // A shoulder that stays, an arm that swings wide, a bent elbow.
        let bones = [bone(1, true), bone(2, false), bone(3, false)];
        let link = |child: usize, axis: [f64; 3], limit: DynamicsJointLimit| RagdollLink {
            joint: 10 + child as u64,
            parent: child - 1,
            child,
            axis,
            limit,
            damping: 1.0,
        };
        let cone = DynamicsJointLimit::Cone {
            swing: 1.3,
            twist_min: -0.5,
            twist_max: 0.5,
        };
        let elbow = DynamicsJointLimit::Hinge { min: 1.2, max: 1.5 };
        let links = [
            link(1, [0.0, 1.0, 0.0], cone),
            link(2, [1.0, 0.0, 0.0], elbow),
        ];
        let rest: Vec<_> = (0..3)
            .map(|bone| placement([0.0, 0.3 * f64::from(bone), 0.0], up))
            .collect();
        let air = RagdollMaterial {
            linear_damping: 0.25,
            angular_damping: 0.4,
            ..material()
        };
        let speeds = (0..SIDES).map(|side| {
            let side = side as f64 * std::f64::consts::TAU / SIDES as f64;
            let mut solver = DynamicsSolver::new([9.0 * side.cos(), -4.0, 9.0 * side.sin()]);
            let spawn = RagdollSpawn {
                rest: rest.clone(),
                current: rest.clone(),
                previous: None,
            };
            solver.insert_ragdoll(&bones, &links, air, &spawn).unwrap();
            let shoulder = solver.body(bones[0].body).unwrap();
            let held = Some((shoulder.translation, shoulder.rotation));
            solver.set_body_kinematic(bones[0].body, held).unwrap();
            solver.step(TICK, 60 * 40, &[]).unwrap();
            let speed = |bone: &RagdollBone| {
                let body = solver.body(bone.body).unwrap();
                Vector::from_array(body.linear_velocity).length()
            };
            speed(&bones[1]).max(speed(&bones[2]))
        });
        let speeds: Vec<f64> = speeds.collect();
        assert!(
            speeds.iter().all(|speed| *speed < 0.02),
            "after 40 s the arms still go at {speeds:.3?} m/s"
        );
    }

    /// An animation holds a hand in the masonry. A wall is many boxes, which
    /// push what is deep in it to several sides, and the arm stayed in there
    /// and tore at its joints.
    #[test]
    fn an_arm_that_spawns_in_a_wall_comes_out_and_the_figure_rests() {
        const CELL: f64 = 0.125;
        const PER_CHUNK: i64 = 32;
        let dims = ChunkDims::cubic(PER_CHUNK as u32).unwrap();
        let spec = VoxelGridSpec::new(GridId::new(0), CELL, dims).unwrap();
        let mut stuck = Vec::new();
        for ruin in 0..12_u64 {
            // The arm reaches from x 7.75 to 7.17, and the ragged wall from 6.5
            // to 7.625.
            let mut random = 0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(ruin + 1);
            let mut world = VoxelWorld::new(spec);
            for (cx, cy, cz) in [
                (1, 0, 1),
                (1, 0, 2),
                (1, -1, 1),
                (1, -1, 2),
                (2, -1, 1),
                (2, -1, 2),
            ] {
                let mut chunk = VoxelChunk::from_spec(&spec);
                for at in 0..(PER_CHUNK * PER_CHUNK * PER_CHUNK) as u32 {
                    let side = PER_CHUNK as u32;
                    let [x, y, z] = [at % side, at / side % side, at / (side * side)];
                    random ^= random << 13;
                    random ^= random >> 7;
                    random ^= random << 17;
                    let wall = (20..29).contains(&x) && !random.is_multiple_of(3);
                    if (cy < 0 && y == side - 1) || (cy == 0 && wall) {
                        let cell = LocalVoxelCoord::new(x, y, z);
                        chunk.set(cell, VoxelValue::solid_raw(1)).unwrap();
                    }
                }
                world.insert(ChunkCoord::new(cx, cy, cz), chunk);
            }
            let (bones, links, rest) = figure();
            let mut solver = DynamicsSolver::new(GRAVITY);
            solver.bind_environment(&CollisionProjection::build(&world));
            let spawn = RagdollSpawn {
                rest: rest.clone(),
                current: rest,
                previous: None,
            };
            solver
                .insert_ragdoll(&bones, &links, material(), &spawn)
                .unwrap();
            solver.step(TICK, 60 * 20, &[]).unwrap();
            assert!(solver.wedged.is_empty());
            for bone in &bones {
                let body = &solver.world.bodies[solver.bodies[&bone.body]];
                let depth = crate::wedged::depth(&solver.world, body.colliders()[0]);
                if depth > 0.02 || !body.is_sleeping() {
                    stuck.push((ruin, bone.body.0, depth, body.is_sleeping()));
                }
            }
        }
        assert!(
            stuck.is_empty(),
            "{} stuck or restless: {stuck:.3?}",
            stuck.len()
        );
    }

    #[test]
    fn a_ragdoll_is_solved_in_its_own_small_steps_until_it_holds_more() {
        let (bones, links, rest) = figure();
        let mut solver = DynamicsSolver::new(GRAVITY);
        let spawn = RagdollSpawn {
            rest: rest.clone(),
            current: rest,
            previous: None,
        };
        solver
            .insert_ragdoll(&bones, &links, material(), &spawn)
            .unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        let hips = bones[0].body;
        assert_eq!(solver.small_steps_of(hips), SMALL_STEPS);
        // The product replaces a link with a joint of its own.
        let joint = solver.joint(links[0].joint).unwrap();
        solver.set_joint(joint).unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        let rope = crate::DynamicsRopeSolverConfig::default();
        assert_eq!(solver.small_steps_of(hips), rope.substeps * rope.iterations);
        assert_eq!(solver.small_steps_of(bones[6].body), SMALL_STEPS);
    }

    #[test]
    fn a_moving_kinematic_root_keeps_its_velocity_through_substeps_and_release() {
        let (bones, links, rest) = figure();
        let mut solver = DynamicsSolver::new([0.0; 3]);
        let spawn = RagdollSpawn {
            rest: rest.clone(),
            current: rest.clone(),
            previous: None,
        };
        solver
            .insert_ragdoll(&bones, &links, material(), &spawn)
            .unwrap();
        let drives = vec![
            RagdollDrive {
                stiffness: 400.0,
                damping: 20.0,
                max_torque: 600.0,
            };
            links.len()
        ];
        // One metre per second along X, over three steps.
        let mut target = rest.clone();
        for _ in 0..3 {
            for pose in &mut target {
                pose.translation[0] += TICK;
            }
            solver
                .drive_ragdoll(&bones, &links, &drives, &target, true)
                .unwrap();
            solver.step(TICK, 1, &[]).unwrap();
            let root = solver.body(bones[0].body).unwrap();
            assert!((root.linear_velocity[0] - 1.0).abs() < 1e-3, "{root:?}");
        }
        let placed = solver.ragdoll_placements(&bones)[0].unwrap();
        assert!((placed.translation[0] - target[0].translation[0]).abs() < 1e-9);

        // Released, it keeps moving as it moved.
        solver
            .drive_ragdoll(&bones, &links, &drives, &target, false)
            .unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        let root = solver.body(bones[0].body).unwrap();
        assert!(
            (root.linear_velocity[0] - 1.0).abs() < 0.05,
            "{:?}",
            root.linear_velocity
        );
    }

    #[test]
    fn a_driven_figure_holds_its_pose_sways_back_from_a_hit_and_falls_when_weakened() {
        let (bones, links, rest) = figure();
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&floor());
        let spawn = RagdollSpawn {
            rest: rest.clone(),
            current: rest.clone(),
            previous: None,
        };
        solver
            .insert_ragdoll(&bones, &links, material(), &spawn)
            .unwrap();
        let strong = vec![
            RagdollDrive {
                stiffness: 400.0,
                damping: 20.0,
                max_torque: 600.0,
            };
            links.len()
        ];
        let run = |solver: &mut DynamicsSolver,
                   drives: &[RagdollDrive],
                   kinematic: bool,
                   ticks: usize| {
            let mut widest = 0.0_f64;
            for _ in 0..ticks {
                solver
                    .drive_ragdoll(&bones, &links, drives, &rest, kinematic)
                    .unwrap();
                solver.step(TICK, 1, &[]).unwrap();
                widest = widest.max(drift(solver, &bones, &rest).into_iter().fold(0.0, f64::max));
            }
            widest
        };

        let limp = vec![
            RagdollDrive {
                stiffness: 0.0,
                damping: 0.0,
                max_torque: 0.0,
            };
            links.len()
        ];
        // Without motors the arm drops from the held root at once.
        let mut unheld = DynamicsSolver::new(GRAVITY);
        unheld.bind_environment(&floor());
        unheld
            .insert_ragdoll(&bones, &links, material(), &spawn)
            .unwrap();
        let sagged = run(&mut unheld, &limp, true, 120);
        assert!(sagged > 0.3, "a limp arm stayed within {sagged} rad");

        // Standing under its motors, held up by the kinematic root.
        let held = run(&mut solver, &strong, true, 120);
        assert!(held < 0.1, "drifted {held} rad from the pose");
        assert!(solver.body_is_kinematic(bones[0].body));

        // A hit to the upper arm swings it away; the motors bring it back.
        solver
            .apply_impulse_at_point(bones[5].body, [7.6, 1.5, 8.0], [0.0, 0.0, 40.0])
            .unwrap();
        let swayed = run(&mut solver, &strong, true, 30);
        assert!(swayed > 0.2, "the hit swung it {swayed} rad");
        run(&mut solver, &strong, true, 120);
        let back = drift(&solver, &bones, &rest)
            .into_iter()
            .fold(0.0, f64::max);
        assert!(back < 0.1, "still {back} rad off its pose");
        let motor = solver.joint_motor(links[4].joint).unwrap();
        assert_eq!(motor.stiffness, 400.0);

        // Weakened, with the root simulated, it falls.
        run(&mut solver, &limp, false, 240);
        assert!(!solver.body_is_kinematic(bones[0].body));
        assert!(solver.joint_motor(links[4].joint).is_none());
        let hips = solver.body(bones[0].body).unwrap().translation[1];
        assert!(hips < 0.5, "the hips are still {hips} m up");
    }

    /// A fallen figure under damping-only drives sleeps while the pose it
    /// is driven toward keeps moving, and a real drive change wakes it.
    #[test]
    fn a_damping_driven_figure_sleeps_on_the_floor_and_wakes_when_its_drive_changes() {
        let (bones, links, rest) = figure();
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&floor());
        let spawn = RagdollSpawn {
            rest: rest.clone(),
            current: rest.clone(),
            previous: None,
        };
        solver
            .insert_ragdoll(&bones, &links, material(), &spawn)
            .unwrap();
        let damping = vec![
            RagdollDrive {
                stiffness: 0.0,
                damping: 5.0,
                max_torque: 50.0,
            };
            links.len()
        ];
        let sleeping = |solver: &DynamicsSolver| {
            bones
                .iter()
                .all(|bone| solver.body(bone.body).unwrap().sleeping)
        };
        let ticks = 60 * 8;
        let mut resting_after = None;
        for tick in 0..ticks {
            // The pose still plays: every bone turns a little each step.
            let turn = Rotation::from_rotation_z(0.01 * tick as f64);
            let target = rest
                .iter()
                .map(|bone| DynamicsPlacement {
                    rotation: (turn * Rotation::from_array(bone.rotation)).to_array(),
                    ..*bone
                })
                .collect::<Vec<_>>();
            solver
                .drive_ragdoll(&bones, &links, &damping, &target, false)
                .unwrap();
            solver.step(TICK, 1, &[]).unwrap();
            if sleeping(&solver) {
                resting_after = Some(tick);
                break;
            }
        }
        resting_after.expect("the damped figure comes to rest");

        let stiff = vec![
            RagdollDrive {
                stiffness: 400.0,
                damping: 5.0,
                max_torque: 50.0,
            };
            links.len()
        ];
        solver
            .drive_ragdoll(&bones, &links, &stiff, &rest, false)
            .unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        assert!(!sleeping(&solver), "a changed drive left it asleep");
    }

    #[test]
    fn spawned_bodies_carry_the_pose_velocity_and_the_joint_frames_meet() {
        let (bones, links, rest) = figure();
        let elapsed = 1.0 / 60.0;
        let velocity = [2.0, 0.0, -1.0];
        let previous: Vec<_> = rest
            .iter()
            .map(|placement| DynamicsPlacement {
                translation: [0, 1, 2]
                    .map(|axis| placement.translation[axis] - velocity[axis] * elapsed),
                ..*placement
            })
            .collect();
        let mut solver = DynamicsSolver::new([0.0; 3]);
        solver
            .insert_ragdoll(
                &bones,
                &links,
                material(),
                &RagdollSpawn {
                    rest: rest.clone(),
                    current: rest.clone(),
                    previous: Some((previous, elapsed)),
                },
            )
            .unwrap();
        for bone in &bones {
            let body = solver.body(bone.body).unwrap();
            for (moving, expected) in body.linear_velocity.iter().zip(velocity) {
                assert!((moving - expected).abs() < 1e-9);
            }
            assert!(body.angular_velocity.iter().all(|value| value.abs() < 1e-9));
        }
        // At rest every hinge reads zero and each bone's joint is where it was.
        assert!(hinge_angle(&solver, KNEE).abs() < 1e-9);
        let placed = solver.ragdoll_placements(&bones);
        for (placed, rest) in placed.iter().zip(&rest) {
            let placed = placed.unwrap();
            for axis in 0..3 {
                assert!((placed.translation[axis] - rest.translation[axis]).abs() < 1e-9);
            }
        }

        // A refused link leaves nothing behind.
        let mut solver = DynamicsSolver::new([0.0; 3]);
        let mut broken = links.clone();
        broken[3].child = 99;
        let spawn = RagdollSpawn {
            rest: rest.clone(),
            current: rest,
            previous: None,
        };
        assert!(solver
            .insert_ragdoll(&bones, &broken, material(), &spawn)
            .is_err());
        assert_eq!((solver.body_count(), solver.joint_count()), (0, 0));
    }
}
