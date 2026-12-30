//! A GLB's node hierarchy and clips, as pose evaluation reads them, and the
//! clips an animated mesh asset plays by descriptor id.

use std::collections::{HashMap, HashSet};

use glam::{Mat4, Quat, Vec3};
use gltf::animation::util::ReadOutputs;
use gltf::animation::Interpolation;
use render_model::{
    AnimatedMeshAsset, AnimationClipPackBinding, AnimationClipTranslationFit, PosedJoint, Transform,
};

use crate::{Channel, Clip, Hierarchy, Interp, MorphLayout, Path, Trs, WeightChannel};

/// One GLB node as pose evaluation reads it.
#[derive(Clone, Debug)]
pub struct RigNode {
    pub name: Option<String>,
    pub parent: Option<usize>,
    pub rest: Trs,
}

/// The JSON document and BIN chunk of a binary GLB, not validated (admitted
/// content is trusted). Animated meshes and clip packs reach a host only as
/// GLBs, declared by the API that admitted them, so the body is read as the
/// binary container and never tried as JSON glTF; a body that is not one is
/// the binary parser's error.
pub fn decode_glb(bytes: &[u8]) -> Result<gltf::Gltf, String> {
    let glb = gltf::binary::Glb::from_slice(bytes).map_err(|error| format!("glb: {error}"))?;
    let root = gltf::json::Root::from_slice(&glb.json).map_err(|error| format!("glb: {error}"))?;
    Ok(gltf::Gltf {
        document: gltf::Document::from_json_without_validation(root),
        blob: glb.bin.map(std::borrow::Cow::into_owned),
    })
}

/// A document's nodes with their rest transforms and parents, the order
/// that visits parents before children (the default scene's nodes only),
/// and the nodes whose parent link closed a cycle and was cut, for the
/// caller to report.
#[allow(clippy::type_complexity)]
pub fn decode_nodes(
    document: &gltf::Document,
) -> Result<(Vec<RigNode>, Vec<usize>, Vec<usize>), String> {
    let mut nodes: Vec<RigNode> = document
        .nodes()
        .map(|node| {
            let (translation, rotation, scale) = node.transform().decomposed();
            RigNode {
                name: node.name().map(str::to_owned),
                parent: None,
                rest: Trs {
                    translation: Vec3::from(translation),
                    rotation: Quat::from_array(rotation),
                    scale: Vec3::from(scale),
                },
            }
        })
        .collect();
    for node in document.nodes() {
        for child in node.children() {
            nodes[child.index()].parent = Some(node.index());
        }
    }
    // A node tree whose children form a cycle made this traversal, and every
    // walk up a node's parents, loop forever (a hang `catch_unwind` cannot
    // stop): the parent link closing a cycle is cut, and a node is visited
    // once. Each node is walked once, at the first walk reaching it.
    let mut reached = vec![usize::MAX; nodes.len()];
    let mut cut = Vec::new();
    for start in 0..nodes.len() {
        let mut at = start;
        while reached[at] == usize::MAX {
            reached[at] = start;
            match nodes[at].parent {
                Some(parent) if reached[parent] == start => {
                    nodes[at].parent = None;
                    cut.push(at);
                }
                Some(parent) => at = parent,
                None => {}
            }
        }
    }
    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next())
        .ok_or("glb: no scene")?;
    let mut order = Vec::new();
    let mut visited = vec![false; nodes.len()];
    let mut stack: Vec<usize> = scene.nodes().map(|node| node.index()).collect();
    stack.reverse();
    while let Some(index) = stack.pop() {
        if std::mem::replace(&mut visited[index], true) {
            continue;
        }
        order.push(index);
        let node = document.nodes().nth(index).expect("node index");
        let mut children: Vec<usize> = node.children().map(|child| child.index()).collect();
        children.reverse();
        stack.extend(children);
    }
    Ok((nodes, order, cut))
}

