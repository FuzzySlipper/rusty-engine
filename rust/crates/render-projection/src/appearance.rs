//! Appearance values, the resource catalog, and the render operations the
//! retained runtime projector emits for them.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use render_model::{
    AnimatedMeshAsset, AnimatedMeshInstanceDescriptor, Geometry, LightDescriptor, Material,
    MaterialInstanceParameters, MeshMaterialSlot, MeshPayloadDescriptor, PartsRigAsset,
    PartsRigInstanceDescriptor, RenderDiff, RenderHandle, RenderLayer, RenderMaterialDescriptor,
    RenderMetadata, RenderNode, ShaderDescriptor, ShadowCasting, SpriteAtlasDescriptor,
    SpriteBatchDescriptor, SpriteInstanceDescriptor, StaticMeshAsset, StaticMeshInstanceDescriptor,
    TextureDescriptor, Transform,
};

use crate::{CatalogEntry, ResourceList};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
// Appearance values are low-volume authored candidates. Keeping the complete
// sprite descriptor inline preserves the existing direct composition API and
// avoids a mandatory heap allocation in every unlit/default sprite.
#[allow(clippy::large_enum_variant)]
pub enum Appearance {
    Primitive {
        geometry: Geometry,
        material: Material,
    },
    StaticMesh {
        asset: String,
        material_overrides: Vec<MeshMaterialSlot>,
        /// Per material slot values over the slot's material (base colour,
        /// texture tint, emission). A change updates the instance in place.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        material_parameters: BTreeMap<u16, MaterialInstanceParameters>,
        /// What the instance draws in place of the asset's geometry, with the
        /// asset's slots: a deformed mesh. A change replaces the instance's
        /// payload in place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deformed: Option<Arc<MeshPayloadDescriptor>>,
    },
    AnimatedMesh {
        #[serde(default)]
        inspection: render_model::AnimatedMeshInspection,
        #[serde(
            default,
            skip_serializing_if = "render_model::SplatAppearance::is_default"
        )]
        splat: render_model::SplatAppearance,
        asset: String,
        material_overrides: Vec<MeshMaterialSlot>,
        /// Per embedded material slot values over the slot's material. A
        /// change updates the instance in place.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        material_parameters: BTreeMap<u16, MaterialInstanceParameters>,
    },
    Sprite {
        sprite: SpriteInstanceDescriptor,
    },
    /// Many sprites from one atlas shown as one object.
    SpriteBatch {
        batch: SpriteBatchDescriptor,
    },
    /// A parts rig the Engine poses, drawn on one plane facing the camera.
    PartsRig {
        rig: PartsRigInstanceDescriptor,
    },
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceResources {
    #[serde(default)]
    pub materials: ResourceList<RenderMaterialDescriptor>,
    #[serde(default)]
    pub textures: ResourceList<TextureDescriptor>,
    /// Product shaders the materials name.
    #[serde(default)]
    pub shaders: ResourceList<ShaderDescriptor>,
    #[serde(default)]
    pub sprite_atlases: ResourceList<SpriteAtlasDescriptor>,
    /// Admitted mesh bodies are immutable and shared; cloning a catalog
    /// copies pointers, not vertex data.
    #[serde(default)]
    pub static_meshes: ResourceList<Arc<StaticMeshAsset>>,
    #[serde(default)]
    pub animated_meshes: ResourceList<Arc<AnimatedMeshAsset>>,
    /// Parts rigs' drawings, shared as mesh bodies are.
    #[serde(default)]
    pub parts_rigs: ResourceList<Arc<PartsRigAsset>>,
}

/// What changed in the catalog since the last projection: each changed id,
/// in id order per kind, with whether the projection held it before.
pub(crate) struct ResourceUpdate {
    materials: Vec<(String, bool)>,
    textures: Vec<(String, bool)>,
    shaders: Vec<(String, bool)>,
    sprite_atlases: Vec<(String, bool)>,
    static_meshes: Vec<(String, bool)>,
    animated_meshes: Vec<(String, bool)>,
    parts_rigs: Vec<(String, bool)>,
}

impl AppearanceResources {
    /// Every entry counts as changed, for a projection that holds none.
    pub(crate) fn mark_new(&mut self) {
        self.materials.mark_new();
        self.textures.mark_new();
        self.shaders.mark_new();
        self.sprite_atlases.mark_new();
        self.static_meshes.mark_new();
        self.animated_meshes.mark_new();
        self.parts_rigs.mark_new();
    }

