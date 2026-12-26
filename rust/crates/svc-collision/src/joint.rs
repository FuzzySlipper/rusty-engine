//! Limited joints between two Dynamics bodies: a hinge, or a cone with
//! twist, each with optional damping, and optionally a motor turning the
//! second frame toward a target. Ragdolls link their bones with them.

use rapier3d_f64::prelude::{
    GenericJoint, GenericJointBuilder, ImpulseJointHandle, JointAxesMask, JointAxis, MotorModel,
    PhysicsWorld, Pose, RigidBodyHandle, Rotation, Vector,
};

use crate::dynamics::DynamicsBodyId;

/// A body-local joint frame: where the joint sits on the body, and its axes.
/// Its X axis is the hinge or twist axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsJointFrame {
    pub anchor: [f64; 3],
    /// Quaternion in x/y/z/w order.
    pub rotation: [f64; 4],
}

impl DynamicsJointFrame {
    pub(crate) fn pose(self) -> Pose {
        Pose::from_parts(
            Vector::from_array(self.anchor),
            Rotation::from_array(self.rotation).normalize(),
        )
    }

    pub(crate) fn of(pose: Pose) -> Self {
        Self {
            anchor: pose.translation.to_array(),
            rotation: pose.rotation.normalize().to_array(),
        }
    }
}

/// How the two frames may turn relative to each other. Angles are radians;
/// zero is where the two frames coincide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DynamicsJointLimit {
    /// Turns about the frames' X axis only, between `min` and `max`.
    Hinge { min: f64, max: f64 },
    /// The second frame's X axis stays within `swing` of the first's, and
    /// turns about it between `twist_min` and `twist_max`.
    Cone {
        swing: f64,
        twist_min: f64,
        twist_max: f64,
    },
}

/// A limited joint. Both frames are body-local. `damping` (N·m·s per
/// radian) resists turning about the hinge or twist axis, so limbs settle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsJoint {
    pub id: u64,
    pub first: DynamicsBodyId,
    pub second: DynamicsBodyId,
    pub first_frame: DynamicsJointFrame,
    pub second_frame: DynamicsJointFrame,
    pub limit: DynamicsJointLimit,
    pub damping: f64,
    /// Whether the two bodies collide with each other.
    pub contacts_enabled: bool,
}

/// A motor pulling a joint's second frame toward `target`, its turn from
/// the first frame (a quaternion in x/y/z/w order), like a spring of
/// `stiffness` (N·m per radian) with `damping` (N·m·s per radian), never
/// with more than `max_torque` (N·m) about each axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsJointMotor {
    pub target: [f64; 4],
    pub stiffness: f64,
    pub damping: f64,
    pub max_torque: f64,
}

impl DynamicsJointMotor {
    /// Admits a trusted motor. It refuses only a target with no unit
    /// rotation and a stiffness, damping or torque that is not finite: a NaN
    /// passes the joint solve's clamp into both bodies. Otherwise it returns
    /// whether one of them is negative, which it takes as zero.
    fn admit(&mut self) -> Result<bool, ()> {
        let values = [self.stiffness, self.damping, self.max_torque];
        if crate::dynamics::unit_rotation(self.target).is_none()
            || !values.into_iter().all(f64::is_finite)
        {
            return Err(());
        }
        self.stiffness = self.stiffness.max(0.0);
        self.damping = self.damping.max(0.0);
        self.max_torque = self.max_torque.max(0.0);
        Ok(values.into_iter().any(|value| value < 0.0))
    }

    /// Rapier's angular motor drives `2 asin` of each imaginary part of the
    /// frames' relative rotation to its target, so a target with those
    /// parts is the whole turn (taken the short way round).
    fn angles(&self) -> [f64; 3] {
        let [x, y, z, w] = Rotation::from_array(self.target).normalize().to_array();
        let sign = if w < 0.0 { -1.0 } else { 1.0 };
        [x, y, z].map(|part| 2.0 * (sign * part).clamp(-1.0, 1.0).asin())
    }

    fn apply(&self, joint: &mut GenericJoint) {
        for (axis, angle) in ANGULAR_AXES.into_iter().zip(self.angles()) {
            joint
                .set_motor_model(axis, MotorModel::ForceBased)
                .set_motor(axis, angle, 0.0, self.stiffness, self.damping)
                .set_motor_max_force(axis, self.max_torque);
        }
    }
}