/// A document's clips, in document order. `morphs` is the document's
/// ([`MorphLayout::of`]).
pub fn decode_clips<'a>(
    document: &'a gltf::Document,
    morphs: &MorphLayout,
    data: impl Clone + Fn(gltf::Buffer<'a>) -> Option<&'a [u8]>,
) -> Vec<Clip> {
    let mut clips = Vec::new();
    for animation in document.animations() {
        let mut channels = Vec::new();
        let mut weights = Vec::new();
        let mut duration = 0.0f32;
        for channel in animation.channels() {
            let reader = channel.reader(data.clone());
            let Some(times) = reader.read_inputs() else {
                continue;
            };
            let times: Vec<f32> = times.collect();
            let interpolation = match channel.sampler().interpolation() {
                Interpolation::Step => Interp::Step,
                Interpolation::Linear => Interp::Linear,
                Interpolation::CubicSpline => Interp::CubicSpline,
            };
            let parts = if interpolation == Interp::CubicSpline {
                3
            } else {
                1
            };
            let node = channel.target().node().index();
            let (path, values): (Path, Vec<f32>) = match reader.read_outputs() {
                Some(ReadOutputs::Translations(values)) => {
                    (Path::Translation, values.flatten().collect())
                }
                Some(ReadOutputs::Rotations(values)) => {
                    (Path::Rotation, values.into_f32().flatten().collect())
                }
                Some(ReadOutputs::Scales(values)) => (Path::Scale, values.flatten().collect()),
                Some(ReadOutputs::MorphTargetWeights(values)) => {
                    let values: Vec<f32> = values.into_f32().collect();
                    let keys = times.len() * parts;
                    // A skeleton exported with its clips has no mesh on the
                    // node to say how many targets it has: its values do.
                    let targets = match morphs.node(node) {
                        Some(morph) => morph.targets.len(),
                        None => values.len().checked_div(keys).unwrap_or(0),
                    };
                    if keys == 0 || targets == 0 || values.len() < keys * targets {
                        continue;
                    }
                    duration = duration.max(times.last().copied().unwrap_or(0.0));
                    weights.push(WeightChannel {
                        node,
                        targets: (0..targets).collect(),
                        interpolation,
                        times,
                        values,
                    });
                    continue;
                }
                None => continue,
            };
            // Sampling reads each key's values, so a channel with no keys or
            // fewer values than its keys need is left out: two compares, not
            // a check of each key (a trusted import only warns of these).
            let width = if path == Path::Rotation { 4 } else { 3 };
            if times.is_empty() || values.len() < times.len() * width * parts {
                continue;
            }
            duration = duration.max(times.last().copied().unwrap_or(0.0));
            channels.push(Channel {
                node,
                path,
                interpolation,
                times,
                values,
            });
        }
        clips.push(Clip {
            name: animation.name().map(str::to_owned),
            duration,
            channels,
            weights,
        });
    }
    clips
}

/// A GLB's hierarchy, skin joints, clips and morph targets, without its
/// meshes.
#[derive(Clone, Debug)]
pub struct Rig {
    pub nodes: Vec<RigNode>,
    pub order: Vec<usize>,
    /// Each skin's joint nodes.
    pub skins: Vec<Vec<usize>>,
    pub clips: Vec<Clip>,
    pub morphs: MorphLayout,
    /// The nodes whose parent link closed a cycle and was cut as the rig
    /// decoded ([`decode_nodes`]): the hierarchy is not the document's.
    pub cut_parents: Vec<usize>,
}

