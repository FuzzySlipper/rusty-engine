//! Delta routing: each `RenderDiff` updates its table and marks what changed.
//! A delta the backend cannot realize is reported and skipped; every op's
//! values were validated where they entered the Engine, so nothing here
//! re-validates them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use glam::{Mat4, Vec3};
use render_model::{
    CubeFacesPayload, EnvironmentOp, Geometry, InPlaceOf, LightDescriptor,
    MaterialAlphaModeDescriptor, MeshPayloadSource, MeshProvenance, RenderDiff, RenderHandle,
    RenderLayer, RenderMaterialDescriptor, RenderMetadata, SceneBackground, SceneEnvironment,
    SceneKind, ShadowCasting, StaticMeshAsset, TextureColorSpace, TextureDescriptor, TextureFilter,
    TextureWrap, VoxelSurfaceAlphaModeDescriptor, CUBE_RELIEF_TAG, MAX_SCATTER_CASTERS,
    MAX_SCATTER_LODS, PAYLOAD_SLOT_MATERIAL_PREFIX, SCENE_OF_CUBES_TAG,
};
use svc_cube_faces::FACE_VERTICES;
use wgpu::util::DeviceExt;

use crate::animated::AnimatedMaterial;
use crate::batch::Pass;
use crate::frame::ViewLayer;
use crate::glb::UvTransform;
use crate::pipelines::VERTEX_FLOATS;
use crate::prepare::Wait;
use crate::resources::{self, ResourceSource};
use crate::scatter::{CopyMeasure, CopyRange, CopyRow};
use crate::shaders::Features;
use crate::tables::{
    Aabb, Builtin, CpuGeometry, GpuMesh, GpuTexture, MaterialRef, MaterialRow, MeshField, MeshRef,
    NodeKind, NodeRow, Part, PartClass, PartId, PartRow, PayloadRow, SkinnedHistory, Stand,
    Surface, Topology, VolumeDraw, VolumeSurface, CASTER_LEVELS,
};
use crate::volume_materials::ProductCells;
use crate::volumes::Sees;
use crate::voxel::VoxelSurfaceUniform;
use crate::Renderer;

/// What the frame being applied has taken away, until its end.
#[derive(Default)]
pub(crate) struct Gone {
    /// The entities whose drawing nodes it destroyed
    /// (`NodeRow::succeeds_drawn`), with a static mesh instance's parts,
    /// which the entity's next node draws while its own wait.
    drawn: HashMap<u64, Vec<PartId>>,
    /// The nodes it made in place of something (`InPlaceOf`), whose children
    /// made in it are too.
    in_place: HashMap<RenderHandle, Before>,
    /// The nodes that others it made show the same thing as
    /// (`InPlaceOf::Drawing`), each with the other.
    redrawn: HashMap<RenderHandle, RenderHandle>,
    /// The names of the meshes and materials it released. What drew one is
    /// derived again at the end alone: a node made meanwhile in place of it
    /// keeps its parts, which hold what they draw.
    released: Vec<u32>,
    /// The nodes it draws at another level of detail
    /// (`RenderDiff::ChangeDetail`).
    redetailed: HashSet<RenderHandle>,
    /// Those of them it made, and those that go.
    came: HashSet<RenderHandle>,
    went: Vec<RenderHandle>,
}

/// What was where a new node now is.
#[derive(Clone, Copy)]
struct Before {
    drew: bool,
    /// The model it had there in the last frame with motion, if it moved.
    model: Option<Mat4>,
}

/// Where a new node sits and how it draws: its local transform, visibility,
/// layer and whether its parts cast shadows.
struct NodePlacement {
    local: Mat4,
    visible: bool,
    layer: RenderLayer,
    shadow_casting: ShadowCasting,
    /// The entity the node was published for (`source_entity`).
    entity: Option<u64>,
    in_place_of: Option<InPlaceOf>,
}

/// An op the backend skipped, with the reason. Rendering continues without it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyIssue {
    pub op: &'static str,
    pub detail: String,
}

/// `MaterialUniform` size (`rusty::types`): roughness, cutoff, metalness,
/// normal scale; the voxel surface's tile scale, tile origin and sample rect;
/// the base, emissive, normal and occlusion uv transforms (two rows each); the
/// occlusion strength, triplanar sharpness and stochastic tiling contrast;
/// each slot's uv set; a
/// product shader's eight parameter vectors; terrain layers 1 to 3's tilings, sample
/// rects and normal scales, and the layer contrast; the wind; the water
/// feature's six rows; whether the surface keeps dry.
pub(crate) const MATERIAL_UNIFORM_BYTES: usize = 496;
/// Where `MaterialUniform`'s members start, in floats.
pub(crate) mod material_float {
    pub const ROUGHNESS: usize = 0;
    pub const ALPHA_CUTOFF: usize = 1;
    pub const METALNESS: usize = 2;
    pub const NORMAL_SCALE: usize = 3;
    pub const TILE: usize = 4;
    pub const SAMPLE_RECT: usize = 8;
    /// Two rows a slot: base, emissive, normal, occlusion.
    pub const UV_TRANSFORMS: usize = 12;
    pub const FACTORS: usize = 44;
    pub const TEX_COORDS: usize = 48;
    pub const PARAMETERS: usize = 52;
    pub const WIND: usize = 84;
    pub const WATER_SHALLOW: usize = 88;
    pub const WATER_DEEP: usize = 92;
    pub const WATER_SCROLL: usize = 96;
    pub const WATER_PARAMS: usize = 100;
    pub const WATER_ABSORPTION: usize = 104;
    pub const WATER_REFRACTION: usize = 108;
    pub const WEATHER: usize = 112;
    pub const FOLIAGE: usize = 116;
    pub const SOFT: usize = 120;
}
/// Anisotropic filtering of mipmapped material textures on a GPU. A software
/// adapter samples them trilinear: the filter is a GPU look feature and
/// costly there, and llvmpipe on Mesa 26.2 takes the footprint of a
/// derivative-valued `textureSampleGrad` across a quad whose coordinates
/// jump, which seams stochastic tiling.
pub(crate) const MATERIAL_ANISOTROPY: u16 = 16;
/// The most triangles of a scatter patch's mesh that the indirect light's
/// bake reads before it takes a farther level's.
const STAND_TRIANGLES: u64 = 100_000;
/// Payload groups without a voxel material are fully rough.
const FALLBACK_ROUGHNESS: f32 = 1.0;

impl Renderer {
    /// A payload's distance field as the renderer keeps it: its bytes, and a
    /// brick in the atlas while the renderer traces fields.
    fn mesh_field(&mut self, field: &render_model::MeshDistanceField) -> crate::tables::MeshField {
        let slot = (self.options.ambient_occlusion_path()
            == crate::AmbientOcclusionPath::DistanceField)
            .then(|| self.distance_fields.allocate(&self.gpu, &field.data))
            .flatten();
        crate::tables::MeshField {
            field_box: crate::distance_fields::FieldBox {
                origin: field.origin,
                extent: field.extent,
            },
            data: field.data.clone(),
            slot,
        }
    }

    /// Apply one delta from `PresentationWorld` (a fresh backend applies the
    /// world's snapshot frame first), a call of its own. Returns the ops it
    /// could not realize.
    pub fn apply(
        &mut self,
        frame: &render_model::RenderFrameDiff,
        resources: &dyn ResourceSource,
    ) -> Vec<ApplyIssue> {
        let issues = self.apply_frame(frame, resources);
        self.end_call();
        issues
    }

    /// The deltas of a call are applied. Its materials that wait for nothing
    /// any more are realized: what one waits for may have been defined at once
    /// in place of a deferred one, or released, and one given another product
    /// shader waits for this (`Self::define_material`). What nothing draws is
    /// made ahead: a call's voxel bodies come in a later delta than their
    /// materials.
    pub(crate) fn end_call(&mut self) {
        self.define_ready_materials();
        self.make_ahead();
        self.ask_mirrors();
        if self.names_targets {
            self.ask_slow_passes();
        }
    }

    /// Apply one of the deltas of a call, which [`Self::end_call`] ends.
    pub(crate) fn apply_frame(
        &mut self,
        frame: &render_model::RenderFrameDiff,
        resources: &dyn ResourceSource,
    ) -> Vec<ApplyIssue> {
        let mut issues = Vec::new();
        if !frame.ops.is_empty() {
            self.scene_generation += 1;
        }
        let mut gone = Gone::default();
        for op in &frame.ops {
            // Another op may name other targets, or turn what they draw on.
            if !matches!(
                op,
                RenderDiff::Create { .. }
                    | RenderDiff::CreateStaticMeshInstance { .. }
                    | RenderDiff::Update { .. }
                    | RenderDiff::Destroy { .. }
            ) {
                self.drawable.clear();
            }
            if let Err(detail) = self.apply_op(op, resources, &mut gone) {
                issues.push(ApplyIssue {
                    op: op_name(op),
                    detail,
                });
            }
        }
        self.drawable.clear();
        for handle in &gone.redetailed {
            self.tables.keep_light(*handle, true);
        }
        if !gone.went.is_empty() {
            let (mut came, went) = (gone.came, gone.went);
            came.retain(|handle| self.is_piece(*handle));
            self.piece_changes.start(came, went);
        }
        // Parts held for an entity whose node the call did not make again.
        for part in gone.drawn.into_values().flatten() {
            self.tables.parts.remove(part);
        }
        self.tables.parts.order_free();
        self.rebuild_users(&gone.released);
        self.carry_in_place(&gone.in_place);
        issues
    }

    fn note_cubes(&mut self, metadata: &RenderMetadata) {
        if metadata.tags.iter().any(|tag| tag == SCENE_OF_CUBES_TAG) {
            self.defined_kinds.add(SceneKind::Cubes);
        }
        if metadata.tags.iter().any(|tag| tag == CUBE_RELIEF_TAG) {
            self.defined_kinds.add(SceneKind::Relief);
        }
    }

    /// Changes the environment, and what the renderer keeps ready for it.
    fn change_environment(
        &mut self,
        change: &EnvironmentOp,
        resources: &dyn ResourceSource,
    ) -> Result<(), String> {
        // What the sky's light is captured from, but for its sun.
        if matches!(
            change,
            EnvironmentOp::SetSkyBackground { .. }
                | EnvironmentOp::SetBackgroundColor { .. }
                | EnvironmentOp::SetAtmosphere { .. }
                | EnvironmentOp::SetStars { .. }
                | EnvironmentOp::SetMoon { .. }
                | EnvironmentOp::SetClouds { .. }
                | EnvironmentOp::SetCloudRegion { .. }
                | EnvironmentOp::RemoveCloudRegion { .. }
                | EnvironmentOp::SetWeatherMap { .. }
                | EnvironmentOp::SetBackdrop { .. }
        ) {
            self.sky_light.look(self.scene_generation);
        }
        let environment = &mut self.tables.environment;
        match change {
            EnvironmentOp::SetDecal { id, decal } => self.decals.set(*id, decal.clone()),
            EnvironmentOp::RemoveDecal { id } => self.decals.remove(*id),
            EnvironmentOp::SetDecalAtlas { atlas } => self.decals.set_atlas(atlas.clone()),
            EnvironmentOp::SetRendererSettings { settings } => self.set_settings(settings),
            EnvironmentOp::SetIndirectLight { indirect_light } => {
                self.set_indirect_light(*indirect_light);
            }
            EnvironmentOp::SetSkyBackground { .. } | EnvironmentOp::SetBackgroundColor { .. } => {
                environment.apply(change);
                self.tables.environment_dirty = true;
                self.touch_sky();
            }
            EnvironmentOp::SetSkyLight { .. } => {
                environment.apply(change);
                self.touch_sky();
            }
            // The cloud layer's parameters live in the sky's uniform.
            EnvironmentOp::SetClouds { .. }
            | EnvironmentOp::SetCloudRegion { .. }
            | EnvironmentOp::RemoveCloudRegion { .. } => {
                environment.apply(change);
                self.tables.environment_dirty = true;
            }
            // A layer without cover of its own is drawn while the land's
            // weather is there.
            EnvironmentOp::SetWeatherMap { .. } => {
                let drawn = |environment: &SceneEnvironment| {
                    crate::frame::drawn_clouds(environment).is_some()
                };
                let before = drawn(environment);
                environment.apply(change);
                self.tables.environment_dirty |= drawn(environment) != before;
            }
            EnvironmentOp::SetMoon { slot, .. } => {
                let texture = |environment: &SceneEnvironment| {
                    let moon = environment.moons.get(*slot as usize)?.as_ref()?;
                    Some(moon.texture.clone())
                };
                let before = texture(environment);
                environment.apply(change);
                // A moon moves every update; its binding goes with its texture.
                if texture(environment) != before {
                    self.rebuild_moons();
                }
            }
            EnvironmentOp::SetStars { stars } => {
                if let Some(stars) = stars {
                    self.star_field.load(&self.gpu, stars, resources)?;
                }
                environment.apply(change);
            }
            EnvironmentOp::SetSnow { .. } => {
                // Copies that sink under snow cast at the snow's amount
                // (`shadow.wgsl`), so a change of amount redraws every
                // shadow layer, static caches included.
                let amount = |environment: &SceneEnvironment| {
                    environment.snow.map_or(0.0, |snow| snow.amount)
                };
                let before = amount(environment);
                environment.apply(change);
                if amount(environment) != before
                    && self
                        .tables
                        .materials
                        .values()
                        .any(|row| row.descriptor.sinks_under_snow)
                {
                    for layer in &mut self.shadows.layers {
                        layer.stale = crate::shadow_area::Stale::Whole;
                        layer.cached = None;
                    }
                }
            }
            EnvironmentOp::SetBackdrop { .. } => {
                let linked = !environment.backdrops.is_empty();
                environment.apply(change);
                // The sun casts in the backdrop only while one is linked.
                if linked == environment.backdrops.is_empty() {
                    self.tables.lights_dirty = true;
                }
            }
            EnvironmentOp::SetImageEffect { .. } => {
                environment.apply(change);
                self.compose_image_effect(false)?;
            }
            EnvironmentOp::SetGroundMarks { .. } => {
                let before = environment.ground_marks.clone();
                environment.apply(change);
                self.soften_materials(before)?;
            }
            EnvironmentOp::SetMarkTile { id, .. } | EnvironmentOp::RemoveMarkTile { id } => {
                environment.apply(change);
                self.ground_marks.changed(*id);
            }
            // Read where they draw. The renderer keeps every fog volume,
            // region and stirrer; the uploads take the first of them up to
            // the shaders' limits, in id order.
            EnvironmentOp::SetPowderSmoke { .. } => {
                environment.apply(change);
                self.prepare_powder();
            }
            EnvironmentOp::SetWaterBody { .. } => {
                environment.apply(change);
                self.prepare_eye_water();
            }
            _ => {
                environment.apply(change);
            }
        }
        Ok(())
    }

