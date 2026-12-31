//! Animated meshes: GLB assets, instances drawn in the poses the Engine
//! evaluated for them, skinning, joint attachments, and the bounds facts
//! the runtime reads back.
//!
//! **Poses.** This renderer never evaluates a pose. The Engine evaluates
//! each instance's pose once per settled call (`animation_pose::AnimatedScene`)
//! and publishes it as `SetEvaluatedPose`: each GLB node's transform in the
//! instance's space, a severed piece's nodes, and the IK chains for
//! inspection. An instance without a pose that fits its mesh draws at rest.
//!
//! **Cost.** A pose is realized when a new one arrives and a frame draws:
//! rigid (unskinned) GLB nodes upload their geometry once per asset and move
//! by their part's local matrix; skinned primitives are skinned on the CPU
//! into the instance's own vertex buffer. A held pose costs nothing per
//! frame.
//!
//! **Morph targets.** A pose weighs each node's targets
//! (`animation_pose::MorphLayout`), and they move the node's vertices before
//! its skin does. A morphed primitive on a node without a skin has vertices
//! of the instance's own as a skinned one has, moved in the node's space, and
//! is drawn in the node's place as a rigid one is (`GlbPrimitive::deforms`).
//!
//! **Motion.** While frames draw motion (`motion.rs`), a new pose is skinned
//! into a second buffer, so the one the last frame drew stays as it was and
//! the motion reads each vertex's previous position from it
//! (`SkinnedHistory`). Once the new pose has drawn, the motion reads the
//! current vertices again: a held pose has no skinning motion. Nodes drawn
//! rigid, severed pieces and children on joints are parts that move, so
//! their previous models (`motion.rs`) are the previous pose's; a ragdoll is
//! a pose like any other.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use glam::{Mat4, Vec3};
use render_model::{
    AnimatedMeshAsset, AnimatedMeshInspection, AnimatedMeshInstanceDescriptor, EvaluatedPose,
    MaterialAlphaModeDescriptor, MaterialInstanceParameters, RenderHandle,
    RenderMaterialDescriptor, SceneKind,
};

use crate::apply::{MapSlot, MaterialMaps, MaterialParams};
use crate::glb::{self, GlbAlpha, GlbClip, GlbModel, Trs};
use crate::pipelines::{EXTRA_VERTEX_FLOATS, VERTEX_FLOATS};
use crate::resources::ResourceSource;
use crate::skin::Write;
use crate::tables::{Aabb, GpuMesh, NodeKind, SkinnedHistory, Topology, RESTS, STILL};
use crate::Renderer;

/// What the runtime reads back from animated meshes (animation feedback
/// facts), keyed by the instance's source entity and its
/// per-entity realization generation.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimationFact {
    /// Posed world bounds for a changed `bounds_request`; `None` when the
    /// instance draws nothing.
    MeshInspection {
        object_id: u64,
        generation: u64,
        request: u32,
        bounds: Option<([f32; 3], [f32; 3])>,
    },
}

/// One admitted animated-mesh asset.
pub(crate) struct AnimatedAssetRow {
    pub(crate) model: std::sync::Arc<GlbModel>,
    /// Each node at rest, in the instance's space: what an instance without
    /// a fitting evaluated pose draws.
    rest: Vec<Mat4>,
    /// Uploaded primitives that no pose deforms, by (mesh, primitive).
    rigid: HashMap<(u32, u32), GpuMesh>,
    /// Skinned and morphed primitives at rest for the GPU to pose, by (mesh,
    /// primitive).
    skin_sources: HashMap<(u32, u32), std::sync::Arc<crate::skin::SkinSource>>,
    /// The nodes that draw a skinned or morphed primitive, in the model's
    /// order.
    deformed_nodes: Vec<usize>,
    /// Retained material id per GLB material.
    materials: Vec<String>,
    textures: Vec<String>,
    /// Linear copies of the textures normal and occlusion maps read.
    linear_textures: Vec<String>,
    /// Engine slot to GLB material index.
    slots: BTreeMap<u16, usize>,
    /// Joint (bone) names that resolve to exactly one node.
    joints: HashMap<String, usize>,
    /// The node of each rig joint, in rig order (`AnimationRigSignature`):
    /// what cuts and the joint overlay index.
    rig: Vec<Option<usize>>,
    /// Splat primitives resident on the GPU, by (mesh, primitive) order.
    splat_sets: Vec<crate::splats::SplatSet>,
    /// Each node drawing a splat set, with the set.
    splat_nodes: Vec<(usize, usize)>,
}

pub(crate) struct AnimatedInstance {
    /// The asset's slot in `animated_assets` (its `names` id).
    pub(crate) slot: u32,
    object_id: Option<u64>,
    generation: u64,
    pub(crate) inspection: AnimatedMeshInspection,
    bounds_pending: bool,
    /// The pose the Engine evaluated for it last.
    pose: Option<EvaluatedPose>,
    /// The pose the indirect light's bricks around it were last marked for,
    /// or while it moves, the one it last moved to.
    lit_pose: Option<EvaluatedPose>,
    /// A pose arrived that its skinned buffers and parts do not show yet.
    pose_pending: bool,
    /// Each node's severed piece, by the pose's pieces: the piece whose
    /// nodes place it.
    owners: Vec<Option<usize>>,
    /// Per-instance skinned vertex buffers, by (node, primitive).
    skinned: SkinnedMeshes,
    /// Each skinned splat set's palette in the current pose, by its GLB node
    /// and set (`splat_draw`): made once per pose, read by every view.
    splat_palettes: Vec<SplatPalette>,
    /// The frames with motion drawn when `skinned` was last written
    /// (`Temporal::motion_frames`): a later frame has drawn it.
    skinned_at: u64,
    /// What its previous vertices are, and the poses they and `skinned` are
    /// in.
    history: History,
    posed: Option<EvaluatedPose>,
    posed_before: Option<EvaluatedPose>,
    /// The GLB node each of the node row's parts draws, in part order.
    part_nodes: Vec<usize>,
    /// The skinned triangles split between the instance and its severed
    /// pieces, for the cut joints it was made for.
    split: Option<CutSplit>,
    /// Per material slot values over the slot's material
    /// (`SetMaterialInstanceParameters`).
    pub(crate) parameters: BTreeMap<u16, MaterialInstanceParameters>,
    /// Skinned primitives the device had no room for: they draw nothing and
    /// are not skinned again until the instance is made again.
    refused: BTreeSet<(u32, u32)>,
    /// Why the last of them was refused, until the operation that made the
    /// instance reports it.
    refusal: Option<String>,
}

/// An instance's skinned primitives, by (node, primitive): few, and all read
/// at every pose, so they are kept side by side.
#[derive(Default)]
struct SkinnedMeshes(Vec<SkinnedMesh>);

struct SkinnedMesh {
    key: (u32, u32),
    /// What it binds to be posed on the GPU (`skin.rs`); skinned on the CPU,
    /// it has none.
    target: Option<crate::skin::SkinTarget>,
    mesh: GpuMesh,
}

impl SkinnedMeshes {
    fn get(&self, key: &(u32, u32)) -> Option<&GpuMesh> {
        self.0
            .iter()
            .find_map(|skinned| (skinned.key == *key).then_some(&skinned.mesh))
    }

    fn get_mut(&mut self, key: &(u32, u32)) -> Option<&mut SkinnedMesh> {
        self.0.iter_mut().find(|skinned| skinned.key == *key)
    }

    fn on_gpu(&self, key: &(u32, u32)) -> bool {
        self.0
            .iter()
            .any(|skinned| skinned.key == *key && skinned.target.is_some())
    }
}

impl AnimatedInstance {
    /// Skin it again before the next frame, though its pose stands.
    pub(crate) fn mark_pose_pending(&mut self) {
        self.pose_pending = true;
    }

    /// Whether a piece of it is severed.
    pub(crate) fn cut(&self) -> bool {
        self.split.is_some()
    }

    /// A skinned primitive as it is drawn, by (node, primitive).
    pub(crate) fn skinned_mesh(&self, key: (u32, u32)) -> Option<&GpuMesh> {
        self.skinned.get(&key)
    }
}

/// Whether `now` poses every vertex about where `before` does, `within` this,
/// for the indirect light.
fn still(before: &EvaluatedPose, now: &EvaluatedPose, within: f32) -> bool {
    let near = |before: &[[f32; 16]], now: &[[f32; 16]]| {
        before.len() == now.len()
            && before
                .as_flattened()
                .iter()
                .zip(now.as_flattened())
                .all(|(before, now)| (before - now).abs() <= within)
    };
    near(&before.nodes, &now.nodes)
        && before.morph_weights == now.morph_weights
        && before.pieces.len() == now.pieces.len()
        && before
            .pieces
            .iter()
            .zip(&now.pieces)
            .all(|(before, now)| before.joint == now.joint && near(&before.nodes, &now.nodes))
}

/// A skinned splat set's palette for a pose: its GLB node, its set, and
/// each joint's rows (`splat_palette`).
type SplatPalette = (usize, usize, std::sync::Arc<[[f32; 12]]>);

/// What an instance's skinned meshes have for their previous vertices
/// (`SkinnedHistory`).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum History {
    /// Nothing to draw motion from: no frame did since they were posed.
    #[default]
    Stale,
    /// Their own: they have not moved.
    Settled,
    /// The last frame's: they are in a newer pose.
    Moving,
}

/// A skinned mesh's vertices as the last frame with motion drew them, and
/// by each copy's source vertex and cut joint, its index and its cut.
struct DrawnVertices {
    drawn: Drawn,
    copies: HashMap<(u32, u32), (usize, usize)>,
}

/// How a skinned mesh was drawn: its positions (skinned on the CPU), or the
/// pose the GPU skinned it in.
enum Drawn {
    Positions(std::sync::Arc<crate::tables::CpuGeometry>),
    Posed,
}

/// A skinned primitive's new pose: its vertices skinned on the CPU, or what
/// the GPU poses it with.
enum Skinned {
    Cpu {
        vertices: Vec<f32>,
        extra: Option<Vec<f32>>,
    },
    Gpu {
        source: std::sync::Arc<crate::skin::SkinSource>,
        sets: crate::skin::PaletteSets,
        /// Its node's morph target weights.
        weights: Vec<f32>,
        bounds: Aabb,
    },
}

/// The triangles of each skinned primitive split by an instance's cuts
/// ([`render_model::JointCut`]): the instance keeps its own vertices and the
/// triangles left to it, and each piece draws copies of its triangles'
/// vertices, skinned at the piece's placement.
struct CutSplit {
    /// The cut joints, in the order of the pose's pieces.
    joints: Vec<u32>,
    /// By (node, primitive); a primitive no cut reaches is absent.
    primitives: HashMap<(u32, u32), SplitPrimitive>,
}

struct SplitPrimitive {
    /// The vertices drawn after the primitive's own: each one's source
    /// vertex and the cut whose piece draws it.
    copies: Vec<(u32, usize)>,
    /// The instance's triangles, then each piece's.
    indices: Vec<u32>,
}

impl CutSplit {
    fn new(model: &GlbModel, rig: &[Option<usize>], joints: Vec<u32>) -> Self {
        let owners = animation_pose::node_cuts(model, rig, &joints);
        let mut primitives = HashMap::new();
        for &node_index in &model.order {
            let node = &model.nodes[node_index];
            let (Some(mesh), Some(skin)) = (node.mesh, node.skin) else {
                continue;
            };
            let skin = &model.skins[skin];
            for (primitive_index, primitive) in model.meshes[mesh].iter().enumerate() {
                if primitive.joints.is_none() || primitive.weights.is_none() {
                    continue;
                }
                // Each vertex goes where the larger part of its weight is;
                // a tie stays with the instance.
                let vertex_cuts: Vec<Option<usize>> = (0..primitive.positions.len())
                    .map(|vertex| {
                        let mut shares: [(Option<usize>, f32); 8] = [(None, 0.0); 8];
                        let mut kept = 0.0;
                        for (joint, weight) in primitive.influences(vertex) {
                            let owner = skin
                                .joints
                                .get(usize::from(joint))
                                .and_then(|node| owners[*node]);
                            match owner {
                                None => kept += weight,
                                Some(cut) => {
                                    if let Some(share) =
                                        shares.iter_mut().find(|(owner, _)| *owner == Some(cut))
                                    {
                                        share.1 += weight;
                                    } else if let Some(share) =
                                        shares.iter_mut().find(|(owner, _)| owner.is_none())
                                    {
                                        *share = (Some(cut), weight);
                                    }
                                }
                            }
                        }
                        let (cut, weight) =
                            shares.iter().copied().fold((None, 0.0), |best, share| {
                                if share.1 > best.1 {
                                    share
                                } else {
                                    best
                                }
                            });
                        (weight > kept).then_some(cut).flatten()
                    })
                    .collect();
                let mut kept = Vec::with_capacity(primitive.indices.len());
                let mut severed: Vec<(usize, [u32; 3])> = Vec::new();
                for triangle in primitive.indices.as_chunks::<3>().0 {
                    let [a, b, c] = [0, 1, 2].map(|corner| vertex_cuts[triangle[corner] as usize]);
                    let cut = if a == b || a == c {
                        a
                    } else if b == c {
                        b
                    } else {
                        None
                    };
                    match cut {
                        Some(cut) => severed.push((cut, *triangle)),
                        None => kept.extend_from_slice(triangle),
                    }
                }
                if severed.is_empty() {
                    continue;
                }
                let own = primitive.positions.len() as u32;
                let mut copies = Vec::new();
                let mut copied: HashMap<(u32, usize), u32> = HashMap::new();
                severed.sort_by_key(|(cut, _)| *cut);
                for (cut, triangle) in severed {
                    for vertex in triangle {
                        let index = *copied.entry((vertex, cut)).or_insert_with(|| {
                            copies.push((vertex, cut));
                            own + copies.len() as u32 - 1
                        });
                        kept.push(index);
                    }
                }
                primitives.insert(
                    (node_index as u32, primitive_index as u32),
                    SplitPrimitive {
                        copies,
                        indices: kept,
                    },
                );
            }
        }
        Self { joints, primitives }
    }
}

pub(crate) use animation_pose::resource_identity;

/// Decode an animated asset's GLB and resolve its clips by descriptor id:
/// its own clips by name, then clip packs, whose channels bind to the rig by
/// node name. Rendering and GLB export read the asset through this.
pub fn decode_animated_asset(
    asset: &AnimatedMeshAsset,
    resources: &dyn ResourceSource,
) -> Result<(GlbModel, HashMap<String, GlbClip>), String> {
    let identity = resource_identity("animated-mesh-resource", asset.identity.as_deref())
        .ok_or_else(|| format!("{} has no identity", asset.asset))?;
    let bytes = resources
        .bytes(&identity)
        .ok_or_else(|| format!("resource {identity} is not available"))?;
    let model = glb::decode(&bytes, true)?;
    // A clip pack's repairs are reported where its clips pose the asset (the
    // pose model's `repairs`); this reads the clips as they were posed.
    let (clips, _pack_repairs) = animation_pose::asset_clips(
        asset,
        &model,
        &model.morphs,
        model.clips.clone(),
        |identity| resources.bytes(identity),
    )?;
    Ok((model, clips))
}

impl Renderer {
    /// The Engine presentation timeline in seconds (`PresentationWorld`'s
    /// elapsed time) the committed call reached: video and its facts advance
    /// on it, not on display time. Frames draw at it too, until
    /// [`Self::set_presentation_time`] moves them on.
    pub fn set_animation_time(&mut self, seconds: f64) {
        debug_assert!(seconds.is_finite() && seconds >= 0.0, "{seconds}");
        self.animation_time = seconds;
        self.presentation_time = seconds;
    }