impl Rig {
    /// Decodes an admitted GLB's rig. Admitted content is trusted and is not
    /// validated again; a document the gltf crate cannot walk is an error,
    /// not a panic.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        std::panic::catch_unwind(|| Self::decode_trusted(bytes))
            .unwrap_or_else(|_| Err("glb: the document could not be decoded".to_owned()))
    }

    fn decode_trusted(bytes: &[u8]) -> Result<Self, String> {
        let gltf = decode_glb(bytes)?;
        let blob = gltf.blob.as_deref();
        let data = |buffer: gltf::Buffer<'_>| match buffer.source() {
            gltf::buffer::Source::Bin => blob,
            gltf::buffer::Source::Uri(_) => None,
        };
        let document = &gltf.document;
        let (nodes, order, cut_parents) = decode_nodes(document)?;
        let skins = document
            .skins()
            .map(|skin| skin.joints().map(|joint| joint.index()).collect())
            .collect();
        let morphs = MorphLayout::of(document);
        let clips = decode_clips(document, &morphs, data);
        Ok(Self {
            nodes,
            order,
            skins,
            clips,
            morphs,
            cut_parents,
        })
    }
}

impl Hierarchy for Rig {
    fn node_count(&self) -> usize {
        self.nodes.len()
    }

    fn parent(&self, node: usize) -> Option<usize> {
        self.nodes[node].parent
    }

    fn rest(&self, node: usize) -> Trs {
        self.nodes[node].rest
    }

    fn name(&self, node: usize) -> Option<&str> {
        self.nodes[node].name.as_deref()
    }

    fn order(&self) -> &[usize] {
        &self.order
    }

    fn skin_joints(&self) -> Vec<usize> {
        self.skins.iter().flatten().copied().collect()
    }
}