    fn apply_op(
        &mut self,
        op: &RenderDiff,
        resources: &dyn ResourceSource,
        gone: &mut Gone,
    ) -> Result<(), String> {
        match op {
            RenderDiff::DefineTexture { texture } => self.define_texture(texture, resources)?,
            RenderDiff::ReleaseTexture { id } => {
                self.preparation.forget(id);
                self.tables.textures.remove(id);
                self.tables.texture_thumbs.remove(id);
                self.decals.texture_changed(id);
                if let Some(id) = self.tables.names.get(id) {
                    self.effects.forget_texture(id);
                }
            }
            RenderDiff::DefineMaterial { material } => self.define_material(material.clone())?,
            RenderDiff::DefineShader { shader } => self.define_shader(shader)?,
            RenderDiff::ReleaseShader { id } => {
                self.tables.shaders.remove(id);
            }
            RenderDiff::ReleaseMaterial { id } => {
                // What drew it draws the lit fallback.
                gone.released.extend(self.forget_impostors(id));
                gone.released.extend(
                    (self.tables.names.get(id)).filter(|id| self.tables.materials.remove(*id)),
                );
                self.volumes_material_changed(id);
            }
            RenderDiff::DefineStaticMesh { asset } => self.define_static_mesh(asset, resources)?,
            RenderDiff::ReleaseStaticMesh { asset } => {
                self.preparation.forget(asset);
                gone.released.extend(self.forget_impostors(asset));
                if let Some(id) = self.tables.names.get(asset) {
                    self.tables.static_meshes.remove(id);
                    gone.released.push(id);
                }
            }
            RenderDiff::DefineSpriteAtlas { atlas } => {
                let id = self.tables.names.id(&atlas.id);
                let texture = self.tables.names.id(&atlas.texture);
                self.tables.atlases.insert(
                    id,
                    crate::tables::AtlasRow {
                        descriptor: atlas.clone(),
                        texture,
                    },
                );
                self.effects.forget_sprite_batches();
            }
            RenderDiff::ReleaseSpriteAtlas { id } => {
                if let Some(id) = self.tables.names.get(id) {
                    self.tables.atlases.remove(id);
                }
            }
            RenderDiff::DefinePartsRig { asset } => self.define_parts_rig(asset),
            RenderDiff::ReleasePartsRig { asset } => {
                if let Some(id) = self.tables.names.get(asset) {
                    self.tables.parts_rigs.remove(id);
                }
            }
            RenderDiff::DefineVoxelVolume { volume } => {
                self.defined_kinds.add(SceneKind::VoxelVolumes);
                self.volumes.define(&self.gpu, &self.tables, volume);
                self.volume_changed(&volume.id, &[]);
            }
            RenderDiff::UpdateVoxelVolume { volume, edit } => {
                let carved = (self.volumes)
                    .update(&self.gpu, &self.tables, volume, edit)
                    .ok_or_else(|| format!("{volume} is not defined"))?;
                self.volume_changed(volume, &carved);
            }
            RenderDiff::ReleaseVoxelVolume { volume } => {
                self.volumes.release(volume);
                self.volume_changed(volume, &[]);
            }
            RenderDiff::CreateVoxelVolumeInstance {
                handle,
                parent,
                instance,
            } => {
                self.note_cubes(&instance.metadata);
                self.volumes.draw_with(&instance.volume, *handle);
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&instance.transform),
                        visible: instance.visible,
                        layer: instance.layer,
                        shadow_casting: instance.shadow_casting,
                        entity: instance.metadata.source_entity,
                        in_place_of: instance.in_place_of,
                    },
                    NodeKind::VoxelVolume(instance.volume.clone()),
                );
            }
            RenderDiff::Environment(change) => self.change_environment(change, resources)?,
            RenderDiff::SetOverlaySet { name, set } => self.overlays.set(name, set),
            RenderDiff::ShowOverlaySet { name, shown, said } => {
                self.overlays.said.push((name.clone(), *shown, *said));
            }
            RenderDiff::Create {
                handle,
                parent,
                node,
            } => {
                self.note_cubes(&node.metadata);
                let kind = match node.geometry {
                    Geometry::Group => NodeKind::Group,
                    geometry => NodeKind::Primitive {
                        geometry,
                        material: node.material,
                        has_payload: false,
                    },
                };
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&node.transform),
                        visible: node.visible,
                        layer: node.layer,
                        shadow_casting: node.shadow_casting,
                        entity: node.metadata.source_entity,
                        in_place_of: node.in_place_of,
                    },
                    kind,
                );
                // It draws its bare geometry until its mesh comes.
                if gone.redetailed.contains(handle) {
                    gone.came.insert(*handle);
                    self.tables.keep_light(*handle, true);
                }
            }
            RenderDiff::CreateStaticMeshInstance {
                handle,
                parent,
                instance,
            } => {
                let names = &mut self.tables.names;
                let asset = names.id(&instance.asset);
                let overrides = names.of_slots(&instance.material_overrides);
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&instance.transform),
                        visible: instance.visible,
                        layer: instance.layer,
                        shadow_casting: instance.shadow_casting,
                        entity: instance.metadata.source_entity,
                        in_place_of: None,
                    },
                    NodeKind::StaticMesh {
                        asset,
                        overrides,
                        parameters: BTreeMap::new(),
                    },
                );
            }
            RenderDiff::CreateScatterPatch {
                handle,
                parent,
                patch,
            } => {
                let started = crate::Instant::now();
                let written = self.scatter_copies.written;
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: glam::Mat4::IDENTITY,
                        visible: true,
                        layer: RenderLayer::Scene,
                        shadow_casting: patch.shadow_casting,
                        entity: None,
                        in_place_of: None,
                    },
                    NodeKind::Scatter(Box::new(patch.clone())),
                );
                let upload = &mut self.scatter_upload;
                upload.patches += 1;
                upload.copies += patch.instances.len() as u64;
                upload.apply_microseconds += started.elapsed().as_micros() as u64;
                upload.row_bytes += self.scatter_copies.written - written;
            }
            RenderDiff::CreateAnimatedMeshInstance {
                handle,
                parent,
                instance,
            } => {
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&instance.transform),
                        visible: instance.visible,
                        layer: instance.layer,
                        shadow_casting: instance.shadow_casting,
                        entity: instance.metadata.source_entity,
                        in_place_of: None,
                    },
                    NodeKind::AnimatedMesh(Box::new(instance.clone())),
                );
                self.create_animated_instance(*handle)?;
            }
            RenderDiff::CreateSprite {
                handle,
                parent,
                sprite,
            } => {
                let row = crate::tables::SpriteRow {
                    atlas: self.tables.names.id(&sprite.asset),
                    detail: crate::effects::sprite_detail_texture(sprite)
                        .map(|name| self.tables.names.id(name)),
                    tint_mask: sprite
                        .material
                        .tint_mask
                        .as_deref()
                        .map(|name| self.tables.names.id(name)),
                    emission_map: sprite
                        .material
                        .emission_map
                        .as_deref()
                        .map(|name| self.tables.names.id(name)),
                    descriptor: sprite.clone(),
                    batch: None,
                };
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&sprite.transform),
                        visible: sprite.visible,
                        layer: sprite.layer,
                        shadow_casting: // Sprites cast by their own shadow policy.
                    ShadowCasting::Cast,
                        entity: sprite.metadata.source_entity,
                        in_place_of: None,
                    },
                    NodeKind::Sprite(Box::new(row)),
                )
            }
            RenderDiff::CreateSpriteBatch {
                handle,
                parent,
                batch,
            } => {
                let sprite = &batch.sprite;
                let row = crate::tables::SpriteRow {
                    atlas: self.tables.names.id(&sprite.asset),
                    detail: crate::effects::sprite_detail_texture(sprite)
                        .map(|name| self.tables.names.id(name)),
                    tint_mask: sprite
                        .material
                        .tint_mask
                        .as_deref()
                        .map(|name| self.tables.names.id(name)),
                    emission_map: sprite
                        .material
                        .emission_map
                        .as_deref()
                        .map(|name| self.tables.names.id(name)),
                    descriptor: sprite.clone(),
                    batch: Some(self.sprite_batch_rows(batch)),
                };
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&sprite.transform),
                        visible: sprite.visible,
                        layer: sprite.layer,
                        shadow_casting: ShadowCasting::Cast,
                        entity: sprite.metadata.source_entity,
                        in_place_of: None,
                    },
                    NodeKind::Sprite(Box::new(row)),
                )
            }
            RenderDiff::CreatePartsRig {
                handle,
                parent,
                rig,
            } => {
                let views = rig
                    .views
                    .iter()
                    .map(|view| crate::parts_rigs::PartsRigViewRow {
                        asset: self.tables.names.id(&view.asset),
                        pose: None,
                        pose_revision: 0,
                    })
                    .collect();
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&rig.transform),
                        visible: rig.visible,
                        layer: rig.layer,
                        shadow_casting: ShadowCasting::Cast,
                        entity: rig.metadata.source_entity,
                        in_place_of: None,
                    },
                    NodeKind::PartsRig(Box::new(crate::parts_rigs::PartsRigRow {
                        descriptor: rig.clone(),
                        views,
                    })),
                )
            }
            RenderDiff::CreateLight {
                handle,
                parent,
                light,
            } => {
                self.insert_node(
                    gone,
                    *handle,
                    *parent,
                    NodePlacement {
                        local: Mat4::IDENTITY,
                        visible: true,
                        layer: RenderLayer::Scene,
                        shadow_casting: ShadowCasting::Cast,
                        entity: None,
                        in_place_of: None,
                    },
                    NodeKind::Light(light.clone()),
                );
                self.tables.lights.insert(*handle);
                self.tables.lights_dirty = true;
                self.tables.changed_lights.insert(*handle);
            }
            RenderDiff::UpdateLight { handle, light } => {
                let node = self.node_mut(*handle)?;
                node.kind = NodeKind::Light(light.clone());
                self.tables.sprites.remove(handle);
                self.tables.lights_dirty = true;
                self.tables.changed_lights.insert(*handle);
            }
            RenderDiff::Update {
                handle,
                transform,
                material,
                visible,
                metadata,
            } => {
                if let Some(metadata) = metadata {
                    self.node_mut(*handle)?.entity = metadata.source_entity;
                    self.note_cubes(metadata);
                }
                let node = self.node_mut(*handle)?;
                if let Some(transform) = transform {
                    node.local = crate::convert::transform_matrix(transform);
                    self.piece_changes.moved(*handle);
                }
                let node = self.node_mut(*handle)?;
                if let Some(visible) = visible {
                    node.visible = *visible;
                }
                // A view material applies to primitive nodes, including their
                // replaced payloads. No Engine producer sends one for another
                // kind (the appearance projector recreates on material
                // changes), so it is reported rather than guessed at.
                let mut rebuild = false;
                let mut unrealized_material = false;
                match (material, &mut node.kind) {
                    (
                        Some(material),
                        NodeKind::Primitive {
                            material: current, ..
                        },
                    ) => {
                        *current = *material;
                        rebuild = true;
                    }
                    (Some(_), NodeKind::Group) | (None, _) => {}
                    (Some(_), _) => unrealized_material = true,
                }
                if transform.is_some() || visible.is_some() {
                    self.tables.dirty_nodes.insert(*handle);
                }
                if rebuild {
                    self.rebuild_parts(*handle);
                } else if transform.is_some() {
                    // A morph's focus is in the node's own space.
                    self.refresh_morph(*handle);
                }
                if unrealized_material {
                    return Err(
                        "a view material applies only to primitive nodes; the rest of the update applied"
                            .to_owned(),
                    );
                }
            }
            RenderDiff::Destroy { handle } => {
                if gone.redetailed.contains(handle) && self.is_piece(*handle) {
                    self.tables.let_go(*handle);
                    gone.went.push(*handle);
                } else {
                    self.replace_node(*handle, gone);
                }
            }
            RenderDiff::SetMorphFocus { handle, focus } => {
                let node = self.node_mut(*handle)?;
                node.morph_focus = *focus;
                for child in node.children.clone() {
                    self.refresh_morph(child);
                }
            }
            RenderDiff::SetMorphFloors { handle, floors } => {
                self.node_mut(*handle)?.morph_floors = *floors;
                self.refresh_morph(*handle);
            }
            RenderDiff::ChangeDetail { handles, coarse } => {
                for handle in coarse {
                    self.tables.refine(*handle);
                }
                for handle in handles {
                    self.tables.keep_light(*handle, false);
                }
                gone.redetailed.extend(handles);
            }
            RenderDiff::SetParentJoint { handle, joint } => {
                // The child follows the named joint of its animated parent.
                // Until the parent's asset has it (a deferred one is still
                // decoding, or it has none), the child hangs at the parent's
                // origin; `resolve_attached_joints` takes the joint when the
                // asset lands.
                self.node_mut(*handle)?.parent_joint = joint.clone();
                let parent = self.tables.nodes[handle].parent;
                let resolved = parent
                    .zip(joint.as_deref())
                    .and_then(|(parent, joint)| self.joint_node(parent, joint));
                self.node_mut(*handle)?.parent_joint_node = resolved;
                self.tables.dirty_nodes.insert(*handle);
            }
            RenderDiff::ReplaceMeshPayload { handle, payload } => {
                let data = resources::mesh_data(payload, resources)?;
                // Vertex colours tint the mesh whether or not their alpha is
                // its baked occlusion.
                let vertex_occlusion = payload.vertex_occlusion
                    && match &data {
                        resources::MeshData::Streams(streams) => streams.colors.is_some(),
                        resources::MeshData::Cubes(_) => true,
                    };
                // A cut voxel body has other vertices, not moved ones.
                let deformed = payload.provenance != MeshProvenance::VoxelChunk
                    && matches!(
                        self.tables.nodes.get(handle).map(|node| &node.kind),
                        Some(NodeKind::StaticMesh { .. })
                    );
                let cubes = (!deformed).then(|| self.cube_mesh(payload)).flatten();
                let mut mesh = match cubes {
                    Some(mesh) => mesh,
                    None => upload_mesh(
                        &self.gpu,
                        &format!("payload {}", handle.raw()),
                        data,
                        drawn_groups(payload),
                    )?,
                };
                if let Some(non_occluding) = &payload.closed_solid {
                    mesh.closed_solid = true;
                    mesh.non_occluding_slots = non_occluding.clone();
                }
                mesh.texture_space = payload.texture_space;
                attach_morph(
                    &self.gpu,
                    &mut mesh,
                    payload,
                    &format!("payload {}", handle.raw()),
                )?;
                attach_layer_weights(
                    &self.gpu,
                    &mut mesh,
                    payload,
                    &format!("payload {}", handle.raw()),
                )?;
                mesh.vertex_occlusion = vertex_occlusion;
                mesh.corners = crate::ground_marks::MeshCorners::of(payload);
                let distance_field = payload
                    .distance_field
                    .as_ref()
                    .map(|field| self.mesh_field(field));
                let previous = self.tables.payload_meshes.remove(handle);
                if deformed {
                    // The parts take its next shape in place, in lists that
                    // hold where a shared mesh lies: it draws by itself.
                    mesh.place = None;
                    let drawn = previous.as_ref().map(|row| &*row.mesh);
                    self.deformed_history(*handle, &mut mesh, drawn);
                }
                let drawn = previous.as_ref().map(|row| row.mesh.clone());
                self.retire_payload(previous);
                self.tables.payload_meshes.insert(
                    *handle,
                    PayloadRow {
                        mesh: Arc::new(mesh),
                        distance_field,
                    },
                );
                if drawn.is_some_and(|drawn| deformed && self.deform_parts(*handle, &drawn)) {
                    return Ok(());
                }
                let first = match &mut self.node_mut(*handle)?.kind {
                    NodeKind::Primitive { has_payload, .. } => {
                        !std::mem::replace(has_payload, true)
                    }
                    _ => false,
                };
                if first {
                    // Its first mesh: until now it held its primitive's
                    // stand-in parts, so it is a new object, and waits
                    // for its pipelines as one (`rebuild_parts`).
                    let stand_in = std::mem::take(&mut self.node_mut(*handle)?.parts);
                    for part in stand_in {
                        self.tables.parts.remove(part);
                    }
                }
                // The parts are the same groups over new geometry: each keeps
                // its predecessor's previous model, so a deformed mesh that
                // also moves keeps that motion.
                let before = self.node_parts(*handle);
                self.rebuild_parts(*handle);
                self.temporal.carry(&before, &self.node_parts(*handle));
            }
            RenderDiff::ReplaceMeshDistanceField { handle, field } => {
                if !self.tables.payload_meshes.contains_key(handle) {
                    return Err(format!("node {} has no payload mesh", handle.raw()));
                }
                let replacement = field.as_ref().map(|field| self.mesh_field(field));
                let row = self
                    .tables
                    .payload_meshes
                    .get_mut(handle)
                    .expect("checked above");
                let released = std::mem::replace(&mut row.distance_field, replacement);
                self.release_field(released);
            }
            RenderDiff::SetMaterialInstanceParameters {
                handle,
                slot,
                parameters,
            } => {
                let table = match &mut self.node_mut(*handle)?.kind {
                    NodeKind::StaticMesh {
                        parameters: table, ..
                    } => Some(table),
                    NodeKind::AnimatedMesh(_) => self
                        .tables
                        .animated
                        .get_mut(handle)
                        .map(|instance| &mut instance.parameters),
                    _ => None,
                };
                if let Some(table) = table {
                    match parameters {
                        Some(parameters) => table.insert(*slot, *parameters),
                        None => table.remove(slot),
                    };
                }
                // Parts kept while the node's own wait draw as before; the
                // new ones take the parameters once in.
                self.rebuild_parts(*handle);
            }
            RenderDiff::UpdateSprite {
                handle,
                frame,
                tint,
                render_order,
                visible,
                emission_intensity,
            } => {
                let node = self.node_mut(*handle)?;
                if let NodeKind::Sprite(row) = &mut node.kind {
                    let sprite = &mut row.descriptor;
                    if let Some(frame) = frame {
                        sprite.frame = *frame;
                    }
                    if let Some(tint) = tint {
                        sprite.tint = *tint;
                    }
                    if let Some(render_order) = render_order {
                        sprite.render_order = *render_order;
                    }
                    if let Some(intensity) = emission_intensity {
                        sprite.material.emission_intensity = *intensity;
                    }
                }
                if let Some(visible) = visible {
                    node.visible = *visible;
                    self.tables.dirty_nodes.insert(*handle);
                }
            }
            RenderDiff::DefineAnimatedMesh { asset } => {
                self.define_animated_mesh(asset, resources)?
            }
            RenderDiff::ReleaseAnimatedMesh { asset } => self.release_animated_mesh(asset),
            RenderDiff::SetAnimatedMeshInspection { handle, inspection } => {
                if let NodeKind::AnimatedMesh(descriptor) = &mut self.node_mut(*handle)?.kind {
                    descriptor.inspection = inspection.clone();
                }
                self.set_animated_inspection(*handle, inspection)?
            }
            // What the splats read at their next frame (`splat_instances`).
            RenderDiff::SetSplatAppearance { handle, appearance } => {
                if let NodeKind::AnimatedMesh(descriptor) = &mut self.node_mut(*handle)?.kind {
                    let before = std::mem::replace(&mut descriptor.splat, appearance.clone());
                    self.splat_appearance_changed(*handle, &before);
                }
            }
            RenderDiff::SetSplatGroupTints { handle, tints } => {
                if let NodeKind::AnimatedMesh(descriptor) = &mut self.node_mut(*handle)?.kind {
                    descriptor.splat_groups.clone_from(tints);
                }
            }
            RenderDiff::SetSplatColorSet { handle, set } => {
                if let NodeKind::AnimatedMesh(descriptor) = &mut self.node_mut(*handle)?.kind {
                    descriptor.splat_color_set = *set;
                }
            }
            // Written into the instance's part rows in place: no part is
            // made again and nothing regroups.
            RenderDiff::SetAnimatedMeshInstanceParameter { handle, parameter } => {
                let tables = &mut self.tables;
                let node = tables
                    .nodes
                    .get_mut(handle)
                    .ok_or_else(|| format!("unknown node {}", handle.raw()))?;
                if let NodeKind::AnimatedMesh(descriptor) = &mut node.kind {
                    descriptor.instance_parameter = *parameter;
                    for &part in &node.parts {
                        tables.parts.set_instance(part, *parameter);
                    }
                }
            }
            RenderDiff::SetEvaluatedPose { handle, pose } => {
                self.set_evaluated_pose(*handle, pose)?
            }
            RenderDiff::SetPartsRigPose { handle, view, pose } => {
                if let NodeKind::PartsRig(row) = &mut self.node_mut(*handle)?.kind {
                    if let Some(row) = row.views.get_mut(*view as usize) {
                        row.pose = Some(pose.clone());
                        row.pose_revision += 1;
                    }
                }
            }
        }
        Ok(())
    }

    fn node_mut(&mut self, handle: RenderHandle) -> Result<&mut NodeRow, String> {
        self.tables
            .nodes
            .get_mut(&handle)
            .ok_or_else(|| format!("unknown node {}", handle.raw()))
    }

    fn insert_node(
        &mut self,
        gone: &mut Gone,
        handle: RenderHandle,
        parent: Option<RenderHandle>,
        placement: NodePlacement,
        kind: NodeKind,
    ) {
        let NodePlacement {
            local,
            visible,
            layer,
            shadow_casting,
            entity,
            in_place_of,
        } = placement;
        if self.tables.nodes.contains_key(&handle) {
            self.destroy_node(handle, gone);
        }
        if let NodeKind::Primitive {
            geometry: Geometry::Line { a, b },
            ..
        } = &kind
        {
            let line = crate::primitives::line(*a, *b);
            // Two vertices: a device without room for them draws nothing.
            if let Ok(mesh) = self.upload_vertices(
                &format!("line {}", handle.raw()),
                &line.vertices,
                &line.indices,
                Topology::Lines,
                vec![(0, 0, 2)],
            ) {
                let row = PayloadRow {
                    mesh: Arc::new(mesh),
                    distance_field: None,
                };
                self.tables.payload_meshes.insert(handle, row);
            }
        }
        if let Some(parent) = parent.and_then(|parent| self.tables.nodes.get_mut(&parent)) {
            parent.children.push(handle);
        }
        if matches!(kind, NodeKind::Sprite(_) | NodeKind::PartsRig(_)) {
            self.tables.sprites.insert(handle);
        }
        // A child draws in its parent's layer (`update_subtree`), known
        // here so its parts ask for their pipelines in that layer.
        let above = parent.and_then(|parent| self.tables.nodes.get(&parent));
        let (world, world_visible, world_layer) = above.map_or((local, visible, layer), |above| {
            let world = above.world * local;
            (world, above.world_visible && visible, above.world_layer)
        });
        let carried = above.is_some_and(|above| above.carried);
        // In place of a static mesh instance drawing for the same entity, one
        // keeps that node's parts while its own wait, as one whose material
        // changed in place does (`rebuild_parts`).
        let mut drawn = entity.and_then(|entity| gone.drawn.get_mut(&entity));
        let before = in_place_of.map(|of| self.before(of, &gone.in_place));
        gone.in_place.extend(before.map(|before| (handle, before)));
        if let Some(InPlaceOf::Drawing { node }) = in_place_of {
            gone.redrawn.insert(node, handle);
        }
        let before = before.or_else(|| gone.in_place.get(&parent?).copied());
        // A group's children draw for it, those it is given in a later frame too.
        let group = parent
            .and_then(|parent| self.tables.nodes.get(&parent))
            .filter(|parent| matches!(parent.kind, NodeKind::Group));
        let succeeds_drawn = drawn.is_some()
            || before.is_some_and(|before| before.drew)
            || group.is_some_and(|group| group.succeeds_drawn);
        let parts = (drawn.as_mut())
            .filter(|_| matches!(kind, NodeKind::StaticMesh { .. }))
            .map(|parts| std::mem::take(*parts))
            .unwrap_or_default();
        // Its parts are written where it is as they are made. That is not
        // known below a node that is to be placed again, and a light or the
        // parts it took over are written as it is placed.
        let placed =
            parts.is_empty() && !matches!(kind, NodeKind::Light(_)) && !self.below_dirty(parent);
        self.tables.nodes.insert(
            handle,
            NodeRow {
                parent,
                parent_joint: None,
                parent_joint_node: None,
                children: Vec::new(),
                local,
                world,
                visible,
                world_visible,
                layer,
                world_layer,
                carried,
                shadow_casting,
                entity,
                succeeds_drawn,
                stand_in: None,
                kind,
                parts,
                names: Vec::new(),
                morph_focus: None,
                morph_floors: [0; 4],
            },
        );
        if !placed {
            self.tables.dirty_nodes.insert(handle);
        }
        self.rebuild_parts(handle);
    }

    /// Whether `node` or one above it is to be placed again
    /// (`propagate_transforms`).
    fn below_dirty(&self, node: Option<RenderHandle>) -> bool {
        let above = |handle: &RenderHandle| self.tables.nodes.get(handle)?.parent;
        !self.tables.dirty_nodes.is_empty()
            && std::iter::successors(node, above)
                .any(|handle| self.tables.dirty_nodes.contains(&handle))
    }

    /// What the last frame drew where a node made `in_place_of` it is; `made`
    /// are those this frame has so made already.
    fn before(&self, in_place_of: InPlaceOf, made: &HashMap<RenderHandle, Before>) -> Before {
        let (node, offset) = match in_place_of {
            InPlaceOf::Scene => {
                return Before {
                    drew: true,
                    model: None,
                }
            }
            InPlaceOf::Node { node, offset } => (node, offset),
            InPlaceOf::Drawing { node } => {
                // That one draws on while this one waits (`replace_node`).
                return Before {
                    drew: false,
                    ..self.before(
                        InPlaceOf::Node {
                            node,
                            offset: [0.0; 3],
                        },
                        made,
                    )
                };
            }
        };
        let before = made.get(&node).copied().unwrap_or_else(|| {
            // A group's children draw for it, where it stands, and so do
            // those of what stands in for it.
            let row = self.tables.nodes.get(&node);
            let group = row.and_then(|row| row.stand_in).unwrap_or(node);
            let children = (self.tables.nodes.get(&group).into_iter())
                .flat_map(|node| &node.children)
                .flat_map(|child| self.node_parts(*child));
            let part = self.node_parts(node).into_iter().chain(children).next();
            Before {
                drew: part.is_some(),
                model: part.and_then(|part| self.temporal.last_drawn(part)),
            }
        });
        let model = before.model;
        Before {
            model: model.map(|model| model * Mat4::from_translation(offset.into())),
            ..before
        }
    }

    /// What was made in place of something that moved, moved with it until
    /// now.
    fn carry_in_place(&mut self, made: &HashMap<RenderHandle, Before>) {
        for (&handle, before) in made {
            let (Some(model), Some(node)) = (before.model, self.tables.nodes.get(&handle)) else {
                continue;
            };
            for &part in &node.parts {
                self.temporal.carry_model(part, model);
            }
            for child in &node.children {
                if let Some(child) = self.tables.nodes.get(child) {
                    for &part in &child.parts {
                        self.temporal.carry_model(part, model * child.local);
                    }
                }
            }
        }
    }

    /// Destroy a node; but where one that shows the same thing waits for its
    /// shaders (`InPlaceOf::Drawing`), it goes below that one and draws until
    /// that one does (`rebuild_parts`).
    fn replace_node(&mut self, handle: RenderHandle, gone: &mut Gone) {
        let nodes = &mut self.tables.nodes;
        let heir = gone.redrawn.remove(&handle).filter(|heir| {
            self.waiting_for_variants.contains(heir)
                && nodes.get(heir).is_some_and(|heir| heir.parts.is_empty())
        });
        let (Some(heir), Some(node)) = (heir, nodes.get_mut(&handle)) else {
            return self.destroy_node(handle, gone);
        };
        node.parent = Some(heir);
        node.local = Mat4::IDENTITY;
        // It draws what it held: the frame may release that.
        for child in node.children.clone().into_iter().chain([handle]) {
            if let Some(node) = nodes.get(&child) {
                unlink_users(&mut self.tables.users, child, &node.names);
            }
        }
        if let Some(heir) = nodes.get_mut(&heir) {
            heir.children.push(handle);
            heir.stand_in = Some(handle);
        }
        self.tables.dirty_nodes.insert(handle);
    }

    /// `handle` draws: what stood in for it goes.
    fn dismiss_stand_in(&mut self, handle: RenderHandle) {
        let node = self.tables.nodes.get_mut(&handle);
        if let Some(stand_in) = node.and_then(|node| node.stand_in.take()) {
            let mut gone = Gone::default();
            self.destroy_node(stand_in, &mut gone);
            for part in gone.drawn.into_values().flatten() {
                self.tables.parts.remove(part);
            }
        }
    }

    /// Destroy a node and its whole subtree, as `PresentationWorld` does.
    pub(crate) fn destroy_node(&mut self, handle: RenderHandle, gone: &mut Gone) {
        let Some(node) = self.tables.nodes.remove(&handle) else {
            return;
        };
        if let Some(parent) = node
            .parent
            .and_then(|parent| self.tables.nodes.get_mut(&parent))
        {
            parent.children.retain(|child| *child != handle);
        }
        let mut stack = vec![(handle, node)];
        let mut removed = vec![handle];
        while let Some((handle, mut node)) = stack.pop() {
            // The frame may make the entity's node again, under a new
            // handle (an appearance that cannot change in place). A static
            // mesh instance's parts are held for that node, which draws
            // them while its own wait (`insert_node`).
            if let Some(entity) = node.entity.filter(|_| !node.parts.is_empty()) {
                let held = match node.kind {
                    NodeKind::StaticMesh { .. } => std::mem::take(&mut node.parts),
                    _ => Vec::new(),
                };
                for part in gone.drawn.insert(entity, held).into_iter().flatten() {
                    self.tables.parts.remove(part);
                }
            }
            for part in node.parts {
                self.tables.parts.remove(part);
            }
            unlink_users(&mut self.tables.users, handle, &node.names);
            if let NodeKind::VoxelVolume(volume) = &node.kind {
                self.volumes.drawn_no_more(volume, handle);
            }
            if matches!(node.kind, NodeKind::Light(_)) {
                self.tables.lights_dirty = true;
                self.tables.changed_lights.insert(handle);
            }
            for child in node.children {
                if let Some(child_node) = self.tables.nodes.remove(&child) {
                    stack.push((child, child_node));
                    removed.push(child);
                }
            }
        }
        for handle in removed {
            self.remove_animated_instance(handle);
            let payload = self.tables.payload_meshes.remove(&handle);
            self.retire_payload(payload);
            self.tables.lights.remove(&handle);
            self.tables.sprites.remove(&handle);
            self.effects.forget_sprite_batch(handle);
            self.tables.dirty_nodes.remove(&handle);
            self.tables.drop_run(handle);
        }
    }

    /// Volume `id` is not what it was, within the boxes `carved` when it was
    /// edited (`Volumes::update`): the nodes drawing it draw it as it is now.
    /// Its parts stay through an edit, so their motion history does too, and
    /// are written again, which redraws the shadows they cast; but one that is
    /// now seen through another way, or has cells of another product shader,
    /// has others. While those wait, what drew it draws it as it is.
    fn volume_changed(&mut self, id: &str, carved: &[(Aabb, f32)]) {
        let part = self.volumes.part(id);
        let surface = self.volumes.surface(id);
        for handle in self.volumes.drawn_by(id) {
            let Some(node) = self.tables.nodes.get_mut(&handle) else {
                continue;
            };
            if node.stand_in.is_some() && !carved.is_empty() {
                // What stands in for it does not show the edit.
                node.succeeds_drawn = true;
                self.rebuild_parts(handle);
                continue;
            }
            let node = &*node;
            let (Some(volume), Some(surface)) = (&part, &surface) else {
                self.rebuild_parts(handle);
                continue;
            };
            let parts = &mut self.tables.parts;
            for &part in &node.parts {
                parts.reshape(
                    part,
                    volume.words,
                    volume.texture_space,
                    volume.bounds,
                    carved,
                );
            }
            self.tables.dirty_nodes.insert(handle);
            let drawn = (node.parts.iter()).filter_map(|&part| {
                let material = &parts.meta[part as usize].as_ref()?.material;
                Some((material, parts.rows[part as usize].instance[1] as u32))
            });
            let draws = volume_draws(volume);
            if !drawn.eq(draws.iter().map(|(material, place)| (material, *place))) {
                self.rebuild_parts(handle);
                continue;
            }
            for &part in &node.parts {
                let class = parts.state[part as usize].class;
                if !class.features.is_material_cells() {
                    parts.set_surface(part, Surface::Volume(surface.clone()));
                    parts.carve(part, carved);
                }
            }
            // A volume in place of another has none that do yet.
            self.volumes.draw_apart(&self.gpu, id, &volume.products);
        }
    }

    /// Material `id` was defined, defined again or released: the volumes of
    /// it draw it as it is now, and light the indirect light's bake so.
    fn volumes_material_changed(&mut self, id: &str) {
        for volume in self.volumes.material_changed(id, &self.tables) {
            self.volume_changed(&volume, &[]);
        }
    }

    /// Give back the atlas brick of a distance field no mesh has any more.
    fn release_field(&mut self, field: Option<MeshField>) {
        if let Some(slot) = field.and_then(|field| field.slot) {
            self.distance_fields.release(slot);
        }
    }

    /// A node's own mesh went from its table: parts kept meanwhile draw it
    /// at rest.
    fn retire_payload(&mut self, row: Option<PayloadRow>) {
        if let Some(row) = row {
            *row.mesh.deformed_from() = None;
            self.release_field(row.distance_field);
        }
    }

    /// Re-derive a node's drawable parts from its kind and bindings. Each
    /// part draws a defined mesh and a defined material (or a fallback);
    /// the assets and materials the node names, defined or not, become its
    /// entries in `Tables::users`, so their changes re-derive it.
    pub(crate) fn rebuild_parts(&mut self, handle: RenderHandle) {
        let animated = self
            .tables
            .nodes
            .get(&handle)
            .is_some_and(|node| matches!(node.kind, NodeKind::AnimatedMesh(_)));
        let mut used: Vec<u32> = Vec::new();
        let animated_parts = if animated {
            self.animated_parts(handle, &mut used)
        } else {
            Vec::new()
        };
        // The materials of a scatter patch's card levels and casters, asked
        // for before its parts are made: each waits until its cards are
        // baked.
        let impostor_levels: Vec<String> =
            match self.tables.nodes.get(&handle).map(|node| &node.kind) {
                Some(NodeKind::Scatter(patch)) if self.tables.parts.selecting => {
                    let wanted: Vec<_> = scatter_meshes(patch)
                        .filter_map(|mesh| {
                            let overrides: Vec<_> = (mesh.overrides.iter())
                                .map(|slot| (slot.slot, slot.material.clone()))
                                .collect();
                            Some((mesh.asset.to_owned(), overrides, mesh.impostor?))
                        })
                        .collect();
                    (wanted.iter())
                        .map(|(asset, overrides, impostor)| {
                            self.impostor_material(asset, overrides, impostor)
                        })
                        .collect()
                }
                _ => Vec::new(),
            };
        // Named whether they are baked or not: a grid no patch names is let
        // go of (`Renderer::retire_impostors`).
        used.extend((impostor_levels.iter()).map(|card| self.tables.names.id(card)));
        let Some(node) = self.tables.nodes.get_mut(&handle) else {
            return;
        };
        // A node that draws goes on drawing through a change to what it
        // draws with (below), and so does one made in place of one that
        // drew.
        let drew = !node.parts.is_empty() || node.succeeds_drawn;
        // One whose new parts wait (below) goes on drawing with the parts it
        // had, then swaps: they hold the mesh and material they drew, and a
        // scatter patch's its copies' rows. An animated instance's hold no
        // mesh.
        let mut kept = std::mem::take(&mut node.parts);
        if animated {
            for part in kept.drain(..) {
                self.tables.parts.remove(part);
            }
        }
        let names = &mut self.tables.names;
        let materials = &self.tables.materials;
        // The materials the parts draw whose first definition waits.
        let mut waits: Vec<u32> = Vec::new();
        let mut parts: Vec<(Part, PartRow)> = Vec::new();
        // A scattered node's copies under the node, and their rows with what
        // each of its parts measures them by (`scatter.rs`); each part's level
        // of detail, and where each level starts.
        let mut scattered: Option<(Vec<glam::Mat4>, Vec<CopyRow>, [f32; 4])> = None;
        let mut part_levels: Vec<u8> = Vec::new();
        let mut level_starts: Vec<f32> = Vec::new();
        // Which parts draw impostor cards, and the last level that is a mesh.
        let mut part_impostors: Vec<bool> = Vec::new();
        // Which parts are splat cores that cast no shadow
        // (`SplatShadowCaster::Core` casts them).
        let mut part_cores: Vec<bool> = Vec::new();
        let mut last_mesh_level = 0u8;
        // The mesh level whose copies the indirect light's bake reads, with
        // its triangles.
        let mut stand_level: Option<(u8, u64)> = None;
        // The texels each caster of the node starts at (`ScatterCaster`).
        let mut caster_texels: Vec<f32> = Vec::new();
        // A voxel volume's box, which its part draws in place of its mesh's,
        // and what the indirect light's bake reads in place of that.
        let mut volume_bounds: Option<Aabb> = None;
        let mut volume_surface: Option<VolumeSurface> = None;
        let mut volume_sees: Option<Sees> = None;
        let mut volume_apart: Option<(String, Arc<[ProductCells]>)> = None;
        match &node.kind {
            NodeKind::Primitive {
                geometry,
                material,
                has_payload,
            } => {
                // `wireframe` draws a primitive's triangle edges, unlit;
                // lines and points ignore it.
                let unlit = |mesh, first_index, index_count, wireframe| {
                    (
                        Part {
                            mesh,
                            held: None,
                            first_index,
                            index_count,
                            owner: 0,
                            material: MaterialRef::Unlit,
                            wireframe,
                        },
                        PartRow::new(material.color, [0.0; 3]),
                    )
                };
                if *has_payload {
                    if let Some(PayloadRow { mesh, .. }) = self.tables.payload_meshes.get(&handle) {
                        for (slot, start, count) in &mesh.groups {
                            let slot_material = format!("{PAYLOAD_SLOT_MATERIAL_PREFIX}{slot}");
                            let id = names.id(&slot_material);
                            used.push(id);
                            let slot_row = drawn_material(materials, &mut waits, id);
                            let (material_ref, color, emission) = match slot_row {
                                Some(row) => {
                                    let (color, emission) = instance_colors(&row.descriptor, None);
                                    (MaterialRef::Retained(id, row.clone()), color, emission)
                                }
                                None => (MaterialRef::LitFallback, slot_color(*slot), [0.0; 3]),
                            };
                            parts.push((
                                Part {
                                    mesh: MeshRef::Payload(handle),
                                    held: Some(mesh.clone()),
                                    first_index: *start,
                                    index_count: *count,
                                    owner: 0,
                                    material: material_ref,
                                    // The node's view material, wireframe
                                    // included, applies to uploaded meshes.
                                    wireframe: material.wireframe,
                                },
                                PartRow::new(mul(color, material.color), emission),
                            ));
                        }
                    }
                } else {
                    let wireframe = material.wireframe;
                    match geometry {
                        Geometry::Group => {}
                        Geometry::Line { .. } => {
                            if let Some(row) = self.tables.payload_meshes.get(&handle) {
                                let (mut line, row_of) =
                                    unlit(MeshRef::Payload(handle), 0, 2, false);
                                line.held = Some(row.mesh.clone());
                                parts.push((line, row_of));
                            }
                        }
                        Geometry::Cube => {
                            parts.push(unlit(MeshRef::Builtin(Builtin::Cube), 0, 0, wireframe))
                        }
                        Geometry::Sphere => {
                            parts.push(unlit(MeshRef::Builtin(Builtin::Sphere), 0, 0, wireframe))
                        }
                        Geometry::Quad => {
                            parts.push(unlit(MeshRef::Builtin(Builtin::Quad), 0, 0, wireframe))
                        }
                        Geometry::Point => {
                            parts.push(unlit(MeshRef::Builtin(Builtin::Point), 0, 0, false))
                        }
                    }
                }
            }
            NodeKind::StaticMesh {
                asset,
                overrides,
                parameters,
            } => {
                used.push(*asset);
                if let Some(mesh) = self.tables.static_meshes.get(*asset) {
                    // A replaced payload (a deformed mesh) draws its own
                    // groups with the asset's slots.
                    let replaced = self.tables.payload_meshes.get(&handle);
                    let (mesh_ref, drawn) = match replaced {
                        Some(payload) => (MeshRef::Payload(handle), &payload.mesh),
                        None => (MeshRef::Static(*asset), mesh),
                    };
                    parts.reserve(drawn.groups.len());
                    used.reserve(drawn.groups.len());
                    for (place, (slot, start, count)) in drawn.groups.iter().enumerate() {
                        let id = (overrides.get(slot).or_else(|| mesh.slots.get(slot))).copied();
                        used.extend(id);
                        let row = id
                            .and_then(|id| Some((id, drawn_material(materials, &mut waits, id)?)));
                        let (material_ref, color, emission) = match row {
                            Some((id, row)) => {
                                let (color, emission) =
                                    instance_colors(&row.descriptor, parameters.get(slot));
                                (MaterialRef::Retained(id, row.clone()), color, emission)
                            }
                            None => (MaterialRef::LitFallback, slot_color(*slot), [0.0; 3]),
                        };
                        parts.push((
                            Part {
                                mesh: mesh_ref.clone(),
                                held: Some(drawn.clone()),
                                first_index: *start,
                                index_count: *count,
                                owner: if drawn.terrain.is_some() {
                                    place as u32
                                } else {
                                    0
                                },
                                material: material_ref,
                                wireframe: false,
                            },
                            PartRow::new(color, emission),
                        ));
                    }
                }
            }
            NodeKind::AnimatedMesh(descriptor) => {
                used.push(names.id(&descriptor.asset));
                // Inspection draws the instance as a wireframe.
                let wireframe = self
                    .tables
                    .animated
                    .get(&handle)
                    .is_some_and(|instance| instance.inspection.wireframe);
                let parameters = self
                    .tables
                    .animated
                    .get(&handle)
                    .map(|instance| &instance.parameters);
                for (mesh, index_count, material, slot, core, base) in animated_parts {
                    let material = match material {
                        AnimatedMaterial::Named(id) => {
                            match drawn_material(materials, &mut waits, id) {
                                Some(row) => MaterialRef::Retained(id, row.clone()),
                                None => MaterialRef::LitFallback,
                            }
                        }
                        AnimatedMaterial::Unlit => MaterialRef::Unlit,
                        AnimatedMaterial::LitFallback => MaterialRef::LitFallback,
                    };
                    let (color, emission) = match &material {
                        // A splat core: its vertex colours scaled by the
                        // splat multiplier, in linear light.
                        _ if core.is_some() => {
                            let ([r, g, b], _) = core.unwrap_or(([1.0; 3], false));
                            ([r, g, b, 1.0], [0.0; 3])
                        }
                        MaterialRef::Retained(_, row) => instance_colors(
                            &row.descriptor,
                            slot.zip(parameters)
                                .and_then(|(slot, table)| table.get(&slot)),
                        ),
                        _ => ([1.0; 4], [0.0; 3]),
                    };
                    // A hybrid figure's base mesh takes its splat colour
                    // multiplier, as its splats do.
                    let mut color = color;
                    for (channel, scale) in color.iter_mut().zip(base.unwrap_or([1.0; 3])) {
                        *channel *= scale;
                    }
                    let mut row = PartRow::new(color, emission);
                    row.fade = crate::tables::ANIMATED_PART_FADE;
                    row.instance = descriptor.instance_parameter;
                    part_cores.resize(parts.len(), false);
                    part_cores.push(core.is_some_and(|(_, casts)| !casts));
                    parts.push((
                        Part {
                            mesh,
                            held: None,
                            first_index: 0,
                            index_count,
                            owner: 0,
                            material,
                            wireframe,
                        },
                        row,
                    ));
                }
            }
            NodeKind::Scatter(patch) => {
                // Level 0 is the patch's own mesh, then its farther levels and
                // its casters; one whose mesh is not defined is left out until
                // it is, and one drawn as cards until its views are baked: its
                // copies draw the level before it, or nothing where that would
                // be more meshes than a frame can take. A patch without its
                // first caster casts as its levels.
                let mut impostors = impostor_levels.iter();
                let mut level_triangles = 0;
                let mut stands_in = None;
                for (index, scattered_mesh) in scatter_meshes(patch).enumerate() {
                    let ScatterMesh {
                        asset,
                        overrides,
                        start,
                        caster,
                        impostor,
                    } = scattered_mesh;
                    let impostor = impostor.map(|_| impostors.next());
                    let first_caster = index == 1 + patch.lods.len().min(MAX_SCATTER_LODS);
                    if caster.is_some() && !first_caster && caster_texels.is_empty() {
                        break;
                    }
                    let Some((mesh_id, mesh)) =
                        wanted(names, &self.tables.static_meshes, &mut used, asset)
                    else {
                        if level_starts.is_empty() {
                            break;
                        }
                        continue;
                    };
                    if let Some(baked) = impostor {
                        // A card on the quad, with the baked views' material;
                        // its source's materials are named so defining them
                        // asks for it again.
                        for (slot, _, _) in &mesh.groups {
                            if let Some(id) = overrides
                                .iter()
                                .rfind(|binding| binding.slot == *slot)
                                .map(|binding| names.id(&binding.material))
                                .or_else(|| mesh.slots.get(slot).copied())
                            {
                                used.push(id);
                            }
                        }
                        let Some((id, row)) =
                            baked.and_then(|baked| wanted(names, materials, &mut used, baked))
                        else {
                            let instead = patch.instances.len() as u64 * level_triangles;
                            if caster.is_none()
                                && !*stands_in
                                    .get_or_insert_with(|| self.impostors.stand_in(instead))
                            {
                                level_starts.push(start);
                            }
                            continue;
                        };
                        let level = match caster {
                            Some(texels) => {
                                caster_texels.push(texels);
                                CASTER_LEVELS + caster_texels.len() as u8 - 1
                            }
                            None => {
                                level_starts.push(start);
                                (level_triangles, stands_in) = (0, None);
                                level_starts.len() as u8 - 1
                            }
                        };
                        let material = row.clone();
                        let mut row = PartRow::new([1.0; 4], [0.0; 3]);
                        row.fade = [
                            patch.fade.start,
                            patch.fade.end,
                            patch.fade.near_start,
                            patch.fade.near_end,
                        ];
                        parts.push((
                            Part {
                                mesh: MeshRef::Builtin(
                                    match material.features.contains(Features::IMPOSTOR_DEPTH) {
                                        true => Builtin::NearCard,
                                        false => Builtin::Card,
                                    },
                                ),
                                held: None,
                                first_index: 0,
                                index_count: 0,
                                owner: 0,
                                material: MaterialRef::Retained(id, material),
                                wireframe: false,
                            },
                            row,
                        ));
                        part_levels.push(level);
                        part_impostors.push(true);
                        continue;
                    }
                    if level_starts.is_empty() {
                        let copies: Vec<glam::Mat4> = patch
                            .instances
                            .iter()
                            .map(|instance| {
                                glam::Mat4::from_scale_rotation_translation(
                                    glam::Vec3::splat(instance.scale),
                                    glam::Quat::from_array(instance.rotation),
                                    glam::Vec3::from(instance.translation),
                                )
                            })
                            .collect();
                        let measure = CopyMeasure::of(&patch.instances);
                        let rows = (patch.instances.iter())
                            .map(|instance| crate::scatter::copy_row(instance, &measure))
                            .collect();
                        scattered = Some((copies, rows, measure.row(mesh.bounds.max.y)));
                    }
                    let level = match caster {
                        Some(texels) => {
                            caster_texels.push(texels);
                            CASTER_LEVELS + caster_texels.len() as u8 - 1
                        }
                        None => {
                            level_starts.push(start);
                            last_mesh_level = level_starts.len() as u8 - 1;
                            let indices: u64 = (mesh.groups.iter())
                                .map(|(_, _, count)| u64::from(*count))
                                .sum();
                            level_triangles = indices / 3;
                            // The bake reads the first mesh light enough, or
                            // the last; a sprite is none.
                            let heavy = |(_, triangles)| triangles > STAND_TRIANGLES;
                            if !mesh.billboard && stand_level.is_none_or(heavy) {
                                stand_level = Some((last_mesh_level, level_triangles));
                            }
                            last_mesh_level
                        }
                    };
                    for (slot, first, count) in &mesh.groups {
                        let id = overrides
                            .iter()
                            .rfind(|binding| binding.slot == *slot)
                            .map(|binding| names.id(&binding.material))
                            .or_else(|| mesh.slots.get(slot).copied());
                        used.extend(id);
                        let row = id
                            .and_then(|id| Some((id, drawn_material(materials, &mut waits, id)?)));
                        let (material_ref, color, emission) = match row {
                            Some((id, row)) => {
                                let (color, emission) = instance_colors(&row.descriptor, None);
                                (MaterialRef::Retained(id, row.clone()), color, emission)
                            }
                            None => (MaterialRef::LitFallback, slot_color(*slot), [0.0; 3]),
                        };
                        // Each copy's tint is its row's (`ScatterCopy`).
                        let mut row = PartRow::new(color, emission);
                        row.fade = [
                            patch.fade.start,
                            patch.fade.end,
                            patch.fade.near_start,
                            patch.fade.near_end,
                        ];
                        parts.push((
                            Part {
                                mesh: MeshRef::Static(mesh_id),
                                held: Some(mesh.clone()),
                                first_index: *first,
                                index_count: *count,
                                owner: 0,
                                material: material_ref,
                                wireframe: false,
                            },
                            row,
                        ));
                        part_levels.push(level);
                        part_impostors.push(false);
                    }
                }
            }
            NodeKind::VoxelVolume(id) => {
                // Its materials are rows its fragments read (`volumes.rs`),
                // so only one still on its way is named here, to wait for.
                for material in self.volumes.materials(id) {
                    if let Some(id) = names.get(material) {
                        if drawn_material(materials, &mut waits, id).is_none() {
                            used.push(id);
                        }
                    }
                }
                if let Some(volume) = self.volumes.part(id) {
                    let mut row = PartRow::new([1.0; 4], [0.0; 3]);
                    row.palette = volume.words;
                    row.texture_space = volume.texture_space;
                    volume_bounds = Some(volume.bounds);
                    volume_surface = self.volumes.surface(id);
                    volume_sees = Some(volume.sees);
                    volume_apart = Some((id.clone(), volume.products.clone()));
                    parts.extend(volume_draws(&volume).into_iter().map(|(material, place)| {
                        let mut row = row;
                        if let MaterialRef::Cells(_, material) = &material {
                            (row.color, row.emission) = instance_colors(&material.descriptor, None);
                        }
                        row.instance[1] = place as f32;
                        let part = Part {
                            mesh: MeshRef::Builtin(Builtin::Cube),
                            held: None,
                            first_index: 0,
                            index_count: 0,
                            owner: 0,
                            material,
                            wireframe: false,
                        };
                        (part, row)
                    }));
                }
            }
            NodeKind::Group | NodeKind::Light(_) | NodeKind::Sprite(_) | NodeKind::PartsRig(_) => {}
        }
        // A node draws nothing new until each of its materials has a
        // definition that draws (`Renderer::define_ready_materials`), which
        // rebuilds the node; what they wait for is its batch's work too.
        for id in &waits {
            if let Some(descriptor) = materials.waiting().get(id) {
                material_waits(&mut self.preparation, descriptor);
            }
        }
        let waits = !waits.is_empty();
        if waits {
            parts.clear();
            part_levels.clear();
            part_impostors.clear();
            part_cores.clear();
            level_starts.clear();
            caster_texels.clear();
            scattered = None;
        }
        let (world, shown, layer) = (node.world, node.world_visible, node.world_layer);
        let (casts, shadow_only, view_only, carried) = (
            node.shadow_casting.casts(),
            node.shadow_casting.is_only(),
            node.shadow_casting.is_view_only(),
            node.carried,
        );
        // A cube mesh is only a closed shadow caster when every non-`non_occluding`
        // material group on it is a closed rigid opaque caster: an un-emitted seam
        // against a masked, blended, double-sided, swaying or custom-shader cell
        // opens the opaque solid and must stay double-sided (`CastFaces::Both`).
        let mut open_meshes: Vec<MeshRef> = Vec::new();
        for (index, (part, row)) in parts.iter().enumerate() {
            if part_impostors.get(index).copied().unwrap_or(false)
                || part_cores.get(index).copied().unwrap_or(false)
                || open_meshes.contains(&part.mesh)
            {
                continue;
            }
            let Some(mesh) = part.held.as_deref().or_else(|| self.mesh(&part.mesh)) else {
                continue;
            };
            if !mesh.closed_solid {
                continue;
            }
            let slot = mesh
                .groups
                .iter()
                .find(|(_, first, count)| *first == part.first_index && *count == part.index_count)
                .map(|(slot, ..)| *slot);
            if slot.is_some_and(|slot| mesh.non_occluding_slots.contains(&slot)) {
                continue;
            }
            let closed_part = !part.wireframe
                && !mesh.billboard
                && row.color[3] >= 1.0
                && match &part.material {
                    MaterialRef::Retained(_, mat) => {
                        !blends(&mat.descriptor)
                            && !mat.descriptor.double_sided
                            && !mat.features.contains(Features::MASK)
                            && !mat.features.contains(Features::WIND)
                            && mat.features.product() == 0
                    }
                    MaterialRef::LitFallback | MaterialRef::Unlit => true,
                    MaterialRef::Volume(_) | MaterialRef::Cells(_, _) => false,
                };
            if !closed_part {
                open_meshes.push(part.mesh.clone());
            }
        }
        let mut made = Vec::with_capacity(parts.len());
        // A scattered node's copies' bounds under it, by mesh, and how far a
        // copy reaches from its origin.
        let mut scattered_bounds: Vec<(MeshRef, Aabb)> = Vec::new();
        let mut stand_mesh = None;
        let mut copy_radius: f32 = 0.0;
        let mut largest_copy: f32 = 0.0;
        let mut waiting = false;
        for (index, (mut part, mut row)) in parts.into_iter().enumerate() {
            if let MeshRef::Builtin(kind) = part.mesh {
                part.index_count = self.builtins[&kind].groups[0].2;
            }
            // A page has no edges to draw: its triangles do.
            let page = (part.held.as_ref()).filter(|_| part.wireframe);
            if let Some((held, range)) = page.and_then(|mesh| {
                let triangles = mesh.terrain.as_ref()?.triangles(&self.gpu)?;
                Some((triangles.clone(), mesh.triangle_range(&part, triangles)))
            }) {
                (part.first_index, part.index_count, part.owner) = (range.0, range.1, 0);
                part.held = Some(held);
            }
            // Given back as the part is made.
            let held = part.held.take();
            let mesh = (held.as_deref())
                .or_else(|| self.mesh(&part.mesh))
                .expect("each kind above binds only meshes that are defined");
            if let Some(space) = mesh.texture_space {
                // Far from the world origin the material's period keeps the
                // origin small (`texture_period`).
                let period = match &part.material {
                    MaterialRef::Retained(_, row) => row.texture_period,
                    _ => None,
                };
                let [x, y, z] = period.map_or(space.origin, |period| {
                    crate::texture_period::wrapped(space.origin, period)
                });
                row.texture_space = [x, y, z, 1.0 / space.cell_size];
            }
            if let Some(morph) = mesh.morph.as_ref() {
                row.fade = self.morph_fade(handle, morph);
                row.instance = self.morph_instance(handle, mesh, part.owner);
            }
            if volume_bounds.is_none() {
                row.palette = mesh.palette(part.first_index);
            }
            let stands = part_levels.get(index).copied() == stand_level.map(|(level, _)| level);
            if scattered.is_some() && stands {
                stand_mesh = Some(mesh.bounds);
            }
            let bounds = match &scattered {
                Some((copies, _, _)) => {
                    match scattered_bounds.iter().find(|(seen, _)| *seen == part.mesh) {
                        Some((_, bounds)) => *bounds,
                        None => {
                            let bounds = copies.iter().fold(Aabb::EMPTY, |bounds, copy| {
                                bounds.union(&mesh.bounds.transformed(copy))
                            });
                            let local = &mesh.bounds;
                            copy_radius =
                                copy_radius.max(local.min.abs().max(local.max.abs()).length());
                            largest_copy = (copies.iter())
                                .map(|copy| copy.x_axis.truncate().length())
                                .fold(largest_copy, f32::max);
                            scattered_bounds.push((part.mesh.clone(), bounds));
                            bounds
                        }
                    }
                }
                None => volume_bounds.unwrap_or(mesh.bounds),
            };
            // Edges the device has no room for (twice the indices): the part
            // draws its triangles.
            if part.wireframe && mesh.edges.get().is_none() {
                match crate::gpu::allocating(&self.gpu.device, || {
                    edge_buffer(&self.gpu.device, &mesh.drawn_indices())
                }) {
                    Ok(edges) => {
                        let _ = mesh.edges.set(edges);
                    }
                    Err(_) => part.wireframe = false,
                }
            }
            let (descriptor, features) = match &part.material {
                MaterialRef::Retained(_, row) => (Some(&row.descriptor), row.features),
                MaterialRef::Unlit => (None, Features::UNLIT),
                MaterialRef::LitFallback => (None, Features::default()),
                MaterialRef::Volume(draw) => (None, draw.features()),
                MaterialRef::Cells(_, row) => {
                    let features = crate::volume_materials::cells_features(row);
                    (Some(&row.descriptor), features)
                }
            };
            let impostor = part_impostors.get(index).copied().unwrap_or(false);
            let core = part_cores.get(index).copied().unwrap_or(false);
            let billboard = mesh.billboard && scattered.is_some() && !impostor;
            let mut features = (features | mesh.features())
                .with(Features::SCATTER, scattered.is_some())
                .with(Features::IMPOSTOR, impostor)
                .with(Features::BILLBOARD, billboard);
            features = features.with(Features::HELD, held_light(features, layer));
            // Only a product shader reads product data, and only water reads
            // a channel's bed.
            if features.product() == 0 || impostor {
                features = features.without(Features::PRODUCT_DATA);
            }
            if !features.contains(Features::WATER) || scattered.is_some() {
                features = features.without(Features::WATER_BED);
            }
            // Weights draw a layered material's layers, never another
            // material's, a scattered copy's (which draws its first layer) or
            // water's, and not through stochastic tiles.
            let layered = features.contains(Features::TERRAIN_LAYERS | Features::LAYER_WEIGHTS)
                && !features.contains(Features::SCATTER)
                && !features.contains(Features::WATER);
            features = if layered {
                features.without(Features::STOCHASTIC_TILING)
            } else if features.contains(Features::SCATTER) {
                features.without(Features::LAYER_WEIGHTS | Features::TERRAIN_LAYERS)
            } else {
                features.without(Features::LAYER_WEIGHTS)
            };
            // Marks are pressed into ground, not into what stands on it.
            // Snow alone is soft on the ground only: a heightfield, and voxels.
            let ground = features.contains(Features::TERRAIN_PAGE)
                || features.contains(Features::VOXEL_SURFACE);
            if scattered.is_some()
                || impostor
                || features.contains(Features::SKINNED)
                || features.contains(Features::VOLUME)
                || !ground && !descriptor.is_some_and(|own| self.is_soft(own.product_id()))
            {
                features = features.without(Features::SOFT_GROUND);
            }
            let material_cells = features.is_material_cells();
            let surface = match &volume_surface {
                // The bake reads a volume whole.
                Some(_) if material_cells => None,
                Some(volume) => Some(Surface::Volume(volume.clone())),
                // Read from the mesh, which the part holds.
                None if held.is_some() => None,
                None => Surface::of(mesh, &part.material),
            };
            let place = mesh.shared().filter(|_| !part.wireframe);
            let displacement = descriptor
                .and_then(|descriptor| descriptor.shader.as_ref())
                // A negative bound would shrink the culling box; it grows none.
                .map_or(0.0, |shader| shader.displacement_bound.max(0.0));
            // Soft ground lies over a heightfield, a rim over that, and a
            // mark goes into a mesh.
            let displacement = if crate::ground_marks::has_patches(features, false, mesh) {
                let deepest = (self.tables.environment.ground_marks.as_ref())
                    .map_or(0.0, render_model::GroundMarksDescriptor::deepest);
                displacement + deepest * 1.5
            } else {
                displacement
            };
            let blended_cells = features.contains(Features::BLENDED_CELLS);
            let tinted_shadow = !impostor
                && !billboard
                && !core
                && !blended_cells
                && !material_cells
                && (volume_sees.is_some_and(|sees| sees.tinted_shadow)
                    || descriptor.is_some_and(|descriptor| {
                        blends(descriptor)
                            && descriptor.water.is_none()
                            && descriptor.shadow_transmission.iter().any(|&v| v > 0.0)
                    }));
            let blend = row.color[3] < 1.0 || blended_cells || descriptor.is_some_and(blends);
            let double_sided = volume_bounds.is_some()
                || descriptor.is_some_and(|descriptor| descriptor.double_sided);
            let lines = part.wireframe || mesh.topology == Topology::Lines;
            let closed_caster = mesh.closed_solid
                && !open_meshes.contains(&part.mesh)
                && !blend
                && !double_sided
                && !lines
                && !impostor
                && !billboard
                && !core
                && !blended_cells
                && !material_cells
                && !features.contains(Features::MASK)
                && !features.contains(Features::WIND)
                && !features.contains(Features::VOLUME)
                && features.product() == 0;
            let class = PartClass {
                blend,
                // A level's cards cast no shadow: its copies cast at the last
                // mesh level (`scatter_select.wgsl`), or as their casters.
                shadow: (!impostor
                    || part_levels
                        .get(index)
                        .is_some_and(|level| *level >= CASTER_LEVELS))
                    && !billboard
                    && !core
                    // What casts of a volume's other faces does with the
                    // rest of it (`volume_material.wgsl` `SEES_CASTERS`).
                    && !blended_cells
                    && !material_cells
                    && descriptor.is_none_or(|descriptor| {
                        !blends(descriptor) || (descriptor.translucent_shadow && !tinted_shadow)
                    }),
                tinted_shadow,
                closed_caster,
                // A volume's vertex stage picks the faces of its box.
                double_sided,
                lines,
                features,
            };
            // A part drawing a variant not yet made waits for it, and the
            // whole node with it (below), which goes on drawing with the
            // parts it had: a driver may take half a minute for the first
            // glass in a chunk. One made in place of what drew has none, and
            // would leave the picture meanwhile, so the standard shader's
            // variant is made here. A product shader's is never composed in
            // a call (#10913), so its node waits either way.
            let patches = PartClass {
                features: crate::ground_marks::patch_features(
                    class.features,
                    self.tables.environment.ground_marks.as_ref(),
                ),
                ..class
            };
            let patched = crate::ground_marks::has_patches(class.features, class.blend, mesh);
            let selected = part_levels.get(index).is_some() && self.tables.parts.selecting;
            let selected_class = PartClass {
                features: class.features | Features::SCATTER_SELECTED,
                ..class
            };
            let view_layer = ViewLayer::of(layer);
            // Only a part that may cast has caster pipelines made for it
            // (`batch::may_cast`); its selected copies cast in the world
            // layer's selection alone (`batch::copies_may_cast`,
            // `Renderer::encode_shadows`).
            let may_cast = crate::batch::may_cast(class, casts, layer);
            let selected_may_cast =
                view_layer == ViewLayer::World && crate::batch::copies_may_cast(class, casts);
            let may_wait = !drew || !kept.is_empty() || class.features.product() != 0;
            let drawn = (class, view_layer, may_cast);
            let known = self.drawable.contains(&drawn);
            let ready = known || !may_wait || self.part_variant_ready(class, view_layer, may_cast);
            // Both asked for, so both are made at once.
            let selected_ready = !(selected && may_wait)
                || self.part_variant_ready(selected_class, view_layer, selected_may_cast);
            let patches_ready =
                !(patched && may_wait) || self.part_variant_ready(patches, view_layer, false);
            if !(ready && selected_ready && patches_ready) {
                waiting = true;
            }
            if waiting {
                continue;
            }
            if !known {
                self.prepare_part(class, view_layer, may_cast);
                self.drawable.extend(may_wait.then_some(drawn));
            }
            if patched {
                // Its marked cells draw with theirs.
                self.prepare_part(patches, view_layer, false);
            }
            if selected {
                // Its selected copies draw with their own pipelines.
                self.prepare_part(selected_class, view_layer, selected_may_cast);
            }
            part.held = held;
            made.push((part, row, bounds, displacement, (class, place), surface));
        }
        if let Some(sees) = volume_sees {
            // A piece of it is drawn from the frame it breaks off in: what
            // draws it is made by then.
            for draw in VolumeDraw::of_pieces(sees) {
                let blend = matches!(draw, VolumeDraw::Blended { .. });
                let class = PartClass {
                    blend,
                    double_sided: true,
                    lines: false,
                    shadow: !blend,
                    tinted_shadow: !blend && sees.tinted_shadow,
                    closed_caster: false,
                    features: (draw.features())
                        .with(Features::HELD, held_light(draw.features(), layer)),
                };
                let view_layer = ViewLayer::of(layer);
                let may_cast = crate::batch::may_cast(class, casts, layer);
                if self.part_variant_ready(class, view_layer, may_cast) {
                    self.prepare_part(class, view_layer, may_cast);
                } else {
                    self.waiting_for_variants.insert(handle);
                }
            }
        }
        // Rebuilt when a variant is taken in (`install_prepared`).
        if waiting {
            made.clear();
            scattered = None;
            self.waiting_for_variants.insert(handle);
        }
        // What drew goes on drawing while the new parts wait; otherwise it
        // goes first, so a patch's rows are free for its new parts.
        let held = (waits || waiting) && !kept.is_empty();
        if let (Some((volume, products)), false) = (&volume_apart, waits || waiting) {
            self.volumes.draw_apart(&self.gpu, volume, products);
        }
        if !held {
            for part in kept.drain(..) {
                self.tables.parts.remove(part);
            }
            self.tables.drop_run(handle);
        }
        // Rows given back this update (a patch destroyed or rebuilt) are free
        // for these before the ceiling is met.
        if scattered.is_some() {
            for range in std::mem::take(&mut self.tables.parts.freed_copies) {
                self.scatter_copies.remove(range);
            }
        }
        let stand = (scattered.as_ref().zip(stand_mesh))
            .and_then(|((copies, _, _), mesh)| Stand::of(copies, mesh))
            .map(Arc::new);
        let mut ids = Vec::with_capacity(made.len());
        for (index, (part, mut row, bounds, displacement, (class, place), surface)) in
            made.into_iter().enumerate()
        {
            if let Some((_, _, measure)) = &scattered {
                row.instance = *measure;
            }
            // A volume's first part keeps the faces that its others draw.
            let is_cells = class.features.is_material_cells();
            let is_other = is_cells || class.features.contains(Features::BLENDED_CELLS);
            let keeper = ids.first().copied().filter(|_| is_other);
            if let Some(keeper) = keeper {
                row.instance[0] = keeper as f32;
                if is_cells {
                    row.instance[2] = self.tables.parts.rows[keeper as usize].instance[2];
                }
            }
            let id = self
                .tables
                .parts
                .insert(part, row, bounds, displacement, class, place);
            if let Some(surface) = surface {
                self.tables.parts.set_surface(id, surface);
            }
            if let Some((volume, _)) = &volume_apart {
                self.tables.parts.volumes.insert(id, volume.clone());
            }
            let stands = part_levels.get(index).copied() == stand_level.map(|(level, _)| level);
            if let Some(stand) = stand.as_ref().filter(|_| stands) {
                self.tables.parts.stands.insert(id, stand.clone());
            }
            // Set before the first write, so that no level of a patch marks
            // anything the indirect light reads.
            let level = part_levels.get(index).copied();
            self.tables.parts.state[id as usize].scatter_level = level;
            self.tables.parts.state[id as usize].shadow_only = shadow_only;
            self.tables.parts.state[id as usize].view_only = view_only;
            if let (Some((_, rows, _)), Some(0)) = (&scattered, level) {
                // A part the selection draws has no rows of its own.
                let copies = if self.tables.parts.whole(class, layer) {
                    (self.scatter_copies).insert(crate::scatter::whole_rows(rows, id))
                } else {
                    CopyRange::default()
                };
                self.tables.parts.state[id as usize].copies = Some(copies);
            }
            (self.tables.parts).write(id, &world, shown, layer, casts, carried);
            if let Some(keeper) = keeper.filter(|_| is_cells) {
                // It names one of those of one material's, by one more than
                // its place, and each of them the next.
                self.tables.parts.rows[keeper as usize].instance[2] = (id + 1) as f32;
                (self.tables.parts).write(keeper, &world, shown, layer, casts, carried);
            }
            ids.push(id);
        }
        if let (Some((_, rows, _)), Some(NodeKind::Scatter(patch))) = (
            scattered.take(),
            self.tables.nodes.get(&handle).map(|node| &node.kind),
        ) {
            let mut levels: Vec<Vec<crate::tables::PartId>> = vec![Vec::new(); level_starts.len()];
            let mut casters: Vec<(f32, Vec<crate::tables::PartId>)> = (caster_texels.iter())
                .map(|texels| (*texels, Vec::new()))
                .collect();
            for (id, level) in ids.iter().zip(&part_levels) {
                match level.checked_sub(CASTER_LEVELS) {
                    Some(caster) => casters[usize::from(caster)].1.push(*id),
                    None => levels[usize::from(*level)].push(*id),
                }
            }
            // A level-0 mesh with no groups (an empty mesh is admitted with
            // none) gives level 0 no part, and so no copies: indexing its
            // first part panicked here. The patch draws nothing, its farther
            // levels included.
            if let Some(&first) = levels[0].first() {
                let count = rows.len() as u32;
                let mut copies = self.scatter_copies.insert(rows);
                // A patch is refused whole: when some of its rows did not
                // fit, the others are given back, so no group or view draws
                // without the rest, and its copies are counted once.
                let state = &mut self.tables.parts.state;
                let held: Vec<_> = (levels[0].iter())
                    .filter_map(|id| Some((*id, state[*id as usize].copies?)))
                    .collect();
                if copies.refused > 0 || held.iter().any(|(_, range)| range.refused > 0) {
                    self.scatter_copies.remove(copies);
                    for (id, range) in held {
                        self.scatter_copies.remove(range);
                        state[id as usize].copies = Some(CopyRange::default());
                    }
                    copies = self.scatter_copies.refuse(count);
                }
                self.tables.scatter_runs.insert(
                    handle,
                    crate::tables::ScatterRun {
                        copies,
                        part: first,
                        levels,
                        starts: level_starts,
                        band: patch.lod_band,
                        size_band: patch.lod_size_band,
                        casters,
                        thinning: patch.thinning.points.clone(),
                        max_scale: patch.thinning.max_scale,
                        radius: copy_radius,
                        reach: copy_radius * largest_copy * patch.thinning.max_scale.max(1.0),
                        casts,
                        last_mesh_level,
                    },
                );
                self.tables.scatter_runs_changed = true;
            } else {
                for id in ids.drain(..) {
                    self.tables.parts.remove(id);
                }
            }
        }
        used.sort_unstable();
        used.dedup();
        if let Some(node) = self.tables.nodes.get_mut(&handle) {
            node.parts = if held { kept } else { ids };
            let previous = std::mem::replace(&mut node.names, used);
            unlink_users(&mut self.tables.users, handle, &previous);
            for id in &node.names {
                self.tables.users.entry(*id).or_default().insert(handle);
            }
        }
        if animated {
            // Rigid GLB nodes draw at their pose under the instance.
            self.write_animated_parts(handle);
        }
        if !(waits || waiting) {
            self.dismiss_stand_in(handle);
        }
    }

    /// Re-derive the nodes naming any of `ids` (`Tables::users`): an asset
    /// or material they name was defined, redefined or released.
    pub(crate) fn rebuild_users(&mut self, ids: &[u32]) {
        for handle in self.users_of_any(ids) {
            self.rebuild_parts(handle);
        }
    }

    fn users_of_any(&self, ids: &[u32]) -> BTreeSet<RenderHandle> {
        ids.iter()
            .filter_map(|id| self.tables.users.get(id))
            .flatten()
            .copied()
            .collect()
    }

    /// The nodes naming `id`, in handle order.
    pub(crate) fn users_of(&self, id: u32) -> Vec<RenderHandle> {
        self.users_of_any(&[id]).into_iter().collect()
    }

    /// The mesh a part draws: the one it holds, or a builtin or animated
    /// one that is (still) defined.
    pub(crate) fn part_mesh<'a>(&'a self, part: &'a Part) -> Option<&'a GpuMesh> {
        part.held.as_deref().or_else(|| self.mesh(&part.mesh))
    }

    /// The uploaded mesh of a name, if it is defined.
    pub(crate) fn mesh(&self, mesh: &MeshRef) -> Option<&GpuMesh> {
        match mesh {
            MeshRef::Static(asset) => self.tables.static_meshes.get(*asset).map(|mesh| &**mesh),
            MeshRef::Payload(handle) => {
                self.tables.payload_meshes.get(handle).map(|row| &*row.mesh)
            }
            MeshRef::Builtin(kind) => self.builtins.get(kind),
            MeshRef::AnimatedRigid(..) | MeshRef::AnimatedSkinned(..) => self.animated_mesh(mesh),
            MeshRef::TerrainPatch(_) => None,
        }
    }

    fn define_texture(
        &mut self,
        texture: &TextureDescriptor,
        resources: &dyn ResourceSource,
    ) -> Result<(), String> {
        if texture.deferred && texture.payload.is_some() {
            // The work holds the encoded bytes, shared or copied; it decodes
            // and uploads.
            let held =
                match resources::held_resource(resources::texture_resource(texture), resources) {
                    Some(shared) => resources::Held::Shared(shared),
                    None => resources::Held::Copied(
                        resources::texture_bytes(texture, resources)?.into_owned(),
                    ),
                };
            let gpu = self.gpu.clone();
            let descriptor = texture.clone();
            self.preparation.start(
                texture.id.clone(),
                crate::prepare::Definition::Texture(texture.clone()),
                Box::new(move || {
                    let bytes = match &held {
                        resources::Held::Shared(shared) => {
                            resources::texture_bytes(&descriptor, shared)?
                        }
                        resources::Held::Copied(bytes) => {
                            std::borrow::Cow::Borrowed(bytes.as_slice())
                        }
                    };
                    let encoding = descriptor
                        .payload
                        .as_ref()
                        .map_or(render_model::TextureEncoding::PngRgba8, |p| p.encoding);
                    let image = resources::decode_texture_payload(
                        descriptor.width,
                        descriptor.height,
                        encoding,
                        &bytes,
                    )?;
                    Ok(crate::prepare::Prepared::Texture {
                        thumb: thumb_of(&descriptor, &image),
                        texture: Box::new(upload_texture(&gpu, &descriptor, Some(&image))?),
                    })
                }),
            );
            return Ok(());
        }
        self.preparation.forget(&texture.id);
        let image = resources::texture_image(texture, resources)?;
        let thumb = image.as_ref().map(|image| thumb_of(texture, image));
        let uploaded = upload_texture(&self.gpu, texture, image.as_ref())?;
        self.install_texture(texture, thumb, uploaded);
        match image {
            Some(_) => Ok(()),
            None => Err(format!(
                "{} has no payload; drawn with the colour fallback",
                texture.id
            )),
        }
    }

    /// Take in a texture decoded and uploaded: what samples it binds it.
    fn install_texture(
        &mut self,
        texture: &TextureDescriptor,
        thumb: Option<crate::probes::Thumb>,
        uploaded: GpuTexture,
    ) {
        // A texture drawn without one (the white fallback) leaves no older
        // image's mean behind.
        match thumb {
            Some(thumb) => self.tables.texture_thumbs.insert(texture.id.clone(), thumb),
            None => self.tables.texture_thumbs.remove(&texture.id),
        };
        self.tables.textures.insert(texture.id.clone(), uploaded);
        // The materials sampling it are defined again below, which rebakes
        // their parts' bricks; a sky showing it lights every brick while its
        // light is on.
        let lit = (self.tables.environment.sky_light).is_some_and(|light| light.intensity > 0.0);
        if let (true, SceneBackground::Sky(sky)) = (lit, &self.tables.environment.background) {
            let shown = std::iter::once(&sky.texture)
                .chain(sky.blend.as_ref().map(|blend| &blend.texture))
                .any(|shown| *shown == texture.id);
            if shown {
                self.follow_sky();
            }
        }
        if let Some(id) = self.tables.names.get(&texture.id) {
            self.effects.forget_texture(id);
        }
        // Materials sampling this texture and a sky showing it bind the new
        // view; a node waiting on it is rebuilt with its material.
        for descriptor in self.tables.materials.sampling(&texture.id) {
            // A product shader's error was reported when it was defined.
            let _ = self.define_material(descriptor);
        }
        self.tables.environment_dirty = true;
        self.decals.texture_changed(&texture.id);
    }

    /// The batch the deferred definitions applied next belong to: the
    /// Engine numbers one for each call that makes any (`prepare.rs`).
    pub fn set_preparation_batch(&mut self, batch: u64) {
        self.preparation.set_batch(batch);
    }

    /// How far deferred preparation is.
    pub fn preparation_readout(&self) -> crate::PreparationReadout {
        self.preparation.readout()
    }

    /// Whether any node has parts: the scene draws something.
    pub(crate) fn draws_parts(&self) -> bool {
        self.tables.parts.meta.iter().any(Option::is_some)
    }

    /// Take in the deferred textures and meshes, and the shader variants,
    /// workers have prepared, waiting for none: what a scene's driver does
    /// each time it takes the scene. Returns those that failed.
    pub fn take_prepared(&mut self) -> Vec<ApplyIssue> {
        self.install_prepared(Wait::No)
    }

    /// Resolves when the browser has made the pipelines asked of it so far
    /// (`Preparation::later`), for [`Self::take_prepared`] to take in.
    #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
    pub fn prepared_later(&self) -> impl std::future::Future<Output = ()> + 'static {
        self.preparation.later()
    }

    /// Wait for every deferred texture and mesh and product shader variant
    /// being prepared, and those taking them in asks for, and take them in:
    /// what a reading that must show the whole committed scene does first
    /// (a snapshot, an offline render).
    pub fn settle_prepared(&mut self) -> Vec<ApplyIssue> {
        self.install_prepared(Wait::All)
    }

    /// As [`Self::settle_prepared`], but for what is made ahead of what will
    /// draw it: no batch waits for that, and it may take a minute.
    pub(crate) fn settle_batches(&mut self) -> Vec<ApplyIssue> {
        self.install_prepared(Wait::Batches)
    }

    /// Take in what workers have prepared (`prepare.rs`), once what `wait`
    /// says is. Returns the definitions that failed.
    fn install_prepared(&mut self, wait: Wait) -> Vec<ApplyIssue> {
        let mut issues = Vec::new();
        // Taking something in can ask for more (a mesh's variants, then
        // what is made ahead), and so can a material taken up: waiting waits
        // for those too.
        loop {
            let finished = self.preparation.take_finished(wait);
            let took = !finished.is_empty();
            // What waited for any of it draws from now on.
            self.scene_generation += u64::from(took);
            let mut variants = false;
            self.install_finished(finished, &mut issues, &mut variants);
            self.define_ready_materials();
            self.advance_options();
            self.advance_open_air();
            self.ready_debris_looks();
            if variants && self.traced_waits {
                // The world sun's shadows are traced once its target is
                // filled (`traced_world_ready`).
                self.tables.lights_dirty = true;
            }
            if variants {
                for handle in std::mem::take(&mut self.waiting_for_variants) {
                    self.rebuild_parts(handle);
                }
            }
            self.preparation.taken_in();
            self.make_ahead();
            self.ask_mirrors();
            if wait != Wait::No && self.impostors_pending() {
                // Its material asks for variants, waited for next.
                self.advance_impostors(true);
                continue;
            }
            if !self.preparation.awaits(wait) {
                return issues;
            }
        }
    }

    /// Realize the materials whose definition waited (`Materials::waiting`)
    /// and has nothing being prepared to wait for any more: until then none
    /// is (its terrain layer arrays, say).
    fn define_ready_materials(&mut self) {
        let preparation = &mut self.preparation;
        let ready: Vec<RenderMaterialDescriptor> = (self.tables.materials.waiting().values())
            .filter(|descriptor| !material_waits(preparation, descriptor))
            .cloned()
            .collect();
        for descriptor in ready {
            // Its errors were reported when it was defined.
            let _ = self.realize_material(descriptor);
        }
    }

    /// What draws powder smoke is made on a worker from the first smoke, or
    /// word of how it is to look, on: it takes half a second. Until it is
    /// taken in an output draws none; a reading makes its own.
    fn prepare_powder(&mut self) {
        const ID: &str = "powder smoke";
        if self.tables.environment.powder_smoke.is_none()
            || self.powder.is_some()
            || self.preparation.join(ID)
            || crate::powder::Powder::refusal(&self.gpu).is_some()
        {
            return;
        }
        let gpu = self.gpu.clone();
        let layouts = self.powder_layouts();
        let world = |(_, layers): &(_, u8)| layers & crate::frame::ViewLayer::World.bit() != 0;
        let targets = self.view_targets().into_iter().filter(world);
        let targets: Vec<_> = targets.map(|(target, _)| target).collect();
        self.preparation.start(
            ID.to_owned(),
            crate::prepare::Definition::Powder,
            Box::new(move || {
                let made = crate::variants::with_family(|shaders| {
                    crate::powder::Powder::new(&gpu, shaders, &layouts, &targets)
                });
                Ok(crate::prepare::Prepared::Powder(Box::new(made)))
            }),
        );
    }

    /// What draws the water of a place from inside it, likewise, from the first
    /// such water on.
    fn prepare_eye_water(&mut self) {
        const ID: &str = "eye water";
        if self.eye_water.is_some()
            || self.preparation.join(ID)
            || crate::eye_water::EyeWater::refusal(&self.gpu).is_some()
        {
            return;
        }
        let gpu = self.gpu.clone();
        let layouts = self.eye_water_layouts();
        let world = |(_, layers): &(_, u8)| layers & crate::frame::ViewLayer::World.bit() != 0;
        let targets = self.view_targets().into_iter().filter(world);
        let samples: Vec<_> = targets.map(|(target, _)| target.samples).collect();
        self.preparation.start(
            ID.to_owned(),
            crate::prepare::Definition::EyeWater,
            Box::new(move || {
                let made = crate::variants::with_family(|shaders| {
                    crate::eye_water::EyeWater::new(&gpu, shaders, &layouts, samples)
                });
                Ok(crate::prepare::Prepared::EyeWater(Box::new(made)))
            }),
        );
    }

    pub(crate) fn eye_water_layouts(&self) -> crate::eye_water::SceneLayouts {
        crate::eye_water::SceneLayouts {
            frame: self.layouts.frame.clone(),
            depth: self.effects.scene_depth_layouts().map(Clone::clone),
        }
    }

    pub(crate) fn powder_layouts(&self) -> crate::powder::SceneLayouts {
        crate::powder::SceneLayouts {
            frame: self.layouts.frame.clone(),
            depth: self.effects.scene_depth_layouts().map(Clone::clone),
            rays: (self.layouts.ray.clone()).filter(|_| self.ray_shadows_drawn()),
        }
    }

    fn install_finished(
        &mut self,
        finished: Vec<(
            crate::prepare::Definition,
            Result<crate::prepare::Prepared, String>,
        )>,
        issues: &mut Vec<ApplyIssue>,
        variants: &mut bool,
    ) {
        for (definition, result) in finished {
            match (definition, result) {
                (
                    crate::prepare::Definition::Texture(texture),
                    Ok(crate::prepare::Prepared::Texture {
                        thumb,
                        texture: uploaded,
                    }),
                ) => self.install_texture(&texture, Some(thumb), *uploaded),
                (
                    crate::prepare::Definition::Mesh(asset),
                    Ok(crate::prepare::Prepared::Mesh(mesh)),
                ) => {
                    if let Err(detail) = self.install_static_mesh(&asset, *mesh) {
                        issues.push(ApplyIssue {
                            op: "defineStaticMesh",
                            detail,
                        });
                    }
                }
                (
                    crate::prepare::Definition::Animated(asset),
                    Ok(crate::prepare::Prepared::Animated(model)),
                ) => {
                    if let Err(detail) = self.install_animated_mesh(&asset, *model) {
                        issues.push(ApplyIssue {
                            op: "defineAnimatedMesh",
                            detail,
                        });
                    }
                }
                (
                    crate::prepare::Definition::Variant | crate::prepare::Definition::Ahead,
                    Ok(crate::prepare::Prepared::Variant(mut made)),
                ) => {
                    *variants = true;
                    let errors = std::mem::take(&mut made.errors);
                    self.layouts.install_variant(&mut self.pipelines, *made);
                    issues.extend(errors.into_iter().map(|detail| ApplyIssue {
                        op: "defineMaterial",
                        detail,
                    }));
                }
                (
                    crate::prepare::Definition::Powder,
                    Ok(crate::prepare::Prepared::Powder(made)),
                ) => {
                    // A reading may have made its own meanwhile.
                    self.powder.get_or_insert(*made);
                }
                (
                    crate::prepare::Definition::EyeWater,
                    Ok(crate::prepare::Prepared::EyeWater(made)),
                ) => {
                    self.eye_water.get_or_insert(*made);
                }
                (
                    crate::prepare::Definition::Slow,
                    Ok(crate::prepare::Prepared::Slow(pass, pipelines)),
                ) => {
                    // The lights that waited for it are traced from now on.
                    *variants = true;
                    self.keep_slow_pass(pass, pipelines);
                }
                (definition, result) => issues.push(ApplyIssue {
                    op: match definition {
                        crate::prepare::Definition::Texture(_) => "defineTexture",
                        crate::prepare::Definition::Mesh(_) => "defineStaticMesh",
                        crate::prepare::Definition::Animated(_) => "defineAnimatedMesh",
                        crate::prepare::Definition::Variant | crate::prepare::Definition::Ahead => {
                            "defineMaterial"
                        }
                        crate::prepare::Definition::Powder => "setPowderSmoke",
                        crate::prepare::Definition::EyeWater => "setWaterBody",
                        crate::prepare::Definition::Slow => "setRendererSettings",
                    },
                    detail: result.err().unwrap_or_default(),
                }),
            }
        }
    }

    /// A material as the product defines it: while a texture it samples is
    /// being prepared it waits, and what names it draws the definition before
    /// (`Materials::waiting`). One given another product shader waits for the
    /// end of its call, so that what the call makes in the place of something
    /// that drew with it (a body's meshes in that of its volume) draws that
    /// too, until its own variants are made (`rebuild_parts`).
    fn define_material(&mut self, descriptor: RenderMaterialDescriptor) -> Result<(), String> {
        let id = self.tables.names.id(&descriptor.id);
        let shader = self.product_of(&descriptor);
        let drawn = (self.tables.materials.get(id)).map(|row| row.features.product());
        let reshaded =
            matches!((&shader, drawn), (Ok(shader), Some(drawn)) if ![0, drawn].contains(shader));
        if !material_waits(&mut self.preparation, &descriptor) && !reshaded {
            return self.realize_material(descriptor);
        }
        self.tables.materials.wait(id, descriptor);
        if self.tables.materials.get(id).is_none() {
            self.rebuild_users(&[id]);
        }
        shader.map(drop)
    }

    fn realize_material(&mut self, descriptor: RenderMaterialDescriptor) -> Result<(), String> {
        // The indirect light needs no mark of its own: placing the material
        // rebuilds the parts naming it, and their removed bounds rebake
        // the bricks they reach; its albedo factor goes with its row.
        let texture = descriptor
            .texture
            .as_ref()
            .and_then(|id| self.tables.textures.get(id));
        let mut params = MaterialParams::of(&descriptor, texture.map(|texture| texture.size));
        params.terrain_layers = descriptor.terrain_layers.as_ref().map(|layers| {
            TerrainLayerParams::of(&descriptor, layers, |id| {
                self.tables.textures.get(id).map(|texture| texture.size)
            })
        });
        params.soft = self.soft_ground(descriptor.product_id());
        params.soft_snow = (self.tables.environment.ground_marks.as_ref())
            .is_some_and(|marks| marks.snow_cover().is_some());
        let own = |id: &String| {
            let texture = self.tables.textures.get(id);
            texture.map(|texture| texture.view.clone())
        };
        let basis = crate::tables::MaterialBasis {
            textures: descriptor.own_textures().map(own).collect(),
            soft: params.soft,
            soft_snow: params.soft_snow,
            deepest: (self.tables.environment.ground_marks.as_ref())
                .map_or(0.0, render_model::GroundMarksDescriptor::deepest),
        };
        self.place_material(descriptor, &params, Some(basis))
    }

    /// The soft ground of each layer of a material (`SetGroundMarks`).
    fn soft_ground(&self, material: &str) -> [u8; render_model::SOFT_LAYERS] {
        (self.tables.environment.ground_marks.as_ref())
            .and_then(|marks| marks.surfaces.get(material).copied())
            .unwrap_or_default()
    }

    /// Whether a material has soft ground of its own, whatever snow lies on it.
    fn is_soft(&self, material: &str) -> bool {
        self.soft_ground(material).iter().any(|ground| *ground != 0)
    }

    /// Define the materials again whose soft ground is not what it was
    /// `before`: they compile it, and their heightfields' bounds hold it.
    fn soften_materials(
        &mut self,
        before: Option<render_model::GroundMarksDescriptor>,
    ) -> Result<(), String> {
        let after = self.tables.environment.ground_marks.as_ref();
        let deepest = |marks: Option<&render_model::GroundMarksDescriptor>| {
            marks.map_or(0.0, render_model::GroundMarksDescriptor::deepest)
        };
        let deeper = deepest(before.as_ref()) != deepest(after);
        let snow = |marks: Option<&render_model::GroundMarksDescriptor>| {
            marks.is_some_and(|marks| marks.snow_cover().is_some())
        };
        // Any material may be of ground that snow lies on.
        let snows = snow(before.as_ref()) != snow(after);
        let deeper_snow = deeper && snow(after);
        // Marks in steps draw with shaders of their own.
        let steps = |marks: Option<&render_model::GroundMarksDescriptor>| {
            marks.is_some_and(|marks| marks.texels_per_metre > 0.0)
        };
        let steps = steps(before.as_ref()) != steps(after);
        let surface = |marks: Option<&render_model::GroundMarksDescriptor>, id: &str| {
            marks.and_then(|marks| marks.surfaces.get(id).copied())
        };
        let differs = |descriptor: &RenderMaterialDescriptor| {
            let (was, is) = (
                surface(before.as_ref(), descriptor.product_id()),
                surface(after, descriptor.product_id()),
            );
            snows
                || deeper_snow
                || was != is
                || (deeper || steps) && is.is_some()
                || steps && snow(after)
        };
        let materials = &self.tables.materials;
        let mut changed = materials.current(|row| differs(&row.descriptor));
        changed.extend(
            (materials.waiting().values())
                .filter(|latest| differs(latest))
                .cloned(),
        );
        let mut error = Ok(());
        for descriptor in changed {
            error = error.and(self.define_material(descriptor));
        }
        error
    }

    /// Compose the image effect from its shader as now defined, or turn it
    /// off; the same shader keeps its pipelines unless `recompose` (its
    /// source was redefined). A shader not yet defined, or one that does not
    /// compose, leaves it off; the latter is an error naming its file and
    /// line.
    pub(crate) fn compose_image_effect(&mut self, recompose: bool) -> Result<(), String> {
        let product = self
            .tables
            .environment
            .image_effect
            .as_ref()
            .and_then(|effect| {
                self.tables
                    .shaders
                    .get(&effect.shader)
                    .map(|(_, product)| *product)
            });
        let device = self.gpu.device.clone();
        self.image_effect
            .set(&device, &mut self.layouts.shaders, product, recompose)
    }

    /// Hold a product shader, and redefine the materials it shades so what
    /// draws them compiles it (`variants.rs`).
    fn define_shader(&mut self, shader: &render_model::ShaderDescriptor) -> Result<(), String> {
        // A new material of a voxel scene brings its shader along, held
        // already or not: as it is, nothing that draws with it changes.
        let held = self.tables.shaders.get(&shader.id);
        if held.is_some_and(|(held, _)| held == shader) {
            return Ok(());
        }
        let product = self.layouts.shaders.product(crate::shaders::ProductShader {
            path: shader.path.clone(),
            source: shader.source.clone(),
            keywords: shader.keywords.clone(),
        });
        self.tables
            .shaders
            .insert(shader.id.clone(), (shader.clone(), product));
        if self
            .tables
            .environment
            .image_effect
            .as_ref()
            .is_some_and(|effect| effect.shader == shader.id)
        {
            self.compose_image_effect(true)?;
        }
        // Each material using the shader, or drawing with it while its last
        // definition waits, is defined again as last defined.
        let uses = |descriptor: &RenderMaterialDescriptor| {
            descriptor
                .shader
                .as_ref()
                .is_some_and(|used| used.shader == shader.id)
        };
        let materials = &self.tables.materials;
        let mut dependents = materials.current(|row| uses(&row.descriptor));
        dependents.extend(
            (materials.waiting().iter())
                .filter(|(id, latest)| {
                    uses(latest) || (materials.get(**id)).is_some_and(|row| uses(&row.descriptor))
                })
                .map(|(_, latest)| latest.clone()),
        );
        let mut errors: Vec<String> = Vec::new();
        for descriptor in dependents {
            if let Err(error) = self.define_material(descriptor) {
                if !errors.contains(&error) {
                    errors.push(error);
                }
            }
        }
        match errors.is_empty() {
            true => Ok(()),
            false => Err(errors.join("\n")),
        }
    }

    /// The product shader a material draws with, 0 without one. An error for
    /// one that is not defined.
    fn product_of(&self, descriptor: &RenderMaterialDescriptor) -> Result<u32, String> {
        let Some(used) = &descriptor.shader else {
            return Ok(0);
        };
        let shader = self.tables.shaders.get(&used.shader);
        let product = shader.map(|(_, product)| *product);
        product.ok_or_else(|| format!("{} is not defined", used.shader))
    }

    /// Realize a material with `params` and re-derive the parts drawing it.
    /// A product shader that is not defined is an error; the material draws
    /// with the standard shade stage.
    pub(crate) fn insert_material(
        &mut self,
        descriptor: RenderMaterialDescriptor,
        params: &MaterialParams,
    ) -> Result<(), String> {
        self.place_material(descriptor, params, None)
    }

    /// The same, for a material the product defined too, from its `basis`.
    fn place_material(
        &mut self,
        descriptor: RenderMaterialDescriptor,
        params: &MaterialParams,
        basis: Option<crate::tables::MaterialBasis>,
    ) -> Result<(), String> {
        let shader = self.product_of(&descriptor);
        let product = *shader.as_ref().unwrap_or(&0);
        let id = self.tables.names.id(&descriptor.id);
        let retained = self.retained_params(params);
        self.colours_sunlight |= params.shadow_transmission.iter().any(|share| *share > 0.0);
        let (bind_group, made) = self.material_bind_group(&descriptor, retained);
        let features = made.with_product(product);
        let materials = &mut self.tables.materials;
        if materials.repaint(id, &descriptor, basis.as_ref(), features, &bind_group) {
            // Cards baked with it bake again.
            self.renew_impostors(&descriptor.id);
            self.rebind_debris(&descriptor.id);
            if features.caster().product() != 0 {
                self.recast_users(id);
            }
            return shader.map(drop);
        }
        let texture_period = crate::texture_period::texture_period(
            descriptor.texture.as_deref(),
            params,
            |texture| self.tables.textures.get(texture).map(|held| held.repeat),
        );
        let emissive = (params.maps.emissive.as_ref()).map(|map| map.texture.as_str());
        let thumbs = &self.tables.texture_thumbs;
        let mean = match basis {
            Some(_) => crate::probes::material_mean(&descriptor, emissive, thumbs),
            None => crate::probes::MaterialMean {
                emission: crate::probes::emission_mean(emissive, thumbs),
                ..crate::probes::MaterialMean::WHITE
            },
        };
        let maps = params.maps.clone();
        let row = MaterialRow::new(
            descriptor,
            basis,
            bind_group,
            features,
            maps,
            texture_period,
            mean,
        );
        self.tables.materials.insert(id, row);
        if product != 0 {
            self.preparation.expect(id);
        }
        // Parts bound to this material carry its colour and emission in their
        // rows, parts waiting for it draw the fallback, and cards baked with
        // it bake again: re-derive the nodes that name it.
        let name = self.tables.names.name(id).to_owned();
        self.volumes_material_changed(&name);
        self.renew_impostors(&name);
        self.rebind_debris(&name);
        self.rebuild_users(&[id]);
        shader.map(drop)
    }

    /// The shadows of what draws material `id` are drawn again: its shader's
    /// caster stage reads other values.
    fn recast_users(&mut self, id: u32) {
        for handle in self.users_of(id) {
            for part in self.node_parts(handle) {
                let drawn = self.tables.parts.meta[part as usize].as_ref();
                let own = drawn.is_some_and(
                    |part| matches!(&part.material, MaterialRef::Retained(held, _) if *held == id),
                );
                if own {
                    let state = &self.tables.parts.state[part as usize];
                    // The selection's copies cast from its runs.
                    self.tables.scatter_runs_changed |= state.scatter_level.is_some();
                    self.tables.parts.resurfaced.insert(part);
                }
            }
        }
    }

    /// Expect again what `make_ahead` makes of every material with a product
    /// shader.
    pub(crate) fn expect_shader_materials(&mut self) {
        let materials = &self.tables.materials;
        for id in materials.ids() {
            if (materials.get(id)).is_some_and(|row| row.descriptor.shader.is_some()) {
                self.preparation.expect(id);
            }
        }
    }

    /// Ask for the variants of product shaders' materials that no object asks
    /// for, behind those their batches' own objects did
    /// (`Preparation::expect`): for a material nothing draws, what a mesh in
    /// the world that casts would draw it with, which no batch waits for; and
    /// for one made for skinned meshes (`MaterialShaderDescriptor::skinned`),
    /// in its batch, what those draw, in the world and held, with and without
    /// vertex tangents.
    fn make_ahead(&mut self) {
        let skins = [
            Features::SKINNED,
            Features::SKINNED | Features::VERTEX_TANGENTS,
        ];
        for id in self.preparation.take_expected() {
            let Some(row) = self.tables.materials.get(id) else {
                continue;
            };
            let features = row.features;
            let passes = material_passes(&row.descriptor);
            let skinned = (row.descriptor.shader.as_ref()).is_some_and(|shader| shader.skinned);
            let drawn = self.tables.users.contains_key(&id)
                || self.volumes.has_material(self.tables.names.name(id));
            if !drawn {
                self.request_ahead(features, passes);
            }
            for streams in skins.into_iter().filter(|_| skinned) {
                for (layer, casts) in [(RenderLayer::Scene, true), (RenderLayer::Viewmodel, false)]
                {
                    let features =
                        (features | streams).with(Features::HELD, held_light(features, layer));
                    self.request_variant(features, passes, ViewLayer::of(layer), casts);
                }
            }
        }
        self.preparation.taken_in();
    }

    /// Note the variants a part of `class` on `layer` draws with, mirrored
    /// or not, and whether it may cast with them (`Layouts::note_variant`);
    /// the workers made their pipelines (`part_variant_ready`).
    fn prepare_part(&mut self, class: PartClass, layer: ViewLayer, casts: bool) {
        for mirrored in [false, true] {
            self.layouts.note_variant(
                &self.gpu.device,
                &mut self.pipelines,
                class.features,
                Pass::of(class, mirrored),
                layer,
                casts,
            );
        }
    }

    /// Ask the workers to make what drawing `features` in `passes` on
    /// `layer` needs and is not made yet (`variants.rs`), its casters only
    /// for what may cast (`casts`). Whether everything is made, so it draws.
    pub(crate) fn request_variant(
        &mut self,
        features: Features,
        passes: &[Pass],
        layer: ViewLayer,
        casts: bool,
    ) -> bool {
        let on = self.targets_to_come();
        let Some(work) = self.variant_work(features, passes, layer, casts, on) else {
            return true;
        };
        let id = variant_id(features, passes, layer);
        if !self.preparation.join(&id) {
            self.start_variant(id, crate::prepare::Definition::Variant, work);
        }
        false
    }

    /// Ask the workers to make what a mesh in the world that casts would draw
    /// `features` in `passes` with, and nothing does yet: no batch waits for
    /// it.
    fn request_ahead(&mut self, features: Features, passes: &[Pass]) {
        let layer = ViewLayer::World;
        let on = self.targets_to_come();
        let Some(work) = self.variant_work(features, passes, layer, true, on) else {
            return;
        };
        let id = variant_id(features, passes, layer);
        if !self.preparation.prepares(&id) {
            self.start_variant(id, crate::prepare::Definition::Ahead, work);
        }
    }

    /// Ask the workers for the pipelines that send the rays of a reflection,
    /// where others draw meanwhile (`Layouts::mirror_work`): no batch waits.
    pub(crate) fn ask_mirrors(&mut self) {
        for (id, work) in self.layouts.mirror_work(&mut self.pipelines) {
            self.start_variant(id, crate::prepare::Definition::Ahead, work);
        }
    }

    /// `Layouts::variant_work` on the targets `on` accepts, with casters only
    /// where shadows may draw, or have.
    pub(crate) fn variant_work(
        &self,
        features: Features,
        passes: &[Pass],
        layer: ViewLayer,
        casts: bool,
        on: impl Fn(&crate::target::ColorTarget) -> bool,
    ) -> Option<crate::variants::VariantWork> {
        let casts = casts && (self.options.settings.shadows || self.layouts.variants.casters);
        self.layouts
            .variant_work(&self.pipelines, features, passes, layer, casts, on)
    }

    /// Have a worker do `work`, which `id` names.
    fn start_variant(
        &mut self,
        id: String,
        definition: crate::prepare::Definition,
        work: crate::variants::VariantWork,
    ) {
        let device = self.gpu.device.clone();
        #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
        let later = work.clone().make_later(&device);
        let at_once = Box::new(move || {
            Ok(crate::prepare::Prepared::Variant(Box::new(
                work.make(&device),
            )))
        });
        #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
        self.preparation.start_later(
            id,
            definition,
            async move { Ok(crate::prepare::Prepared::Variant(Box::new(later.await))) },
            at_once,
        );
        #[cfg(not(all(feature = "webgpu", target_arch = "wasm32")))]
        self.preparation.start(id, definition, at_once);
    }

    /// Whether a part of `class` on `layer` draws now: the variant it draws
    /// with is made, its caster too if it may cast (`casts`), or is asked
    /// for and it waits.
    fn part_variant_ready(&mut self, class: PartClass, layer: ViewLayer, casts: bool) -> bool {
        let mut passes = vec![Pass::of(class, false), Pass::of(class, true)];
        passes.dedup();
        self.variant_ready(class.features, &passes, layer, casts)
    }

    /// `params` with the maps whose textures are retained alone: another
    /// binds white and its feature is off.
    fn retained_params(&self, params: &MaterialParams) -> MaterialParams {
        let retained = |map: &MapSlot| self.tables.textures.contains_key(&map.texture);
        MaterialParams {
            maps: MaterialMaps {
                base: params.maps.base,
                base_tex_coord: params.maps.base_tex_coord,
                emissive: params.maps.emissive.clone().filter(retained),
                normal: params.maps.normal.clone().filter(|(map, _)| retained(map)),
                occlusion: params
                    .maps
                    .occlusion
                    .clone()
                    .filter(|(map, _)| retained(map)),
                occlusion_roughness_metalness: params.maps.occlusion_roughness_metalness,
            },
            voxel_surface: params.voxel_surface,
            product_textures: params.product_textures.clone(),
            water: params.water.clone(),
            // Layers blend only once every layer's texture is retained.
            terrain_layers: params.terrain_layers.clone().filter(|layers| {
                layers
                    .layers
                    .iter()
                    .all(|layer| self.tables.textures.contains_key(&layer.texture))
            }),
            ..*params
        }
    }

    /// A material's bind group and the features its variant compiles, with
    /// its `retained_params`.
    fn material_bind_group(
        &self,
        descriptor: &RenderMaterialDescriptor,
        mut params: MaterialParams,
    ) -> (wgpu::BindGroup, Features) {
        #[cfg(test)]
        self.materials_realized
            .set(self.materials_realized.get() + 1);
        let label = descriptor.id.as_str();
        let texture = (descriptor.texture.as_ref())
            .and_then(|id| self.tables.textures.get(id))
            .unwrap_or(&self.white);
        let lookup = |map: Option<&MapSlot>| {
            map.and_then(|map| self.tables.textures.get(&map.texture))
                .unwrap_or(&self.white)
        };
        // A layered material's arrays: its own maps as layer 0, then its
        // layers. Without room for them it draws its own maps alone.
        let arrays = params
            .terrain_layers
            .as_ref()
            .filter(|_| params.voxel_surface.is_some())
            .and_then(|layers| {
                let own = crate::layers::LayerSource {
                    texture,
                    normal: params
                        .maps
                        .normal
                        .as_ref()
                        .and_then(|(map, _)| self.tables.textures.get(&map.texture)),
                };
                let sources: Vec<_> = std::iter::once(own)
                    .chain(layers.layers.iter().filter_map(|layer| {
                        Some(crate::layers::LayerSource {
                            texture: self.tables.textures.get(&layer.texture)?,
                            normal: layer
                                .normal
                                .as_ref()
                                .and_then(|(texture, _)| self.tables.textures.get(texture)),
                        })
                    }))
                    .collect();
                self.layer_builder
                    .build(&self.gpu, label, &params, &sources)
            });
        if arrays.is_none() {
            params.terrain_layers = None;
        }
        let bind_group = material_bind_group(
            &self.gpu.device,
            &self.layouts.material,
            label,
            &params,
            texture,
            &MapTextures {
                emissive: lookup(params.maps.emissive.as_ref()),
                normal: lookup(params.maps.normal.as_ref().map(|(map, _)| map)),
                occlusion: lookup(params.maps.occlusion.as_ref().map(|(map, _)| map)),
                product: params.product_textures.each_ref().map(|texture| {
                    texture
                        .as_ref()
                        .and_then(|id| self.tables.textures.get(id))
                        .unwrap_or(&self.white)
                }),
                layers: arrays.as_ref().unwrap_or(&self.layer_builder.defaults),
            },
        );
        (bind_group, params.features())
    }

    fn define_static_mesh(
        &mut self,
        asset: &StaticMeshAsset,
        resources: &dyn ResourceSource,
    ) -> Result<(), String> {
        if matches!(asset.payload.source, MeshPayloadSource::Heightfield(_)) {
            self.defined_kinds.add(SceneKind::Heightfields);
        }
        if !self.options.heightfield_triangles {
            if let Some(mesh) = self.terrain_pages.mesh(&self.gpu, asset) {
                self.preparation.forget(&asset.asset);
                return self.install_static_mesh(asset, mesh);
            }
        }
        // Its faces are few bytes: there is nothing to defer.
        if let Some(mesh) = self.cube_mesh(&asset.payload) {
            self.preparation.forget(&asset.asset);
            return self.install_static_mesh(asset, mesh);
        }
        if asset.deferred {
            // The work holds the resource, or the streams the call read when
            // it is not shared; it reads, interleaves and uploads.
            let held =
                match resources::held_resource(resources::mesh_resource(&asset.payload), resources)
                {
                    Some(shared) => resources::Held::Shared(shared),
                    None => {
                        resources::Held::Copied(resources::mesh_data(&asset.payload, resources)?)
                    }
                };
            let gpu = self.gpu.clone();
            let prepared = asset.clone();
            self.preparation.start(
                asset.asset.clone(),
                crate::prepare::Definition::Mesh(Box::new(asset.clone())),
                Box::new(move || {
                    let data = match held {
                        resources::Held::Shared(shared) => {
                            resources::mesh_data(&prepared.payload, &shared)?
                        }
                        resources::Held::Copied(data) => data,
                    };
                    upload_static_mesh(&gpu, &prepared, data)
                        .map(|mesh| crate::prepare::Prepared::Mesh(Box::new(mesh)))
                }),
            );
            return Ok(());
        }
        self.preparation.forget(&asset.asset);
        let expanded = match crate::heightfield_mesh::expanded(&asset.payload) {
            std::borrow::Cow::Borrowed(_) => None,
            std::borrow::Cow::Owned(payload) => Some(StaticMeshAsset {
                payload,
                ..asset.clone()
            }),
        };
        let asset = expanded.as_ref().unwrap_or(asset);
        let data = resources::mesh_data(&asset.payload, resources)?;
        let mesh = upload_static_mesh(&self.gpu, asset, data)?;
        self.install_static_mesh(asset, mesh)
    }

    /// A payload of cubes as a mesh that draws from its faces; none where it
    /// is to draw from streams (`cube_pages.rs`).
    fn cube_mesh(&mut self, payload: &render_model::MeshPayloadDescriptor) -> Option<GpuMesh> {
        let render_model::MeshPayloadSource::CubeFaces(cubes) = &payload.source else {
            return None;
        };
        let more = payload.layer_weights.is_some()
            || payload.morph.is_some()
            || payload.product_data.is_some()
            || payload.water_bed.is_some()
            || payload.billboard;
        if more || self.options.cube_triangles {
            return None;
        }
        let ranges = (self.cube_pages).mesh(&self.gpu, &self.terrain_pages, cubes)?;
        let bounds = Aabb {
            min: payload.bounds.min.into(),
            max: payload.bounds.max.into(),
        };
        let geometry = Arc::new(CpuGeometry::Cubes((**cubes).clone()));
        Some(GpuMesh {
            groups: drawn_groups(payload),
            texture_space: payload.texture_space,
            vertex_occlusion: payload.vertex_occlusion,
            place: Some(ranges.place),
            cubes: Some(ranges.page),
            closed_solid: payload.closed_solid.is_some(),
            non_occluding_slots: payload.closed_solid.clone().unwrap_or_default(),
            ..GpuMesh::plain(ranges.vertices, ranges.indices, geometry, bounds)
        })
    }

    /// Take in an uploaded static mesh: its instances and scatter patches
    /// draw it, including those that arrived before it.
    fn install_static_mesh(
        &mut self,
        asset: &StaticMeshAsset,
        mut mesh: GpuMesh,
    ) -> Result<(), String> {
        let id = self.tables.names.id(&asset.asset);
        mesh.slots = self.tables.names.of_slots(&asset.material_slots);
        self.tables.static_meshes.insert(id, Arc::new(mesh));
        // Its instances and scatter patches draw it, including those that
        // arrived before it (scatter patches come from another service's
        // frames than the mesh's appearance), and its cards bake again.
        self.renew_impostors(&asset.asset);
        self.rebuild_users(&[id]);
        Ok(())
    }

    /// A morphing mesh's part row under `handle`: the morph's range and its
    /// parent's focus in the node's own x and z; whole without a focus.
    fn morph_fade(&self, handle: RenderHandle, morph: &crate::tables::MorphStream) -> [f32; 4] {
        let Some(node) = self.tables.nodes.get(&handle) else {
            return [0.0; 4];
        };
        let focus = node
            .parent
            .and_then(|parent| self.tables.nodes.get(&parent))
            .and_then(|parent| parent.morph_focus);
        match focus {
            Some([x, z]) => {
                let origin = node.local.w_axis;
                [
                    morph.start,
                    morph.end,
                    (x - f64::from(origin.x)) as f32,
                    (z - f64::from(origin.z)) as f32,
                ]
            }
            None => [0.0; 4],
        }
    }

    /// What a morphing mesh's part under `handle` carries beside its fade
    /// (`Part::instance`): its corners' floors, two to a word, and then its
    /// width, or its page and `owner`.
    fn morph_instance(&self, handle: RenderHandle, mesh: &GpuMesh, owner: u32) -> [f32; 4] {
        let [a, b, c, d] = self
            .tables
            .nodes
            .get(&handle)
            .map_or([0; 4], |node| node.morph_floors);
        let [x, y] = [a | b << 14, c | d << 14].map(crate::tables::row_word);
        match &mesh.terrain {
            Some(page) => [
                x,
                y,
                crate::tables::row_word(page.base()),
                crate::tables::row_word(owner),
            ],
            None => [x, y, mesh.bounds.max.x - mesh.bounds.min.x, 0.0],
        }
    }

    /// Rewrite the morph rows of `handle`'s parts (its focus, its floors or
    /// its place moved).
    fn refresh_morph(&mut self, handle: RenderHandle) {
        let Some(node) = self.tables.nodes.get(&handle) else {
            return;
        };
        let rows: Vec<(crate::tables::PartId, [f32; 4], [f32; 4])> = node
            .parts
            .iter()
            .filter_map(|id| {
                let part = self.tables.parts.meta[*id as usize].as_ref()?;
                // An animated mesh has no coarser level to morph to.
                let animated = matches!(
                    part.mesh,
                    MeshRef::AnimatedRigid(..) | MeshRef::AnimatedSkinned(..)
                );
                let mesh = (!animated).then(|| self.part_mesh(part))??;
                let fade = self.morph_fade(handle, mesh.morph.as_ref()?);
                Some((*id, fade, self.morph_instance(handle, mesh, part.owner)))
            })
            .collect();
        for (id, fade, instance) in rows {
            self.tables.parts.set_morph(id, fade, instance);
        }
    }

    pub(crate) fn upload_vertices(
        &self,
        label: &str,
        vertices: &[f32],
        indices: &[u32],
        topology: Topology,
        groups: Vec<(u16, u32, u32)>,
    ) -> Result<GpuMesh, String> {
        upload_vertices(&self.gpu, label, vertices, indices, topology, groups)
    }
}

