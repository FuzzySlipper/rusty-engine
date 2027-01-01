//! Twist joints on limbs laid out as the `ue5-core-82` and `fp-view-68` rig
//! contracts lay them out (names, parents and axes from the contract; the
//! spine shortened): forearm and calf twists follow the hand and foot, upper
//! arm and thigh twists turn back against the limb that carries them.

use animation_pose::{controlled, Hierarchy, Rig, RigNode, Trs};
use glam::{Mat4, Quat, Vec3};
use render_model::{
    AnimatedMeshPose, JointOverride, JointTwist, JointTwistKind, PoseSpace, TwoBoneIkConstraint,
};

/// Each joint, its parent and its rest placement: the images of X, Y and Z,
/// then the origin.
#[rustfmt::skip]
const JOINTS: &[(&str, &str, [f32; 12])] = &[
    ("root", "", [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
    ("pelvis", "root", [0.0, 0.999358, 0.035822, 0.0, 0.035822, -0.999358, -1.0, 0.0, 0.0, 0.0, 0.911667, 0.022084]),
    ("spine_05", "pelvis", [0.0, 0.982208, -0.187796, 0.0, -0.187796, -0.982208, -1.0, 0.0, 0.0, 0.0, 1.309412, 0.000999]),
    ("clavicle_l", "spine_05", [0.991269, -0.129944, -0.022383, -0.022574, 0.0, -0.999745, 0.129911, 0.991521, -0.002934, 0.010237, 1.360752, -0.018141]),
    ("upperarm_l", "clavicle_l", [0.606493, -0.794632, 0.026966, -0.029308, -0.056235, -0.997987, 0.794549, 0.604481, -0.057395, 0.162498, 1.337975, -0.023442]),
    ("upperarm_twist_01_l", "upperarm_l", [0.606493, -0.794632, 0.026966, -0.029308, -0.056235, -0.997987, 0.794549, 0.604481, -0.057395, 0.213478, 1.26857, -0.020624]),
    ("upperarm_twist_02_l", "upperarm_l", [0.606493, -0.794632, 0.026966, -0.029308, -0.056235, -0.997987, 0.794549, 0.604481, -0.057395, 0.264459, 1.199165, -0.017807]),
    ("lowerarm_l", "upperarm_l", [0.504099, -0.603989, 0.617317, 0.338491, -0.519422, -0.784618, 0.794549, 0.604481, -0.057395, 0.31544, 1.129759, -0.01499]),
    ("lowerarm_twist_01_l", "lowerarm_l", [0.504099, -0.603989, 0.617317, 0.338491, -0.519422, -0.784618, 0.794549, 0.604481, -0.057395, 0.395831, 1.032439, 0.08885]),
    ("lowerarm_twist_02_l", "lowerarm_l", [0.504099, -0.603989, 0.617317, 0.338491, -0.519422, -0.784618, 0.794549, 0.604481, -0.057395, 0.355635, 1.081099, 0.03693]),
    ("hand_l", "lowerarm_l", [0.504099, -0.603989, 0.617317, -0.794549, -0.604481, 0.057395, 0.338491, -0.519422, -0.784618, 0.436027, 0.983778, 0.140771]),
    ("clavicle_r", "spine_05", [0.991265, 0.129974, 0.02237, -0.022561, 0.0, 0.999745, 0.129941, -0.991517, 0.002932, -0.010232, 1.36075, -0.018141]),
    ("upperarm_r", "clavicle_r", [0.606492, 0.794632, -0.026966, -0.029307, 0.056235, 0.997987, 0.794549, -0.604481, 0.057395, -0.162498, 1.337975, -0.023442]),
    ("upperarm_twist_01_r", "upperarm_r", [0.606492, 0.794632, -0.026966, -0.029308, 0.056235, 0.997987, 0.794549, -0.604481, 0.057395, -0.213478, 1.26857, -0.020624]),
    ("upperarm_twist_02_r", "upperarm_r", [0.606492, 0.794632, -0.026966, -0.029308, 0.056235, 0.997987, 0.794549, -0.604481, 0.057395, -0.264459, 1.199163, -0.017807]),
    ("lowerarm_r", "upperarm_r", [0.504099, 0.60399, -0.617317, 0.338491, 0.519421, 0.784618, 0.794549, -0.604481, 0.057395, -0.315441, 1.129757, -0.01499]),
    ("lowerarm_twist_01_r", "lowerarm_r", [0.504099, 0.60399, -0.617317, 0.338491, 0.519422, 0.784618, 0.794549, -0.604481, 0.057395, -0.395832, 1.032438, 0.08885]),
    ("lowerarm_twist_02_r", "lowerarm_r", [0.504099, 0.60399, -0.617317, 0.338491, 0.519422, 0.784618, 0.794549, -0.604481, 0.057395, -0.355636, 1.081097, 0.03693]),
    ("hand_r", "lowerarm_r", [0.504099, 0.60399, -0.617317, -0.794549, 0.604481, -0.057395, 0.338491, 0.519421, 0.784618, -0.436028, 0.983778, 0.14077]),
    ("thigh_l", "pelvis", [-0.046727, 0.998694, 0.020638, -0.147219, 0.01355, -0.989011, -0.988, -0.049251, 0.146394, 0.096225, 0.883951, 0.024025]),
    ("thigh_twist_01_l", "thigh_l", [-0.046727, 0.998694, 0.020638, -0.147219, 0.01355, -0.989011, -0.988, -0.049251, 0.146394, 0.103499, 0.745746, 0.022694]),
    ("thigh_twist_02_l", "thigh_l", [-0.046727, 0.998694, 0.020638, -0.147219, 0.01355, -0.989011, -0.988, -0.049251, 0.146394, 0.110773, 0.607541, 0.021362]),
    ("calf_l", "thigh_l", [-0.044064, 0.998288, 0.038468, -0.148037, 0.031556, -0.988478, -0.988, -0.049251, 0.146394, 0.118047, 0.469336, 0.020031]),
    ("calf_twist_01_l", "calf_l", [-0.044064, 0.998288, 0.038468, -0.148037, 0.031556, -0.988478, -0.988, -0.049251, 0.146394, 0.129833, 0.209033, 0.003906]),
    ("calf_twist_02_l", "calf_l", [-0.044064, 0.998288, 0.038468, -0.148037, 0.031556, -0.988478, -0.988, -0.049251, 0.146394, 0.12394, 0.339185, 0.011968]),
    ("foot_l", "calf_l", [0.00465, 0.999502, 0.031212, -0.148037, 0.031556, -0.988478, -0.988971, 0.0, 0.14811, 0.135726, 0.078882, -0.004157]),
    ("thigh_r", "pelvis", [-0.046727, -0.998694, -0.020638, -0.147219, -0.01355, 0.989011, -0.988, 0.049251, -0.146394, -0.096225, 0.883951, 0.024025]),
    ("thigh_twist_01_r", "thigh_r", [-0.046727, -0.998694, -0.020638, -0.147219, -0.01355, 0.989011, -0.988, 0.049251, -0.146394, -0.103499, 0.745746, 0.022694]),
    ("thigh_twist_02_r", "thigh_r", [-0.046727, -0.998694, -0.020638, -0.147219, -0.01355, 0.989011, -0.988, 0.049251, -0.146394, -0.110773, 0.607541, 0.021362]),
    ("calf_r", "thigh_r", [-0.044064, -0.998288, -0.038469, -0.148037, -0.031556, 0.988478, -0.988, 0.049251, -0.146394, -0.118047, 0.469336, 0.020031]),
    ("calf_twist_01_r", "calf_r", [-0.044064, -0.998288, -0.038469, -0.148037, -0.031556, 0.988478, -0.988, 0.049251, -0.146394, -0.129833, 0.209033, 0.003906]),
    ("calf_twist_02_r", "calf_r", [-0.044064, -0.998288, -0.038469, -0.148037, -0.031556, 0.988478, -0.988, 0.049251, -0.146394, -0.12394, 0.339184, 0.011968]),
    ("foot_r", "calf_r", [0.00465, -0.999502, -0.031212, -0.148037, -0.031556, 0.988478, -0.988971, 0.0, -0.14811, -0.135726, 0.078882, -0.004157]),
];

/// A limb of the contract: its joint, the next one and the one after, and
/// its twist joints with their shares, each kind named as the contract's
/// `proximal_counter` and `distal_follow` chains.
struct Limb {
    upper: &'static str,
    lower: &'static str,
    end: &'static str,
    counter: [(&'static str, f32); 2],
    follow: [(&'static str, f32); 2],
}

const LIMBS: [Limb; 4] = [
    Limb {
        upper: "upperarm_l",
        lower: "lowerarm_l",
        end: "hand_l",
        counter: [("upperarm_twist_01_l", -0.8), ("upperarm_twist_02_l", -0.2)],
        follow: [("lowerarm_twist_01_l", 0.8), ("lowerarm_twist_02_l", 0.2)],
    },
    Limb {
        upper: "upperarm_r",
        lower: "lowerarm_r",
        end: "hand_r",
        counter: [("upperarm_twist_01_r", -0.8), ("upperarm_twist_02_r", -0.2)],
        follow: [("lowerarm_twist_01_r", 0.8), ("lowerarm_twist_02_r", 0.2)],
    },
    Limb {
        upper: "thigh_l",
        lower: "calf_l",
        end: "foot_l",
        counter: [("thigh_twist_01_l", -1.0), ("thigh_twist_02_l", -0.5)],
        follow: [("calf_twist_01_l", 1.0), ("calf_twist_02_l", 0.5)],
    },
    Limb {
        upper: "thigh_r",
        lower: "calf_r",
        end: "foot_r",
        counter: [("thigh_twist_01_r", -1.0), ("thigh_twist_02_r", -0.5)],
        follow: [("calf_twist_01_r", 1.0), ("calf_twist_02_r", 0.5)],
    },
];

/// Degrees two turns may differ by: the sum of a few `f32` turns.
const CLOSE: f32 = 0.05;

fn index(name: &str) -> usize {
    JOINTS.iter().position(|joint| joint.0 == name).unwrap()
}

fn rig() -> Rig {
    rig_with(|name| JOINTS[index(name)].1)
}

/// The rig with each joint hung from `parent`'s answer for it, where the
/// contract rests it.
fn rig_with(parent_of: impl Fn(&str) -> &'static str) -> Rig {
    let placed = |at: usize| {
        let v = JOINTS[at].2;
        Mat4::from_cols_array_2d(&[
            [v[0], v[1], v[2], 0.0],
            [v[3], v[4], v[5], 0.0],
            [v[6], v[7], v[8], 0.0],
            [v[9], v[10], v[11], 1.0],
        ])
    };
    let nodes = (0..JOINTS.len())
        .map(|at| {
            let parent = parent_of(JOINTS[at].0);
            let parent = (!parent.is_empty()).then(|| index(parent));
            let local = parent.map_or(placed(at), |parent| placed(parent).inverse() * placed(at));
            let (scale, rotation, translation) = local.to_scale_rotation_translation();
            RigNode {
                name: Some(JOINTS[at].0.to_owned()),
                parent,
                rest: Trs {
                    translation,
                    rotation,
                    scale,
                },
            }
        })
        .collect();
    Rig {
        nodes,
        order: (0..JOINTS.len()).collect(),
        skins: Vec::new(),
        clips: Vec::new(),
        morphs: Default::default(),
        cut_parents: Vec::new(),
    }
}

/// The contract's sixteen twists, as a product lists them.
fn twists() -> Vec<JointTwist> {
    let twist = |joint: &str, from: &str, to: &str, share, kind| JointTwist {
        joint: index(joint) as u32,
        from: index(from) as u32,
        to: index(to) as u32,
        share,
        kind,
    };
    LIMBS
        .iter()
        .flat_map(|limb| {
            let counter = limb.counter.map(|(joint, share)| {
                twist(
                    joint,
                    limb.upper,
                    limb.lower,
                    share,
                    JointTwistKind::Counter,
                )
            });
            let follow = limb.follow.map(|(joint, share)| {
                twist(joint, limb.lower, limb.end, share, JointTwistKind::Follow)
            });
            counter.into_iter().chain(follow)
        })
        .collect()
}

/// `name` turned by `turn` after its clip rotation.
fn turned(name: &str, turn: Quat) -> JointOverride {
    JointOverride {
        joint: index(name) as u32,
        space: PoseSpace::Local,
        additive: true,
        rotation: Some(turn.to_array()),
        translation: None,
        scale: None,
        weight: 1.0,
    }
}

fn posed(rig: &Rig, clip: &[Trs], pose: &AnimatedMeshPose) -> Vec<Mat4> {
    let joints: Vec<_> = (0..JOINTS.len()).map(Some).collect();
    controlled(
        rig,
        &joints,
        clip.to_vec(),
        pose,
        Mat4::IDENTITY,
        None,
        None,
    )
}

fn rest(rig: &Rig) -> Vec<Trs> {
    (0..JOINTS.len()).map(|at| rig.rest(at)).collect()
}

/// A joint's rotation relative to its parent, as drawn.
fn local(rig: &Rig, drawn: &[Mat4], name: &str) -> Quat {
    let at = index(name);
    let rotation = |placed: Mat4| placed.to_scale_rotation_translation().1;
    rotation(drawn[rig.parent(at).unwrap()]).inverse() * rotation(drawn[at])
}

/// The line from `from` to `to` in `from`'s own frame.
fn line(rig: &Rig, from: &str, to: &str) -> Vec3 {
    assert_eq!(rig.parent(index(to)), Some(index(from)));
    rig.rest(index(to)).translation.normalize()
}

fn degrees_apart(a: Quat, b: Quat) -> f32 {
    2.0 * (a.inverse() * b)
        .xyz()
        .length()
        .min(1.0)
        .asin()
        .to_degrees()
}

/// Requires `joint` to have turned `degrees` about `axis` from its clip pose.
fn assert_turned(rig: &Rig, clip: &[Trs], drawn: &[Mat4], joint: &str, axis: Vec3, degrees: f32) {
    let expected = Quat::from_axis_angle(axis, degrees.to_radians()) * clip[index(joint)].rotation;
    let actual = local(rig, drawn, joint);
    assert!(
        degrees_apart(actual, expected) < CLOSE,
        "{joint}: {} degrees from a turn of {degrees}",
        degrees_apart(actual, expected)
    );
}

/// Requires every joint of `limb` but its twist joints where `without` has it.
fn assert_limb_kept(limb: &Limb, with: &[Mat4], without: &[Mat4]) {
    for name in [limb.upper, limb.lower, limb.end] {
        let at = index(name);
        assert!(
            with[at].abs_diff_eq(without[at], 1e-5),
            "{name} moved by the twists"
        );
    }
}

/// The degrees a turn rolls about `axis`, the short way round.
fn rolled(change: Quat, axis: Vec3) -> f32 {
    let roll = 2.0 * change.xyz().dot(axis).atan2(change.w).to_degrees();
    (roll + 180.0).rem_euclid(360.0) - 180.0
}

/// What `limb` rolled by, from its clip pose, as the contract reads it: the
/// twist part of its local change about its own line.
fn limb_roll(rig: &Rig, clip: &[Trs], drawn: &[Mat4], limb: &Limb) -> f32 {
    let change = clip[index(limb.upper)].rotation.inverse() * local(rig, drawn, limb.upper);
    rolled(change, line(rig, limb.upper, limb.lower))
}

/// A limb swung and rolled by an override turns its twist joints back by
/// their shares of the roll alone, and a rolled end is followed, whatever
/// the swing; no limb joint moves for it.
#[test]
fn twists_share_the_roll_an_override_adds() {
    let rig = rig();
    let clip = rest(&rig);
    for limb in &LIMBS {
        let upper = line(&rig, limb.upper, limb.lower);
        let lower = line(&rig, limb.lower, limb.end);
        for roll in [-179.0f32, -95.0, -30.0, 0.0, 45.0, 120.0, 179.0] {
            for swing in [0.0f32, 40.0, 110.0] {
                // The swing tips the limb's line, the roll goes about it.
                let turn = |line: Vec3, roll: f32| {
                    Quat::from_axis_angle(line.any_orthonormal_vector(), swing.to_radians())
                        * Quat::from_axis_angle(line, roll.to_radians())
                };
                let mut pose = AnimatedMeshPose {
                    overrides: vec![
                        turned(limb.upper, turn(upper, roll)),
                        // The hand's own roll, about the forearm's line: the
                        // other way, to tell the two apart.
                        JointOverride {
                            additive: false,
                            rotation: Some(
                                (Quat::from_axis_angle(lower, (-roll).to_radians())
                                    * clip[index(limb.end)].rotation)
                                    .to_array(),
                            ),
                            ..turned(limb.end, Quat::IDENTITY)
                        },
                    ],
                    ..AnimatedMeshPose::default()
                };
                let without = posed(&rig, &clip, &pose);
                pose.twists = twists();
                let drawn = posed(&rig, &clip, &pose);
                for (joint, share) in limb.counter {
                    assert_turned(&rig, &clip, &drawn, joint, upper, roll * share);
                }
                for (joint, share) in limb.follow {
                    assert_turned(&rig, &clip, &drawn, joint, lower, -roll * share);
                }
                assert_limb_kept(limb, &drawn, &without);
            }
        }
    }
}

/// One reach swings a limb without rolling it, so its counter-twists stay as
/// the clip has them; a second reach over the first leaves it rolled, and they
/// turn back by their shares of that. The limb stays on its target.
#[test]
fn twists_share_the_roll_ik_draws() {
    let rig = rig();
    let clip = rest(&rig);
    let (mut once, mut twice) = (0.0f32, 0.0f32);
    for limb in &LIMBS {
        let upper = line(&rig, limb.upper, limb.lower);
        let at = |name: &str| Vec3::from_slice(&JOINTS[index(name)].2[9..]);
        let (shoulder, end) = (at(limb.upper), at(limb.end));
        let length = (end - shoulder).length();
        let along = (end - shoulder) / length;
        for swing in [-120.0f32, -60.0, 60.0, 120.0] {
            let side = along.any_orthonormal_vector();
            let out = Quat::from_axis_angle(along, swing.to_radians()) * side;
            let reach = |target: Vec3, pole: Vec3| TwoBoneIkConstraint {
                root: index(limb.upper) as u32,
                mid: index(limb.lower) as u32,
                end: index(limb.end) as u32,
                space: PoseSpace::Model,
                target: target.to_array(),
                pole: pole.to_array(),
                weight: 1.0,
            };
            let first = reach(shoulder + side * length * 0.6, shoulder - along);
            let second = reach(shoulder + out * length * 0.6, shoulder + along);
            for (chains, most) in [
                (vec![second.clone()], &mut once),
                (vec![first, second], &mut twice),
            ] {
                let mut pose = AnimatedMeshPose {
                    two_bone_ik: chains,
                    ..AnimatedMeshPose::default()
                };
                let without = posed(&rig, &clip, &pose);
                let roll = limb_roll(&rig, &clip, &without, limb);
                *most = most.max(roll.abs());
                pose.twists = twists();
                let drawn = posed(&rig, &clip, &pose);
                for (joint, share) in limb.counter {
                    assert_turned(&rig, &clip, &drawn, joint, upper, roll * share);
                }
                assert_limb_kept(limb, &drawn, &without);
            }
        }
    }
    assert!(once < 0.1, "one reach rolled a limb by {once}");
    assert!(twice > 20.0, "two reaches rolled no limb: {twice}");
}

/// A limb that reaches, is rolled and has its hand or foot turned to a look
/// of its own: both kinds come out at their shares together, the limb and its
/// end stay as placed, and the twists may be listed in any order.
#[test]
fn both_kinds_share_one_limb_in_any_order() {
    let rig = rig();
    let clip = rest(&rig);
    let (mut upper_most, mut end_most) = (0.0f32, 0.0f32);
    for limb in &LIMBS {
        let upper = line(&rig, limb.upper, limb.lower);
        let lower = line(&rig, limb.lower, limb.end);
        let at = |name: &str| Vec3::from_slice(&JOINTS[index(name)].2[9..]);
        let (root, end) = (at(limb.upper), at(limb.end));
        let side = (end - root).normalize().any_orthonormal_vector();
        for (roll, look) in [(70.0f32, -80.0f32), (-110.0, 40.0), (150.0, 130.0)] {
            let mut pose = AnimatedMeshPose {
                two_bone_ik: vec![TwoBoneIkConstraint {
                    root: index(limb.upper) as u32,
                    mid: index(limb.lower) as u32,
                    end: index(limb.end) as u32,
                    space: PoseSpace::Model,
                    target: (root + side * (end - root).length() * 0.6).to_array(),
                    pole: (root + end).to_array(),
                    weight: 1.0,
                }],
                overrides: vec![
                    turned(limb.upper, Quat::from_axis_angle(upper, roll.to_radians())),
                    JointOverride {
                        space: PoseSpace::Model,
                        additive: false,
                        rotation: Some(Quat::from_rotation_y(look.to_radians()).to_array()),
                        ..turned(limb.end, Quat::IDENTITY)
                    },
                ],
                ..AnimatedMeshPose::default()
            };
            let without = posed(&rig, &clip, &pose);
            let limb_by = limb_roll(&rig, &clip, &without, limb);
            let end_by = rolled(
                local(&rig, &without, limb.end) * clip[index(limb.end)].rotation.inverse(),
                lower,
            );
            upper_most = upper_most.max(limb_by.abs());
            end_most = end_most.max(end_by.abs());

            let listed = twists();
            let backwards: Vec<_> = listed.iter().rev().cloned().collect();
            let follow_first: Vec<_> = [JointTwistKind::Follow, JointTwistKind::Counter]
                .into_iter()
                .flat_map(|kind| listed.iter().filter(move |twist| twist.kind == kind))
                .cloned()
                .collect();
            for twists in [listed, backwards, follow_first] {
                pose.twists = twists;
                let drawn = posed(&rig, &clip, &pose);
                for (joint, share) in limb.counter {
                    assert_turned(&rig, &clip, &drawn, joint, upper, limb_by * share);
                }
                for (joint, share) in limb.follow {
                    assert_turned(&rig, &clip, &drawn, joint, lower, end_by * share);
                }
                assert_limb_kept(limb, &drawn, &without);
            }
        }
    }
    assert!(upper_most > 60.0, "no limb rolled far: {upper_most}");
    assert!(end_most > 60.0, "no hand or foot rolled far: {end_most}");
}

/// A clip that has rolled a limb most of the way round, its twist joints
/// baked at their shares, keeps them through half a turn: what is added on
/// top moves each by its share of the addition alone.
#[test]
fn twists_do_not_jump_as_a_limb_passes_half_a_turn() {
    let rig = rig();
    const BAKED: f32 = 170.0;
    for limb in &LIMBS {
        let upper = line(&rig, limb.upper, limb.lower);
        let lower = line(&rig, limb.lower, limb.end);
        let mut clip = rest(&rig);
        // A limb turns about its line in its own frame, a child about the
        // line in its parent's.
        let about = |axis: Vec3, degrees: f32| Quat::from_axis_angle(axis, degrees.to_radians());
        let limb_joint = &mut clip[index(limb.upper)].rotation;
        *limb_joint *= about(upper, BAKED);
        let end = &mut clip[index(limb.end)].rotation;
        *end = about(lower, BAKED) * *end;
        for (joint, share, axis) in limb
            .counter
            .map(|(joint, share)| (joint, share, upper))
            .into_iter()
            .chain(limb.follow.map(|(joint, share)| (joint, share, lower)))
        {
            let twist = &mut clip[index(joint)].rotation;
            *twist = about(axis, BAKED * share) * *twist;
        }
        let mut last: Option<Vec<Quat>> = None;
        for added in (0..=40).map(|step| step as f32) {
            let hand = about(lower, added) * clip[index(limb.end)].rotation;
            let pose = AnimatedMeshPose {
                overrides: vec![
                    turned(limb.upper, about(upper, added)),
                    JointOverride {
                        additive: false,
                        rotation: Some(hand.to_array()),
                        ..turned(limb.end, Quat::IDENTITY)
                    },
                ],
                twists: twists(),
                ..AnimatedMeshPose::default()
            };
            let drawn = posed(&rig, &clip, &pose);
            for (joint, share) in limb.counter {
                assert_turned(&rig, &clip, &drawn, joint, upper, added * share);
            }
            for (joint, share) in limb.follow {
                assert_turned(&rig, &clip, &drawn, joint, lower, added * share);
            }
            let now: Vec<Quat> = limb
                .counter
                .iter()
                .chain(&limb.follow)
                .map(|(joint, _)| local(&rig, &drawn, joint))
                .collect();
            if let Some(last) = &last {
                for (before, after) in last.iter().zip(&now) {
                    assert!(degrees_apart(*before, *after) < 1.0 + CLOSE);
                }
            }
            last = Some(now);
        }
    }
}

/// A clip that carries its own twists is drawn as it is while nothing is
/// added to it.
#[test]
fn twists_leave_an_untouched_clip_alone() {
    let rig = rig();
    let mut clip = rest(&rig);
    for (at, joint) in clip.iter_mut().enumerate() {
        joint.rotation *= Quat::from_rotation_x((at as f32 * 37.0).to_radians());
    }
    let pose = AnimatedMeshPose {
        twists: twists(),
        ..AnimatedMeshPose::default()
    };
    let drawn = posed(&rig, &clip, &pose);
    let bare = posed(&rig, &clip, &AnimatedMeshPose::default());
    for (at, (drawn, bare)) in drawn.iter().zip(&bare).enumerate() {
        assert!(drawn.abs_diff_eq(*bare, 1e-5), "{}", JOINTS[at].0);
    }
}

/// On a rig that hangs the next joint from a twist joint, the next joint
/// stays where it is: only the twist joint turns back.
#[test]
fn a_counter_twist_leaves_the_limb_hung_from_it_in_place() {
    let limb = &LIMBS[0];
    let rig = rig_with(|name| {
        if name == limb.lower {
            limb.counter[1].0
        } else {
            JOINTS[index(name)].1
        }
    });
    let clip = rest(&rig);
    let at = |name: &str| Vec3::from_slice(&JOINTS[index(name)].2[9..]);
    let axis = {
        let placed = posed(&rig, &clip, &AnimatedMeshPose::default())[index(limb.upper)];
        placed
            .inverse()
            .transform_vector3(at(limb.lower) - at(limb.upper))
            .normalize()
    };
    let mut pose = AnimatedMeshPose {
        overrides: vec![turned(
            limb.upper,
            Quat::from_axis_angle(axis, 70f32.to_radians()),
        )],
        ..AnimatedMeshPose::default()
    };
    let without = posed(&rig, &clip, &pose);
    pose.twists = twists();
    let drawn = posed(&rig, &clip, &pose);
    for (joint, share) in limb.counter {
        assert_turned(&rig, &clip, &drawn, joint, axis, 70.0 * share);
    }
    assert_limb_kept(limb, &drawn, &without);
}