/// One named skin joint of a GLB at rest, in model space.
#[derive(Clone, Debug, PartialEq)]
pub struct RestJoint {
    pub name: String,
    pub translation: [f32; 3],
    /// `[x, y, z, w]`.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

impl Rig {
    /// Each uniquely named skin joint at rest in model space, and the model
    /// space transform the skin's root joints hang from: the frames of the
    /// nodes above them, identity when they are at the scene's top.
    pub fn rest_joints(&self) -> (Vec<RestJoint>, Transform) {
        let mut world = vec![Mat4::IDENTITY; self.nodes.len()];
        for &node in &self.order {
            let local = self.nodes[node].rest.matrix();
            world[node] = match self.nodes[node].parent {
                Some(parent) => world[parent] * local,
                None => local,
            };
        }
        let mut joints: Vec<(String, usize)> = joint_nodes(self).into_iter().collect();
        joints.sort();
        let above = joints
            .iter()
            .map(|(_, node)| *node)
            .find(|&node| {
                self.nodes[node]
                    .parent
                    .is_none_or(|parent| !self.skin_joints().contains(&parent))
            })
            .and_then(|root| self.nodes[root].parent)
            .map_or(Mat4::IDENTITY, |parent| world[parent]);
        let rest = joints
            .into_iter()
            .map(|(name, node)| {
                let (scale, rotation, translation) = world[node].to_scale_rotation_translation();
                RestJoint {
                    name,
                    translation: translation.to_array(),
                    rotation: rotation.to_array(),
                    scale: scale.to_array(),
                }
            })
            .collect();
        (rest, transform_of(above))
    }
}

/// The skin joints retained children attach to, by name: a name shared by
/// two different joints names neither. Nodes that are not skin joints never
/// take a joint's name. Rendering and GLB export attach by this rule.
pub fn joint_nodes<H: Hierarchy + ?Sized>(model: &H) -> HashMap<String, usize> {
    let mut joint_counts: HashMap<String, Vec<usize>> = HashMap::new();
    for joint in model.skin_joints() {
        if let Some(name) = model.name(joint) {
            let entry = joint_counts.entry(name.to_owned()).or_default();
            if !entry.contains(&joint) {
                entry.push(joint);
            }
        }
    }
    joint_counts
        .into_iter()
        .filter_map(|(name, nodes)| (nodes.len() == 1).then(|| (name, nodes[0])))
        .collect()
}

/// Where a clip pack's channels bind in the primary model, by node name.
/// `asset-import` approved the pack against the primary's rig, whose joint
/// identities are skin joint node names (unique among joints, never
/// synthesized). A skin joint therefore takes its name over any other node
/// that shares it; other named nodes bind by name as well.
fn channel_targets<H: Hierarchy + ?Sized>(model: &H) -> HashMap<&str, usize> {
    let mut targets: HashMap<&str, usize> = (0..model.node_count())
        .filter_map(|index| model.name(index).map(|name| (name, index)))
        .collect();
    for joint in model.skin_joints() {
        if let Some(name) = model.name(joint) {
            targets.insert(name, joint);
        }
    }
    targets
}

/// Resource identity of an admitted GLB (`sha256:<hex>` names `<kind>/<hex>`).
pub fn resource_identity(kind: &str, identity: Option<&str>) -> Option<String> {
    Some(format!("{kind}/{}", render_model::content_name(identity?)))
}

/// What a caller reports for `label`'s nodes whose parent link closed a
/// cycle and was cut as the GLB decoded ([`Rig::cut_parents`]).
pub fn cut_parent_repairs(label: &str, cut: &[usize]) -> Vec<String> {
    cut.iter()
        .map(|node| format!("{label}: node {node}'s parent link closed a cycle and was cut"))
        .collect()
}

/// The clips `asset` plays, by descriptor id: `primary`'s own clips (from
/// `own`, in document order) by name, then its clip packs', whose channels
/// bind to the primary by node name, a weight channel's targets to the
/// node's (among `morphs`, the primary's) by target name. `pack_bytes` gives
/// a clip pack's GLB by resource identity (`clip-pack-resource/<hex>`).
/// Beside the clips come the repairs made decoding the packs
/// ([`cut_parent_repairs`]), for the caller to report.
#[allow(clippy::type_complexity)]
pub fn asset_clips<H: Hierarchy + ?Sized, B: AsRef<[u8]>>(
    asset: &AnimatedMeshAsset,
    primary: &H,
    morphs: &MorphLayout,
    own: Vec<Clip>,
    mut pack_bytes: impl FnMut(&str) -> Option<B>,
) -> Result<(HashMap<String, Clip>, Vec<String>), String> {
    let names = |clips: &[Clip]| -> HashMap<String, usize> {
        clips
            .iter()
            .enumerate()
            .filter_map(|(index, clip)| clip.name.clone().map(|name| (name, index)))
            .collect()
    };
    let mut clips = HashMap::new();
    let mut repairs = Vec::new();
    let own_names = names(&own);
    let mut own: Vec<Option<Clip>> = own.into_iter().map(Some).collect();
    for descriptor in &asset.clips {
        let name = descriptor.name.as_deref().unwrap_or(&descriptor.id);
        if let Some(clip) = own_names.get(name).and_then(|index| own[*index].take()) {
            clips.insert(descriptor.id.clone(), clip);
        }
    }
    let by_name = channel_targets(primary);
    let primary_joints: HashSet<usize> = primary.skin_joints().into_iter().collect();
    for pack in &asset.clip_packs {
        let identity = resource_identity("clip-pack-resource", Some(pack.identity.as_str()))
            .ok_or_else(|| format!("clip pack {} has no identity", pack.asset))?;
        let bytes =
            pack_bytes(&identity).ok_or_else(|| format!("resource {identity} is not available"))?;
        let pack_rig = Rig::decode(bytes.as_ref())?;
        repairs.extend(cut_parent_repairs(&pack.asset, &pack_rig.cut_parents));
        let pack_names = names(&pack_rig.clips);
        let mut pack_clips: Vec<Option<Clip>> = pack_rig.clips.iter().cloned().map(Some).collect();
        for descriptor in &pack.clips {
            let name = descriptor.name.as_deref().unwrap_or(&descriptor.id);
            let Some(mut clip) = pack_names
                .get(name)
                .and_then(|index| pack_clips[*index].take())
            else {
                continue;
            };
            let by_joint_names = pack.binding == AnimationClipPackBinding::JointNames;
            let pack_joints: HashSet<usize> = pack_rig.skin_joints().into_iter().collect();
            clip.channels.retain_mut(|channel| {
                let name = pack_rig.nodes[channel.node].name.as_deref();
                let Some(node) = name.and_then(|name| by_name.get(name)) else {
                    return false;
                };
                // Bound by joint names, a top joint's values are in the frame
                // of the nodes above it that are not joints (a Z-up export's
                // armature): carried into the primary's frame for the joint.
                if by_joint_names {
                    let fold = above_joints(primary, *node, &primary_joints).inverse()
                        * above_joints(&pack_rig, channel.node, &pack_joints);
                    if !fold.abs_diff_eq(Mat4::IDENTITY, 1e-6) {
                        fold_channel(channel, &fold);
                    }
                }
                // Bound by joint names, a translation the clip holds still
                // is the pack skeleton's bone length, not motion: the
                // primary keeps its own.
                if by_joint_names && channel.path == Path::Translation && !moves(channel) {
                    return false;
                }
                for fit in &pack.translation_fits {
                    if fit.clip == descriptor.id
                        && name == Some(fit.joint.as_str())
                        && channel.path == Path::Translation
                    {
                        fit_translation(channel, fit);
                    }
                }
                channel.node = *node;
                true
            });
            clip.weights = (clip.weights.iter())
                .filter_map(|channel| bind_weights(channel, &pack_rig, primary, morphs))
                .collect();
            clips.insert(descriptor.id.clone(), clip);
        }
    }
    Ok((clips, repairs))
}

/// A clip pack's weight channel on the primary's node of the same name that
/// has morph targets, weighing the targets both nodes name alike; `None` when
/// there are none. A pack node without targets of its own, as a skeleton
/// exported with its clips has, weighs the primary's by their place.
fn bind_weights<H: Hierarchy + ?Sized>(
    channel: &WeightChannel,
    pack: &Rig,
    primary: &H,
    morphs: &MorphLayout,
) -> Option<WeightChannel> {
    let name = pack.nodes[channel.node].name.as_deref()?;
    let bound = (morphs.nodes.iter()).rfind(|morph| primary.name(morph.node) == Some(name))?;
    let own = pack.morphs.node(channel.node);
    // Each value the primary's node takes: its place in the channel's keys,
    // and the target it weighs.
    let kept: Vec<(usize, usize)> = (0..channel.targets.len())
        .filter_map(|at| {
            let target = match own {
                Some(own) => {
                    let name = &pack.morphs.names[own.targets[at] as usize];
                    let named = |place: &u32| morphs.names[*place as usize] == *name;
                    bound.targets.iter().position(named)?
                }
                None => (at < bound.targets.len()).then_some(at)?,
            };
            Some((at, target))
        })
        .collect();
    (!kept.is_empty()).then(|| WeightChannel {
        node: bound.node,
        targets: kept.iter().map(|(_, target)| *target).collect(),
        interpolation: channel.interpolation,
        times: channel.times.clone(),
        values: (channel.values.chunks_exact(channel.targets.len()))
            .flat_map(|values| kept.iter().map(|(at, _)| values[*at]))
            .collect(),
    })
}

/// For a top joint (one whose parent is not a joint) the static placement of
/// the nodes above it, at rest; identity for any other node.
fn above_joints<H: Hierarchy + ?Sized>(model: &H, node: usize, joints: &HashSet<usize>) -> Mat4 {
    let mut parent = model.parent(node);
    if parent.is_some_and(|parent| joints.contains(&parent)) {
        return Mat4::IDENTITY;
    }
    let mut frame = Mat4::IDENTITY;
    while let Some(index) = parent {
        frame = model.rest(index).matrix() * frame;
        parent = model.parent(index);
    }
    frame
}

/// A channel's values carried by `fold`: a translation as a point (a cubic
/// spline's tangents as vectors), a rotation turned by its rotation. Scale
/// channels stay as they are.
fn fold_channel(channel: &mut Channel, fold: &Mat4) {
    let (_, turn, _) = fold.to_scale_rotation_translation();
    let cubic = channel.interpolation == Interp::CubicSpline;
    match channel.path {
        Path::Translation => {
            for (index, value) in channel.values.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let tangent = cubic && index % 3 != 1;
                let vector = Vec3::from_array(*value);
                let moved = if tangent {
                    fold.transform_vector3(vector)
                } else {
                    fold.transform_point3(vector)
                };
                *value = moved.to_array();
            }
        }
        Path::Rotation => {
            for (index, value) in channel.values.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let tangent = cubic && index % 3 != 1;
                let rotation = Quat::from_array(*value);
                // A tangent turns with the value it leads to.
                let turned = if tangent {
                    turn * rotation
                } else {
                    (turn * rotation).normalize()
                };
                *value = turned.to_array();
            }
        }
        Path::Scale => {}
    }
}