/// Upload decoded pixels with the descriptor's colour space and sampler
/// modes; a metadata-only descriptor becomes a 1×1 white texture.
fn upload_texture(
    gpu: &crate::Gpu,
    descriptor: &TextureDescriptor,
    image: Option<&resources::DecodedImage>,
) -> Result<GpuTexture, String> {
    let label = descriptor.id.as_str();
    let srgb = descriptor
        .payload
        .as_ref()
        .is_none_or(|payload| payload.color_space == TextureColorSpace::Srgb);
    let (width, height, pixels) = match image {
        Some(image) => (image.width, image.height, image.rgba.as_slice()),
        None => (1, 1, &[255u8; 4][..]),
    };
    upload_rgba_texture(
        gpu,
        label,
        width,
        height,
        pixels,
        srgb,
        descriptor.filter != TextureFilter::Linear,
        descriptor.wrap == TextureWrap::Repeat,
        descriptor.filter != TextureFilter::Nearest,
    )
}

/// The texture's colours as the indirect light reads them.
fn thumb_of(texture: &TextureDescriptor, image: &resources::DecodedImage) -> crate::probes::Thumb {
    let srgb = texture
        .payload
        .as_ref()
        .is_none_or(|payload| payload.color_space == TextureColorSpace::Srgb);
    crate::probes::Thumb::of(&image.rgba, image.width, image.height, srgb)
}