    /// The presentation time the next frames draw at: their `frame.time`,
    /// cloud drift, wind sway, precipitation and fog. A host whose world
    /// runs on between committed steps gives the time it has reached, so
    /// what moves with time moves every frame; video and its facts stay on
    /// the committed time ([`Self::set_animation_time`]), and poses are the
    /// ones the Engine evaluated at it.
    pub fn set_presentation_time(&mut self, seconds: f64) {
        debug_assert!(seconds.is_finite() && seconds >= 0.0, "{seconds}");
        self.presentation_time = seconds;
    }

    /// Facts gathered since the last call, oldest first.
    pub fn take_animation_facts(&mut self) -> Vec<AnimationFact> {
        std::mem::take(&mut self.animation_facts)
    }

    pub(crate) fn define_animated_mesh(
        &mut self,
        asset: &AnimatedMeshAsset,
        resources: &dyn ResourceSource,
    ) -> Result<(), String> {
        let identity = resource_identity("animated-mesh-resource", asset.identity.as_deref())
            .ok_or_else(|| format!("{} has no identity", asset.asset))?;
        if asset.deferred {
            // The worker decodes the GLB, the bulk of defining it: from the
            // resource when the source shares it, else from the call's copy.
            let held = match crate::resources::held_resource(Some(&identity), resources) {
                Some(shared) => crate::resources::Held::Shared(shared),
                None => crate::resources::Held::Copied(
                    resources
                        .bytes(&identity)
                        .ok_or_else(|| format!("resource {identity} is not available"))?
                        .into_owned(),
                ),
            };
            self.preparation.start(
                asset.asset.clone(),
                crate::prepare::Definition::Animated(Box::new(asset.clone())),
                Box::new(move || {
                    let model = match held {
                        crate::resources::Held::Shared(shared) => {
                            let bytes = shared
                                .bytes(&identity)
                                .ok_or_else(|| format!("resource {identity} is not available"))?;
                            glb::decode(&bytes, false)?
                        }
                        crate::resources::Held::Copied(bytes) => glb::decode(&bytes, false)?,
                    };
                    Ok(crate::prepare::Prepared::Animated(Box::new(model)))
                }),
            );
            return Ok(());
        }
        self.preparation.forget(&asset.asset);
        let bytes = resources
            .bytes(&identity)
            .ok_or_else(|| format!("resource {identity} is not available"))?;
        let model = glb::decode(&bytes, false)?;
        self.install_animated_mesh(asset, model)
    }

    /// Take in a decoded animated mesh: upload it and its materials, and
    /// its live instances, those defined before it included, draw it.
    pub(crate) fn install_animated_mesh(
        &mut self,
        asset: &AnimatedMeshAsset,
        mut model: GlbModel,
    ) -> Result<(), String> {
        // Decoding is done and nothing below fails: retire the previous
        // definition now, before its asset-derived texture and material ids
        // are reused, so its cleanup cannot remove the replacements.
        self.release_animated_mesh_resources(&asset.asset);
        if !model.splats.iter().all(Vec::is_empty) {
            self.defined_kinds.add(SceneKind::SplatCharacters);
        }
        if !model.garments.is_empty() {
            self.defined_kinds.add(SceneKind::Garments);
        }
        let label = asset.asset.clone();
        // What was repaired or left out to draw it, reported for this asset
        // once it is installed.
        let mut repairs = animation_pose::cut_parent_repairs(&label, &model.cut_parents);
        let textures: Vec<String> = (0..model.textures.len())
            .map(|index| format!("{label}#texture/{index}"))
            .collect();
        // Only what a material draws as colour is uploaded as colour: normal
        // and occlusion maps read linear copies, cards their own atlas.
        let colour: HashSet<usize> = model
            .materials
            .iter()
            .flat_map(|material| [material.base_color_texture, material.emissive_texture])
            .flatten()
            .map(|slot| slot.texture)
            .collect();
        for (index, (id, texture)) in textures.iter().zip(&model.textures).enumerate() {
            if !colour.contains(&index) {
                continue;
            }
            let white = || {
                crate::apply::upload_rgba_texture(
                    &self.gpu, id, 1, 1, &[255; 4], true, true, false, false,
                )
            };
            // An image the device cannot hold draws white, as one that did
            // not decode does.
            let mut drawn = texture.image.as_ref();
            let uploaded = match &texture.image {
                Some(image) => crate::apply::upload_rgba_texture(
                    &self.gpu,
                    id,
                    image.width,
                    image.height,
                    &image.rgba,
                    true,
                    texture.nearest,
                    texture.repeat,
                    texture.mipmaps,
                )
                .or_else(|error| {
                    repairs.push(format!("{label}: texture {index} drawn white: {error}"));
                    drawn = None;
                    white()
                }),
                None => white(),
            };
            let Ok(uploaded) = uploaded else {
                continue;
            };
            // An emission map's mean, made with the decode (`GlbTexture::thumb`),
            // while it draws its image.
            match drawn.and(texture.thumb.clone()) {
                Some(thumb) => self.tables.texture_thumbs.insert(id.clone(), thumb),
                None => self.tables.texture_thumbs.remove(id),
            };
            self.tables.textures.insert(id.clone(), uploaded);
        }
        // Normal and occlusion maps hold data, not colour: they read linear
        // copies of their images. A slot whose image did not decode is absent.
        let mut linear_textures = HashMap::new();
        for material in &model.materials {
            let data = [
                material.normal_texture.map(|(slot, _)| slot),
                material.occlusion_texture.map(|(slot, _)| slot),
            ];
            for slot in data.into_iter().flatten() {
                let (Some(texture), false) = (
                    model.textures.get(slot.texture),
                    linear_textures.contains_key(&slot.texture),
                ) else {
                    continue;
                };
                let Some(image) = &texture.image else {
                    continue;
                };
                let id = format!("{label}#texture/{}#linear", slot.texture);
                let uploaded = match crate::apply::upload_rgba_texture(
                    &self.gpu,
                    &id,
                    image.width,
                    image.height,
                    &image.rgba,
                    false,
                    texture.nearest,
                    texture.repeat,
                    texture.mipmaps,
                ) {
                    Ok(uploaded) => uploaded,
                    Err(error) => {
                        repairs.push(format!(
                            "{label}: texture {}'s linear copy is left out: {error}",
                            slot.texture
                        ));
                        continue;
                    }
                };
                self.tables.textures.insert(id.clone(), uploaded);
                linear_textures.insert(slot.texture, id);
            }
        }
        let decoded = |slot: &glb::GlbTextureSlot| {
            model
                .textures
                .get(slot.texture)
                .is_some_and(|texture| texture.image.is_some())
        };
        let materials: Vec<String> = (0..model.materials.len())
            .map(|index| format!("{label}#material/{index}"))
            .collect();
        for (id, material) in materials.iter().zip(&model.materials) {
            let texture = material
                .base_color_texture
                .map(|slot| textures[slot.texture].clone());
            let maps = MaterialMaps {
                base: material.base_color_texture.map(|slot| slot.transform),
                base_tex_coord: material.base_color_texture.map_or(0, |slot| slot.tex_coord),
                emissive: material
                    .emissive_texture
                    .filter(|slot| decoded(slot))
                    .map(|slot| MapSlot {
                        texture: textures[slot.texture].clone(),
                        transform: slot.transform,
                        tex_coord: slot.tex_coord,
                    }),
                normal: material.normal_texture.and_then(|(slot, scale)| {
                    Some((
                        MapSlot {
                            texture: linear_textures.get(&slot.texture)?.clone(),
                            transform: slot.transform,
                            tex_coord: slot.tex_coord,
                        },
                        scale,
                    ))
                }),
                occlusion: material.occlusion_texture.and_then(|(slot, strength)| {
                    Some((
                        MapSlot {
                            texture: linear_textures.get(&slot.texture)?.clone(),
                            transform: slot.transform,
                            tex_coord: slot.tex_coord,
                        },
                        strength,
                    ))
                }),
                occlusion_roughness_metalness: false,
            };
            let descriptor = RenderMaterialDescriptor {
                color: material.base_color,
                texture,
                roughness: material.roughness,
                metalness: material.metallic,
                emission_color: material.emissive,
                emission_intensity: 1.0,
                alpha_mode: match material.alpha {
                    GlbAlpha::Opaque => MaterialAlphaModeDescriptor::Opaque,
                    GlbAlpha::Mask(cutoff) => MaterialAlphaModeDescriptor::Mask { cutoff },
                    GlbAlpha::Blend => MaterialAlphaModeDescriptor::Blend,
                },
                double_sided: material.double_sided,
                ..RenderMaterialDescriptor::plain(id.clone())
            };
            self.define_material_with(descriptor, material.unlit, maps);
        }
        let linear_textures = linear_textures.into_values().collect();

        let skin_draws: HashSet<usize> = (model.nodes.iter())
            .filter(|node| node.skin.is_some())
            .filter_map(|node| node.mesh)
            .collect();
        let mut rigid = HashMap::new();
        for (mesh_index, primitives) in model.meshes.iter().enumerate() {
            for (primitive_index, primitive) in primitives.iter().enumerate() {
                // A morphed one is drawn as uploaded only where a skin that
                // does not name its joints draws it.
                if primitive.joints.is_some()
                    || primitive.morphs.is_some() && !skin_draws.contains(&mesh_index)
                {
                    continue;
                }
                let vertices = interleave(
                    primitive,
                    primitive.colors.as_deref(),
                    &primitive.positions,
                    &primitive.normals,
                    &|vertex| vertex,
                );
                let mut mesh = self.upload_vertices(
                    &format!("{label} mesh {mesh_index}/{primitive_index}"),
                    &vertices,
                    &primitive.indices,
                    Topology::Triangles,
                    vec![(0, 0, primitive.indices.len() as u32)],
                )?;
                mesh.extra = extra_stream(
                    &model,
                    primitive,
                    primitive.positions.len(),
                    &|vertex| vertex,
                    primitive.tangents.as_deref(),
                )
                .map(|extra| self.vertex_buffer(&format!("{label} tangents"), &extra, false))
                .transpose()?;
                rigid.insert((mesh_index as u32, primitive_index as u32), mesh);
                // An unskinned core's lit colours, for lit instances.
                if let Some(albedo) = primitive
                    .core
                    .as_ref()
                    .and_then(|core| core.albedo.as_deref())
                {
                    let vertices = interleave(
                        primitive,
                        Some(albedo),
                        &primitive.positions,
                        &primitive.normals,
                        &|vertex| vertex,
                    );
                    let mesh = self.upload_vertices(
                        &format!("{label} core {mesh_index}/{primitive_index} lit"),
                        &vertices,
                        &primitive.indices,
                        Topology::Triangles,
                        vec![(0, 0, primitive.indices.len() as u32)],
                    )?;
                    rigid.insert((mesh_index as u32, primitive_index as u32 | LIT_CORE), mesh);
                }
            }
        }
        // Skinned and morphed primitives at rest, which the GPU poses every
        // instance of from (`skin.rs`).
        let mut skin_sources = HashMap::new();
        for (mesh_index, primitives) in model.meshes.iter().enumerate() {
            for (primitive_index, primitive) in primitives.iter().enumerate() {
                let poses = match (&primitive.joints, &primitive.weights) {
                    (None, None) => primitive.morphs.is_some(),
                    (joints, weights) => joints.is_some() && weights.is_some(),
                };
                if !poses {
                    continue;
                }
                let at_rest = |colors| {
                    interleave(
                        primitive,
                        colors,
                        &primitive.positions,
                        &primitive.normals,
                        &|vertex| vertex,
                    )
                };
                let lit = primitive
                    .core
                    .as_ref()
                    .and_then(|core| core.albedo.as_deref())
                    .map(|albedo| at_rest(Some(albedo)));
                let extra = extra_stream(
                    &model,
                    primitive,
                    primitive.positions.len(),
                    &|vertex| vertex,
                    primitive.tangents.as_deref(),
                );
                // Without room, the primitive is skinned on the CPU.
                if let Some(source) = self.skinning.source(
                    &self.gpu,
                    primitive,
                    &at_rest(primitive.colors.as_deref()),
                    lit.as_deref(),
                    extra.as_deref(),
                ) {
                    skin_sources.insert(
                        (mesh_index as u32, primitive_index as u32),
                        std::sync::Arc::new(source),
                    );
                }
            }
        }
        // A product shader's material drawn with the second stream, or
        // skinned or morphed, needs its own pipelines: ask for them now
        // rather than at its first draw.
        let streamed: BTreeSet<(usize, crate::shaders::Features)> = model
            .meshes
            .iter()
            .flatten()
            .filter_map(|primitive| {
                let tangents = extra_stream(&model, primitive, 0, &|vertex| vertex, None).is_some();
                let streams = crate::shaders::Features::default()
                    .with(crate::shaders::Features::VERTEX_TANGENTS, tangents)
                    .with(
                        crate::shaders::Features::SKINNED,
                        primitive.joints.is_some() || primitive.morphs.is_some(),
                    );
                (streams != Default::default()).then_some((primitive.material?, streams))
            })
            .collect();
        for (index, streams) in streamed {
            let prepared = crate::tables::named(
                &self.tables.names,
                &self.tables.materials,
                &materials[index],
            )
            .filter(|(_, row)| row.features.product() != 0)
            .map(|(_, row)| {
                let passes = crate::apply::material_passes(&row.descriptor);
                (row.features | streams, passes)
            });
            if let Some((features, passes)) = prepared {
                let world = crate::frame::ViewLayer::World;
                self.request_variant(features, passes, world, true);
            }
        }
        let mut splat_sets = Vec::new();
        let mut uploaded_splats = HashMap::new();
        // Card primitives' atlases, uploaded once each.
        let mut atlases = HashMap::new();
        for (mesh_index, splats) in model.splats.iter().enumerate() {
            for (primitive_index, splats) in splats.iter().enumerate() {
                let atlas = splats.cards.as_ref().and_then(|cards| {
                    atlases
                        .entry((cards.atlas, cards.albedo))
                        .or_insert_with(|| {
                            let atlas = model.textures.get(cards.atlas)?;
                            let image = (atlas.image.as_ref()?, atlas.card_levels.as_slice());
                            let albedo = cards.albedo.and_then(|albedo| {
                                let albedo = model.textures.get(albedo)?;
                                Some((albedo.image.as_ref()?, albedo.card_levels.as_slice()))
                            });
                            self.splats
                                .card_atlas(
                                    &self.gpu,
                                    &format!("{label} card atlas {}", cards.atlas),
                                    image,
                                    albedo,
                                )
                                .unwrap_or_else(|refusal| {
                                    repairs.push(refusal);
                                    None
                                })
                        })
                        .clone()
                });
                let image = splats
                    .cards
                    .as_ref()
                    .and_then(|cards| model.textures.get(cards.atlas)?.image.as_ref());
                let set = match self.splats.upload(
                    &self.gpu,
                    &format!("{label} splats {mesh_index}/{primitive_index}"),
                    splats,
                    atlas.as_ref().zip(image),
                ) {
                    Ok(Some(set)) => set,
                    Ok(None) => continue,
                    Err(refusal) => {
                        repairs.push(refusal);
                        continue;
                    }
                };
                repairs.extend(set.color_set_refusal().map(|refusal| {
                    format!("{label} splats {mesh_index}/{primitive_index}: {refusal}")
                }));
                uploaded_splats
                    .entry(mesh_index)
                    .or_insert_with(Vec::new)
                    .push(splat_sets.len());
                splat_sets.push(set);
            }
        }
        let splat_nodes = model
            .order
            .iter()
            .filter_map(|&node| Some((node, uploaded_splats.get(&model.nodes[node].mesh?)?)))
            .flat_map(|(node, sets)| sets.iter().map(move |set| (node, *set)))
            .collect();
        let joints = joint_nodes(&model);
        let rig = animation_pose::rig_nodes(asset, &model);
        let rest = {
            let locals: Vec<Trs> = model.nodes.iter().map(|node| node.rest).collect();
            animation_pose::compose(&model, &locals)
        };
        let slots = asset
            .embedded_material_slots
            .iter()
            .map(|slot| (slot.slot, usize::from(slot.source_material_slot)))
            .collect();
        let deformed = |node: &usize| {
            let node = &model.nodes[*node];
            let mut primitives = node.mesh.iter().flat_map(|mesh| &model.meshes[*mesh]);
            primitives.any(|primitive| primitive.deforms(node))
        };
        let deformed_nodes = model.order.iter().copied().filter(deformed).collect();
        // Uploaded: the model is kept for its nodes, meshes and clips.
        model.textures = Vec::new();
        let slot = self.tables.names.id(&asset.asset);
        self.tables.animated_assets.insert(
            slot,
            AnimatedAssetRow {
                model: std::sync::Arc::new(model),
                rest,
                rigid,
                skin_sources,
                deformed_nodes,
                materials,
                textures,
                linear_textures,
                slots,
                joints,
                rig,
                splat_sets,
                splat_nodes,
            },
        );
        // Live instances (a redefinition keeps them) draw on the new asset.
        let mut refusal = None;
        for handle in self.instances_of(slot) {
            refusal = self.reset_animated_instance(handle).or(refusal);
        }
        repairs.extend(refusal);
        if repairs.is_empty() {
            Ok(())
        } else {
            Err(repairs.join("; "))
        }
    }