/// Whether a translation channel's values change over its keys (a cubic
/// spline's tangents count).
fn moves(channel: &Channel) -> bool {
    let cubic = channel.interpolation == Interp::CubicSpline;
    let stride = if cubic { 9 } else { 3 };
    let first = channel.values.get(if cubic { 3..6 } else { 0..3 });
    channel.values.chunks_exact(stride).any(|key| {
        let (value, tangents) = if cubic {
            (&key[3..6], [&key[0..3], &key[6..9]])
        } else {
            (&key[0..3], [&[][..], &[][..]])
        };
        first.is_some_and(|first| value.iter().zip(first).any(|(a, b)| (a - b).abs() > 1e-6))
            || tangents
                .iter()
                .flat_map(|t| t.iter())
                .any(|t| t.abs() > 1e-6)
    })
}

/// A translation channel's keys `t` as `scale * t + offset`; a cubic
/// spline's tangents scale without the offset.
fn fit_translation(channel: &mut Channel, fit: &AnimationClipTranslationFit) {
    let cubic = channel.interpolation == Interp::CubicSpline;
    for (index, value) in channel.values.iter_mut().enumerate() {
        let axis = index % 3;
        let tangent = cubic && (index / 3) % 3 != 1;
        *value = *value * fit.scale[axis] + if tangent { 0.0 } else { fit.offset[axis] };
    }
}