const ANGULAR_AXES: [JointAxis; 3] = [JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DynamicsJointError {
    Invalid { id: u64 },
    UnknownBody { id: u64, body: DynamicsBodyId },
}

impl DynamicsJointError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Invalid { .. } => "invalid-dynamics-joint",
            Self::UnknownBody { .. } => "dynamics-joint-unknown-body",
        }
    }
}

pub(crate) struct SolverJoint {
    pub(crate) definition: DynamicsJoint,
    handle: ImpulseJointHandle,
    /// A second joint between the same frames that only drives: Rapier's
    /// coupled cone axes take no motor, so the limits and the motor are
    /// apart.
    motor: Option<(DynamicsJointMotor, ImpulseJointHandle)>,
    /// A ragdoll's link, solved in [`crate::ragdoll::SMALL_STEPS`].
    pub(crate) of_ragdoll: bool,
}

impl SolverJoint {
    /// Admits a trusted joint. It refuses only a frame, limit angle or
    /// damping that is not finite and a frame rotation that has no unit: each
    /// puts a NaN into the joint solve, whose clamp passes it into both
    /// bodies. Otherwise it returns whether the joint breaks another
    /// documented rule, going on with a joint of a body to itself (Rapier
    /// holds it, and it does nothing), a limit past a half turn or with its
    /// minimum past its maximum or a negative swing as given, and a negative
    /// damping as zero.
    pub(crate) fn admit(joint: &mut DynamicsJoint) -> Result<bool, DynamicsJointError> {
        let invalid = DynamicsJointError::Invalid { id: joint.id };
        let frames = [joint.first_frame, joint.second_frame];
        let finite = frames
            .iter()
            .flat_map(|frame| frame.anchor.into_iter().chain(frame.rotation))
            .chain([joint.damping])
            .all(f64::is_finite);
        // `DynamicsJointFrame::pose` normalizes; a zero rotation has no unit.
        let rotations = frames
            .iter()
            .all(|frame| crate::dynamics::unit_rotation(frame.rotation).is_some());
        let (angles, ordered) = match joint.limit {
            DynamicsJointLimit::Hinge { min, max } => ([min, max, 0.0], min <= max),
            DynamicsJointLimit::Cone {
                swing,
                twist_min,
                twist_max,
            } => (
                [swing, twist_min, twist_max],
                swing >= 0.0 && twist_min <= twist_max,
            ),
        };
        if !finite || !rotations || !angles.into_iter().all(f64::is_finite) {
            return Err(invalid);
        }
        let perceived = joint.first == joint.second
            || !ordered
            || angles
                .into_iter()
                .any(|angle| angle.abs() > std::f64::consts::PI)
            || joint.damping < 0.0;
        joint.damping = joint.damping.max(0.0);
        Ok(perceived)
    }