    pub(crate) fn release_animated_mesh(&mut self, asset: &str) {
        self.preparation.forget(asset);
        self.release_animated_mesh_resources(asset);
        if let Some(slot) = self.tables.names.get(asset) {
            for handle in self.instances_of(slot) {
                // Released, it draws nothing to refuse.
                let _ = self.reset_animated_instance(handle);
            }
        }
    }

    /// The instances of the animated asset in `slot`.
    fn instances_of(&self, slot: u32) -> Vec<RenderHandle> {
        self.users_of(slot)
            .into_iter()
            .filter(|handle| {
                self.tables
                    .animated
                    .get(handle)
                    .is_some_and(|instance| instance.slot == slot)
            })
            .collect()
    }

    fn release_animated_mesh_resources(&mut self, asset: &str) {
        let slot = self.tables.names.get(asset);
        if let Some(row) = slot.and_then(|slot| self.tables.animated_assets.remove(slot)) {
            let released: Vec<u32> = row
                .materials
                .iter()
                .filter_map(|id| self.tables.names.get(id))
                .filter(|id| self.tables.materials.remove(*id))
                .collect();
            for id in row.textures.into_iter().chain(row.linear_textures) {
                self.tables.textures.remove(&id);
                self.tables.texture_thumbs.remove(&id);
            }
            self.rebuild_users(&released);
        }
    }

    /// Start (or restart) an instance's realization after its node row
    /// exists: a new generation, then its parts, at rest until its pose
    /// arrives.
    pub(crate) fn create_animated_instance(&mut self, handle: RenderHandle) -> Result<(), String> {
        let Some(NodeKind::AnimatedMesh(descriptor)) =
            self.tables.nodes.get(&handle).map(|node| &node.kind)
        else {
            return Ok(());
        };
        let descriptor: AnimatedMeshInstanceDescriptor = (**descriptor).clone();
        let object_id = descriptor.metadata.source_entity;
        let generation = match object_id {
            Some(object) => {
                let next = self.animation_generations.entry(object).or_insert(0);
                *next += 1;
                *next
            }
            None => 0,
        };
        let slot = self.tables.names.id(&descriptor.asset);
        self.tables.animated.insert(
            handle,
            AnimatedInstance {
                slot,
                object_id,
                generation,
                inspection: AnimatedMeshInspection::default(),
                bounds_pending: false,
                pose: None,
                lit_pose: None,
                pose_pending: false,
                owners: Vec::new(),
                skinned: SkinnedMeshes::default(),
                splat_palettes: Vec::new(),
                skinned_at: 0,
                history: History::Stale,
                posed: None,
                posed_before: None,
                part_nodes: Vec::new(),
                split: None,
                parameters: BTreeMap::new(),
                refused: BTreeSet::new(),
                refusal: None,
            },
        );
        let _ = self.set_animated_inspection(handle, &descriptor.inspection);
        self.reset_animated_instance(handle).map_or(Ok(()), Err)
    }

    /// Re-derive an instance's skinned buffers and parts from its asset.
    /// The instance's asset may have changed (created, redefined, released):
    /// its joint-attached children's joints are resolved again against it.
    /// Returns why a skinned primitive was refused, if one was.
    fn reset_animated_instance(&mut self, handle: RenderHandle) -> Option<String> {
        let instance = self.tables.animated.get_mut(&handle)?;
        instance.skinned.0.clear();
        instance.refused.clear();
        instance.split = None;
        instance.pose_pending = false;
        instance.history = History::Stale;
        self.resolve_attached_joints(handle);
        self.skin_animated_instance(handle);
        self.rebuild_parts(handle);
        self.tables
            .animated
            .get_mut(&handle)
            .and_then(|instance| instance.refusal.take())
    }

    /// Resolve each joint-attached child of `parent` to its joint's node in
    /// the parent's asset.
    pub(crate) fn resolve_attached_joints(&mut self, parent: RenderHandle) {
        let Some(children) = self
            .tables
            .nodes
            .get(&parent)
            .map(|node| node.children.clone())
        else {
            return;
        };
        for child in children {
            let joint = self
                .tables
                .nodes
                .get(&child)
                .and_then(|node| node.parent_joint.as_deref())
                .and_then(|name| self.joint_node(parent, name));
            if let Some(node) = self.tables.nodes.get_mut(&child) {
                node.parent_joint_node = joint;
            }
        }
    }

    /// A unique joint's node index in `parent`'s animated asset.
    pub(crate) fn joint_node(&self, parent: RenderHandle, joint: &str) -> Option<usize> {
        let instance = self.tables.animated.get(&parent)?;
        let asset = self.tables.animated_assets.get(instance.slot)?;
        asset.joints.get(joint).copied()
    }

    pub(crate) fn set_animated_inspection(
        &mut self,
        handle: RenderHandle,
        inspection: &AnimatedMeshInspection,
    ) -> Result<(), String> {
        let instance = self
            .tables
            .animated
            .get_mut(&handle)
            .ok_or_else(|| format!("unknown animated mesh {}", handle.raw()))?;
        if inspection.bounds_request != 0
            && inspection.bounds_request != instance.inspection.bounds_request
        {
            instance.bounds_pending = true;
        }
        let restyled = inspection.matte != instance.inspection.matte
            || inspection.wireframe != instance.inspection.wireframe;
        instance.inspection = inspection.clone();
        if restyled {
            self.rebuild_parts(handle);
        }
        Ok(())
    }

    /// Draw an instance in the pose the Engine evaluated for it: its
    /// skinned buffers and parts follow at the next frame, its
    /// joint-attached children at the next propagation.
    pub(crate) fn set_evaluated_pose(
        &mut self,
        handle: RenderHandle,
        pose: &EvaluatedPose,
    ) -> Result<(), String> {
        let instance = self
            .tables
            .animated
            .get_mut(&handle)
            .ok_or_else(|| format!("unknown animated mesh {}", handle.raw()))?;
        let joints = |pose: Option<&EvaluatedPose>| -> Vec<u32> {
            pose.iter()
                .flat_map(|pose| &pose.pieces)
                .map(|piece| piece.joint)
                .collect()
        };
        let cuts = joints(Some(pose));
        if cuts != joints(instance.pose.as_ref()) {
            instance.owners = match self.tables.animated_assets.get(instance.slot) {
                Some(asset) if !cuts.is_empty() => {
                    animation_pose::node_cuts(&*asset.model, &asset.rig, &cuts)
                }
                _ => Vec::new(),
            };
        }
        instance.pose = Some(pose.clone());
        instance.pose_pending = true;
        instance.splat_palettes.clear();
        // A changed pose is a scene change: cached composition targets must
        // redraw it.
        self.scene_generation += 1;
        if let Some(node) = self.tables.nodes.get(&handle) {
            for child in &node.children {
                if self
                    .tables
                    .nodes
                    .get(child)
                    .is_some_and(|child| child.parent_joint.is_some())
                {
                    self.tables.dirty_nodes.insert(*child);
                }
            }
        }
        Ok(())
    }

    /// An instance's splat appearance changed from `before`: its core, if
    /// its asset has one, draws as the new one says (`core_look`), its
    /// colours skinned again when it turns lit or unlit, and its base mesh,
    /// if it has one, is a part or not as it leaves or takes a pixel grid.
    pub(crate) fn splat_appearance_changed(
        &mut self,
        handle: RenderHandle,
        before: &render_model::SplatAppearance,
    ) {
        let Some(instance) = self.tables.animated.get(&handle) else {
            return;
        };
        let Some(asset) = self.tables.animated_assets.get(instance.slot) else {
            return;
        };
        let cored = asset
            .model
            .meshes
            .iter()
            .flatten()
            .any(|primitive| primitive.core.is_some());
        let based = asset
            .model
            .meshes
            .iter()
            .flatten()
            .any(|primitive| primitive.base);
        let Some(NodeKind::AnimatedMesh(descriptor)) =
            self.tables.nodes.get(&handle).map(|node| &node.kind)
        else {
            return;
        };
        let now = &descriptor.splat;
        let looked = |appearance: &render_model::SplatAppearance| {
            (
                layered(appearance),
                appearance.lighting == render_model::SplatLighting::Lit,
                appearance.shadow_caster == render_model::SplatShadowCaster::Core,
            )
        };
        let recoloured = before.multiplier != now.multiplier;
        // A base mesh is a part unless the figure is on a pixel grid or
        // see-through, which draws it in its layer (`splats.rs`).
        let regridded = layered(before) != layered(now);
        if !(cored && (looked(before) != looked(now) || recoloured)
            || based && (recoloured || regridded))
        {
            return;
        }
        if let Some(instance) = self.tables.animated.get_mut(&handle) {
            instance.pose_pending = true;
        }
        self.rebuild_parts(handle);
    }

    /// Skin every shown instance whose pose arrived since it was last
    /// drawn, and write its parts; a hidden one waits until it is shown.
    /// Runs after transforms propagate.
    pub(crate) fn realize_poses(&mut self) {
        self.ready_garments();
        let pending: Vec<RenderHandle> = self
            .tables
            .animated
            .iter()
            .filter(|(_, instance)| instance.pose_pending)
            .map(|(handle, _)| *handle)
            .filter(|handle| {
                self.tables
                    .nodes
                    .get(handle)
                    .is_none_or(|node| node.world_visible)
            })
            .collect();
        // Skinned again, its garments' vertices are the pose's until solved.
        let worn = (self.garment_wearer()).is_some_and(|wearer| pending.contains(&wearer));
        for handle in pending {
            self.realize_pose(handle);
        }
        // With the poses, in one submission, while frames draw motion.
        if self.temporal.keeps_history() {
            self.queue_settled_history();
        }
        self.skinning.flush(&self.gpu);
        if worn {
            self.solve_garments();
        }
    }

    /// The model an animated instance draws.
    pub(crate) fn animated_model(
        &self,
        character: RenderHandle,
    ) -> Option<std::sync::Arc<GlbModel>> {
        let instance = self.tables.animated.get(&character)?;
        let asset = self.tables.animated_assets.get(instance.slot)?;
        Some(asset.model.clone())
    }

    /// Make every animated instance's skinned meshes again: the options
    /// changed where they are skinned.
    pub(crate) fn reset_animated_instances(&mut self) {
        self.skinned_settling.clear();
        let handles: Vec<RenderHandle> = self.tables.animated.keys().copied().collect();
        for handle in handles {
            let _ = self.reset_animated_instance(handle);
        }
        self.skinning.flush(&self.gpu);
    }

    fn realize_pose(&mut self, handle: RenderHandle) {
        if let Some(instance) = self.tables.animated.get_mut(&handle) {
            instance.pose_pending = false;
        }
        self.cache_splat_palettes(handle);
        if self.skin_animated_instance(handle) {
            // The cuts changed the skinned triangles, so the parts' index
            // counts. The parts are the same primitives in the same order,
            // so each keeps its predecessor's previous model.
            let parts = |renderer: &Self| {
                renderer
                    .tables
                    .nodes
                    .get(&handle)
                    .map_or(Vec::new(), |node| node.parts.clone())
            };
            let before = parts(self);
            self.rebuild_parts(handle);
            self.temporal.carry(&before, &parts(self));
        }
        self.write_animated_parts(handle);
    }

    /// Make an instance's skinned splat sets' palettes for its pose, once,
    /// for every view that draws or casts them until the next pose.
    fn cache_splat_palettes(&mut self, handle: RenderHandle) {
        let Some(instance) = self.tables.animated.get(&handle) else {
            return;
        };
        let Some(asset) = self.tables.animated_assets.get(instance.slot) else {
            return;
        };
        if asset.splat_nodes.is_empty() {
            return;
        }
        let palettes = asset
            .splat_nodes
            .iter()
            .filter(|(_, set)| asset.splat_sets[*set].joint_bounds.is_some())
            .filter_map(|&(node, set)| {
                let skin = asset.model.skins.get(asset.model.nodes[node].skin?)?;
                Some((node, set, splat_palette(instance, asset, skin).into()))
            })
            .collect();
        if let Some(instance) = self.tables.animated.get_mut(&handle) {
            instance.splat_palettes = palettes;
        }
    }

    /// Answer pending bounds requests from the posed, propagated world
    /// state. Runs after `propagate_transforms`, so a transform and a
    /// request in the same delta report the new placement (#8788 review).
    pub(crate) fn report_pending_bounds(&mut self) {
        let pending: Vec<RenderHandle> = self
            .tables
            .animated
            .iter()
            .filter(|(_, instance)| instance.bounds_pending)
            .map(|(handle, _)| *handle)
            .collect();
        for handle in pending {
            if self
                .tables
                .animated
                .get(&handle)
                .is_some_and(|instance| instance.pose_pending)
            {
                self.realize_pose(handle);
            }
            self.report_animated_bounds(handle);
        }
        self.skinning.flush(&self.gpu);
    }

    /// Whether skinned primitives are posed on the GPU (`skin.rs`): on a
    /// device with compute shaders, unless the options ask for the CPU.
    pub(crate) fn skins_on_gpu(&self) -> bool {
        self.skinning.available() && !self.options.cpu_skinning
    }

