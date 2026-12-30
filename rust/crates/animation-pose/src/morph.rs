//! Morph target weights: which nodes have targets, where each one's weights
//! lie in a pose, and the weights clips, clip layers and the product give
//! them.
//!
//! Weights belong to a node, not to its mesh or to a target's name: two
//! nodes drawing one mesh, or two meshes with equally named targets, are
//! weighed apart. A pose carries them as one flat list with a range for each
//! node ([`MorphLayout`]), which the evaluator writes and a realizer reads.
//! The product knows the targets by their merged names.

use std::ops::Range;

use render_model::{AnimatedMeshPose, ClipAction, ClipLayerBlend};

use crate::clip::layer_times;
use crate::Clip;

/// The nodes of a document that have morph targets, and how a pose's
/// weights ([`render_model::EvaluatedPose::morph_weights`]) lie: node by
/// node, each target in its mesh's order. Empty without morph targets.
#[derive(Clone, Debug, Default)]
pub struct MorphLayout {
    /// The targets as the product weighs them, each name once, in the order
    /// meshes first give them. A target is named by its mesh's
    /// `extras.targetNames`, or by its position in the mesh (`"0"`, `"1"`, …).
    pub names: Vec<String>,
    /// In node order.
    pub nodes: Vec<MorphNode>,
    /// Every node's authored weights (`node.weights`, else `mesh.weights`,
    /// else 0), laid out as a pose's are.
    pub rest: Vec<f32>,
}

/// A node that has morph targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MorphNode {
    pub node: usize,
    /// Where its weights start in a pose's.
    pub first: usize,
    /// Each target's place in [`MorphLayout::names`].
    pub targets: Vec<u32>,
}

impl MorphNode {
    /// Its weights in a pose's.
    pub fn range(&self) -> Range<usize> {
        self.first..self.first + self.targets.len()
    }
}

impl MorphLayout {
    pub fn of(document: &gltf::Document) -> Self {
        let mut names: Vec<String> = Vec::new();
        let meshes: Vec<Vec<u32>> = document
            .meshes()
            .map(|mesh| {
                target_names(&mesh)
                    .into_iter()
                    .map(|name| {
                        let place = names.iter().position(|known| *known == name);
                        place.unwrap_or_else(|| {
                            names.push(name);
                            names.len() - 1
                        }) as u32
                    })
                    .collect()
            })
            .collect();
        let mut nodes = Vec::new();
        let mut rest = Vec::new();
        for node in document.nodes() {
            let Some(mesh) = node.mesh() else { continue };
            let targets = meshes[mesh.index()].clone();
            if targets.is_empty() {
                continue;
            }
            let first = rest.len();
            // Authored weights that do not fit the targets rest at 0, as the
            // import measured them.
            match node.weights().or_else(|| mesh.weights()) {
                Some(weights)
                    if weights.len() == targets.len()
                        && weights.iter().all(|weight| weight.is_finite()) =>
                {
                    rest.extend(weights);
                }
                _ => rest.resize(first + targets.len(), 0.0),
            }
            nodes.push(MorphNode {
                node: node.index(),
                first,
                targets,
            });
        }
        Self { names, nodes, rest }
    }

    /// `node`'s targets, when it has any.
    pub fn node(&self, node: usize) -> Option<&MorphNode> {
        let at = self.nodes.binary_search_by_key(&node, |morph| morph.node);
        at.ok().map(|at| &self.nodes[at])
    }

    /// `node`'s weights among `weights`, a pose's; at rest where those are
    /// not laid out for this mesh. Empty for a node without targets.
    pub fn weights_of<'a>(&'a self, node: usize, weights: &'a [f32]) -> &'a [f32] {
        let laid = if weights.len() == self.rest.len() {
            weights
        } else {
            &self.rest
        };
        self.node(node).map_or(&[], |morph| &laid[morph.range()])
    }

    /// A pose's weights: `actions` blended over the rest weights as
    /// [`crate::sample_locals`] blends transforms, then the clip layers and
    /// the product's own weights of `controls`. `rig` maps rig joints to
    /// nodes, for the layers' joint weights, and `index` finds a layer's clip.
    pub fn evaluate(
        &self,
        clips: &[Clip],
        actions: &[ClipAction],
        controls: &AnimatedMeshPose,
        rig: &[Option<usize>],
        index: &dyn Fn(&str) -> Option<usize>,
    ) -> Vec<f32> {
        if self.rest.is_empty() {
            return Vec::new();
        }
        let mut weights = self.sampled(clips, actions);
        self.lay(clips, &mut weights, controls, rig, index);
        self.weigh(&mut weights, controls);
        weights
    }