    /// What changed since the last projection, which holds it from here on.
    /// Entries were validated when the services admitted them; a shared mesh
    /// body is not compared or scanned.
    pub(crate) fn take_changes(&mut self) -> ResourceUpdate {
        ResourceUpdate {
            materials: self.materials.take_changes(|a, b| a == b),
            textures: self.textures.take_changes(|a, b| a == b),
            shaders: self.shaders.take_changes(|a, b| a == b),
            sprite_atlases: self.sprite_atlases.take_changes(|a, b| a == b),
            static_meshes: self.static_meshes.take_changes(unchanged),
            animated_meshes: self.animated_meshes.take_changes(unchanged),
            parts_rigs: self.parts_rigs.take_changes(unchanged),
        }
    }
}

impl ResourceUpdate {
    /// Meshes whose definition changed while staying retained: their
    /// instances are created again.
    pub(crate) fn redefined_static_meshes(
        &self,
        resources: &AppearanceResources,
    ) -> BTreeSet<String> {
        redefined(&self.static_meshes, &resources.static_meshes)
    }

    pub(crate) fn redefined_animated_meshes(
        &self,
        resources: &AppearanceResources,
    ) -> BTreeSet<String> {
        redefined(&self.animated_meshes, &resources.animated_meshes)
    }
}

fn redefined<T: CatalogEntry + Clone>(
    changed: &[(String, bool)],
    list: &ResourceList<T>,
) -> BTreeSet<String> {
    changed
        .iter()
        .filter(|(id, held)| *held && list.contains(id))
        .map(|(id, _)| id.clone())
        .collect()
}

/// Notes each changed entry's reference that names nothing, which is drawn
/// with the renderer's fallback. The services warn of a resource released
/// while something still names it.
pub(crate) fn check_references(
    update: &ResourceUpdate,
    retained: &AppearanceResources,
    missing: &mut Vec<MissingReference>,
) {
    let mut texture = |owner: &str, texture: &str| {
        if !retained.textures.contains(texture) {
            missing.push(MissingReference::Texture {
                owner: owner.to_owned(),
                texture: texture.to_owned(),
            });
        }
    };
    for (id, _) in &update.materials {
        if let Some(name) = retained
            .materials
            .get(id)
            .and_then(|material| material.texture.as_ref())
        {
            texture(id, name);
        }
    }
    for (id, _) in &update.sprite_atlases {
        if let Some(atlas) = retained.sprite_atlases.get(id) {
            texture(id, &atlas.texture);
        }
    }
    for (id, _) in &update.parts_rigs {
        for page in retained
            .parts_rigs
            .get(id)
            .into_iter()
            .flat_map(|rig| &rig.pages)
        {
            texture(id, &page.texture);
        }
    }
    for (id, _) in &update.static_meshes {
        if let Some(mesh) = retained.static_meshes.get(id) {
            note_material_references(
                &mesh.asset,
                &mesh.material_slots,
                &retained.materials,
                missing,
            );
        }
    }
    for (id, _) in &update.animated_meshes {
        if let Some(mesh) = retained.animated_meshes.get(id) {
            note_material_references(
                &mesh.asset,
                &mesh.material_slots,
                &retained.materials,
                missing,
            );
        }
    }
}

fn note_material_references(
    owner: &str,
    slots: &[MeshMaterialSlot],
    materials: &ResourceList<RenderMaterialDescriptor>,
    missing: &mut Vec<MissingReference>,
) {
    missing.extend(
        slots
            .iter()
            .filter(|slot| !materials.contains(&slot.material))
            .map(|slot| MissingReference::Material {
                owner: owner.to_owned(),
                material: slot.material.clone(),
            }),
    );
}

/// The renderer-facing values of one retained object.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NodeValues<'a> {
    pub(crate) appearance: &'a Appearance,
    pub(crate) transform: Transform,
    pub(crate) visible: bool,
    pub(crate) layer: RenderLayer,
    pub(crate) shadow_casting: ShadowCasting,
}