/// A static mesh's streams uploaded as it draws them.
pub(crate) fn upload_static_mesh(
    gpu: &crate::Gpu,
    asset: &StaticMeshAsset,
    data: resources::MeshData,
) -> Result<GpuMesh, String> {
    let mut mesh = upload_mesh(gpu, &asset.asset, data, drawn_groups(&asset.payload))?;
    mesh.billboard = asset.payload.billboard;
    mesh.vertex_occlusion = asset.payload.vertex_occlusion;
    if let Some(non_occluding) = &asset.payload.closed_solid {
        mesh.closed_solid = true;
        mesh.non_occluding_slots = non_occluding.clone();
    }
    attach_layer_weights(gpu, &mut mesh, &asset.payload, &asset.asset)?;
    mesh.texture_space = asset.payload.texture_space;
    attach_morph(gpu, &mut mesh, &asset.payload, &asset.asset)?;
    attach_product_data(gpu, &mut mesh, &asset.payload, &asset.asset)?;
    attach_water_bed(gpu, &mut mesh, &asset.payload, &asset.asset)?;
    Ok(mesh)
}

/// A mesh that draws from its faces, with vertex streams instead.
pub(crate) fn as_streams(gpu: &crate::Gpu, mesh: &GpuMesh) -> Result<GpuMesh, String> {
    let CpuGeometry::Cubes(cubes) = &*mesh.cpu else {
        return Err("a mesh without faces".to_owned());
    };
    let data = resources::MeshData::Cubes(cubes.clone());
    let mut streams = upload_mesh(gpu, "cubes as streams", data, mesh.groups.clone())?;
    streams.slots.clone_from(&mesh.slots);
    streams.vertex_occlusion = mesh.vertex_occlusion;
    streams.closed_solid = mesh.closed_solid;
    streams.non_occluding_slots = mesh.non_occluding_slots.clone();
    Ok(streams)
}

