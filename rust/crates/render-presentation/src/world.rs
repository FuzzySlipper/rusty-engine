//! Canonical, host-neutral retained graphics intent. Projectors produce typed
//! changes into this owner; transports and renderer attachments read snapshots.
//! No browser objects, product callbacks, or incremental history are retained.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crate::PresentationFrameDiff;
use render_model::*;

#[path = "scene_readout.rs"]
mod scene_readout;
pub use scene_readout::*;

pub const PRESENTATION_WORLD_STREAM: &str = "presentation-world";

#[derive(Debug, Clone, PartialEq)]
enum NodeKind {
    Primitive(RenderNode),
    StaticMesh(StaticMeshInstanceDescriptor),
    AnimatedMesh(AnimatedMeshInstanceDescriptor),
    VoxelObject(VoxelObjectInstanceDescriptor),
    Sprite(SpriteInstanceDescriptor),
    /// Many sprites drawn as one node; its sprite holds what they share.
    SpriteBatch(SpriteBatchDescriptor),
    Light(LightDescriptor),
    /// A patch of scattered copies: drawn at its parent, never addressed by
    /// transform or metadata.
    Scatter(ScatterPatchDescriptor),
    PartsRig(PartsRigInstanceDescriptor),
}

impl NodeKind {
    fn transform(&self) -> Option<&Transform> {
        match self {
            Self::Primitive(node) => Some(&node.transform),
            Self::StaticMesh(instance) => Some(&instance.transform),
            Self::AnimatedMesh(instance) => Some(&instance.transform),
            Self::VoxelObject(instance) => Some(&instance.transform),
            Self::Sprite(instance) => Some(&instance.transform),
            Self::SpriteBatch(batch) => Some(&batch.sprite.transform),
            Self::PartsRig(rig) => Some(&rig.transform),
            Self::Light(_) | Self::Scatter(_) => None,
        }
    }

    fn source_entity(&self) -> Option<u64> {
        self.metadata().and_then(|metadata| metadata.source_entity)
    }