/// Notes an appearance's resources that are not retained: its mesh, atlas
/// or rig, and the materials its overrides name. Its values were validated
/// where the services admitted them.
pub(crate) fn note_appearance_references(
    id: u64,
    appearance: &Appearance,
    resources: &AppearanceResources,
    missing: &mut Vec<MissingReference>,
) {
    let mut resource = |kind: ResourceKind, asset: &str, held: bool| {
        if !held {
            missing.push(MissingReference::Resource {
                object: id,
                kind,
                asset: asset.to_owned(),
            });
        }
    };
    match appearance {
        Appearance::Primitive { .. } => {}
        Appearance::StaticMesh {
            asset,
            material_overrides,
            ..
        } => {
            resource(
                ResourceKind::StaticMesh,
                asset,
                resources.static_meshes.contains(asset),
            );
            note_material_references(asset, material_overrides, &resources.materials, missing);
        }
        Appearance::AnimatedMesh {
            asset,
            material_overrides,
            ..
        } => {
            resource(
                ResourceKind::AnimatedMesh,
                asset,
                resources.animated_meshes.contains(asset),
            );
            note_material_references(asset, material_overrides, &resources.materials, missing);
        }
        Appearance::Sprite {
            sprite: SpriteInstanceDescriptor { asset, .. },
        }
        | Appearance::SpriteBatch {
            batch:
                SpriteBatchDescriptor {
                    sprite: SpriteInstanceDescriptor { asset, .. },
                    ..
                },
        } => resource(
            ResourceKind::SpriteAtlas,
            asset,
            resources.sprite_atlases.contains(asset),
        ),
        Appearance::PartsRig { rig } => {
            for view in &rig.views {
                resource(
                    ResourceKind::PartsRig,
                    &view.asset,
                    resources.parts_rigs.contains(&view.asset),
                );
            }
        }
    }
}

/// The definitions and releases that take the renderer to `retained`
/// after `update`: definitions by kind (each kind in id order), then
/// releases with dependents before their sources.
pub(crate) fn resource_diffs(
    update: &ResourceUpdate,
    retained: &AppearanceResources,
) -> Vec<RenderDiff> {
    let mut operations = Vec::new();
    for (id, _) in &update.textures {
        if let Some(texture) = retained.textures.get(id) {
            operations.push(RenderDiff::DefineTexture {
                texture: texture.clone(),
            });
        }
    }
    for (id, _) in &update.shaders {
        if let Some(shader) = retained.shaders.get(id) {
            operations.push(RenderDiff::DefineShader {
                shader: shader.clone(),
            });
        }
    }
    for (id, _) in &update.materials {
        if let Some(material) = retained.materials.get(id) {
            operations.push(RenderDiff::DefineMaterial {
                material: material.clone(),
            });
        }
    }
    for (id, _) in &update.sprite_atlases {
        if let Some(atlas) = retained.sprite_atlases.get(id) {
            operations.push(RenderDiff::DefineSpriteAtlas {
                atlas: atlas.clone(),
            });
        }
    }
    for (id, _) in &update.static_meshes {
        if let Some(mesh) = retained.static_meshes.get(id) {
            operations.push(RenderDiff::DefineStaticMesh {
                asset: StaticMeshAsset::clone(mesh),
            });
        }
    }
    for (id, _) in &update.animated_meshes {
        if let Some(mesh) = retained.animated_meshes.get(id) {
            operations.push(RenderDiff::DefineAnimatedMesh {
                asset: AnimatedMeshAsset::clone(mesh),
            });
        }
    }
    for (id, _) in &update.parts_rigs {
        if let Some(rig) = retained.parts_rigs.get(id) {
            operations.push(RenderDiff::DefinePartsRig {
                asset: PartsRigAsset::clone(rig),
            });
        }
    }
    // Replacements may stop referring to a removed dependency. Install them
    // before releasing old definitions, then retire dependents before sources.
    fn released<'a, T: CatalogEntry + Clone>(
        changed: &'a [(String, bool)],
        list: &'a ResourceList<T>,
    ) -> impl Iterator<Item = String> + 'a {
        changed
            .iter()
            .filter(|(id, held)| *held && !list.contains(id))
            .map(|(id, _)| id.clone())
    }
    operations.extend(
        released(&update.static_meshes, &retained.static_meshes)
            .map(|asset| RenderDiff::ReleaseStaticMesh { asset }),
    );
    operations.extend(
        released(&update.animated_meshes, &retained.animated_meshes)
            .map(|asset| RenderDiff::ReleaseAnimatedMesh { asset }),
    );
    operations.extend(
        released(&update.sprite_atlases, &retained.sprite_atlases)
            .map(|id| RenderDiff::ReleaseSpriteAtlas { id }),
    );
    operations.extend(
        released(&update.parts_rigs, &retained.parts_rigs)
            .map(|asset| RenderDiff::ReleasePartsRig { asset }),
    );
    operations.extend(
        released(&update.materials, &retained.materials)
            .map(|id| RenderDiff::ReleaseMaterial { id }),
    );
    operations.extend(
        released(&update.textures, &retained.textures).map(|id| RenderDiff::ReleaseTexture { id }),
    );
    operations.extend(
        released(&update.shaders, &retained.shaders).map(|id| RenderDiff::ReleaseShader { id }),
    );
    operations
}