/// Upload a payload's morph targets as the mesh's second stream, its
/// bounds grown to hold every target.
fn attach_morph(
    gpu: &crate::Gpu,
    mesh: &mut GpuMesh,
    payload: &render_model::MeshPayloadDescriptor,
    label: &str,
) -> Result<(), String> {
    let Some(morph) = &payload.morph else {
        return Ok(());
    };
    let device = &gpu.device;
    let targets = crate::gpu::allocating(device, || {
        crate::gpu::buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::cast_slice(&morph.targets),
                usage: wgpu::BufferUsages::VERTEX,
            },
        )
    })
    .map_err(|error| format!("{label}'s morph targets could not be uploaded: {error}"))?;
    for (position, target) in mesh
        .cpu
        .positions()
        .iter()
        .zip(morph.targets.as_chunks::<3>().0)
    {
        mesh.bounds
            .include(*position + Vec3::new(0.0, target[0], 0.0));
    }
    mesh.morph = Some(crate::tables::MorphStream {
        targets: Some(targets),
        start: morph.start,
        end: morph.end,
    });
    Ok(())
}

/// Upload a payload's terrain layer weights (a voxel chunk's or heightfield
/// tile's, or a product mesh's own) and take its palette.
fn attach_layer_weights(
    gpu: &crate::Gpu,
    mesh: &mut GpuMesh,
    payload: &render_model::MeshPayloadDescriptor,
    label: &str,
) -> Result<(), String> {
    let Some(weights) = &payload.layer_weights else {
        return Ok(());
    };
    let device = &gpu.device;
    let shared = match (&gpu.meshes, &mut mesh.place) {
        (Some(arena), Some(place)) => arena.layer_weights(gpu, place, weights),
        _ => None,
    };
    mesh.layer_weights = Some(match shared {
        Some(shared) => shared,
        None => {
            let own = crate::gpu::allocating(device, || {
                crate::gpu::buffer_init(
                    device,
                    &wgpu::util::BufferInitDescriptor {
                        label: Some(label),
                        contents: &weights[..],
                        usage: wgpu::BufferUsages::VERTEX,
                    },
                )
            })
            .map_err(|error| format!("{label}'s layer weights could not be uploaded: {error}"))?;
            crate::arena::BufferRange::own(own)
        }
    });
    mesh.layer_palette = crate::tables::packed_palette(&payload.layer_palette);
    Ok(())
}