    /// Skin every skinned primitive, and move every morphed one, into the
    /// instance's vertex buffers, with its severed pieces' triangles skinned
    /// where each piece is: queued for the GPU (`skin.rs`), or on the CPU
    /// without it. Returns whether the cuts changed which triangles each
    /// draws: the buffers are then made again and the parts must be.
    fn skin_animated_instance(&mut self, handle: RenderHandle) -> bool {
        // While frames draw motion, vertices a frame has drawn stay as they
        // were for the next frame's motion, and the new pose goes into the
        // other buffer.
        let keep = self.temporal.keeps_history();
        let frames = self.temporal.motion_frames();
        let on_gpu = self.skins_on_gpu();
        let Some(instance) = self.tables.animated.get_mut(&handle) else {
            return false;
        };
        let drawn = keep && instance.skinned_at < frames;
        let Some(asset) = self.tables.animated_assets.get(instance.slot) else {
            return false;
        };
        let pieces = (instance.pose.as_ref()).map_or(&[][..], |pose| &pose.pieces);
        let cut_joints = || pieces.iter().map(|piece| piece.joint);
        let resplit = match &instance.split {
            None => !pieces.is_empty(),
            Some(split) => !split.joints.iter().copied().eq(cut_joints()),
        };
        // The vertices as the last frame with motion drew them, by the
        // vertex and cut joint each drew, for the meshes the new cuts make.
        let mut drawn_before: HashMap<(u32, u32), DrawnVertices> = HashMap::new();
        // The pose they were in, for those the GPU skinned.
        let mut drawn_pose = None;
        if resplit {
            let cuts: Vec<u32> = cut_joints().collect();
            if keep {
                drawn_pose = match drawn {
                    true => Some(instance.posed.clone()),
                    false => {
                        (instance.history == History::Moving).then(|| instance.posed_before.clone())
                    }
                };
                for SkinnedMesh { key, target, mesh } in &instance.skinned.0 {
                    let drawn_as = match target.is_some() {
                        true => drawn_pose.is_some().then_some(Drawn::Posed),
                        false => if drawn {
                            Some(mesh.cpu.clone())
                        } else {
                            mesh.skinned
                                .as_ref()
                                .and_then(|history| history.previous_positions.clone())
                        }
                        .map(Drawn::Positions),
                    };
                    let Some(drawn_as) = drawn_as else { continue };
                    let own = mesh.cpu.vertex_count();
                    let copies = instance
                        .split
                        .as_ref()
                        .and_then(|split| Some((split, split.primitives.get(key)?)))
                        .map(|(split, primitive)| {
                            let own = own - primitive.copies.len();
                            primitive
                                .copies
                                .iter()
                                .enumerate()
                                .map(|(index, (vertex, cut))| {
                                    ((*vertex, split.joints[*cut]), (own + index, *cut))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    drawn_before.insert(
                        *key,
                        DrawnVertices {
                            drawn: drawn_as,
                            copies,
                        },
                    );
                }
            }
            instance.split =
                (!cuts.is_empty()).then(|| CutSplit::new(&asset.model, &asset.rig, cuts));
            instance.skinned.0.clear();
        }
        // What becomes of the previous vertices of meshes that stay.
        let write = match instance.history {
            _ if !keep => {
                self.skinned_stale = true;
                instance.history = History::Stale;
                Write::Pose
            }
            _ if resplit => {
                instance.history = match drawn_before.is_empty() {
                    true => History::Settled,
                    false => History::Moving,
                };
                Write::Fresh
            }
            History::Stale => {
                instance.history = History::Settled;
                Write::Fresh
            }
            _ if drawn => {
                // A set of them, so each is settled once.
                if instance.history != History::Moving {
                    self.skinned_settling.push(handle);
                }
                instance.history = History::Moving;
                Write::Keep
            }
            History::Settled => Write::Fresh,
            History::Moving => Write::Pose,
        };
        if resplit && instance.history == History::Moving {
            self.skinned_settling.push(handle);
        }
        instance.skinned_at = frames;
        instance.posed_before = match write {
            Write::Keep => instance.posed.take(),
            _ => instance.posed_before.take(),
        };
        instance.posed.clone_from(&instance.pose);

        let instance = &self.tables.animated[&handle];
        let core_lit = core_look(&self.tables, handle) == Some(true);
        // What its loose cloth may reach past its pose.
        let loose = self.garment_reach(handle);
        let mut updates = Vec::new();
        for &node_index in &asset.deformed_nodes {
            let node = &asset.model.nodes[node_index];
            let Some(mesh) = node.mesh else {
                continue;
            };
            let (palette, piece_palettes) = palettes(instance.pose.as_ref(), asset, node);
            let morph_weights = morph_weights(instance.pose.as_ref(), &asset.model, node_index);
            // How far the weights can move a vertex, in deltas. A non-finite
            // weight moves its vertices to no place, and they are not drawn.
            let morph_reach = morph_weights
                .iter()
                .filter(|weight| weight.is_finite())
                .fold(0.0f32, |reach, weight| reach.max(weight.abs()));
            // The palette sets a GPU pose reads: the instance's, then each
            // piece's.
            let mut sets = None;
            for (primitive_index, primitive) in asset.model.meshes[mesh].iter().enumerate() {
                if !primitive.deforms(node) {
                    continue;
                }
                let key = (node_index as u32, primitive_index as u32);
                if instance.refused.contains(&key) {
                    continue;
                }
                let split = instance
                    .split
                    .as_ref()
                    .and_then(|split| split.primitives.get(&key));
                let copies = split.map_or(&[][..], |split| split.copies.as_slice());
                let source = asset
                    .skin_sources
                    .get(&(mesh as u32, primitive_index as u32))
                    .filter(|_| on_gpu);
                if let Some(source) = source {
                    let sets = *sets.get_or_insert_with(|| {
                        let sets = std::iter::once(&palette).chain(&piece_palettes);
                        (self.skinning).palettes(palette.len(), sets.map(Vec::as_slice))
                    });
                    // Each piece that draws copies of this primitive's
                    // vertices bounds them where it is.
                    let mut bounds = source.bounds(&palette, morph_reach);
                    for (cut, piece) in piece_palettes.iter().enumerate() {
                        if copies.iter().any(|(_, copy_cut)| *copy_cut == cut) {
                            bounds = bounds.union(&source.bounds(piece, morph_reach));
                        }
                    }
                    if primitive.held.is_some() {
                        bounds.min -= loose;
                        bounds.max += loose;
                    }
                    let source = source.clone();
                    updates.push((
                        key,
                        Skinned::Gpu {
                            source,
                            sets,
                            weights: morph_weights.to_vec(),
                            bounds,
                        },
                    ));
                    continue;
                }
                let colors = match primitive
                    .core
                    .as_ref()
                    .and_then(|core| core.albedo.as_deref())
                {
                    Some(albedo) if core_lit => Some(albedo),
                    _ => primitive.colors.as_deref(),
                };
                let (vertices, extra) = skin_on_cpu(
                    &asset.model,
                    primitive,
                    colors,
                    &palette,
                    &piece_palettes,
                    copies,
                    morph_weights,
                );
                updates.push((key, Skinned::Cpu { vertices, extra }));
            }
        }
        for (key, skinned) in updates {
            let gpu = &self.gpu;
            let instance = self
                .tables
                .animated
                .get_mut(&handle)
                .expect("the instance skinned above");
            if let Some(SkinnedMesh { target, mesh, .. }) = instance.skinned.get_mut(&key) {
                match skinned {
                    Skinned::Cpu { vertices, extra } => {
                        self.skinned_on_cpu(handle, key, &vertices, extra.as_deref(), keep, drawn);
                    }
                    Skinned::Gpu {
                        source,
                        sets,
                        weights,
                        bounds,
                    } => {
                        let Some(target) = target else {
                            continue;
                        };
                        if write != Write::Pose {
                            self.skinning.make_previous(gpu, mesh, target);
                        }
                        mesh.bounds = bounds;
                        mesh.revision = self.skinning.next_pose();
                        self.skinning.queue(
                            &source,
                            core_lit,
                            sets,
                            &weights,
                            source.cpu.vertex_count(),
                            mesh,
                            target,
                            write,
                        );
                    }
                }
            } else {
                let slot = instance.slot;
                let asset = self
                    .tables
                    .animated_assets
                    .get(slot)
                    .expect("a skinned instance's asset is defined");
                let node = &asset.model.nodes[key.0 as usize];
                let mesh_index = node.mesh.expect("skinned node has a mesh");
                let primitive = &asset.model.meshes[mesh_index][key.1 as usize];
                let split = self.tables.animated[&handle]
                    .split
                    .as_ref()
                    .and_then(|split| split.primitives.get(&key));
                let label = format!("animated {} skin {}/{}", handle.raw(), key.0, key.1);
                let uploaded = match &skinned {
                    Skinned::Cpu { vertices, extra } => self
                        .upload_dynamic_vertices(
                            &label,
                            vertices,
                            split.map_or(&primitive.indices, |split| &split.indices),
                        )
                        .and_then(|mut mesh| {
                            mesh.extra = extra
                                .as_ref()
                                .map(|extra| self.vertex_buffer(&label, extra, true))
                                .transpose()?;
                            Ok((mesh, None))
                        }),
                    Skinned::Gpu { source, bounds, .. } => {
                        // Uncut, it draws the source's triangles; cut, the
                        // copies' vertices too, by indices of its own.
                        let cpu = match split {
                            None => source.cpu.clone(),
                            Some(split) => {
                                let copied = (split.copies.iter())
                                    .map(|(vertex, _)| &primitive.positions[*vertex as usize]);
                                let positions = primitive.positions.iter().chain(copied);
                                std::sync::Arc::new(crate::tables::CpuGeometry::new(
                                    positions.copied().map(crate::convert::vec3).collect(),
                                    split.indices.clone(),
                                ))
                            }
                        };
                        let own = split.map(|split| split.indices.as_slice());
                        (self.skinning.mesh(gpu, source, cpu, own, *bounds))
                            .map(|(mesh, target)| (mesh, Some(target)))
                            .ok_or_else(|| {
                                format!("{label} has no room in the skinned vertex arena")
                            })
                    }
                };
                let (mut mesh, mut target) = match uploaded {
                    Ok(made) => made,
                    Err(refusal) => {
                        if let Some(instance) = self.tables.animated.get_mut(&handle) {
                            instance.refused.insert(key);
                            instance.refusal = Some(refusal);
                        }
                        continue;
                    }
                };
                let before = drawn_before.get(&key);
                // Made for new cuts: each vertex's previous position is where
                // the last frame drew it, a copy's where its source vertex
                // was, in its cut's piece or in the body.
                let own = primitive.positions.len();
                let copies: Vec<(u32, u32)> = split
                    .filter(|_| before.is_some())
                    .zip(self.tables.animated[&handle].split.as_ref())
                    .map_or(Vec::new(), |(primitive, split)| {
                        (primitive.copies.iter())
                            .map(|(vertex, cut)| (*vertex, split.joints[*cut]))
                            .collect()
                    });
                if let (
                    Skinned::Gpu {
                        source,
                        sets,
                        weights,
                        ..
                    },
                    Some(target),
                ) = (&skinned, &mut target)
                {
                    // Its copies' source vertices and palette sets.
                    let table = |copies: Vec<u32>| {
                        (!copies.is_empty()).then(|| std::sync::Arc::from(copies))
                    };
                    let drawn_copies = split
                        .map_or(&[][..], |split| split.copies.as_slice())
                        .iter()
                        .flat_map(|(vertex, cut)| [*vertex, *cut as u32 + 1])
                        .collect();
                    if keep {
                        self.skinning.make_previous(gpu, &mut mesh, target);
                    }
                    mesh.revision = self.skinning.next_pose();
                    // The previous vertices skinned again in the pose they
                    // were drawn in: a copy by its piece's palettes, when the
                    // last cuts had one of its vertex for its joint, else by
                    // the body's.
                    let posed_before = before
                        .filter(|before| matches!(before.drawn, Drawn::Posed))
                        .zip(drawn_pose.as_ref());
                    if let Some((before, pose)) = posed_before {
                        let (palette, pieces) = palettes(pose.as_ref(), asset, node);
                        let sets = std::iter::once(&palette).chain(&pieces);
                        let sets = (self.skinning).palettes(palette.len(), sets.map(Vec::as_slice));
                        let set = |copy| (before.copies.get(copy)).map_or(0, |(_, cut)| cut + 1);
                        target.copies = table(
                            (copies.iter())
                                .flat_map(|copy| [copy.0, set(copy) as u32])
                                .collect(),
                        );
                        let weights_before =
                            morph_weights(pose.as_ref(), &asset.model, key.0 as usize);
                        self.skinning.queue(
                            source,
                            core_lit,
                            sets,
                            weights_before,
                            own,
                            &mesh,
                            target,
                            Write::Previous,
                        );
                    }
                    target.copies = table(drawn_copies);
                    let write = match (keep, posed_before) {
                        (true, None) => Write::Fresh,
                        _ => Write::Pose,
                    };
                    self.skinning
                        .queue(source, core_lit, *sets, weights, own, &mesh, target, write);
                }
                if let (Some((Drawn::Positions(drawn), placed)), None) = (
                    before.map(|before| (&before.drawn, &before.copies)),
                    &target,
                ) {
                    let current = mesh.cpu.positions().into_owned();
                    let drawn = drawn.positions();
                    let positions: Vec<Vec3> = (0..current.len())
                        .map(|output| {
                            let index = match output.checked_sub(own) {
                                None => output,
                                Some(copy) => placed
                                    .get(&copies[copy])
                                    .map_or(copies[copy].0 as usize, |(index, _)| *index),
                            };
                            drawn.get(index).copied().unwrap_or(current[output])
                        })
                        .collect();
                    let mut previous = vec![0.0; positions.len() * VERTEX_FLOATS];
                    for (vertex, position) in previous
                        .as_chunks_mut::<VERTEX_FLOATS>()
                        .0
                        .iter_mut()
                        .zip(&positions)
                    {
                        vertex[..3].copy_from_slice(&position.to_array());
                    }
                    // Without room for it, the mesh draws without motion
                    // history.
                    if let Ok(buffer) = self.vertex_buffer(&label, &previous, true) {
                        let history = mesh.skinned.get_or_insert_default();
                        history.previous = Some(buffer);
                        history.previous_positions = Some(std::sync::Arc::new(
                            crate::tables::CpuGeometry::new(positions, Vec::new()),
                        ));
                    }
                }
                if let Some(instance) = self.tables.animated.get_mut(&handle) {
                    instance.skinned.0.push(SkinnedMesh { key, target, mesh });
                }
            }
        }
        resplit
    }

    /// Write a primitive's vertices as the CPU skinned them. While frames
    /// draw motion (`keep`), vertices a frame has `drawn` stay as they were
    /// for the next frame's motion, and these go into the other buffer.
    fn skinned_on_cpu(
        &mut self,
        handle: RenderHandle,
        key: (u32, u32),
        vertices: &[f32],
        extra: Option<&[f32]>,
        keep: bool,
        drawn: bool,
    ) {
        let gpu = &self.gpu;
        let mesh = (self.tables.animated.get_mut(&handle))
            .and_then(|instance| instance.skinned.get_mut(&key));
        let Some(SkinnedMesh { mesh, .. }) = mesh else {
            return;
        };
        let history = mesh.skinned.get_or_insert_default();
        if !keep {
            *history = SkinnedHistory::default();
        } else if drawn {
            let next = (history.previous.take())
                .or_else(|| history.spare.take())
                .or_else(|| own_vertex_buffer(gpu, mesh.vertices.size));
            match next {
                Some(next) => {
                    history.previous = Some(std::mem::replace(&mut mesh.vertices, next));
                    history.previous_positions = Some(mesh.cpu.clone());
                }
                // No room for a second buffer: the mesh draws without motion
                // history, as on a frame without motion.
                None => *history = SkinnedHistory::default(),
            }
        }
        gpu.queue.write_buffer(
            &mesh.vertices.buffer,
            mesh.vertices.offset,
            bytemuck::cast_slice(vertices),
        );
        if let (Some(stream), Some(extra)) = (&mesh.extra, extra) {
            gpu.queue
                .write_buffer(&stream.buffer, stream.offset, bytemuck::cast_slice(extra));
        }
        mesh.bounds = vertex_bounds(vertices);
        mesh.cpu = std::sync::Arc::new(crate::tables::CpuGeometry::new(
            vertex_positions(vertices),
            mesh.cpu.indices().into_owned(),
        ));
    }

    /// At the start of a frame with motion: skinned vertices a frame has
    /// drawn since their pose changed are their own previous vertices again.
    pub(crate) fn settle_skinned_history(&mut self) {
        self.queue_settled_history();
        self.skinning.flush(&self.gpu);
    }

    fn queue_settled_history(&mut self) {
        let frames = self.temporal.motion_frames();
        let tables = &mut self.tables;
        if std::mem::take(&mut self.skinned_stale) {
            let stale = (tables.animated.iter())
                .filter(|(_, instance)| instance.history == History::Stale)
                .map(|(handle, _)| *handle);
            self.skinned_settling.extend(stale);
        }
        let (gpu, skinning, assets) = (&self.gpu, &mut self.skinning, &tables.animated_assets);
        let animated = &mut tables.animated;
        self.skinned_settling.retain(|handle| {
            let Some(instance) = animated.get_mut(handle) else {
                return false;
            };
            match instance.history {
                History::Settled => return false,
                // Written for this frame: it draws its pose's motion.
                History::Moving if instance.skinned_at == frames => return true,
                _ => {}
            }
            instance.history = History::Settled;
            instance.posed_before = None;
            let asset = assets.get(instance.slot);
            for SkinnedMesh { key, target, mesh } in &mut instance.skinned.0 {
                let Some(target) = target else {
                    // Skinned on the CPU, the buffer that held the previous
                    // ones is kept for the next pose.
                    if let Some(history) = &mut mesh.skinned {
                        if let Some(previous) = history.previous.take() {
                            history.spare = Some(previous);
                        }
                        history.previous_positions = None;
                    }
                    continue;
                };
                let Some(source) = asset.and_then(|asset| gpu_source(asset, *key)) else {
                    continue;
                };
                skinning.make_previous(gpu, mesh, target);
                skinning.settle(source, mesh, target);
            }
            false
        });
    }

    /// Frames no longer draw motion: no skinned vertices are kept.
    pub(crate) fn forget_skinned_history(&mut self) {
        self.skinned_settling.clear();
        self.skinned_stale = true;
        for instance in self.tables.animated.values_mut() {
            instance.history = History::Stale;
            instance.posed_before = None;
            let skinned = instance.skinned.0.iter_mut();
            for history in skinned.filter_map(|skinned| skinned.mesh.skinned.as_mut()) {
                *history = SkinnedHistory::default();
            }
        }
        self.skinning.forget_previous();
    }

    /// Re-write the instance's part rows with their node poses (rigid parts)
    /// and skinned bounds.
    pub(crate) fn write_animated_parts(&mut self, handle: RenderHandle) {
        // Compared with the pose last marked, not the last one drawn, so a
        // slow drift marks when it adds up.
        let posed = self.tables.parts.lighting
            && self.tables.animated.get_mut(&handle).is_some_and(|row| {
                let parts = self.tables.nodes.get(&handle).map(|node| &node.parts);
                let moves =
                    (parts.into_iter().flatten()).any(|part| self.tables.parts.moves(*part));
                let within = if moves { RESTS } else { STILL };
                let same = match (&row.lit_pose, &row.pose) {
                    (Some(lit), Some(pose)) => still(lit, pose, within),
                    (lit, pose) => lit.is_none() && pose.is_none(),
                };
                if !same {
                    row.lit_pose = row.pose.clone();
                }
                !same
            });
        let (Some(instance), Some(node)) = (
            self.tables.animated.get(&handle),
            self.tables.nodes.get(&handle),
        ) else {
            return;
        };
        // Waiting for a texture or a product shader's variant
        // (`rebuild_parts`), it has no parts yet.
        if node.parts.is_empty() {
            return;
        }
        // `rebuild_parts` sets both from one `animated_parts` call.
        debug_assert_eq!(node.parts.len(), instance.part_nodes.len());
        let asset = self.tables.animated_assets.get(instance.slot);
        for (part, glb_node) in node.parts.iter().zip(&instance.part_nodes) {
            let local = asset.map_or(Mat4::IDENTITY, |asset| {
                placed_mesh(instance, asset, *glb_node)
            });
            let meta = (self.tables.parts.meta.get(*part as usize)).and_then(Option::as_ref);
            let deformed = meta.is_some_and(|part| {
                matches!(part.mesh, crate::tables::MeshRef::AnimatedSkinned(..))
            });
            let bounds = meta
                .and_then(|part| self.part_mesh(part))
                .map(|mesh| mesh.bounds);
            let state = &mut self.tables.parts.state[*part as usize];
            state.local = Some(local);
            if let Some(bounds) = bounds {
                state.local_bounds = bounds;
            }
            if deformed && posed {
                self.tables.parts.pose(*part);
            }
            self.tables.parts.write(
                *part,
                &node.world,
                node.world_visible,
                node.world_layer,
                node.shadow_casting.casts(),
                node.carried,
            );
        }
    }

    fn report_animated_bounds(&mut self, handle: RenderHandle) {
        let Some(instance) = self.tables.animated.get_mut(&handle) else {
            return;
        };
        if !instance.bounds_pending {
            return;
        }
        instance.bounds_pending = false;
        let (Some(object_id), generation, request) = (
            instance.object_id,
            instance.generation,
            instance.inspection.bounds_request,
        ) else {
            return;
        };
        let bounds = self.animated_world_bounds(handle);
        self.animation_facts.push(AnimationFact::MeshInspection {
            object_id,
            generation,
            request,
            bounds: bounds.map(|bounds| {
                (
                    crate::convert::array(bounds.min),
                    crate::convert::array(bounds.max),
                )
            }),
        });
    }

    /// Posed world bounds: every vertex at its current pose, and each splat
    /// joint's Gaussians moved by that joint (`posed_splat_bounds`).
    pub(crate) fn animated_world_bounds(&self, handle: RenderHandle) -> Option<Aabb> {
        let instance = self.tables.animated.get(&handle)?;
        let asset = self.tables.animated_assets.get(instance.slot)?;
        let world = self.tables.nodes.get(&handle)?.world;
        let mut bounds = Aabb::EMPTY;
        for &node_index in &asset.model.order {
            let node = &asset.model.nodes[node_index];
            let Some(mesh) = node.mesh else { continue };
            for (primitive_index, primitive) in asset.model.meshes[mesh].iter().enumerate() {
                let key = (node_index as u32, primitive_index as u32);
                if let Some(skinned) = instance.skinned.get(&key) {
                    // Skinned on the GPU, its bounds are its joints' reach:
                    // a bounds request poses its vertices here.
                    let local = if instance.skinned.on_gpu(&key) {
                        self.skinned_pose(&crate::tables::MeshRef::AnimatedSkinned(
                            handle, key.0, key.1,
                        ))
                        .map_or(skinned.bounds, |pose| {
                            let mut bounds = Aabb::EMPTY;
                            for position in pose.positions() {
                                bounds.include(position);
                            }
                            bounds
                        })
                    } else {
                        skinned.bounds
                    };
                    let placed = world * placed_mesh(instance, asset, node_index);
                    let skinned = local.transformed(&placed);
                    if !skinned.is_empty() {
                        bounds.include(skinned.min);
                        bounds.include(skinned.max);
                    }
                    continue;
                }
                let matrix = world * node_matrix(instance, asset, node_index);
                for position in &primitive.positions {
                    bounds.include(matrix.transform_point3(crate::convert::vec3(*position)));
                }
            }
        }
        bounds = bounds.union(&self.splat_bounds(handle));
        let finite = bounds.min.is_finite() && bounds.max.is_finite();
        (!bounds.is_empty() && finite).then_some(bounds)
    }

    /// The posed world bounds of the splats of `handle`; empty when it has
    /// none.
    pub(crate) fn splat_bounds(&self, handle: RenderHandle) -> Aabb {
        let mut bounds = Aabb::EMPTY;
        let Some(instance) = self.tables.animated.get(&handle) else {
            return bounds;
        };
        let (Some(asset), Some(node)) = (
            self.tables.animated_assets.get(instance.slot),
            self.tables.nodes.get(&handle),
        ) else {
            return bounds;
        };
        for &(glb_node, set) in &asset.splat_nodes {
            let draw = splat_draw(
                instance,
                asset,
                glb_node,
                set,
                node.world,
                [1.0; 3],
                1.0,
                0.0,
                false,
                crate::splats::GroupTints::default(),
                0,
            );
            bounds = bounds.union(&posed_splat_bounds(&asset.splat_sets[set], &draw));
        }
        bounds
    }

    /// The figures with splats shown in the backdrop, in view or not.
    pub(crate) fn backdrop_splats(&self) -> impl Iterator<Item = RenderHandle> + '_ {
        let animated = self.tables.animated.iter();
        animated.filter_map(|(handle, instance)| {
            let asset = self.tables.animated_assets.get(instance.slot)?;
            let node = self.tables.nodes.get(handle)?;
            let backdrop =
                crate::frame::ViewLayer::of(node.world_layer) == crate::frame::ViewLayer::Backdrop;
            (backdrop && node.world_visible && !asset.splat_nodes.is_empty()).then_some(*handle)
        })
    }

    /// Whether any instance has splats to draw.
    pub(crate) fn has_splats(&self) -> bool {
        self.tables.animated.iter().any(|(_, instance)| {
            let asset = self.tables.animated_assets.get(instance.slot);
            asset.is_some_and(|asset| !asset.splat_nodes.is_empty())
        })
    }

    /// The splat instances a view of `layer` draws: each visible animated
    /// instance with splat sets whose bounds meet the frustum of
    /// `view_proj`, farthest first.
    pub(crate) fn splat_instances(
        &self,
        layer: crate::frame::ViewLayer,
        view_proj: &Mat4,
        eye: Vec3,
        apply_fade: bool,
    ) -> Vec<crate::splats::SplatInstance> {
        let frustum = crate::batch::Frustum::new(view_proj);
        let mut instances = Vec::new();
        for (handle, instance) in self.tables.animated.iter() {
            let Some(asset) = self.tables.animated_assets.get(instance.slot) else {
                continue;
            };
            if asset.splat_nodes.is_empty() {
                continue;
            }
            let Some(node) = self.tables.nodes.get(handle) else {
                continue;
            };
            if !node.world_visible || crate::frame::ViewLayer::of(node.world_layer) != layer {
                continue;
            }
            let appearance = match &node.kind {
                NodeKind::AnimatedMesh(descriptor) => Some(&descriptor.splat),
                _ => None,
            };
            // A view (the one caller applying the fade) draws nothing of a
            // wholly transparent figure; it still casts.
            let opacity = 1.0 - appearance.map_or(0.0, |appearance| appearance.transparency);
            if apply_fade && opacity <= 0.0 {
                continue;
            }
            let multiplier = appearance.map_or([1.0; 3], |appearance| appearance.multiplier);
            let surface_bias = appearance.map_or(0.0, |appearance| appearance.surface_bias);
            let material = appearance.is_some_and(|appearance| appearance.material);
            let groups = match &node.kind {
                NodeKind::AnimatedMesh(descriptor) => {
                    crate::splats::GroupTints::of(&descriptor.splat_groups)
                }
                _ => crate::splats::GroupTints::default(),
            };
            let color_set = match &node.kind {
                NodeKind::AnimatedMesh(descriptor) => descriptor.splat_color_set,
                _ => 0,
            };
            let mut bounds = Aabb::EMPTY;
            let mut sets = Vec::with_capacity(asset.splat_nodes.len());
            for &(glb_node, set) in &asset.splat_nodes {
                let splat_set = &asset.splat_sets[set];
                let draw = splat_draw(
                    instance,
                    asset,
                    glb_node,
                    set,
                    node.world,
                    multiplier,
                    1.0,
                    surface_bias,
                    material,
                    groups,
                    color_set,
                );
                bounds = bounds.union(&posed_splat_bounds(splat_set, &draw));
                sets.push(draw);
            }
            // On a pixel grid or see-through its base meshes draw in its
            // layer, inside its bounds.
            let base = match (&node.kind, appearance) {
                (NodeKind::AnimatedMesh(descriptor), Some(a)) if layered(a) => {
                    layer_meshes(instance, asset, descriptor, multiplier, node.world, false)
                }
                _ => Vec::new(),
            };
            // There it draws no core, which still casts as its core.
            let cores = match (&node.kind, appearance) {
                (NodeKind::AnimatedMesh(descriptor), Some(a))
                    if layered(a)
                        && a.shadow_caster == render_model::SplatShadowCaster::Core
                        && descriptor.shadow_casting.casts() =>
                {
                    layer_meshes(instance, asset, descriptor, multiplier, node.world, true)
                }
                _ => Vec::new(),
            };
            for base in base.iter().chain(&cores) {
                let mesh = if base.skinned {
                    instance.skinned.get(&base.key)
                } else {
                    asset.rigid.get(&base.key)
                };
                if let Some(mesh) = mesh {
                    bounds = bounds.union(&mesh.bounds.transformed(&base.model));
                }
            }
            if bounds.is_empty() || !frustum.intersects(&bounds) {
                continue;
            }
            let depth_sq = ((bounds.min + bounds.max) * 0.5).distance_squared(eye);
            // One distance curve: the splats over their own base mesh close
            // up (the close bias), as they are through the middle, fading out
            // over it far off (weight below 1).
            if apply_fade {
                if let Some(a) = appearance {
                    let dist = depth_sq.sqrt();
                    let smooth = |u: f32| {
                        let u = u.clamp(0.0, 1.0);
                        u * u * (3.0 - 2.0 * u)
                    };
                    let mut weight = 1.0;
                    if a.fade_far > a.fade_near && dist > a.fade_near {
                        // Past it the Gaussians are gone; a gridded figure's
                        // base meshes still draw in its run, as a smooth
                        // figure's do as parts.
                        if dist >= a.fade_far && base.is_empty() {
                            continue;
                        }
                        weight = 1.0 - smooth((dist - a.fade_near) / (a.fade_far - a.fade_near));
                    } else if a.close_far > a.close_near && dist < a.close_far {
                        let near =
                            1.0 - smooth((dist - a.close_near) / (a.close_far - a.close_near));
                        if a.close_bias > 0.0 {
                            for draw in &mut sets {
                                draw.surface_bias += (a.close_bias - draw.surface_bias) * near;
                            }
                        }
                    }
                    if weight != 1.0 {
                        for draw in &mut sets {
                            draw.fade_weight = weight;
                        }
                    }
                }
            }
            let grid = appearance
                .filter(|appearance| appearance.pixel_grid > 0)
                .map(|appearance| crate::splats::SplatGrid {
                    pixels: appearance.pixel_grid,
                    cutoff: appearance.pixel_coverage,
                    palette: appearance.palette.clone(),
                    origin: node.world.w_axis.truncate(),
                });
            // Cards draw in runs of their asset's instances.
            let cards = asset
                .splat_sets
                .first()
                .filter(|set| set.cards.is_some())
                .map(|_| instance.slot);
            let light = appearance
                .filter(|appearance| appearance.lighting == render_model::SplatLighting::Lit)
                .map(|appearance| (appearance.light_floor, appearance.diffuse_wrap));
            let casts = match &node.kind {
                NodeKind::AnimatedMesh(descriptor) => descriptor.shadow_casting.casts(),
                _ => false,
            };
            let caster = appearance
                .map(|appearance| appearance.shadow_caster)
                .filter(|caster| casts && !caster.is_none());
            instances.push(crate::splats::SplatInstance {
                handle: *handle,
                sets,
                depth: depth_sq,
                bounds,
                grid,
                light,
                caster,
                cards,
                base,
                cores,
                casts,
                opacity,
            });
        }
        instances.sort_by(|a, b| {
            b.depth
                .total_cmp(&a.depth)
                .then_with(|| a.handle.cmp(&b.handle))
        });
        instances
    }

    /// List what each world shadow layer's splat instances cast this frame
    /// (`SplatAppearance::shadow_caster`, while the instance casts): within
    /// the layer's view and its light's reach. A layer whose splat casters
    /// moved, posed or changed (the colours its Gaussians draw among what
    /// changes) is stale. A software adapter casts
    /// ellipsoids for Gaussians.
    pub(crate) fn prepare_splat_casters(&mut self) {
        if !self.splats.draws() {
            return;
        }
        // A crowd of plain meshes is not gone through every frame.
        let mut assets = self.tables.animated_assets.values();
        let any = assets.any(|asset| !asset.splat_nodes.is_empty());
        let casting = any
            && self.tables.animated.keys().any(|handle| {
                self.tables
                    .nodes
                    .get(handle)
                    .is_some_and(|node| match &node.kind {
                        // A gridded or see-through figure's base meshes and
                        // core cast here too.
                        NodeKind::AnimatedMesh(descriptor) => {
                            descriptor.shadow_casting.casts()
                                && (!descriptor.splat.shadow_caster.is_none()
                                    || layered(&descriptor.splat))
                        }
                        _ => false,
                    })
            });
        let lights: Vec<_> = self
            .shadows
            .layers
            .iter()
            .map(|layer| {
                let draws = !layer.is_backdrop()
                    && layer.is_fine()
                    && layer.has_view()
                    && !layer.readers.is_empty();
                (casting && draws).then(|| {
                    (
                        layer.light_camera(),
                        layer.tile.size,
                        layer.is_cascade(),
                        layer.reach(),
                    )
                })
            })
            .collect();
        let listed: Vec<Vec<crate::splats::SplatInstance>> = lights
            .iter()
            .map(|light| {
                let Some((camera, _, _, reach)) = light else {
                    return Vec::new();
                };
                self.splat_instances(
                    crate::frame::ViewLayer::World,
                    &camera.view_proj,
                    camera.eye,
                    false,
                )
                .into_iter()
                // A core casts through the opaque meshes' shadow pass; a
                // gridded or see-through figure's base meshes and core
                // through this one.
                .filter(|instance| {
                    gaussian_caster(instance).is_some()
                        || instance.casts && !instance.base.is_empty()
                        || !instance.cores.is_empty()
                })
                .filter(|instance| {
                    reach.is_none_or(|(at, range)| {
                        let bounds = &instance.bounds;
                        let radius = (bounds.max - bounds.min).length() * 0.5;
                        at.distance((bounds.min + bounds.max) * 0.5) <= range + radius
                    })
                })
                .collect()
            })
            .collect();
        let gaussians = self.splats.casts_splats();
        for (layer, instances) in self.shadows.layers.iter_mut().zip(&listed) {
            use std::hash::{Hash, Hasher};
            // It keeps what it last drew until a view reads it again.
            if layer.readers.is_empty() {
                continue;
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            for instance in instances {
                instance.handle.hash(&mut hasher);
                instance.caster.hash(&mut hasher);
                for draw in &instance.sets {
                    draw.set.slot.hash(&mut hasher);
                    draw.set.set.hash(&mut hasher);
                    for value in draw.model.to_cols_array() {
                        value.to_bits().hash(&mut hasher);
                    }
                    for value in draw.palette.iter().flatten() {
                        value.to_bits().hash(&mut hasher);
                    }
                    // Gaussians cast by the opacities they draw; an
                    // ellipsoid has no colours.
                    if gaussians && instance.caster == Some(render_model::SplatShadowCaster::Splats)
                    {
                        splat_set(&self.tables, draw.set)
                            .map(|set| set.color_set_start(draw.color_set))
                            .hash(&mut hasher);
                    }
                }
                // Its skinned base meshes and core pose with its sets'
                // palettes.
                for base in instance.base.iter().chain(&instance.cores) {
                    base.key.hash(&mut hasher);
                    for value in base.model.to_cols_array() {
                        value.to_bits().hash(&mut hasher);
                    }
                }
            }
            let signature = if instances.is_empty() {
                0
            } else {
                hasher.finish() | 1
            };
            if layer.splat_signature != signature {
                layer.stale = crate::shadow_area::Stale::Whole;
                layer.splat_signature = signature;
            }
            layer.splat_casters = !instances.is_empty();
        }
        let mut refused = false;
        let inputs: Vec<Option<crate::splats::LayerCasters<'_>>> = lights
            .iter()
            .zip(&listed)
            .map(|(light, instances)| {
                let (camera, tile, cascade, _) = light.as_ref()?;
                if instances.is_empty() {
                    return None;
                }
                let (mut splats, mut ellipsoids, mut meshes) = (Vec::new(), Vec::new(), Vec::new());
                for instance in instances {
                    if instance.casts {
                        meshes.extend(base_draws(&self.tables, instance.handle, &instance.base));
                    }
                    meshes.extend(base_draws(&self.tables, instance.handle, &instance.cores));
                    if gaussian_caster(instance).is_none() {
                        continue;
                    }
                    let wants = instance.caster == Some(render_model::SplatShadowCaster::Splats);
                    refused |= wants && !gaussians;
                    let as_gaussians = gaussians && wants;
                    for draw in &instance.sets {
                        let Some(set) = splat_set(&self.tables, draw.set) else {
                            continue;
                        };
                        // Cards cast as ellipsoids.
                        if as_gaussians && set.cards.is_none() {
                            splats.push((set, draw));
                        } else {
                            ellipsoids.push((set, draw));
                        }
                    }
                }
                Some(crate::splats::LayerCasters {
                    camera: *camera,
                    tile: *tile,
                    cascade: *cascade,
                    splats,
                    ellipsoids,
                    meshes,
                })
            })
            .collect();
        let casts = inputs.iter().any(Option::is_some);
        if !self.splats.prepare_casters(&self.gpu, &inputs) {
            // Drawn without their Gaussians, these layers are drawn again
            // next frame, whatever their splat casters are then.
            for (layer, input) in self.shadows.layers.iter_mut().zip(&inputs) {
                if input.as_ref().is_some_and(|input| !input.splats.is_empty()) {
                    layer.splat_signature = crate::shadows::UNDRAWN_SPLATS;
                }
            }
        }
        if refused {
            self.splats.caster_refused();
        }
        if casts && !self.splats.has_caster_pipelines() {
            let module = crate::pipelines::standard(self.layouts.shaders.module(
                &self.gpu.device,
                crate::shaders::Entry::SplatCaster,
                crate::shaders::Features::default(),
            ));
            self.splats.ensure_caster_pipelines(
                &self.gpu.device,
                &module,
                &self.layouts.casters,
                &self.layouts.shadow_layer,
            );
        }
    }

    /// A joint's current transform in its instance's space.
    /// Every uploaded animated mesh: assets' rigid primitives and instances'
    /// skinned buffers.
    pub(crate) fn for_each_animated_mesh(&self, visit: &mut dyn FnMut(&GpuMesh)) {
        for asset in self.tables.animated_assets.values() {
            asset.rigid.values().for_each(&mut *visit);
        }
        for instance in self.tables.animated.values() {
            for skinned in &instance.skinned.0 {
                visit(&skinned.mesh);
            }
        }
    }

    /// The posed transform of a node of `handle`'s asset, by index: what a
    /// joint-attached child hangs from.
    pub(crate) fn joint_pose_at(&self, handle: RenderHandle, node: usize) -> Option<Mat4> {
        let instance = self.tables.animated.get(&handle)?;
        let asset = self.tables.animated_assets.get(instance.slot)?;
        (node < asset.rest.len()).then(|| placed_node(instance, asset, node))
    }

    /// The node of an animated instance's rig joint.
    pub(crate) fn rig_node(&self, handle: RenderHandle, joint: u32) -> Option<usize> {
        let instance = self.tables.animated.get(&handle)?;
        let asset = self.tables.animated_assets.get(instance.slot)?;
        asset.rig.get(joint as usize).copied().flatten()
    }

    /// Each rig joint of an animated instance with the nearest rig joint
    /// above it, as drawn, in the instance's space: its bones.
    pub(crate) fn joint_bones(&self, handle: RenderHandle) -> Vec<(Vec3, Vec3)> {
        let Some(instance) = self.tables.animated.get(&handle) else {
            return Vec::new();
        };
        let Some(asset) = self.tables.animated_assets.get(instance.slot) else {
            return Vec::new();
        };
        let in_rig: std::collections::HashSet<usize> =
            asset.rig.iter().flatten().copied().collect();
        let at = |node: usize| node_matrix(instance, asset, node).w_axis.truncate();
        asset
            .rig
            .iter()
            .flatten()
            .filter_map(|&node| {
                let mut parent = asset.model.nodes[node].parent;
                while let Some(above) = parent.filter(|above| !in_rig.contains(above)) {
                    parent = asset.model.nodes[above].parent;
                }
                Some((at(node), at(parent?)))
            })
            .collect()
    }

    /// An animated instance's IK chains as its pose was evaluated, in its
    /// space: each target, the drawn end joint, and whether the chain
    /// straightened.
    pub(crate) fn ik_reaches(&self, handle: RenderHandle) -> Vec<(Vec3, Option<Vec3>, bool)> {
        let Some(instance) = self.tables.animated.get(&handle) else {
            return Vec::new();
        };
        let Some(asset) = self.tables.animated_assets.get(instance.slot) else {
            return Vec::new();
        };
        instance
            .pose
            .iter()
            .flat_map(|pose| &pose.ik)
            .map(|chain| {
                let end = chain
                    .end
                    .map(|node| node as usize)
                    .filter(|node| *node < asset.rest.len())
                    .map(|node| node_matrix(instance, asset, node).w_axis.truncate());
                (Vec3::from_array(chain.target), end, chain.straightened)
            })
            .collect()
    }

    /// The parts of an animated instance's node, in draw order: each GLB node
    /// with a mesh, each primitive, with its material binding.
    /// Each drawn primitive's mesh, index count, material and material slot;
    /// the materials it names, defined or not, are noted in `used`. A
    /// primitive whose mesh is not uploaded (skinned joints without
    /// weights) draws nothing.
    /// Each part: its mesh, index count, material and material slot, for a
    /// splat core the colour multiplier it draws with and whether it casts
    /// (`SplatShadowCaster::Core`), and for a hybrid figure's base mesh the
    /// colour multiplier its material's colour takes.
    pub(crate) fn animated_parts(
        &mut self,
        handle: RenderHandle,
        used: &mut Vec<u32>,
    ) -> Vec<AnimatedPart> {
        let Some(instance) = self.tables.animated.get(&handle) else {
            return Vec::new();
        };
        let Some(asset) = self.tables.animated_assets.get(instance.slot) else {
            // No parts, so no part nodes: a redefinition re-derives the parts
            // between retiring the old asset and admitting the new one.
            if let Some(instance) = self.tables.animated.get_mut(&handle) {
                instance.part_nodes.clear();
            }
            return Vec::new();
        };
        let overrides = match self.tables.nodes.get(&handle).map(|n| &n.kind) {
            Some(NodeKind::AnimatedMesh(descriptor)) => material_overrides(descriptor),
            _ => BTreeMap::new(),
        };
        let matte = instance.inspection.matte;
        let core_lit = core_look(&self.tables, handle);
        // On a pixel grid or see-through a base mesh draws in the figure's
        // layer.
        let gridded = core_lit.is_none();
        // The core's colour multiplier, and whether it casts.
        let (multiplier, core_casts) = match self.tables.nodes.get(&handle).map(|node| &node.kind) {
            Some(NodeKind::AnimatedMesh(descriptor)) => (
                descriptor.splat.multiplier,
                descriptor.splat.shadow_caster == render_model::SplatShadowCaster::Core,
            ),
            _ => ([1.0; 3], false),
        };
        let mut parts = Vec::new();
        let mut part_nodes = Vec::new();
        let mut mattes = Vec::new();
        for &node_index in &asset.model.order {
            let node = &asset.model.nodes[node_index];
            let Some(mesh) = node.mesh else { continue };
            for (primitive_index, primitive) in asset.model.meshes[mesh].iter().enumerate() {
                if primitive.base && gridded {
                    continue;
                }
                // A splat core draws unlit or lit, or not on a pixel grid.
                let core = match (&primitive.core, core_lit) {
                    (None, _) => None,
                    (Some(_), None) => continue,
                    (Some(core), Some(lit)) => Some(lit && core.albedo.is_some()),
                };
                let mesh_ref = if primitive.deforms(node) {
                    crate::tables::MeshRef::AnimatedSkinned(
                        handle,
                        node_index as u32,
                        primitive_index as u32,
                    )
                } else {
                    crate::tables::MeshRef::AnimatedRigid(
                        instance.slot,
                        mesh as u32,
                        primitive_index as u32 | if core == Some(true) { LIT_CORE } else { 0 },
                    )
                };
                let uploaded = match &mesh_ref {
                    crate::tables::MeshRef::AnimatedSkinned(_, node, primitive) => {
                        instance.skinned.get(&(*node, *primitive)).is_some()
                    }
                    crate::tables::MeshRef::AnimatedRigid(_, mesh, primitive) => {
                        asset.rigid.contains_key(&(*mesh, *primitive))
                    }
                    _ => false,
                };
                if !uploaded {
                    continue;
                }
                let slot = primitive
                    .material
                    .and_then(|glb_material| material_slot(asset, glb_material));
                let material = match (
                    core_lit.filter(|_| primitive.core.is_some()),
                    primitive.material,
                ) {
                    // Lit, the core takes the world's light, roughness 1 and
                    // no metal; unlit, its colour as it is.
                    (Some(true), _) => AnimatedMaterial::LitFallback,
                    (Some(false), _) => AnimatedMaterial::Unlit,
                    (None, material) => match material {
                        Some(glb_material) => {
                            let id = material_of(asset, &overrides, glb_material);
                            let name = self.tables.names.id(&id);
                            used.push(name);
                            // Made below of the material's row, once it has one.
                            if matte && self.tables.materials.get(name).is_some() {
                                let matte_id = self.tables.names.id(&format!("{id}#matte"));
                                used.push(matte_id);
                                mattes.push(id);
                                AnimatedMaterial::Named(matte_id)
                            } else {
                                AnimatedMaterial::Named(name)
                            }
                        }
                        None => AnimatedMaterial::LitFallback,
                    },
                };
                let index_count = match &mesh_ref {
                    crate::tables::MeshRef::AnimatedSkinned(_, node, primitive) => instance
                        .skinned
                        .get(&(*node, *primitive))
                        .map_or(0, |mesh| mesh.cpu.index_count()),
                    _ => primitive.indices.len(),
                };
                parts.push((
                    mesh_ref,
                    index_count as u32,
                    material,
                    slot,
                    core.map(|_| (multiplier, core_casts)),
                    primitive.base.then_some(multiplier),
                ));
                part_nodes.push(node_index);
            }
        }
        if let Some(instance) = self.tables.animated.get_mut(&handle) {
            instance.part_nodes = part_nodes;
        }
        // Matte inspection: roughness 1, metalness 0 variants of the bound
        // materials.
        for id in mattes {
            let matte_id = format!("{id}#matte");
            if crate::tables::named(&self.tables.names, &self.tables.materials, &matte_id).is_some()
            {
                continue;
            }
            let materials = &self.tables.materials;
            let row = crate::tables::named(&self.tables.names, materials, &id);
            if let Some((row, last)) = row.and_then(|(id, row)| Some((row, materials.last(id)?))) {
                let mut descriptor = last.clone();
                descriptor.id = matte_id;
                descriptor.roughness = 1.0;
                descriptor.metalness = 0.0;
                let maps = row.maps.clone();
                self.define_material_with(descriptor, false, maps);
            }
        }
        parts
    }

    /// A vertex buffer holding `data`, rewritable when `dynamic`; refused
    /// when the device has no room for it.
    fn vertex_buffer(
        &self,
        label: &str,
        data: &[f32],
        dynamic: bool,
    ) -> Result<crate::arena::BufferRange, String> {
        let device = &self.gpu.device;
        // A rewritable stream may become a skinned mesh's vertices, which
        // the ray scene builds from.
        let usage = if dynamic {
            wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | crate::ray_scene::mesh_input(device)
        } else {
            wgpu::BufferUsages::VERTEX
        };
        crate::gpu::allocating(device, || {
            crate::gpu::buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: bytemuck::cast_slice(data),
                    usage,
                },
            )
        })
        .map(crate::arena::BufferRange::own)
        .map_err(|error| format!("{label} could not be uploaded: {error}"))
    }

    /// Upload a skinned primitive's vertices, which the CPU rewrites;
    /// refused when the device has no room for them.
    fn upload_dynamic_vertices(
        &self,
        label: &str,
        vertices: &[f32],
        indices: &[u32],
    ) -> Result<GpuMesh, String> {
        let device = &self.gpu.device;
        let ray_input = crate::ray_scene::mesh_input(device);
        let (vertex_buffer, index_buffer) = crate::gpu::allocating(device, || {
            (
                crate::gpu::buffer_init(
                    device,
                    &wgpu::util::BufferInitDescriptor {
                        label: Some(label),
                        contents: bytemuck::cast_slice(vertices),
                        usage: wgpu::BufferUsages::VERTEX
                            | wgpu::BufferUsages::COPY_DST
                            | ray_input,
                    },
                ),
                crate::gpu::buffer_init(
                    device,
                    &wgpu::util::BufferInitDescriptor {
                        label: Some(label),
                        contents: bytemuck::cast_slice(indices),
                        usage: wgpu::BufferUsages::INDEX | ray_input,
                    },
                ),
            )
        })
        .map_err(|error| format!("{label} could not be uploaded: {error}"))?;
        let geometry =
            crate::tables::CpuGeometry::new(vertex_positions(vertices), indices.to_vec());
        Ok(GpuMesh {
            skinned: Some(SkinnedHistory::default()),
            groups: vec![(0, 0, indices.len() as u32)],
            ..GpuMesh::plain(
                crate::arena::BufferRange::own(vertex_buffer),
                crate::arena::BufferRange::own(index_buffer),
                std::sync::Arc::new(geometry),
                vertex_bounds(vertices),
            )
        })
    }

    /// The pose a mesh skinned on the GPU is drawn in, for whoever wants its
    /// positions, on whatever thread; `None` for any other mesh.
    pub(crate) fn skinned_pose(&self, mesh_ref: &crate::tables::MeshRef) -> Option<SkinnedPose> {
        let crate::tables::MeshRef::AnimatedSkinned(handle, node, primitive) = mesh_ref else {
            return None;
        };
        let instance = self.tables.animated.get(handle)?;
        if !instance.skinned.on_gpu(&(*node, *primitive)) {
            return None;
        }
        let asset = self.tables.animated_assets.get(instance.slot)?;
        let glb_node = asset.model.nodes.get(*node as usize)?;
        let (palette, pieces) = palettes(instance.pose.as_ref(), asset, glb_node);
        let split = instance.split.as_ref();
        Some(SkinnedPose {
            model: asset.model.clone(),
            primitive: (glb_node.mesh?, *primitive as usize),
            palette,
            pieces,
            copies: split
                .and_then(|split| split.primitives.get(&(*node, *primitive)))
                .map_or_else(Vec::new, |split| split.copies.clone()),
            morph_weights: morph_weights(instance.pose.as_ref(), &asset.model, *node as usize)
                .to_vec(),
        })
    }

    /// The GPU mesh an animated part draws.
    pub(crate) fn animated_mesh(&self, mesh: &crate::tables::MeshRef) -> Option<&GpuMesh> {
        match mesh {
            crate::tables::MeshRef::AnimatedRigid(asset, mesh, primitive) => self
                .tables
                .animated_assets
                .get(*asset)
                .and_then(|asset| asset.rigid.get(&(*mesh, *primitive))),
            crate::tables::MeshRef::AnimatedSkinned(handle, node, primitive) => self
                .tables
                .animated
                .get(handle)
                .and_then(|instance| instance.skinned.get(&(*node, *primitive))),
            _ => None,
        }
    }

    pub(crate) fn remove_animated_instance(&mut self, handle: RenderHandle) {
        self.tables.animated.remove(&handle);
    }

    /// Material with GLB extras: the unlit extension and the emissive,
    /// normal and occlusion maps.
    pub(crate) fn define_material_with(
        &mut self,
        descriptor: RenderMaterialDescriptor,
        unlit: bool,
        maps: MaterialMaps,
    ) {
        let texture = descriptor
            .texture
            .as_ref()
            .and_then(|id| self.tables.textures.get(id));
        let mut params = MaterialParams::of(&descriptor, texture.map(|texture| texture.size));
        params.maps = maps;
        params.unlit = unlit;
        // GLB materials name no product shader, so all compose.
        let _ = self.insert_material(descriptor, &params);
    }
}

/// A node of an instance's mesh in the pose it draws, in the instance's
/// space: its evaluated pose, or the mesh at rest while no pose fits it.
fn node_matrix(instance: &AnimatedInstance, asset: &AnimatedAssetRow, node: usize) -> Mat4 {
    pose_matrix(instance.pose.as_ref(), asset, node)
}

/// [`node_matrix`] in `pose`.
fn pose_matrix(pose: Option<&EvaluatedPose>, asset: &AnimatedAssetRow, node: usize) -> Mat4 {
    match pose.filter(|pose| pose.nodes.len() == asset.rest.len()) {
        Some(pose) => Mat4::from_cols_array(&pose.nodes[node]),
        None => asset.rest[node],
    }
}

/// A skinned primitive's pose: what its drawn positions come from.
pub(crate) struct SkinnedPose {
    model: std::sync::Arc<GlbModel>,
    /// The primitive, by its mesh and its place there.
    primitive: (usize, usize),
    palette: Vec<Mat4>,
    pieces: Vec<Vec<Mat4>>,
    /// `SplitPrimitive::copies`.
    copies: Vec<(u32, usize)>,
    morph_weights: Vec<f32>,
}

impl SkinnedPose {
    /// A square moved whole by one joint, for tests: its corners in the
    /// order around it.
    #[cfg(test)]
    pub fn of_square(corners: [[f32; 3]; 4], joint: Mat4) -> Self {
        let primitive = glb::GlbPrimitive {
            positions: corners.to_vec(),
            normals: vec![[0.0, 1.0, 0.0]; 4],
            uvs: None,
            uvs1: None,
            tangents: None,
            colors: None,
            joints: Some(vec![[0; 4]; 4]),
            weights: Some(vec![[1.0, 0.0, 0.0, 0.0]; 4]),
            second: None,
            indices: vec![0, 1, 2, 0, 2, 3],
            material: None,
            core: None,
            base: false,
            morphs: None,
            held: None,
            outside: None,
        };
        Self {
            model: std::sync::Arc::new(GlbModel {
                nodes: Vec::new(),
                order: Vec::new(),
                meshes: vec![vec![primitive]],
                splats: Vec::new(),
                skins: Vec::new(),
                clips: Vec::new(),
                materials: Vec::new(),
                textures: Vec::new(),
                morphs: Default::default(),
                cut_parents: Vec::new(),
                garments: Vec::new(),
            }),
            primitive: (0, 0),
            palette: vec![joint],
            pieces: Vec::new(),
            copies: Vec::new(),
            morph_weights: Vec::new(),
        }
    }

    /// The primitive's own vertices, then the copies.
    pub fn positions(&self) -> Vec<Vec3> {
        let primitive = &self.model.meshes[self.primitive.0][self.primitive.1];
        let own = (0..primitive.positions.len()).map(|vertex| (vertex, &self.palette));
        let copies =
            (self.copies.iter()).map(|(vertex, piece)| (*vertex as usize, &self.pieces[*piece]));
        own.chain(copies)
            .map(|(vertex, palette)| {
                blended(palette, primitive, vertex).transform_point3(crate::convert::vec3(morphed(
                    primitive,
                    vertex,
                    &self.morph_weights,
                )))
            })
            .collect()
    }
}

/// The weights of `node`'s morph targets in `pose`, by their place in its
/// mesh: at rest without a pose laid out for the mesh.
fn morph_weights<'a>(
    pose: Option<&'a EvaluatedPose>,
    model: &'a GlbModel,
    node: usize,
) -> &'a [f32] {
    let weights = pose.map_or(&[][..], |pose| &pose.morph_weights);
    model.morphs.weights_of(node, weights)
}