fn unchanged<T: PartialEq>(previous: &Arc<T>, next: &Arc<T>) -> bool {
    Arc::ptr_eq(previous, next) || **previous == **next
}

/// Whether an appearance change needs a new renderer object rather than an
/// update. Parent and layer changes are checked by the caller.
pub(crate) fn requires_recreate(previous: &Appearance, next: &Appearance) -> bool {
    match (previous, next) {
        (
            Appearance::Primitive {
                geometry: previous, ..
            },
            Appearance::Primitive { geometry: next, .. },
        ) => previous != next,
        (
            Appearance::StaticMesh {
                asset: previous,
                material_overrides: previous_slots,
                deformed: previous_shape,
                ..
            },
            Appearance::StaticMesh {
                asset: next,
                material_overrides: next_slots,
                deformed: next_shape,
                ..
            },
            // A replaced payload cannot be taken back in place.
        ) => {
            previous != next
                || previous_slots != next_slots
                || (previous_shape.is_some() && next_shape.is_none())
        }
        (
            Appearance::AnimatedMesh {
                asset: previous,
                material_overrides: previous_slots,
                ..
            },
            Appearance::AnimatedMesh {
                asset: next,
                material_overrides: next_slots,
                ..
            },
        ) => previous != next || previous_slots != next_slots,
        (Appearance::Sprite { sprite: previous }, Appearance::Sprite { sprite: next }) => {
            sprite_requires_recreate(previous, next)
        }
        (Appearance::SpriteBatch { batch: previous }, Appearance::SpriteBatch { batch: next }) => {
            sprite_requires_recreate(&previous.sprite, &next.sprite)
                || previous.instances != next.instances
        }
        // The node's own values (transform, visibility) update in place;
        // the rig's do not, and its players carry over to the new node.
        (Appearance::PartsRig { rig: previous }, Appearance::PartsRig { rig: next }) => {
            previous != next
        }
        _ => true,
    }
}

fn sprite_requires_recreate(
    previous: &SpriteInstanceDescriptor,
    next: &SpriteInstanceDescriptor,
) -> bool {
    previous.asset != next.asset
        || previous.pivot != next.pivot
        || previous.size != next.size
        || previous.size_mode != next.size_mode
        || previous.billboard != next.billboard
        || previous.depth != next.depth
        || previous.viewport_placement != next.viewport_placement
        || previous.shading != next.shading
        || previous
            .material
            .differs_beyond_emission_intensity(&next.material)
        || previous.attachment != next.attachment
}

pub(crate) fn light_kind(light: &LightDescriptor) -> u8 {
    match light {
        LightDescriptor::Ambient { .. } => 0,
        LightDescriptor::Directional { .. } => 1,
        LightDescriptor::Point { .. } => 2,
        LightDescriptor::Spot { .. } => 3,
        LightDescriptor::Hemisphere { .. } => 4,
    }
}