/// Upload a payload's water channel bed.
fn attach_water_bed(
    gpu: &crate::Gpu,
    mesh: &mut GpuMesh,
    payload: &render_model::MeshPayloadDescriptor,
    label: &str,
) -> Result<(), String> {
    let Some(bed) = &payload.water_bed else {
        return Ok(());
    };
    let device = &gpu.device;
    let buffer = crate::gpu::allocating(device, || {
        crate::gpu::buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::cast_slice(bed),
                usage: wgpu::BufferUsages::VERTEX,
            },
        )
    })
    .map_err(|error| format!("{label}'s water bed could not be uploaded: {error}"))?;
    mesh.water_bed = Some(buffer);
    Ok(())
}

/// Upload a payload's product data.
fn attach_product_data(
    gpu: &crate::Gpu,
    mesh: &mut GpuMesh,
    payload: &render_model::MeshPayloadDescriptor,
    label: &str,
) -> Result<(), String> {
    let Some(data) = &payload.product_data else {
        return Ok(());
    };
    let device = &gpu.device;
    let buffer = crate::gpu::allocating(device, || {
        crate::gpu::buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::cast_slice(data),
                usage: wgpu::BufferUsages::VERTEX,
            },
        )
    })
    .map_err(|error| format!("{label}'s product data could not be uploaded: {error}"))?;
    mesh.product_data = Some(buffer);
    Ok(())
}

/// Upload a payload's triangles.
fn upload_mesh(
    gpu: &crate::Gpu,
    label: &str,
    data: resources::MeshData,
    groups: Vec<(u16, u32, u32)>,
) -> Result<GpuMesh, String> {
    let (vertices, geometry) = match data {
        resources::MeshData::Streams(streams) => {
            let vertices = stream_vertices(&streams);
            let geometry = CpuGeometry::Shared(streams.positions, streams.indices);
            (vertices, geometry)
        }
        resources::MeshData::Cubes(cubes) => {
            let vertices = cube_vertices(&cubes);
            (vertices, CpuGeometry::Cubes(cubes))
        }
    };
    let mut mesh = upload_geometry(gpu, label, vertices.as_flattened(), geometry)?;
    mesh.groups = groups;
    Ok(mesh)
}

/// A stream the mesh lacks, or that ends early, leaves these: a normal up, no
/// texture coordinates and white.
fn stream_vertices(streams: &resources::MeshStreams) -> Vec<[f32; VERTEX_FLOATS]> {
    let mut vertices: Vec<[f32; VERTEX_FLOATS]> = streams
        .positions
        .as_chunks::<3>()
        .0
        .iter()
        .map(|[x, y, z]| [*x, *y, *z, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0])
        .collect();
    for (vertex, normal) in vertices.iter_mut().zip(streams.normals.as_chunks::<3>().0) {
        vertex[3..6].copy_from_slice(normal);
    }
    for (vertex, uv) in vertices
        .iter_mut()
        .zip(streams.uvs.iter().flat_map(|uvs| uvs.as_chunks::<2>().0))
    {
        vertex[6..8].copy_from_slice(uv);
    }
    for (vertex, color) in vertices.iter_mut().zip(
        streams
            .colors
            .iter()
            .flat_map(|colors| colors.as_chunks::<4>().0),
    ) {
        vertex[8..12].copy_from_slice(color);
    }
    vertices
}

fn cube_vertices(cubes: &CubeFacesPayload) -> Vec<[f32; VERTEX_FLOATS]> {
    let mut vertices = Vec::with_capacity(cubes.faces.len() * FACE_VERTICES);
    for (face, corners) in cubes.faces.iter().zip(cubes.vertices()) {
        let [nx, ny, nz] = svc_cube_faces::normal(*face);
        vertices.extend(corners.map(|corner| {
            let ([x, y, z], [u, v]) = (corner.position, corner.tile);
            [x, y, z, nx, ny, nz, u, v, 1.0, 1.0, 1.0, corner.light]
        }));
    }
    vertices
}

pub(crate) fn upload_vertices(
    gpu: &crate::Gpu,
    label: &str,
    vertices: &[f32],
    indices: &[u32],
    topology: Topology,
    groups: Vec<(u16, u32, u32)>,
) -> Result<GpuMesh, String> {
    let positions = vertices.as_chunks::<VERTEX_FLOATS>().0.iter();
    let positions = positions.map(|vertex| Vec3::new(vertex[0], vertex[1], vertex[2]));
    let geometry = CpuGeometry::new(positions.collect(), indices.to_vec());
    let mut mesh = upload_geometry(gpu, label, vertices, geometry)?;
    (mesh.topology, mesh.groups) = (topology, groups);
    Ok(mesh)
}

/// Upload `vertices` and the geometry's indices, as triangles in no group.
fn upload_geometry(
    gpu: &crate::Gpu,
    label: &str,
    vertices: &[f32],
    geometry: CpuGeometry,
) -> Result<GpuMesh, String> {
    // A mesh the device has no room for is refused, and what draws it draws
    // nothing.
    let ranges = crate::arena::upload(gpu, label, vertices, &geometry.indices())?;
    let mut bounds = Aabb::EMPTY;
    for vertex in vertices.as_chunks::<VERTEX_FLOATS>().0 {
        bounds.include(Vec3::new(vertex[0], vertex[1], vertex[2]));
    }
    Ok(GpuMesh {
        place: ranges.place,
        ..GpuMesh::plain(ranges.vertices, ranges.indices, Arc::new(geometry), bounds)
    })
}

/// The groups a payload draws: material slot, first index and count.
fn drawn_groups(payload: &render_model::MeshPayloadDescriptor) -> Vec<(u16, u32, u32)> {
    (payload.groups.iter())
        .map(|group| (group.material_slot, group.start, group.count))
        .collect()
}

/// Upload RGBA8 pixels (sRGB or linear) with nearest or linear magnification
/// and repeat or clamp wrapping. With `mipmaps`, the full mip chain is built
/// for material sampling, which minifies trilinearly; every other user samples
/// the base level.
#[allow(clippy::too_many_arguments)]
pub(crate) fn upload_rgba_texture(
    gpu: &crate::Gpu,
    label: &str,
    width: u32,
    height: u32,
    pixels: &[u8],
    srgb: bool,
    nearest: bool,
    repeat: bool,
    mipmaps: bool,
) -> Result<GpuTexture, String> {
    let chain;
    let (levels, pixels) = if mipmaps && width.max(height) > 1 {
        chain = resources::mip_chain(width, height, pixels, srgb);
        (chain.0, chain.1.as_slice())
    } else {
        (1, pixels)
    };
    // A decoded image past the device's texture size (or memory) is a wgpu
    // error, which panics outside an error scope (`gpu.rs`): it is refused.
    let texture = crate::gpu::allocating(&gpu.device, || {
        gpu.device.create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: crate::target::extent(width, height),
                mip_level_count: levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: if srgb {
                    wgpu::TextureFormat::Rgba8UnormSrgb
                } else {
                    wgpu::TextureFormat::Rgba8Unorm
                },
                // Decals copy several atlases into shared pages (`decals.rs`).
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            pixels,
        )
    })
    .map_err(|error| format!("{label} ({width}x{height}) could not be uploaded: {error}"))?;
    Ok(GpuTexture {
        size: (width, height),
        repeat,
        nearest,
        view: texture.create_view(&wgpu::TextureViewDescriptor {
            mip_level_count: Some(1),
            ..Default::default()
        }),
        sampler: texture_sampler(gpu, label, nearest, repeat, false),
        mipped: (levels > 1).then(|| {
            (
                texture.create_view(&Default::default()),
                texture_sampler(gpu, label, nearest, repeat, true),
            )
        }),
        texture,
    })
}

/// A texture's sampler: its base level (`mipped` false) or its mip chain,
/// magnified `nearest` or linear, repeating or clamped to its edge.
pub(crate) fn texture_sampler(
    gpu: &crate::Gpu,
    label: &str,
    nearest: bool,
    repeat: bool,
    mipped: bool,
) -> wgpu::Sampler {
    let filter = if nearest {
        wgpu::FilterMode::Nearest
    } else {
        wgpu::FilterMode::Linear
    };
    let address = if repeat {
        wgpu::AddressMode::Repeat
    } else {
        wgpu::AddressMode::ClampToEdge
    };
    // Mipmaps minify trilinearly. Anisotropic filtering keeps grazing
    // surfaces sharp but needs every filter linear, so a nearest-magnified
    // texture goes without it, as does every texture on a software adapter.
    let (min_filter, mipmap_filter, anisotropy_clamp) = if mipped {
        (
            wgpu::FilterMode::Linear,
            wgpu::MipmapFilterMode::Linear,
            if nearest || gpu.is_software() {
                1
            } else {
                MATERIAL_ANISOTROPY
            },
        )
    } else {
        (filter, wgpu::MipmapFilterMode::Nearest, 1)
    };
    gpu.device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        address_mode_u: address,
        address_mode_v: address,
        mag_filter: filter,
        min_filter,
        mipmap_filter,
        anisotropy_clamp,
        ..Default::default()
    })
}

/// Whether a part of `features` on `layer` is lit as what is held
/// (`Features::HELD`).
fn held_light(features: Features, layer: RenderLayer) -> bool {
    ViewLayer::of(layer) == ViewLayer::Viewmodel && !features.contains(Features::UNLIT)
}

/// Whether a material waits: a texture it samples is being prepared
/// (`prepare.rs`), which is its batch's work from now on, whichever batch
/// started it (`Preparation::join`).
fn material_waits(
    preparation: &mut crate::prepare::Preparation,
    descriptor: &RenderMaterialDescriptor,
) -> bool {
    if !preparation.awaits(Wait::All) {
        return false;
    }
    (descriptor.textures()).fold(false, |waits, id| preparation.join(id) | waits)
}

/// What a material bind group's uniform carries.
pub(crate) struct MaterialParams {
    pub roughness: f32,
    /// Alpha-masked below this cutoff.
    pub alpha_cutoff: Option<f32>,
    pub unlit: bool,
    pub flat_shading: bool,
    /// Wetness passes it by (`MaterialUniform.weather`).
    pub keep_dry: bool,
    /// Its scatter copies sink and pale under snow (`MaterialUniform.weather`).
    pub sinks_under_snow: bool,
    /// The roughness up to which it reflects the scene (`SCREEN_REFLECTION`,
    /// `MaterialUniform.weather`); 0 for none.
    pub screen_reflection: f32,
    /// Thin glass refraction strength (0 to 1; 0 for none, `GLASS_REFRACTION`,
    /// `MaterialUniform.water_refraction.x` on non-water blended materials).
    pub refraction: f32,
    /// Coloured sunlight transmitted through a blended material's shadow
    /// (`MaterialUniform.water_absorption.rgb` on non-water materials).
    pub shadow_transmission: [f32; 3],
    /// Its own alpha, 1 for one that does not blend.
    pub alpha: f32,
    /// A leaf surface (`FOLIAGE`).
    pub foliage: Option<render_model::MaterialFoliageDescriptor>,
    /// Sway in the scene's wind (`rusty::wind`).
    pub wind: Option<render_model::MaterialWindDescriptor>,
    /// A water surface (`world.wgsl` `water_surface`); its textures are in
    /// `product_textures`.
    pub water: Option<render_model::MaterialWaterDescriptor>,
    pub metalness: f32,
    pub voxel_surface: Option<VoxelSurfaceUniform>,
    /// Triplanar blend sharpness.
    pub triplanar: Option<f32>,
    /// Stochastic tiling's blend contrast.
    pub stochastic_tiling: Option<f32>,
    /// A product shader's parameters (`material.parameters`).
    pub parameters: [[f32; 4]; render_model::MATERIAL_SHADER_PARAMETERS],
    /// A product shader's own textures (`product_map_a`, `product_map_b`).
    pub product_textures: [Option<String>; 2],
    pub maps: MaterialMaps,
    /// It draws a mesh's cards (`IMPOSTOR`, `impostor.rs`): its maps are
    /// their atlases.
    pub card: Option<CardParams>,
    /// Terrain layers 1 to 31 over the material's own (a voxel surface's),
    /// drawn from its layer arrays (`layers.rs`).
    pub terrain_layers: Option<TerrainLayerParams>,
    /// The soft ground of each of its layers, 0 for none
    /// (`MaterialUniform.soft`).
    pub soft: [u8; render_model::SOFT_LAYERS],
    /// Whether the snow that falls on it is soft ground.
    pub soft_snow: bool,
}

/// How a card's material draws.
#[derive(Clone, Copy)]
pub(crate) struct CardParams {
    /// It writes the depth of the mesh it shows (`IMPOSTOR_DEPTH`).
    pub depth: bool,
}

/// A material's terrain layers 1 to 31 and their weight contrast.
#[derive(Clone)]
pub(crate) struct TerrainLayerParams {
    pub layers: Vec<TerrainLayerSlot>,
    pub contrast: f32,
}

#[derive(Clone)]
pub(crate) struct TerrainLayerSlot {
    pub texture: String,
    pub surface: VoxelSurfaceUniform,
    /// Its colour as a share of the material's own, which its parts' rows
    /// carry, and how much rougher than the material it is.
    pub look: [f32; 4],
    /// The normal map's texture and scale.
    pub normal: Option<(String, f32)>,
}

impl TerrainLayerParams {
    /// `material`'s layers, each one's tiling resolved against its texture's
    /// size, if retained.
    pub(crate) fn of(
        material: &RenderMaterialDescriptor,
        layers: &render_model::MaterialTerrainLayersDescriptor,
        texture_size: impl Fn(&str) -> Option<(u32, u32)>,
    ) -> Self {
        Self {
            layers: layers
                .layers
                .iter()
                .map(|layer| TerrainLayerSlot {
                    texture: layer.voxel_surface.texture().to_owned(),
                    surface: VoxelSurfaceUniform::resolve(
                        &layer.voxel_surface,
                        texture_size(layer.voxel_surface.texture()),
                    ),
                    look: {
                        let (own, _) = instance_colors(material, None);
                        let color = layer.color;
                        let [r, g, b] = std::array::from_fn(|channel| {
                            color.map_or(1.0, |color| color[channel] / own[channel])
                        });
                        let roughness = layer.roughness.unwrap_or(material.roughness);
                        [r, g, b, roughness - material.roughness]
                    },
                    normal: layer
                        .normal_map
                        .as_ref()
                        .map(|map| (map.texture.clone(), map.scale)),
                })
                .collect(),
            contrast: layers.contrast,
        }
    }
}

/// A GLB material's texture maps beyond its base colour, and each slot's uv
/// transform. Engine materials have none.
#[derive(Clone, Default)]
pub(crate) struct MaterialMaps {
    pub base: Option<UvTransform>,
    /// The uv set (0 or 1) the base colour texture reads.
    pub base_tex_coord: u32,
    /// Multiplies the part's emission.
    pub emissive: Option<MapSlot>,
    /// With the normal scale.
    pub normal: Option<(MapSlot, f32)>,
    /// With the occlusion strength.
    pub occlusion: Option<(MapSlot, f32)>,
    /// The occlusion map is packed occlusion, roughness, metalness: its
    /// green and blue multiply the roughness and metalness (`ORM_MAP`).
    pub occlusion_roughness_metalness: bool,
}

/// A map's retained texture (linear for normal and occlusion data) and uv
/// transform.
#[derive(Clone)]
pub(crate) struct MapSlot {
    pub texture: String,
    pub transform: UvTransform,
    /// The uv set (0 or 1) it reads.
    pub tex_coord: u32,
}

impl MaterialParams {
    /// A retained material's uniform. A voxel surface's own alpha policy
    /// applies to it.
    pub(crate) fn of(
        descriptor: &RenderMaterialDescriptor,
        texture_size: Option<(u32, u32)>,
    ) -> Self {
        let cutoff = match (&descriptor.voxel_surface, descriptor.alpha_mode) {
            (Some(surface), _) => match surface.alpha_mode {
                VoxelSurfaceAlphaModeDescriptor::Mask { cutoff } => Some(cutoff),
                _ => None,
            },
            (None, MaterialAlphaModeDescriptor::Mask { cutoff }) => Some(cutoff),
            (None, _) => None,
        };
        let voxel_surface = descriptor
            .voxel_surface
            .as_ref()
            .map(|surface| VoxelSurfaceUniform::resolve(surface, texture_size));
        // A voxel surface tiles by its own mapping.
        let transform = descriptor
            .texture_transform
            .filter(|_| voxel_surface.is_none())
            .map(|transform| UvTransform::of(transform.offset, 0.0, transform.scale));
        Self {
            // The raster shading clamps roughness; the ray-traced rows take
            // it as given, and outside 0 to 1 their lobe weights go negative.
            roughness: descriptor.roughness.clamp(0.0, 1.0),
            alpha_cutoff: cutoff,
            unlit: descriptor.unlit,
            flat_shading: descriptor.flat_shading,
            keep_dry: descriptor.keep_dry,
            sinks_under_snow: descriptor.sinks_under_snow,
            screen_reflection: descriptor.screen_reflection,
            refraction: if blends(descriptor) && descriptor.water.is_none() {
                descriptor.refraction.clamp(0.0, 1.0)
            } else {
                0.0
            },
            shadow_transmission: if blends(descriptor) && descriptor.water.is_none() {
                descriptor.shadow_transmission.map(|v| v.clamp(0.0, 1.0))
            } else {
                [0.0; 3]
            },
            alpha: if blends(descriptor) {
                descriptor.color[3] * descriptor.texture_tint[3]
            } else {
                1.0
            },
            foliage: descriptor.foliage,
            wind: descriptor.wind,
            water: descriptor.water.clone(),
            // Metalness outside 0 to 1 would turn a lobe's weight negative.
            metalness: descriptor.metalness.clamp(0.0, 1.0),
            voxel_surface,
            triplanar: descriptor.triplanar.map(|triplanar| triplanar.sharpness),
            stochastic_tiling: descriptor
                .stochastic_tiling
                .filter(|_| voxel_surface.is_none())
                .map(|tiling| tiling.contrast),
            parameters: match (&descriptor.shader, &descriptor.billboard) {
                (Some(shader), _) => shader.parameters,
                (None, Some(billboard)) => billboard_parameters(billboard),
                (None, None) => Default::default(),
            },
            // A water's foam and ripple textures take the shader slots.
            product_textures: {
                let [a, b] = descriptor
                    .shader
                    .as_ref()
                    .map_or([None, None], |shader| shader.textures.clone());
                match &descriptor.water {
                    Some(water) => [
                        water.foam_texture.clone().or(a),
                        water.ripple_texture.clone().or(b),
                    ],
                    None => [a, b],
                }
            },
            card: None,
            terrain_layers: None,
            soft: Default::default(),
            soft_snow: false,
            maps: MaterialMaps {
                normal: descriptor.normal_map.as_ref().map(|map| {
                    (
                        MapSlot {
                            texture: map.texture.clone(),
                            transform: transform.unwrap_or(UvTransform::IDENTITY),
                            tex_coord: 0,
                        },
                        map.scale,
                    )
                }),
                emissive: descriptor.emission_map.as_ref().map(|map| MapSlot {
                    texture: map.texture.clone(),
                    transform: transform.unwrap_or(UvTransform::IDENTITY),
                    tex_coord: 0,
                }),
                occlusion: descriptor.occlusion_map.as_ref().map(|map| {
                    (
                        MapSlot {
                            texture: map.texture.clone(),
                            transform: transform.unwrap_or(UvTransform::IDENTITY),
                            tex_coord: 0,
                        },
                        map.strength,
                    )
                }),
                occlusion_roughness_metalness: descriptor
                    .occlusion_map
                    .as_ref()
                    .is_some_and(|map| map.roughness_metalness),
                base: transform,
                ..MaterialMaps::default()
            },
        }
    }

    /// The standard shader features the material compiles in. An unlit
    /// material reads no maps beyond its base colour.
    pub(crate) fn features(&self) -> Features {
        if let Some(card) = self.card {
            // Its maps are read by `rusty::card`, on selected copies alone.
            return (Features::IMPOSTOR
                | Features::SCATTER
                | Features::SCATTER_SELECTED
                | Features::MASK)
                .with(Features::IMPOSTOR_DEPTH, card.depth)
                .with(Features::WIND, self.wind.is_some())
                .with(Features::FOLIAGE, self.foliage.is_some());
        }
        let soft_ground = self.water.is_none()
            && !self.unlit
            && (self.soft_snow || self.soft.iter().any(|ground| *ground != 0));
        let base = Features::default()
            .with(Features::MASK, self.alpha_cutoff.is_some())
            .with(Features::VOXEL_SURFACE, self.voxel_surface.is_some())
            .with(Features::TRIPLANAR, self.triplanar.is_some())
            .with(
                Features::STOCHASTIC_TILING,
                self.stochastic_tiling.is_some(),
            )
            .with(Features::WIND, self.wind.is_some())
            .with(Features::WATER, self.water.is_some())
            .with(
                Features::SCREEN_REFLECTION,
                self.screen_reflection > 0.0 && !self.unlit,
            )
            .with(
                Features::GLASS_REFRACTION,
                self.refraction > 0.0 && self.water.is_none() && !soft_ground,
            )
            .with(
                Features::WATER_SCENE,
                self.water
                    .as_ref()
                    .is_some_and(render_model::MaterialWaterDescriptor::reads_scene),
            );
        if self.unlit {
            return base | Features::UNLIT;
        }
        let layers = self
            .terrain_layers
            .as_ref()
            .filter(|_| self.voxel_surface.is_some());
        let layer_normals =
            layers.is_some_and(|layers| layers.layers.iter().any(|layer| layer.normal.is_some()));
        // Water reads its normal maps itself, scrolled over the ground.
        base.with(
            Features::NORMAL_MAP,
            !self.flat_shading
                && self.water.is_none()
                && (self.maps.normal.is_some() || layer_normals),
        )
        .with(Features::FLAT_SHADING, self.flat_shading)
        .with(
            Features::FOLIAGE,
            self.foliage.is_some() && self.water.is_none(),
        )
        .with(Features::EMISSIVE_MAP, self.maps.emissive.is_some())
        .with(
            Features::OCCLUSION_MAP,
            self.maps.occlusion.is_some() && !self.maps.occlusion_roughness_metalness,
        )
        .with(
            Features::ORM_MAP,
            self.maps.occlusion.is_some() && self.maps.occlusion_roughness_metalness,
        )
        .with(Features::TERRAIN_LAYERS, layers.is_some())
        .with(Features::SOFT_GROUND, soft_ground)
    }
}

/// The passes a material draws in.
pub(crate) fn material_passes(descriptor: &RenderMaterialDescriptor) -> &'static [Pass] {
    match (blends(descriptor), descriptor.double_sided) {
        (false, false) => &[Pass::Opaque, Pass::OpaqueMirrored],
        (false, true) => &[Pass::OpaqueDoubleSided],
        (true, false) => &[Pass::Blend, Pass::BlendMirrored],
        (true, true) => &[Pass::BlendDoubleSided],
    }
}

/// What a shader variant is prepared as (`prepare.rs`): one for each feature
/// set, passes and layer.
fn variant_id(features: Features, passes: &[Pass], layer: ViewLayer) -> String {
    format!("variant {features:?} {passes:?} {layer:?}")
}

