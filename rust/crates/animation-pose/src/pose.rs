//! Pose controls (`AnimatedMeshPose`) over a sampled clip pose: two-bone IK,
//! then joint overrides and twists, composed into instance-space node
//! transforms.
//! Skinning and joint attachments read the result.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use render_model::{
    AnimatedMeshPose, JointOverride, JointTwist, JointTwistKind, PlacedJoint, PlacedPoseLayer,
    PoseSpace, TwoBoneIkConstraint,
};

use crate::{Hierarchy, Trs};

/// A presentation position or direction.
fn vec3(value: [f32; 3]) -> Vec3 {
    Vec3::from_array(value)
}

/// A presentation rotation as `[x, y, z, w]`, normalized. A zero or
/// non-finite one is the identity.
pub(crate) fn rotation_of(value: [f32; 4]) -> Quat {
    let rotation = Quat::from_array(value);
    let length_squared = rotation.length_squared();
    if length_squared.is_finite() && length_squared > f32::MIN_POSITIVE {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Lengths below this are degenerate (metres, or the rig's units).
const DEGENERATE: f32 = 1e-6;
/// How far short of full extension (and of full fold) an IK chain stops, as
/// a fraction of its length, so the bend plane stays defined.
const REACH_MARGIN: f32 = 1e-4;

/// Instance-space transforms of `locals`, parents first. Nodes outside the
/// scene keep the identity.
pub fn compose<H: Hierarchy + ?Sized>(model: &H, locals: &[Trs]) -> Vec<Mat4> {
    let mut posed = vec![Mat4::IDENTITY; model.node_count()];
    for &index in model.order() {
        let local = locals[index].matrix();
        posed[index] = match model.parent(index) {
            Some(parent) => posed[parent] * local,
            None => local,
        };
    }
    posed
}

/// One two-bone IK chain as its solve saw it, for joint reads and the IK
/// overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IkSolve {
    /// The target in instance space.
    pub target: Vec3,
    /// The chain's end node, when the rig names it.
    pub end: Option<usize>,
    /// The target lay beyond the chain's reach and the solve straightened
    /// the chain toward it.
    pub straightened: bool,
}

/// The sampled `locals` under `pose`: IK in order, then overrides, then
/// twists, then layers, then the overrides' scales, composed. `rig` maps rig joint indices to nodes; `world` places the
/// instance, for `World` values. A joint the rig does not name is skipped.
/// `solves`, when given, receives each IK chain in order, and `unlayered`
/// the pose before the layers when there are any.
pub fn controlled<H: Hierarchy + ?Sized>(
    model: &H,
    rig: &[Option<usize>],
    mut locals: Vec<Trs>,
    pose: &AnimatedMeshPose,
    world: Mat4,
    mut solves: Option<&mut Vec<IkSolve>>,
    unlayered: Option<&mut Vec<Mat4>>,
) -> Vec<Mat4> {
    if let Some(solves) = solves.as_deref_mut() {
        solves.clear();
    }
    if !pose.controls() {
        return compose(model, &locals);
    }
    let to_model = world.inverse();
    let node = |joint: u32| rig.get(joint as usize).copied().flatten();
    // Twists measure each roll from the clip pose.
    let sampled = (!pose.twists.is_empty()).then(|| compose(model, &locals));
    for ik in &pose.two_bone_ik {
        let (target, pole) = match ik.space {
            PoseSpace::World => (
                to_model.transform_point3(vec3(ik.target)),
                to_model.transform_point3(vec3(ik.pole)),
            ),
            _ => (vec3(ik.target), vec3(ik.pole)),
        };
        let end = node(ik.end);
        let straightened = match (node(ik.root), node(ik.mid), end) {
            (Some(root), Some(mid), Some(end)) => {
                solve_two_bone(model, &mut locals, [root, mid, end], ik, target, pole)
            }
            _ => false,
        };
        if let Some(solves) = solves.as_deref_mut() {
            solves.push(IkSolve {
                target,
                end,
                straightened,
            });
        }
    }
    let mut by_node: HashMap<usize, Vec<&JointOverride>> = HashMap::new();
    for joint in &pose.overrides {
        if let Some(index) = node(joint.joint) {
            by_node.entry(index).or_default().push(joint);
        }
    }
    let mut posed = evaluate(model, &locals, &by_node, world, to_model);
    if let Some(sampled) = &sampled {
        // Parents first, so a twist joint under another listed one settles
        // after the turn it inherits.
        let mut rank = vec![usize::MAX; model.node_count()];
        for (at, &index) in model.order().iter().enumerate() {
            rank[index] = at;
        }
        let mut twists: Vec<_> = pose
            .twists
            .iter()
            .filter_map(|twist| {
                Some((
                    [node(twist.joint)?, node(twist.from)?, node(twist.to)?],
                    twist,
                ))
            })
            .collect();
        twists.sort_by_key(|([joint, _, _], _)| rank[*joint]);
        for (nodes, twist) in twists {
            share_twist(model, &mut posed, sampled, nodes, twist);
        }
    }
    if let Some(unlayered) = unlayered.filter(|_| !pose.layers.is_empty()) {
        unlayered.clone_from(&posed);
    }
    for layer in &pose.layers {
        posed = blend_layer(model, &posed, layer, &node, to_model);
    }
    scale_joints(model, &mut posed, &by_node);
    posed
}

/// Turns `joint` (with its descendants, except `to`'s subtree) about its
/// origin until it has rolled the twist's share of its roll since `sampled`,
/// about the line from `from` to `to`: `to`'s relative to `from`, or for a
/// counter-twist `from`'s relative to its parent. A turn it inherited from a
/// listed twist joint above it counts toward its share.
fn share_twist<H: Hierarchy + ?Sized>(
    model: &H,
    posed: &mut [Mat4],
    sampled: &[Mat4],
    [joint, from, to]: [usize; 3],
    twist: &JointTwist,
) {
    let rotation = |placed: Mat4| placed.to_scale_rotation_translation().1.normalize();
    let origin = |placed: Mat4| placed.w_axis.truncate();
    let line = origin(posed[to]) - origin(posed[from]);
    if line.length() < DEGENERATE {
        return;
    }
    let base = rotation(posed[from]);
    let axis = (base.inverse() * line).normalize();
    let wrap = |angle: f32| {
        (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
    };
    // A change of rotation's twist part about `axis`.
    let about = |change: Quat, axis: Vec3| wrap(2.0 * change.xyz().dot(axis).atan2(change.w));
    // A node's roll since the clip, seen from `from`.
    let roll = |posed: &[Mat4], node: usize| {
        let now = base.inverse() * rotation(posed[node]);
        let clip = rotation(sampled[from]).inverse() * rotation(sampled[node]);
        about(now * clip.inverse(), axis)
    };
    let shared = match twist.kind {
        JointTwistKind::Follow => roll(posed, to),
        // `from`'s own, seen from its parent and taken in `from`'s frame,
        // where the line to `to` stands still as the limb swings.
        JointTwistKind::Counter => {
            let seen = |posed: &[Mat4]| {
                let parent = model
                    .parent(from)
                    .map_or(Quat::IDENTITY, |parent| rotation(posed[parent]));
                parent.inverse() * rotation(posed[from])
            };
            about(seen(sampled).inverse() * seen(posed), axis)
        }
    };
    let angle = wrap(shared * twist.share - roll(posed, joint));
    let turn = Quat::from_axis_angle(line.normalize(), angle);
    let pivot = origin(posed[joint]);
    let turned =
        Mat4::from_translation(pivot) * Mat4::from_quat(turn) * Mat4::from_translation(-pivot);
    let mut moved = vec![false; posed.len()];
    for &node in model.order() {
        moved[node] =
            node == joint || (node != to && model.parent(node).is_some_and(|parent| moved[parent]));
        if moved[node] {
            posed[node] = turned * posed[node];
        }
    }
}

/// Factors closer to 1 than this leave a joint as drawn, so a scale of 1
/// draws the pose exactly.
const UNSCALED: f32 = 1e-6;

/// Each node's override scales, in list order and each at its own weight,
/// applied to its local scale about the node as `posed` places it; its
/// descendants follow. Children go first, so a parent scaled to 0 never has
/// to be undone to scale a child. An axis the pose below already scales to 0
/// stays 0, and a mirrored one stays mirrored.
fn scale_joints<H: Hierarchy + ?Sized>(
    model: &H,
    posed: &mut [Mat4],
    by_node: &HashMap<usize, Vec<&JointOverride>>,
) {
    for &index in model.order().iter().rev() {
        let Some(joints) = by_node.get(&index) else {
            continue;
        };
        if joints.iter().all(|joint| joint.scale.is_none()) {
            continue;
        }
        let placed = posed[index];
        let local = model
            .parent(index)
            .map_or(placed, |parent| posed[parent].inverse() * placed);
        let (from, _, _) = local.to_scale_rotation_translation();
        let mut scale = from;
        for joint in joints {
            if let Some(value) = joint.scale {
                let target = if joint.additive {
                    scale * value
                } else {
                    // A mirrored axis stays mirrored.
                    from.signum() * value
                };
                scale = scale.lerp(target, joint.weight);
            }
        }
        let factor = Vec3::select(
            from.abs().cmpgt(Vec3::splat(DEGENERATE)),
            scale / from,
            Vec3::ONE,
        );
        if !factor.is_finite() || factor.abs_diff_eq(Vec3::ONE, UNSCALED) {
            continue;
        }
        let about = placed * Mat4::from_scale(factor) * placed.inverse();
        let mut moved = vec![false; posed.len()];
        moved[index] = true;
        for &node in model.order() {
            if node != index && !model.parent(node).is_some_and(|parent| moved[parent]) {
                continue;
            }
            moved[node] = true;
            posed[node] = if node == index {
                placed * Mat4::from_scale(factor)
            } else {
                about * posed[node]
            };
        }
    }
}

/// Each node's overrides in list order, parents first, each at its own
/// weight. A placing value moves the joint from where the pose below puts it
/// toward its placement.
fn evaluate<H: Hierarchy + ?Sized>(
    model: &H,
    locals: &[Trs],
    by_node: &HashMap<usize, Vec<&JointOverride>>,
    world: Mat4,
    to_model: Mat4,
) -> Vec<Mat4> {
    let mut posed = vec![Mat4::IDENTITY; model.node_count()];
    for &index in model.order() {
        let parent = model.parent(index).map(|parent| posed[parent]);
        let compose = |local: &Trs| parent.map_or(local.matrix(), |parent| parent * local.matrix());
        let mut local = locals[index];
        let mut placed = compose(&local);
        for joint in by_node.get(&index).map_or(&[][..], Vec::as_slice) {
            if joint.space == PoseSpace::Local {
                override_local(&mut local, joint);
                placed = compose(&local);
            } else {
                placed = override_placed(placed, joint, world, to_model, joint.weight);
                local = trs(parent.map_or(placed, |parent| parent.inverse() * placed));
            }
        }
        posed[index] = placed;
    }
    posed
}

/// `posed` with `layer`'s joints placed, mixed in by the layer's weight as
/// one pose: each placed joint's transform relative to its parent moves from
/// its value in `posed` toward its value with every layer joint placed.
fn blend_layer<H: Hierarchy + ?Sized>(
    model: &H,
    posed: &[Mat4],
    layer: &PlacedPoseLayer,
    node: &impl Fn(u32) -> Option<usize>,
    to_model: Mat4,
) -> Vec<Mat4> {
    let placements: HashMap<usize, &PlacedJoint> = layer
        .joints
        .iter()
        .filter_map(|joint| Some((node(joint.joint)?, joint)))
        .collect();
    let relative = |posed: &[Mat4], index: usize| {
        trs(match model.parent(index) {
            Some(parent) => posed[parent].inverse() * posed[index],
            None => posed[index],
        })
    };
    // The pose below, as transforms relative to each parent.
    let below: Vec<Trs> = (0..model.node_count())
        .map(|index| relative(posed, index))
        .collect();
    // The same pose with every layer joint placed.
    let mut placed = vec![Mat4::IDENTITY; model.node_count()];
    for &index in model.order() {
        let parent = model.parent(index).map(|parent| placed[parent]);
        let local = below[index].matrix();
        placed[index] = match placements.get(&index) {
            Some(joint) => {
                let (scale, _, _) = posed[index].to_scale_rotation_translation();
                let (_, rotation, translation) = (to_model
                    * Mat4::from_rotation_translation(
                        rotation_of(joint.rotation),
                        vec3(joint.translation),
                    ))
                .to_scale_rotation_translation();
                Mat4::from_scale_rotation_translation(scale, rotation, translation)
            }
            None => parent.map_or(local, |parent| parent * local),
        };
    }
    let weight = layer.weight;
    let blended: Vec<Trs> = (0..model.node_count())
        .map(|index| {
            if !placements.contains_key(&index) {
                return below[index];
            }
            let target = relative(&placed, index);
            let from = below[index];
            Trs {
                translation: from.translation.lerp(target.translation, weight),
                rotation: from.rotation.slerp(target.rotation, weight).normalize(),
                scale: from.scale.lerp(target.scale, weight),
            }
        })
        .collect();
    compose(model, &blended)
}

fn trs(matrix: Mat4) -> Trs {
    let (scale, rotation, translation) = matrix.to_scale_rotation_translation();
    Trs {
        translation,
        rotation: rotation.normalize(),
        scale,
    }
}

fn override_local(local: &mut Trs, joint: &JointOverride) {
    if let Some(rotation) = joint.rotation {
        let rotation = rotation_of(rotation);
        let target = if joint.additive {
            local.rotation * rotation
        } else {
            rotation
        };
        local.rotation = local.rotation.slerp(target, joint.weight).normalize();
    }
    if let Some(translation) = joint.translation {
        let translation = vec3(translation);
        let target = if joint.additive {
            local.translation + translation
        } else {
            translation
        };
        local.translation = local.translation.lerp(target, joint.weight);
    }
}

/// `placed` (instance space) moved toward a `Model` or `World` value by
/// `weight`; the joint keeps its scale.
fn override_placed(
    placed: Mat4,
    joint: &JointOverride,
    world: Mat4,
    to_model: Mat4,
    weight: f32,
) -> Mat4 {
    let (scale, rotation, translation) = placed.to_scale_rotation_translation();
    // Additive: the value turns the joint about its own origin, and moves
    // it, along that space's axes, on top of where it stands.
    let value = |current_rotation: Quat, current_translation: Vec3| {
        (
            joint.rotation.map_or(current_rotation, |value| {
                if joint.additive {
                    rotation_of(value) * current_rotation
                } else {
                    rotation_of(value)
                }
            }),
            joint.translation.map_or(current_translation, |value| {
                if joint.additive {
                    current_translation + vec3(value)
                } else {
                    vec3(value)
                }
            }),
        )
    };
    let (target_rotation, target_translation) = match joint.space {
        PoseSpace::World => {
            let (_, world_rotation, world_translation) =
                (world * placed).to_scale_rotation_translation();
            let (world_rotation, world_translation) = value(world_rotation, world_translation);
            let target = Mat4::from_rotation_translation(world_rotation, world_translation);
            let (_, rotation, translation) = (to_model * target).to_scale_rotation_translation();
            (rotation, translation)
        }
        _ => value(rotation, translation),
    };
    let rotation = if joint.rotation.is_some() {
        rotation.slerp(target_rotation, weight).normalize()
    } else {
        rotation
    };
    let translation = if joint.translation.is_some() {
        translation.lerp(target_translation, weight)
    } else {
        translation
    };
    Mat4::from_scale_rotation_translation(scale, rotation, translation)
}

/// Rotate `root` so `mid` lies on the bend the pole selects, then `mid` so
/// `end` reaches `target`, each by the constraint's weight. `target` and
/// `pole` are in instance space. Answers whether the target lay beyond
/// reach, so the chain was straightened toward it.
fn solve_two_bone<H: Hierarchy + ?Sized>(
    model: &H,
    locals: &mut [Trs],
    [root, mid, end]: [usize; 3],
    ik: &TwoBoneIkConstraint,
    target: Vec3,
    pole: Vec3,
) -> bool {
    if ik.weight <= 0.0 {
        return false;
    }
    let posed = compose(model, locals);
    let origin = |node: usize, posed: &[Mat4]| posed[node].w_axis.truncate();
    let (a, b, c) = (
        origin(root, &posed),
        origin(mid, &posed),
        origin(end, &posed),
    );
    let upper = (b - a).length();
    let lower = (c - b).length();
    let reach = (target - a).length();
    // Written so a NaN length fails it too: a NaN pose (a zero rotation key
    // normalises to NaN) would otherwise reach the reach clamp below, and
    // `f32::clamp` panics on a NaN bound, aborting the product call.
    if !(upper >= DEGENERATE && lower >= DEGENERATE && reach >= DEGENERATE) {
        return false;
    }
    let direction = (target - a) / reach;
    let span = upper + lower;
    let longest = span * (1.0 - REACH_MARGIN);
    let straightened = reach > longest;
    // `max` then `min`, not `f32::clamp`: when one bone is shorter than the
    // margin the shortest reach exceeds the longest, and `clamp` panics on
    // bounds out of order. The chain then reaches as far as it can.
    let distance = reach
        .max((upper - lower).abs() + span * REACH_MARGIN)
        .min(longest);
    let off_axis = |point: Vec3| {
        let offset = point - a;
        offset - direction * offset.dot(direction)
    };
    let bend = [off_axis(pole), off_axis(b)]
        .into_iter()
        .find(|bend| bend.length() > DEGENERATE)
        .map_or_else(|| direction.any_orthonormal_vector(), Vec3::normalize);
    let cos = ((upper * upper + distance * distance - lower * lower) / (2.0 * upper * distance))
        .clamp(-1.0, 1.0);
    let sin = (1.0 - cos * cos).max(0.0).sqrt();
    let mid_goal = a + (direction * cos + bend * sin) * upper;
    let end_goal = a + direction * distance;

    let turn = Quat::from_rotation_arc((b - a) / upper, (mid_goal - a) / upper);
    rotate_about(
        model,
        locals,
        &posed,
        root,
        Quat::IDENTITY.slerp(turn, ik.weight),
    );
    let posed = compose(model, locals);
    let (b, c) = (origin(mid, &posed), origin(end, &posed));
    let (from, to) = (c - b, end_goal - b);
    if from.length() < DEGENERATE || to.length() < DEGENERATE {
        return straightened;
    }
    let turn = Quat::from_rotation_arc(from.normalize(), to.normalize());
    rotate_about(
        model,
        locals,
        &posed,
        mid,
        Quat::IDENTITY.slerp(turn, ik.weight),
    );
    straightened
}

/// Turn `node` by the instance-space rotation `turn` about its own origin,
/// rewriting its local transform; its descendants follow.
fn rotate_about<H: Hierarchy + ?Sized>(
    model: &H,
    locals: &mut [Trs],
    posed: &[Mat4],
    node: usize,
    turn: Quat,
) {
    let placed = posed[node];
    let pivot = placed.w_axis.truncate();
    let turned = Mat4::from_translation(pivot)
        * Mat4::from_quat(turn)
        * Mat4::from_translation(-pivot)
        * placed;
    let local = match model.parent(node) {
        Some(parent) => posed[parent].inverse() * turned,
        None => turned,
    };
    let (scale, rotation, translation) = local.to_scale_rotation_translation();
    locals[node] = Trs {
        translation,
        rotation: rotation.normalize(),
        scale,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rig, RigNode};

    /// A three-joint arm along +X, one unit per bone, with a hand at x = 2.
    fn arm() -> Rig {
        let node = |name: &str, parent: Option<usize>, x: f32| RigNode {
            name: Some(name.to_owned()),
            parent,
            rest: Trs {
                translation: Vec3::new(x, 0.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        };
        Rig {
            nodes: vec![
                node("shoulder", None, 0.0),
                node("elbow", Some(0), 1.0),
                node("hand", Some(1), 1.0),
            ],
            order: vec![0, 1, 2],
            skins: Vec::new(),
            clips: Vec::new(),
            morphs: Default::default(),
            cut_parents: Vec::new(),
        }
    }

    fn rest(model: &Rig) -> Vec<Trs> {
        model.nodes.iter().map(|node| node.rest).collect()
    }

    fn ik(target: Vec3, pole: Vec3, weight: f32) -> AnimatedMeshPose {
        AnimatedMeshPose {
            twists: Vec::new(),
            clip_layers: Vec::new(),
            two_bone_ik: vec![TwoBoneIkConstraint {
                root: 0,
                mid: 1,
                end: 2,
                space: PoseSpace::Model,
                target: target.to_array(),
                pole: pole.to_array(),
                weight,
            }],
            overrides: Vec::new(),
            layers: Vec::new(),
            cuts: Vec::new(),
            morph_weights: Vec::new(),
            morph_shares: Vec::new(),
        }
    }

    const RIG: [Option<usize>; 3] = [Some(0), Some(1), Some(2)];

    /// The evaluator without its IK report.
    fn controlled(
        model: &Rig,
        rig: &[Option<usize>],
        locals: Vec<Trs>,
        pose: &AnimatedMeshPose,
        world: Mat4,
    ) -> Vec<Mat4> {
        super::controlled(model, rig, locals, pose, world, None, None)
    }

    fn position(posed: &[Mat4], node: usize) -> Vec3 {
        posed[node].w_axis.truncate()
    }

    #[test]
    fn the_hand_reaches_a_moving_target_and_the_elbow_stays_on_the_pole_side() {
        let model = arm();
        let pole = Vec3::new(0.5, 0.0, -3.0);
        let mut previous: Option<Vec3> = None;
        for step in 0..=60 {
            let angle = step as f32 / 60.0 * std::f32::consts::TAU;
            let target = Vec3::new(1.2 + 0.4 * angle.cos(), 0.6 * angle.sin(), 0.3);
            let posed = controlled(
                &model,
                &RIG,
                rest(&model),
                &ik(target, pole, 1.0),
                Mat4::IDENTITY,
            );
            assert!(
                position(&posed, 2).distance(target) < 1e-3,
                "step {step}: hand {:?} misses {target:?}",
                position(&posed, 2)
            );
            let elbow = position(&posed, 1);
            assert!(
                (elbow.length() - 1.0).abs() < 1e-4,
                "the upper arm keeps its length"
            );
            let axis = target.normalize();
            let bend = (elbow - axis * elbow.dot(axis)).normalize();
            let side = (pole - axis * pole.dot(axis)).normalize();
            assert!(
                bend.dot(side) > 0.99,
                "step {step}: the elbow bends toward the pole"
            );
            if let Some(previous) = previous {
                assert!(elbow.distance(previous) < 0.25, "step {step}: no flip");
            }
            previous = Some(elbow);
        }
    }

    #[test]
    fn an_unreachable_target_straightens_the_arm_toward_it_and_weight_zero_changes_nothing() {
        let model = arm();
        let target = Vec3::new(0.0, 5.0, 0.0);
        let posed = controlled(
            &model,
            &RIG,
            rest(&model),
            &ik(target, Vec3::Z, 1.0),
            Mat4::IDENTITY,
        );
        let hand = position(&posed, 2);
        assert!(hand.normalize().dot(Vec3::Y) > 0.999 && hand.length() > 1.99);
        let untouched = controlled(
            &model,
            &RIG,
            rest(&model),
            &ik(target, Vec3::Z, 0.0),
            Mat4::IDENTITY,
        );
        assert_eq!(untouched, compose(&model, &rest(&model)));
    }

    #[test]
    fn a_nan_pose_skips_its_chain_instead_of_panicking() {
        let model = arm();
        let mut locals = rest(&model);
        // A zero rotation key, as a clip samples it.
        locals[1].rotation = Quat::from_xyzw(0.0, 0.0, 0.0, 0.0).normalize();
        assert!(locals[1].rotation.is_nan());
        let mut solves = Vec::new();
        super::controlled(
            &model,
            &RIG,
            locals,
            &ik(Vec3::new(1.0, 1.0, 0.0), Vec3::Z, 1.0),
            Mat4::IDENTITY,
            Some(&mut solves),
            None,
        );
        assert!(!solves[0].straightened, "the NaN chain is skipped");
    }

    #[test]
    fn a_bone_shorter_than_the_reach_margin_solves_without_panicking() {
        let mut model = arm();
        model.nodes[2].rest.translation.x = 5e-5;
        let target = Vec3::new(0.5, 0.5, 0.0);
        let posed = controlled(
            &model,
            &RIG,
            rest(&model),
            &ik(target, Vec3::Z, 1.0),
            Mat4::IDENTITY,
        );
        assert!(position(&posed, 2).is_finite());
    }

    #[test]
    fn a_recorded_pose_records_each_chains_target_and_whether_it_straightened() {
        let model = arm();
        let world = Mat4::from_translation(Vec3::new(3.0, 0.0, 0.0));
        let mut pose = ik(Vec3::new(1.0, 1.0, 0.0), Vec3::Z, 1.0);
        pose.two_bone_ik.push(pose.two_bone_ik[0].clone());
        pose.two_bone_ik[1].space = PoseSpace::World;
        pose.two_bone_ik[1].target = [3.0, 5.0, 0.0];
        let mut solves = Vec::new();
        super::controlled(
            &model,
            &RIG,
            rest(&model),
            &pose,
            world,
            Some(&mut solves),
            None,
        );
        assert_eq!(
            solves,
            [
                IkSolve {
                    target: Vec3::new(1.0, 1.0, 0.0),
                    end: Some(2),
                    straightened: false,
                },
                IkSolve {
                    target: Vec3::new(0.0, 5.0, 0.0),
                    end: Some(2),
                    straightened: true,
                },
            ]
        );
        pose.two_bone_ik.clear();
        super::controlled(
            &model,
            &RIG,
            rest(&model),
            &pose,
            world,
            Some(&mut solves),
            None,
        );
        assert!(solves.is_empty(), "a pose without IK records no chains");
    }

    #[test]
    fn a_world_target_is_solved_in_the_instance_space_it_lands_in() {
        let model = arm();
        let world = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            Quat::from_rotation_y(0.7),
            Vec3::new(10.0, 0.0, -4.0),
        );
        let target = world.transform_point3(Vec3::new(1.0, 1.0, 0.0));
        let mut pose = ik(target, world.transform_point3(Vec3::Z), 1.0);
        pose.two_bone_ik[0].space = PoseSpace::World;
        let posed = controlled(&model, &RIG, rest(&model), &pose, world);
        assert!(world.transform_point3(position(&posed, 2)).distance(target) < 1e-3);
    }

    #[test]
    fn overrides_blend_locally_or_place_a_joint_whose_children_follow() {
        let model = arm();
        let curl = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let half = AnimatedMeshPose {
            overrides: vec![JointOverride {
                joint: 1,
                space: PoseSpace::Local,
                additive: true,
                rotation: Some(curl.to_array()),
                translation: None,
                scale: None,
                weight: 0.5,
            }],
            ..AnimatedMeshPose::default()
        };
        let posed = controlled(&model, &RIG, rest(&model), &half, Mat4::IDENTITY);
        let forearm = position(&posed, 2) - position(&posed, 1);
        let quarter = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4) * Vec3::X;
        assert!(forearm.distance(quarter) < 1e-5, "half of a 90 degree curl");

        let world = Mat4::from_translation(Vec3::new(0.0, 3.0, 0.0));
        let placed = AnimatedMeshPose {
            overrides: vec![JointOverride {
                joint: 1,
                space: PoseSpace::World,
                additive: false,
                rotation: Some(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array()),
                translation: Some([5.0, 3.0, 0.0]),
                scale: None,
                weight: 1.0,
            }],
            ..AnimatedMeshPose::default()
        };
        let posed = controlled(&model, &RIG, rest(&model), &placed, world);
        assert!(position(&posed, 1).distance(Vec3::new(5.0, 0.0, 0.0)) < 1e-5);
        assert!(
            position(&posed, 2).distance(Vec3::new(5.0, 1.0, 0.0)) < 1e-5,
            "the hand follows the placed elbow"
        );
    }

    /// An additive `Model` override turns a joint about its own origin
    /// around the model's axes, on top of its pose: the elbow stays put and
    /// the forearm, pointing along +x, turns 90 degrees about +z to +y.
    #[test]
    fn an_additive_model_override_turns_a_joint_about_the_models_axes() {
        let model = arm();
        let turned = AnimatedMeshPose {
            overrides: vec![JointOverride {
                joint: 1,
                space: PoseSpace::Model,
                additive: true,
                rotation: Some(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array()),
                translation: Some([0.0, 0.5, 0.0]),
                scale: None,
                weight: 1.0,
            }],
            ..AnimatedMeshPose::default()
        };
        let resting = Vec3::new(1.0, 0.0, 0.0);
        let posed = controlled(&model, &RIG, rest(&model), &turned, Mat4::IDENTITY);
        assert!(position(&posed, 1).distance(resting + Vec3::new(0.0, 0.5, 0.0)) < 1e-5);
        let forearm = position(&posed, 2) - position(&posed, 1);
        assert!(forearm.normalize().distance(Vec3::Y) < 1e-5, "{forearm}");
    }

    fn shift(joint: u32, space: PoseSpace, additive: bool, x: f32, weight: f32) -> JointOverride {
        JointOverride {
            joint,
            space,
            additive,
            rotation: None,
            translation: Some([x, 0.0, 0.0]),
            scale: None,
            weight,
        }
    }

    #[test]
    fn one_joints_overrides_apply_in_list_order_across_spaces() {
        let model = arm();
        let placed_then_added = AnimatedMeshPose {
            overrides: vec![
                shift(0, PoseSpace::Model, false, 5.0, 1.0),
                shift(0, PoseSpace::Local, true, 1.0, 1.0),
            ],
            ..AnimatedMeshPose::default()
        };
        let posed = controlled(
            &model,
            &RIG,
            rest(&model),
            &placed_then_added,
            Mat4::IDENTITY,
        );
        assert!(position(&posed, 0).distance(Vec3::new(6.0, 0.0, 0.0)) < 1e-5);

        let mut added_then_placed = placed_then_added.clone();
        added_then_placed.overrides.reverse();
        let posed = controlled(
            &model,
            &RIG,
            rest(&model),
            &added_then_placed,
            Mat4::IDENTITY,
        );
        assert!(position(&posed, 0).distance(Vec3::new(5.0, 0.0, 0.0)) < 1e-5);

        // An orientation, then a turn after it, keeps the turn.
        let quarter = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let oriented_then_turned = AnimatedMeshPose {
            overrides: vec![
                JointOverride {
                    joint: 1,
                    space: PoseSpace::Model,
                    additive: false,
                    rotation: Some(quarter.to_array()),
                    translation: None,
                    scale: None,
                    weight: 1.0,
                },
                JointOverride {
                    joint: 1,
                    space: PoseSpace::Local,
                    additive: true,
                    rotation: Some(quarter.to_array()),
                    translation: None,
                    scale: None,
                    weight: 1.0,
                },
            ],
            ..AnimatedMeshPose::default()
        };
        let posed = controlled(
            &model,
            &RIG,
            rest(&model),
            &oriented_then_turned,
            Mat4::IDENTITY,
        );
        let forearm = position(&posed, 2) - position(&posed, 1);
        assert!(forearm.distance(-Vec3::X) < 1e-5, "{forearm:?}");
    }

    fn scaled(joint: u32, additive: bool, scale: f32, weight: f32) -> JointOverride {
        JointOverride {
            joint,
            space: PoseSpace::Local,
            additive,
            rotation: None,
            translation: None,
            scale: Some(scale),
            weight,
        }
    }

    #[test]
    fn a_scaled_joint_scales_its_subtree_about_itself() {
        let model = arm();
        let pose = |overrides| AnimatedMeshPose {
            overrides,
            ..AnimatedMeshPose::default()
        };
        let unposed = compose(&model, &rest(&model));
        let posed =
            |overrides| controlled(&model, &RIG, rest(&model), &pose(overrides), Mat4::IDENTITY);

        let collapsed = posed(vec![scaled(1, false, 0.0, 1.0)]);
        assert_eq!(collapsed[0], unposed[0], "the shoulder is as it was");
        assert_eq!(position(&collapsed, 1), Vec3::X);
        assert_eq!(collapsed[1].transform_vector3(Vec3::ONE), Vec3::ZERO);
        assert_eq!(
            position(&collapsed, 2),
            Vec3::X,
            "the hand collapses into the elbow"
        );
        assert_eq!(collapsed[2].transform_vector3(Vec3::ONE), Vec3::ZERO);

        assert_eq!(posed(vec![scaled(1, false, 1.0, 1.0)]), unposed);
        let half = posed(vec![scaled(1, false, 0.0, 0.5)]);
        assert!(position(&half, 2).distance(Vec3::new(1.5, 0.0, 0.0)) < 1e-5);
        let doubled = posed(vec![scaled(1, true, 2.0, 1.0)]);
        assert!(position(&doubled, 2).distance(Vec3::new(3.0, 0.0, 0.0)) < 1e-5);

        // A child scaled under a parent scaled to 0 stays collapsed.
        let both = posed(vec![scaled(0, false, 0.0, 1.0), scaled(1, false, 2.0, 1.0)]);
        assert!(both.iter().all(|node| node.is_finite()));
        assert_eq!(position(&both, 2), Vec3::ZERO);
    }

    #[test]
    fn a_mirrored_joint_scales_and_stays_mirrored() {
        let mut model = arm();
        model.nodes[1].rest.scale = Vec3::new(-1.0, 1.0, 1.0);
        let unposed = compose(&model, &rest(&model));
        let posed = |scale: f32| {
            let pose = AnimatedMeshPose {
                overrides: vec![scaled(1, false, scale, 1.0)],
                ..AnimatedMeshPose::default()
            };
            controlled(&model, &RIG, rest(&model), &pose, Mat4::IDENTITY)
        };
        let collapsed = posed(0.0);
        assert_eq!(collapsed[1].transform_vector3(Vec3::ONE), Vec3::ZERO);
        assert_eq!(position(&collapsed, 2), position(&collapsed, 1));
        assert_eq!(posed(1.0), unposed, "scale 1 keeps the mirror");
        let doubled = posed(2.0);
        assert!(doubled[1].determinant() < 0.0, "still mirrored");
        assert!(position(&doubled, 2).distance(Vec3::new(-1.0, 0.0, 0.0)) < 1e-5);
    }

    /// A layer placing the arm's three joints at x = `x0`, `x0`+1, `x0`+2.
    fn layer(x0: f32, weight: f32) -> PlacedPoseLayer {
        PlacedPoseLayer {
            weight,
            joints: (0..3)
                .map(|joint| PlacedJoint {
                    joint,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    translation: [x0 + joint as f32, 0.0, 0.0],
                })
                .collect(),
        }
    }

    fn assert_arm_at(posed: &[Mat4], x0: f32, case: &str) {
        for joint in 0..3 {
            let expected = Vec3::new(x0 + joint as f32, 0.0, 0.0);
            assert!(
                position(posed, joint).distance(expected) < 1e-4,
                "{case}: joint {joint} at {:?}, expected {expected:?}",
                position(posed, joint)
            );
        }
    }

    #[test]
    fn a_layer_blends_its_joints_as_one_pose_without_stretching_their_bones() {
        let model = arm();
        for (weight, x0) in [(0.0, 0.0), (0.5, 5.0), (1.0, 10.0)] {
            let pose = AnimatedMeshPose {
                layers: vec![layer(10.0, weight)],
                ..AnimatedMeshPose::default()
            };
            let posed = controlled(&model, &RIG, rest(&model), &pose, Mat4::IDENTITY);
            assert_arm_at(&posed, x0, &format!("weight {weight}"));
        }
    }

    #[test]
    fn a_layer_blends_over_the_product_placements_below_it() {
        let model = arm();
        // The product places the shoulder at x = 2; a ragdoll lying in that
        // same pose changes nothing at any weight.
        let placed = |layer: Option<PlacedPoseLayer>| AnimatedMeshPose {
            overrides: vec![shift(0, PoseSpace::World, false, 2.0, 1.0)],
            layers: layer.into_iter().collect(),
            ..AnimatedMeshPose::default()
        };
        for weight in [0.0, 0.5, 1.0] {
            let posed = controlled(
                &model,
                &RIG,
                rest(&model),
                &placed(Some(layer(2.0, weight))),
                Mat4::IDENTITY,
            );
            assert_arm_at(&posed, 2.0, &format!("same pose at {weight}"));
        }
        // A different layer pose at weight 0 leaves the product's pose, and
        // at 0.5 sits halfway between the two.
        let posed = controlled(
            &model,
            &RIG,
            rest(&model),
            &placed(Some(layer(10.0, 0.0))),
            Mat4::IDENTITY,
        );
        assert_arm_at(&posed, 2.0, "weight 0");
        let posed = controlled(
            &model,
            &RIG,
            rest(&model),
            &placed(Some(layer(10.0, 0.5))),
            Mat4::IDENTITY,
        );
        assert_arm_at(&posed, 6.0, "weight 0.5");
    }

    #[test]
    fn each_overrides_weight_is_its_own() {
        let model = arm();
        let child = shift(1, PoseSpace::Model, false, 11.0, 1.0);
        let alone = AnimatedMeshPose {
            overrides: vec![child.clone()],
            ..AnimatedMeshPose::default()
        };
        let posed = controlled(&model, &RIG, rest(&model), &alone, Mat4::IDENTITY);
        assert!(position(&posed, 1).distance(Vec3::new(11.0, 0.0, 0.0)) < 1e-5);
        // A zero-weight ancestor changes nothing, and a half-weight one
        // leaves the full-weight child on its target.
        for (weight, root) in [(0.0, 0.0), (0.5, 5.0)] {
            let pose = AnimatedMeshPose {
                overrides: vec![
                    shift(0, PoseSpace::Model, false, 10.0, weight),
                    child.clone(),
                ],
                ..AnimatedMeshPose::default()
            };
            let posed = controlled(&model, &RIG, rest(&model), &pose, Mat4::IDENTITY);
            assert!(position(&posed, 0).distance(Vec3::new(root, 0.0, 0.0)) < 1e-5);
            assert!(
                position(&posed, 1).distance(Vec3::new(11.0, 0.0, 0.0)) < 1e-5,
                "ancestor weight {weight}: child at {:?}",
                position(&posed, 1)
            );
        }
    }

    /// A forearm along +X with a twist joint between the elbow and the hand
    /// (node 3) and one beside the hand (node 4), as rigs place them.
    fn forearm() -> Rig {
        let node = |parent: Option<usize>, x: f32| RigNode {
            name: None,
            parent,
            rest: Trs {
                translation: Vec3::new(x, 0.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        };
        Rig {
            nodes: vec![
                node(None, 0.0),
                node(Some(0), 1.0),
                node(Some(3), 0.5),
                node(Some(1), 0.5),
                node(Some(1), 0.25),
                node(Some(2), 0.1),
            ],
            order: vec![0, 1, 3, 2, 4, 5],
            skins: Vec::new(),
            clips: Vec::new(),
            morphs: Default::default(),
            cut_parents: Vec::new(),
        }
    }

    #[test]
    fn twist_joints_take_their_share_of_the_hands_roll_since_the_clip() {
        let model = forearm();
        let rig = [0, 1, 2, 3, 4, 5].map(Some);
        // The clip already rolls the hand 30 degrees about the forearm.
        let mut locals = rest(&model);
        locals[2].rotation = Quat::from_rotation_x(30f32.to_radians());
        let target = Quat::from_rotation_x(-60f32.to_radians()) * Quat::from_rotation_z(0.3);
        let pose = AnimatedMeshPose {
            overrides: vec![JointOverride {
                joint: 2,
                space: PoseSpace::Model,
                additive: false,
                rotation: Some(target.to_array()),
                translation: None,
                scale: None,
                weight: 1.0,
            }],
            twists: [(3, 0.5), (4, 0.25)]
                .map(|(joint, share)| JointTwist {
                    joint,
                    from: 1,
                    to: 2,
                    share,
                    kind: JointTwistKind::Follow,
                })
                .to_vec(),
            ..AnimatedMeshPose::default()
        };
        let posed = controlled(&model, &rig, locals, &pose, Mat4::IDENTITY);
        let rotation = |node: usize| posed[node].to_scale_rotation_translation().1;
        // Exact near zero, unlike `angle_between`'s arccosine.
        let degrees_off =
            |a: Quat, b: Quat| 2.0 * (a.inverse() * b).xyz().length().asin().to_degrees();
        // -60 from +30: a roll of -90 about the forearm.
        for (node, degrees) in [(3, -45.0f32), (4, -22.5)] {
            let expected = Quat::from_rotation_x(degrees.to_radians());
            assert!(
                degrees_off(rotation(node), expected) < 0.01,
                "twist joint {node}: {:?}",
                rotation(node).to_euler(glam::EulerRot::XYZ)
            );
        }
        // The hand keeps its target and its place; its finger follows it.
        assert!(degrees_off(rotation(2), target) < 0.01);
        assert!(position(&posed, 2).distance(Vec3::new(2.0, 0.0, 0.0)) < 1e-5);
        let finger = Vec3::new(2.0, 0.0, 0.0) + target * Vec3::new(0.1, 0.0, 0.0);
        assert!(position(&posed, 5).distance(finger) < 1e-5);
    }

    #[test]
    fn a_twist_joint_under_another_ends_at_its_own_share() {
        // The elbow, twist joints A and B in a chain along the forearm, then
        // the hand.
        let node = |parent: Option<usize>, x: f32| RigNode {
            name: None,
            parent,
            rest: Trs {
                translation: Vec3::new(x, 0.0, 0.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        };
        let model = Rig {
            nodes: vec![
                node(None, 0.0),
                node(Some(0), 1.0),
                node(Some(1), 0.3),
                node(Some(2), 0.3),
                node(Some(3), 0.4),
            ],
            order: vec![0, 1, 2, 3, 4],
            skins: Vec::new(),
            clips: Vec::new(),
            morphs: Default::default(),
            cut_parents: Vec::new(),
        };
        let rig = [0, 1, 2, 3, 4].map(Some);
        let degrees_off =
            |a: Quat, b: Quat| 2.0 * (a.inverse() * b).xyz().length().asin().to_degrees();
        for roll in [90.0f32, -90.0] {
            let target = Quat::from_rotation_x(roll.to_radians());
            for listed in [[(2, 0.25), (3, 0.5)], [(3, 0.5), (2, 0.25)]] {
                let pose = AnimatedMeshPose {
                    overrides: vec![JointOverride {
                        joint: 4,
                        space: PoseSpace::Model,
                        additive: false,
                        rotation: Some(target.to_array()),
                        translation: None,
                        scale: None,
                        weight: 1.0,
                    }],
                    twists: listed
                        .map(|(joint, share)| JointTwist {
                            joint,
                            from: 1,
                            to: 4,
                            share,
                            kind: JointTwistKind::Follow,
                        })
                        .to_vec(),
                    ..AnimatedMeshPose::default()
                };
                let posed = controlled(&model, &rig, rest(&model), &pose, Mat4::IDENTITY);
                let rotation = |node: usize| posed[node].to_scale_rotation_translation().1;
                for (node, share) in [(2, 0.25), (3, 0.5)] {
                    let expected = Quat::from_rotation_x((roll * share).to_radians());
                    assert!(
                        degrees_off(rotation(node), expected) < 0.01,
                        "roll {roll}, listed {listed:?}: joint {node} at {:?}",
                        rotation(node).to_euler(glam::EulerRot::XYZ)
                    );
                }
                assert!(degrees_off(rotation(4), target) < 0.01);
                assert!(position(&posed, 4).distance(Vec3::new(2.0, 0.0, 0.0)) < 1e-5);
            }
        }
    }
}