pub(crate) fn create_node(
    handle: RenderHandle,
    parent: Option<RenderHandle>,
    node: NodeValues<'_>,
    metadata: RenderMetadata,
) -> RenderDiff {
    match node.appearance {
        Appearance::Primitive { geometry, material } => RenderDiff::Create {
            handle,
            parent,
            node: RenderNode {
                geometry: *geometry,
                material: *material,
                transform: node.transform,
                visible: node.visible,
                layer: node.layer,
                shadow_casting: node.shadow_casting,
                metadata,
                in_place_of: None,
            },
        },
        Appearance::StaticMesh {
            asset,
            material_overrides,
            ..
        } => RenderDiff::CreateStaticMeshInstance {
            handle,
            parent,
            instance: StaticMeshInstanceDescriptor {
                asset: asset.clone(),
                transform: node.transform,
                visible: node.visible,
                material_overrides: material_overrides.clone(),
                metadata,
                layer: node.layer,
                shadow_casting: node.shadow_casting,
            },
        },
        Appearance::AnimatedMesh {
            asset,
            material_overrides,
            inspection,
            splat,
            ..
        } => RenderDiff::CreateAnimatedMeshInstance {
            handle,
            parent,
            instance: AnimatedMeshInstanceDescriptor {
                splat: splat.clone(),
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                inspection: inspection.clone(),
                asset: asset.clone(),
                transform: node.transform,
                visible: node.visible,
                material_overrides: material_overrides.clone(),
                metadata,
                layer: node.layer,
                shadow_casting: node.shadow_casting,
            },
        },
        Appearance::Sprite { sprite } => {
            let mut sprite = sprite.clone();
            sprite.transform = node.transform;
            sprite.visible = node.visible;
            sprite.layer = node.layer;
            sprite.metadata = metadata;
            RenderDiff::CreateSprite {
                handle,
                parent,
                sprite,
            }
        }
        Appearance::SpriteBatch { batch } => {
            let mut batch = batch.clone();
            batch.sprite.transform = node.transform;
            batch.sprite.visible = node.visible;
            batch.sprite.layer = node.layer;
            batch.sprite.metadata = metadata;
            RenderDiff::CreateSpriteBatch {
                handle,
                parent,
                batch,
            }
        }
        Appearance::PartsRig { rig } => {
            let mut rig = rig.clone();
            rig.transform = node.transform;
            rig.visible = node.visible;
            rig.layer = node.layer;
            rig.metadata = metadata;
            RenderDiff::CreatePartsRig {
                handle,
                parent,
                rig,
            }
        }
    }
}

/// The parameter operations that take a node's material slots from
/// `previous` to `next`.
/// Replace a static mesh instance's payload when its deformed shape changed.
pub(crate) fn append_deformation(
    operations: &mut Vec<RenderDiff>,
    handle: RenderHandle,
    previous: Option<&Arc<MeshPayloadDescriptor>>,
    next: Option<&Arc<MeshPayloadDescriptor>>,
) {
    if let Some(next) = next {
        if !previous.is_some_and(|previous| Arc::ptr_eq(previous, next)) {
            operations.push(RenderDiff::ReplaceMeshPayload {
                handle,
                payload: (**next).clone(),
            });
        }
    }
}

pub(crate) fn append_material_parameters(
    operations: &mut Vec<RenderDiff>,
    handle: RenderHandle,
    previous: &BTreeMap<u16, MaterialInstanceParameters>,
    next: &BTreeMap<u16, MaterialInstanceParameters>,
) {
    for slot in previous.keys().filter(|slot| !next.contains_key(slot)) {
        operations.push(RenderDiff::SetMaterialInstanceParameters {
            handle,
            slot: *slot,
            parameters: None,
        });
    }
    for (slot, parameters) in next {
        if previous.get(slot) != Some(parameters) {
            operations.push(RenderDiff::SetMaterialInstanceParameters {
                handle,
                slot: *slot,
                parameters: Some(*parameters),
            });
        }
    }
}

/// The changed values of an object that keeps its renderer object.
pub(crate) struct NodeUpdate {
    pub(crate) transform: Option<Transform>,
    pub(crate) visible: Option<bool>,
    pub(crate) metadata: Option<RenderMetadata>,
}