/// Whether a retained material draws alpha-blended.
pub(crate) fn blends(descriptor: &RenderMaterialDescriptor) -> bool {
    match &descriptor.voxel_surface {
        Some(surface) => surface.alpha_mode == VoxelSurfaceAlphaModeDescriptor::Blend,
        None => descriptor.alpha_mode == MaterialAlphaModeDescriptor::Blend,
    }
}

/// The textures a material binds after its albedo: emissive, normal and
/// occlusion maps, and a product shader's two maps (white where the material
/// has none).
pub(crate) struct MapTextures<'a> {
    pub emissive: &'a GpuTexture,
    pub normal: &'a GpuTexture,
    pub occlusion: &'a GpuTexture,
    pub product: [&'a GpuTexture; 2],
    /// The terrain layer arrays (`layers.rs`).
    pub layers: &'a crate::layers::LayerArrays,
}

pub(crate) fn material_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    params: &MaterialParams,
    texture: &GpuTexture,
    maps: &MapTextures<'_>,
) -> wgpu::BindGroup {
    use material_float::*;
    let mut floats = [0f32; MATERIAL_UNIFORM_BYTES / 4];
    floats[ROUGHNESS] = params.roughness;
    floats[ALPHA_CUTOFF] = params.alpha_cutoff.unwrap_or(0.0);
    floats[METALNESS] = params.metalness;
    // Under layers with normal maps, a material without its own reads a flat
    // normal from white at scale 0.
    let flat_scale = if params.terrain_layers.is_some() {
        0.0
    } else {
        1.0
    };
    floats[NORMAL_SCALE] = params
        .maps
        .normal
        .as_ref()
        .map_or(flat_scale, |(_, scale)| *scale);
    if let Some(surface) = &params.voxel_surface {
        floats[TILE..TILE + 2].copy_from_slice(&surface.tile_scale);
        floats[TILE + 2..TILE + 4].copy_from_slice(&surface.tile_origin);
        floats[SAMPLE_RECT..SAMPLE_RECT + 2].copy_from_slice(&surface.uv_min);
        floats[SAMPLE_RECT + 2..SAMPLE_RECT + 4].copy_from_slice(&surface.uv_max);
    }
    let transforms = [
        params.maps.base,
        params.maps.emissive.as_ref().map(|map| map.transform),
        params.maps.normal.as_ref().map(|(map, _)| map.transform),
        params.maps.occlusion.as_ref().map(|(map, _)| map.transform),
    ];
    for (slot, transform) in transforms.into_iter().enumerate() {
        let [a, b, c, d, e, f] = transform.unwrap_or(UvTransform::IDENTITY).0;
        let start = UV_TRANSFORMS + slot * 8;
        floats[start..start + 3].copy_from_slice(&[a, b, c]);
        floats[start + 4..start + 7].copy_from_slice(&[d, e, f]);
    }
    let sets = [
        params.maps.base_tex_coord,
        params.maps.emissive.as_ref().map_or(0, |map| map.tex_coord),
        params
            .maps
            .normal
            .as_ref()
            .map_or(0, |(map, _)| map.tex_coord),
        params
            .maps
            .occlusion
            .as_ref()
            .map_or(0, |(map, _)| map.tex_coord),
    ];
    for (slot, set) in sets.into_iter().enumerate() {
        floats[TEX_COORDS + slot] = f32::from_bits(set);
    }
    floats[FACTORS] = params
        .maps
        .occlusion
        .as_ref()
        .map_or(0.0, |(_, strength)| *strength);
    floats[FACTORS + 1] = params.triplanar.unwrap_or(1.0);
    floats[FACTORS + 2] = params.stochastic_tiling.unwrap_or(1.0);
    for (row, values) in params.parameters.iter().enumerate() {
        floats[PARAMETERS + row * 4..PARAMETERS + 4 + row * 4].copy_from_slice(values);
    }
    if let Some(wind) = &params.wind {
        floats[WIND] = wind.bend;
        floats[WIND + 1] = wind.flutter;
        floats[WIND + 2] = wind.bow;
    }
    if let Some(water) = &params.water {
        // Which maps the water reads: 1 foam (`product_map_a`), 2 a second
        // normal map (`product_map_b`), 4 the normal map.
        let flags = u32::from(water.foam_texture.is_some())
            | (u32::from(water.ripple_texture.is_some()) << 1)
            | (u32::from(params.maps.normal.is_some()) << 2);
        floats[FACTORS + 3] = flags as f32;
        floats[WATER_SHALLOW..WATER_SHALLOW + 3].copy_from_slice(&water.shallow_color);
        floats[WATER_SHALLOW + 3] = water.depth_scale;
        floats[WATER_DEEP..WATER_DEEP + 3].copy_from_slice(&water.deep_color);
        floats[WATER_DEEP + 3] = water.shoreline_width;
        floats[WATER_SCROLL..WATER_SCROLL + 2].copy_from_slice(&water.foam_scroll);
        floats[WATER_SCROLL + 2..WATER_SCROLL + 4].copy_from_slice(&water.normal_scroll_a);
        floats[WATER_PARAMS..WATER_PARAMS + 2].copy_from_slice(&water.normal_scroll_b);
        floats[WATER_PARAMS + 2] = water.foam_threshold;
        floats[WATER_PARAMS + 3] = water.wave_scale;
        // The ripples' scale, with or without a normal map.
        floats[NORMAL_SCALE] = water.ripple_scale;
        floats[WATER_ABSORPTION..WATER_ABSORPTION + 3].copy_from_slice(&water.absorption_color);
        floats[WATER_ABSORPTION + 3] = water.absorption_distance;
        floats[WATER_REFRACTION] = water.refraction;
    } else {
        floats[WATER_ABSORPTION..WATER_ABSORPTION + 3].copy_from_slice(&params.shadow_transmission);
        floats[WATER_REFRACTION] = params.refraction;
    }
    floats[WEATHER] = if params.keep_dry { 1.0 } else { 0.0 };
    floats[WEATHER + 1] = if params.sinks_under_snow { 1.0 } else { 0.0 };
    floats[WEATHER + 2] = params.screen_reflection;
    floats[WEATHER + 3] = params.alpha;
    if let Some(foliage) = &params.foliage {
        floats[FOLIAGE..FOLIAGE + 3].copy_from_slice(&foliage.transmission);
    }
    for (word, layers) in params.soft.chunks(8).enumerate() {
        let packed = (layers.iter().rev()).fold(0, |word, ground| word << 4 | u32::from(*ground));
        floats[SOFT + word] = f32::from_bits(packed);
    }
    let uniform: &[u8] = bytemuck::cast_slice(&floats);
    let buffer = crate::gpu::buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: uniform,
            usage: wgpu::BufferUsages::UNIFORM,
        },
    );
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(texture.material_binding().0),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(texture.material_binding().1),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(maps.emissive.material_binding().0),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(maps.emissive.material_binding().1),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(maps.normal.material_binding().0),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(maps.normal.material_binding().1),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(maps.occlusion.material_binding().0),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::Sampler(maps.occlusion.material_binding().1),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(maps.product[0].material_binding().0),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::Sampler(maps.product[0].material_binding().1),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(maps.product[1].material_binding().0),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::Sampler(maps.product[1].material_binding().1),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: wgpu::BindingResource::TextureView(&maps.layers.albedo),
            },
            wgpu::BindGroupEntry {
                binding: 14,
                resource: wgpu::BindingResource::TextureView(&maps.layers.normal),
            },
            wgpu::BindGroupEntry {
                binding: 15,
                resource: maps.layers.params.as_entire_binding(),
            },
        ],
    })
}

/// The unlit (primitive) and lit fallback material bind groups.
pub(crate) fn builtin_materials(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    white: &GpuTexture,
    layers: &crate::layers::LayerArrays,
) -> (wgpu::BindGroup, wgpu::BindGroup) {
    (
        material_bind_group(
            device,
            layout,
            "render-wgpu unlit",
            &MaterialParams {
                roughness: 1.0,
                alpha_cutoff: None,
                unlit: true,
                flat_shading: false,
                keep_dry: false,
                sinks_under_snow: false,
                screen_reflection: 0.0,
                refraction: 0.0,
                shadow_transmission: [0.0; 3],
                alpha: 1.0,
                foliage: None,
                wind: None,
                water: None,
                metalness: 0.0,
                voxel_surface: None,
                triplanar: None,
                stochastic_tiling: None,
                parameters: Default::default(),
                product_textures: [None, None],
                maps: MaterialMaps::default(),
                card: None,
                terrain_layers: None,
                soft: Default::default(),
                soft_snow: false,
            },
            white,
            &MapTextures {
                emissive: white,
                normal: white,
                occlusion: white,
                product: [white; 2],
                layers,
            },
        ),
        material_bind_group(
            device,
            layout,
            "render-wgpu lit fallback",
            &MaterialParams {
                roughness: FALLBACK_ROUGHNESS,
                alpha_cutoff: None,
                unlit: false,
                flat_shading: false,
                keep_dry: false,
                sinks_under_snow: false,
                screen_reflection: 0.0,
                refraction: 0.0,
                shadow_transmission: [0.0; 3],
                alpha: 1.0,
                foliage: None,
                wind: None,
                water: None,
                metalness: 0.0,
                voxel_surface: None,
                triplanar: None,
                stochastic_tiling: None,
                parameters: Default::default(),
                product_textures: [None, None],
                maps: MaterialMaps::default(),
                card: None,
                terrain_layers: None,
                soft: Default::default(),
                soft_snow: false,
            },
            white,
            &MapTextures {
                emissive: white,
                normal: white,
                occlusion: white,
                product: [white; 2],
                layers,
            },
        ),
    )
}

/// World-space light rows for the shader, in `rusty::types`' `Light` layout.
pub(crate) fn light_row(light: &LightDescriptor, world: &Mat4) -> Option<[f32; 16]> {
    let scaled = |color: [f32; 3], intensity: f32| color.map(|c| c * intensity);
    let rotate = |direction: [f32; 3]| {
        world
            .transform_vector3(crate::convert::vec3(direction))
            .normalize_or_zero()
    };
    let place = |position: [f32; 3]| world.transform_point3(crate::convert::vec3(position));
    let row = |kind: f32,
               color: [f32; 3],
               position: Vec3,
               range: f32,
               direction: Vec3,
               decay: f32,
               extra: [f32; 4]| {
        [
            color[0],
            color[1],
            color[2],
            kind,
            position.x,
            position.y,
            position.z,
            range,
            direction.x,
            direction.y,
            direction.z,
            decay,
            extra[0],
            extra[1],
            extra[2],
            extra[3],
        ]
    };
    match light {
        LightDescriptor::Ambient { enabled: false, .. }
        | LightDescriptor::Hemisphere { enabled: false, .. }
        | LightDescriptor::Directional { enabled: false, .. }
        | LightDescriptor::Point { enabled: false, .. }
        | LightDescriptor::Spot { enabled: false, .. } => None,
        LightDescriptor::Ambient {
            color, intensity, ..
        } => Some(row(
            0.0,
            scaled(*color, *intensity),
            Vec3::ZERO,
            0.0,
            Vec3::ZERO,
            0.0,
            [0.0; 4],
        )),
        // The neutral rig's row: sky colour, world up, ground colour.
        LightDescriptor::Hemisphere {
            color,
            ground_color,
            intensity,
            ..
        } => {
            let ground = scaled(*ground_color, *intensity);
            Some(row(
                1.0,
                scaled(*color, *intensity),
                Vec3::ZERO,
                0.0,
                Vec3::Y,
                0.0,
                [ground[0], ground[1], ground[2], 0.0],
            ))
        }
        LightDescriptor::Directional {
            color,
            intensity,
            direction,
            ..
        } => Some(row(
            2.0,
            scaled(*color, *intensity),
            Vec3::ZERO,
            0.0,
            rotate(*direction),
            0.0,
            [0.0; 4],
        )),
        LightDescriptor::Point {
            color,
            intensity,
            position,
            range,
            decay,
            ..
        } => Some(row(
            3.0,
            scaled(*color, *intensity),
            place(*position),
            range.unwrap_or(0.0),
            Vec3::ZERO,
            *decay,
            [0.0; 4],
        )),
        LightDescriptor::Spot {
            color,
            intensity,
            position,
            direction,
            range,
            decay,
            outer_angle_radians,
            penumbra,
            ..
        } => Some(row(
            4.0,
            scaled(*color, *intensity),
            place(*position),
            range.unwrap_or(0.0),
            rotate(*direction),
            *decay,
            [
                outer_angle_radians.cos(),
                (outer_angle_radians * (1.0 - penumbra)).cos(),
                0.0,
                0.0,
            ],
        )),
    }
}

/// A line-list index buffer with each triangle's three edges (a-b, b-c,
/// c-a). Edge `i` of a triangle range `[start, start + count)` sits at
/// `[start * 2, (start + count) * 2)`.
pub(crate) fn edge_buffer(device: &wgpu::Device, indices: &[u32]) -> wgpu::Buffer {
    let mut edges = Vec::with_capacity(indices.len() * 2);
    for triangle in indices.as_chunks::<3>().0 {
        edges.extend_from_slice(&[
            triangle[0],
            triangle[1],
            triangle[1],
            triangle[2],
            triangle[2],
            triangle[0],
        ]);
    }
    crate::gpu::buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("render-wgpu wireframe edges"),
            contents: bytemuck::cast_slice(&edges),
            usage: wgpu::BufferUsages::INDEX,
        },
    )
}

fn mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|index| a[index] * b[index])
}

fn emission(color: [f32; 3], intensity: f32) -> [f32; 3] {
    color.map(|component| component * intensity)
}

/// A part's colour and emission: its material's, with a node's instance
/// parameters for the slot over them.
pub(crate) fn instance_colors(
    descriptor: &RenderMaterialDescriptor,
    parameters: Option<&render_model::MaterialInstanceParameters>,
) -> ([f32; 4], [f32; 3]) {
    let base = parameters
        .and_then(|p| p.base_color)
        .unwrap_or(descriptor.color);
    let tint = parameters.map_or(descriptor.texture_tint, |p| p.texture_tint);
    let (color, intensity) = parameters.and_then(|p| p.emission).map_or(
        (descriptor.emission_color, descriptor.emission_intensity),
        |emission| (emission.color, emission.intensity),
    );
    let mut color_shown = mul(base, tint);
    if descriptor.terrain_layers.is_some() {
        // Its layers' colours are shares of this one, so none of it is 0.
        for channel in &mut color_shown[..3] {
            *channel = channel.max(LEAST_LAYERED_COLOR);
        }
    }
    (color_shown, emission(color, intensity))
}

/// The least a layered part's colour is in each channel: too dark to see.
const LEAST_LAYERED_COLOR: f32 = 1e-4;

/// The deterministic fallback hue for an unbound slot (golden angle,
/// HSL saturation 0.7, lightness 0.5), in linear RGB.
pub fn slot_color(slot: u16) -> [f32; 4] {
    let hue = (f32::from(slot) * 0.618_034) % 1.0;
    let (s, l) = (0.7_f32, 0.5_f32);
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let srgb = [
        channel(hue + 1.0 / 3.0),
        channel(hue),
        channel(hue - 1.0 / 3.0),
    ];
    let linear = srgb.map(crate::srgb_to_linear);
    [linear[0], linear[1], linear[2], 1.0]
}

/// The row named `name`, with its id; the id is noted in `used` whether the
/// row is defined or not, so its definition finds the node asking for it.
fn wanted<'a, T>(
    names: &mut crate::tables::Names,
    rows: &'a crate::tables::Slots<T>,
    used: &mut Vec<u32>,
    name: &str,
) -> Option<(u32, &'a T)> {
    let id = names.id(name);
    used.push(id);
    Some((id, rows.get(id)?))
}

/// The parts of a volume's node, by what each draws with, and which of the
/// volumes' materials it is of (`rusty::volume_material` `face_drawer`).
fn volume_draws(volume: &crate::volumes::VolumePart) -> Vec<(MaterialRef, u32)> {
    let whole =
        VolumeDraw::of(volume.sees).map(|draw| (MaterialRef::Volume(draw), draw.order() as u32));
    let apart = (volume.products.iter())
        .map(|cells| (MaterialRef::Cells(cells.id, cells.row.clone()), cells.place));
    whole.chain(apart).collect()
}

/// The definition material `id` draws as, if it has one: one waiting for
/// its first is noted in `waits`.
fn drawn_material<'a>(
    materials: &'a crate::tables::Materials,
    waits: &mut Vec<u32>,
    id: u32,
) -> Option<&'a Arc<MaterialRow>> {
    let row = materials.get(id);
    if row.is_none() && materials.waiting().contains_key(&id) {
        waits.push(id);
    }
    row
}

/// Remove `handle` from the users of each of `names`.
pub(crate) fn unlink_users(
    users: &mut crate::ids::IdMap<u32, crate::ids::IdSet<RenderHandle>>,
    handle: RenderHandle,
    names: &[u32],
) {
    for id in names {
        if let Some(nodes) = users.get_mut(id) {
            nodes.remove(&handle);
            if nodes.is_empty() {
                users.remove(id);
            }
        }
    }
}

fn op_name(op: &RenderDiff) -> &'static str {
    match op {
        RenderDiff::SetParentJoint { .. } => "setParentJoint",
        RenderDiff::SetMorphFocus { .. } => "setMorphFocus",
        RenderDiff::SetMorphFloors { .. } => "setMorphFloors",
        RenderDiff::Create { .. } => "create",
        RenderDiff::CreateSpriteBatch { .. } => "createSpriteBatch",
        RenderDiff::DefineVoxelVolume { .. } => "defineVoxelVolume",
        RenderDiff::UpdateVoxelVolume { .. } => "updateVoxelVolume",
        RenderDiff::ReleaseVoxelVolume { .. } => "releaseVoxelVolume",
        RenderDiff::CreateVoxelVolumeInstance { .. } => "createVoxelVolumeInstance",
        RenderDiff::DefinePartsRig { .. } => "definePartsRig",
        RenderDiff::ReleasePartsRig { .. } => "releasePartsRig",
        RenderDiff::CreatePartsRig { .. } => "createPartsRig",
        RenderDiff::SetPartsRigPose { .. } => "setPartsRigPose",
        RenderDiff::Update { .. } => "update",
        RenderDiff::Destroy { .. } => "destroy",
        RenderDiff::ReplaceMeshPayload { .. } => "replaceMeshPayload",
        RenderDiff::ReplaceMeshDistanceField { .. } => "replaceMeshDistanceField",
        RenderDiff::ChangeDetail { .. } => "changeDetail",
        RenderDiff::CreateLight { .. } => "createLight",
        RenderDiff::UpdateLight { .. } => "updateLight",
        RenderDiff::DefineMaterial { .. } => "defineMaterial",
        RenderDiff::ReleaseMaterial { .. } => "releaseMaterial",
        RenderDiff::SetMaterialInstanceParameters { .. } => "setMaterialInstanceParameters",
        RenderDiff::DefineTexture { .. } => "defineTexture",
        RenderDiff::DefineShader { .. } => "defineShader",
        RenderDiff::ReleaseShader { .. } => "releaseShader",
        RenderDiff::ReleaseTexture { .. } => "releaseTexture",
        RenderDiff::Environment(EnvironmentOp::SetStars { .. }) => "setStars",
        RenderDiff::Environment(EnvironmentOp::SetImageEffect { .. }) => "setImageEffect",
        // No other change of the environment can fail.
        RenderDiff::Environment(_) => "environment",
        RenderDiff::SetOverlaySet { .. } => "setOverlaySet",
        RenderDiff::ShowOverlaySet { .. } => "showOverlaySet",
        RenderDiff::DefineSpriteAtlas { .. } => "defineSpriteAtlas",
        RenderDiff::ReleaseSpriteAtlas { .. } => "releaseSpriteAtlas",
        RenderDiff::DefineStaticMesh { .. } => "defineStaticMesh",
        RenderDiff::ReleaseStaticMesh { .. } => "releaseStaticMesh",
        RenderDiff::DefineAnimatedMesh { .. } => "defineAnimatedMesh",
        RenderDiff::ReleaseAnimatedMesh { .. } => "releaseAnimatedMesh",
        RenderDiff::CreateStaticMeshInstance { .. } => "createStaticMeshInstance",
        RenderDiff::CreateAnimatedMeshInstance { .. } => "createAnimatedMeshInstance",
        RenderDiff::CreateScatterPatch { .. } => "createScatterPatch",
        RenderDiff::SetAnimatedMeshInspection { .. } => "setAnimatedMeshInspection",
        RenderDiff::SetSplatAppearance { .. } => "setSplatAppearance",
        RenderDiff::SetSplatGroupTints { .. } => "setSplatGroupTints",
        RenderDiff::SetSplatColorSet { .. } => "setSplatColorSet",
        RenderDiff::SetAnimatedMeshInstanceParameter { .. } => "setAnimatedMeshInstanceParameter",
        RenderDiff::SetEvaluatedPose { .. } => "setEvaluatedPose",
        RenderDiff::CreateSprite { .. } => "createSprite",
        RenderDiff::UpdateSprite { .. } => "updateSprite",
    }
}

impl Renderer {
    fn node_parts(&self, handle: RenderHandle) -> Vec<crate::tables::PartId> {
        self.tables
            .nodes
            .get(&handle)
            .map_or(Vec::new(), |node| node.parts.clone())
    }

    /// A deformed static mesh instance's next shape: when it has the vertex
    /// count, the groups and the streams of `drawn`, the parts drawing that
    /// one take it in place, as parts that moved. A cloth has one every step,
    /// and parts made anew have every list of the scene built again (#12311).
    /// Returns whether they did.
    fn deform_parts(&mut self, handle: RenderHandle, drawn: &Arc<GpuMesh>) -> bool {
        let tables = &mut self.tables;
        let (Some(node), Some(row)) = (
            tables.nodes.get(&handle),
            tables.payload_meshes.get(&handle),
        ) else {
            return false;
        };
        let (mesh, parts) = (&row.mesh, &mut tables.parts);
        // The lists hold where a shared mesh lies.
        let alike = drawn.place.is_none()
            && mesh.cpu.vertex_count() == drawn.cpu.vertex_count()
            && mesh.groups == drawn.groups
            && mesh.features() == drawn.features()
            && mesh.texture_space == drawn.texture_space
            && mesh.layer_palette == drawn.layer_palette
            && mesh.morph.is_none();
        // Parts kept while the node's own wait may draw an older mesh.
        let draws = |part: &crate::tables::PartId| {
            let part = parts.meta[*part as usize].as_ref();
            part.and_then(|part| part.held.as_ref())
                .is_some_and(|held| Arc::ptr_eq(held, drawn))
        };
        if !alike || node.parts.len() != mesh.groups.len() || !node.parts.iter().all(draws) {
            return false;
        }
        for &part in &node.parts {
            parts.deform(part, mesh.clone());
        }
        tables.dirty_nodes.insert(handle);
        true
    }

    /// A static mesh instance's new shape (a soft body's surface): while
    /// frames draw motion, its vertices move from the shape the last frame
    /// with motion drew, as a skinned mesh's do (`animated.rs`). That is
    /// the replaced payload's vertices if a motion frame drew them, else
    /// the shape they themselves moved from. A shape of another vertex
    /// count has no previous one.
    fn deformed_history(
        &mut self,
        handle: RenderHandle,
        mesh: &mut GpuMesh,
        replaced: Option<&GpuMesh>,
    ) {
        if !self.temporal.keeps_history() {
            return;
        }
        let frames = self.temporal.motion_frames();
        let previous = replaced
            .filter(|replaced| replaced.cpu.vertex_count() == mesh.cpu.vertex_count())
            .and_then(|replaced| {
                let drawn = self
                    .deformed_settling
                    .get(&handle)
                    .is_none_or(|written| *written < frames);
                if drawn {
                    Some(replaced.vertices.clone())
                } else {
                    replaced.deformed_from().clone()
                }
            });
        self.deformed_settling.insert(handle, frames);
        mesh.skinned = Some(SkinnedHistory::default());
        mesh.deformed_from = Mutex::new(previous);
    }

    /// At the start of a frame with motion: a deformed shape a frame has
    /// drawn since it was written is its own previous shape again.
    pub(crate) fn settle_deformed_history(&mut self) {
        let frames = self.temporal.motion_frames();
        let meshes = &self.tables.payload_meshes;
        self.deformed_settling.retain(|handle, written| {
            if *written == frames {
                return true;
            }
            if let Some(row) = meshes.get(handle) {
                *row.mesh.deformed_from() = None;
            }
            false
        });
    }

    /// Frames no longer draw motion: no deformed shape is kept.
    pub(crate) fn forget_deformed_history(&mut self) {
        for handle in std::mem::take(&mut self.deformed_settling).into_keys() {
            if let Some(row) = self.tables.payload_meshes.get(&handle) {
                *row.mesh.deformed_from() = None;
            }
        }
    }
}

/// A billboard material's `material.parameters` (`rusty::view::billboard`):
/// its lighting, strength, dome radius and whole texels; its frame; and its
/// quad's size, whether it turns against the camera's heading and the share
/// of its own yaw it keeps. The strength of a mapped lighting is as a
/// sprite's.
fn billboard_parameters(
    billboard: &render_model::MaterialBillboardDescriptor,
) -> [[f32; 4]; render_model::MATERIAL_SHADER_PARAMETERS] {
    use render_model::MaterialBillboardLighting as Lighting;
    let (lighting, strength) = match billboard.lighting {
        Lighting::Flat => (0.0, 0.0),
        Lighting::Dome => (1.0, billboard.normal_strength),
        lighting => {
            let bias = (1.0 - billboard.normal_bias * 0.5).clamp(0.5, 1.5);
            let mode = match lighting {
                Lighting::NormalMap => 2.0,
                Lighting::Height => 3.0,
                _ => 4.0,
            };
            (mode, billboard.normal_strength * bias)
        }
    };
    [
        [
            lighting,
            strength,
            (1.0 + billboard.normal_bias).max(0.001),
            f32::from(billboard.whole_texels),
        ],
        billboard.frame,
        [
            billboard.size[0],
            billboard.size[1],
            f32::from(billboard.heading),
            billboard.authored_facing.clamp(0.0, 1.0),
        ],
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
    ]
}