/// What poses the vertices of a node's deformed primitives
/// (`GlbPrimitive::influences`): its skin's palettes, or the identity for a
/// node without a skin, whose vertices stay in its own space.
fn palettes(
    pose: Option<&EvaluatedPose>,
    asset: &AnimatedAssetRow,
    node: &glb::GlbNode,
) -> (Vec<Mat4>, Vec<Vec<Mat4>>) {
    match node.skin.and_then(|skin| asset.model.skins.get(skin)) {
        Some(skin) => skin_palettes(pose, asset, skin),
        None => (vec![Mat4::IDENTITY], Vec::new()),
    }
}

/// A skin's palette in an instance's pose, and each severed piece's: every
/// joint in the piece's own frozen pose where the piece is, so a vertex
/// weighted partly to a joint another cut owns stays rigid with its piece.
fn skin_palettes(
    pose: Option<&EvaluatedPose>,
    asset: &AnimatedAssetRow,
    skin: &glb::GlbSkin,
) -> (Vec<Mat4>, Vec<Vec<Mat4>>) {
    let palette = skin
        .joints
        .iter()
        .zip(&skin.inverse_binds)
        .map(|(joint, inverse)| pose_matrix(pose, asset, *joint) * *inverse)
        .collect();
    let pieces = pose
        .map_or(&[][..], |pose| pose.pieces.as_slice())
        .iter()
        .map(|piece| {
            skin.joints
                .iter()
                .zip(&skin.inverse_binds)
                .map(|(joint, inverse)| {
                    piece
                        .nodes
                        .get(*joint)
                        .map_or(Mat4::IDENTITY, Mat4::from_cols_array)
                        * *inverse
                })
                .collect()
        })
        .collect();
    (palette, pieces)
}