/// The node of each rig joint, in rig order (`AnimationRigSignature`): what
/// pose controls and joint reads index.
pub fn rig_nodes<H: Hierarchy + ?Sized>(
    asset: &AnimatedMeshAsset,
    model: &H,
) -> Vec<Option<usize>> {
    let joints = joint_nodes(model);
    asset
        .rig
        .iter()
        .flat_map(|rig| &rig.joints)
        .map(|joint| joints.get(&joint.id).copied())
        .collect()
}

/// A matrix as an Engine transform (translation, normalized rotation,
/// scale). A matrix scaled to 0 on an axis has no rotation to read and reads
/// the identity.
pub fn transform_of(value: Mat4) -> Transform {
    let (scale, rotation, translation) = value.to_scale_rotation_translation();
    let rotation = rotation.normalize();
    Transform {
        translation: translation.to_array(),
        rotation: if rotation.is_finite() {
            rotation
        } else {
            Quat::IDENTITY
        }
        .to_array(),
        scale: scale.to_array(),
    }
}

/// An Engine transform as a matrix. A zero or non-finite rotation is the
/// identity.
pub fn transform_matrix(transform: &Transform) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        Vec3::from_array(transform.scale),
        crate::pose::rotation_of(transform.rotation),
        Vec3::from_array(transform.translation),
    )
}