/// A mesh a scatter patch's copies draw or cast as.
struct ScatterMesh<'a> {
    asset: &'a str,
    overrides: &'a [render_model::MeshMaterialSlot],
    /// Where a level starts (`ScatterRun::starts`).
    start: f32,
    /// A caster's most shadow texels; none for a level.
    caster: Option<f32>,
    impostor: Option<render_model::ScatterImpostor>,
}

/// The meshes of `patch`: its own, its farther levels' and its casters'.
fn scatter_meshes(
    patch: &render_model::ScatterPatchDescriptor,
) -> impl Iterator<Item = ScatterMesh<'_>> {
    let own = ScatterMesh {
        asset: &patch.asset,
        overrides: &patch.material_overrides,
        start: 0.0,
        caster: None,
        impostor: None,
    };
    let lods = (patch.lods.iter().take(MAX_SCATTER_LODS)).map(|lod| ScatterMesh {
        asset: &lod.asset,
        overrides: &lod.material_overrides,
        start: if lod.size > 0.0 { -lod.size } else { lod.start },
        caster: None,
        impostor: lod.impostor,
    });
    let casters = (patch.casters.iter().take(MAX_SCATTER_CASTERS)).map(|caster| ScatterMesh {
        asset: &caster.asset,
        overrides: &caster.material_overrides,
        start: 0.0,
        caster: Some(caster.texels),
        impostor: caster.impostor,
    });
    std::iter::once(own).chain(lods).chain(casters)
}

/// Whether `patch` scatters `asset` with `overrides`, as itself or as cards.
pub(crate) fn scatters(
    patch: &render_model::ScatterPatchDescriptor,
    asset: &str,
    overrides: &[(u16, String)],
) -> bool {
    scatter_meshes(patch).any(|mesh| {
        mesh.asset == asset
            && (mesh.overrides.iter())
                .map(|slot| (slot.slot, &slot.material))
                .eq(overrides.iter().map(|(slot, material)| (*slot, material)))
    })
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::sync::Arc;

    use render_model::{
        MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
        MeshBufferLayout, MeshCollisionPolicy, MeshGroupDescriptor, MeshIndexWidth,
        MeshMaterialSlot, MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance, RenderDiff,
        RenderFrameDiff, RenderHandle, RenderLayer, RenderMaterialDescriptor, RenderMetadata,
        StaticMeshAsset, StaticMeshInstanceDescriptor, TextureDescriptor, TexturePayloadSource,
        Transform,
    };

    use super::MaterialParams;
    use crate::tables::{GpuMesh, MaterialRef, MaterialRow};
    use crate::{encode_png, Renderer, RendererOptions, ResourceSource};

    /// Resource-backed PNG textures, as the runtime admits them.
    #[derive(Default)]
    struct Pngs(HashMap<String, Vec<u8>>);

    impl ResourceSource for Pngs {
        fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
            self.0
                .get(identity)
                .map(|png| Cow::Borrowed(png.as_slice()))
        }
    }

    impl Pngs {
        fn texture(&mut self, id: &str, rgba: [u8; 4]) -> TextureDescriptor {
            let png = encode_png(2, 2, &rgba.repeat(4)).unwrap();
            let texture = TextureDescriptor::admit_png_rgba8_resource(
                id.to_owned(),
                &png,
                render_model::TextureFilter::Nearest,
                render_model::TextureWrap::Clamp,
                1,
            )
            .unwrap();
            if let Some(TexturePayloadSource::Resource { resource }) =
                texture.payload.as_ref().map(|payload| &payload.source)
            {
                self.0.insert(resource.clone(), png);
            }
            texture
        }
    }

    /// Whether material `id`'s last definition waits.
    fn waits(renderer: &Renderer, id: u32) -> bool {
        renderer.tables.materials.waiting().contains_key(&id)
    }

    fn textured(id: &str, texture: &str) -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            texture: Some(texture.to_owned()),
            ..material(id, 0.0)
        }
    }

    fn material(id: &str, metalness: f32) -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            roughness: 0.5,
            metalness,
            ..RenderMaterialDescriptor::plain(id)
        }
    }

    /// Shades with its first parameter, through the standard finish.
    const FLAT: &str = "#import rusty::types::Surface
#import rusty::material::material
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    let colour = material.parameters[0];
    return finish(vec4<f32>(colour.rgb, colour.a * surface.base.a), surface.world_position);
}
";

    /// A material defined again while an earlier definition waits for a
    /// texture being prepared is placed as soon as what it draws with is
    /// ready, whatever the one it replaced waited on; that taken in later
    /// changes nothing.
    #[test]
    fn a_material_defined_again_waits_on_its_own_dependencies_not_the_replaced_ones() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let mut pngs = Pngs::default();
        let red = pngs.texture("texture/red", [255, 0, 0, 255]);
        let green = pngs.texture("texture/green", [0, 255, 0, 255]);
        let mut blue = pngs.texture("texture/blue", [0, 0, 255, 255]);
        blue.deferred = true;
        let diff = |ops| RenderFrameDiff { ops };
        let wall = |texture| RenderDiff::DefineMaterial {
            material: textured("material/wall", texture),
        };
        let ops = vec![
            RenderDiff::DefineTexture { texture: red },
            RenderDiff::DefineTexture { texture: green },
            wall("texture/red"),
        ];
        assert!(renderer.apply(&diff(ops), &pngs).is_empty());
        let id = renderer.tables.names.id("material/wall");
        let drawn = |renderer: &Renderer| {
            let row = renderer.tables.materials.get(id).unwrap();
            (
                row.descriptor.texture.clone().unwrap(),
                row.mean.unwrap().albedo,
            )
        };

        // Defined again to what is not ready yet: it waits.
        let waiting = vec![
            RenderDiff::DefineTexture { texture: blue },
            wall("texture/blue"),
        ];
        assert!(renderer.apply(&diff(waiting), &pngs).is_empty());
        assert!(waits(&renderer, id), "it waits");
        assert_eq!(drawn(&renderer).0, "texture/red");

        // Defined again to what is ready, before that is in: placed at
        // once, the next frame green.
        let realized = renderer.materials_realized.get();
        let ready = vec![wall("texture/green")];
        assert!(renderer.apply(&diff(ready), &pngs).is_empty());
        assert!(
            renderer.preparation_readout().pending > 0,
            "what it replaced waited on is still prepared"
        );
        assert!(!waits(&renderer, id), "placed");
        let (texture, [r, g, b]) = drawn(&renderer);
        assert_eq!(texture, "texture/green");
        assert!(g > r && g > b, "green");
        assert_eq!(renderer.materials_realized.get(), realized + 1);

        // What the replaced definition waited on, taken in: the row stays
        // green and is not placed again.
        assert!(renderer.settle_prepared().is_empty());
        assert_eq!(drawn(&renderer).0, "texture/green");
        assert!(!waits(&renderer, id));
        assert_eq!(renderer.materials_realized.get(), realized + 1);
    }

    /// The indirect light reads a material's emission through the mean of
    /// the emission map it draws with: none while its texture is released
    /// (it draws white), the texture's own once defined, and none again
    /// once a metadata-only texture (drawn white) replaces it.
    #[test]
    fn a_materials_emission_mean_is_the_map_it_draws_with() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let mut pngs = Pngs::default();
        let black = pngs.texture("texture/glow", [0, 0, 0, 255]);
        let diff = |ops| RenderFrameDiff { ops };
        let mut glowing = material("material/glow", 0.0);
        glowing.emission_color = [1.0; 3];
        glowing.emission_intensity = 2.0;
        glowing.emission_map = Some(render_model::MaterialEmissionMapDescriptor {
            texture: "texture/glow".to_owned(),
        });
        let id = renderer.tables.names.id("material/glow");
        let emission = |renderer: &Renderer| {
            (renderer.tables.materials.get(id))
                .and_then(|row| row.mean)
                .map(|mean| mean.emission)
        };

        // Released before the material is defined: it draws white.
        renderer.apply(
            &diff(vec![
                RenderDiff::DefineTexture {
                    texture: black.clone(),
                },
                RenderDiff::ReleaseTexture {
                    id: "texture/glow".to_owned(),
                },
                RenderDiff::DefineMaterial {
                    material: glowing.clone(),
                },
            ]),
            &pngs,
        );
        assert_eq!(emission(&renderer), Some([1.0; 3]));

        // Defined black again: the material samples it and reads black.
        renderer.apply(
            &diff(vec![RenderDiff::DefineTexture {
                texture: black.clone(),
            }]),
            &pngs,
        );
        assert_eq!(emission(&renderer), Some([0.0; 3]));

        // Replaced by a metadata-only texture, drawn white.
        let mut white = black;
        white.payload = None;
        renderer.apply(
            &diff(vec![RenderDiff::DefineTexture { texture: white }]),
            &pngs,
        );
        assert_eq!(emission(&renderer), Some([1.0; 3]));
    }

    /// A material defined again to sample a texture being prepared is
    /// realized (its bind group, its terrain layer arrays) once, when it
    /// is placed: not again at each take-in while the texture is still
    /// prepared. Its albedo factor for the indirect light is the
    /// definition's it draws with until then.
    #[test]
    fn a_waiting_material_is_realized_when_placed_and_keeps_the_mean_it_draws_with() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let mut pngs = Pngs::default();
        let red = pngs.texture("texture/red", [255, 0, 0, 255]);
        let mut blue = pngs.texture("texture/blue", [0, 0, 255, 255]);
        blue.deferred = true;
        let diff = |ops| RenderFrameDiff { ops };
        assert!(renderer
            .apply(
                &diff(vec![
                    RenderDiff::DefineTexture { texture: red },
                    RenderDiff::DefineMaterial {
                        material: textured("material/wall", "texture/red"),
                    },
                ]),
                &pngs,
            )
            .is_empty());
        let id = renderer.tables.names.id("material/wall");
        let mean = |renderer: &Renderer| {
            renderer
                .tables
                .materials
                .get(id)
                .unwrap()
                .mean
                .unwrap()
                .albedo
        };
        let [r, _, b] = mean(&renderer);
        assert!(r > b, "red: {:?}", mean(&renderer));

        assert!(renderer
            .apply(
                &diff(vec![
                    RenderDiff::DefineTexture { texture: blue },
                    RenderDiff::DefineMaterial {
                        material: textured("material/wall", "texture/blue"),
                    },
                ]),
                &pngs,
            )
            .is_empty());
        let realized = renderer.materials_realized.get();
        // Take-ins with the texture still being prepared (nothing taken in
        // yet, which `take_finished` does).
        for _ in 0..3 {
            renderer.define_ready_materials();
        }
        assert_eq!(renderer.materials_realized.get(), realized);
        assert!(waits(&renderer, id), "it waits");
        let [r, _, b] = mean(&renderer);
        assert!(r > b, "the mean it draws with: {:?}", mean(&renderer));

        assert!(renderer.settle_prepared().is_empty());
        assert!(!waits(&renderer, id), "placed");
        assert!(renderer.materials_realized.get() > realized);
        let [r, _, b] = mean(&renderer);
        assert!(b > r, "blue once placed: {:?}", mean(&renderer));
    }

    /// Another material of a voxel scene brings the shader it shares along.
    #[test]
    fn a_shader_sent_again_unchanged_makes_no_material_anew() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let shader = |source: &str| RenderDiff::DefineShader {
            shader: render_model::ShaderDescriptor {
                id: "shader/flat".to_owned(),
                path: "shaders/flat.wgsl".to_owned(),
                source: source.to_owned(),
                keywords: Vec::new(),
            },
        };
        let shaded = |id: &str| RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                shader: Some(render_model::MaterialShaderDescriptor {
                    shader: "shader/flat".to_owned(),
                    parameters: Default::default(),
                    textures: [None, None],
                    displacement_bound: 0.0,
                    skinned: false,
                }),
                ..material(id, 0.0)
            },
        };
        let apply = |renderer: &mut Renderer, ops| {
            let diff = RenderFrameDiff { ops };
            assert!(renderer.apply(&diff, &Pngs::default()).is_empty());
            assert!(renderer.settle_prepared().is_empty());
            renderer.materials_realized.get()
        };
        let one = apply(&mut renderer, vec![shader(FLAT), shaded("material/one")]);
        let two = apply(&mut renderer, vec![shader(FLAT), shaded("material/two")]);
        assert_eq!(two, one + 1, "only the new one");
        let changed = FLAT.replace("parameters[0]", "parameters[1]");
        let both = apply(&mut renderer, vec![shader(&changed)]);
        assert_eq!(both, two + 2, "both draw with the changed one");
    }

    /// A definition that is new only in what its product shader reads leaves
    /// the parts that draw it as they are, and is the one that is defined
    /// again with a texture. One new in anything else makes them anew.
    #[test]
    fn a_material_painted_again_keeps_its_parts() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let mut pngs = Pngs::default();
        let mut later = pngs.texture("texture/later", [0, 0, 255, 255]);
        later.deferred = true;
        let textures = [
            pngs.texture("texture/base", [255; 4]),
            pngs.texture("texture/first", [255, 0, 0, 255]),
        ];
        let painted = |light: f32, texture: &str, roughness: f32| RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                shader: Some(render_model::MaterialShaderDescriptor {
                    shader: "shader/flat".to_owned(),
                    parameters: [[light; 4]; render_model::MATERIAL_SHADER_PARAMETERS],
                    textures: [Some(texture.to_owned()), None],
                    displacement_bound: 0.0,
                    skinned: false,
                }),
                roughness,
                ..textured("material/a", "texture/base")
            },
        };
        let mut ops: Vec<_> = (textures.into_iter())
            .map(|texture| RenderDiff::DefineTexture { texture })
            .collect();
        ops.extend([
            RenderDiff::DefineShader {
                shader: render_model::ShaderDescriptor {
                    id: "shader/flat".to_owned(),
                    path: "shaders/flat.wgsl".to_owned(),
                    source: FLAT.to_owned(),
                    keywords: Vec::new(),
                },
            },
            painted(0.1, "texture/first", 1.0),
            carded(&["material/a"; 3], card()),
            card_instance(),
        ]);
        let apply = |renderer: &mut Renderer, ops: Vec<RenderDiff>| {
            assert!(renderer.apply(&RenderFrameDiff { ops }, &pngs).is_empty());
            assert!(renderer.settle_prepared().is_empty());
            let id = renderer.tables.names.id("material/a");
            let row = renderer.tables.materials.get(id).unwrap().clone();
            let bound = row.bind_group().clone();
            let made_parts = std::mem::take(&mut renderer.tables.parts.regrouped);
            (row, bound, made_parts)
        };
        let made = apply(&mut renderer, ops);
        let again = apply(
            &mut renderer,
            vec![
                RenderDiff::DefineTexture { texture: later },
                painted(0.9, "texture/later", 1.0),
                RenderDiff::ReleaseTexture {
                    id: "texture/first".to_owned(),
                },
            ],
        );
        assert!(Arc::ptr_eq(&made.0, &again.0), "one row");
        assert_ne!(made.1, again.1, "that binds the new texture");
        assert_eq!((made.2, again.2), (true, false), "and the same parts");
        let sampling = |renderer: &Renderer, texture: &str| {
            (renderer.tables.materials.sampling(texture).iter())
                .map(|descriptor| descriptor.shader.as_ref().unwrap().parameters[0][0])
                .collect::<Vec<_>>()
        };
        assert!(sampling(&renderer, "texture/first").is_empty());
        assert_eq!(sampling(&renderer, "texture/later"), [0.9]);
        assert_eq!(sampling(&renderer, "texture/base"), [0.9]);

        let rougher = apply(&mut renderer, vec![painted(0.9, "texture/later", 0.5)]);
        assert!(!Arc::ptr_eq(&made.0, &rougher.0), "another row");
        assert!(rougher.2, "and parts");
        assert_eq!(sampling(&renderer, "texture/later"), [0.9]);
    }

    /// A card of three triangles, one a slot.
    fn card() -> MeshPayloadDescriptor {
        let attribute = |name, components| MeshAttribute {
            name,
            components,
            kind: MeshAttributeKind::F32,
        };
        MeshPayloadDescriptor {
            texture_space: None,
            distance_field: None,
            layout: MeshBufferLayout {
                vertex_count: 4,
                index_count: 9,
                index_width: MeshIndexWidth::U32,
                attributes: vec![
                    attribute(MeshAttributeName::Position, 3),
                    attribute(MeshAttributeName::Normal, 3),
                ],
            },
            groups: (0..3)
                .map(|slot| MeshGroupDescriptor {
                    material_slot: slot,
                    start: u32::from(slot) * 3,
                    count: 3,
                })
                .collect(),
            bounds: MeshBoundsDescriptor {
                min: [-1.0, -1.0, 0.0],
                max: [1.0, 1.0, 0.0],
            },
            source: MeshPayloadSource::Inline {
                positions: vec![
                    -1.0, -1.0, 0.0, 1.0, -1.0, 0.0, 1.0, 1.0, 0.0, -1.0, 1.0, 0.0,
                ]
                .into(),
                normals: [0.0, 0.0, 1.0].repeat(4).into(),
                uvs: None,
                colors: None,
                indices: vec![0, 1, 2, 0, 2, 3, 0, 1, 3].into(),
            },
            provenance: MeshProvenance::VoxelChunk,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: false,
            morph: None,
            product_data: None,
            water_bed: None,
            closed_solid: None,
        }
    }

    /// Mesh `card()` drawing `materials`, a slot each.
    fn carded(materials: &[&str], payload: MeshPayloadDescriptor) -> RenderDiff {
        RenderDiff::DefineStaticMesh {
            asset: StaticMeshAsset {
                asset: "mesh/card".to_owned(),
                payload,
                material_slots: (materials.iter().enumerate())
                    .map(|(slot, material)| MeshMaterialSlot {
                        slot: slot as u16,
                        material: (*material).to_owned(),
                    })
                    .collect(),
                collision: MeshCollisionPolicy::VisualOnly,
                deferred: false,
            },
        }
    }

    /// Node 1, an instance of it.
    fn card_instance() -> RenderDiff {
        RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(1),
            parent: None,
            instance: StaticMeshInstanceDescriptor {
                asset: "mesh/card".to_owned(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        }
    }

    /// Two materials of one node defined again while a texture its third
    /// samples is made: the node draws both as now defined at once, beside
    /// the third as it was, and take-ins until the texture is in, or with
    /// it, realize neither again.
    #[test]
    fn materials_defined_again_draw_beside_one_whose_texture_is_made() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let mut pngs = Pngs::default();
        let red = pngs.texture("texture/red", [255, 0, 0, 255]);
        let green = pngs.texture("texture/green", [0, 255, 0, 255]);
        let blue = pngs.texture("texture/blue", [0, 0, 255, 255]);
        let mut grey = pngs.texture("texture/blue", [128, 128, 128, 255]);
        grey.deferred = true;
        let diff = |ops| RenderFrameDiff { ops };
        assert!(renderer
            .apply(
                &diff(vec![
                    RenderDiff::DefineTexture { texture: red },
                    RenderDiff::DefineTexture { texture: green },
                    RenderDiff::DefineTexture { texture: blue },
                    RenderDiff::DefineMaterial {
                        material: textured("material/a", "texture/red"),
                    },
                    RenderDiff::DefineMaterial {
                        material: textured("material/b", "texture/green"),
                    },
                    RenderDiff::DefineMaterial {
                        material: textured("material/c", "texture/blue"),
                    },
                    carded(&["material/a", "material/b", "material/c"], card()),
                    card_instance(),
                ]),
                &pngs,
            )
            .is_empty());
        // The realization each slot's part draws.
        let drawn = |renderer: &Renderer| {
            let parts = &renderer.tables.nodes[&RenderHandle::new(1)].parts;
            let rows: Vec<_> = (parts.iter())
                .map(|part| {
                    let part = renderer.tables.parts.meta[*part as usize].as_ref();
                    match &part.unwrap().material {
                        MaterialRef::Retained(_, row) => row.clone(),
                        _ => panic!("each slot's material is defined"),
                    }
                })
                .collect();
            <[_; 3]>::try_from(rows).ok().expect("a part a slot")
        };
        let samples = |rows: &[Arc<MaterialRow>; 3]| {
            rows.each_ref()
                .map(|row| row.descriptor.texture.clone().unwrap())
        };
        let before = drawn(&renderer);

        // The third's texture replaced, deferred, and the first two
        // defined again to textures in.
        assert!(renderer
            .apply(
                &diff(vec![
                    RenderDiff::DefineTexture { texture: grey },
                    RenderDiff::DefineMaterial {
                        material: textured("material/a", "texture/green"),
                    },
                    RenderDiff::DefineMaterial {
                        material: textured("material/b", "texture/red"),
                    },
                ]),
                &pngs,
            )
            .is_empty());
        let placed = drawn(&renderer);
        assert_eq!(
            samples(&placed),
            ["texture/green", "texture/red", "texture/blue"]
        );
        assert!(Arc::ptr_eq(&before[2], &placed[2]), "the third as it was");
        let realized = renderer.materials_realized.get();
        // Take-ins with the texture still being prepared.
        for _ in 0..3 {
            renderer.define_ready_materials();
        }
        assert!(renderer.preparation_readout().pending > 0);
        assert_eq!(renderer.materials_realized.get(), realized);

        assert!(renderer.settle_prepared().is_empty());
        let settled = drawn(&renderer);
        assert!(Arc::ptr_eq(&settled[0], &placed[0]) && Arc::ptr_eq(&settled[1], &placed[1]));
        assert!(!Arc::ptr_eq(&settled[2], &placed[2]), "the third remade");
        assert_eq!(renderer.materials_realized.get(), realized + 1);
    }

    /// A mesh defined again, naming a material whose texture is being made:
    /// its instance's parts hold the mesh it had until the texture is in,
    /// and with them let go that one is freed.
    #[test]
    fn a_mesh_defined_again_is_freed_once_no_part_draws_it() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let mut pngs = Pngs::default();
        let mut late = pngs.texture("texture/late", [255, 0, 0, 255]);
        late.deferred = true;
        let apply = |renderer: &mut Renderer, ops| {
            let issues = renderer.apply(&RenderFrameDiff { ops }, &pngs);
            assert!(issues.is_empty(), "{issues:?}");
        };
        let define = |material| RenderDiff::DefineMaterial { material };
        apply(
            &mut renderer,
            vec![
                define(material("material/a", 0.0)),
                carded(&["material/a"; 3], card()),
                card_instance(),
            ],
        );
        assert!(renderer.settle_prepared().is_empty());
        let id = renderer.tables.names.id("mesh/card");
        let defined =
            |renderer: &Renderer| Arc::downgrade(renderer.tables.static_meshes.get(id).unwrap());
        let draws = |renderer: &Renderer, mesh: &std::sync::Weak<GpuMesh>| {
            let parts = &renderer.tables.nodes[&RenderHandle::new(1)].parts;
            parts.len() == 3
                && parts.iter().all(|part| {
                    let part = renderer.tables.parts.meta[*part as usize].as_ref();
                    let held = part.unwrap().held.as_ref().unwrap();
                    std::ptr::eq(Arc::as_ptr(held), mesh.as_ptr())
                })
        };
        let old = defined(&renderer);
        assert!(draws(&renderer, &old));

        apply(
            &mut renderer,
            vec![
                RenderDiff::DefineTexture { texture: late },
                define(textured("material/late", "texture/late")),
                carded(&["material/a", "material/a", "material/late"], card()),
            ],
        );
        let new = defined(&renderer);
        assert!(!new.ptr_eq(&old) && draws(&renderer, &old), "as it was");
        assert!(renderer.settle_prepared().is_empty());
        assert!(draws(&renderer, &new), "the new one once in");
        assert!(old.upgrade().is_none(), "the old one freed");
    }

    /// A deformed instance's next shape is drawn by the parts it has, and no
    /// list is built again for it; a shape of other groups or another vertex
    /// count takes new parts.
    #[test]
    fn a_deformed_mesh_keeps_its_parts() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let pngs = Pngs::default();
        let apply = |renderer: &mut Renderer, ops| {
            let issues = renderer.apply(&RenderFrameDiff { ops }, &pngs);
            assert!(issues.is_empty(), "{issues:?}");
        };
        let shaped = |lift: f32| {
            let mut payload = card();
            payload.provenance = MeshProvenance::StaticAsset;
            if let MeshPayloadSource::Inline { positions, .. } = &mut payload.source {
                let mut moved = positions.to_vec();
                moved[2] = lift;
                *positions = moved.into();
            }
            payload.bounds.max[2] = lift;
            payload
        };
        let deform = |renderer: &mut Renderer, payload| {
            renderer.tables.parts.regrouped = false;
            renderer.tables.parts.moved.clear();
            let handle = RenderHandle::new(1);
            apply(
                renderer,
                vec![RenderDiff::ReplaceMeshPayload { handle, payload }],
            );
            renderer.propagate_transforms();
            let parts = &renderer.tables.parts;
            let ids = renderer.tables.nodes[&handle].parts.clone();
            let mesh = &renderer.tables.payload_meshes[&handle].mesh;
            for &id in &ids {
                let held = parts.meta[id as usize].as_ref().unwrap().held.as_ref();
                assert!(Arc::ptr_eq(held.unwrap(), mesh), "it draws its new shape");
                assert_eq!(parts.state[id as usize].local_bounds, mesh.bounds);
                assert!(parts.moved.contains(&id));
            }
            let keys: Vec<_> = (ids.iter())
                .map(|&id| parts.state[id as usize].key)
                .collect();
            (parts.regrouped, ids, keys)
        };
        apply(
            &mut renderer,
            vec![carded(&["material/a"; 3], card()), card_instance()],
        );
        assert!(deform(&mut renderer, shaped(0.1)).0, "off its asset's mesh");
        let (_, ids, keys) = deform(&mut renderer, shaped(0.2));
        for lift in [0.3, 0.4] {
            let next = deform(&mut renderer, shaped(lift));
            assert_eq!(next, (false, ids.clone(), keys.clone()));
        }
        let mut fewer = shaped(0.5);
        fewer.groups.pop();
        assert!(deform(&mut renderer, fewer).0, "other groups");
        assert!(
            !deform(&mut renderer, {
                let mut fewer = shaped(0.6);
                fewer.groups.pop();
                fewer
            })
            .0
        );
    }

    #[test]
    fn metalness_above_one_shades_as_a_metal() {
        let material = |metalness| material("material/metal", metalness);
        assert_eq!(MaterialParams::of(&material(1.5), None).metalness, 1.0);
        assert_eq!(MaterialParams::of(&material(0.25), None).metalness, 0.25);
    }
}