pub(crate) fn append_node_updates(
    operations: &mut Vec<RenderDiff>,
    handle: RenderHandle,
    previous: &Appearance,
    next: &Appearance,
    update: NodeUpdate,
) {
    let NodeUpdate {
        transform,
        visible,
        metadata,
    } = update;
    match (previous, next) {
        (
            Appearance::Primitive { material: old, .. },
            Appearance::Primitive { material: new, .. },
        ) => {
            if transform.is_some() || visible.is_some() || metadata.is_some() || old != new {
                operations.push(RenderDiff::Update {
                    handle,
                    transform,
                    material: (old != new).then_some(*new),
                    visible,
                    metadata,
                });
            }
        }
        (
            Appearance::AnimatedMesh {
                material_overrides: old_slots,
                inspection: old_inspection,
                material_parameters: old_parameters,
                splat: old_splat,
                ..
            },
            Appearance::AnimatedMesh {
                material_overrides: new_slots,
                inspection: new_inspection,
                material_parameters: new_parameters,
                splat: new_splat,
                ..
            },
        ) => {
            if old_slots != new_slots {
                // Slot rebindings are creation-time structural values.
                unreachable!("material override changes require recreation")
            }
            if transform.is_some() || visible.is_some() || metadata.is_some() {
                operations.push(RenderDiff::Update {
                    handle,
                    transform,
                    material: None,
                    visible,
                    metadata,
                });
            }
            if old_inspection != new_inspection {
                operations.push(RenderDiff::SetAnimatedMeshInspection {
                    handle,
                    inspection: new_inspection.clone(),
                });
            }
            if old_splat != new_splat {
                operations.push(RenderDiff::SetSplatAppearance {
                    handle,
                    appearance: new_splat.clone(),
                });
            }
            append_material_parameters(operations, handle, old_parameters, new_parameters);
        }
        (
            Appearance::StaticMesh {
                material_overrides: old_slots,
                material_parameters: old_parameters,
                deformed: old_shape,
                ..
            },
            Appearance::StaticMesh {
                material_overrides: new_slots,
                material_parameters: new_parameters,
                deformed: new_shape,
                ..
            },
        ) => {
            if old_slots != new_slots {
                unreachable!("material override changes require recreation")
            }
            if transform.is_some() || visible.is_some() || metadata.is_some() {
                operations.push(RenderDiff::Update {
                    handle,
                    transform,
                    material: None,
                    visible,
                    metadata,
                });
            }
            append_material_parameters(operations, handle, old_parameters, new_parameters);
            append_deformation(operations, handle, old_shape.as_ref(), new_shape.as_ref());
        }
        (Appearance::Sprite { sprite: old }, Appearance::Sprite { sprite: new }) => {
            append_sprite_updates(
                operations, handle, old, new, transform, visible, metadata, true,
            );
        }
        (Appearance::SpriteBatch { batch: old }, Appearance::SpriteBatch { batch: new }) => {
            // Each instance keeps its own frame.
            append_sprite_updates(
                operations,
                handle,
                &old.sprite,
                &new.sprite,
                transform,
                visible,
                metadata,
                false,
            );
        }
        (Appearance::PartsRig { .. }, Appearance::PartsRig { .. }) => {
            if transform.is_some() || visible.is_some() || metadata.is_some() {
                operations.push(RenderDiff::Update {
                    handle,
                    transform,
                    material: None,
                    visible,
                    metadata,
                });
            }
        }
        _ => unreachable!("appearance kind changes require recreation"),
    }
}

#[allow(clippy::too_many_arguments, reason = "one sprite's changed values")]
fn append_sprite_updates(
    operations: &mut Vec<RenderDiff>,
    handle: RenderHandle,
    old: &SpriteInstanceDescriptor,
    new: &SpriteInstanceDescriptor,
    transform: Option<Transform>,
    visible: Option<bool>,
    metadata: Option<RenderMetadata>,
    frames: bool,
) {
    if transform.is_some() || metadata.is_some() {
        operations.push(RenderDiff::Update {
            handle,
            transform,
            material: None,
            visible: None,
            metadata,
        });
    }
    let frame = (frames && old.frame != new.frame).then_some(new.frame);
    let emission_intensity = (old.material.emission_intensity != new.material.emission_intensity)
        .then_some(new.material.emission_intensity);
    if frame.is_some()
        || old.tint != new.tint
        || old.render_order != new.render_order
        || visible.is_some()
        || emission_intensity.is_some()
    {
        operations.push(RenderDiff::UpdateSprite {
            handle,
            frame,
            tint: (old.tint != new.tint).then_some(new.tint),
            render_order: (old.render_order != new.render_order).then_some(new.render_order),
            visible,
            emission_intensity,
        });
    }
}