/// A vertex's blend of its joints' palette matrices.
fn blended(palette: &[Mat4], primitive: &glb::GlbPrimitive, vertex: usize) -> Mat4 {
    let mut matrix = Mat4::ZERO;
    for (joint, weight) in primitive.influences(vertex) {
        if weight > 0.0 {
            if let Some(joint_matrix) = palette.get(usize::from(joint)) {
                matrix += *joint_matrix * weight;
            }
        }
    }
    matrix
}

/// Skin a primitive on the CPU, its own vertices by `palette` and each copy
/// by its cut's piece palette: its vertices in the renderer's layout, with
/// `colors`, and its extra stream.
#[allow(clippy::too_many_arguments)]
fn skin_on_cpu(
    model: &GlbModel,
    primitive: &glb::GlbPrimitive,
    colors: Option<&[[f32; 4]]>,
    palette: &[Mat4],
    pieces: &[Vec<Mat4>],
    copies: &[(u32, usize)],
    morph_weights: &[f32],
) -> (Vec<f32>, Option<Vec<f32>>) {
    let own = primitive.positions.len();
    let count = own + copies.len();
    let mut positions = Vec::with_capacity(count);
    let mut normals = Vec::with_capacity(count);
    let mut tangents = Vec::with_capacity(primitive.tangents.as_ref().map_or(0, |_| count));
    for output in 0..count {
        let (vertex, palette) = match output.checked_sub(own) {
            None => (output, palette),
            Some(copy) => {
                let (vertex, cut) = copies[copy];
                (vertex as usize, pieces[cut].as_slice())
            }
        };
        let matrix = blended(palette, primitive, vertex);
        positions.push(
            matrix
                .transform_point3(crate::convert::vec3(morphed(
                    primitive,
                    vertex,
                    morph_weights,
                )))
                .to_array(),
        );
        let normal = matrix
            .transform_vector3(crate::convert::vec3(primitive.normals[vertex]))
            .normalize_or(Vec3::Y);
        normals.push(normal.to_array());
        if let Some([x, y, z, w]) = primitive.tangents.as_ref().map(|tangents| tangents[vertex]) {
            let [x, y, z] = matrix
                .transform_vector3(Vec3::new(x, y, z))
                .normalize_or(Vec3::X)
                .to_array();
            tangents.push([x, y, z, w]);
        }
    }
    let source = |output: usize| match output.checked_sub(own) {
        None => output,
        Some(copy) => copies[copy].0 as usize,
    };
    let vertices = interleave(primitive, colors, &positions, &normals, &source);
    let extra = extra_stream(
        model,
        primitive,
        count,
        &source,
        (!tangents.is_empty()).then_some(tangents.as_slice()),
    );
    (vertices, extra)
}

