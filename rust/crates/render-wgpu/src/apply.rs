//! Delta routing: each `RenderDiff` updates its table and marks what changed.
//! A delta the backend cannot realize is reported and skipped; every op's
//! values were validated where they entered the Engine, so nothing here
//! re-validates them.

use std::collections::{BTreeMap, BTreeSet};

use glam::{Mat4, Vec3};
use render_model::{
    Geometry, LightDescriptor, MaterialAlphaModeDescriptor, RenderDiff, RenderHandle, RenderLayer,
    RenderMaterialDescriptor, ShadowCasting, StaticMeshAsset, TextureColorSpace, TextureDescriptor,
    TextureFilter, TextureWrap, VoxelSurfaceAlphaModeDescriptor, PAYLOAD_SLOT_MATERIAL_PREFIX,
};
use wgpu::util::DeviceExt;

use crate::batch::Pass;
use crate::frame::ViewLayer;
use crate::glb::UvTransform;
use crate::pipelines::VERTEX_FLOATS;
use crate::resources::{self, ResourceSource};
use crate::shaders::Features;
use crate::tables::{
    Aabb, Builtin, Environment, GpuMesh, GpuTexture, MaterialRef, MaterialRow, MeshRef, NodeKind,
    NodeRow, Part, PartClass, PartRow, SkinnedHistory, Surface, Topology,
};
use crate::voxel::VoxelSurfaceUniform;
use crate::Renderer;

/// Where a new node sits and how it draws: its local transform, visibility,
/// layer and whether its parts cast shadows.
struct NodePlacement {
    local: Mat4,
    visible: bool,
    layer: RenderLayer,
    shadow_casting: ShadowCasting,
    /// The entity the node was published for (`source_entity`).
    entity: Option<u64>,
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
pub(crate) const MATERIAL_UNIFORM_BYTES: usize = 464;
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
}
/// Anisotropic filtering of mipmapped material textures on a GPU. A software
/// adapter samples them trilinear: the filter is a GPU look feature and
/// costly there, and llvmpipe on Mesa 26.2 takes the footprint of a
/// derivative-valued `textureSampleGrad` across a quad whose coordinates
/// jump, which seams stochastic tiling.
pub(crate) const MATERIAL_ANISOTROPY: u16 = 16;
/// Payload groups without a voxel material are fully rough.
const FALLBACK_ROUGHNESS: f32 = 1.0;