/// A name a publication made that the projection does not hold. The
/// publication goes on, and the renderer draws its fallback; the caller
/// reports it.
#[derive(Debug, Clone, PartialEq)]
pub enum MissingReference {
    /// A material, sprite atlas or parts-rig page names a texture that is
    /// not defined: it samples white.
    Texture { owner: String, texture: String },
    /// A mesh's slot or an object's override names a material that is not
    /// defined: that part draws the lit fallback.
    Material { owner: String, material: String },
    /// An object names a resource that is not defined. A sprite draws a
    /// white quad; a mesh or rig draws nothing until it is defined.
    Resource {
        object: u64,
        kind: ResourceKind,
        asset: String,
    },
    /// An object names an appearance the catalog does not hold: a new
    /// object is left out, and a retained one keeps what it showed.
    Appearance { object: u64, appearance: String },
    /// An object follows a joint its parent does not have: it hangs at its
    /// parent's origin until the joint is there.
    Joint {
        object: u64,
        joint: String,
        problem: JointAttachmentProblem,
    },
}

impl MissingReference {
    /// The name it does not hold.
    pub fn name(&self) -> &str {
        match self {
            Self::Texture { texture, .. } => texture,
            Self::Material { material, .. } => material,
            Self::Resource { asset, .. } => asset,
            Self::Appearance { appearance, .. } => appearance,
            Self::Joint { joint, .. } => joint,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    StaticMesh,
    AnimatedMesh,
    SpriteAtlas,
    PartsRig,
}

impl std::fmt::Display for MissingReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Texture { owner, texture } => write!(
                f,
                "'{owner}' names texture '{texture}', which is not defined; it samples white"
            ),
            Self::Material { owner, material } => write!(
                f,
                "'{owner}' names material '{material}', which is not defined; it draws the lit fallback"
            ),
            Self::Resource {
                object,
                kind: ResourceKind::SpriteAtlas,
                asset,
            } => write!(
                f,
                "object {object} names sprite atlas '{asset}', which is not defined; it draws a white quad"
            ),
            Self::Resource {
                object,
                kind,
                asset,
            } => write!(
                f,
                "object {object} names {kind:?} '{asset}', which is not defined; it draws nothing until it is"
            ),
            Self::Appearance { object, appearance } => write!(
                f,
                "object {object} names appearance '{appearance}', which the catalog does not hold; a new object is left out and a retained one keeps what it showed"
            ),
            Self::Joint {
                object,
                joint,
                problem,
            } => {
                let parent = match problem {
                    JointAttachmentProblem::NoParent => "it has no parent",
                    JointAttachmentProblem::ParentNotAnimated => {
                        "its parent is not an animated mesh"
                    }
                    JointAttachmentProblem::MissingJoint => "its parent's rig has no such joint",
                };
                write!(
                    f,
                    "object {object} follows joint '{joint}', but {parent}; it hangs at its parent's origin"
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppearanceProjectionError {
    MissingParent { id: u64, parent: u64 },
    ParentCycle { id: u64 },
    MissingLightParent { id: u64, parent: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JointAttachmentProblem {
    NoParent,
    ParentNotAnimated,
    MissingJoint,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mesh appearance keeps its fact's layer, as primitives and sprites do,
    /// so a viewmodel mesh draws camera-local.
    #[test]
    fn mesh_instances_carry_the_appearance_layer() {
        let meshes = [
            Appearance::StaticMesh {
                asset: "mesh/held".to_owned(),
                material_overrides: Vec::new(),
                material_parameters: Default::default(),
                deformed: None,
            },
            Appearance::AnimatedMesh {
                splat: Default::default(),
                asset: "animated/held".to_owned(),
                material_overrides: Vec::new(),
                inspection: Default::default(),
                material_parameters: BTreeMap::new(),
            },
        ];
        for appearance in &meshes {
            let node = NodeValues {
                appearance,
                transform: Transform::IDENTITY,
                visible: true,
                layer: RenderLayer::Viewmodel,
                shadow_casting: Default::default(),
            };
            let layer = match create_node(RenderHandle::new(1), None, node, Default::default()) {
                RenderDiff::CreateStaticMeshInstance { instance, .. } => instance.layer,
                RenderDiff::CreateAnimatedMeshInstance { instance, .. } => instance.layer,
                other => panic!("unexpected op {other:?}"),
            };
            assert_eq!(layer, RenderLayer::Viewmodel);
        }
    }
}