/// A vertex at rest, moved by its morph targets' `weights`.
fn morphed(primitive: &glb::GlbPrimitive, vertex: usize, weights: &[f32]) -> [f32; 3] {
    let position = primitive.positions[vertex];
    match &primitive.morphs {
        Some(morphs) if !weights.is_empty() => morphs.moved(vertex, position, weights),
        _ => position,
    }
}

/// The rest data a skinned primitive of `asset`, by (node, primitive), is
/// posed from on the GPU.
fn gpu_source(
    asset: &AnimatedAssetRow,
    key: (u32, u32),
) -> Option<&std::sync::Arc<crate::skin::SkinSource>> {
    let mesh = asset.model.nodes.get(key.0 as usize)?.mesh?;
    asset.skin_sources.get(&(mesh as u32, key.1))
}

/// A buffer of its own for `size` bytes of a mesh skinned on the CPU: its
/// next pose's while the last one's is kept for motion. None without room.
fn own_vertex_buffer(gpu: &crate::Gpu, size: u64) -> Option<crate::arena::BufferRange> {
    crate::gpu::allocating(&gpu.device, || {
        gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu skinned vertices"),
            size,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | crate::ray_scene::mesh_input(&gpu.device),
            mapped_at_creation: false,
        })
    })
    .ok()
    .map(crate::arena::BufferRange::own)
}

/// Where a node's mesh is drawn, in the instance's space: a skin has placed
/// its vertices there already, any other is in its node's place.
fn placed_mesh(instance: &AnimatedInstance, asset: &AnimatedAssetRow, node: usize) -> Mat4 {
    match asset.model.nodes[node].skin {
        Some(_) => Mat4::IDENTITY,
        None => placed_node(instance, asset, node),
    }
}

/// A node as drawn: placed by the severed piece that owns it, if any.
fn placed_node(instance: &AnimatedInstance, asset: &AnimatedAssetRow, node: usize) -> Mat4 {
    let piece = instance
        .owners
        .get(node)
        .copied()
        .flatten()
        .zip(instance.pose.as_ref())
        .and_then(|(cut, pose)| pose.pieces.get(cut)?.nodes.get(node));
    match piece {
        Some(placed) => Mat4::from_cols_array(placed),
        None => node_matrix(instance, asset, node),
    }
}

/// The second vertex stream a primitive draws with, when its material reads
/// tangents (a normal map) or `TEXCOORD_1`: tangent (xyz, handedness) and
/// uv1 per vertex. Without TANGENT a normal-mapped primitive has MikkTSpace
/// tangents (`glb::decode`); a vertex without one gets +X.
fn extra_stream(
    model: &GlbModel,
    primitive: &glb::GlbPrimitive,
    count: usize,
    source: &dyn Fn(usize) -> usize,
    tangents: Option<&[[f32; 4]]>,
) -> Option<Vec<f32>> {
    let material = model.materials.get(primitive.material?)?;
    let sets = [
        material.base_color_texture.map(|slot| slot.tex_coord),
        material.emissive_texture.map(|slot| slot.tex_coord),
        material.normal_texture.map(|(slot, _)| slot.tex_coord),
        material.occlusion_texture.map(|(slot, _)| slot.tex_coord),
    ];
    let second_set = sets.contains(&Some(1)) && primitive.uvs1.is_some();
    if material.normal_texture.is_none() && !second_set {
        return None;
    }
    let mut extra = Vec::with_capacity(count * EXTRA_VERTEX_FLOATS);
    for output in 0..count {
        let tangent = tangents
            .and_then(|tangents| tangents.get(output))
            .copied()
            .unwrap_or([1.0, 0.0, 0.0, 1.0]);
        extra.extend_from_slice(&tangent);
        let uv = primitive
            .uvs1
            .as_ref()
            .and_then(|uvs| uvs.get(source(output)))
            .copied()
            .unwrap_or([0.0, 0.0]);
        extra.extend_from_slice(&uv);
    }
    Some(extra)
}