impl Renderer {
    /// A payload's distance field as the renderer keeps it: its bytes, and a
    /// brick in the atlas while the renderer traces fields.
    fn mesh_field(&mut self, field: &render_model::MeshDistanceField) -> crate::tables::MeshField {
        let slot = (self.options.ambient_occlusion.path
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
    /// world's snapshot frame first). Returns the ops it could not realize.
    pub fn apply(
        &mut self,
        frame: &render_model::RenderFrameDiff,
        resources: &dyn ResourceSource,
    ) -> Vec<ApplyIssue> {
        let mut issues = Vec::new();
        if !frame.ops.is_empty() {
            self.scene_generation += 1;
        }
        self.replaced.clear();
        for op in &frame.ops {
            if let Err(detail) = self.apply_op(op, resources) {
                issues.push(ApplyIssue {
                    op: op_name(op),
                    detail,
                });
            }
        }
        // Parts held for an entity whose node the call did not make again.
        for (_, (parts, _)) in self.replaced.drain() {
            for part in parts {
                self.tables.parts.remove(part);
            }
        }
        // What a waiting material waits on may stop being prepared in the
        // call: defined at once in place of a deferred one, released, or
        // its shader redefined.
        self.redefine_ready_materials();
        self.release_unheld();
        issues
    }

    fn apply_op(&mut self, op: &RenderDiff, resources: &dyn ResourceSource) -> Result<(), String> {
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
            RenderDiff::DefineMaterial { material } => {
                self.releasing
                    .retain(|put_off| *put_off != Release::Material(material.id.clone()));
                self.define_material(material.clone())?
            }
            RenderDiff::DefineShader { shader } => self.define_shader(shader)?,
            RenderDiff::ReleaseShader { id } => {
                self.tables.shaders.remove(id);
            }
            RenderDiff::ReleaseMaterial { id } => {
                self.put_off_release(Release::Material(id.clone()))
            }
            RenderDiff::DefineStaticMesh { asset } => {
                self.releasing
                    .retain(|put_off| *put_off != Release::StaticMesh(asset.asset.clone()));
                self.define_static_mesh(asset, resources)?
            }
            RenderDiff::ReleaseStaticMesh { asset } => {
                self.put_off_release(Release::StaticMesh(asset.clone()))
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
            RenderDiff::SetBackgroundColor { color } => {
                self.tables.environment = Environment::Color(*color);
                self.tables.environment_dirty = true;
                self.touch_sky();
            }
            RenderDiff::SetFog { fog } => self.tables.fog = *fog,
            RenderDiff::SetBloom { bloom } => self.tables.bloom = *bloom,
            RenderDiff::SetAutoExposure { auto_exposure } => {
                self.tables.auto_exposure = *auto_exposure;
            }
            RenderDiff::SetColorGrading { color_grading } => {
                self.tables.color_grading = *color_grading;
            }
            RenderDiff::SetAtmosphere { atmosphere } => {
                self.tables.atmosphere = *atmosphere;
            }
            RenderDiff::SetSunShafts { sun_shafts } => {
                self.tables.sun_shafts = *sun_shafts;
            }
            RenderDiff::SetMoon { slot, moon } => {
                let retained = self
                    .tables
                    .moons
                    .get_mut(*slot as usize)
                    .ok_or_else(|| format!("no moon slot {slot}"))?;
                let same_texture = retained.as_ref().map(|moon| &moon.texture)
                    == moon.as_ref().map(|moon| &moon.texture);
                retained.clone_from(moon);
                // A moon moves every update; its binding goes with its texture.
                if !same_texture {
                    self.rebuild_moons();
                }
            }
            RenderDiff::SetStars { stars } => {
                if let Some(stars) = stars {
                    self.star_field.load(&self.gpu, stars, resources)?;
                }
                self.tables.stars = stars.clone();
            }
            RenderDiff::SetWind { wind } => self.tables.wind = *wind,
            RenderDiff::SetWetness { wetness } => self.tables.wetness = *wetness,
            RenderDiff::SetSnow { snow } => {
                // Copies that sink under snow cast at the snow's amount
                // (`shadow.wgsl`), so a change of amount redraws every
                // shadow layer, static caches included.
                let amount = |snow: &Option<render_model::SnowDescriptor>| {
                    snow.map_or(0.0, |snow| snow.amount)
                };
                if amount(&self.tables.snow) != amount(snow)
                    && self
                        .tables
                        .materials
                        .values()
                        .any(|row| row.descriptor.sinks_under_snow)
                {
                    for layer in &mut self.shadows.layers {
                        layer.stale = true;
                        layer.cached = None;
                    }
                }
                self.tables.snow = *snow;
            }
            RenderDiff::SetBackdrop { camera, backdrop } => {
                let linked = !self.tables.backdrops.is_empty();
                match backdrop {
                    Some(backdrop) => {
                        self.tables.backdrops.insert(camera.clone(), *backdrop);
                    }
                    None => {
                        self.tables.backdrops.remove(camera);
                    }
                }
                // The sun casts in the backdrop only while one is linked.
                if linked == self.tables.backdrops.is_empty() {
                    self.tables.lights_dirty = true;
                }
            }
            // The four tables below hold every item the world does; the
            // uploads take the first of them up to the shaders' limits, in
            // id order.
            RenderDiff::SetCloudRegion { id, region } => {
                self.tables.cloud_regions.insert(*id, *region);
                // The sky's uniform holds the layer regions draw under.
                self.tables.environment_dirty = true;
            }
            RenderDiff::RemoveCloudRegion { id } => {
                self.tables.cloud_regions.remove(id);
                self.tables.environment_dirty = true;
            }
            RenderDiff::SetVolumetricFog { fog } => self.tables.volumetric_fog = *fog,
            RenderDiff::SetFogVolume { id, volume } => {
                self.tables.fog_volumes.insert(*id, *volume);
            }
            RenderDiff::RemoveFogVolume { id } => {
                self.tables.fog_volumes.remove(id);
            }
            RenderDiff::SetFogRegion { id, region } => {
                self.tables.fog_regions.insert(*id, *region);
            }
            RenderDiff::RemoveFogRegion { id } => {
                self.tables.fog_regions.remove(id);
            }
            RenderDiff::SetFogStirrer { id, stirrer } => {
                self.tables.fog_stirrers.insert(*id, *stirrer);
            }
            RenderDiff::RemoveFogStirrer { id } => {
                self.tables.fog_stirrers.remove(id);
            }
            RenderDiff::SetDecal { id, decal } => self.decals.set(*id, decal.clone()),
            RenderDiff::RemoveDecal { id } => self.decals.remove(*id),
            RenderDiff::SetDecalAtlas { atlas } => self.decals.set_atlas(atlas.clone()),
            RenderDiff::SetPrecipitation { precipitation } => {
                self.tables.precipitation = *precipitation;
            }
            RenderDiff::SetImageEffect { effect } => {
                self.tables.image_effect = effect.clone();
                self.compose_image_effect(false)?;
            }
            RenderDiff::SetClouds { clouds } => {
                self.tables.clouds = *clouds;
                // The cloud layer's parameters live in the sky's uniform.
                self.tables.environment_dirty = true;
            }
            RenderDiff::SetIndirectLight { indirect_light } => {
                self.set_indirect_light(*indirect_light);
            }
            RenderDiff::SetSkyLight { sky_light } => {
                self.tables.sky_light = *sky_light;
                self.touch_sky();
            }
            RenderDiff::SetRendererSettings { settings } => self.set_settings(settings),
            RenderDiff::SetOverlaySet { name, set } => self.overlays.set(name, set),
            RenderDiff::SetToneMapping { tone_mapping } => {
                self.tables.tone_mapping = *tone_mapping;
            }
            RenderDiff::SetSkyBackground { background } => {
                self.tables.environment = match background {
                    Some(sky) => Environment::Sky(sky.clone()),
                    None => Environment::Default,
                };
                self.tables.environment_dirty = true;
                self.touch_sky();
            }
            RenderDiff::Create {
                handle,
                parent,
                node,
            } => {
                let kind = match node.geometry {
                    Geometry::Group => NodeKind::Group,
                    geometry => NodeKind::Primitive {
                        geometry,
                        material: node.material,
                        has_payload: false,
                    },
                };
                self.insert_node(
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&node.transform),
                        visible: node.visible,
                        layer: node.layer,
                        shadow_casting: node.shadow_casting,
                        entity: node.metadata.source_entity,
                    },
                    kind,
                );
            }
            RenderDiff::CreateStaticMeshInstance {
                handle,
                parent,
                instance,
            } => {
                self.insert_node(
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&instance.transform),
                        visible: instance.visible,
                        layer: instance.layer,
                        shadow_casting: instance.shadow_casting,
                        entity: instance.metadata.source_entity,
                    },
                    NodeKind::StaticMesh {
                        asset: instance.asset.clone(),
                        overrides: instance
                            .material_overrides
                            .iter()
                            .map(|slot| (slot.slot, slot.material.clone()))
                            .collect(),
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
                self.insert_node(
                    *handle,
                    *parent,
                    NodePlacement {
                        local: glam::Mat4::IDENTITY,
                        visible: true,
                        layer: RenderLayer::Scene,
                        shadow_casting: patch.shadow_casting,
                        entity: None,
                    },
                    NodeKind::Scatter(Box::new(patch.clone())),
                );
                // A part per mesh group, each drawing a row per copy.
                let parts = self
                    .tables
                    .nodes
                    .get(handle)
                    .map_or(0, |node| node.parts.len());
                let copies = patch.instances.len();
                let upload = &mut self.scatter_upload;
                upload.patches += 1;
                upload.copies += copies as u64;
                upload.apply_microseconds += started.elapsed().as_micros() as u64;
                upload.row_bytes += (parts * copies * crate::scatter::COPY_FLOATS * 4) as u64;
            }
            RenderDiff::CreateAnimatedMeshInstance {
                handle,
                parent,
                instance,
            } => {
                self.insert_node(
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&instance.transform),
                        visible: instance.visible,
                        layer: instance.layer,
                        shadow_casting: instance.shadow_casting,
                        entity: instance.metadata.source_entity,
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
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&sprite.transform),
                        visible: sprite.visible,
                        layer: sprite.layer,
                        shadow_casting: // Sprites cast by their own shadow policy.
                    ShadowCasting::Cast,
                        entity: sprite.metadata.source_entity,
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
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&sprite.transform),
                        visible: sprite.visible,
                        layer: sprite.layer,
                        shadow_casting: ShadowCasting::Cast,
                        entity: sprite.metadata.source_entity,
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
                    *handle,
                    *parent,
                    NodePlacement {
                        local: crate::convert::transform_matrix(&rig.transform),
                        visible: rig.visible,
                        layer: rig.layer,
                        shadow_casting: ShadowCasting::Cast,
                        entity: rig.metadata.source_entity,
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
                    *handle,
                    *parent,
                    NodePlacement {
                        local: Mat4::IDENTITY,
                        visible: true,
                        layer: RenderLayer::Scene,
                        shadow_casting: ShadowCasting::Cast,
                        entity: None,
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
                let node = self.node_mut(*handle)?;
                if let Some(metadata) = metadata {
                    node.entity = metadata.source_entity;
                }
                if let Some(transform) = transform {
                    node.local = crate::convert::transform_matrix(transform);
                }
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
            RenderDiff::Destroy { handle } => self.destroy_node(*handle),
            RenderDiff::SetMorphFocus { handle, focus } => {
                let node = self.node_mut(*handle)?;
                node.morph_focus = *focus;
                for child in node.children.clone() {
                    self.refresh_morph(child);
                }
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
                let mut streams = resources::mesh_streams(payload, resources)?;
                // Uploaded payloads draw without vertex colours, but for a
                // voxel chunk's vertex occlusion in their alpha.
                let voxel_chunk = payload.provenance == render_model::MeshProvenance::VoxelChunk;
                let vertex_occlusion =
                    voxel_chunk && streams.colors.is_some() && payload.vertex_occlusion;
                if !vertex_occlusion {
                    streams.colors = None;
                }
                let mut mesh = self.upload_mesh(
                    &format!("payload {}", handle.raw()),
                    &streams,
                    Topology::Triangles,
                    payload
                        .groups
                        .iter()
                        .map(|group| (group.material_slot, group.start, group.count))
                        .collect(),
                    BTreeMap::new(),
                )?;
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
                mesh.distance_field = payload
                    .distance_field
                    .as_ref()
                    .map(|field| self.mesh_field(field));
                let deformed = matches!(
                    self.tables.nodes.get(handle).map(|node| &node.kind),
                    Some(NodeKind::StaticMesh { .. })
                );
                let previous = self.tables.payload_meshes.remove(handle);
                if deformed {
                    mesh.skinned = self.deformed_history(*handle, &mesh, previous.as_ref());
                }
                if let Some(slot) = previous
                    .and_then(|previous| previous.distance_field)
                    .and_then(|field| field.slot)
                {
                    self.distance_fields.release(slot);
                }
                self.tables.payload_meshes.insert(*handle, mesh);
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
                // A node drawing the parts of the node it was made in place
                // of while its own wait (`insert_node`) keeps them: they
                // draw that node's mesh, not this one.
                let meta = &self.tables.parts.meta;
                let carried = self.holding.contains(handle) && before.iter().all(|part| {
                    !matches!(
                        meta.get(*part as usize),
                        Some(Some(Part { mesh: MeshRef::Payload(owner), .. })) if owner == handle
                    )
                });
                match carried {
                    true => self.rebuild_parts_keeping(*handle),
                    false => self.rebuild_parts(*handle),
                }
                self.temporal.carry(&before, &self.node_parts(*handle));
            }
            RenderDiff::ReplaceMeshDistanceField { handle, field } => {
                if !self.tables.payload_meshes.contains_key(handle) {
                    return Err(format!("node {} has no payload mesh", handle.raw()));
                }
                let replacement = field.as_ref().map(|field| self.mesh_field(field));
                let mesh = self
                    .tables
                    .payload_meshes
                    .get_mut(handle)
                    .expect("checked above");
                if let Some(slot) = mesh.distance_field.take().and_then(|field| field.slot) {
                    self.distance_fields.release(slot);
                }
                mesh.distance_field = replacement;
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
                // A node keeping the parts that drew while its own wait
                // (`insert_node`) keeps them: they draw as before, and the
                // new ones take the parameters once in.
                self.rebuild_parts_keeping(*handle);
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
            // What an instance plays and its pose controls are the Engine's
            // to evaluate; the renderer draws the pose it evaluated.
            RenderDiff::SetAnimatedMeshPlayback { .. } | RenderDiff::SetAnimatedMeshPose { .. } => {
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
        } = placement;
        let mesh_instance = matches!(kind, NodeKind::StaticMesh { .. });
        if self.tables.nodes.contains_key(&handle) {
            self.destroy_node(handle);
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
                BTreeMap::new(),
            ) {
                self.tables.payload_meshes.insert(handle, mesh);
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
        let world_layer = parent
            .and_then(|parent| self.tables.nodes.get(&parent))
            .map_or(layer, |parent| parent.world_layer);
        self.tables.nodes.insert(
            handle,
            NodeRow {
                parent,
                parent_joint: None,
                parent_joint_node: None,
                children: Vec::new(),
                local,
                world: local,
                visible,
                world_visible: visible,
                layer,
                world_layer,
                shadow_casting,
                entity,
                succeeds_drawn: entity.is_some_and(|entity| self.replaced.contains_key(&entity)),
                kind,
                parts: Vec::new(),
                names: Vec::new(),
                morph_focus: None,
            },
        );
        self.tables.dirty_nodes.insert(handle);
        // In place of a static mesh instance drawing for the same entity, it
        // keeps that node's parts while its own wait, as one whose material
        // changed in place does (`rebuild_node`).
        let held = entity
            .filter(|_| mesh_instance)
            .and_then(|entity| self.replaced.get_mut(&entity))
            .map(std::mem::take);
        match held {
            Some((parts, names)) if !parts.is_empty() => {
                if let Some(node) = self.tables.nodes.get_mut(&handle) {
                    node.parts = parts;
                    node.names = names;
                }
                self.rebuild_parts_keeping(handle);
            }
            _ => self.rebuild_parts(handle),
        }
    }

    /// Destroy a node and its whole subtree, as `PresentationWorld` does.
    fn destroy_node(&mut self, handle: RenderHandle) {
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
        // Deformed static mesh instances whose parts, drawing their own
        // mesh, are held.
        let mut kept_meshes = Vec::new();
        while let Some((handle, mut node)) = stack.pop() {
            // The frame may make the entity's node again, under a new
            // handle (an appearance that cannot change in place). A static
            // mesh instance's parts are held for that node, which draws
            // them while its own wait (`insert_node`).
            if let Some(entity) = node.entity.filter(|_| !node.parts.is_empty()) {
                let held = match node.kind {
                    NodeKind::StaticMesh { .. } => {
                        kept_meshes.push(handle);
                        (std::mem::take(&mut node.parts), node.names.clone())
                    }
                    _ => (Vec::new(), Vec::new()),
                };
                if let Some((parts, _)) = self.replaced.insert(entity, held) {
                    for part in parts {
                        self.tables.parts.remove(part);
                    }
                }
            }
            for part in node.parts {
                self.tables.parts.remove(part);
            }
            unlink_users(&mut self.tables.users, handle, &node.names);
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
            self.holding.remove(&handle);
            self.remove_animated_instance(handle);
            match kept_meshes.contains(&handle) {
                // Its held parts draw it: released once none does.
                true if self.tables.payload_meshes.contains_key(&handle) => {
                    self.releasing.push(Release::Payload(handle))
                }
                _ => self.release(Release::Payload(handle)),
            }
            self.tables.lights.remove(&handle);
            self.tables.sprites.remove(&handle);
            self.effects.forget_sprite_batch(handle);
            self.tables.dirty_nodes.remove(&handle);
            if self.tables.scatter_runs.remove(&handle).is_some() {
                self.tables.scatter_runs_changed = true;
            }
        }
    }

    /// A mesh or material released while a node draws with it waits for the
    /// call's end, when a node made in place of one that drew may keep the
    /// parts drawing with it (`insert_node`), and then until no node keeps
    /// them (`release_unheld`).
    fn put_off_release(&mut self, release: Release) {
        let (Release::StaticMesh(name) | Release::Material(name)) = &release else {
            return self.release(release);
        };
        let drawn = self.tables.names.get(name).is_some_and(|id| {
            self.tables
                .users
                .get(&id)
                .is_some_and(|users| !users.is_empty())
                || self.replaced.values().any(|(_, names)| names.contains(&id))
        });
        match drawn {
            true => self.releasing.push(release),
            false => self.release(release),
        }
    }

    /// Release what `put_off_release` put off that no node keeping its old
    /// parts (`holding`) names any more.
    fn release_unheld(&mut self) {
        if self.releasing.is_empty() {
            return;
        }
        // The names the holding nodes draw with, and the deformed meshes
        // of destroyed nodes their parts (or those still held for an
        // entity) draw.
        let mut held: BTreeSet<u32> = BTreeSet::new();
        let mut meshes: BTreeSet<RenderHandle> = BTreeSet::new();
        let meta = &self.tables.parts.meta;
        let mut drawn = |parts: &[crate::tables::PartId]| {
            for part in parts {
                if let Some(Some(Part {
                    mesh: MeshRef::Payload(owner),
                    ..
                })) = meta.get(*part as usize)
                {
                    meshes.insert(*owner);
                }
            }
        };
        for node in (self.holding.iter()).filter_map(|handle| self.tables.nodes.get(handle)) {
            held.extend(node.names.iter().copied());
            drawn(&node.parts);
        }
        for (parts, _) in self.replaced.values() {
            drawn(parts);
        }
        let names = &self.tables.names;
        let (waiting, now): (Vec<_>, Vec<_>) = std::mem::take(&mut self.releasing)
            .into_iter()
            .partition(|release| match release {
                Release::StaticMesh(name) | Release::Material(name) => {
                    names.get(name).is_some_and(|id| held.contains(&id))
                }
                Release::Payload(owner) => meshes.contains(owner),
            });
        self.releasing = waiting;
        for release in now {
            self.release(release);
        }
    }

    fn release(&mut self, release: Release) {
        match release {
            // Not if a node was made again under its handle meanwhile.
            Release::Payload(owner) if !self.tables.nodes.contains_key(&owner) => {
                if let Some(mesh) = self.tables.payload_meshes.remove(&owner) {
                    if let Some(slot) = mesh.distance_field.and_then(|field| field.slot) {
                        self.distance_fields.release(slot);
                    }
                }
            }
            Release::Payload(_) => {}
            Release::Material(id) => {
                // What drew it draws the lit fallback.
                let mut released = self.forget_impostors(&id);
                released.extend(
                    self.tables
                        .names
                        .get(&id)
                        .filter(|id| self.tables.materials.remove(*id).is_some()),
                );
                for id in &released {
                    self.redefining.remove(id);
                    self.redefining_waits.remove(id);
                }
                self.rebuild_users(&released);
            }
            Release::StaticMesh(asset) => {
                self.preparation.forget(&asset);
                let mut released = self.forget_impostors(&asset);
                if let Some(id) = self.tables.names.get(&asset) {
                    self.tables.static_meshes.remove(id);
                    self.static_pool.forget(&MeshRef::Static(id));
                    if let Some(place) = self.static_pool_places.get_mut(id as usize) {
                        *place = None;
                    }
                    self.static_pool_released = true;
                    released.push(id);
                }
                self.rebuild_users(&released);
            }
        }
    }

    /// Re-derive a node's drawable parts from its kind and bindings. Each
    /// part draws a defined mesh and a defined material (or a fallback);
    /// the assets and materials the node names, defined or not, become its
    /// entries in `Tables::users`, so their changes re-derive it.
    pub(crate) fn rebuild_parts(&mut self, handle: RenderHandle) {
        self.rebuild_node(handle, false);
    }

    /// Re-derive a node after a change to what it draws with alone, its
    /// meshes as they were: a node that draws keeps its parts while what
    /// it changes to waits (below).
    pub(crate) fn rebuild_parts_keeping(&mut self, handle: RenderHandle) {
        self.rebuild_node(handle, true);
    }

    fn rebuild_node(&mut self, handle: RenderHandle, keep: bool) {
        // What this node's new parts wait for, while a material's users are
        // rebuilt with it (`place_material`); noted if it keeps its old
        // parts meanwhile.
        let watched = self.kept_waits.replace(Vec::new());
        if watched.is_none() {
            self.kept_waits = None;
        }
        let kept = self.rebuild_node_noting(handle, keep);
        let noted = self.kept_waits.take();
        self.kept_waits = watched.map(|mut waits| {
            if kept {
                waits.extend(noted.into_iter().flatten());
            }
            waits
        });
    }

    /// `rebuild_node`: whether the node kept its old parts.
    fn rebuild_node_noting(&mut self, handle: RenderHandle, keep: bool) -> bool {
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
        if self.tables.scatter_runs.remove(&handle).is_some() {
            self.tables.scatter_runs_changed = true;
        }
        // A scatter patch's impostor levels, baked before its parts are
        // made (a level whose mesh or materials are not defined waits).
        let impostor_levels: Vec<Option<String>> =
            match self.tables.nodes.get(&handle).map(|node| &node.kind) {
                Some(NodeKind::Scatter(patch)) if self.tables.parts.selecting => {
                    let wanted_levels: Vec<(String, Vec<(u16, String)>)> = patch
                        .lods
                        .iter()
                        .filter(|lod| lod.impostor)
                        .map(|lod| {
                            let overrides = lod
                                .material_overrides
                                .iter()
                                .map(|slot| (slot.slot, slot.material.clone()))
                                .collect();
                            (lod.asset.clone(), overrides)
                        })
                        .collect();
                    wanted_levels
                        .into_iter()
                        .map(|(asset, overrides)| self.impostor_material(&asset, &overrides))
                        .collect()
                }
                _ => Vec::new(),
            };
        let Some(node) = self.tables.nodes.get_mut(&handle) else {
            return false;
        };
        // A node that draws goes on drawing through a change to what it
        // draws with (below), and so does one made in place of one that
        // drew.
        let drew = !node.parts.is_empty() || node.succeeds_drawn;
        // A primitive or a mesh instance whose material changed in place
        // (`place_material`) and whose new parts wait (below), for a
        // product shader variant of their own, goes on drawing with what it
        // had until that is in, then swaps: its meshes are the same, so its
        // parts still draw as they did, with the material's bind group as
        // now defined, whose textures are all in. A scatter patch gives its
        // copies' rows back first, for its new parts.
        let keeping = keep
            && matches!(
                node.kind,
                NodeKind::Primitive { .. } | NodeKind::StaticMesh { .. }
            );
        let mut kept = std::mem::take(&mut node.parts);
        if !keeping {
            for part in kept.drain(..) {
                self.tables.parts.remove(part);
            }
        }
        let names = &mut self.tables.names;
        let materials = &self.tables.materials;
        let mut parts: Vec<(Part, PartRow)> = Vec::new();
        // A scattered node's copies under the node and their rows (`scatter.rs`),
        // which each of its level-0 parts (one a mesh group) draws; each
        // part's level of detail, and where each level starts.
        let mut scattered: Option<(Vec<glam::Mat4>, Vec<f32>)> = None;
        let mut part_levels: Vec<u8> = Vec::new();
        let mut level_starts: Vec<f32> = Vec::new();
        // Which parts draw impostor cards, and the last level that is a mesh.
        let mut part_impostors: Vec<bool> = Vec::new();
        // Which parts are splat cores that cast no shadow
        // (`SplatShadowCaster::Core` casts them).
        let mut part_cores: Vec<bool> = Vec::new();
        let mut last_mesh_level = 0u8;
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
                            first_index,
                            index_count,
                            material: MaterialRef::Unlit,
                            wireframe,
                        },
                        PartRow::new(material.color, [0.0; 3]),
                    )
                };
                if *has_payload {
                    if let Some(mesh) = self.tables.payload_meshes.get(&handle) {
                        for (slot, start, count) in &mesh.groups {
                            let slot_material = format!("{PAYLOAD_SLOT_MATERIAL_PREFIX}{slot}");
                            let slot_row = wanted(names, materials, &mut used, &slot_material);
                            let (material_ref, color, emission) = match slot_row {
                                Some((id, row)) => (
                                    MaterialRef::Retained(id),
                                    mul(row.descriptor.color, row.descriptor.texture_tint),
                                    emission(
                                        row.descriptor.emission_color,
                                        row.descriptor.emission_intensity,
                                    ),
                                ),
                                None => (MaterialRef::LitFallback, slot_color(*slot), [0.0; 3]),
                            };
                            parts.push((
                                Part {
                                    mesh: MeshRef::Payload(handle),
                                    first_index: *start,
                                    index_count: *count,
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
                            parts.push(unlit(MeshRef::Payload(handle), 0, 2, false))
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
                if let Some((mesh_id, mesh)) =
                    wanted(names, &self.tables.static_meshes, &mut used, asset)
                {
                    // A replaced payload (a deformed mesh) draws its own
                    // groups with the asset's slots.
                    let replaced = self.tables.payload_meshes.get(&handle);
                    let (mesh_ref, groups) = match replaced {
                        Some(payload) => (MeshRef::Payload(handle), &payload.groups),
                        None => (MeshRef::Static(mesh_id), &mesh.groups),
                    };
                    for (slot, start, count) in groups {
                        let material_id = overrides.get(slot).or_else(|| mesh.slots.get(slot));
                        let row =
                            material_id.and_then(|id| wanted(names, materials, &mut used, id));
                        let (material_ref, color, emission) = match row {
                            Some((id, row)) => {
                                let (color, emission) =
                                    instance_colors(&row.descriptor, parameters.get(slot));
                                (MaterialRef::Retained(id), color, emission)
                            }
                            None => (MaterialRef::LitFallback, slot_color(*slot), [0.0; 3]),
                        };
                        parts.push((
                            Part {
                                mesh: mesh_ref.clone(),
                                first_index: *start,
                                index_count: *count,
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
                    let (color, emission) = match &material {
                        // A splat core: its vertex colours scaled by the
                        // splat multiplier, in linear light.
                        _ if core.is_some() => {
                            let ([r, g, b], _) = core.unwrap_or(([1.0; 3], false));
                            ([r, g, b, 1.0], [0.0; 3])
                        }
                        MaterialRef::Retained(id) => match materials.get(*id) {
                            Some(row) => instance_colors(
                                &row.descriptor,
                                slot.zip(parameters)
                                    .and_then(|(slot, table)| table.get(&slot)),
                            ),
                            None => ([1.0; 4], [0.0; 3]),
                        },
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
                            first_index: 0,
                            index_count,
                            material,
                            wireframe,
                        },
                        row,
                    ));
                }
            }
            NodeKind::Scatter(patch) => {
                // Level 0 is the patch's own mesh, then its farther levels; a
                // level whose mesh is not defined is left out until it is,
                // and an impostor level until its views are baked.
                let mut impostors = impostor_levels.iter();
                let levels = std::iter::once((&patch.asset, &patch.material_overrides, 0.0, None))
                    .chain(patch.lods.iter().map(|lod| {
                        let impostor = lod.impostor.then(|| impostors.next().cloned().flatten());
                        (&lod.asset, &lod.material_overrides, lod.start, impostor)
                    }));
                for (asset, overrides, start, impostor) in levels {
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
                        // its source's materials are named so their changes
                        // bake it again.
                        for (slot, _, _) in &mesh.groups {
                            if let Some(id) = overrides
                                .iter()
                                .rfind(|binding| binding.slot == *slot)
                                .map(|binding| &binding.material)
                                .or_else(|| mesh.slots.get(slot))
                            {
                                let _ = wanted(names, materials, &mut used, id);
                            }
                        }
                        let Some((id, _)) = baked
                            .as_ref()
                            .and_then(|baked| wanted(names, materials, &mut used, baked))
                        else {
                            continue;
                        };
                        let level = level_starts.len() as u8;
                        level_starts.push(start);
                        let mut row = PartRow::new([1.0; 4], [0.0; 3]);
                        row.fade = [
                            patch.fade.start,
                            patch.fade.end,
                            patch.fade.near_start,
                            patch.fade.near_end,
                        ];
                        parts.push((
                            Part {
                                mesh: MeshRef::Builtin(Builtin::Quad),
                                first_index: 0,
                                index_count: 0,
                                material: MaterialRef::Retained(id),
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
                        let top = mesh.bounds.max.y;
                        let rows: Vec<f32> = patch
                            .instances
                            .iter()
                            .flat_map(|instance| crate::scatter::copy_row(instance, 0, top))
                            .collect();
                        scattered = Some((copies, rows));
                    }
                    let level = level_starts.len() as u8;
                    level_starts.push(start);
                    last_mesh_level = level;
                    for (slot, first, count) in &mesh.groups {
                        let material_id = overrides
                            .iter()
                            .rfind(|binding| binding.slot == *slot)
                            .map(|binding| &binding.material)
                            .or_else(|| mesh.slots.get(slot));
                        let (material_ref, color, emission) = match material_id
                            .and_then(|id| wanted(names, materials, &mut used, id))
                        {
                            Some((id, row)) => {
                                let (color, emission) = instance_colors(&row.descriptor, None);
                                (MaterialRef::Retained(id), color, emission)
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
                                first_index: *first,
                                index_count: *count,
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
            NodeKind::Group | NodeKind::Light(_) | NodeKind::Sprite(_) | NodeKind::PartsRig(_) => {}
        }
        // A node draws nothing while a texture one of its materials samples
        // is being prepared, or its product shader's variant made
        // (`prepare.rs`): the material is defined again, or its users
        // rebuilt, when it is taken in, which rebuilds the node.
        let mut waits = false;
        for (part, _) in &parts {
            let MaterialRef::Retained(id) = part.material else {
                continue;
            };
            if let Some(row) = materials.get(id) {
                let on = material_waits_on(&mut self.preparation, &row.descriptor, row.features);
                waits |= !on.is_empty();
                if let Some(noted) = &mut self.kept_waits {
                    noted.extend(on);
                }
            }
        }
        if waits {
            parts.clear();
            part_levels.clear();
            part_impostors.clear();
            part_cores.clear();
            level_starts.clear();
            scattered = None;
        }
        let (world, shown, layer) = (node.world, node.world_visible, node.world_layer);
        let casts = node.shadow_casting.is_cast();
        let mut ids = Vec::with_capacity(parts.len());
        // A scattered node's copies' bounds under it, by mesh, and how far a
        // copy reaches from its origin.
        let mut scattered_bounds: Vec<(MeshRef, Aabb)> = Vec::new();
        let mut copy_radius: f32 = 0.0;
        let mut waiting = false;
        for (index, (mut part, mut row)) in parts.into_iter().enumerate() {
            if let MeshRef::Builtin(kind) = part.mesh {
                part.index_count = self.builtins[&kind].groups[0].2;
            }
            let mesh = self
                .mesh(&part.mesh)
                .expect("each kind above binds only meshes that are defined");
            if let Some(space) = mesh.texture_space {
                // Far from the world origin the material's period keeps the
                // origin small (`texture_period`).
                let period = match part.material {
                    MaterialRef::Retained(id) => self
                        .tables
                        .materials
                        .get(id)
                        .and_then(|row| row.texture_period),
                    _ => None,
                };
                let [x, y, z] = period.map_or(space.origin, |period| {
                    crate::texture_period::wrapped(space.origin, period)
                });
                row.texture_space = [x, y, z, 1.0 / space.cell_size];
            }
            if let Some(morph) = mesh.morph.as_ref() {
                row.fade = self.morph_fade(handle, morph);
            }
            row.palette = mesh.layer_palette;
            let bounds = match &scattered {
                Some((copies, _)) => {
                    match scattered_bounds.iter().find(|(seen, _)| *seen == part.mesh) {
                        Some((_, bounds)) => *bounds,
                        None => {
                            let bounds = copies.iter().fold(Aabb::EMPTY, |bounds, copy| {
                                bounds.union(&mesh.bounds.transformed(copy))
                            });
                            let local = &mesh.bounds;
                            copy_radius =
                                copy_radius.max(local.min.abs().max(local.max.abs()).length());
                            scattered_bounds.push((part.mesh.clone(), bounds));
                            bounds
                        }
                    }
                }
                None => mesh.bounds,
            };
            // Edges the device has no room for (twice the indices): the part
            // draws its triangles.
            if part.wireframe && mesh.edges.get().is_none() {
                match crate::gpu::allocating(&self.gpu.device, || {
                    edge_buffer(&self.gpu.device, &mesh.cpu.indices)
                }) {
                    Ok(edges) => {
                        let _ = mesh.edges.set(edges);
                    }
                    Err(_) => part.wireframe = false,
                }
            }
            let (descriptor, features, mean) = match part.material {
                MaterialRef::Retained(id) => match self.tables.materials.get(id) {
                    Some(row) => (Some(&row.descriptor), row.features, row.mean),
                    // Named but not defined: the lit fallback until it is.
                    None => {
                        part.material = MaterialRef::LitFallback;
                        (None, Features::default(), None)
                    }
                },
                MaterialRef::Unlit => (None, Features::UNLIT, None),
                MaterialRef::LitFallback => (None, Features::default(), None),
            };
            let impostor = part_impostors.get(index).copied().unwrap_or(false);
            let core = part_cores.get(index).copied().unwrap_or(false);
            let billboard = mesh.billboard && scattered.is_some() && !impostor;
            let mut features = (features | mesh.features())
                .with(Features::SCATTER, scattered.is_some())
                .with(Features::IMPOSTOR, impostor)
                .with(Features::BILLBOARD, billboard);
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
            let mean = mean.unwrap_or(crate::probes::MaterialMean::WHITE);
            let surface = (mesh.topology == Topology::Triangles).then(|| Surface {
                geometry: mesh.cpu.clone(),
                mean: Vec3::from(mean.albedo),
                glow: Vec3::from(mean.emission),
            });
            let displacement = descriptor
                .and_then(|descriptor| descriptor.shader.as_ref())
                // A negative bound would shrink the culling box; it grows none.
                .map_or(0.0, |shader| shader.displacement_bound.max(0.0));
            let class = PartClass {
                blend: row.color[3] < 1.0 || descriptor.is_some_and(blends),
                // An impostor card casts no shadow: its copies cast at the
                // last mesh level (`scatter_select.wgsl`).
                shadow: !impostor
                    && !billboard
                    && !core
                    && descriptor.is_none_or(|descriptor| {
                        !blends(descriptor) || descriptor.translucent_shadow
                    }),
                double_sided: descriptor.is_some_and(|descriptor| descriptor.double_sided),
                lines: part.wireframe || mesh.topology == Topology::Lines,
                features,
            };
            // A part drawing a variant not yet made waits for it, and the
            // whole node with it (below). A node that drew does not wait
            // on the standard shader: a material or mesh changed under it
            // makes the variant here, as the part is noted, so the node
            // never leaves the picture for a frame. A product shader's
            // variant is never composed in a call (#10913), so its node
            // waits either way.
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
            let may_wait = !drew || class.features.product() != 0;
            let ready = !may_wait || self.part_variant_ready(class, Some(view_layer), may_cast);
            // Both asked for, so both are made at once.
            let selected_ready = !(selected && may_wait)
                || self.part_variant_ready(selected_class, Some(view_layer), selected_may_cast);
            if !(ready && selected_ready) {
                waiting = true;
            }
            if waiting {
                continue;
            }
            self.prepare_part(class, view_layer, may_cast);
            if selected {
                // Its selected copies draw with their own pipelines.
                self.prepare_part(selected_class, view_layer, selected_may_cast);
            }
            let id = self
                .tables
                .parts
                .insert(part, row, bounds, displacement, class);
            if let Some(surface) = surface {
                self.tables.parts.set_surface(id, surface);
            }
            let level = part_levels.get(index).copied();
            self.tables.parts.state[id as usize].scatter_level = level;
            if let (Some((_, rows)), Some(0)) = (&scattered, level) {
                // A level-0 part's copies, each naming it; set before the
                // first write, so they mark nothing the indirect light reads.
                let mut rows = rows.clone();
                for row in rows.as_chunks_mut::<{ crate::scatter::COPY_FLOATS }>().0 {
                    row[crate::scatter::PART_LANE] = f32::from_bits(id);
                }
                // Rows given back this update (a patch destroyed or rebuilt)
                // are free for these before the ceiling is met.
                for range in std::mem::take(&mut self.tables.parts.freed_copies) {
                    self.scatter_copies.remove(range);
                }
                let copies = self.scatter_copies.insert(rows);
                self.tables.parts.state[id as usize].copies = Some(copies);
            }
            self.tables.parts.write(id, &world, shown, layer, casts);
            ids.push(id);
        }
        // Rebuilt when a variant is taken in (`install_prepared`).
        if waiting {
            for id in ids.drain(..) {
                self.tables.parts.remove(id);
            }
            scattered = None;
            self.waiting_for_variants.insert(handle);
        }
        if scattered.is_some() {
            // A patch is refused whole: when one part's rows did not fit,
            // the others give theirs back, so no group draws without the
            // rest, and its copies are counted once, on its first part
            // (`scatter.rs`).
            let state = &mut self.tables.parts.state;
            let held: Vec<_> = ids
                .iter()
                .filter_map(|id| state[*id as usize].copies.map(|range| (*id, range)))
                .collect();
            if held.iter().any(|(_, range)| range.refused > 0) {
                let copies = held
                    .iter()
                    .map(|(_, range)| range.count + range.refused)
                    .max()
                    .unwrap_or(0);
                for (index, (id, range)) in held.into_iter().enumerate() {
                    self.scatter_copies.remove(range);
                    let counted = if index == 0 { copies } else { 0 };
                    state[id as usize].copies = Some(self.scatter_copies.refuse(counted));
                }
            }
        }
        if let (Some(_), Some(NodeKind::Scatter(patch))) = (
            &scattered,
            self.tables.nodes.get(&handle).map(|node| &node.kind),
        ) {
            let mut levels: Vec<Vec<crate::tables::PartId>> = vec![Vec::new(); level_starts.len()];
            for (id, level) in ids.iter().zip(&part_levels) {
                levels[usize::from(*level)].push(*id);
            }
            // A level-0 mesh with no groups (an empty mesh is admitted with
            // none) gives level 0 no part, and so no copies: indexing its
            // first part panicked here. The patch draws nothing, its farther
            // levels included.
            if let Some(&first) = levels[0].first() {
                let copies = self.tables.parts.state[first as usize]
                    .copies
                    .expect("a level-0 scatter part holds rows");
                self.tables.scatter_runs.insert(
                    handle,
                    crate::tables::ScatterRun {
                        copies,
                        part: first,
                        levels,
                        starts: level_starts,
                        band: patch.lod_band,
                        thinning: patch.thinning.points.clone(),
                        max_scale: patch.thinning.max_scale,
                        radius: copy_radius,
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
        // Kept while the meshes and materials it drew with are defined: one
        // released rebuilds it.
        let materials = &self.tables.materials;
        let defined = |part: &Part| {
            let mesh = match &part.mesh {
                MeshRef::Static(asset) => self.tables.static_meshes.get(*asset).is_some(),
                MeshRef::Payload(owner) => self.tables.payload_meshes.contains_key(owner),
                MeshRef::Builtin(_) => true,
                MeshRef::AnimatedRigid(..) | MeshRef::AnimatedSkinned(..) => false,
            };
            mesh && match part.material {
                MaterialRef::Retained(id) => materials.get(id).is_some(),
                _ => true,
            }
        };
        let held = (waits || waiting)
            && !kept.is_empty()
            && kept.iter().all(|&part| {
                self.tables.parts.meta[part as usize]
                    .as_ref()
                    .is_none_or(defined)
            });
        if !held {
            for part in kept.drain(..) {
                self.tables.parts.remove(part);
            }
        }
        if let Some(node) = self.tables.nodes.get_mut(&handle) {
            if held {
                used.extend_from_slice(&node.names);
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
        match held {
            true => self.holding.insert(handle),
            false => self.holding.remove(&handle),
        };
        held
    }

    /// Re-derive the nodes naming any of `ids` (`Tables::users`): an asset
    /// or material they name was defined, redefined or released.
    pub(crate) fn rebuild_users(&mut self, ids: &[u32]) {
        for handle in self.users_of_any(ids) {
            self.rebuild_parts(handle);
        }
    }

    /// The same, after materials they name changed in place: a node that
    /// draws keeps its parts while what they change to waits.
    fn rebuild_users_keeping(&mut self, ids: &[u32]) {
        for handle in self.users_of_any(ids) {
            self.rebuild_parts_keeping(handle);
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
        self.tables
            .users
            .get(&id)
            .map(|nodes| nodes.iter().copied().collect())
            .unwrap_or_default()
    }

    /// The uploaded mesh a part draws, if it is (still) defined.
    pub(crate) fn mesh(&self, mesh: &MeshRef) -> Option<&GpuMesh> {
        match mesh {
            MeshRef::Static(asset) => self.tables.static_meshes.get(*asset),
            MeshRef::Payload(handle) => self.tables.payload_meshes.get(handle),
            MeshRef::Builtin(kind) => self.builtins.get(kind),
            MeshRef::AnimatedRigid(..) | MeshRef::AnimatedSkinned(..) => self.animated_mesh(mesh),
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
        let lit = (self.tables.sky_light).is_some_and(|light| light.intensity > 0.0);
        if let (true, Environment::Sky(sky)) = (lit, &self.tables.environment) {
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
        let dependents: Vec<RenderMaterialDescriptor> = self
            .tables
            .materials
            .sampling(&texture.id)
            .map(|row| row.descriptor.clone())
            .filter(|descriptor| {
                // One defined again since is defined below, as it is now.
                self.tables
                    .names
                    .get(&descriptor.id)
                    .is_none_or(|id| !self.redefining.contains_key(&id))
            })
            .collect();
        for descriptor in dependents {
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
    /// workers have prepared, at the start of a committed call.
    /// Returns those that failed.
    pub fn take_prepared(&mut self) -> Vec<ApplyIssue> {
        self.install_prepared(false)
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
        self.install_prepared(true)
    }

    /// Take in what workers have prepared (`prepare.rs`); with `wait`,
    /// everything being prepared. Returns the definitions that failed.
    fn install_prepared(&mut self, wait: bool) -> Vec<ApplyIssue> {
        let mut issues = Vec::new();
        // Taking a variant in can ask for more (a material's, then its
        // parts'): waiting waits for those too.
        loop {
            let finished = self.preparation.take_finished(wait);
            let took = !finished.is_empty();
            let mut variants = false;
            self.install_finished(finished, &mut issues, &mut variants);
            self.redefine_ready_materials();
            self.advance_options();
            if variants && self.traced_waits {
                // The world sun's shadows are traced once its target is
                // filled (`traced_world_ready`).
                self.tables.lights_dirty = true;
            }
            if variants {
                for handle in std::mem::take(&mut self.waiting_for_variants) {
                    self.rebuild_parts_keeping(handle);
                }
            }
            self.preparation.taken_in();
            if !wait || !took || self.preparation.is_idle() {
                self.release_unheld();
                return issues;
            }
        }
    }

    /// Define the materials defined again while what they changed to was
    /// prepared, as they were last defined, once nothing they wait on is
    /// still being prepared: until then none is realized again (its terrain
    /// layer arrays, say).
    fn redefine_ready_materials(&mut self) {
        if self.redefining.is_empty() {
            return;
        }
        // One placed drops what its users' queued definitions waited on,
        // those the pass looked at already included: it looks again.
        let mut placed = true;
        while placed {
            placed = false;
            let ids: Vec<u32> = self.redefining.keys().copied().collect();
            for id in ids {
                let preparation = &mut self.preparation;
                let waits = self
                    .redefining_waits
                    .get(&id)
                    .is_some_and(|on| on.iter().any(|waited| preparation.join(waited)));
                if waits {
                    continue;
                }
                if let Some(descriptor) = self.redefining.remove(&id) {
                    // Its errors were reported when it was defined.
                    let _ = self.define_material(descriptor);
                    placed |= !self.redefining.contains_key(&id);
                }
            }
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
                    crate::prepare::Definition::Variant { features, wanted },
                    Ok(crate::prepare::Prepared::Variant(mut made)),
                ) => {
                    *variants = true;
                    let errors = std::mem::take(&mut made.errors);
                    self.layouts.install_variant(&mut self.pipelines, *made);
                    for detail in &errors {
                        issues.push(ApplyIssue {
                            op: "defineMaterial",
                            detail: detail.clone(),
                        });
                    }
                    if wanted == crate::variants::Wanted::Material {
                        if let Some(error) = errors.first() {
                            self.failed_variants.insert(features, error.clone());
                        }
                        self.material_variant_made(features, !errors.is_empty());
                    }
                }
                (definition, result) => issues.push(ApplyIssue {
                    op: match definition {
                        crate::prepare::Definition::Texture(_) => "defineTexture",
                        crate::prepare::Definition::Mesh(_) => "defineStaticMesh",
                        crate::prepare::Definition::Animated(_) => "defineAnimatedMesh",
                        crate::prepare::Definition::Variant { .. } => "defineMaterial",
                    },
                    detail: result.err().unwrap_or_default(),
                }),
            }
        }
    }

    fn define_material(&mut self, descriptor: RenderMaterialDescriptor) -> Result<(), String> {
        // The indirect light needs no mark of its own: placing the material
        // rebuilds the parts naming it, and their removed bounds rebake
        // the bricks they reach; its albedo factor goes with its row.
        let texture = descriptor
            .texture
            .as_ref()
            .and_then(|id| self.tables.textures.get(id));
        let mut params = MaterialParams::of(&descriptor, texture.map(|texture| texture.size));
        params.terrain_layers = descriptor.terrain_layers.as_ref().map(|layers| {
            TerrainLayerParams::of(layers, |id| {
                self.tables.textures.get(id).map(|texture| texture.size)
            })
        });
        self.place_material(descriptor, &params, true)
    }

    /// Compose the image effect from its shader as now defined, or turn it
    /// off; the same shader keeps its pipelines unless `recompose` (its
    /// source was redefined). A shader not yet defined, or one that does not
    /// compose, leaves it off; the latter is an error naming its file and
    /// line.
    pub(crate) fn compose_image_effect(&mut self, recompose: bool) -> Result<(), String> {
        let product = self.tables.image_effect.as_ref().and_then(|effect| {
            self.tables
                .shaders
                .get(&effect.shader)
                .map(|(_, product)| *product)
        });
        let device = self.gpu.device.clone();
        self.image_effect
            .set(&device, &mut self.layouts.shaders, product, recompose)
    }

    /// Hold a product shader, and redefine the materials it shades so they
    /// compile it. Its error, if it does not compose, names its file and
    /// line; those materials draw with the standard shade stage.
    fn define_shader(&mut self, shader: &render_model::ShaderDescriptor) -> Result<(), String> {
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
            .image_effect
            .as_ref()
            .is_some_and(|effect| effect.shader == shader.id)
        {
            self.compose_image_effect(true)?;
        }
        // Each material drawn with the shader, or defined again to it, is
        // defined again as last defined: one waiting for another shader's
        // variant (`redefining`) goes on waiting for it, drawing as it was.
        let uses = |descriptor: &RenderMaterialDescriptor| {
            descriptor
                .shader
                .as_ref()
                .is_some_and(|used| used.shader == shader.id)
        };
        let dependents: Vec<RenderMaterialDescriptor> = self
            .tables
            .materials
            .ids()
            .filter_map(|id| {
                let drawn = &self.tables.materials.get(id)?.descriptor;
                let latest = self.redefining.get(&id).unwrap_or(drawn);
                (uses(drawn) || uses(latest)).then(|| latest.clone())
            })
            .collect();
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

    /// Store a material row with `params` and re-derive the parts drawing it.
    /// A product shader that is not defined, or does not compose, is an
    /// error; the material is stored and draws with the standard shade stage.
    pub(crate) fn insert_material(
        &mut self,
        descriptor: RenderMaterialDescriptor,
        params: &MaterialParams,
    ) -> Result<(), String> {
        self.place_material(descriptor, params, false)
    }

    /// The same, for a material the product defines: defined again while a
    /// texture it samples or its variant is being prepared (`when_ready`),
    /// it draws as it was until then, so what draws it goes on as it did.
    fn place_material(
        &mut self,
        descriptor: RenderMaterialDescriptor,
        params: &MaterialParams,
        when_ready: bool,
    ) -> Result<(), String> {
        let texture = descriptor
            .texture
            .as_ref()
            .and_then(|id| self.tables.textures.get(id));
        let (bind_group, features) =
            self.material_bind_group(&descriptor.id, params, texture.unwrap_or(&self.white));
        let mut error = None;
        let product = match &descriptor.shader {
            Some(used) => match self.tables.shaders.get(&used.shader) {
                Some((_, product)) => *product,
                None => {
                    error = Some(format!("{} is not defined", used.shader));
                    0
                }
            },
            None => 0,
        };
        let mut features = features.with_product(product);
        // A product shader that did not compose where it was made draws with
        // the standard shade stage (`material_variant_made`).
        if let Some(failed) = self.failed_variants.get(&features) {
            error = Some(failed.clone());
            features = features.with_product(0);
        }
        self.prepare_material(features, blends(&descriptor), descriptor.double_sided);
        if descriptor
            .shader
            .as_ref()
            .is_some_and(|shader| shader.skinned)
        {
            self.prepare_skinned(features, &descriptor);
        }
        let composed = self.layouts.shader_errors.drain(..).next();
        if let Some(composed) = composed {
            error = Some(composed);
            features = features.with_product(0);
            self.prepare_material(features, blends(&descriptor), descriptor.double_sided);
        }
        let id = self.tables.names.id(&descriptor.id);
        // It is defined once nothing waits (`redefine_ready_materials`); a
        // newer definition replaces it.
        // What a definition it replaces waited on is its own: this one
        // waits on its dependencies alone, and its users' (below).
        self.redefining_waits.remove(&id);
        let waits_on = match when_ready && self.tables.materials.get(id).is_some() {
            true => material_waits_on(&mut self.preparation, &descriptor, features),
            false => Vec::new(),
        };
        if !waits_on.is_empty() {
            self.redefining.insert(id, descriptor);
            self.redefining_waits.insert(id, waits_on);
            return error.map_or(Ok(()), Err);
        }
        self.redefining.remove(&id);
        let replaced = self.tables.materials.insert(
            id,
            MaterialRow {
                texture_period: crate::texture_period::texture_period(
                    descriptor.texture.as_deref(),
                    params,
                    |texture| self.tables.textures.get(texture).map(|held| held.repeat),
                ),
                mean: {
                    let emissive = (params.maps.emissive.as_ref()).map(|map| map.texture.as_str());
                    let thumbs = &self.tables.texture_thumbs;
                    Some(match when_ready {
                        true => crate::probes::material_mean(&descriptor, emissive, thumbs),
                        false => crate::probes::MaterialMean {
                            emission: crate::probes::emission_mean(emissive, thumbs),
                            ..crate::probes::MaterialMean::WHITE
                        },
                    })
                },
                descriptor,
                bind_group,
                features,
                maps: params.maps.clone(),
            },
        );
        // Parts bound to this material carry its colour and emission in their
        // rows, parts waiting for it draw the fallback, and impostors baked
        // with it bake again: re-derive the nodes that name it.
        let name = self.tables.names.name(id).to_owned();
        let mut rebuilt = self.forget_impostors(&name);
        rebuilt.push(id);
        // The queued definitions sharing a user with it before its users
        // are rebuilt, which may unlink them (a node made again in place
        // of one that drew, say, drawing what it kept until now).
        let sharing = self.sharing_a_user(id);
        let watch = when_ready && replaced.is_some();
        if watch {
            self.kept_waits = Some(Vec::new());
        }
        self.rebuild_users_keeping(&rebuilt);
        let mut kept_waits = self.kept_waits.take().unwrap_or_default();
        // A user keeps the parts that drew while its new ones wait (for a
        // part variant of their own, product data say, or a texture
        // another of its materials samples): they would draw their old
        // shader with the new definition's uniforms and textures. The row
        // that drew draws on, and the definition waits for those too.
        kept_waits.sort_unstable();
        kept_waits.dedup();
        if let (true, Some(drawn)) = (!kept_waits.is_empty(), replaced) {
            if let Some(waiting) = self.tables.materials.insert(id, drawn) {
                self.redefining.insert(id, waiting.descriptor);
                self.redefining_waits.insert(id, kept_waits);
            }
            self.rebuild_users_keeping(&rebuilt);
            return error.map_or(Ok(()), Err);
        }
        // What its users wait for may change with it: a definition queued
        // for a material they shared, or share now, looks again at the end
        // of the call (`redefine_ready_materials`), not at what it waited
        // on before.
        for queued in sharing.into_iter().chain(self.sharing_a_user(id)) {
            self.redefining_waits.remove(&queued);
        }
        error.map_or(Ok(()), Err)
    }

    /// The materials defined again and waiting (`redefining_waits`) that
    /// share a user with material `id`.
    fn sharing_a_user(&self, id: u32) -> Vec<u32> {
        let (Some(mine), false) = (self.tables.users.get(&id), self.redefining_waits.is_empty())
        else {
            return Vec::new();
        };
        (self.redefining_waits.keys().copied())
            .filter(|queued| {
                *queued != id
                    && (self.tables.users.get(queued))
                        .is_some_and(|theirs| !theirs.is_disjoint(mine))
            })
            .collect()
    }

    /// Ask for the variants a skinned mesh's part draws a product shader
    /// material with (`MaterialShaderDescriptor::skinned`), as
    /// `part_variant_ready` will, with and without vertex tangents.
    fn prepare_skinned(&mut self, features: Features, descriptor: &RenderMaterialDescriptor) {
        if features.product() == 0 {
            return;
        }
        for streams in [
            Features::SKINNED,
            Features::SKINNED | Features::VERTEX_TANGENTS,
        ] {
            // Whatever layer and node the mesh turns out to be on: its
            // casters too.
            self.part_variant_ready(
                PartClass {
                    blend: blends(descriptor),
                    shadow: false,
                    double_sided: descriptor.double_sided,
                    lines: false,
                    features: features | streams,
                },
                None,
                true,
            );
        }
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

    /// Ask the workers for a product shader's material's variant as it is
    /// defined, so its error is known and a part drawing it draws at once
    /// (`variants.rs`). A standard material asks for nothing: its pipelines
    /// follow the parts that draw it, which add their meshes' features.
    pub(crate) fn prepare_material(&mut self, features: Features, blend: bool, double_sided: bool) {
        if features.product() != 0 {
            let passes = material_passes(blend, double_sided);
            // No part names it yet: its casters too, as a part that casts
            // may draw it.
            self.request_variant(features, passes, crate::variants::Wanted::Material, true);
        }
    }

    /// Ask the workers to make what drawing `features` in `passes` needs
    /// and is not made yet (`variants.rs`), its casters only for what may
    /// cast (`casts`). Whether everything is made, so it draws.
    pub(crate) fn request_variant(
        &mut self,
        features: Features,
        passes: &[Pass],
        wanted: crate::variants::Wanted,
        casts: bool,
    ) -> bool {
        let id = variant_id(features, passes, wanted);
        if self.preparation.join(&id) {
            return false;
        }
        let Some(work) = self.layouts.variant_work(
            &self.pipelines,
            features,
            passes,
            wanted,
            casts,
            self.options.shadows,
        ) else {
            return true;
        };
        let device = self.gpu.device.clone();
        #[cfg(all(feature = "webgpu", target_arch = "wasm32"))]
        let later = work.clone().make_later(&device);
        let definition = crate::prepare::Definition::Variant { features, wanted };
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
        false
    }

    /// Whether a part of `class` on `layer` draws now: the variant it draws
    /// with is made, its caster too if it may cast (`casts`), or is asked
    /// for and it waits.
    fn part_variant_ready(
        &mut self,
        class: PartClass,
        layer: Option<ViewLayer>,
        casts: bool,
    ) -> bool {
        let mut passes = vec![Pass::of(class, false), Pass::of(class, true)];
        passes.dedup();
        let wanted = crate::variants::Wanted::Part(layer);
        let ready = self.request_variant(class.features, &passes, wanted, casts);
        if let (false, Some(noted)) = (ready, &mut self.kept_waits) {
            noted.push(variant_id(class.features, &passes, wanted));
        }
        ready
    }

    /// A product shader variant materials with `features` asked for was
    /// taken in: what draws them draws, with the standard shade stage if
    /// the shader did not compose (`insert_material`).
    fn material_variant_made(&mut self, features: Features, failed: bool) {
        let made: Vec<RenderMaterialDescriptor> = self
            .tables
            .materials
            .values()
            .filter(|row| row.features == features)
            .map(|row| row.descriptor.clone())
            .filter(|descriptor| {
                self.tables
                    .names
                    .get(&descriptor.id)
                    .is_none_or(|id| !self.redefining.contains_key(&id))
            })
            .collect();
        if failed {
            for descriptor in made {
                // Its error was reported as the variant was taken in.
                let _ = self.define_material(descriptor);
            }
            return;
        }
        let ids: Vec<u32> = made
            .iter()
            .filter_map(|descriptor| self.tables.names.get(&descriptor.id))
            .collect();
        self.rebuild_users_keeping(&ids);
    }

    /// A material's bind group and the features its variant compiles, its
    /// maps resolved to retained textures. A map whose texture is not
    /// retained is left out: it binds white and its feature is off.
    pub(crate) fn material_bind_group(
        &self,
        label: &str,
        params: &MaterialParams,
        texture: &GpuTexture,
    ) -> (wgpu::BindGroup, Features) {
        #[cfg(test)]
        self.materials_realized
            .set(self.materials_realized.get() + 1);
        let retained = |map: &MapSlot| self.tables.textures.contains_key(&map.texture);
        let params = MaterialParams {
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
        };
        let lookup = |map: Option<&MapSlot>| {
            map.and_then(|map| self.tables.textures.get(&map.texture))
                .unwrap_or(&self.white)
        };
        // A layered material's arrays: its own maps as layer 0, then its
        // layers. Without room for them it draws its own maps alone.
        let mut params = params;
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
        if asset.deferred {
            // The work holds the resource, or the streams the call read when
            // it is not shared; it reads, interleaves and uploads.
            let held =
                match resources::held_resource(resources::mesh_resource(&asset.payload), resources)
                {
                    Some(shared) => resources::Held::Shared(shared),
                    None => {
                        resources::Held::Copied(resources::mesh_streams(&asset.payload, resources)?)
                    }
                };
            let gpu = self.gpu.clone();
            let prepared = asset.clone();
            self.preparation.start(
                asset.asset.clone(),
                crate::prepare::Definition::Mesh(Box::new(asset.clone())),
                Box::new(move || {
                    let streams = match held {
                        resources::Held::Shared(shared) => {
                            resources::mesh_streams(&prepared.payload, &shared)?
                        }
                        resources::Held::Copied(streams) => streams,
                    };
                    upload_static_mesh(&gpu, &prepared, &streams)
                        .map(|mesh| crate::prepare::Prepared::Mesh(Box::new(mesh)))
                }),
            );
            return Ok(());
        }
        self.preparation.forget(&asset.asset);
        let streams = resources::mesh_streams(&asset.payload, resources)?;
        let mesh = upload_static_mesh(&self.gpu, asset, &streams)?;
        self.install_static_mesh(asset, mesh)
    }

    /// Take in an uploaded static mesh: its instances and scatter patches
    /// draw it, including those that arrived before it.
    fn install_static_mesh(
        &mut self,
        asset: &StaticMeshAsset,
        mesh: GpuMesh,
    ) -> Result<(), String> {
        let id = self.tables.names.id(&asset.asset);
        self.tables.static_meshes.insert(id, mesh);
        self.static_pool_pending.push(id);
        // Its instances and scatter patches draw it, including those that
        // arrived before it (scatter patches come from another service's
        // frames than the mesh's appearance), and its impostors bake again.
        let mut rebuilt = self.forget_impostors(&asset.asset);
        rebuilt.push(id);
        self.rebuild_users(&rebuilt);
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

    /// Rewrite the morph rows of `handle`'s parts (its focus or place moved).
    fn refresh_morph(&mut self, handle: RenderHandle) {
        let Some(node) = self.tables.nodes.get(&handle) else {
            return;
        };
        let rows: Vec<(crate::tables::PartId, [f32; 4])> = node
            .parts
            .iter()
            .filter_map(|id| {
                let part = self.tables.parts.meta[*id as usize].as_ref()?;
                let morph = self.mesh(&part.mesh)?.morph.as_ref()?;
                Some((*id, self.morph_fade(handle, morph)))
            })
            .collect();
        for (id, fade) in rows {
            self.tables.parts.set_fade(id, fade);
        }
    }

    pub(crate) fn upload_mesh(
        &self,
        label: &str,
        streams: &resources::MeshStreams,
        topology: Topology,
        groups: Vec<(u16, u32, u32)>,
        slots: BTreeMap<u16, String>,
    ) -> Result<GpuMesh, String> {
        upload_mesh(&self.gpu, label, streams, topology, groups, slots)
    }

    pub(crate) fn upload_vertices(
        &self,
        label: &str,
        vertices: &[f32],
        indices: &[u32],
        topology: Topology,
        groups: Vec<(u16, u32, u32)>,
        slots: BTreeMap<u16, String>,
    ) -> Result<GpuMesh, String> {
        upload_vertices(&self.gpu, label, vertices, indices, topology, groups, slots)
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
fn upload_static_mesh(
    gpu: &crate::Gpu,
    asset: &StaticMeshAsset,
    streams: &resources::MeshStreams,
) -> Result<GpuMesh, String> {
    let mut mesh = upload_mesh(
        gpu,
        &asset.asset,
        streams,
        Topology::Triangles,
        asset
            .payload
            .groups
            .iter()
            .map(|group| (group.material_slot, group.start, group.count))
            .collect(),
        asset
            .material_slots
            .iter()
            .map(|slot| (slot.slot, slot.material.clone()))
            .collect(),
    )?;
    mesh.billboard = asset.payload.billboard;
    attach_layer_weights(gpu, &mut mesh, &asset.payload, &asset.asset)?;
    mesh.texture_space = asset.payload.texture_space;
    attach_morph(gpu, &mut mesh, &asset.payload, &asset.asset)?;
    attach_product_data(gpu, &mut mesh, &asset.payload, &asset.asset)?;
    attach_water_bed(gpu, &mut mesh, &asset.payload, &asset.asset)?;
    Ok(mesh)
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
        .positions
        .iter()
        .zip(morph.targets.as_chunks::<3>().0)
    {
        mesh.bounds
            .include(*position + Vec3::new(0.0, target[0], 0.0));
    }
    mesh.morph = Some(crate::tables::MorphStream {
        targets,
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
    let buffer = crate::gpu::allocating(device, || {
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
    mesh.layer_weights = Some(buffer);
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

pub(crate) fn upload_mesh(
    gpu: &crate::Gpu,
    label: &str,
    streams: &resources::MeshStreams,
    topology: Topology,
    groups: Vec<(u16, u32, u32)>,
    slots: BTreeMap<u16, String>,
) -> Result<GpuMesh, String> {
    let vertex_count = streams.positions.len() / 3;
    let mut vertices = Vec::with_capacity(vertex_count * VERTEX_FLOATS);
    for vertex in 0..vertex_count {
        vertices.extend_from_slice(&streams.positions[vertex * 3..vertex * 3 + 3]);
        match streams.normals.get(vertex * 3..vertex * 3 + 3) {
            Some(normal) => vertices.extend_from_slice(normal),
            None => vertices.extend_from_slice(&[0.0, 1.0, 0.0]),
        }
        match streams
            .uvs
            .as_ref()
            .and_then(|uvs| uvs.get(vertex * 2..vertex * 2 + 2))
        {
            Some(uv) => vertices.extend_from_slice(uv),
            None => vertices.extend_from_slice(&[0.0, 0.0]),
        }
        match streams
            .colors
            .as_ref()
            .and_then(|colors| colors.get(vertex * 4..vertex * 4 + 4))
        {
            Some(color) => vertices.extend_from_slice(color),
            None => vertices.extend_from_slice(&[1.0; 4]),
        }
    }
    upload_vertices(
        gpu,
        label,
        &vertices,
        &streams.indices,
        topology,
        groups,
        slots,
    )
}

pub(crate) fn upload_vertices(
    gpu: &crate::Gpu,
    label: &str,
    vertices: &[f32],
    indices: &[u32],
    topology: Topology,
    groups: Vec<(u16, u32, u32)>,
    slots: BTreeMap<u16, String>,
) -> Result<GpuMesh, String> {
    let device = &gpu.device;
    // Copied from too: the selected scatter copies draw from a pool of
    // their meshes (`mesh_pool.rs`). A mesh the device has no room for
    // is refused, and what draws it draws nothing. Built into the ray
    // scene's acceleration structures on a device with ray queries.
    let ray_input = crate::ray_scene::mesh_input(device);
    let (vertex_buffer, index_buffer) = crate::gpu::allocating(device, || {
        (
            crate::gpu::buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: bytemuck::cast_slice(vertices),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_SRC | ray_input,
                },
            ),
            crate::gpu::buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: bytemuck::cast_slice(indices),
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_SRC | ray_input,
                },
            ),
        )
    })
    .map_err(|error| format!("{label} could not be uploaded: {error}"))?;
    let mut bounds = Aabb::EMPTY;
    let mut positions = Vec::with_capacity(vertices.len() / VERTEX_FLOATS);
    for vertex in vertices.as_chunks::<VERTEX_FLOATS>().0 {
        let position = Vec3::new(vertex[0], vertex[1], vertex[2]);
        bounds.include(position);
        positions.push(position);
    }
    Ok(GpuMesh {
        bounds,
        cpu: std::sync::Arc::new(crate::tables::CpuGeometry {
            positions,
            indices: indices.to_vec(),
        }),
        edges: Default::default(),
        extra: None,
        texture_space: None,
        distance_field: None,
        layer_weights: None,
        layer_palette: crate::tables::IDENTITY_PALETTE,
        billboard: false,
        vertex_occlusion: false,
        morph: None,
        product_data: None,
        water_bed: None,
        skinned: None,
        revision: 0,
        vertices: crate::tables::VertexStream::own(vertex_buffer),
        indices: index_buffer,
        topology,
        groups,
        slots,
    })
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

/// What a material waits on: each texture it samples that is being
/// prepared, and its product shader's variant being made (`prepare.rs`).
/// Each is its batch's work from now on, whichever batch started it
/// (`Preparation::join`).
fn material_waits_on(
    preparation: &mut crate::prepare::Preparation,
    descriptor: &RenderMaterialDescriptor,
    features: Features,
) -> Vec<String> {
    let mut on = Vec::new();
    if preparation.is_idle() {
        return on;
    }
    let variant = (features.product() != 0).then(|| {
        variant_id(
            features,
            material_passes(blends(descriptor), descriptor.double_sided),
            crate::variants::Wanted::Material,
        )
    });
    for id in descriptor.textures().cloned().chain(variant) {
        if preparation.join(&id) {
            on.push(id);
        }
    }
    on
}

/// A release of a mesh or material put off while kept parts draw with it
/// (`Renderer::put_off_release`), or of a destroyed deformed static mesh
/// instance's own mesh (`Renderer::destroy_node`).
#[derive(Debug, PartialEq)]
pub(crate) enum Release {
    StaticMesh(String),
    Material(String),
    Payload(RenderHandle),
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
    /// Terrain layers 1 to 31 over the material's own (a voxel surface's),
    /// drawn from its layer arrays (`layers.rs`).
    pub terrain_layers: Option<TerrainLayerParams>,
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
    /// The normal map's texture and scale.
    pub normal: Option<(String, f32)>,
}

impl TerrainLayerParams {
    /// Each layer's tiling resolved against its texture's size, if retained.
    pub(crate) fn of(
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
            terrain_layers: None,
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
    }
}

/// Whether a retained material draws alpha-blended.
/// The passes a material draws in.
pub(crate) fn material_passes(blend: bool, double_sided: bool) -> &'static [Pass] {
    match (blend, double_sided) {
        (false, false) => &[Pass::Opaque, Pass::OpaqueMirrored],
        (false, true) => &[Pass::OpaqueDoubleSided],
        (true, false) => &[Pass::Blend, Pass::BlendMirrored],
        (true, true) => &[Pass::BlendDoubleSided],
    }
}

/// What a product shader variant is prepared as (`prepare.rs`): one for
/// each feature set, passes and use.
fn variant_id(features: Features, passes: &[Pass], wanted: crate::variants::Wanted) -> String {
    format!("variant {features:?} {passes:?} {wanted:?}")
}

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
    }
    floats[WEATHER] = if params.keep_dry { 1.0 } else { 0.0 };
    floats[WEATHER + 1] = if params.sinks_under_snow { 1.0 } else { 0.0 };
    floats[WEATHER + 2] = params.screen_reflection;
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
                wind: None,
                water: None,
                metalness: 0.0,
                voxel_surface: None,
                triplanar: None,
                stochastic_tiling: None,
                parameters: Default::default(),
                product_textures: [None, None],
                maps: MaterialMaps::default(),
                terrain_layers: None,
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
                wind: None,
                water: None,
                metalness: 0.0,
                voxel_surface: None,
                triplanar: None,
                stochastic_tiling: None,
                parameters: Default::default(),
                product_textures: [None, None],
                maps: MaterialMaps::default(),
                terrain_layers: None,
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
fn instance_colors(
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
    (mul(base, tint), emission(color, intensity))
}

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

/// Remove `handle` from the users of each of `names`.
pub(crate) fn unlink_users(
    users: &mut std::collections::HashMap<u32, BTreeSet<RenderHandle>>,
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
        RenderDiff::Create { .. } => "create",
        RenderDiff::CreateSpriteBatch { .. } => "createSpriteBatch",
        RenderDiff::DefinePartsRig { .. } => "definePartsRig",
        RenderDiff::ReleasePartsRig { .. } => "releasePartsRig",
        RenderDiff::CreatePartsRig { .. } => "createPartsRig",
        RenderDiff::SetPartsRigPose { .. } => "setPartsRigPose",
        RenderDiff::Update { .. } => "update",
        RenderDiff::Destroy { .. } => "destroy",
        RenderDiff::ReplaceMeshPayload { .. } => "replaceMeshPayload",
        RenderDiff::ReplaceMeshDistanceField { .. } => "replaceMeshDistanceField",
        RenderDiff::CreateLight { .. } => "createLight",
        RenderDiff::UpdateLight { .. } => "updateLight",
        RenderDiff::DefineMaterial { .. } => "defineMaterial",
        RenderDiff::ReleaseMaterial { .. } => "releaseMaterial",
        RenderDiff::SetMaterialInstanceParameters { .. } => "setMaterialInstanceParameters",
        RenderDiff::DefineTexture { .. } => "defineTexture",
        RenderDiff::DefineShader { .. } => "defineShader",
        RenderDiff::ReleaseShader { .. } => "releaseShader",
        RenderDiff::ReleaseTexture { .. } => "releaseTexture",
        RenderDiff::SetSkyBackground { .. } => "setSkyBackground",
        RenderDiff::SetBackgroundColor { .. } => "setBackgroundColor",
        RenderDiff::SetFog { .. } => "setFog",
        RenderDiff::SetBloom { .. } => "setBloom",
        RenderDiff::SetAutoExposure { .. } => "setAutoExposure",
        RenderDiff::SetColorGrading { .. } => "setColorGrading",
        RenderDiff::SetAtmosphere { .. } => "setAtmosphere",
        RenderDiff::SetSunShafts { .. } => "setSunShafts",
        RenderDiff::SetMoon { .. } => "setMoon",
        RenderDiff::SetStars { .. } => "setStars",
        RenderDiff::SetWind { .. } => "setWind",
        RenderDiff::SetClouds { .. } => "setClouds",
        RenderDiff::SetWetness { .. } => "setWetness",
        RenderDiff::SetSnow { .. } => "setSnow",
        RenderDiff::SetBackdrop { .. } => "setBackdrop",
        RenderDiff::SetCloudRegion { .. } => "setCloudRegion",
        RenderDiff::RemoveCloudRegion { .. } => "removeCloudRegion",
        RenderDiff::SetVolumetricFog { .. } => "setVolumetricFog",
        RenderDiff::SetFogVolume { .. } => "setFogVolume",
        RenderDiff::RemoveFogVolume { .. } => "removeFogVolume",
        RenderDiff::SetFogRegion { .. } => "setFogRegion",
        RenderDiff::RemoveFogRegion { .. } => "removeFogRegion",
        RenderDiff::SetFogStirrer { .. } => "setFogStirrer",
        RenderDiff::RemoveFogStirrer { .. } => "removeFogStirrer",
        RenderDiff::SetDecal { .. } => "setDecal",
        RenderDiff::RemoveDecal { .. } => "removeDecal",
        RenderDiff::SetDecalAtlas { .. } => "setDecalAtlas",
        RenderDiff::SetPrecipitation { .. } => "setPrecipitation",
        RenderDiff::SetImageEffect { .. } => "setImageEffect",
        RenderDiff::SetIndirectLight { .. } => "setIndirectLight",
        RenderDiff::SetSkyLight { .. } => "setSkyLight",
        RenderDiff::SetRendererSettings { .. } => "setRendererSettings",
        RenderDiff::SetOverlaySet { .. } => "setOverlaySet",
        RenderDiff::SetToneMapping { .. } => "setToneMapping",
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
        RenderDiff::SetAnimatedMeshPlayback { .. } => "setAnimatedMeshPlayback",
        RenderDiff::SetAnimatedMeshPose { .. } => "setAnimatedMeshPose",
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

    /// A static mesh instance's new shape (a soft body's surface): while
    /// frames draw motion, its vertices move from the shape the last frame
    /// with motion drew, as a skinned mesh's do (`animated.rs`). That is
    /// the replaced payload's vertices if a motion frame drew them, else
    /// the shape they themselves moved from. A shape of another vertex
    /// count has no previous one.
    fn deformed_history(
        &mut self,
        handle: RenderHandle,
        mesh: &GpuMesh,
        replaced: Option<&GpuMesh>,
    ) -> Option<SkinnedHistory> {
        if !self.temporal.keeps_history() {
            return None;
        }
        let frames = self.temporal.motion_frames();
        let previous = replaced
            .filter(|replaced| replaced.cpu.positions.len() == mesh.cpu.positions.len())
            .and_then(|replaced| {
                let drawn = self
                    .deformed_settling
                    .get(&handle)
                    .is_none_or(|written| *written < frames);
                if drawn {
                    Some(replaced.vertices.clone())
                } else {
                    replaced.skinned.as_ref()?.previous.clone()
                }
            });
        self.deformed_settling.insert(handle, frames);
        Some(SkinnedHistory {
            previous,
            ..SkinnedHistory::default()
        })
    }

    /// At the start of a frame with motion: a deformed shape a frame has
    /// drawn since it was written is its own previous shape again.
    pub(crate) fn settle_deformed_history(&mut self) {
        let frames = self.temporal.motion_frames();
        let meshes = &mut self.tables.payload_meshes;
        self.deformed_settling.retain(|handle, written| {
            if *written == frames {
                return true;
            }
            if let Some(history) = meshes
                .get_mut(handle)
                .and_then(|mesh| mesh.skinned.as_mut())
            {
                history.previous = None;
            }
            false
        });
    }

    /// Frames no longer draw motion: no deformed shape is kept.
    pub(crate) fn forget_deformed_history(&mut self) {
        for handle in std::mem::take(&mut self.deformed_settling).into_keys() {
            if let Some(history) = self
                .tables
                .payload_meshes
                .get_mut(&handle)
                .and_then(|mesh| mesh.skinned.as_mut())
            {
                history.previous = None;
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

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::collections::HashMap;

    use render_model::{
        MaterialAlphaModeDescriptor, MaterialUvStrategy, RenderDiff, RenderFrameDiff,
        RenderMaterialDescriptor, TextureDescriptor, TexturePayloadSource,
    };

    use super::MaterialParams;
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

    fn textured(id: &str, texture: &str) -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            texture: Some(texture.to_owned()),
            ..material(id, 0.0)
        }
    }

    fn material(id: &str, metalness: f32) -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            texture_transform: None,
            stochastic_tiling: None,
            terrain_layers: None,
            shader: None,
            id: id.to_owned(),
            color: [1.0; 4],
            texture: None,
            roughness: 0.5,
            metalness,
            texture_tint: [1.0; 4],
            emission_color: [0.0; 3],
            emission_intensity: 0.0,
            uv_strategy: MaterialUvStrategy::Flat,
            alpha_mode: MaterialAlphaModeDescriptor::Opaque,
            double_sided: false,
            voxel_surface: None,
            normal_map: None,
            triplanar: None,
            emission_map: Default::default(),
            occlusion_map: Default::default(),
            unlit: false,
            flat_shading: false,
            keep_dry: false,
            sinks_under_snow: false,
            billboard: Default::default(),
            wind: None,
            water: None,
            translucent_shadow: false,
            screen_reflection: 0.0,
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

    /// A material defined again while an earlier definition waits (for a
    /// texture being prepared, or a product shader's variant made) is
    /// placed as soon as what it draws with is ready, whatever the one it
    /// replaced waited on; that taken in later changes nothing.
    #[test]
    fn a_material_defined_again_waits_on_its_own_dependencies_not_the_replaced_ones() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        for superseded in ["texture", "variant"] {
            let mut renderer = Renderer::new(&gpu, RendererOptions::default());
            let mut pngs = Pngs::default();
            let red = pngs.texture("texture/red", [255, 0, 0, 255]);
            let green = pngs.texture("texture/green", [0, 255, 0, 255]);
            let mut blue = pngs.texture("texture/blue", [0, 0, 255, 255]);
            blue.deferred = true;
            let diff = |ops| RenderFrameDiff {
                publication: None,
                ops,
            };
            assert!(renderer
                .apply(
                    &diff(vec![
                        RenderDiff::DefineTexture { texture: red },
                        RenderDiff::DefineTexture { texture: green },
                        RenderDiff::DefineShader {
                            shader: render_model::ShaderDescriptor {
                                id: "shader/flat".to_owned(),
                                path: "shaders/flat.wgsl".to_owned(),
                                source: FLAT.to_owned(),
                                keywords: Vec::new(),
                            },
                        },
                        RenderDiff::DefineMaterial {
                            material: textured("material/wall", "texture/red"),
                        },
                    ]),
                    &pngs,
                )
                .is_empty());
            let id = renderer.tables.names.id("material/wall");
            let drawn = |renderer: &Renderer| {
                let row = renderer.tables.materials.get(id).unwrap();
                (
                    row.descriptor.texture.clone().unwrap(),
                    row.mean.unwrap().albedo,
                )
            };

            // Defined again to what is not ready yet: it waits.
            let waiting = match superseded {
                "texture" => {
                    let blue = RenderDiff::DefineTexture {
                        texture: blue.clone(),
                    };
                    vec![
                        blue,
                        RenderDiff::DefineMaterial {
                            material: textured("material/wall", "texture/blue"),
                        },
                    ]
                }
                _ => vec![RenderDiff::DefineMaterial {
                    material: RenderMaterialDescriptor {
                        shader: Some(render_model::MaterialShaderDescriptor {
                            shader: "shader/flat".to_owned(),
                            parameters: Default::default(),
                            textures: [None, None],
                            displacement_bound: 0.0,
                            skinned: false,
                        }),
                        ..textured("material/wall", "texture/red")
                    },
                }],
            };
            assert!(renderer.apply(&diff(waiting), &pngs).is_empty());
            assert!(
                renderer.redefining.contains_key(&id),
                "{superseded}: it waits"
            );
            assert_eq!(drawn(&renderer).0, "texture/red", "{superseded}");

            // Defined again to what is ready, before that is in: placed
            // at once, the next frame green.
            let realized = renderer.materials_realized.get();
            assert!(renderer
                .apply(
                    &diff(vec![RenderDiff::DefineMaterial {
                        material: textured("material/wall", "texture/green"),
                    }]),
                    &pngs,
                )
                .is_empty());
            assert!(
                renderer.preparation_readout().pending > 0,
                "{superseded}: what it replaced waited on is still prepared"
            );
            assert!(
                !renderer.redefining.contains_key(&id),
                "{superseded}: placed"
            );
            let (texture, [r, g, b]) = drawn(&renderer);
            assert_eq!(texture, "texture/green", "{superseded}");
            assert!(g > r && g > b, "{superseded}: green");
            assert_eq!(
                renderer.materials_realized.get(),
                realized + 1,
                "{superseded}"
            );

            // What the replaced definition waited on, taken in: the row
            // stays green and is not placed again.
            assert!(renderer.settle_prepared().is_empty());
            assert_eq!(drawn(&renderer).0, "texture/green", "{superseded}");
            assert!(!renderer.redefining.contains_key(&id), "{superseded}");
            assert_eq!(
                renderer.materials_realized.get(),
                realized + 1,
                "{superseded}: nothing placed again"
            );
        }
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
        let diff = |ops| RenderFrameDiff {
            publication: None,
            ops,
        };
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
        let diff = |ops| RenderFrameDiff {
            publication: None,
            ops,
        };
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
            renderer.redefine_ready_materials();
        }
        assert_eq!(renderer.materials_realized.get(), realized);
        assert!(renderer.redefining.contains_key(&id), "it waits");
        let [r, _, b] = mean(&renderer);
        assert!(r > b, "the mean it draws with: {:?}", mean(&renderer));

        assert!(renderer.settle_prepared().is_empty());
        assert!(!renderer.redefining.contains_key(&id), "placed");
        assert!(renderer.materials_realized.get() > realized);
        let [r, _, b] = mean(&renderer);
        assert!(b > r, "blue once placed: {:?}", mean(&renderer));
    }

    /// Two materials of one node defined again while a texture its third
    /// samples is made both wait for it, the node keeping the parts that
    /// drew: each put back to wait leaves what the other waits on as it
    /// was, so take-ins until the texture is in realize neither again.
    #[test]
    fn materials_put_back_to_wait_leave_their_neighbours_waits() {
        use render_model::{
            MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
            MeshBufferLayout, MeshCollisionPolicy, MeshGroupDescriptor, MeshIndexWidth,
            MeshMaterialSlot, MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance,
            RenderHandle, RenderLayer, RenderMetadata, StaticMeshAsset,
            StaticMeshInstanceDescriptor, Transform,
        };
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut renderer = Renderer::new(&gpu, RendererOptions::default());
        let mut pngs = Pngs::default();
        let red = pngs.texture("texture/red", [255, 0, 0, 255]);
        let green = pngs.texture("texture/green", [0, 255, 0, 255]);
        let blue = pngs.texture("texture/blue", [0, 0, 255, 255]);
        let mut grey = pngs.texture("texture/blue", [128, 128, 128, 255]);
        grey.deferred = true;
        let diff = |ops| RenderFrameDiff {
            publication: None,
            ops,
        };
        // A card of three triangles, one a slot.
        let attribute = |name, components| MeshAttribute {
            name,
            components,
            kind: MeshAttributeKind::F32,
        };
        let payload = MeshPayloadDescriptor {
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
        };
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
                    RenderDiff::DefineStaticMesh {
                        asset: StaticMeshAsset {
                            asset: "mesh/card".to_owned(),
                            payload,
                            material_slots: ["material/a", "material/b", "material/c"]
                                .into_iter()
                                .enumerate()
                                .map(|(slot, material)| MeshMaterialSlot {
                                    slot: slot as u16,
                                    material: material.to_owned(),
                                })
                                .collect(),
                            collision: MeshCollisionPolicy::VisualOnly,
                            deferred: false,
                        },
                    },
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
                    },
                ]),
                &pngs,
            )
            .is_empty());
        assert!(!renderer.tables.nodes[&RenderHandle::new(1)]
            .parts
            .is_empty());

        // The third's texture replaced, deferred, and the first two
        // defined again to textures in: both wait for it.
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
        let [a, b] = ["material/a", "material/b"].map(|name| renderer.tables.names.id(name));
        assert!(renderer.redefining.contains_key(&a) && renderer.redefining.contains_key(&b));
        let realized = renderer.materials_realized.get();
        // Take-ins with the texture still being prepared.
        for _ in 0..3 {
            renderer.redefine_ready_materials();
        }
        assert!(renderer.preparation_readout().pending > 0);
        assert_eq!(
            renderer.materials_realized.get(),
            realized,
            "neither realized again while the texture is made"
        );
        assert!(renderer.redefining.contains_key(&a) && renderer.redefining.contains_key(&b));

        assert!(renderer.settle_prepared().is_empty());
        assert!(!renderer.redefining.contains_key(&a) && !renderer.redefining.contains_key(&b));
        let texture = |id| {
            (renderer.tables.materials.get(id))
                .and_then(|row| row.descriptor.texture.clone())
                .unwrap()
        };
        assert_eq!(texture(a), "texture/green");
        assert_eq!(texture(b), "texture/red");
    }

    #[test]
    fn metalness_above_one_shades_as_a_metal() {
        let material = |metalness| material("material/metal", metalness);
        assert_eq!(MaterialParams::of(&material(1.5), None).metalness, 1.0);
        assert_eq!(MaterialParams::of(&material(0.25), None).metalness, 0.25);
    }
}