    fn metadata(&self) -> Option<&RenderMetadata> {
        match self {
            Self::Primitive(node) => Some(&node.metadata),
            Self::StaticMesh(instance) => Some(&instance.metadata),
            Self::AnimatedMesh(instance) => Some(&instance.metadata),
            Self::VoxelObject(instance) => Some(&instance.metadata),
            Self::Sprite(instance) => Some(&instance.metadata),
            Self::SpriteBatch(batch) => Some(&batch.sprite.metadata),
            Self::PartsRig(rig) => Some(&rig.metadata),
            Self::Light(_) | Self::Scatter(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct PresentationNode {
    parent_joint: Option<String>,
    /// The focus the node's children morph about (`SetMorphFocus`).
    morph_focus: Option<[f64; 2]>,
    parent: Option<RenderHandle>,
    kind: NodeKind,
    mesh_payload: Option<MeshPayloadDescriptor>,
    material_override: Option<Material>,
    material_parameters: BTreeMap<u16, MaterialInstanceParameters>,
    playback: render_model::PlaybackState,
    pose: render_model::AnimatedMeshPose,
    /// The pose the Engine last evaluated for an animated node.
    evaluated: Option<render_model::EvaluatedPose>,
    /// The pose the Engine last evaluated for each view of a parts rig.
    rig_poses: Vec<Option<PartsRigPose>>,
    /// The world revision that last created or changed the node.
    changed: u64,
}

/// A retained node's place in the hierarchy ([`PresentationWorld::node_link`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeLink<'a> {
    pub parent: Option<RenderHandle>,
    pub parent_joint: Option<&'a str>,
    /// `None` for a node drawn at its parent (a light, a scatter patch).
    pub transform: Option<&'a Transform>,
    /// An animated mesh instance.
    pub animated: bool,
}

/// A complete graphics baseline and the exact continuation point it represents.
/// Runtime binding and attachment epochs are owned by the enclosing session.
#[derive(Debug, Clone, PartialEq)]
pub struct PresentationSnapshot {
    pub revision: u64,
    pub frame: RenderFrameDiff,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PresentationWorld {
    revision: u64,
    elapsed_seconds: f64,
    retained: SharedGraphics,
}

/// Shared graphics collections; cloned only when a call first mutates them.
#[derive(Debug, Clone, Default, PartialEq)]
struct RetainedGraphics {
    ghost_captures: BTreeMap<crate::GhostPlateHandle, Arc<RenderFrameDiff>>,
    ghost_sources: BTreeMap<crate::GhostPlateHandle, RenderHandle>,
    nodes: BTreeMap<RenderHandle, Arc<PresentationNode>>,
    /// Nodes by `RenderMetadata::source_entity`, kept with `nodes`, so an
    /// entity's node is found without scanning every node.
    entity_nodes: BTreeMap<u64, BTreeSet<RenderHandle>>,
    /// Each parent's children, kept with `nodes`, so destroying a node
    /// visits its subtree, not every node.
    children: BTreeMap<RenderHandle, BTreeSet<RenderHandle>>,
    /// The light nodes, kept with `nodes`, so a capture takes the scene's
    /// lights without visiting every node.
    lights: BTreeSet<RenderHandle>,
    /// How many retained nodes, resources, the sky and ghost captures name
    /// each resource, by `Resource` kind, so a release of a resource still
    /// named is refused without a scan.
    users: [BTreeMap<String, u32>; Resource::KINDS],
    textures: BTreeMap<String, Arc<TextureDescriptor>>,
    shaders: BTreeMap<String, Arc<ShaderDescriptor>>,
    materials: BTreeMap<String, Arc<RenderMaterialDescriptor>>,
    atlases: BTreeMap<String, Arc<SpriteAtlasDescriptor>>,
    static_meshes: BTreeMap<String, Arc<StaticMeshAsset>>,
    animated_meshes: BTreeMap<String, Arc<AnimatedMeshAsset>>,
    voxel_objects: BTreeMap<String, Arc<VoxelObjectRenderAsset>>,
    parts_rigs: BTreeMap<String, Arc<PartsRigAsset>>,
    sky: Option<SkyBackgroundDescriptor>,
    background_color: Option<[f32; 4]>,
    fog: Option<FogDescriptor>,
    tone_mapping: ToneMappingDescriptor,
    bloom: Option<BloomDescriptor>,
    auto_exposure: Option<AutoExposureDescriptor>,
    color_grading: Option<ColorGradingDescriptor>,
    atmosphere: Option<AtmosphereDescriptor>,
    sun_shafts: Option<SunShaftsDescriptor>,
    moons: [Option<MoonDescriptor>; render_model::MOON_SLOTS],
    stars: Option<StarsDescriptor>,
    wind: Option<WindDescriptor>,
    clouds: Option<CloudsDescriptor>,
    wetness: Option<WetnessDescriptor>,
    snow: Option<render_model::SnowDescriptor>,
    /// The backdrop's links: every view's (None) and each camera's own.
    backdrops: BTreeMap<Option<String>, render_model::BackdropDescriptor>,
    volumetric_fog: Option<VolumetricFogDescriptor>,
    cloud_regions: BTreeMap<u32, CloudRegionDescriptor>,
    fog_volumes: BTreeMap<u32, FogVolumeDescriptor>,
    fog_regions: BTreeMap<u32, render_model::FogRegionDescriptor>,
    fog_stirrers: BTreeMap<u32, render_model::FogStirrerDescriptor>,
    decals: BTreeMap<u64, render_model::DecalDescriptor>,
    decal_atlas: Option<render_model::DecalAtlasDescriptor>,
    precipitation: Option<PrecipitationDescriptor>,
    image_effect: Option<ImageEffectDescriptor>,
    indirect_light: Option<IndirectLightDescriptor>,
    sky_light: Option<SkyLightDescriptor>,
    /// The renderer settings the product selected at runtime; `None` while
    /// its manifest's initial values stand.
    renderer_settings: Option<RendererSettingsDescriptor>,
    /// The named overlay sets (`SetOverlaySet`), none of them empty.
    overlays: BTreeMap<String, Arc<OverlaySetDescriptor>>,
    controllers: BTreeMap<crate::AnimationProjectionHandle, crate::AnimationProjectionDescriptor>,
}

impl RetainedGraphics {
    fn index_entity(&mut self, handle: RenderHandle, entity: Option<u64>) {
        if let Some(entity) = entity {
            self.entity_nodes.entry(entity).or_default().insert(handle);
        }
    }

    fn unindex_entity(&mut self, handle: RenderHandle, entity: Option<u64>) {
        let Some(entity) = entity else {
            return;
        };
        if let Some(handles) = self.entity_nodes.get_mut(&entity) {
            handles.remove(&handle);
            if handles.is_empty() {
                self.entity_nodes.remove(&entity);
            }
        }
    }

    /// Count one more (`add`) or one fewer use of each resource `uses`
    /// names.
    fn count(&mut self, add: bool, uses: impl FnOnce(&mut dyn FnMut(Resource, &str))) {
        let users = &mut self.users;
        uses(&mut |kind, id| {
            let users = &mut users[kind as usize];
            if add {
                match users.get_mut(id) {
                    Some(count) => *count += 1,
                    None => {
                        users.insert(id.to_owned(), 1);
                    }
                }
            } else if let Some(count) = users.get_mut(id) {
                *count -= 1;
                if *count == 0 {
                    users.remove(id);
                }
            }
        });
    }

    /// Refuse to release a resource something retained still names.
    fn release_unused(&self, kind: Resource, id: &str) -> Result<(), PresentationWorldError> {
        if self.users[kind as usize].contains_key(id) {
            return Err(PresentationWorldError::ReferencedResource(id.to_owned()));
        }
        Ok(())
    }

    /// Remove `handle` and its subtree, following the children index.
    fn remove_subtree(&mut self, handle: RenderHandle) {
        let Some(root) = self.nodes.get(&handle) else {
            return;
        };
        if let Some(parent) = root.parent {
            if let Some(siblings) = self.children.get_mut(&parent) {
                siblings.remove(&handle);
                if siblings.is_empty() {
                    self.children.remove(&parent);
                }
            }
        }
        let mut pending = vec![handle];
        while let Some(handle) = pending.pop() {
            let Some(node) = self.nodes.remove(&handle) else {
                continue;
            };
            self.unindex_entity(handle, node.kind.source_entity());
            self.lights.remove(&handle);
            self.count(false, |use_| node_uses(&node.kind, use_));
            pending.extend(self.children.remove(&handle).into_iter().flatten());
        }
    }
}

/// A kind of retained resource that others name by id.
#[derive(Debug, Clone, Copy)]
enum Resource {
    Texture,
    Shader,
    Material,
    Atlas,
    StaticMesh,
    AnimatedMesh,
    VoxelObject,
    PartsRig,
}

impl Resource {
    const KINDS: usize = 8;
}

/// The resources a node names.
fn node_uses(kind: &NodeKind, use_: &mut dyn FnMut(Resource, &str)) {
    let (asset, overrides) = match kind {
        NodeKind::StaticMesh(instance) => (
            (Resource::StaticMesh, &instance.asset),
            &instance.material_overrides,
        ),
        NodeKind::AnimatedMesh(instance) => (
            (Resource::AnimatedMesh, &instance.asset),
            &instance.material_overrides,
        ),
        NodeKind::VoxelObject(instance) => (
            (Resource::VoxelObject, &instance.asset),
            &instance.material_overrides,
        ),
        NodeKind::Scatter(patch) => (
            (Resource::StaticMesh, &patch.asset),
            &patch.material_overrides,
        ),
        NodeKind::Sprite(SpriteInstanceDescriptor {
            asset, material, ..
        })
        | NodeKind::SpriteBatch(SpriteBatchDescriptor {
            sprite: SpriteInstanceDescriptor {
                asset, material, ..
            },
            ..
        }) => {
            use_(Resource::Atlas, asset);
            for texture in [
                &material.normal_texture,
                &material.depth_texture,
                &material.tint_mask,
                &material.emission_map,
            ]
            .into_iter()
            .flatten()
            {
                use_(Resource::Texture, texture);
            }
            return;
        }
        NodeKind::PartsRig(rig) => {
            for view in &rig.views {
                use_(Resource::PartsRig, &view.asset);
            }
            return;
        }
        NodeKind::Primitive(_) | NodeKind::Light(_) => return,
    };
    use_(asset.0, asset.1);
    slot_uses(overrides, use_);
}

/// The textures and shader a material names.
fn material_uses(material: &RenderMaterialDescriptor, use_: &mut dyn FnMut(Resource, &str)) {
    for texture in material.textures() {
        use_(Resource::Texture, texture);
    }
    if let Some(surface) = &material.voxel_surface {
        match &surface.mapping {
            VoxelSurfaceMappingDescriptor::Repeat { texture, .. }
            | VoxelSurfaceMappingDescriptor::Atlas { texture, .. } => {
                use_(Resource::Texture, texture);
            }
        }
    }
    if let Some(shader) = &material.shader {
        use_(Resource::Shader, &shader.shader);
    }
}

/// The pages a parts rig draws from.
fn rig_uses(rig: &PartsRigAsset, use_: &mut dyn FnMut(Resource, &str)) {
    for page in &rig.pages {
        use_(Resource::Texture, &page.texture);
        if let Some(detail) = &page.detail {
            use_(Resource::Texture, detail);
        }
    }
}

/// The materials a mesh asset's slots name.
fn slot_uses(slots: &[MeshMaterialSlot], use_: &mut dyn FnMut(Resource, &str)) {
    for slot in slots {
        use_(Resource::Material, &slot.material);
    }
}

fn sky_uses(sky: &Option<SkyBackgroundDescriptor>, use_: &mut dyn FnMut(Resource, &str)) {
    if let Some(sky) = sky {
        use_(Resource::Texture, &sky.texture);
        if let Some(blend) = &sky.blend {
            use_(Resource::Texture, &blend.texture);
        }
    }
}

/// The resources a ghost plate's capture still reads bytes of whenever the
/// plate is built again. Its other definitions (materials, atlases) are
/// carried whole in the capture, so their release does not reach it.
fn capture_uses(capture: &RenderFrameDiff, use_: &mut dyn FnMut(Resource, &str)) {
    for op in &capture.ops {
        match op {
            RenderDiff::DefineTexture { texture } => use_(Resource::Texture, &texture.id),
            RenderDiff::DefineAnimatedMesh { asset } => use_(Resource::AnimatedMesh, &asset.asset),
            _ => {}
        }
    }
}

/// A node drawn as nothing but the group that places its children.
fn group_node(node: &PresentationNode) -> PresentationNode {
    macro_rules! group {
        ($value:expr, $layer:expr) => {
            RenderNode {
                geometry: Geometry::Group,
                material: Material::DEFAULT,
                transform: $value.transform,
                visible: $value.visible,
                layer: $layer,
                metadata: $value.metadata.clone(),
                shadow_casting: Default::default(),
            }
        };
    }
    let group = match &node.kind {
        NodeKind::Primitive(value) => group!(value, value.layer),
        NodeKind::StaticMesh(value) => group!(value, RenderLayer::Scene),
        NodeKind::AnimatedMesh(value) => group!(value, RenderLayer::Scene),
        NodeKind::VoxelObject(value) => group!(value, RenderLayer::Scene),
        NodeKind::Sprite(value) => group!(value, value.layer),
        NodeKind::SpriteBatch(batch) => group!(batch.sprite, batch.sprite.layer),
        NodeKind::PartsRig(value) => group!(value, value.layer),
        NodeKind::Scatter(_) => RenderNode::new(Geometry::Group),
        NodeKind::Light(_) => return node.clone(),
    };
    PresentationNode {
        parent_joint: node.parent_joint.clone(),
        morph_focus: node.morph_focus,
        parent: node.parent,
        kind: NodeKind::Primitive(group),
        mesh_payload: None,
        material_override: None,
        material_parameters: BTreeMap::new(),
        playback: node.playback.clone(),
        pose: Default::default(),
        evaluated: None,
        rig_poses: Vec::new(),
        changed: node.changed,
    }
}

/// The definitions `ids` name, shared with the live world.
fn pick<T>(live: &BTreeMap<String, Arc<T>>, ids: &BTreeSet<&str>) -> BTreeMap<String, Arc<T>> {
    ids.iter()
        .filter_map(|id| live.get_key_value(*id))
        .map(|(id, value)| (id.clone(), value.clone()))
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq)]
struct SharedGraphics(Arc<RetainedGraphics>);
impl std::ops::Deref for SharedGraphics {
    type Target = RetainedGraphics;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for SharedGraphics {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PresentationWorldError {
    Frame(RenderFrameError),
    RevisionExhausted,
    InvalidPlayback,
    UnknownNode(RenderHandle),
    WrongNodeKind(RenderHandle),
    /// A pose for a view the parts rig does not have.
    UnknownPartsRigView(RenderHandle),
    InvalidParentJoint {
        handle: RenderHandle,
        joint: String,
    },
    UndefinedStaticMesh(String),
    UndefinedResource(String),
    ReferencedResource(String),
}

impl std::fmt::Display for PresentationWorldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for PresentationWorldError {}

impl PresentationWorld {
    /// The Engine presentation timeline: retained animated playback is
    /// positioned on it, and a renderer poses animated meshes on it.
    pub fn elapsed_seconds(&self) -> f64 {
        self.elapsed_seconds
    }

    pub fn advance_elapsed(&mut self, seconds: f64) {
        if seconds.is_finite() && seconds >= 0.0 {
            self.elapsed_seconds += seconds;
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The retained renderer settings take the window mode the window shows
    /// (render-wgpu `Renderer::adopt_window_mode`), so a request for that mode
    /// is unchanged and a request for another reaches the renderer.
    pub fn adopt_window_mode(&mut self, mode: render_model::WindowMode) {
        if let Some(settings) = &mut self.retained.renderer_settings {
            settings.window_mode = mode;
        }
    }

    /// Where every entity with a retained node is, each as
    /// [`Self::entity_world_position`] answers.
    pub fn entity_world_positions(&self) -> std::collections::HashMap<u64, [f32; 3]> {
        self.retained
            .entity_nodes
            .keys()
            .filter_map(|entity| Some((*entity, self.entity_world_position(*entity)?)))
            .collect()
    }

    /// World-space origin of the retained node published for `entity`
    /// (`RenderMetadata::source_entity`), composed through its parents. A
    /// joint attachment uses its parent node's transform, not the joint's.
    /// Of several nodes published for one entity, the lowest handle answers.
    pub fn entity_world_position(&self, entity: u64) -> Option<[f32; 3]> {
        let node = *self.retained.entity_nodes.get(&entity)?.first()?;
        // The same composition the scene readouts report (`scene_readout.rs`).
        self.scene_world_translation(node)
    }

    /// How a retained node hangs in the scene: its parent, the parent's
    /// joint it follows, and its own transform. A pose evaluator composes
    /// an animated node's placement from these, supplying the joints.
    pub fn node_link(&self, handle: RenderHandle) -> Option<NodeLink<'_>> {
        let node = self.retained.nodes.get(&handle)?;
        Some(NodeLink {
            parent: node.parent,
            parent_joint: node.parent_joint.as_deref(),
            transform: node.kind.transform(),
            animated: matches!(node.kind, NodeKind::AnimatedMesh(_)),
        })
    }

    /// The retained parts rig node `handle`, if it is one.
    pub fn parts_rig(&self, handle: RenderHandle) -> Option<&PartsRigInstanceDescriptor> {
        match &self.retained.nodes.get(&handle)?.kind {
            NodeKind::PartsRig(rig) => Some(rig),
            _ => None,
        }
    }

    /// Apply admitted graphics in order to the caller-owned candidate.
    /// Failure invalidates the candidate; only the call owner commits it.
    /// Upstream projector frontiers are internal to this world.
    pub fn apply(
        &mut self,
        frame: RenderFrameDiff,
    ) -> Result<RenderFrameDiff, PresentationWorldError> {
        if frame.ops.is_empty() {
            return Ok(RenderFrameDiff::new());
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(PresentationWorldError::RevisionExhausted)?;
        let mut operations = Vec::with_capacity(frame.ops.len());
        for op in frame.ops {
            // Named services may select the same immutable texture repeatedly
            // (for example, the active sky). Retain that fact once rather than
            // publishing a stale texture-version update to the realization.
            if matches!(&op, RenderDiff::SetParentJoint { handle, joint } if self.retained.nodes.get(handle).is_some_and(|node| &node.parent_joint == joint))
                || matches!(&op, RenderDiff::SetMorphFocus { handle, focus } if self.retained.nodes.get(handle).is_some_and(|node| &node.morph_focus == focus))
                || matches!(&op, RenderDiff::DefineTexture { texture }
                if self.retained.textures.get(&texture.id).is_some_and(|current| current.as_ref() == texture))
                || matches!(&op, RenderDiff::SetSkyBackground { background } if &self.retained.sky == background && self.retained.background_color.is_none())
                || matches!(&op, RenderDiff::SetBackgroundColor { color } if self.retained.background_color == Some(*color) && self.retained.sky.is_none())
                || matches!(&op, RenderDiff::SetFog { fog } if &self.retained.fog == fog)
                || matches!(&op, RenderDiff::SetToneMapping { tone_mapping } if &self.retained.tone_mapping == tone_mapping)
                || matches!(&op, RenderDiff::SetBloom { bloom } if &self.retained.bloom == bloom)
                || matches!(&op, RenderDiff::SetAutoExposure { auto_exposure } if &self.retained.auto_exposure == auto_exposure)
                || matches!(&op, RenderDiff::SetColorGrading { color_grading } if &self.retained.color_grading == color_grading)
                || matches!(&op, RenderDiff::SetAtmosphere { atmosphere } if &self.retained.atmosphere == atmosphere)
                || matches!(&op, RenderDiff::SetSunShafts { sun_shafts } if &self.retained.sun_shafts == sun_shafts)
                || matches!(&op, RenderDiff::SetMoon { slot, moon } if self.retained.moons.get(*slot as usize) == Some(moon))
                || matches!(&op, RenderDiff::SetStars { stars } if &self.retained.stars == stars)
                || matches!(&op, RenderDiff::SetWind { wind } if &self.retained.wind == wind)
                || matches!(&op, RenderDiff::SetClouds { clouds } if &self.retained.clouds == clouds)
                || matches!(&op, RenderDiff::SetWetness { wetness } if &self.retained.wetness == wetness)
                || matches!(&op, RenderDiff::SetSnow { snow } if &self.retained.snow == snow)
                || matches!(&op, RenderDiff::SetBackdrop { camera, backdrop } if self.retained.backdrops.get(camera) == backdrop.as_ref())
                || matches!(&op, RenderDiff::SetCloudRegion { id, region } if self.retained.cloud_regions.get(id) == Some(region))
                || matches!(&op, RenderDiff::RemoveCloudRegion { id } if !self.retained.cloud_regions.contains_key(id))
                || matches!(&op, RenderDiff::SetVolumetricFog { fog } if self.retained.volumetric_fog.as_ref() == Some(fog))
                || matches!(&op, RenderDiff::SetFogVolume { id, volume } if self.retained.fog_volumes.get(id) == Some(volume))
                || matches!(&op, RenderDiff::RemoveFogVolume { id } if !self.retained.fog_volumes.contains_key(id))
                || matches!(&op, RenderDiff::SetFogRegion { id, region } if self.retained.fog_regions.get(id) == Some(region))
                || matches!(&op, RenderDiff::RemoveFogRegion { id } if !self.retained.fog_regions.contains_key(id))
                || matches!(&op, RenderDiff::SetFogStirrer { id, stirrer } if self.retained.fog_stirrers.get(id) == Some(stirrer))
                || matches!(&op, RenderDiff::RemoveFogStirrer { id } if !self.retained.fog_stirrers.contains_key(id))
                || matches!(&op, RenderDiff::SetDecal { id, decal } if self.retained.decals.get(id) == Some(decal))
                || matches!(&op, RenderDiff::RemoveDecal { id } if !self.retained.decals.contains_key(id))
                || matches!(&op, RenderDiff::SetDecalAtlas { atlas } if &self.retained.decal_atlas == atlas)
                || matches!(&op, RenderDiff::SetPrecipitation { precipitation } if &self.retained.precipitation == precipitation)
                || matches!(&op, RenderDiff::SetImageEffect { effect } if &self.retained.image_effect == effect)
                || matches!(&op, RenderDiff::SetIndirectLight { indirect_light } if &self.retained.indirect_light == indirect_light)
                || matches!(&op, RenderDiff::SetSkyLight { sky_light } if &self.retained.sky_light == sky_light)
                || matches!(&op, RenderDiff::SetRendererSettings { settings } if self.retained.renderer_settings.as_ref() == Some(settings))
                || matches!(&op, RenderDiff::SetOverlaySet { name, set } if self.retained.overlays.get(name).map_or(set.is_empty(), |current| current.as_ref() == set))
            {
                continue;
            }
            self.apply_operation(&op)?;
            operations.push(op);
        }
        if operations.is_empty() {
            return Ok(RenderFrameDiff::new());
        }
        // Every operation carries values admitted where they entered the
        // Engine, copied without modification. Only the publication metadata
        // is new.
        let operation_count = u32::try_from(operations.len()).map_err(|_| {
            PresentationWorldError::Frame(RenderFrameError::PublicationOperationCount {
                expected: u32::MAX,
                actual: operations.len(),
            })
        })?;
        let delta = RenderFrameDiff {
            publication: Some(RenderFramePublication {
                stream: PRESENTATION_WORLD_STREAM.to_owned(),
                base_revision: self.revision,
                revision,
                operation_count,
            }),
            ops: operations,
        };
        self.revision = revision;
        Ok(delta)
    }

    /// Complete a baseline that named mechanisms built from their current
    /// retained state (never historical signals) with the scene each retained
    /// ghost plate captured, and with the time each animation controller's
    /// state took effect, so a renderer built from it advances each state
    /// from where the renderer it replaces does. Baselines are assembled only
    /// when a fresh attachment needs them, not at every settlement.
    pub fn with_retained_captures(
        &self,
        mut frames: Vec<PresentationFrameDiff>,
    ) -> Vec<PresentationFrameDiff> {
        for frame in &mut frames {
            for op in &mut frame.ops {
                if let crate::PresentationOp::GhostPlate {
                    op: crate::GhostPlateProjectionOp::Create { handle, descriptor },
                    ..
                } = op
                {
                    descriptor.captured_scene = self.retained.ghost_captures.get(handle).cloned();
                }
                if let crate::PresentationOp::Animation {
                    op: crate::AnimationProjectionOp::Create { handle, descriptor },
                    ..
                } = op
                {
                    if let Some(retained) = self.retained.controllers.get(handle) {
                        descriptor.received_seconds = retained.received_seconds;
                    }
                }
            }
        }
        frames
    }

    pub fn apply_presentation(
        &mut self,
        frame: PresentationFrameDiff,
    ) -> Result<PresentationFrameDiff, PresentationWorldError> {
        if frame.ops.is_empty() {
            return Ok(frame);
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(PresentationWorldError::RevisionExhausted)?;
        let mut output = frame;
        for operation in &mut output.ops {
            if let crate::PresentationOp::Animation { op, .. } = operation {
                match op {
                    crate::AnimationProjectionOp::Create { handle, descriptor } => {
                        let mut retained = descriptor.clone();
                        retained.received_seconds = Some(self.elapsed_seconds);
                        self.retained.controllers.insert(*handle, retained);
                    }
                    crate::AnimationProjectionOp::Update { handle, controller } => {
                        if let Some(descriptor) = self.retained.controllers.get_mut(handle) {
                            descriptor.controller = controller.clone();
                            descriptor.received_seconds = Some(self.elapsed_seconds);
                        }
                    }
                    crate::AnimationProjectionOp::Destroy { handle } => {
                        self.retained.controllers.remove(handle);
                    }
                }
            }
            if let crate::PresentationOp::GhostPlate { op, .. } = operation {
                match op {
                    crate::GhostPlateProjectionOp::Create { handle, descriptor } => {
                        let capture = Arc::new(self.capture_scene(descriptor.source)?);
                        descriptor.captured_scene = Some(capture.clone());
                        self.retained
                            .ghost_sources
                            .insert(*handle, descriptor.source);
                        self.retain_capture(*handle, capture);
                    }
                    crate::GhostPlateProjectionOp::Recapture {
                        handle,
                        captured_scene,
                        ..
                    } => {
                        let source = *self
                            .retained
                            .ghost_sources
                            .get(handle)
                            .ok_or(PresentationWorldError::InvalidPlayback)?;
                        let capture = Arc::new(self.capture_scene(source)?);
                        *captured_scene = Some(capture.clone());
                        self.retain_capture(*handle, capture);
                    }
                    crate::GhostPlateProjectionOp::Destroy { handle } => {
                        if let Some(capture) = self.retained.ghost_captures.remove(handle) {
                            self.retained
                                .count(false, |use_| capture_uses(&capture, use_));
                        }
                        self.retained.ghost_sources.remove(handle);
                    }
                    crate::GhostPlateProjectionOp::Update { .. } => {}
                }
            }
        }
        output.publication = Some(RenderFramePublication {
            stream: PRESENTATION_WORLD_STREAM.to_owned(),
            base_revision: self.revision,
            revision,
            operation_count: output
                .ops
                .len()
                .try_into()
                .map_err(|_| PresentationWorldError::RevisionExhausted)?,
        });
        self.revision = revision;
        Ok(output)
    }

    /// Gives the ghost plates `frame` captured the poses retained now. A
    /// capture is taken as its op applies, before the call that applies it
    /// has its poses evaluated; settling it here, after, draws each animated
    /// node of the plate in the pose its source draws in after that call, a
    /// source published in the same call included. Only a plate's current
    /// capture changes: a later op of the call that replaced it keeps its own.
    pub fn pose_captures(&mut self, frame: &mut PresentationFrameDiff) {
        for operation in &mut frame.ops {
            let (handle, captured) = match operation {
                crate::PresentationOp::GhostPlate {
                    op: crate::GhostPlateProjectionOp::Create { handle, descriptor },
                    ..
                } => (*handle, &mut descriptor.captured_scene),
                crate::PresentationOp::GhostPlate {
                    op:
                        crate::GhostPlateProjectionOp::Recapture {
                            handle,
                            captured_scene,
                            ..
                        },
                    ..
                } => (*handle, captured_scene),
                _ => continue,
            };
            let Some(capture) = captured.as_ref() else {
                continue;
            };
            let current = self
                .retained
                .ghost_captures
                .get(&handle)
                .is_some_and(|retained| Arc::ptr_eq(retained, capture));
            if !current {
                continue;
            }
            if let Some(posed) = self.posed_capture(capture) {
                let posed = Arc::new(posed);
                *captured = Some(posed.clone());
                self.retain_capture(handle, posed);
            }
        }
    }

    /// `capture` with each animated node in the pose retained for it now;
    /// `None` when it holds no animated node.
    fn posed_capture(&self, capture: &RenderFrameDiff) -> Option<RenderFrameDiff> {
        let animated: Vec<RenderHandle> = capture
            .ops
            .iter()
            .filter_map(|op| match op {
                RenderDiff::CreateAnimatedMeshInstance { handle, .. } => Some(*handle),
                _ => None,
            })
            .collect();
        if animated.is_empty() {
            return None;
        }
        let mut ops: Vec<RenderDiff> = capture
            .ops
            .iter()
            .filter(|op| !matches!(op, RenderDiff::SetEvaluatedPose { .. }))
            .cloned()
            .collect();
        for handle in animated {
            if let Some(pose) = self
                .retained
                .nodes
                .get(&handle)
                .and_then(|node| node.evaluated.clone())
            {
                ops.push(RenderDiff::SetEvaluatedPose { handle, pose });
            }
        }
        Some(RenderFrameDiff {
            publication: capture.publication.clone(),
            ops,
        })
    }

    /// Keep a ghost plate's capture, in place of any it held before.
    fn retain_capture(&mut self, handle: crate::GhostPlateHandle, capture: Arc<RenderFrameDiff>) {
        let retained = &mut *self.retained;
        retained.count(true, |use_| capture_uses(&capture, use_));
        if let Some(previous) = retained.ghost_captures.insert(handle, capture) {
            retained.count(false, |use_| capture_uses(&previous, use_));
        }
    }

    /// Capture only the retained source hierarchy and scene lights. Resource
    /// definitions are immutable and shared by the stored capture frame.
    fn capture_scene(
        &self,
        source: RenderHandle,
    ) -> Result<RenderFrameDiff, PresentationWorldError> {
        self.capture_output_scene(source, false)
    }

    /// Capture `source`'s subtree and the scene lights, with the ancestors
    /// that place them as plain groups, and only the resources those nodes
    /// draw with, without copying the rest of the world.
    pub fn capture_output_scene(
        &self,
        source: RenderHandle,
        retain_background: bool,
    ) -> Result<RenderFrameDiff, PresentationWorldError> {
        // Every field is named so a new one is placed in or out of captures.
        let RetainedGraphics {
            ghost_captures: _,
            ghost_sources: _,
            nodes: live_nodes,
            entity_nodes: _,
            children,
            lights,
            users: _,
            textures: live_textures,
            shaders,
            materials: live_materials,
            atlases: live_atlases,
            static_meshes: live_static_meshes,
            animated_meshes: live_animated_meshes,
            voxel_objects: live_voxel_objects,
            parts_rigs: live_parts_rigs,
            sky,
            background_color,
            fog,
            tone_mapping,
            bloom,
            auto_exposure,
            color_grading,
            atmosphere,
            sun_shafts,
            moons,
            stars,
            wind,
            clouds,
            wetness,
            snow,
            backdrops,
            volumetric_fog,
            cloud_regions,
            fog_volumes,
            fog_regions,
            fog_stirrers,
            decals,
            decal_atlas,
            precipitation,
            image_effect,
            indirect_light,
            sky_light,
            renderer_settings,
            // Overlays are inspection drawing, not part of a captured scene.
            overlays: _,
            controllers,
        } = &*self.retained;
        if !live_nodes.contains_key(&source) {
            return Err(PresentationWorldError::UnknownNode(source));
        }
        let mut renderable = BTreeSet::new();
        let mut pending = vec![source];
        while let Some(handle) = pending.pop() {
            renderable.insert(handle);
            pending.extend(children.get(&handle).into_iter().flatten());
        }
        renderable.extend(lights);
        // Ancestors preserve the capture's original world-space transform.
        // A node already taken has its ancestors taken with it.
        let mut nodes = BTreeMap::new();
        for &handle in &renderable {
            let mut cursor = Some(handle);
            while let Some(handle) = cursor {
                if nodes.contains_key(&handle) {
                    break;
                }
                let node = &live_nodes[&handle];
                let taken = if renderable.contains(&handle) {
                    node.clone()
                } else {
                    Arc::new(group_node(node))
                };
                nodes.insert(handle, taken);
                cursor = node.parent;
            }
        }

        // One small plate must not copy or realize every unrelated resource.
        let mut meshes = BTreeSet::new();
        let mut animated = BTreeSet::new();
        let mut voxels = BTreeSet::new();
        let mut atlases = BTreeSet::new();
        let mut rigs = BTreeSet::new();
        let mut materials = BTreeSet::new();
        let mut textures = BTreeSet::new();
        for node in nodes.values() {
            let overrides = match &node.kind {
                NodeKind::StaticMesh(instance) => {
                    meshes.insert(instance.asset.as_str());
                    &instance.material_overrides
                }
                NodeKind::AnimatedMesh(instance) => {
                    animated.insert(instance.asset.as_str());
                    &instance.material_overrides
                }
                NodeKind::VoxelObject(instance) => {
                    voxels.insert(instance.asset.as_str());
                    &instance.material_overrides
                }
                NodeKind::Scatter(patch) => {
                    meshes.insert(patch.asset.as_str());
                    &patch.material_overrides
                }
                NodeKind::Sprite(sprite)
                | NodeKind::SpriteBatch(SpriteBatchDescriptor { sprite, .. }) => {
                    atlases.insert(sprite.asset.as_str());
                    textures.extend(sprite.material.normal_texture.as_deref());
                    textures.extend(sprite.material.depth_texture.as_deref());
                    textures.extend(sprite.material.tint_mask.as_deref());
                    textures.extend(sprite.material.emission_map.as_deref());
                    continue;
                }
                NodeKind::PartsRig(rig) => {
                    rigs.extend(rig.views.iter().map(|view| view.asset.as_str()));
                    continue;
                }
                NodeKind::Primitive(_) | NodeKind::Light(_) => continue,
            };
            materials.extend(overrides.iter().map(|slot| slot.material.as_str()));
        }
        let static_meshes = pick(live_static_meshes, &meshes);
        let animated_meshes = pick(live_animated_meshes, &animated);
        let voxel_objects = pick(live_voxel_objects, &voxels);
        let atlases = pick(live_atlases, &atlases);
        let parts_rigs = pick(live_parts_rigs, &rigs);
        let slots = static_meshes
            .values()
            .flat_map(|asset| &asset.material_slots)
            .chain(
                animated_meshes
                    .values()
                    .flat_map(|asset| &asset.material_slots),
            )
            .chain(
                voxel_objects
                    .values()
                    .flat_map(|asset| &asset.material_slots),
            );
        materials.extend(slots.map(|slot| slot.material.as_str()));
        let materials = pick(live_materials, &materials);
        for material in materials.values() {
            textures.extend(material.textures().map(String::as_str));
            if let Some(surface) = &material.voxel_surface {
                match &surface.mapping {
                    VoxelSurfaceMappingDescriptor::Repeat { texture, .. }
                    | VoxelSurfaceMappingDescriptor::Atlas { texture, .. } => {
                        textures.insert(texture.as_str());
                    }
                }
            }
        }
        textures.extend(atlases.values().map(|atlas| atlas.texture.as_str()));
        textures.extend(parts_rigs.values().flat_map(|rig| {
            rig.pages.iter().flat_map(|page| {
                std::iter::once(page.texture.as_str()).chain(page.detail.as_deref())
            })
        }));
        let (sky, background_color) = if retain_background {
            (sky.clone(), *background_color)
        } else {
            (None, None)
        };
        if let Some(atlas) = decal_atlas {
            textures.insert(atlas.color.as_str());
            textures.extend(atlas.normals.as_deref());
        }
        if let Some(sky) = &sky {
            textures.insert(sky.texture.as_str());
            if let Some(blend) = &sky.blend {
                textures.insert(blend.texture.as_str());
            }
        }
        let textures = pick(live_textures, &textures);

        let captured = PresentationWorld {
            revision: self.revision,
            elapsed_seconds: self.elapsed_seconds,
            retained: SharedGraphics(Arc::new(RetainedGraphics {
                nodes,
                textures,
                shaders: shaders.clone(),
                materials,
                atlases,
                static_meshes,
                animated_meshes,
                voxel_objects,
                parts_rigs,
                sky,
                background_color,
                fog: *fog,
                tone_mapping: *tone_mapping,
                bloom: *bloom,
                auto_exposure: *auto_exposure,
                color_grading: *color_grading,
                atmosphere: *atmosphere,
                sun_shafts: *sun_shafts,
                moons: moons.clone(),
                stars: stars.clone(),
                wind: *wind,
                clouds: *clouds,
                wetness: *wetness,
                snow: *snow,
                backdrops: backdrops.clone(),
                volumetric_fog: *volumetric_fog,
                cloud_regions: cloud_regions.clone(),
                fog_volumes: fog_volumes.clone(),
                fog_regions: fog_regions.clone(),
                fog_stirrers: fog_stirrers.clone(),
                decals: decals.clone(),
                decal_atlas: decal_atlas.clone(),
                precipitation: *precipitation,
                image_effect: image_effect.clone(),
                indirect_light: *indirect_light,
                sky_light: *sky_light,
                renderer_settings: *renderer_settings,
                ..RetainedGraphics::default()
            })),
        };
        let mut frame = captured.snapshot().frame;
        for controller in controllers
            .values()
            .filter(|controller| renderable.contains(&controller.target))
        {
            frame
                .ops
                .push(controller.frozen_pose_operation(controller.controller.phase_seconds));
        }
        Ok(frame)
    }

    /// Resource definitions precede uses; parents precede children. Handles
    /// retain their active identity, even after many creates and destroys.
    pub fn snapshot(&self) -> PresentationSnapshot {
        let mut ops = Vec::new();
        ops.extend(
            self.retained
                .textures
                .values()
                .map(|value| value.as_ref().clone())
                .map(|texture| RenderDiff::DefineTexture { texture }),
        );
        ops.extend(
            self.retained
                .shaders
                .values()
                .map(|value| value.as_ref().clone())
                .map(|shader| RenderDiff::DefineShader { shader }),
        );
        ops.extend(
            self.retained
                .materials
                .values()
                .map(|value| value.as_ref().clone())
                .map(|material| RenderDiff::DefineMaterial { material }),
        );
        ops.extend(
            self.retained
                .atlases
                .values()
                .map(|value| value.as_ref().clone())
                .map(|atlas| RenderDiff::DefineSpriteAtlas { atlas }),
        );
        ops.extend(
            self.retained
                .static_meshes
                .values()
                .map(|value| value.as_ref().clone())
                .map(|asset| RenderDiff::DefineStaticMesh { asset }),
        );
        ops.extend(
            self.retained
                .animated_meshes
                .values()
                .map(|value| value.as_ref().clone())
                .map(|asset| RenderDiff::DefineAnimatedMesh { asset }),
        );
        ops.extend(
            self.retained
                .voxel_objects
                .values()
                .map(|value| value.as_ref().clone())
                .map(|asset| RenderDiff::DefineVoxelObject { asset }),
        );
        ops.extend(
            self.retained
                .parts_rigs
                .values()
                .map(|value| value.as_ref().clone())
                .map(|asset| RenderDiff::DefinePartsRig { asset }),
        );
        if let Some(color) = self.retained.background_color {
            ops.push(RenderDiff::SetBackgroundColor { color });
        } else {
            ops.push(RenderDiff::SetSkyBackground {
                background: self.retained.sky.clone(),
            });
        }
        if self.retained.fog.is_some() {
            ops.push(RenderDiff::SetFog {
                fog: self.retained.fog,
            });
        }
        if self.retained.tone_mapping != ToneMappingDescriptor::NONE {
            ops.push(RenderDiff::SetToneMapping {
                tone_mapping: self.retained.tone_mapping,
            });
        }
        if self.retained.bloom.is_some() {
            ops.push(RenderDiff::SetBloom {
                bloom: self.retained.bloom,
            });
        }
        if self.retained.auto_exposure.is_some() {
            ops.push(RenderDiff::SetAutoExposure {
                auto_exposure: self.retained.auto_exposure,
            });
        }
        if self.retained.color_grading.is_some() {
            ops.push(RenderDiff::SetColorGrading {
                color_grading: self.retained.color_grading,
            });
        }
        if self.retained.atmosphere.is_some() {
            ops.push(RenderDiff::SetAtmosphere {
                atmosphere: self.retained.atmosphere,
            });
        }
        if self.retained.sun_shafts.is_some() {
            ops.push(RenderDiff::SetSunShafts {
                sun_shafts: self.retained.sun_shafts,
            });
        }
        for (slot, moon) in self.retained.moons.iter().enumerate() {
            if moon.is_some() {
                ops.push(RenderDiff::SetMoon {
                    slot: slot as u32,
                    moon: moon.clone(),
                });
            }
        }
        if self.retained.stars.is_some() {
            ops.push(RenderDiff::SetStars {
                stars: self.retained.stars.clone(),
            });
        }
        if self.retained.wind.is_some() {
            ops.push(RenderDiff::SetWind {
                wind: self.retained.wind,
            });
        }
        if self.retained.clouds.is_some() {
            ops.push(RenderDiff::SetClouds {
                clouds: self.retained.clouds,
            });
        }
        if self.retained.wetness.is_some() {
            ops.push(RenderDiff::SetWetness {
                wetness: self.retained.wetness,
            });
        }
        if self.retained.snow.is_some() {
            ops.push(RenderDiff::SetSnow {
                snow: self.retained.snow,
            });
        }
        for (camera, backdrop) in &self.retained.backdrops {
            ops.push(RenderDiff::SetBackdrop {
                camera: camera.clone(),
                backdrop: Some(*backdrop),
            });
        }
        for (id, region) in &self.retained.cloud_regions {
            ops.push(RenderDiff::SetCloudRegion {
                id: *id,
                region: *region,
            });
        }
        if let Some(fog) = self.retained.volumetric_fog {
            ops.push(RenderDiff::SetVolumetricFog { fog });
        }
        for (id, volume) in &self.retained.fog_volumes {
            ops.push(RenderDiff::SetFogVolume {
                id: *id,
                volume: *volume,
            });
        }
        for (id, region) in &self.retained.fog_regions {
            ops.push(RenderDiff::SetFogRegion {
                id: *id,
                region: *region,
            });
        }
        for (id, stirrer) in &self.retained.fog_stirrers {
            ops.push(RenderDiff::SetFogStirrer {
                id: *id,
                stirrer: *stirrer,
            });
        }
        if self.retained.decal_atlas.is_some() {
            ops.push(RenderDiff::SetDecalAtlas {
                atlas: self.retained.decal_atlas.clone(),
            });
        }
        for (id, decal) in &self.retained.decals {
            ops.push(RenderDiff::SetDecal {
                id: *id,
                decal: *decal,
            });
        }
        if self.retained.precipitation.is_some() {
            ops.push(RenderDiff::SetPrecipitation {
                precipitation: self.retained.precipitation,
            });
        }
        if self.retained.image_effect.is_some() {
            ops.push(RenderDiff::SetImageEffect {
                effect: self.retained.image_effect.clone(),
            });
        }
        if self.retained.indirect_light.is_some() {
            ops.push(RenderDiff::SetIndirectLight {
                indirect_light: self.retained.indirect_light,
            });
        }
        if self.retained.sky_light.is_some() {
            ops.push(RenderDiff::SetSkyLight {
                sky_light: self.retained.sky_light,
            });
        }
        if let Some(settings) = self.retained.renderer_settings {
            ops.push(RenderDiff::SetRendererSettings { settings });
        }
        for (name, set) in &self.retained.overlays {
            ops.push(RenderDiff::SetOverlaySet {
                name: name.clone(),
                set: set.as_ref().clone(),
            });
        }
        // Creation requires an existing parent and parents cannot be changed,
        // so this traversal is acyclic by construction.
        let mut emitted = BTreeSet::new();
        for handle in self.retained.nodes.keys() {
            self.snapshot_node(*handle, &mut emitted, &mut ops);
        }
        PresentationSnapshot {
            revision: self.revision,
            frame: RenderFrameDiff {
                ops,
                ..RenderFrameDiff::new()
            },
        }
    }

    fn snapshot_node(
        &self,
        handle: RenderHandle,
        emitted: &mut BTreeSet<RenderHandle>,
        ops: &mut Vec<RenderDiff>,
    ) {
        if emitted.contains(&handle) {
            return;
        }
        let node = &self.retained.nodes[&handle];
        if let Some(parent) = node.parent {
            self.snapshot_node(parent, emitted, ops);
        }
        let parent = node.parent;
        ops.push(match &node.kind {
            NodeKind::Primitive(node) => RenderDiff::Create {
                handle,
                parent,
                node: node.clone(),
            },
            NodeKind::StaticMesh(instance) => RenderDiff::CreateStaticMeshInstance {
                handle,
                parent,
                instance: instance.clone(),
            },
            NodeKind::AnimatedMesh(instance) => RenderDiff::CreateAnimatedMeshInstance {
                handle,
                parent,
                instance: {
                    let mut instance = instance.clone();
                    instance.playback = node
                        .playback
                        .playback
                        .timeline
                        .snapshot_command(self.elapsed_seconds)
                        .expect("admitted playback timeline");
                    // A fade still under way crosses to the new renderer
                    // with its own start, so it draws what the live one does.
                    instance.playback_fade = node
                        .playback
                        .fade
                        .clone()
                        .filter(|fade| self.elapsed_seconds < fade.start + fade.duration);
                    instance
                },
            },
            NodeKind::VoxelObject(instance) => RenderDiff::CreateVoxelObjectInstance {
                handle,
                parent,
                instance: instance.clone(),
            },
            NodeKind::Sprite(sprite) => RenderDiff::CreateSprite {
                handle,
                parent,
                sprite: sprite.clone(),
            },
            NodeKind::SpriteBatch(batch) => RenderDiff::CreateSpriteBatch {
                handle,
                parent,
                batch: batch.clone(),
            },
            NodeKind::Scatter(patch) => RenderDiff::CreateScatterPatch {
                handle,
                parent,
                patch: patch.clone(),
            },
            NodeKind::PartsRig(rig) => RenderDiff::CreatePartsRig {
                handle,
                parent,
                rig: rig.clone(),
            },
            NodeKind::Light(light) => RenderDiff::CreateLight {
                handle,
                parent,
                light: light.clone(),
            },
        });
        if let Some(joint) = &node.parent_joint {
            ops.push(RenderDiff::SetParentJoint {
                handle,
                joint: Some(joint.clone()),
            });
        }
        if let Some(focus) = node.morph_focus {
            ops.push(RenderDiff::SetMorphFocus {
                handle,
                focus: Some(focus),
            });
        }
        if let Some(material) = node.material_override {
            ops.push(RenderDiff::Update {
                handle,
                material: Some(material),
                transform: None,
                visible: None,
                metadata: None,
            });
        }
        if let Some(payload) = &node.mesh_payload {
            ops.push(RenderDiff::ReplaceMeshPayload {
                handle,
                payload: payload.clone(),
            });
        }
        for (slot, parameters) in &node.material_parameters {
            ops.push(RenderDiff::SetMaterialInstanceParameters {
                handle,
                slot: *slot,
                parameters: Some(*parameters),
            });
        }
        if node.pose != render_model::AnimatedMeshPose::default() {
            ops.push(RenderDiff::SetAnimatedMeshPose {
                handle,
                pose: node.pose.clone(),
            });
        }
        if let Some(pose) = &node.evaluated {
            ops.push(RenderDiff::SetEvaluatedPose {
                handle,
                pose: pose.clone(),
            });
        }
        for (view, pose) in node.rig_poses.iter().enumerate() {
            if let Some(pose) = pose {
                ops.push(RenderDiff::SetPartsRigPose {
                    handle,
                    view: view as u32,
                    pose: pose.clone(),
                });
            }
        }
        emitted.insert(handle);
    }

    fn insert(
        &mut self,
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        kind: NodeKind,
    ) -> Result<(), PresentationWorldError> {
        // Creating a live handle replaces its node and subtree, as the
        // renderer does.
        self.retained.remove_subtree(handle);
        if let Some(parent) = parent {
            if !self.retained.nodes.contains_key(&parent) {
                return Err(PresentationWorldError::UnknownNode(parent));
            }
        }
        let mut playback = render_model::PlaybackState::default();
        if let NodeKind::AnimatedMesh(instance) = &kind {
            if let Some(command) = &instance.playback {
                playback
                    .apply(command, self.elapsed_seconds)
                    .map_err(|_| PresentationWorldError::InvalidPlayback)?;
            }
            if let Some(fade) = &instance.playback_fade {
                playback.fade = Some(fade.clone());
            }
        }
        let retained = &mut *self.retained;
        retained.index_entity(handle, kind.source_entity());
        if matches!(kind, NodeKind::Light(_)) {
            retained.lights.insert(handle);
        }
        retained.count(true, |use_| node_uses(&kind, use_));
        if let Some(parent) = parent {
            retained.children.entry(parent).or_default().insert(handle);
        }
        retained.nodes.insert(
            handle,
            Arc::new(PresentationNode {
                parent_joint: None,
                morph_focus: None,
                playback,
                parent,
                kind,
                mesh_payload: None,
                material_override: None,
                material_parameters: BTreeMap::new(),
                pose: Default::default(),
                evaluated: None,
                rig_poses: Vec::new(),
                changed: self.revision.saturating_add(1),
            }),
        );
        Ok(())
    }

    /// A node to change in the revision being applied.
    fn node_mut(
        &mut self,
        handle: RenderHandle,
    ) -> Result<&mut PresentationNode, PresentationWorldError> {
        let changed = self.revision.saturating_add(1);
        let node = self
            .retained
            .nodes
            .get_mut(&handle)
            .map(Arc::make_mut)
            .ok_or(PresentationWorldError::UnknownNode(handle))?;
        node.changed = changed;
        Ok(node)
    }

    fn apply_operation(&mut self, op: &RenderDiff) -> Result<(), PresentationWorldError> {
        match op {
            RenderDiff::SetParentJoint { handle, joint } => {
                if let Some(joint) = joint {
                    let node = self
                        .retained
                        .nodes
                        .get(handle)
                        .ok_or(PresentationWorldError::UnknownNode(*handle))?;
                    let parent = node
                        .parent
                        .and_then(|parent| self.retained.nodes.get(&parent));
                    let valid = match parent.map(|parent| &parent.kind) {
                        Some(NodeKind::AnimatedMesh(instance)) => self
                            .retained
                            .animated_meshes
                            .get(&instance.asset)
                            .and_then(|asset| asset.rig.as_ref())
                            .is_some_and(|rig| {
                                rig.joints.iter().any(|candidate| candidate.id == *joint)
                            }),
                        _ => false,
                    };
                    if !valid {
                        return Err(PresentationWorldError::InvalidParentJoint {
                            handle: *handle,
                            joint: joint.clone(),
                        });
                    }
                }
                self.node_mut(*handle)?.parent_joint = joint.clone();
            }
            RenderDiff::SetMorphFocus { handle, focus } => {
                self.node_mut(*handle)?.morph_focus = *focus;
            }
            RenderDiff::Create {
                handle,
                parent,
                node,
            } => self.insert(*handle, *parent, NodeKind::Primitive(node.clone()))?,
            RenderDiff::CreateStaticMeshInstance {
                handle,
                parent,
                instance,
            } => self.insert(*handle, *parent, NodeKind::StaticMesh(instance.clone()))?,
            RenderDiff::CreateAnimatedMeshInstance {
                handle,
                parent,
                instance,
            } => self.insert(*handle, *parent, NodeKind::AnimatedMesh(instance.clone()))?,
            RenderDiff::CreateVoxelObjectInstance {
                handle,
                parent,
                instance,
            } => self.insert(*handle, *parent, NodeKind::VoxelObject(instance.clone()))?,
            RenderDiff::CreateSprite {
                handle,
                parent,
                sprite,
            } => self.insert(*handle, *parent, NodeKind::Sprite(sprite.clone()))?,
            RenderDiff::CreateSpriteBatch {
                handle,
                parent,
                batch,
            } => self.insert(*handle, *parent, NodeKind::SpriteBatch(batch.clone()))?,
            RenderDiff::CreateScatterPatch {
                handle,
                parent,
                patch,
            } => self.insert(*handle, *parent, NodeKind::Scatter(patch.clone()))?,
            RenderDiff::CreatePartsRig {
                handle,
                parent,
                rig,
            } => self.insert(*handle, *parent, NodeKind::PartsRig(rig.clone()))?,
            RenderDiff::CreateLight {
                handle,
                parent,
                light,
            } => self.insert(*handle, *parent, NodeKind::Light(light.clone()))?,
            RenderDiff::Destroy { handle } => {
                if !self.retained.nodes.contains_key(handle) {
                    return Err(PresentationWorldError::UnknownNode(*handle));
                }
                self.retained.remove_subtree(*handle);
            }
            RenderDiff::Update {
                handle,
                transform,
                material,
                visible,
                metadata,
            } => {
                let before = self
                    .retained
                    .nodes
                    .get(handle)
                    .and_then(|node| node.kind.source_entity());
                let node = self.node_mut(*handle)?;
                if material.is_some() {
                    node.material_override = *material;
                }
                macro_rules! update {
                    ($value:expr) => {{
                        if let Some(transform) = transform {
                            $value.transform = *transform;
                        }
                        if let Some(visible) = visible {
                            $value.visible = *visible;
                        }
                        if let Some(metadata) = metadata {
                            $value.metadata = metadata.clone();
                        }
                    }};
                }
                match &mut node.kind {
                    NodeKind::Primitive(value) => {
                        update!(value);
                        if let Some(material) = material {
                            value.material = *material;
                        }
                    }
                    NodeKind::StaticMesh(value) => {
                        update!(value);
                    }
                    NodeKind::AnimatedMesh(value) => {
                        update!(value);
                    }
                    NodeKind::VoxelObject(value) => {
                        update!(value);
                    }
                    NodeKind::Sprite(value) => {
                        update!(value);
                    }
                    NodeKind::SpriteBatch(batch) => {
                        update!(batch.sprite);
                    }
                    NodeKind::PartsRig(value) => {
                        update!(value);
                    }
                    NodeKind::Light(_) | NodeKind::Scatter(_) => {
                        return Err(PresentationWorldError::WrongNodeKind(*handle))
                    }
                }
                let after = node.kind.source_entity();
                if after != before {
                    self.retained.unindex_entity(*handle, before);
                    self.retained.index_entity(*handle, after);
                }
            }
            RenderDiff::ReplaceMeshPayload { handle, payload } => {
                let node = self.node_mut(*handle)?;
                if !matches!(&node.kind, NodeKind::Primitive(node) if node.geometry != Geometry::Group)
                    && !matches!(&node.kind, NodeKind::StaticMesh(_))
                {
                    return Err(PresentationWorldError::WrongNodeKind(*handle));
                }
                node.mesh_payload = Some(payload.clone());
            }
            RenderDiff::ReplaceMeshDistanceField { handle, field } => {
                match &mut self.node_mut(*handle)?.mesh_payload {
                    Some(payload) => payload.distance_field = field.clone(),
                    None => return Err(PresentationWorldError::WrongNodeKind(*handle)),
                }
            }
            RenderDiff::UpdateLight { handle, light } => match &mut self.node_mut(*handle)?.kind {
                NodeKind::Light(value) => *value = light.clone(),
                _ => return Err(PresentationWorldError::WrongNodeKind(*handle)),
            },
            RenderDiff::SetMaterialInstanceParameters {
                handle,
                slot,
                parameters,
            } => {
                let node = self.node_mut(*handle)?;
                if let Some(parameters) = parameters {
                    node.material_parameters.insert(*slot, *parameters);
                } else {
                    node.material_parameters.remove(slot);
                }
            }
            RenderDiff::SetAnimatedMeshInspection { handle, inspection } => {
                match &mut self.node_mut(*handle)?.kind {
                    NodeKind::AnimatedMesh(value) => value.inspection = inspection.clone(),
                    _ => return Err(PresentationWorldError::WrongNodeKind(*handle)),
                }
            }
            RenderDiff::SetSplatAppearance { handle, appearance } => {
                match &mut self.node_mut(*handle)?.kind {
                    NodeKind::AnimatedMesh(value) => value.splat = appearance.clone(),
                    _ => return Err(PresentationWorldError::WrongNodeKind(*handle)),
                }
            }
            RenderDiff::SetSplatGroupTints { handle, tints } => {
                match &mut self.node_mut(*handle)?.kind {
                    NodeKind::AnimatedMesh(value) => value.splat_groups.clone_from(tints),
                    _ => return Err(PresentationWorldError::WrongNodeKind(*handle)),
                }
            }
            RenderDiff::SetAnimatedMeshInstanceParameter { handle, parameter } => {
                match &mut self.node_mut(*handle)?.kind {
                    NodeKind::AnimatedMesh(value) => value.instance_parameter = *parameter,
                    _ => return Err(PresentationWorldError::WrongNodeKind(*handle)),
                }
            }
            RenderDiff::SetAnimatedMeshPlayback { handle, playback } => {
                let now = self.elapsed_seconds;
                let node = self.node_mut(*handle)?;
                node.playback
                    .apply(playback, now)
                    .map_err(|_| PresentationWorldError::InvalidPlayback)?;
                match &mut node.kind {
                    NodeKind::AnimatedMesh(value) => value.playback = Some(playback.clone()),
                    _ => return Err(PresentationWorldError::WrongNodeKind(*handle)),
                }
            }
            RenderDiff::SetAnimatedMeshPose { handle, pose } => {
                let node = self.node_mut(*handle)?;
                if !matches!(node.kind, NodeKind::AnimatedMesh(_)) {
                    return Err(PresentationWorldError::WrongNodeKind(*handle));
                }
                node.pose = pose.clone();
            }
            RenderDiff::SetEvaluatedPose { handle, pose } => {
                let node = self.node_mut(*handle)?;
                if !matches!(node.kind, NodeKind::AnimatedMesh(_)) {
                    return Err(PresentationWorldError::WrongNodeKind(*handle));
                }
                node.evaluated = Some(pose.clone());
            }
            RenderDiff::SetPartsRigPose { handle, view, pose } => {
                let node = self.node_mut(*handle)?;
                let NodeKind::PartsRig(rig) = &node.kind else {
                    return Err(PresentationWorldError::WrongNodeKind(*handle));
                };
                let (view, views) = (*view as usize, rig.views.len());
                if view >= views {
                    return Err(PresentationWorldError::UnknownPartsRigView(*handle));
                }
                node.rig_poses.resize(views, None);
                node.rig_poses[view] = Some(pose.clone());
            }
            RenderDiff::DefinePartsRig { asset } => {
                let retained = &mut *self.retained;
                retained.count(true, |use_| rig_uses(asset, use_));
                if let Some(previous) = retained
                    .parts_rigs
                    .insert(asset.id.clone(), Arc::new(asset.clone()))
                {
                    retained.count(false, |use_| rig_uses(&previous, use_));
                }
            }
            RenderDiff::ReleasePartsRig { asset } => {
                let retained = &mut *self.retained;
                if !retained.parts_rigs.contains_key(asset) {
                    return Err(PresentationWorldError::UndefinedResource(asset.clone()));
                }
                retained.release_unused(Resource::PartsRig, asset)?;
                if let Some(asset) = retained.parts_rigs.remove(asset) {
                    retained.count(false, |use_| rig_uses(&asset, use_));
                }
            }
            RenderDiff::SetVoxelObjectFrame { handle, frame } => {
                match &mut self.node_mut(*handle)?.kind {
                    NodeKind::VoxelObject(value) => value.frame = *frame,
                    _ => return Err(PresentationWorldError::WrongNodeKind(*handle)),
                }
            }
            RenderDiff::UpdateSprite {
                handle,
                frame,
                tint,
                render_order,
                visible,
                emission_intensity,
            } => {
                let value = match &mut self.node_mut(*handle)?.kind {
                    NodeKind::Sprite(value) => value,
                    // A batch's instances keep their own frames.
                    NodeKind::SpriteBatch(batch) if frame.is_none() => &mut batch.sprite,
                    _ => return Err(PresentationWorldError::WrongNodeKind(*handle)),
                };
                if let Some(frame) = frame {
                    value.frame = *frame;
                }
                if let Some(tint) = tint {
                    value.tint = *tint;
                }
                if let Some(render_order) = render_order {
                    value.render_order = *render_order;
                }
                if let Some(visible) = visible {
                    value.visible = *visible;
                }
                if let Some(intensity) = emission_intensity {
                    value.material.emission_intensity = *intensity;
                }
            }
            RenderDiff::ReleaseMaterial { id } => {
                let retained = &mut *self.retained;
                if !retained.materials.contains_key(id) {
                    return Err(PresentationWorldError::UndefinedResource(id.clone()));
                }
                retained.release_unused(Resource::Material, id)?;
                if let Some(material) = retained.materials.remove(id) {
                    retained.count(false, |use_| material_uses(&material, use_));
                }
            }
            RenderDiff::ReleaseTexture { id } => {
                if !self.retained.textures.contains_key(id) {
                    return Err(PresentationWorldError::UndefinedResource(id.clone()));
                }
                self.retained.release_unused(Resource::Texture, id)?;
                self.retained.textures.remove(id);
            }
            RenderDiff::ReleaseSpriteAtlas { id } => {
                let retained = &mut *self.retained;
                if !retained.atlases.contains_key(id) {
                    return Err(PresentationWorldError::UndefinedResource(id.clone()));
                }
                retained.release_unused(Resource::Atlas, id)?;
                if let Some(atlas) = retained.atlases.remove(id) {
                    retained.count(false, |use_| use_(Resource::Texture, &atlas.texture));
                }
            }
            RenderDiff::ReleaseAnimatedMesh { asset } => {
                let retained = &mut *self.retained;
                if !retained.animated_meshes.contains_key(asset) {
                    return Err(PresentationWorldError::UndefinedResource(asset.clone()));
                }
                retained.release_unused(Resource::AnimatedMesh, asset)?;
                if let Some(asset) = retained.animated_meshes.remove(asset) {
                    retained.count(false, |use_| slot_uses(&asset.material_slots, use_));
                }
            }
            RenderDiff::DefineTexture { texture } => {
                self.retained
                    .textures
                    .insert(texture.id.clone(), Arc::new(texture.clone()));
            }
            RenderDiff::DefineShader { shader } => {
                self.retained
                    .shaders
                    .insert(shader.id.clone(), Arc::new(shader.clone()));
            }
            RenderDiff::ReleaseShader { id } => {
                if !self.retained.shaders.contains_key(id) {
                    return Err(PresentationWorldError::UndefinedResource(id.clone()));
                }
                self.retained.release_unused(Resource::Shader, id)?;
                self.retained.shaders.remove(id);
            }
            RenderDiff::DefineMaterial { material } => {
                let retained = &mut *self.retained;
                retained.count(true, |use_| material_uses(material, use_));
                let material = Arc::new(material.clone());
                if let Some(previous) = retained.materials.insert(material.id.clone(), material) {
                    retained.count(false, |use_| material_uses(&previous, use_));
                }
            }
            RenderDiff::DefineSpriteAtlas { atlas } => {
                let retained = &mut *self.retained;
                retained.count(true, |use_| use_(Resource::Texture, &atlas.texture));
                if let Some(previous) = retained
                    .atlases
                    .insert(atlas.id.clone(), Arc::new(atlas.clone()))
                {
                    retained.count(false, |use_| use_(Resource::Texture, &previous.texture));
                }
            }
            RenderDiff::DefineStaticMesh { asset } => {
                let retained = &mut *self.retained;
                retained.count(true, |use_| slot_uses(&asset.material_slots, use_));
                if let Some(previous) = retained
                    .static_meshes
                    .insert(asset.asset.clone(), Arc::new(asset.clone()))
                {
                    retained.count(false, |use_| slot_uses(&previous.material_slots, use_));
                }
            }
            RenderDiff::ReleaseStaticMesh { asset } => {
                let retained = &mut *self.retained;
                if !retained.static_meshes.contains_key(asset) {
                    return Err(PresentationWorldError::UndefinedStaticMesh(asset.clone()));
                }
                retained.release_unused(Resource::StaticMesh, asset)?;
                if let Some(asset) = retained.static_meshes.remove(asset) {
                    retained.count(false, |use_| slot_uses(&asset.material_slots, use_));
                }
            }
            RenderDiff::DefineAnimatedMesh { asset } => {
                let retained = &mut *self.retained;
                retained.count(true, |use_| slot_uses(&asset.material_slots, use_));
                if let Some(previous) = retained
                    .animated_meshes
                    .insert(asset.asset.clone(), Arc::new(asset.clone()))
                {
                    retained.count(false, |use_| slot_uses(&previous.material_slots, use_));
                }
            }
            RenderDiff::DefineVoxelObject { asset } => {
                let retained = &mut *self.retained;
                retained.count(true, |use_| slot_uses(&asset.material_slots, use_));
                if let Some(previous) = retained
                    .voxel_objects
                    .insert(asset.asset.clone(), Arc::new(asset.clone()))
                {
                    retained.count(false, |use_| slot_uses(&previous.material_slots, use_));
                }
            }
            RenderDiff::ReleaseVoxelObject { asset } => {
                let retained = &mut *self.retained;
                retained.release_unused(Resource::VoxelObject, asset)?;
                if let Some(asset) = retained.voxel_objects.remove(asset) {
                    retained.count(false, |use_| slot_uses(&asset.material_slots, use_));
                }
            }
            RenderDiff::SetSkyBackground { background } => {
                let retained = &mut *self.retained;
                retained.count(true, |use_| sky_uses(background, use_));
                let previous = std::mem::replace(&mut retained.sky, background.clone());
                retained.count(false, |use_| sky_uses(&previous, use_));
                retained.background_color = None;
            }
            RenderDiff::SetBackgroundColor { color } => {
                let retained = &mut *self.retained;
                let previous = retained.sky.take();
                retained.count(false, |use_| sky_uses(&previous, use_));
                retained.background_color = Some(*color);
            }
            RenderDiff::SetFog { fog } => self.retained.fog = *fog,
            RenderDiff::SetToneMapping { tone_mapping } => {
                self.retained.tone_mapping = *tone_mapping;
            }
            RenderDiff::SetBloom { bloom } => self.retained.bloom = *bloom,
            RenderDiff::SetAutoExposure { auto_exposure } => {
                self.retained.auto_exposure = *auto_exposure;
            }
            RenderDiff::SetColorGrading { color_grading } => {
                self.retained.color_grading = *color_grading;
            }
            RenderDiff::SetAtmosphere { atmosphere } => {
                self.retained.atmosphere = *atmosphere;
            }
            RenderDiff::SetSunShafts { sun_shafts } => {
                self.retained.sun_shafts = *sun_shafts;
            }
            RenderDiff::SetMoon { slot, moon } => {
                if let Some(retained) = self.retained.moons.get_mut(*slot as usize) {
                    retained.clone_from(moon);
                }
            }
            RenderDiff::SetStars { stars } => {
                self.retained.stars = stars.clone();
            }
            RenderDiff::SetWind { wind } => {
                self.retained.wind = *wind;
            }
            RenderDiff::SetClouds { clouds } => {
                self.retained.clouds = *clouds;
            }
            RenderDiff::SetWetness { wetness } => {
                self.retained.wetness = *wetness;
            }
            RenderDiff::SetSnow { snow } => {
                self.retained.snow = *snow;
            }
            RenderDiff::SetBackdrop { camera, backdrop } => match backdrop {
                Some(backdrop) => {
                    self.retained.backdrops.insert(camera.clone(), *backdrop);
                }
                None => {
                    self.retained.backdrops.remove(camera);
                }
            },
            RenderDiff::SetCloudRegion { id, region } => {
                self.retained.cloud_regions.insert(*id, *region);
            }
            RenderDiff::RemoveCloudRegion { id } => {
                self.retained.cloud_regions.remove(id);
            }
            RenderDiff::SetVolumetricFog { fog } => {
                self.retained.volumetric_fog = Some(*fog);
            }
            RenderDiff::SetFogVolume { id, volume } => {
                self.retained.fog_volumes.insert(*id, *volume);
            }
            RenderDiff::RemoveFogVolume { id } => {
                self.retained.fog_volumes.remove(id);
            }
            RenderDiff::SetFogRegion { id, region } => {
                self.retained.fog_regions.insert(*id, *region);
            }
            RenderDiff::RemoveFogRegion { id } => {
                self.retained.fog_regions.remove(id);
            }
            RenderDiff::SetFogStirrer { id, stirrer } => {
                self.retained.fog_stirrers.insert(*id, *stirrer);
            }
            RenderDiff::RemoveFogStirrer { id } => {
                self.retained.fog_stirrers.remove(id);
            }
            RenderDiff::SetDecal { id, decal } => {
                self.retained.decals.insert(*id, *decal);
            }
            RenderDiff::RemoveDecal { id } => {
                self.retained.decals.remove(id);
            }
            RenderDiff::SetDecalAtlas { atlas } => {
                self.retained.decal_atlas = atlas.clone();
            }
            RenderDiff::SetPrecipitation { precipitation } => {
                self.retained.precipitation = *precipitation;
            }
            RenderDiff::SetImageEffect { effect } => {
                self.retained.image_effect = effect.clone();
            }
            RenderDiff::SetIndirectLight { indirect_light } => {
                self.retained.indirect_light = *indirect_light;
            }
            RenderDiff::SetSkyLight { sky_light } => {
                self.retained.sky_light = *sky_light;
            }
            RenderDiff::SetRendererSettings { settings } => {
                self.retained.renderer_settings = Some(*settings);
            }
            RenderDiff::SetOverlaySet { name, set } => {
                if set.is_empty() {
                    self.retained.overlays.remove(name);
                } else {
                    self.retained
                        .overlays
                        .insert(name.clone(), Arc::new(set.clone()));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ops: Vec<RenderDiff>) -> RenderFrameDiff {
        RenderFrameDiff::from_ops(ops)
    }

    pub(super) fn static_mesh(asset: &str) -> StaticMeshAsset {
        StaticMeshAsset {
            asset: asset.to_string(),
            payload: MeshPayloadDescriptor {
                texture_space: None,
                distance_field: None,
                layout: MeshBufferLayout {
                    vertex_count: 3,
                    index_count: 3,
                    index_width: MeshIndexWidth::U32,
                    attributes: vec![
                        MeshAttribute {
                            name: MeshAttributeName::Position,
                            components: 3,
                            kind: MeshAttributeKind::F32,
                        },
                        MeshAttribute {
                            name: MeshAttributeName::Normal,
                            components: 3,
                            kind: MeshAttributeKind::F32,
                        },
                    ],
                },
                groups: vec![MeshGroupDescriptor {
                    material_slot: 0,
                    start: 0,
                    count: 3,
                }],
                bounds: MeshBoundsDescriptor {
                    min: [0.0; 3],
                    max: [1.0, 1.0, 0.0],
                },
                source: MeshPayloadSource::Inline {
                    positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].into(),
                    normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0].into(),
                    uvs: None,
                    colors: None,
                    indices: vec![0, 1, 2].into(),
                },
                provenance: MeshProvenance::StaticAsset,
                layer_weights: None,
                layer_palette: Vec::new(),
                billboard: false,
                vertex_occlusion: false,
                morph: None,
                product_data: None,
                water_bed: None,
            },
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/plain".to_string(),
            }],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        }
    }

    #[test]
    fn group_capture_includes_every_part_without_unrelated_geometry() {
        let mut world = PresentationWorld::default();
        world
            .apply(frame(vec![
                RenderDiff::Create {
                    handle: RenderHandle::new(1),
                    parent: None,
                    node: RenderNode::new(Geometry::Group),
                },
                RenderDiff::Create {
                    handle: RenderHandle::new(2),
                    parent: Some(RenderHandle::new(1)),
                    node: RenderNode::new(Geometry::Cube),
                },
                RenderDiff::Create {
                    handle: RenderHandle::new(3),
                    parent: Some(RenderHandle::new(1)),
                    node: RenderNode::new(Geometry::Sphere),
                },
                RenderDiff::Create {
                    handle: RenderHandle::new(4),
                    parent: None,
                    node: RenderNode::new(Geometry::Quad),
                },
            ]))
            .unwrap();
        let captured = world
            .capture_output_scene(RenderHandle::new(1), false)
            .unwrap();
        let handles: Vec<_> = captured
            .ops
            .iter()
            .filter_map(|op| match op {
                RenderDiff::Create { handle, .. } => Some(handle.raw()),
                _ => None,
            })
            .collect();
        assert_eq!(handles, vec![1, 2, 3]);
        assert!(captured.ops.iter().any(|op| matches!(op, RenderDiff::Create { handle, node, .. } if handle.raw() == 1 && node.geometry == Geometry::Group)));
        world
            .apply(frame(vec![RenderDiff::Destroy {
                handle: RenderHandle::new(3),
            }]))
            .unwrap();
        assert!(captured
            .ops
            .iter()
            .any(|op| matches!(op, RenderDiff::Create { handle, .. } if handle.raw() == 3)));
    }

    #[test]
    fn selected_child_capture_retains_ancestor_transform_without_ancestor_geometry() {
        let mut world = PresentationWorld::default();
        let mut parent = RenderNode::new(Geometry::Cube);
        parent.transform.translation = [3.0, 0.0, 0.0];
        world
            .apply(frame(vec![
                RenderDiff::Create {
                    handle: RenderHandle::new(1),
                    parent: None,
                    node: parent.clone(),
                },
                RenderDiff::Create {
                    handle: RenderHandle::new(2),
                    parent: Some(RenderHandle::new(1)),
                    node: RenderNode::new(Geometry::Sphere),
                },
            ]))
            .unwrap();
        let captured = world
            .capture_output_scene(RenderHandle::new(2), false)
            .unwrap();
        assert!(captured.ops.iter().any(|op| matches!(op, RenderDiff::Create {handle,node,..} if handle.raw()==1 && node.geometry==Geometry::Group && node.transform==parent.transform)));
        assert!(captured.ops.iter().any(|op| matches!(op, RenderDiff::Create {handle,node,..} if handle.raw()==2 && node.geometry==Geometry::Sphere)));
        assert!(world.snapshot().frame.ops.iter().any(|op| matches!(op, RenderDiff::Create {handle,node,..} if handle.raw()==1 && node.geometry==Geometry::Cube)));
    }

    #[test]
    fn entity_world_position_composes_parent_transforms_and_follows_updates() {
        let mut world = PresentationWorld::default();
        let mut parent = RenderNode::new(Geometry::Group);
        parent.transform.translation = [10.0, 0.0, 0.0];
        // 90 degrees about +Y: local +X maps to world -Z.
        let half = std::f32::consts::FRAC_1_SQRT_2;
        parent.transform.rotation = [0.0, half, 0.0, half];
        parent.transform.scale = [2.0; 3];
        let mut child = RenderNode::new(Geometry::Cube);
        child.transform.translation = [1.0, 0.5, 0.0];
        child.metadata.source_entity = Some(42);
        world
            .apply(frame(vec![
                RenderDiff::Create {
                    handle: RenderHandle::new(1),
                    parent: None,
                    node: parent,
                },
                RenderDiff::Create {
                    handle: RenderHandle::new(2),
                    parent: Some(RenderHandle::new(1)),
                    node: child,
                },
            ]))
            .unwrap();
        let close = |actual: [f32; 3], expected: [f32; 3]| {
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| (actual - expected).abs() < 1e-5)
        };
        let position = world.entity_world_position(42).expect("entity node");
        assert!(close(position, [10.0, 1.0, -2.0]), "{position:?}");

        let moved = Transform {
            translation: [0.0, 0.0, 5.0],
            ..Transform::default()
        };
        world
            .apply(frame(vec![RenderDiff::Update {
                handle: RenderHandle::new(1),
                transform: Some(moved),
                material: None,
                visible: None,
                metadata: None,
            }]))
            .unwrap();
        let position = world.entity_world_position(42).expect("entity node");
        assert!(close(position, [1.0, 0.5, 5.0]), "{position:?}");
        assert_eq!(world.entity_world_position(7), None);
    }

    fn entity_node(entity: u64, x: f32) -> RenderNode {
        let mut node = RenderNode::new(Geometry::Cube);
        node.transform.translation = [x, 0.0, 0.0];
        node.metadata.source_entity = Some(entity);
        node
    }

    fn assert_entity_index_matches_nodes(world: &PresentationWorld) {
        let mut expected: BTreeMap<u64, BTreeSet<RenderHandle>> = BTreeMap::new();
        for (handle, node) in &world.retained.nodes {
            if let Some(entity) = node.kind.source_entity() {
                expected.entry(entity).or_default().insert(*handle);
            }
        }
        assert_eq!(world.retained.entity_nodes, expected);
    }

    #[test]
    fn the_entity_index_follows_creation_metadata_updates_and_subtree_removal() {
        let mut world = PresentationWorld::default();
        let group = RenderNode::new(Geometry::Group);
        world
            .apply(frame(vec![
                RenderDiff::Create {
                    handle: RenderHandle::new(1),
                    parent: None,
                    node: group,
                },
                RenderDiff::Create {
                    handle: RenderHandle::new(2),
                    parent: Some(RenderHandle::new(1)),
                    node: entity_node(42, 1.0),
                },
                RenderDiff::Create {
                    handle: RenderHandle::new(3),
                    parent: None,
                    node: entity_node(7, 3.0),
                },
                // A second node for 42 with a higher handle: the lowest answers.
                RenderDiff::Create {
                    handle: RenderHandle::new(4),
                    parent: None,
                    node: entity_node(42, 4.0),
                },
            ]))
            .unwrap();
        assert_entity_index_matches_nodes(&world);
        assert_eq!(world.entity_world_position(42), Some([1.0, 0.0, 0.0]));
        assert_eq!(world.entity_world_position(7), Some([3.0, 0.0, 0.0]));

        // Metadata moves node 3 from entity 7 to entity 9.
        world
            .apply(frame(vec![RenderDiff::Update {
                handle: RenderHandle::new(3),
                transform: None,
                material: None,
                visible: None,
                metadata: Some(entity_node(9, 0.0).metadata),
            }]))
            .unwrap();
        assert_entity_index_matches_nodes(&world);
        assert_eq!(world.entity_world_position(7), None);
        assert_eq!(world.entity_world_position(9), Some([3.0, 0.0, 0.0]));

        // Destroying the group removes node 2 with it; node 4 answers for 42.
        world
            .apply(frame(vec![RenderDiff::Destroy {
                handle: RenderHandle::new(1),
            }]))
            .unwrap();
        assert_entity_index_matches_nodes(&world);
        assert_eq!(world.entity_world_position(42), Some([4.0, 0.0, 0.0]));
    }

    /// Lookup cost follows the entity's parent depth, not the node count.
    #[test]
    fn entity_lookup_work_does_not_grow_with_unrelated_nodes() {
        const LOOKUPS: u32 = 20_000;
        let time_lookups = |unrelated: u64| {
            let mut world = PresentationWorld::default();
            let mut ops: Vec<_> = (0..unrelated)
                .map(|index| RenderDiff::Create {
                    handle: RenderHandle::new(index + 1),
                    parent: None,
                    node: RenderNode::new(Geometry::Cube),
                })
                .collect();
            // The anchored entity sorts last, where a scan finds it latest.
            ops.push(RenderDiff::Create {
                handle: RenderHandle::new(unrelated + 1),
                parent: None,
                node: entity_node(42, 1.0),
            });
            world.apply(frame(ops)).unwrap();
            let started = std::time::Instant::now();
            for _ in 0..LOOKUPS {
                std::hint::black_box(world.entity_world_position(std::hint::black_box(42)));
            }
            started.elapsed()
        };
        let small = time_lookups(10);
        let large = time_lookups(20_000);
        println!(
            "{LOOKUPS} lookups: 10 unrelated nodes {small:?}, 20000 unrelated nodes {large:?}"
        );
        // A scan is about 2000 times slower here; the index stays within a
        // small factor (the map's log term and cache effects).
        assert!(
            large < small * 20,
            "lookups grew with unrelated nodes: {small:?} -> {large:?}"
        );
    }

    #[test]
    fn candidate_copies_collections_only_on_first_mutation() {
        let committed = PresentationWorld::default();
        let mut candidate = committed.clone();
        candidate.advance_elapsed(0.1);
        assert!(Arc::ptr_eq(&committed.retained.0, &candidate.retained.0));
        candidate
            .apply(frame(vec![RenderDiff::DefineStaticMesh {
                asset: static_mesh("mesh/one"),
            }]))
            .unwrap();
        assert!(!Arc::ptr_eq(&committed.retained.0, &candidate.retained.0));
        let retained = Arc::as_ptr(&candidate.retained.0);
        candidate
            .apply(frame(vec![RenderDiff::DefineStaticMesh {
                asset: static_mesh("mesh/two"),
            }]))
            .unwrap();
        assert_eq!(retained, Arc::as_ptr(&candidate.retained.0));
        assert!(!committed.retained.static_meshes.contains_key("mesh/one"));
    }

    #[test]
    fn static_mesh_release_requires_an_unused_live_asset_and_preserves_frozen_capture() {
        let mut world = PresentationWorld::default();
        let asset = static_mesh("mesh/frozen-capture");
        let handle = RenderHandle::new(41);
        world
            .apply(frame(vec![
                RenderDiff::DefineStaticMesh {
                    asset: asset.clone(),
                },
                RenderDiff::CreateStaticMeshInstance {
                    handle,
                    parent: None,
                    instance: StaticMeshInstanceDescriptor {
                        asset: asset.asset.clone(),
                        transform: Transform::IDENTITY,
                        visible: true,
                        material_overrides: Vec::new(),
                        metadata: RenderMetadata::default(),
                        layer: RenderLayer::Scene,
                        shadow_casting: Default::default(),
                    },
                },
            ]))
            .unwrap();
        let frozen_capture = world.capture_scene(handle).unwrap();
        assert!(frozen_capture
            .ops
            .iter()
            .any(|operation| matches!(operation, RenderDiff::DefineStaticMesh { asset } if asset.asset == "mesh/frozen-capture")));

        assert!(matches!(
            world.apply(frame(vec![RenderDiff::ReleaseStaticMesh {
                asset: asset.asset.clone(),
            }])),
            Err(PresentationWorldError::ReferencedResource(_))
        ));
        world
            .apply(frame(vec![RenderDiff::Destroy { handle }]))
            .unwrap();
        world
            .apply(frame(vec![RenderDiff::ReleaseStaticMesh {
                asset: asset.asset.clone(),
            }]))
            .unwrap();

        assert!(!world.snapshot().frame.ops.iter().any(
            |operation| matches!(operation, RenderDiff::DefineStaticMesh { asset } if asset.asset == "mesh/frozen-capture"),
        ));
        assert!(frozen_capture
            .ops
            .iter()
            .any(|operation| matches!(operation, RenderDiff::DefineStaticMesh { asset } if asset.asset == "mesh/frozen-capture")));
        assert!(matches!(
            world.apply(frame(vec![RenderDiff::ReleaseStaticMesh {
                asset: asset.asset.clone(),
            }])),
            Err(PresentationWorldError::UndefinedStaticMesh(_))
        ));
    }

    fn texture(id: &str) -> TextureDescriptor {
        TextureDescriptor {
            id: id.to_owned(),
            width: 1,
            height: 1,
            filter: TextureFilter::Nearest,
            wrap: TextureWrap::Clamp,
            content_hash: None,
            version: 1,
            payload: None,
            deferred: false,
        }
    }

    fn material(id: &str, texture: &str) -> RenderMaterialDescriptor {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "color": [1.0, 1.0, 1.0, 1.0],
            "texture": texture,
            "roughness": 0.5,
            "textureTint": [1.0, 1.0, 1.0, 1.0],
            "emissionColor": [0.0, 0.0, 0.0],
            "emissionIntensity": 0.0,
            "uvStrategy": "flat",
        }))
        .unwrap()
    }

    fn mesh_instance(
        handle: u64,
        parent: Option<u64>,
        asset: &str,
        overrides: &[&str],
    ) -> RenderDiff {
        RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(handle),
            parent: parent.map(RenderHandle::new),
            instance: StaticMeshInstanceDescriptor {
                asset: asset.to_owned(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: overrides
                    .iter()
                    .map(|material| MeshMaterialSlot {
                        slot: 0,
                        material: (*material).to_owned(),
                    })
                    .collect(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        }
    }

    fn group(handle: u64, parent: Option<u64>) -> RenderDiff {
        RenderDiff::Create {
            handle: RenderHandle::new(handle),
            parent: parent.map(RenderHandle::new),
            node: RenderNode::new(Geometry::Group),
        }
    }

    fn destroy(handle: u64) -> RenderDiff {
        RenderDiff::Destroy {
            handle: RenderHandle::new(handle),
        }
    }

    fn release_texture(id: &str) -> RenderDiff {
        RenderDiff::ReleaseTexture { id: id.to_owned() }
    }

    fn release_material(id: &str) -> RenderDiff {
        RenderDiff::ReleaseMaterial { id: id.to_owned() }
    }

    fn release_mesh(asset: &str) -> RenderDiff {
        RenderDiff::ReleaseStaticMesh {
            asset: asset.to_owned(),
        }
    }

    /// Applies `op` to a candidate, committing it only when it succeeds.
    fn try_apply(
        world: &mut PresentationWorld,
        op: RenderDiff,
    ) -> Result<(), PresentationWorldError> {
        let mut candidate = world.clone();
        candidate.apply(frame(vec![op]))?;
        *world = candidate;
        Ok(())
    }

    fn assert_indexes_match_nodes(world: &PresentationWorld) {
        assert_entity_index_matches_nodes(world);
        let mut children: BTreeMap<RenderHandle, BTreeSet<RenderHandle>> = BTreeMap::new();
        for (handle, node) in &world.retained.nodes {
            if let Some(parent) = node.parent {
                children.entry(parent).or_default().insert(*handle);
            }
        }
        assert_eq!(world.retained.children, children);
        let lights: BTreeSet<_> = world
            .retained
            .nodes
            .iter()
            .filter(|(_, node)| matches!(node.kind, NodeKind::Light(_)))
            .map(|(handle, _)| *handle)
            .collect();
        assert_eq!(world.retained.lights, lights);
    }

    #[test]
    fn a_resource_is_released_once_its_last_user_is_gone() {
        let referenced =
            |result| matches!(result, Err(PresentationWorldError::ReferencedResource(_)));
        let mut world = PresentationWorld::default();
        let mut mesh_two = static_mesh("mesh/two");
        mesh_two.material_slots[0].material = "material/plain".to_owned();
        world
            .apply(frame(vec![
                RenderDiff::DefineTexture {
                    texture: texture("texture/a"),
                },
                RenderDiff::DefineTexture {
                    texture: texture("texture/b"),
                },
                RenderDiff::DefineMaterial {
                    material: material("material/plain", "texture/a"),
                },
                RenderDiff::DefineMaterial {
                    material: material("material/override", "texture/b"),
                },
                RenderDiff::DefineStaticMesh {
                    asset: static_mesh("mesh/one"),
                },
                RenderDiff::DefineStaticMesh { asset: mesh_two },
                group(1, None),
                mesh_instance(2, Some(1), "mesh/one", &[]),
                mesh_instance(3, None, "mesh/one", &["material/override"]),
            ]))
            .unwrap();
        // Shared: the texture through a material, the material through a
        // mesh's slots, the mesh through two nodes.
        for op in [
            release_texture("texture/a"),
            release_material("material/plain"),
            release_mesh("mesh/one"),
            release_material("material/override"),
            release_texture("texture/b"),
        ] {
            assert!(referenced(try_apply(&mut world, op)));
        }
        // Destroying the group takes node 2; node 3 still uses the mesh.
        try_apply(&mut world, destroy(1)).unwrap();
        assert!(referenced(try_apply(&mut world, release_mesh("mesh/one"))));

        // Replacing node 3 lets go of its mesh and override material.
        try_apply(&mut world, mesh_instance(3, None, "mesh/two", &[])).unwrap();
        try_apply(&mut world, release_mesh("mesh/one")).unwrap();
        try_apply(&mut world, release_material("material/override")).unwrap();
        // Redefining a material moves its texture use.
        try_apply(
            &mut world,
            RenderDiff::DefineMaterial {
                material: material("material/plain", "texture/b"),
            },
        )
        .unwrap();
        try_apply(&mut world, release_texture("texture/a")).unwrap();
        assert!(referenced(try_apply(
            &mut world,
            release_texture("texture/b")
        )));
        assert!(referenced(try_apply(
            &mut world,
            release_material("material/plain")
        )));

        // The survivor still names what it was created with.
        let snapshot = world.snapshot().frame;
        assert!(snapshot.ops.iter().any(|op| matches!(op, RenderDiff::CreateStaticMeshInstance { handle, instance, .. } if handle.raw() == 3 && instance.asset == "mesh/two")));
        assert!(snapshot.ops.iter().any(|op| matches!(op, RenderDiff::DefineMaterial { material } if material.texture.as_deref() == Some("texture/b"))));

        for op in [
            destroy(3),
            release_mesh("mesh/two"),
            release_material("material/plain"),
            release_texture("texture/b"),
        ] {
            try_apply(&mut world, op).unwrap();
        }
        // Released once: a second release names nothing.
        assert!(matches!(
            try_apply(&mut world, release_texture("texture/b")),
            Err(PresentationWorldError::UndefinedResource(_))
        ));
        assert!(world.retained.users.iter().all(BTreeMap::is_empty));
        assert_indexes_match_nodes(&world);
    }

    #[test]
    fn destroy_takes_the_current_subtree_through_replacement_and_reparenting() {
        let mut world = PresentationWorld::default();
        world
            .apply(frame(vec![
                group(1, None),
                group(2, None),
                RenderDiff::Create {
                    handle: RenderHandle::new(3),
                    parent: Some(RenderHandle::new(1)),
                    node: entity_node(42, 1.0),
                },
                group(4, Some(3)),
                light(5, Some(4), 1.0),
                light(6, Some(2), 1.0),
            ]))
            .unwrap();
        assert_indexes_match_nodes(&world);

        // Created again under 2, node 3 is replaced: its old subtree goes
        // with it, as the renderer's does, and it moves to its new parent.
        world
            .apply(frame(vec![RenderDiff::Create {
                handle: RenderHandle::new(3),
                parent: Some(RenderHandle::new(2)),
                node: entity_node(42, 2.0),
            }]))
            .unwrap();
        assert_indexes_match_nodes(&world);
        let live = |world: &PresentationWorld| {
            world
                .retained
                .nodes
                .keys()
                .map(|handle| handle.raw())
                .collect::<Vec<_>>()
        };
        assert_eq!(live(&world), [1, 2, 3, 6]);
        // A light created again as a group is no longer a light.
        world
            .apply(frame(vec![group(4, Some(3)), group(6, Some(2))]))
            .unwrap();
        assert_indexes_match_nodes(&world);
        assert!(world.retained.lights.is_empty());

        // Its old parent's subtree no longer includes it.
        world.apply(frame(vec![destroy(1)])).unwrap();
        assert_eq!(live(&world), [2, 3, 4, 6]);
        assert_eq!(world.entity_world_position(42), Some([2.0, 0.0, 0.0]));
        assert_indexes_match_nodes(&world);

        world.apply(frame(vec![destroy(2)])).unwrap();
        assert!(world.retained.nodes.is_empty());
        assert_indexes_match_nodes(&world);
        assert!(world.retained.entity_nodes.is_empty());
    }

    #[test]
    fn a_ghost_capture_keeps_the_texture_bytes_it_rebuilds_from_until_it_goes() {
        use crate::{GhostPlateHandle, GhostPlateProjectionOp, PresentationOp, PresentationOpMeta};
        let mut world = PresentationWorld::default();
        world
            .apply(frame(vec![
                RenderDiff::DefineTexture {
                    texture: texture("texture/a"),
                },
                RenderDiff::DefineMaterial {
                    material: material("material/plain", "texture/a"),
                },
                RenderDiff::DefineStaticMesh {
                    asset: static_mesh("mesh/one"),
                },
                mesh_instance(7, None, "mesh/one", &[]),
            ]))
            .unwrap();
        let ghost = |op| {
            PresentationFrameDiff::from_ops(vec![PresentationOp::GhostPlate {
                meta: PresentationOpMeta::new(0),
                op,
            }])
        };
        let handle = GhostPlateHandle::new(3);
        let descriptor = crate::GhostPlateDescriptor {
            captured_scene: None,
            source: RenderHandle::new(7),
            placement: crate::GhostPlatePlacement {
                transform: Transform::IDENTITY,
                width: 2.0,
                height: 3.0,
            },
            capture: crate::GhostPlateCaptureSettings {
                resolution: 128,
                azimuth_degrees: 0.0,
                elevation_degrees: 12.0,
                near: 0.1,
                far: 20.0,
                field_of_view_degrees: 35.0,
                lighting: crate::GhostPlateCaptureLighting {
                    mode: crate::GhostPlateCaptureLightingMode::Isolated,
                    ambient_color: [1.0; 3],
                    ambient_intensity: 1.0,
                    key_direction: [1.0; 3],
                    key_color: [1.0; 3],
                    key_intensity: 1.0,
                    fill_direction: [-1.0, 1.0, 1.0],
                    fill_color: [1.0; 3],
                    fill_intensity: 1.0,
                },
            },
            config: crate::GhostPlateConfig {
                depth_retention: 0.15,
                anchor_policy: crate::GhostPlateAnchorPolicy::BoundsCenter,
                anchor_value: 0.5,
                plate_mapping: crate::GhostPlateMapping::PlateLocked,
                shell_mode: crate::GhostPlateShellMode::WholeMesh,
                shell_depth_epsilon: 0.12,
                sector_count: 8,
                sector_hysteresis_degrees: 3.0,
            },
        };
        world
            .apply_presentation(ghost(GhostPlateProjectionOp::Create { handle, descriptor }))
            .unwrap();
        // The captured source goes; its mesh and material are no longer used
        // live, and the capture carries their definitions whole.
        try_apply(&mut world, destroy(7)).unwrap();
        try_apply(&mut world, release_mesh("mesh/one")).unwrap();
        try_apply(&mut world, release_material("material/plain")).unwrap();
        // Building the plate again reads the texture's bytes.
        assert!(matches!(
            try_apply(&mut world, release_texture("texture/a")),
            Err(PresentationWorldError::ReferencedResource(_))
        ));
        world
            .apply_presentation(ghost(GhostPlateProjectionOp::Destroy { handle }))
            .unwrap();
        try_apply(&mut world, release_texture("texture/a")).unwrap();
        assert!(world.retained.users.iter().all(BTreeMap::is_empty));
    }

    fn light(handle: u64, parent: Option<u64>, intensity: f32) -> RenderDiff {
        RenderDiff::CreateLight {
            handle: RenderHandle::new(handle),
            parent: parent.map(RenderHandle::new),
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        }
    }

    fn sprite(handle: u64, parent: Option<u64>, atlas: &str, normal: Option<&str>) -> RenderDiff {
        RenderDiff::CreateSprite {
            handle: RenderHandle::new(handle),
            parent: parent.map(RenderHandle::new),
            sprite: SpriteInstanceDescriptor {
                asset: atlas.to_owned(),
                frame: 0,
                pivot: [0.5, 0.5],
                size: [1.0, 1.0],
                size_mode: SpriteSizeMode::World,
                billboard: BillboardMode::Spherical,
                tint: [1.0; 4],
                render_order: 0,
                depth: SpriteDepthPolicy::Default,
                layer: RenderLayer::Scene,
                viewport_placement: None,
                shading: SpriteShading::Unlit,
                material: SpriteMaterialDescriptor {
                    normal_texture: normal.map(str::to_owned),
                    ..SpriteMaterialDescriptor::default()
                },
                visible: true,
                transform: Transform::IDENTITY,
                attachment: SpriteAttachment::default(),
                metadata: RenderMetadata::default(),
            },
        }
    }

    fn atlas(id: &str, texture: &str) -> RenderDiff {
        RenderDiff::DefineSpriteAtlas {
            atlas: SpriteAtlasDescriptor {
                id: id.to_owned(),
                texture: texture.to_owned(),
                frames: vec![SpriteFrameRect {
                    frame: 0,
                    uv_min: [0.0, 0.0],
                    uv_max: [1.0, 1.0],
                    size: None,
                }],
            },
        }
    }

    /// Subtree 1 (a mesh with an override material and a normal-mapped
    /// sprite) under a drawn primitive 100 and mesh 101, beside lights at
    /// the root and under an unrelated mesh, a sky, and `unrelated` nodes
    /// with their own meshes, materials, atlases and textures.
    fn capture_world(unrelated: u64) -> PresentationWorld {
        let mut ops = vec![
            "texture/a",
            "texture/override",
            "texture/normal",
            "texture/atlas",
            "texture/sky",
            "texture/blend",
            "texture/unrelated",
            "texture/unrelated-atlas",
        ]
        .into_iter()
        .map(|id| RenderDiff::DefineTexture {
            texture: texture(id),
        })
        .collect::<Vec<_>>();
        ops.extend([
            RenderDiff::DefineShader {
                shader: ShaderDescriptor {
                    id: "shader/unused".to_owned(),
                    path: "shaders/unused.wgsl".to_owned(),
                    source: String::new(),
                    keywords: Vec::new(),
                },
            },
            RenderDiff::DefineMaterial {
                material: material("material/plain", "texture/a"),
            },
            RenderDiff::DefineMaterial {
                material: material("material/override", "texture/override"),
            },
            RenderDiff::DefineMaterial {
                material: material("material/unrelated", "texture/unrelated"),
            },
            RenderDiff::DefineStaticMesh {
                asset: static_mesh("mesh/one"),
            },
            RenderDiff::DefineStaticMesh {
                asset: static_mesh("mesh/unrelated"),
            },
            atlas("sprite/atlas", "texture/atlas"),
            atlas("sprite/unrelated", "texture/unrelated-atlas"),
            RenderDiff::SetSkyBackground {
                background: Some(SkyBackgroundDescriptor {
                    texture: "texture/sky".to_owned(),
                    blend: Some(SkyBackgroundBlend {
                        texture: "texture/blend".to_owned(),
                        amount: 0.5,
                    }),
                }),
            },
            RenderDiff::Create {
                handle: RenderHandle::new(100),
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            },
            RenderDiff::Update {
                handle: RenderHandle::new(100),
                material: Some(Material::DEFAULT),
                transform: Some(Transform {
                    translation: [3.0, 0.0, 0.0],
                    ..Transform::IDENTITY
                }),
                visible: None,
                metadata: None,
            },
            mesh_instance(101, Some(100), "mesh/unrelated", &["material/unrelated"]),
            group(1, Some(101)),
            mesh_instance(2, Some(1), "mesh/one", &["material/override"]),
            sprite(3, Some(1), "sprite/atlas", Some("texture/normal")),
            light(10, None, 0.5),
            mesh_instance(102, None, "mesh/unrelated", &["material/unrelated"]),
            light(11, Some(102), 0.25),
        ]);
        let first = 1_000;
        for index in 0..unrelated {
            let handle = first + index;
            ops.push(match index % 3 {
                0 => RenderDiff::Create {
                    handle: RenderHandle::new(handle),
                    parent: None,
                    node: RenderNode::new(Geometry::Cube),
                },
                1 => mesh_instance(handle, Some(handle - 1), "mesh/unrelated", &[]),
                _ => sprite(handle, Some(handle - 2), "sprite/unrelated", None),
            });
        }
        let mut world = PresentationWorld::default();
        world.apply(frame(ops)).unwrap();
        // Lights that have gone, replaced or with their parent, are not
        // captured.
        world
            .apply(frame(vec![light(12, None, 1.0), group(103, None)]))
            .unwrap();
        world
            .apply(frame(vec![light(13, Some(103), 1.0), group(12, None)]))
            .unwrap();
        world.apply(frame(vec![destroy(103)])).unwrap();
        world
    }

    #[test]
    fn a_capture_takes_its_subtree_lights_and_the_resources_they_draw_with() {
        let world = capture_world(300);
        let definitions = |captured: &RenderFrameDiff| {
            captured
                .ops
                .iter()
                .filter_map(|op| match op {
                    RenderDiff::DefineTexture { texture } => Some(texture.id.clone()),
                    RenderDiff::DefineShader { shader } => Some(shader.id.clone()),
                    RenderDiff::DefineMaterial { material } => Some(material.id.clone()),
                    RenderDiff::DefineSpriteAtlas { atlas } => Some(atlas.id.clone()),
                    RenderDiff::DefineStaticMesh { asset } => Some(asset.asset.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let nodes = |captured: &RenderFrameDiff| {
            captured
                .ops
                .iter()
                .filter_map(|op| match op {
                    RenderDiff::Create { handle, node, .. } => {
                        Some((handle.raw(), format!("{:?}", node.geometry)))
                    }
                    RenderDiff::CreateStaticMeshInstance { handle, .. } => {
                        Some((handle.raw(), "mesh".to_owned()))
                    }
                    RenderDiff::CreateSprite { handle, .. } => {
                        Some((handle.raw(), "sprite".to_owned()))
                    }
                    RenderDiff::CreateLight { handle, .. } => {
                        Some((handle.raw(), "light".to_owned()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let captured = world
            .capture_output_scene(RenderHandle::new(1), false)
            .unwrap();
        assert_eq!(
            definitions(&captured),
            [
                "texture/a",
                "texture/atlas",
                "texture/normal",
                "texture/override",
                "shader/unused",
                "material/override",
                "material/plain",
                "sprite/atlas",
                "mesh/one",
            ]
        );
        // Ancestors of the subtree and of the lights are only groups.
        let group = || "Group".to_owned();
        assert_eq!(
            nodes(&captured),
            [
                (100, group()),
                (101, group()),
                (1, group()),
                (2, "mesh".to_owned()),
                (3, "sprite".to_owned()),
                (10, "light".to_owned()),
                (102, group()),
                (11, "light".to_owned()),
            ]
        );
        assert!(captured.ops.iter().any(|op| matches!(op,
            RenderDiff::Create { handle, node, .. }
                if handle.raw() == 100 && node.transform.translation == [3.0, 0.0, 0.0])));
        assert!(!captured
            .ops
            .iter()
            .any(|op| matches!(op, RenderDiff::Update { .. })));
        assert!(captured
            .ops
            .contains(&RenderDiff::SetSkyBackground { background: None }));

        // With its background, the capture keeps the sky and its textures.
        let backed = world
            .capture_output_scene(RenderHandle::new(1), true)
            .unwrap();
        let mut expected = definitions(&captured);
        expected.splice(2..2, ["texture/blend".to_owned()]);
        expected.splice(5..5, ["texture/sky".to_owned()]);
        assert_eq!(definitions(&backed), expected);
        assert_eq!(nodes(&backed), nodes(&captured));
        assert!(backed.ops.iter().any(|op| matches!(op,
            RenderDiff::SetSkyBackground { background: Some(sky) } if sky.texture == "texture/sky")));
    }

    /// A capture visits its subtree, the lights and the resources they
    /// name, not every retained node.
    #[test]
    fn capture_work_does_not_grow_with_unrelated_nodes() {
        const ROUNDS: u32 = 200;
        let time_captures = |unrelated: u64| {
            let world = capture_world(unrelated);
            let started = std::time::Instant::now();
            for _ in 0..ROUNDS {
                std::hint::black_box(
                    world
                        .capture_output_scene(RenderHandle::new(1), false)
                        .unwrap(),
                );
            }
            started.elapsed()
        };
        let small = time_captures(10);
        let large = time_captures(5_000);
        println!("{ROUNDS} captures: 10 unrelated nodes {small:?}, 5000 unrelated nodes {large:?}");
        // Copying the world to filter it is about a hundred times slower
        // here; building the capture from its subtree stays within a small
        // factor.
        assert!(
            large < small * 20,
            "capture grew with unrelated nodes: {small:?} -> {large:?}"
        );
    }

    /// Destroying a small subtree and releasing its mesh visits that subtree
    /// and the mesh's users, not every retained node.
    #[test]
    fn destroy_and_release_work_does_not_grow_with_unrelated_nodes() {
        const ROUNDS: u64 = 1_000;
        let time_rounds = |unrelated: u64| {
            let mut world = PresentationWorld::default();
            let mut ops = vec![
                RenderDiff::DefineMaterial {
                    material: material("material/plain", "texture/a"),
                },
                RenderDiff::DefineTexture {
                    texture: texture("texture/a"),
                },
            ];
            ops.extend((0..unrelated).map(|index| RenderDiff::Create {
                handle: RenderHandle::new(index + 1),
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            }));
            world.apply(frame(ops)).unwrap();
            let base = unrelated + 1;
            let started = std::time::Instant::now();
            for round in 0..ROUNDS {
                let root = base + round * 3;
                world
                    .apply(frame(vec![
                        RenderDiff::DefineStaticMesh {
                            asset: static_mesh("mesh/round"),
                        },
                        group(root, None),
                        mesh_instance(root + 1, Some(root), "mesh/round", &[]),
                        group(root + 2, Some(root + 1)),
                    ]))
                    .unwrap();
                world
                    .apply(frame(vec![destroy(root), release_mesh("mesh/round")]))
                    .unwrap();
            }
            assert_eq!(world.retained.nodes.len() as u64, unrelated);
            started.elapsed()
        };
        let small = time_rounds(10);
        let large = time_rounds(20_000);
        println!("{ROUNDS} destroy and release rounds: 10 unrelated nodes {small:?}, 20000 unrelated nodes {large:?}");
        // A scan of every node per destroy and release is several hundred
        // times slower here; the indexes stay within a small factor.
        assert!(
            large < small * 20,
            "destroy and release grew with unrelated nodes: {small:?} -> {large:?}"
        );
    }

    #[test]
    fn baseline_keeps_current_identity_and_hierarchy_after_churn() {
        let mut world = PresentationWorld::default();
        let parent = RenderHandle::new(90);
        let child = RenderHandle::new(4);
        world
            .apply(frame(vec![
                RenderDiff::Create {
                    handle: parent,
                    parent: None,
                    node: RenderNode::new(Geometry::Group),
                },
                RenderDiff::Create {
                    handle: child,
                    parent: Some(parent),
                    node: RenderNode::new(Geometry::Cube),
                },
            ]))
            .unwrap();
        let transform = Transform {
            translation: [3.0, 2.0, 1.0],
            ..Transform::IDENTITY
        };
        world
            .apply(frame(vec![RenderDiff::Update {
                handle: child,
                transform: Some(transform),
                visible: Some(false),
                material: None,
                metadata: None,
            }]))
            .unwrap();
        let before = world.clone();
        let snapshot = world.snapshot();
        assert_eq!(world, before, "snapshot cannot advance active state");
        assert_eq!(snapshot.revision, 2);
        assert!(snapshot.frame.publication.is_none());
        assert!(
            matches!(&snapshot.frame.ops[1], RenderDiff::Create { handle, .. } if *handle == parent)
        );
        assert!(
            matches!(&snapshot.frame.ops[2], RenderDiff::Create { handle, parent: Some(p), node }
            if *handle == child && *p == parent && node.transform == transform && !node.visible)
        );
        let mut reconstructed = PresentationWorld::default();
        reconstructed.apply(snapshot.frame.clone()).unwrap();
        assert_eq!(reconstructed.snapshot().frame, snapshot.frame);

        let delta = world
            .apply(frame(vec![RenderDiff::Destroy { handle: parent }]))
            .unwrap();
        assert_eq!(delta.publication.unwrap().base_revision, snapshot.revision);
        reconstructed
            .apply(frame(vec![RenderDiff::Destroy { handle: parent }]))
            .unwrap();
        assert_eq!(reconstructed.snapshot().frame, world.snapshot().frame);
        assert!(
            world.retained.nodes.is_empty(),
            "parent destruction removes retained descendants"
        );
    }

    #[test]
    fn graphics_and_effects_share_one_reconstructible_frontier() {
        use crate::{
            AudioBus, AudioBusControl, AudioProjectionOp, PresentationOp, PresentationOpMeta,
        };
        let mut world = PresentationWorld::default();
        let graphics = world
            .apply(frame(vec![RenderDiff::Create {
                handle: RenderHandle::new(1),
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            }]))
            .unwrap();
        let retained = PresentationFrameDiff::from_ops(vec![PresentationOp::Audio {
            meta: PresentationOpMeta::new(0),
            op: AudioProjectionOp::BusControl {
                bus: AudioBus::Sfx,
                control: AudioBusControl::SetMuted { muted: true },
            },
        }]);
        let effect_delta = world.apply_presentation(retained.clone()).unwrap();
        assert_eq!(
            effect_delta.publication.as_ref().unwrap().base_revision,
            graphics.publication.unwrap().revision
        );
        assert_eq!(
            world.with_retained_captures(vec![retained.clone()]),
            vec![retained]
        );
        assert_eq!(world.snapshot().revision, 2);
        let next = world
            .apply(frame(vec![RenderDiff::Destroy {
                handle: RenderHandle::new(1),
            }]))
            .unwrap();
        assert_eq!(next.publication.unwrap().base_revision, 2);
    }

    #[test]
    fn failed_change_preserves_world_and_revision() {
        let world = PresentationWorld::default();
        let mut candidate = world.clone();
        let before = world.snapshot();
        let result = candidate.apply(frame(vec![
            RenderDiff::Create {
                handle: RenderHandle::new(1),
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            },
            RenderDiff::Destroy {
                handle: RenderHandle::new(999),
            },
        ]));
        assert!(matches!(
            result,
            Err(PresentationWorldError::UnknownNode(_))
        ));
        assert_eq!(world.snapshot(), before);
    }

    #[test]
    fn background_color_and_sky_clear_replace_one_retained_background() {
        let mut world = PresentationWorld::default();
        world
            .apply(frame(vec![RenderDiff::SetBackgroundColor {
                color: [0.0, 0.0, 0.0, 1.0],
            }]))
            .unwrap();
        assert!(matches!(
            world.snapshot().frame.ops.as_slice(),
            [RenderDiff::SetBackgroundColor { color }] if *color == [0.0, 0.0, 0.0, 1.0]
        ));
        world
            .apply(frame(vec![RenderDiff::SetSkyBackground {
                background: None,
            }]))
            .unwrap();
        assert!(matches!(
            world.snapshot().frame.ops.as_slice(),
            [RenderDiff::SetSkyBackground { background: None }]
        ));
    }
}

#[cfg(test)]
mod joint_attachment_tests {
    use super::*;
    #[test]
    fn joint_relation_survives_baselines_rejects_missing_joint_and_releases_with_parent() {
        let body = RenderHandle::new(8654);
        let child = RenderHandle::new(8655);
        let asset = AnimatedMeshAsset {
            asset: "mesh-animation/body".into(),
            runtime_format: AnimatedMeshRuntimeFormat::Glb,
            content_hash: None,
            clips: vec![],
            clip_packs: vec![],
            default_clip: None,
            embedded_material_slots: vec![],
            material_slots: vec![],
            bounds: MeshBoundsDescriptor {
                min: [0.0; 3],
                max: [1.0; 3],
            },
            rig: Some(AnimationRigSignature {
                joints: vec![AnimationRigJoint {
                    id: "Hand".into(),
                    parent: None,
                }],
                bind_rest_hash: format!("sha256:{}", "a".repeat(64)),
                bind_rest_convention: AnimationBindRestConvention::LocalMatrixV1,
                root_convention: AnimationRootConvention::InPlace,
                root_joint_id: "Hand".into(),
                structural_root_ids: vec!["Hand".into()],
                designated_motion_root_ids: vec![],
                authored_pose_translation_joint_ids: vec![],
            }),
            deferred: false,
        };
        let mut world = PresentationWorld::default();
        let initial = RenderFrameDiff::from_ops(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            RenderDiff::CreateAnimatedMeshInstance {
                handle: body,
                parent: None,
                instance: AnimatedMeshInstanceDescriptor {
                    splat: Default::default(),
                    splat_groups: Vec::new(),
                    instance_parameter: [0.0; 4],
                    playback_fade: None,
                    asset: asset.asset.clone(),
                    transform: Transform::IDENTITY,
                    material_overrides: vec![],
                    playback: None,
                    visible: true,
                    metadata: RenderMetadata::default(),
                    inspection: AnimatedMeshInspection::default(),
                    layer: RenderLayer::Scene,
                    shadow_casting: Default::default(),
                },
            },
            RenderDiff::Create {
                handle: child,
                parent: Some(body),
                node: RenderNode::new(Geometry::Cube),
            },
            RenderDiff::SetParentJoint {
                handle: child,
                joint: Some("Hand".into()),
            },
        ]);
        world.apply(initial.clone()).unwrap();
        let baseline = world.snapshot();
        assert!(baseline.frame.ops.iter().any(|op| matches!(op, RenderDiff::SetParentJoint { handle, joint: Some(joint) } if *handle == child && joint == "Hand")));
        let mut restored = PresentationWorld::default();
        restored.apply(baseline.frame.clone()).unwrap();
        let revision = world.revision();
        let repeated = RenderFrameDiff::from_ops(vec![RenderDiff::SetParentJoint {
            handle: child,
            joint: Some("Hand".into()),
        }]);
        assert!(world.apply(repeated.clone()).unwrap().ops.is_empty());
        let bad = RenderFrameDiff::from_ops(vec![RenderDiff::SetParentJoint {
            handle: child,
            joint: Some("MissingHand".into()),
        }]);
        assert!(world
            .apply(bad.clone())
            .unwrap_err()
            .to_string()
            .contains("MissingHand"));
        assert_eq!(world.revision(), revision);
        world
            .apply(RenderFrameDiff::from_ops(vec![
                RenderDiff::Destroy { handle: body },
                RenderDiff::ReleaseAnimatedMesh { asset: asset.asset },
            ]))
            .unwrap();
        assert!(!world
            .snapshot()
            .frame
            .ops
            .iter()
            .any(|op| matches!(op, RenderDiff::SetParentJoint { .. })));
    }

    #[test]
    fn a_morph_focus_is_retained_once_and_replayed_after_its_node() {
        let root = RenderHandle::new(7);
        let mut world = PresentationWorld::default();
        let focus = |focus| {
            RenderFrameDiff::from_ops(vec![RenderDiff::SetMorphFocus {
                handle: root,
                focus,
            }])
        };
        world
            .apply(RenderFrameDiff::from_ops(vec![RenderDiff::Create {
                handle: root,
                parent: None,
                node: RenderNode::new(Geometry::Group),
            }]))
            .unwrap();
        assert_eq!(world.apply(focus(Some([3.0, -4.0]))).unwrap().ops.len(), 1);
        assert!(world
            .apply(focus(Some([3.0, -4.0])))
            .unwrap()
            .ops
            .is_empty());
        let ops = world.snapshot().frame.ops;
        let created = ops
            .iter()
            .position(|op| matches!(op, RenderDiff::Create { handle, .. } if *handle == root))
            .unwrap();
        let focused = ops
            .iter()
            .position(|op| {
                matches!(op, RenderDiff::SetMorphFocus { handle, focus: Some([x, z]) }
                    if *handle == root && *x == 3.0 && *z == -4.0)
            })
            .unwrap();
        assert!(created < focused);
        world.apply(focus(None)).unwrap();
        assert!(!world
            .snapshot()
            .frame
            .ops
            .iter()
            .any(|op| matches!(op, RenderDiff::SetMorphFocus { .. })));
    }
}