/// What an animated instance's part draws with: the material of a `names`
/// id, or one of the renderer's own.
pub(crate) enum AnimatedMaterial {
    Named(u32),
    Unlit,
    LitFallback,
}

/// An animated instance's part (`animated_parts`).
pub(crate) type AnimatedPart = (
    crate::tables::MeshRef,
    u32,
    AnimatedMaterial,
    Option<u16>,
    Option<([f32; 3], bool)>,
    Option<[f32; 3]>,
);

/// Set in a rigid core's primitive index (`AnimatedAssetRow::rigid`,
/// `MeshRef::AnimatedRigid`): its lit colours' upload.
const LIT_CORE: u32 = 1 << 31;

/// How an instance's sets cast through the splat casters' pass, if they do:
/// a core casts through the opaque meshes' shadow pass.
fn gaussian_caster(
    instance: &crate::splats::SplatInstance,
) -> Option<render_model::SplatShadowCaster> {
    instance
        .caster
        .filter(|caster| *caster != render_model::SplatShadowCaster::Core)
}

/// An asset's base meshes (`glb::GlbPrimitive::base`), or with `cores` its
/// splat cores, as an instance with `descriptor`, placed at `world`, draws
/// or casts them in its layer: skinned, or rigid in their node's place, as
/// its parts would be. A core casts as itself, without a material.
fn layer_meshes(
    instance: &AnimatedInstance,
    asset: &AnimatedAssetRow,
    descriptor: &render_model::AnimatedMeshInstanceDescriptor,
    multiplier: [f32; 3],
    world: Mat4,
    cores: bool,
) -> Vec<crate::splats::BaseMesh> {
    let overrides = material_overrides(descriptor);
    let mut meshes = Vec::new();
    for &node_index in &asset.model.order {
        let node = &asset.model.nodes[node_index];
        let Some(mesh) = node.mesh else { continue };
        for (primitive_index, primitive) in asset.model.meshes[mesh].iter().enumerate() {
            if if cores {
                primitive.core.is_none()
            } else {
                !primitive.base
            } {
                continue;
            }
            let skinned = primitive.deforms(node);
            meshes.push(crate::splats::BaseMesh {
                skinned,
                key: if skinned {
                    (node_index as u32, primitive_index as u32)
                } else {
                    (mesh as u32, primitive_index as u32)
                },
                material: primitive
                    .material
                    .filter(|_| !cores)
                    .map(|glb_material| material_of(asset, &overrides, glb_material)),
                multiplier,
                model: world * placed_mesh(instance, asset, node_index),
            });
        }
    }
    meshes
}

/// An instance's material for each of its asset's slots it overrides.
fn material_overrides(
    descriptor: &render_model::AnimatedMeshInstanceDescriptor,
) -> BTreeMap<u16, String> {
    descriptor
        .material_overrides
        .iter()
        .map(|slot| (slot.slot, slot.material.clone()))
        .collect()
}

/// The asset's material slot a GLB material fills, if any.
fn material_slot(asset: &AnimatedAssetRow, glb_material: usize) -> Option<u16> {
    asset
        .slots
        .iter()
        .find(|(_, source)| **source == glb_material)
        .map(|(slot, _)| *slot)
}

/// The material a GLB material draws as: the instance's override for its
/// slot, or the asset's own.
fn material_of(
    asset: &AnimatedAssetRow,
    overrides: &BTreeMap<u16, String>,
    glb_material: usize,
) -> String {
    material_slot(asset, glb_material)
        .and_then(|slot| overrides.get(&slot))
        .cloned()
        .unwrap_or_else(|| asset.materials[glb_material].clone())
}

/// A layered figure's base meshes or cores (`meshes`, of the instance
/// `handle`) as its layer and shadow layers draw them (`splats::BaseDraw`):
/// each skinned in its instance, with its
/// material's colour, texture tint, colour texture, roughness, metalness
/// and occlusion map, the figure's colour multiplier on its colour. A base
/// mesh not yet skinned, or whose material waits for what it draws with,
/// draws nothing; one whose material is not defined draws white, rough and
/// dull, as a part does.
pub(crate) fn base_draws<'a>(
    tables: &'a crate::tables::Tables,
    handle: RenderHandle,
    meshes: &[crate::splats::BaseMesh],
) -> Vec<crate::splats::BaseDraw<'a>> {
    let Some(animated) = tables.animated.get(&handle) else {
        return Vec::new();
    };
    let texture = |name: &str| {
        tables
            .textures
            .get(name)
            .map(|texture| texture.material_binding())
    };
    meshes
        .iter()
        .filter_map(|base| {
            let mesh = if base.skinned {
                animated.skinned.get(&base.key)?
            } else {
                tables
                    .animated_assets
                    .get(animated.slot)?
                    .rigid
                    .get(&base.key)?
            };
            let material = (base.material.as_deref()).and_then(|id| tables.names.get(id));
            let row = material.and_then(|id| tables.materials.get(id));
            if row.is_none()
                && material.is_some_and(|id| tables.materials.waiting().contains_key(&id))
            {
                return None;
            }
            let row = row.map(|row| &row.descriptor);
            let colour = row.map_or([1.0; 4], |material| {
                std::array::from_fn(|i| material.color[i] * material.texture_tint[i])
            });
            Some(crate::splats::BaseDraw {
                mesh,
                model: base.model,
                color: std::array::from_fn(|i| colour[i] * base.multiplier[i]),
                texture: row
                    .and_then(|material| material.texture.as_deref())
                    .and_then(texture),
                roughness: row.map_or(1.0, |material| material.roughness.clamp(0.0, 1.0)),
                metalness: row.map_or(0.0, |material| material.metalness.clamp(0.0, 1.0)),
                occlusion: row
                    .and_then(|material| material.occlusion_map.as_ref())
                    .and_then(|map| {
                        Some((
                            texture(&map.texture)?,
                            map.strength,
                            map.roughness_metalness,
                        ))
                    }),
            })
        })
        .collect()
}

/// Whether a figure draws its base meshes in its layer, and no core: on a
/// pixel grid or see-through.
fn layered(appearance: &render_model::SplatAppearance) -> bool {
    appearance.pixel_grid > 0 || appearance.see_through()
}

/// How an instance draws its splat core: lit (`true`) when its appearance
/// is lit, unlit (`false`) otherwise, and not at all (`None`) on a pixel
/// grid, whose blocks test every pixel against the world's depth and would
/// be cut by it, or see-through, where the opaque core would show.
fn core_look(tables: &crate::tables::Tables, handle: RenderHandle) -> Option<bool> {
    let appearance = match tables.nodes.get(&handle).map(|node| &node.kind) {
        Some(NodeKind::AnimatedMesh(descriptor)) => Some(&descriptor.splat),
        _ => None,
    };
    if appearance.is_some_and(layered) {
        return None;
    }
    Some(
        appearance
            .is_some_and(|appearance| appearance.lighting == render_model::SplatLighting::Lit),
    )
}

fn interleave(
    primitive: &glb::GlbPrimitive,
    colors: Option<&[[f32; 4]]>,
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    source: &dyn Fn(usize) -> usize,
) -> Vec<f32> {
    let mut vertices = Vec::with_capacity(positions.len() * VERTEX_FLOATS);
    for (output, position) in positions.iter().enumerate() {
        let vertex = source(output);
        vertices.extend_from_slice(position);
        vertices.extend_from_slice(&normals[output]);
        match primitive.uvs.as_ref().and_then(|uvs| uvs.get(vertex)) {
            Some(uv) => vertices.extend_from_slice(uv),
            None => vertices.extend_from_slice(&[0.0, 0.0]),
        }
        match colors.and_then(|colors| colors.get(vertex)) {
            Some(color) => vertices.extend_from_slice(color),
            None => vertices.extend_from_slice(&[1.0; 4]),
        }
    }
    vertices
}

fn vertex_positions(vertices: &[f32]) -> Vec<Vec3> {
    vertices
        .as_chunks::<VERTEX_FLOATS>()
        .0
        .iter()
        .map(|vertex| Vec3::new(vertex[0], vertex[1], vertex[2]))
        .collect()
}

fn vertex_bounds(vertices: &[f32]) -> Aabb {
    let mut bounds = Aabb::EMPTY;
    for vertex in vertices.as_chunks::<VERTEX_FLOATS>().0 {
        bounds.include(Vec3::new(vertex[0], vertex[1], vertex[2]));
    }
    bounds
}

/// The skin joints retained children attach to, by name
/// ([`animation_pose::joint_nodes`]).
pub fn joint_nodes(model: &GlbModel) -> HashMap<String, usize> {
    animation_pose::joint_nodes(model)
}

/// How a view draws `set` of `asset`, which GLB node `glb_node` draws, for
/// `instance` at `world`: a skinned set moves by its skin's joints in the
/// instance's pose, a rigid one by its node.
#[allow(
    clippy::too_many_arguments,
    reason = "one splat set's draw description"
)]
fn splat_draw(
    instance: &AnimatedInstance,
    asset: &AnimatedAssetRow,
    glb_node: usize,
    set: usize,
    world: Mat4,
    multiplier: [f32; 3],
    fade_weight: f32,
    surface_bias: f32,
    material: bool,
    groups: crate::splats::GroupTints,
    color_set: u32,
) -> crate::splats::SplatDraw {
    let splat_set = &asset.splat_sets[set];
    let skin = asset.model.nodes[glb_node]
        .skin
        .filter(|_| splat_set.joint_bounds.is_some())
        .and_then(|skin| asset.model.skins.get(skin));
    let (model, palette) = match skin {
        // The pose's palette, made once per pose (`cache_splat_palettes`).
        Some(skin) => (
            world,
            instance
                .splat_palettes
                .iter()
                .find(|(node, cached, _)| *node == glb_node && *cached == set)
                .map_or_else(
                    || splat_palette(instance, asset, skin).into(),
                    |(.., palette)| palette.clone(),
                ),
        ),
        // Unskinned, or a skin the set cannot index: in its node's place.
        None => (
            world
                * if splat_set.joint_bounds.is_some() {
                    Mat4::IDENTITY
                } else {
                    placed_node(instance, asset, glb_node)
                },
            std::sync::Arc::from([]),
        ),
    };
    crate::splats::SplatDraw {
        set: crate::splats::SetRef {
            slot: instance.slot,
            set,
        },
        model,
        palette,
        multiplier,
        fade_weight,
        surface_bias,
        material,
        groups,
        color_set,
    }
}

/// A skinned splat set's palette in `instance`'s pose: each joint's rows
/// 0 to 2, without the joint's scale, which never inflates the Gaussians.
fn splat_palette(
    instance: &AnimatedInstance,
    asset: &AnimatedAssetRow,
    skin: &glb::GlbSkin,
) -> Vec<[f32; 12]> {
    skin.joints
        .iter()
        .zip(&skin.inverse_binds)
        .map(|(joint, inverse)| {
            let matrix = node_matrix(instance, asset, *joint);
            let unscaled = Mat4::from_cols(
                matrix.x_axis.truncate().normalize_or_zero().extend(0.0),
                matrix.y_axis.truncate().normalize_or_zero().extend(0.0),
                matrix.z_axis.truncate().normalize_or_zero().extend(0.0),
                matrix.w_axis,
            ) * *inverse;
            let row = |r: usize| unscaled.row(r).to_array();
            let [a, b, c] = [row(0), row(1), row(2)];
            [
                a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3], c[0], c[1], c[2], c[3],
            ]
        })
        .collect()
}

/// `set`'s world bounds as `draw` places it: each joint's Gaussians moved by
/// that joint, or the whole set by its model.
fn posed_splat_bounds(set: &crate::splats::SplatSet, draw: &crate::splats::SplatDraw) -> Aabb {
    match &set.joint_bounds {
        Some(joints) if !draw.palette.is_empty() => {
            posed_joint_bounds(joints, &draw.palette).transformed(&draw.model)
        }
        _ => set.bounds.transformed(&draw.model),
    }
}

/// A skinned set's Gaussians in the instance's space under `palette`.
fn posed_joint_bounds(joints: &[crate::splats::JointReach], palette: &[[f32; 12]]) -> Aabb {
    let mut bounds = Aabb::EMPTY;
    for (joint, reach) in joints.iter().enumerate() {
        let Some(rows) = palette.get(joint) else {
            continue;
        };
        if reach.centres.is_empty() {
            continue;
        }
        // The palette moves the centres; the Gaussians keep their reach in
        // the instance's space. The blend the shader turns them by has unit
        // columns, which stretch no direction by more than √3. Cards are
        // carried by the blend itself, whose columns are at most the
        // palette's longest.
        let matrix = Mat4::from_cols_array(&rows_to_columns(rows));
        let mut posed = reach.centres.transformed(&matrix);
        let longest = [matrix.x_axis, matrix.y_axis, matrix.z_axis]
            .iter()
            .map(|column| column.truncate().length())
            .fold(1.0f32, f32::max);
        let reach = Vec3::splat(reach.reach * 3f32.sqrt() * longest);
        posed.include(posed.min - reach);
        posed.include(posed.max + reach);
        bounds = bounds.union(&posed);
    }
    bounds
}

/// A palette entry's three rows as a column-major matrix.
fn rows_to_columns(rows: &[f32; 12]) -> [f32; 16] {
    [
        rows[0], rows[4], rows[8], 0.0, rows[1], rows[5], rows[9], 0.0, rows[2], rows[6], rows[10],
        0.0, rows[3], rows[7], rows[11], 1.0,
    ]
}

/// A splat set by its asset's slot and index.
pub(crate) fn splat_set(
    tables: &crate::tables::Tables,
    set: crate::splats::SetRef,
) -> Option<&crate::splats::SplatSet> {
    tables
        .animated_assets
        .get(set.slot)?
        .splat_sets
        .get(set.set)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::splats::JointReach;

    /// A joint whose palette scales by a half (a rest scale of 2 under an
    /// inverse bind of a half, the posed joint's scale removed) moves its
    /// Gaussians' centres by that half, but the shader draws them at their
    /// own size: the posed bounds keep their whole reach.
    #[test]
    fn posed_splat_bounds_keep_the_reach_a_scaled_palette_does_not_shrink() {
        let joints = [JointReach {
            centres: Aabb {
                min: Vec3::new(-0.2, 0.0, 0.0),
                max: Vec3::new(0.2, 0.0, 0.0),
            },
            reach: 0.3,
        }];
        #[rustfmt::skip]
        let half = [[
            0.5, 0.0, 0.0, 1.0,
            0.0, 0.5, 0.0, 0.0,
            0.0, 0.0, 0.5, 0.0,
        ]];
        let bounds = posed_joint_bounds(&joints, &half);
        // Centres at 1 ± 0.1, each reaching 0.3 either way.
        assert!(bounds.min.x <= 0.6 && bounds.max.x >= 1.4, "{bounds:?}");
        assert!(bounds.min.y <= -0.3 && bounds.max.y >= 0.3, "{bounds:?}");
        assert!(bounds.min.z <= -0.3 && bounds.max.z >= 0.3, "{bounds:?}");
    }
}