/// Each rig joint of a posed model (node transforms in instance space), in
/// the instance's space and placed in the scene by `world`. A joint the
/// model does not name is at the instance's origin.
pub fn posed_joints(rig: &[Option<usize>], pose: &[Mat4], world: Mat4) -> Vec<PosedJoint> {
    rig.iter()
        .map(|node| {
            let model = node
                .and_then(|node| pose.get(node).copied())
                .unwrap_or(Mat4::IDENTITY);
            PosedJoint {
                model: transform_of(model),
                world: transform_of(world * model),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A body is read as the GLB the API declared, never tried as JSON glTF:
    /// a JSON document is the binary parser's error.
    #[test]
    fn a_json_body_is_not_read_as_gltf() {
        let json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"name":"root"}]}"#;
        let error = Rig::decode(json)
            .map(|_| ())
            .expect_err("JSON is not a GLB");
        assert!(error.starts_with("glb: "), "{error}");
    }

    /// A one-node GLB whose clip has a good translation channel, a rotation
    /// channel with fewer values than its keys and, with `empty_keys`, a scale
    /// channel with no keys: what a trusted import only warns of.
    fn uneven_clip_glb(empty_keys: bool) -> Vec<u8> {
        let mut bin = Vec::new();
        for value in [
            0.0f32, 1.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"name":"root"}],
            "buffers":[{"byteLength":48}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":8},{"buffer":0,"byteOffset":8,"byteLength":24},{"buffer":0,"byteOffset":32,"byteLength":16}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]},
                {"bufferView":1,"componentType":5126,"count":2,"type":"VEC3"},
                {"bufferView":0,"componentType":5126,"count":0,"type":"SCALAR"},
                {"bufferView":2,"componentType":5126,"count":1,"type":"VEC4"}],
            "animations":[{"name":"uneven","samplers":[{"input":0,"output":1},{"input":2,"output":1},{"input":0,"output":3}],
                "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}},
                    {"sampler":2,"target":{"node":0,"path":"rotation"}},
                    {"sampler":1,"target":{"node":0,"path":"scale"}}]}]}"#;
        let json = if empty_keys {
            json.to_owned()
        } else {
            json.replace(
                r#",
                    {"sampler":1,"target":{"node":0,"path":"scale"}}"#,
                "",
            )
        };
        let mut json = json.into_bytes();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        glb
    }

    /// #11549: a node tree whose children form a cycle (0 → 1 → 2 → 1)
    /// decodes, each node once and with acyclic parents, instead of looping
    /// forever.
    #[test]
    fn a_cyclic_node_tree_decodes_each_node_once() {
        let glb = cyclic_glb();
        let document = decode_glb(&glb).unwrap().document;
        let (nodes, order, cut) = decode_nodes(&document).unwrap();
        assert_eq!(order, [0, 1, 2]);
        // Node 1's parent is 2 (the last to name it) and 2's is 1: 2's link
        // closes the cycle, is cut and is named for the caller to report.
        assert_eq!(cut, [2]);
        assert_eq!(Rig::decode(&glb).unwrap().cut_parents, [2]);
        for start in 0..nodes.len() {
            let mut at = Some(start);
            for _ in 0..=nodes.len() {
                at = at.and_then(|node| nodes[node].parent);
            }
            assert_eq!(at, None, "node {start}'s parents end");
        }
    }

    /// A JSON-only GLB of `nodes`.
    fn nodes_glb(nodes: &str) -> Vec<u8> {
        let mut json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":{nodes}}}"#
        )
        .into_bytes();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&((20 + json.len()) as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json);
        glb
    }

    /// Nodes 0 → 1 → 2 → 1: node 2's parent link closes the cycle.
    fn cyclic_glb() -> Vec<u8> {
        nodes_glb(r#"[{"children":[1]},{"children":[2]},{"children":[1]}]"#)
    }

    fn animated_asset(packs: Vec<render_model::AnimationClipPack>) -> AnimatedMeshAsset {
        AnimatedMeshAsset {
            asset: "animated-mesh/fixture".to_owned(),
            runtime_format: Default::default(),
            identity: Some("fixture".to_owned()),
            clips: Vec::new(),
            rig: None,
            clip_packs: packs,
            default_clip: None,
            embedded_material_slots: Vec::new(),
            material_slots: Vec::new(),
            bounds: render_model::MeshBoundsDescriptor {
                min: [0.0; 3],
                max: [1.0; 3],
            },
            deferred: false,
            splat_color_sets: 0,
        }
    }

    /// Posing without a renderer, a cyclic GLB or clip pack is posed with
    /// the closing link cut, and the cut comes back to the caller naming
    /// the asset or pack and the node.
    #[test]
    fn a_pose_model_reports_the_links_its_glb_and_clip_packs_cut() {
        let cyclic = cyclic_glb();
        let model =
            crate::PoseModel::decode(&animated_asset(Vec::new()), &cyclic, |_| None::<Vec<u8>>)
                .unwrap();
        assert_eq!(
            model.repairs(),
            ["animated-mesh/fixture: node 2's parent link closed a cycle and was cut"]
        );

        let pack = render_model::AnimationClipPack {
            asset: "animation-clip-pack/cyclic".to_owned(),
            runtime_format: Default::default(),
            identity: "cyclic".to_owned(),
            rig: render_model::AnimationRigSignature {
                joints: Vec::new(),
                bind_rest: Vec::new(),
            },
            clips: Vec::new(),
            provenance: render_model::AnimationClipPackProvenance {
                producer: "fixture".to_owned(),
                source_identity: "cyclic".to_owned(),
                target_identity: "fixture".to_owned(),
                license: "CC0".to_owned(),
            },
            binding: Default::default(),
            translation_fits: Vec::new(),
        };
        let acyclic = nodes_glb(r#"[{"children":[1]},{}]"#);
        let model = crate::PoseModel::decode(&animated_asset(vec![pack]), &acyclic, |identity| {
            (identity == "clip-pack-resource/cyclic").then(|| cyclic.clone())
        })
        .unwrap();
        assert_eq!(
            model.repairs(),
            ["animation-clip-pack/cyclic: node 2's parent link closed a cycle and was cut"]
        );
    }

    /// Sampling reads each key's values, so decoding leaves out a channel
    /// with no keys or too few values, and what is left samples at any time.
    #[test]
    fn a_channel_with_too_few_values_is_left_out() {
        check_uneven_clip(&uneven_clip_glb(false));
    }

    /// gltf 1.4.1 reads a zero-count accessor as no items in release, but its
    /// own overflow check panics on one in a debug build, so this runs in
    /// release only (`cargo test --release`).
    #[cfg(not(debug_assertions))]
    #[test]
    fn a_channel_with_no_keys_is_left_out() {
        check_uneven_clip(&uneven_clip_glb(true));
    }

    fn check_uneven_clip(glb: &[u8]) {
        let rig = Rig::decode_trusted(glb).unwrap();
        let clip = &rig.clips[0];
        assert_eq!(clip.channels.len(), 1);
        assert_eq!(clip.channels[0].path, Path::Translation);
        assert_eq!(clip.duration, 1.0);
        for time in [-1.0, 0.0, 0.5, 1.0, 9.0, f32::NAN, f32::INFINITY] {
            let value = clip.channels[0].sample_vec3(time);
            assert!(value.is_finite(), "{time}: {value}");
        }
        let locals = crate::clip::sample_locals(&rig, &rig.clips, &[(0, 1.0, f32::NAN)]);
        assert!(locals[0].translation.is_finite());
    }

    fn node(name: &str) -> RigNode {
        RigNode {
            name: Some(name.to_owned()),
            parent: None,
            rest: Trs {
                translation: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::ONE,
            },
        }
    }

    #[test]
    fn clip_pack_channels_bind_to_the_skin_joint_that_shares_a_name() {
        // The joint comes first and a mesh node reuses its name; binding by
        // "last named node wins" would move the joint's channels to the mesh.
        let model = Rig {
            nodes: vec![node("RightHand"), node("RightHand"), node("Hips")],
            order: vec![0, 1, 2],
            skins: vec![vec![0, 2]],
            clips: Vec::new(),
            morphs: MorphLayout::default(),
            cut_parents: Vec::new(),
        };
        let targets = channel_targets(&model);
        assert_eq!(targets["RightHand"], 0);
        assert_eq!(targets["Hips"], 2);
    }
}