    fn sampled(&self, clips: &[Clip], actions: &[ClipAction]) -> Vec<f32> {
        let mut weights = self.rest.clone();
        // How much of each weight the clips so far have given.
        let mut given = vec![0.0f32; weights.len()];
        for (clip, time, share) in actions {
            let Some(clip) = clips.get(*clip).filter(|_| *share > 0.0) else {
                continue;
            };
            for channel in &clip.weights {
                let Some(node) = self.node(channel.node) else {
                    continue;
                };
                for (target, value) in channel.sample(*time) {
                    let at = node.first + target;
                    weights[at] = if given[at] == 0.0 {
                        value
                    } else {
                        weights[at] + (value - weights[at]) * (share / (given[at] + share))
                    };
                    given[at] += share;
                }
            }
        }
        for ((weight, given), rest) in weights.iter_mut().zip(given).zip(&self.rest) {
            if given > 0.0 && given < 1.0 {
                *weight = rest + (*weight - rest) * given;
            }
        }
        weights
    }

    /// The controls' clip layers over `weights`, as [`crate::layer_clips`]
    /// lays them over transforms: with joint weights, a layer moves a node's
    /// targets only where the node is a joint they list.
    fn lay(
        &self,
        clips: &[Clip],
        weights: &mut [f32],
        controls: &AnimatedMeshPose,
        rig: &[Option<usize>],
        index: &dyn Fn(&str) -> Option<usize>,
    ) {
        for layer in &controls.clip_layers {
            let Some(clip) = index(&layer.clip).and_then(|clip| clips.get(clip)) else {
                continue;
            };
            let (time, reference) = layer_times(layer, clip);
            for channel in &clip.weights {
                let Some(node) = self.node(channel.node) else {
                    continue;
                };
                let joint = |joint: u32| rig.get(joint as usize).copied().flatten();
                let mask = match layer.joint_weights.as_slice() {
                    [] => 1.0,
                    joints => (joints.iter().rev())
                        .find(|listed| joint(listed.joint) == Some(channel.node))
                        .map_or(0.0, |listed| listed.weight),
                };
                let share = layer.weight * mask;
                if share <= 0.0 {
                    continue;
                }
                match layer.blend {
                    ClipLayerBlend::Override => {
                        for (target, value) in channel.sample(time) {
                            let weight = &mut weights[node.first + target];
                            *weight += (value - *weight) * share;
                        }
                    }
                    ClipLayerBlend::Additive => {
                        let change = channel.sample(time).zip(channel.sample(reference));
                        for ((target, value), (_, from)) in change {
                            weights[node.first + target] += (value - from) * share;
                        }
                    }
                }
            }
        }
    }

    /// The product's weights over `weights`: each it lists goes to every
    /// node's target of that name, as much of it as its share takes.
    fn weigh(&self, weights: &mut [f32], controls: &AnimatedMeshPose) {
        if controls.morph_weights.is_empty() {
            return;
        }
        for node in &self.nodes {
            for (weight, &name) in weights[node.range()].iter_mut().zip(&node.targets) {
                let Some(own) = controls.morph_weights.get(name as usize) else {
                    continue;
                };
                let share = controls.morph_shares.get(name as usize).unwrap_or(&1.0);
                *weight = *weight * (1.0 - share) + own * share;
            }
        }
    }
}

/// The names of a mesh's morph targets, in its order: `extras.targetNames`,
/// or its position for one without.
fn target_names(mesh: &gltf::Mesh<'_>) -> Vec<String> {
    let count = mesh
        .primitives()
        .next()
        .map_or(0, |primitive| primitive.morph_targets().count());
    if count == 0 {
        return Vec::new();
    }
    let given = mesh.extras().as_ref().and_then(|extras| {
        let extras: gltf::json::Value = gltf::json::deserialize::from_str(extras.get()).ok()?;
        Some(extras.get("targetNames")?.as_array()?.clone())
    });
    (0..count)
        .map(|target| {
            given
                .as_ref()
                .and_then(|names| names.get(target)?.as_str())
                .filter(|name| !name.is_empty())
                .map_or_else(|| target.to_string(), str::to_owned)
        })
        .collect()
}