    pub(crate) fn insert(
        definition: DynamicsJoint,
        world: &mut PhysicsWorld,
        first: RigidBodyHandle,
        second: RigidBodyHandle,
    ) -> Self {
        let builder = match definition.limit {
            DynamicsJointLimit::Hinge { min, max } => {
                GenericJointBuilder::new(JointAxesMask::LOCKED_REVOLUTE_AXES)
                    .limits(JointAxis::AngX, [min, max])
            }
            DynamicsJointLimit::Cone {
                swing,
                twist_min,
                twist_max,
            } => GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES)
                // Coupled swing axes make a round cone about X.
                .coupled_axes(JointAxesMask::ANG_Y | JointAxesMask::ANG_Z)
                .limits(JointAxis::AngY, [0.0, swing])
                .limits(JointAxis::AngX, [twist_min, twist_max]),
        };
        let builder = builder
            .local_frame1(definition.first_frame.pose())
            .local_frame2(definition.second_frame.pose())
            .contacts_enabled(definition.contacts_enabled);
        let builder = if definition.damping > 0.0 {
            builder
                .motor_velocity(JointAxis::AngX, 0.0, definition.damping)
                .motor_model(JointAxis::AngX, MotorModel::ForceBased)
        } else {
            builder
        };
        let handle = world.impulse_joints.insert(first, second, builder, true);
        Self {
            definition,
            handle,
            motor: None,
            of_ragdoll: false,
        }
    }

    /// Detach from the world. Rapier already removed the joint if one of its
    /// bodies was removed.
    pub(crate) fn remove(
        self,
        world: &mut PhysicsWorld,
    ) -> (DynamicsJoint, Option<DynamicsJointMotor>) {
        world.impulse_joints.remove(self.handle, true);
        let motor = self.motor.map(|(motor, handle)| {
            world.impulse_joints.remove(handle, true);
            motor
        });
        (self.definition, motor)
    }

    pub(crate) fn motor(&self) -> Option<DynamicsJointMotor> {
        self.motor.map(|(motor, _)| motor)
    }

    /// Drive the joint with `motor`, or stop driving it. An unchanged motor
    /// leaves the bodies asleep, and so does a new target alone for a motor
    /// without stiffness, which pulls toward no target.
    pub(crate) fn set_motor(
        &mut self,
        mut motor: Option<DynamicsJointMotor>,
        world: &mut PhysicsWorld,
        first: RigidBodyHandle,
        second: RigidBodyHandle,
    ) -> Result<bool, DynamicsJointError> {
        let perceived = match motor.as_mut() {
            Some(motor) => motor.admit().map_err(|()| DynamicsJointError::Invalid {
                id: self.definition.id,
            })?,
            None => false,
        };
        match (motor, &mut self.motor) {
            (Some(motor), Some((current, handle))) => {
                let target = if motor.stiffness == 0.0 {
                    current.target
                } else {
                    motor.target
                };
                if (DynamicsJointMotor { target, ..motor }) != *current {
                    if let Some(joint) = world.impulse_joints.get_mut(*handle, true) {
                        motor.apply(&mut joint.data);
                    }
                }
                *current = motor;
            }
            (Some(motor), None) => {
                let mut joint = GenericJointBuilder::new(JointAxesMask::empty())
                    .local_frame1(self.definition.first_frame.pose())
                    .local_frame2(self.definition.second_frame.pose())
                    .contacts_enabled(self.definition.contacts_enabled)
                    .build();
                motor.apply(&mut joint);
                let handle = world.impulse_joints.insert(first, second, joint, true);
                self.motor = Some((motor, handle));
            }
            (None, Some((_, handle))) => {
                world.impulse_joints.remove(*handle, true);
                self.motor = None;
            }
            (None, None) => {}
        }
        Ok(perceived)
    }

    pub(crate) fn attaches(&self, body: DynamicsBodyId) -> bool {
        self.definition.first == body || self.definition.second == body
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DynamicsAction, DynamicsBodyInput, DynamicsShape, DynamicsSolver};

    const TICK: f64 = 1.0 / 60.0;

    fn rod(id: u64, y: f64, pinned: bool) -> DynamicsBodyInput {
        DynamicsBodyInput {
            id: DynamicsBodyId(id),
            translation: [0.0, y, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            shape: DynamicsShape::CapsuleY {
                half_height: 0.4,
                radius: 0.05,
            },
            mass: 1.0,
            mass_properties: None,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            locked_translation_axes: [pinned; 3],
            locked_rotation_axes: [pinned; 3],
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
            sleep: Default::default(),
        }
    }

    /// A pinned rod with a second rod hanging from its lower end. A hinge's X
    /// axis is along world Z, so it swings in the XY plane; a cone's is along
    /// the rods.
    fn hanging(limit: DynamicsJointLimit, damping: f64) -> DynamicsSolver {
        hanging_with(limit, damping, 1.0)
    }

    /// `hanging`, with each joint frame's quaternion scaled by `scale`.
    fn hanging_with(limit: DynamicsJointLimit, damping: f64, scale: f64) -> DynamicsSolver {
        let axes = match limit {
            DynamicsJointLimit::Hinge { .. } => {
                Rotation::from_rotation_y(-std::f64::consts::FRAC_PI_2)
            }
            DynamicsJointLimit::Cone { .. } => {
                Rotation::from_rotation_z(std::f64::consts::FRAC_PI_2)
            }
        };
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        solver.insert_body(rod(1, 1.0, true)).unwrap();
        solver.insert_body(rod(2, 0.0, false)).unwrap();
        let frame = |y: f64| DynamicsJointFrame {
            anchor: [0.0, y, 0.0],
            rotation: axes.to_array().map(|component| component * scale),
        };
        solver
            .set_joint(DynamicsJoint {
                id: 1,
                first: DynamicsBodyId(1),
                second: DynamicsBodyId(2),
                first_frame: frame(-0.5),
                second_frame: frame(0.5),
                limit,
                damping,
                contacts_enabled: false,
            })
            .unwrap();
        solver
    }

    /// The hanging rod's angle from straight down, in radians.
    fn swing(solver: &DynamicsSolver) -> f64 {
        let rod = solver.body(DynamicsBodyId(2)).unwrap();
        let axis = Rotation::from_array(rod.rotation) * Vector::Y;
        axis.y.clamp(-1.0, 1.0).acos()
    }

    fn kick(solver: &mut DynamicsSolver) {
        solver
            .step(
                TICK,
                1,
                &[DynamicsAction::impulse(DynamicsBodyId(2), [6.0, 0.0, 0.0])],
            )
            .unwrap();
    }

    #[test]
    fn a_hinge_stops_at_its_limit_and_damping_settles_it() {
        let limit = DynamicsJointLimit::Hinge {
            min: -0.5,
            max: 0.5,
        };
        let mut solver = hanging(limit, 0.0);
        kick(&mut solver);
        let mut widest = 0.0_f64;
        for _ in 0..120 {
            solver.step(TICK, 1, &[]).unwrap();
            widest = widest.max(swing(&solver));
        }
        assert!(widest > 0.45 && widest < 0.52, "swung to {widest} rad");
        // It still swings undamped; damped, it has settled.
        let undamped = solver.body(DynamicsBodyId(2)).unwrap().angular_velocity;
        let mut damped = hanging(limit, 2.0);
        kick(&mut damped);
        for _ in 0..600 {
            damped.step(TICK, 1, &[]).unwrap();
        }
        let settled = damped.body(DynamicsBodyId(2)).unwrap().angular_velocity;
        let speed = |value: [f64; 3]| Vector::from_array(value).length();
        assert!(speed(undamped) > 0.5, "undamped {undamped:?}");
        assert!(speed(settled) < 0.05, "damped {settled:?}");
    }

    #[test]
    fn a_cone_holds_its_swing_and_joints_follow_body_replacement_and_removal() {
        let mut solver = hanging(
            DynamicsJointLimit::Cone {
                swing: 0.3,
                twist_min: -0.1,
                twist_max: 0.1,
            },
            0.0,
        );
        kick(&mut solver);
        let mut widest = 0.0_f64;
        for _ in 0..120 {
            solver.step(TICK, 1, &[]).unwrap();
            widest = widest.max(swing(&solver));
        }
        assert!(widest > 0.25 && widest < 0.32, "swung to {widest} rad");

        solver.replace_body(rod(2, 0.0, false)).unwrap();
        assert_eq!(solver.joint_count(), 1, "replacing a body keeps its joints");
        solver.remove_body(DynamicsBodyId(2));
        assert_eq!(solver.joint_count(), 0, "removing a body drops its joints");
        // A joint of a body to itself, an inverted limit and a negative
        // damping are held as a joint that does nothing, and perceived.
        assert_eq!(
            solver.set_joint(DynamicsJoint {
                id: 2,
                first: DynamicsBodyId(1),
                second: DynamicsBodyId(1),
                first_frame: DynamicsJointFrame::of(Pose::IDENTITY),
                second_frame: DynamicsJointFrame::of(Pose::IDENTITY),
                limit: DynamicsJointLimit::Hinge {
                    min: 0.5,
                    max: -0.5
                },
                damping: -1.0,
                contacts_enabled: false,
            }),
            Ok(Some("joint"))
        );
        assert_eq!(solver.joint(2).unwrap().damping, 0.0);
        solver.step(TICK, 1, &[]).unwrap();
        assert!(solver
            .body(DynamicsBodyId(1))
            .unwrap()
            .translation
            .iter()
            .all(|value| value.is_finite()));
    }

    #[test]
    fn joint_frames_normalize_a_scaled_rotation_and_refuse_a_zero_one() {
        let limit = DynamicsJointLimit::Hinge {
            min: -0.5,
            max: 0.5,
        };
        let mut unit = hanging(limit, 0.0);
        let mut scaled = hanging_with(limit, 0.0, 1.5);
        for solver in [&mut unit, &mut scaled] {
            kick(solver);
            for _ in 0..60 {
                solver.step(TICK, 1, &[]).unwrap();
            }
        }
        let (unit_swing, scaled_swing) = (swing(&unit), swing(&scaled));
        assert!(unit_swing > 0.1, "swung to {unit_swing} rad");
        assert!(
            (unit_swing - scaled_swing).abs() < 1.0e-9,
            "{unit_swing} against {scaled_swing}"
        );
        // A zero quaternion has no unit; Rapier would hold NaN frames.
        let mut zero = unit.joint(1).unwrap();
        zero.id = 2;
        zero.second_frame.rotation = [0.0; 4];
        assert_eq!(
            unit.set_joint(zero),
            Err(crate::DynamicsError::Joint(DynamicsJointError::Invalid {
                id: 2
            }))
        );
    }
}
