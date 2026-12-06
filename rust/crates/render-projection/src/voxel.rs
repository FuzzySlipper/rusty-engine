use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::Direction6;
use engine_spatial::{VoxelCollisionScene, VoxelMeshChunk};
use render_model::{
    wrap_by_period, Geometry, Material, MeshAttribute, MeshAttributeKind, MeshAttributeName,
    MeshBoundsDescriptor, MeshBufferLayout, MeshDistanceField, MeshGroupDescriptor, MeshIndexWidth,
    MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance, MeshTextureSpace, RenderDiff,
    RenderFrameDiff, RenderFramePublication, RenderHandle, RenderLayer, RenderMaterialDescriptor,
    RenderMetadata, RenderNode, Transform,
};
use svc_mesh::texture_mapping::voxel_tile_offset;

use crate::voxel_scatter::{scatter_changed, ScatterProjection, ScatterSnapshot};
use crate::{
    HandleAllocationError, RenderHandleNamespace, StableHandleRegistry, VoxelScatterField,
    VoxelScatterReadout,
};

/// One voxel scene to project. `instance_id` is the retained key and must be
/// unique within a projection.
#[derive(Debug)]
pub struct VoxelProjectionInstance<'a> {
    pub instance_id: String,
    pub asset_id: String,
    pub transform: Transform,
    pub scene: &'a VoxelCollisionScene,
}

/// Draw an instance's distant reconstructed chunks from their coarse meshes
/// ([`VoxelCollisionScene::coarse_mesh_chunk`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelLevelOfDetail {
    /// The viewer, in the instance's scene space.
    pub viewer: [f64; 3],
    /// A chunk farther than this from the viewer is drawn coarse. It switches
    /// to coarse at [`COARSE_HYSTERESIS`] times the distance and back within
    /// the distance, so a viewer at the boundary does not flip it.
    pub coarse_distance: f64,
}

/// How much farther than its coarse distance a chunk must be to turn coarse.
pub const COARSE_HYSTERESIS: f64 = 1.1;

/// Internal renderer realization for a canonical voxel scene. Base mappings
/// apply to every group, including directionless reconstructed groups; sparse
/// directional entries refine only greedy cube face groups.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoxelMaterialSlotMapping {
    pub base: BTreeMap<u16, u16>,
    pub directional: BTreeMap<(u16, u16, Direction6), u16>,
}

impl VoxelMaterialSlotMapping {
    /// The renderer slot this mapping names for a group, if any.
    fn mapped_slot(&self, slot: u16, state: u16, direction: Option<Direction6>) -> Option<u16> {
        direction
            .and_then(|direction| {
                self.directional
                    .get(&(slot, state >> 2, direction))
                    .or_else(|| self.directional.get(&(slot, 0, direction)))
                    .copied()
            })
            .or_else(|| self.base.get(&slot).copied())
    }

    /// The renderer slot a group draws with: its mapped slot, or its own
    /// slot for an instance projected without a mapping.
    fn renderer_slot(&self, slot: u16, state: u16, direction: Option<Direction6>) -> u16 {
        self.mapped_slot(slot, state, direction).unwrap_or(slot)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ChunkSnapshot {
    content_hash: u64,
    field_hash: u64,
    /// Hash of the chunk's voxels: a neighbour's change remeshes a chunk
    /// without changing them.
    source_hash: u64,
    translation: [f32; 3],
}

/// What the renderer holds for one instance.
#[derive(Debug, Clone)]
struct InstanceSnapshot {
    asset_id: String,
    /// The layer its root was created in; a change recreates it.
    layer: RenderLayer,
    transform: Transform,
    mesh_state: u64,
    source_revision: u64,
    material_slots: VoxelMaterialSlotMapping,
    /// Whether the caller mapped the instance's slots: an empty mapping
    /// leaves every slot unbound, where no mapping draws each as its own.
    mapped: bool,
    chunks: BTreeMap<[i64; 3], ChunkSnapshot>,
    /// The scene's coarse meshes of the chunks drawn coarse.
    coarse: BTreeMap<[i64; 3], Arc<VoxelMeshChunk>>,
    /// The level the chunks drawn coarse were chosen at: a projection at
    /// the same level chooses again only for chunks whose meshes changed.
    coarse_level: Option<VoxelLevelOfDetail>,
    /// The level and mesh state a level-of-detail check since the last
    /// projection found nothing to change at, and the chunks the last check
    /// read.
    unchanged_at: Option<(Option<VoxelLevelOfDetail>, u64)>,
    checked_chunks: u64,
    /// What the last projection did.
    last_projection: VoxelInstanceProjectionReadout,
    /// The scatter patches placed on the chunks.
    scatter: ScatterSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum VoxelRenderKey {
    Root(String),
    Chunk {
        instance: String,
        chunk: [i64; 3],
    },
    /// A chunk's patch of one scatter (`voxel_scatter`).
    Scatter {
        instance: String,
        chunk: [i64; 3],
        scatter: usize,
    },
}

/// Which of an instance's chunks a projection visits.
enum ChunkVisit {
    /// The scene has the mesh state last projected.
    None,
    /// The chunks changed since the mesh state last projected, however many
    /// changes ago (`VoxelCollisionScene::dirty_chunks_since`).
    Dirty(Vec<[i64; 3]>),
    /// Compare every chunk: a new or rebound instance, a rebuilt or
    /// diverged scene, one too many changes behind, or a changed slot
    /// mapping.
    All,
}

struct InstancePlan<'a> {
    instance: &'a VoxelProjectionInstance<'a>,
    slots: &'a VoxelMaterialSlotMapping,
    mapped: bool,
    /// The slot mapping changed, so every payload is rewritten.
    replace_all: bool,
    visit: ChunkVisit,
    coarse: CoarsePlan,
}

/// Changes to which chunks are drawn coarse.
#[derive(Default)]
struct CoarsePlan {
    /// Chunks newly drawn coarse, or drawn from a new coarse mesh.
    drawn: BTreeMap<[i64; 3], Arc<VoxelMeshChunk>>,
    /// Chunks no longer drawn coarse.
    dropped: Vec<[i64; 3]>,
    level: Option<VoxelLevelOfDetail>,
    /// Chunks whose level of detail it chose, and whether that was every
    /// chunk.
    planned: u64,
    every_chunk: bool,
}

/// Retained voxel projection. Each call visits only the chunks whose meshes
/// changed since the last call, as named by the scene's mesh update, and
/// checks them before touching retained state.
#[derive(Debug, Clone)]
pub struct VoxelRenderProjector {
    registry: StableHandleRegistry<VoxelRenderKey>,
    last_instances: BTreeMap<String, InstanceSnapshot>,
    last_materials: BTreeMap<u16, RenderMaterialDescriptor>,
    levels: BTreeMap<String, VoxelLevelOfDetail>,
    scatter_fields: BTreeMap<String, VoxelScatterField>,
    /// Instances drawn in a layer other than the scene's.
    layers: BTreeMap<String, RenderLayer>,
    publication_stream: Option<String>,
    publication_revision: u64,
}

impl Default for VoxelRenderProjector {
    fn default() -> Self {
        Self::new()
    }
}

impl VoxelRenderProjector {
    pub fn new() -> Self {
        Self {
            registry: StableHandleRegistry::new(RenderHandleNamespace::VOXEL),
            last_instances: BTreeMap::new(),
            last_materials: BTreeMap::new(),
            levels: BTreeMap::new(),
            scatter_fields: BTreeMap::new(),
            layers: BTreeMap::new(),
            publication_stream: None,
            publication_revision: 0,
        }
    }

    pub fn with_publication_stream(stream: impl Into<String>) -> Self {
        Self {
            publication_stream: Some(stream.into()),
            ..Self::new()
        }
    }

    /// Draw `instance_id`'s distant chunks coarse from the next projection
    /// on, or every chunk at full resolution with `None`.
    pub fn set_level_of_detail(&mut self, instance_id: &str, level: Option<VoxelLevelOfDetail>) {
        match level {
            Some(level) => {
                self.levels.insert(instance_id.to_owned(), level);
            }
            None => {
                self.levels.remove(instance_id);
            }
        }
    }

    /// Draw `instance_id` in `layer` from the next projection on: a change
    /// recreates its nodes there (the layer is its root's, which its chunks
    /// inherit).
    pub fn set_layer(&mut self, instance_id: &str, layer: RenderLayer) {
        if layer == RenderLayer::Scene {
            self.layers.remove(instance_id);
        } else {
            self.layers.insert(instance_id.to_owned(), layer);
        }
    }

    fn layer_of(&self, instance_id: &str) -> RenderLayer {
        self.layers
            .get(instance_id)
            .copied()
            .unwrap_or(RenderLayer::Scene)
    }

    /// The retained snapshot `instance` continues: the same asset in the
    /// same layer.
    fn continued(&self, instance: &VoxelProjectionInstance<'_>) -> Option<&InstanceSnapshot> {
        self.last_instances
            .get(&instance.instance_id)
            .filter(|previous| {
                previous.asset_id == instance.asset_id
                    && previous.layer == self.layer_of(&instance.instance_id)
            })
    }

    /// Grow `field`'s scatters on `instance_id`'s chunks around its viewer
    /// from the next projection on, or nothing with `None`.
    pub fn set_scatter(&mut self, instance_id: &str, field: Option<VoxelScatterField>) {
        match field {
            Some(field) => {
                self.scatter_fields.insert(instance_id.to_owned(), field);
            }
            None => {
                self.scatter_fields.remove(instance_id);
            }
        }
    }

    /// Whether projecting `instances` now would place or remove a scatter
    /// patch.
    pub fn scatter_changed(&self, instances: &[VoxelProjectionInstance<'_>]) -> bool {
        instances.iter().any(|instance| {
            self.continued(instance).is_some_and(|previous| {
                scatter_changed(
                    &previous.scatter,
                    instance.scene,
                    self.scatter_fields.get(&instance.instance_id),
                    &previous.coarse,
                )
            })
        })
    }

    /// The patches and copies an instance's scatters hold.
    pub fn scatter_readout(&self, instance_id: &str) -> VoxelScatterReadout {
        self.last_instances
            .get(instance_id)
            .map_or_else(Default::default, |instance| instance.scatter.readout())
    }

    /// Whether projecting `instances` now would draw a projected chunk at
    /// another level.
    ///
    /// A product calls this every update. At the level and meshes the last
    /// projection chose at, or a check since found nothing to change at,
    /// no chunk is read; otherwise the chunks are read until one would
    /// change.
    pub fn level_of_detail_changed(&mut self, instances: &[VoxelProjectionInstance<'_>]) -> bool {
        for instance in instances {
            let scene = instance.scene;
            let level = self
                .levels
                .get(&instance.instance_id)
                .filter(|_| scene.keeps_coarse_meshes())
                .copied();
            let layer = self.layer_of(&instance.instance_id);
            let Some(previous) =
                self.last_instances
                    .get_mut(&instance.instance_id)
                    .filter(|previous| {
                        previous.asset_id == instance.asset_id && previous.layer == layer
                    })
            else {
                continue;
            };
            let at = (level, scene.mesh_state());
            if (previous.coarse_level, previous.mesh_state) == at
                || previous.unchanged_at == Some(at)
            {
                previous.checked_chunks = 0;
                continue;
            }
            let (differs, read) = coarse_differs(&previous.coarse, scene, level.as_ref());
            previous.checked_chunks = read;
            if differs {
                return true;
            }
            previous.unchanged_at = Some(at);
        }
        false
    }

    /// The chunks the last level-of-detail check read for an instance.
    #[cfg(test)]
    fn checked_chunks(&self, instance_id: &str) -> u64 {
        self.last_instances
            .get(instance_id)
            .map_or(0, |instance| instance.checked_chunks)
    }

    pub fn project(
        &mut self,
        instances: &[VoxelProjectionInstance<'_>],
        materials: &BTreeMap<u16, RenderMaterialDescriptor>,
    ) -> Result<VoxelProjectionResult, VoxelProjectionError> {
        self.project_mapped(instances, materials, &BTreeMap::new())
    }

    /// Projects voxel instances whose source material slots are translated to
    /// retained renderer slots before mesh payloads are published. The map is
    /// internal renderer realization: callers still own source scene slots,
    /// while `materials` is keyed by the effective renderer slot. A mapped
    /// instance must map every slot its drawn chunks use; an instance without
    /// a mapping draws each slot as its own renderer slot.
    pub fn project_mapped(
        &mut self,
        instances: &[VoxelProjectionInstance<'_>],
        materials: &BTreeMap<u16, RenderMaterialDescriptor>,
        material_slots: &BTreeMap<String, BTreeMap<u16, u16>>,
    ) -> Result<VoxelProjectionResult, VoxelProjectionError> {
        let mapped = material_slots
            .iter()
            .map(|(instance, base)| {
                (
                    instance.clone(),
                    VoxelMaterialSlotMapping {
                        base: base.clone(),
                        directional: BTreeMap::new(),
                    },
                )
            })
            .collect();
        self.project_mapped_directional(instances, materials, &mapped)
    }

    /// Directional material realization for canonical greedy cube groups.
    /// The public base-slot method remains compatible by retaining a separate
    /// base map and supplying no directional overrides.
    pub fn project_mapped_directional(
        &mut self,
        instances: &[VoxelProjectionInstance<'_>],
        materials: &BTreeMap<u16, RenderMaterialDescriptor>,
        material_slots: &BTreeMap<String, VoxelMaterialSlotMapping>,
    ) -> Result<VoxelProjectionResult, VoxelProjectionError> {
        let empty_mapping = VoxelMaterialSlotMapping::default();
        // Only a material that went can leave a chunk that did not change
        // without one; a changed or added material is defined below.
        let material_removed = self
            .last_materials
            .keys()
            .any(|slot| !materials.contains_key(slot));
        // Chunks' tile coordinates start where their materials' tile repeats
        // allow (`chunk_tile_coordinates`): a material whose repeats changed
        // redraws every chunk.
        let periods: BTreeMap<u16, f64> = materials
            .iter()
            .filter_map(|(slot, material)| Some((*slot, material.voxel_tile_period()?)))
            .collect();
        let periods_changed = self
            .last_materials
            .iter()
            .any(|(slot, held)| held.voxel_tile_period() != periods.get(slot).copied());

        // Plan and check every instance before any retained state changes.
        let mut plans = Vec::with_capacity(instances.len());
        for instance in instances_by_id(instances) {
            let mapping = material_slots.get(&instance.instance_id);
            let mapped = mapping.is_some();
            let slots = mapping.unwrap_or(&empty_mapping);
            let scene = instance.scene;
            let previous = self.continued(instance);
            let replace_all = previous.is_some_and(|previous| {
                previous.mapped != mapped || previous.material_slots != *slots || periods_changed
            });
            let visit = match previous
                .filter(|_| !replace_all)
                .and_then(|previous| scene.dirty_chunks_since(previous.mesh_state))
            {
                Some(dirty) if dirty.is_empty() => ChunkVisit::None,
                Some(dirty) => ChunkVisit::Dirty(dirty),
                None => ChunkVisit::All,
            };
            let check = ChunkCheck {
                instance,
                slots,
                mapped,
                materials,
            };
            // A removed material can invalidate chunks that did not change.
            match (&visit, material_removed) {
                (ChunkVisit::All, _) | (_, true) => check.chunks(scene.mesh_chunks())?,
                (ChunkVisit::Dirty(coords), false) => {
                    check.chunks(coords.iter().filter_map(|coord| scene.mesh_chunk(*coord)))?
                }
                (ChunkVisit::None, false) => {}
            }
            let coarse = plan_coarse(
                previous,
                scene,
                self.levels.get(&instance.instance_id),
                &visit,
            );
            check.chunks(coarse.drawn.values().map(Arc::as_ref))?;
            // Retained coarse meshes are rewritten with a new mapping too.
            if material_removed || replace_all {
                if let Some(previous) = previous {
                    check.chunks(previous.coarse.values().map(Arc::as_ref))?;
                }
            }
            plans.push(InstancePlan {
                instance,
                slots,
                mapped,
                replace_all,
                visit,
                coarse,
            });
        }

        let mut operations = Vec::new();
        if material_removed {
            self.last_materials
                .retain(|slot, _| materials.contains_key(slot));
        }
        for (slot, material) in materials {
            if self.last_materials.get(slot) != Some(material) {
                operations.push(RenderDiff::DefineMaterial {
                    material: material.clone(),
                });
                self.last_materials.insert(*slot, material.clone());
            }
        }

        // Retire instances that left or were rebound to another asset.
        let current: BTreeMap<&str, &str> = plans
            .iter()
            .map(|plan| {
                (
                    plan.instance.instance_id.as_str(),
                    plan.instance.asset_id.as_str(),
                )
            })
            .collect();
        let retired: Vec<String> = self
            .last_instances
            .iter()
            .filter(|(id, previous)| {
                current.get(id.as_str()) != Some(&previous.asset_id.as_str())
                    || previous.layer != self.layer_of(id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for instance_id in retired {
            if !current.contains_key(instance_id.as_str()) {
                self.levels.remove(&instance_id);
                self.scatter_fields.remove(&instance_id);
                self.layers.remove(&instance_id);
            }
            let previous = self
                .last_instances
                .remove(&instance_id)
                .expect("retired voxel instance is retained");
            for chunk in previous.chunks.keys() {
                self.registry.remove(&VoxelRenderKey::Chunk {
                    instance: instance_id.clone(),
                    chunk: *chunk,
                });
            }
            for (chunk, scatter) in previous.scatter.patches.keys() {
                self.registry.remove(&VoxelRenderKey::Scatter {
                    instance: instance_id.clone(),
                    chunk: *chunk,
                    scatter: *scatter,
                });
            }
            let handle = self
                .registry
                .remove(&VoxelRenderKey::Root(instance_id))
                .expect("retained voxel root has a render handle");
            operations.push(RenderDiff::Destroy { handle });
        }

        for plan in &mut plans {
            let instance = plan.instance;
            let scene = instance.scene;
            let root_key = VoxelRenderKey::Root(instance.instance_id.clone());
            let layer = self.layer_of(&instance.instance_id);
            let (snapshot, root) = match self.last_instances.entry(instance.instance_id.clone()) {
                Entry::Occupied(entry) => {
                    let snapshot = entry.into_mut();
                    let handle = self
                        .registry
                        .handle_of(&root_key)
                        .expect("retained voxel root has a render handle");
                    if snapshot.transform != instance.transform {
                        snapshot.transform = instance.transform;
                        operations.push(RenderDiff::Update {
                            handle,
                            transform: Some(instance.transform),
                            material: None,
                            visible: None,
                            metadata: None,
                        });
                    }
                    if plan.replace_all {
                        snapshot.material_slots = plan.slots.clone();
                        snapshot.mapped = plan.mapped;
                    }
                    (snapshot, handle)
                }
                Entry::Vacant(entry) => {
                    let handle = self
                        .registry
                        .allocate(root_key)
                        .map_err(VoxelProjectionError::Handle)?;
                    operations.push(RenderDiff::Create {
                        handle,
                        parent: None,
                        node: root_node(instance, layer),
                    });
                    let snapshot = entry.insert(InstanceSnapshot {
                        asset_id: instance.asset_id.clone(),
                        layer,
                        transform: instance.transform,
                        mesh_state: scene.mesh_state(),
                        source_revision: scene.source_revision().raw(),
                        material_slots: plan.slots.clone(),
                        mapped: plan.mapped,
                        chunks: BTreeMap::new(),
                        coarse: BTreeMap::new(),
                        coarse_level: None,
                        unchanged_at: None,
                        checked_chunks: 0,
                        last_projection: VoxelInstanceProjectionReadout::default(),
                        scatter: ScatterSnapshot::default(),
                    });
                    (snapshot, handle)
                }
            };
            let CoarsePlan {
                drawn,
                dropped,
                level,
                planned,
                every_chunk,
            } = std::mem::take(&mut plan.coarse);
            snapshot.coarse_level = level;
            snapshot.unchanged_at = None;
            let mut level_changes: BTreeSet<_> = drawn.keys().chain(&dropped).copied().collect();
            for coord in &dropped {
                snapshot.coarse.remove(coord);
            }
            snapshot.coarse.extend(drawn);
            let coarse = &snapshot.coarse;
            // A chunk drawn coarse shows its coarse mesh.
            let drawn = |coord: [i64; 3]| {
                coarse
                    .get(&coord)
                    .map(Arc::as_ref)
                    .or_else(|| scene.mesh_chunk(coord))
            };
            let mut chunks = ChunkProjection {
                registry: &mut self.registry,
                operations: &mut operations,
                instance_id: &instance.instance_id,
                root,
                retained: &mut snapshot.chunks,
                slots: plan.slots,
                periods: &periods,
                replace_all: plan.replace_all,
                visited: 0,
                published: 0,
            };
            match &plan.visit {
                ChunkVisit::None => {}
                ChunkVisit::Dirty(coords) => {
                    for coord in coords {
                        level_changes.remove(coord);
                        chunks.project(*coord, drawn(*coord))?;
                    }
                }
                ChunkVisit::All => {
                    level_changes.clear();
                    let gone: Vec<_> = chunks
                        .retained
                        .keys()
                        .filter(|coord| scene.mesh_chunk(**coord).is_none())
                        .copied()
                        .collect();
                    for coord in gone {
                        chunks.project(coord, None)?;
                    }
                    for chunk in scene.mesh_chunks() {
                        chunks.project(chunk.chunk, drawn(chunk.chunk))?;
                    }
                }
            }
            for coord in level_changes {
                chunks.project(coord, drawn(coord))?;
            }
            snapshot.last_projection = VoxelInstanceProjectionReadout {
                compared_every_chunk: every_chunk || matches!(plan.visit, ChunkVisit::All),
                visited_chunks: chunks.visited,
                published_meshes: chunks.published,
                coarse_planned: planned,
                scatter_microseconds: 0,
            };
            let started = std::time::Instant::now();
            ScatterProjection {
                registry: &mut self.registry,
                instance_id: &instance.instance_id,
                snapshot: &mut snapshot.scatter,
                operations: &mut operations,
            }
            .project(
                scene,
                self.scatter_fields.get(&instance.instance_id),
                &snapshot.coarse,
            )?;
            snapshot.last_projection.scatter_microseconds =
                started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
            snapshot.mesh_state = scene.mesh_state();
            snapshot.source_revision = scene.source_revision().raw();
        }

        let stream = self
            .publication_stream
            .get_or_insert_with(|| {
                voxel_publication_stream(plans.iter().map(|plan| &plan.instance.instance_id))
            })
            .clone();
        let base_revision = self.publication_revision;
        self.publication_revision += 1;
        let frame = RenderFrameDiff {
            publication: Some(RenderFramePublication {
                stream,
                base_revision,
                revision: self.publication_revision,
                operation_count: u32::try_from(operations.len())
                    .expect("a voxel frame holds fewer than 2^32 operations"),
            }),
            ops: operations,
        };
        Ok(VoxelProjectionResult {
            readout: VoxelProjectionReadout {
                instance_count: self.last_instances.len(),
                chunk_count: self
                    .last_instances
                    .values()
                    .map(|value| value.chunks.len())
                    .sum(),
                source_revisions: self
                    .last_instances
                    .iter()
                    .map(|(id, value)| (id.clone(), value.source_revision))
                    .collect(),
            },
            frame,
        })
    }

    /// How many of an instance's projected chunks are drawn coarse.
    pub fn coarse_chunk_count(&self, instance_id: &str) -> usize {
        self.last_instances
            .get(instance_id)
            .map_or(0, |instance| instance.coarse.len())
    }

    /// What the last projection did for an instance.
    pub fn instance_projection(&self, instance_id: &str) -> VoxelInstanceProjectionReadout {
        self.last_instances
            .get(instance_id)
            .map_or_else(Default::default, |instance| instance.last_projection)
    }

    pub fn root_handle(&self, instance_id: &str) -> Option<RenderHandle> {
        self.registry
            .handle_of(&VoxelRenderKey::Root(instance_id.to_string()))
    }

    pub fn chunk_handle(&self, instance_id: &str, chunk: [i64; 3]) -> Option<RenderHandle> {
        self.registry.handle_of(&VoxelRenderKey::Chunk {
            instance: instance_id.to_string(),
            chunk,
        })
    }

    /// The active consumer's continuation point. Attachment projections use a
    /// detached projector with a fresh frame revision, so callers recovering a
    /// renderer must obtain this from the committed projector instead.
    pub fn publication_frontier(&self) -> Option<(&str, u64)> {
        self.publication_stream
            .as_deref()
            .map(|stream| (stream, self.publication_revision))
    }
}

/// What a projection did for one instance: a refresh after a local edit
/// compares the edited chunks alone, unless the scene was rebuilt or the
/// projector is too many changes behind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoxelInstanceProjectionReadout {
    /// Whether it compared every chunk, or chose every chunk's level of
    /// detail, rather than only those changed since the mesh state it
    /// projected before.
    pub compared_every_chunk: bool,
    /// Chunks it compared with what the renderer holds.
    pub visited_chunks: u64,
    /// Chunk meshes it sent to the renderer, fine or coarse.
    pub published_meshes: u64,
    /// Chunks whose level of detail it chose: every chunk when the viewer
    /// or the level of detail changed, otherwise those whose meshes or
    /// coarse meshes changed.
    pub coarse_planned: u64,
    /// Time spent placing its scatters.
    pub scatter_microseconds: u64,
}

/// Renderer work for one instance's chunks.
struct ChunkProjection<'a> {
    registry: &'a mut StableHandleRegistry<VoxelRenderKey>,
    operations: &'a mut Vec<RenderDiff>,
    instance_id: &'a str,
    root: RenderHandle,
    retained: &'a mut BTreeMap<[i64; 3], ChunkSnapshot>,
    slots: &'a VoxelMaterialSlotMapping,
    /// Each renderer slot's tile repeat (`voxel_tile_period`).
    periods: &'a BTreeMap<u16, f64>,
    replace_all: bool,
    /// Chunks projected so far, and the meshes sent for them.
    visited: u64,
    published: u64,
}

impl ChunkProjection<'_> {
    /// Bring one chunk to the scene's mesh: create, replace, move or destroy.
    fn project(
        &mut self,
        coord: [i64; 3],
        chunk: Option<&VoxelMeshChunk>,
    ) -> Result<(), VoxelProjectionError> {
        self.visited += 1;
        let key = VoxelRenderKey::Chunk {
            instance: self.instance_id.to_string(),
            chunk: coord,
        };
        let Some(chunk) = chunk else {
            if self.retained.remove(&coord).is_some() {
                let handle = self
                    .registry
                    .remove(&key)
                    .expect("retained voxel chunk has a render handle");
                self.operations.push(RenderDiff::Destroy { handle });
            }
            return Ok(());
        };
        let previous = self.retained.insert(
            coord,
            ChunkSnapshot {
                content_hash: chunk.content_hash,
                field_hash: chunk.field_hash,
                source_hash: chunk.source_chunk_hash,
                translation: chunk.translation,
            },
        );
        let handle = match previous {
            Some(_) => self
                .registry
                .handle_of(&key)
                .expect("retained voxel chunk has a render handle"),
            None => {
                let handle = self
                    .registry
                    .allocate(key)
                    .map_err(VoxelProjectionError::Handle)?;
                self.operations.push(RenderDiff::Create {
                    handle,
                    parent: Some(self.root),
                    node: chunk_node(self.instance_id, chunk),
                });
                handle
            }
        };
        if previous
            .is_none_or(|previous| previous.content_hash != chunk.content_hash || self.replace_all)
        {
            self.published += 1;
            self.operations.push(RenderDiff::ReplaceMeshPayload {
                handle,
                payload: voxel_mesh_payload_with_material_slots(chunk, self.slots, self.periods),
            });
        } else if previous.is_some_and(|previous| previous.field_hash != chunk.field_hash) {
            // A neighbour's edit reached the field, not the mesh; or the
            // scene started or stopped building fields.
            self.operations.push(RenderDiff::ReplaceMeshDistanceField {
                handle,
                field: chunk_distance_field(chunk),
            });
        }
        // A rebuilt chunk can also move (a world-origin rebase does both).
        if previous.is_some_and(|previous| previous.translation != chunk.translation) {
            self.operations.push(RenderDiff::Update {
                handle,
                transform: Some(Transform {
                    translation: chunk.translation,
                    ..Transform::IDENTITY
                }),
                material: None,
                visible: None,
                metadata: None,
            });
        }
        Ok(())
    }
}

fn voxel_publication_stream<'a>(instances: impl Iterator<Item = &'a String>) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut empty = true;
    for instance in instances {
        empty = false;
        for byte in instance.as_bytes().iter().copied().chain([0xff]) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    if empty {
        "voxel:default".to_string()
    } else {
        format!("voxel:{hash:016x}")
    }
}

/// Checks that every group of an instance's chunks resolves to a defined
/// material: through the instance's mapping when it has one.
struct ChunkCheck<'a> {
    instance: &'a VoxelProjectionInstance<'a>,
    slots: &'a VoxelMaterialSlotMapping,
    /// The caller mapped the instance's slots, so a slot the mapping does
    /// not name has no material rather than drawing as its own number.
    mapped: bool,
    materials: &'a BTreeMap<u16, RenderMaterialDescriptor>,
}

impl ChunkCheck<'_> {
    /// `slot` in the error is the renderer slot, or the source slot a
    /// mapping does not name.
    fn chunks<'c>(
        &self,
        chunks: impl Iterator<Item = &'c VoxelMeshChunk>,
    ) -> Result<(), VoxelProjectionError> {
        for chunk in chunks {
            for group in chunk.groups.iter() {
                let slot = if self.mapped {
                    self.slots
                        .mapped_slot(group.material_slot, group.state, group.direction)
                } else {
                    Some(group.material_slot)
                };
                if !slot.is_some_and(|slot| self.materials.contains_key(&slot)) {
                    return Err(VoxelProjectionError::MissingMaterial {
                        instance: self.instance.instance_id.clone(),
                        slot: slot.unwrap_or(group.material_slot),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Whether `level` draws a different set of chunks coarse from `current`,
/// read chunk by chunk until one differs, and the chunks it read. Both are
/// in chunk order, so they are walked together.
fn coarse_differs(
    current: &BTreeMap<[i64; 3], Arc<VoxelMeshChunk>>,
    scene: &VoxelCollisionScene,
    level: Option<&VoxelLevelOfDetail>,
) -> (bool, u64) {
    let Some(level) = level else {
        return (!current.is_empty(), 0);
    };
    let mut coarse = current.keys().peekable();
    let mut read = 0;
    for chunk in scene.mesh_chunks() {
        read += 1;
        // A chunk drawn coarse whose mesh went.
        if coarse.next_if(|coord| **coord < chunk.chunk).is_some() {
            return (true, read);
        }
        let coarse_now = coarse.next_if_eq(&&chunk.chunk).is_some();
        if coarse_mesh_drawn(scene, chunk, level, coarse_now).is_some() != coarse_now {
            return (true, read);
        }
    }
    (coarse.next().is_some(), read)
}

/// The coarse mesh `level` draws a chunk with, given whether it is drawn
/// coarse now: the scene's, while it is far enough and its coarse mesh is
/// built ([`VoxelCollisionScene::coarse_mesh`]).
fn coarse_mesh_drawn<'s>(
    scene: &'s VoxelCollisionScene,
    chunk: &VoxelMeshChunk,
    level: &VoxelLevelOfDetail,
    coarse_now: bool,
) -> Option<&'s Arc<VoxelMeshChunk>> {
    let extent = f64::from(scene.chunk_size()) * scene.voxel_size();
    // The distance from the viewer to the chunk's cube.
    let distance = (0..3)
        .map(|axis| {
            let low = f64::from(chunk.translation[axis]);
            let outside = (low - level.viewer[axis])
                .max(level.viewer[axis] - (low + extent))
                .max(0.0);
            outside * outside
        })
        .sum::<f64>()
        .sqrt();
    let hysteresis = if coarse_now { 1.0 } else { COARSE_HYSTERESIS };
    (distance > level.coarse_distance * hysteresis)
        .then(|| scene.coarse_mesh(chunk.chunk))
        .flatten()
}

/// Which chunks to draw from the scene's coarse meshes. The scene builds
/// them off the caller's thread and installs them with the meshes they
/// match, or after a synchronous change; a chunk whose coarse mesh is not
/// built yet is drawn from its mesh.
///
/// At the level the last projection chose at, only chunks whose meshes or
/// coarse meshes changed can change: the plan looks at those alone.
fn plan_coarse(
    previous: Option<&InstanceSnapshot>,
    scene: &VoxelCollisionScene,
    level: Option<&VoxelLevelOfDetail>,
    visit: &ChunkVisit,
) -> CoarsePlan {
    let level = level.filter(|_| scene.keeps_coarse_meshes()).copied();
    let empty = BTreeMap::new();
    let current = previous.map_or(&empty, |previous| &previous.coarse);
    let mut plan = CoarsePlan {
        level,
        ..CoarsePlan::default()
    };
    let mut choose = |coord: [i64; 3]| {
        let mesh = level.as_ref().and_then(|level| {
            let chunk = scene.mesh_chunk(coord)?;
            coarse_mesh_drawn(scene, chunk, level, current.contains_key(&coord))
        });
        match mesh {
            Some(mesh) => {
                if current
                    .get(&coord)
                    .is_none_or(|held| !Arc::ptr_eq(held, mesh))
                {
                    plan.drawn.insert(coord, Arc::clone(mesh));
                }
            }
            None => {
                if current.contains_key(&coord) {
                    plan.dropped.push(coord);
                }
            }
        }
    };
    match previous
        .filter(|previous| !matches!(visit, ChunkVisit::All) && previous.coarse_level == level)
    {
        Some(_) => {
            if let ChunkVisit::Dirty(dirty) = visit {
                for coord in dirty {
                    choose(*coord);
                }
                if level.is_some() {
                    plan.planned = dirty.len() as u64;
                }
            }
        }
        None => {
            for chunk in scene.mesh_chunks() {
                choose(chunk.chunk);
            }
            // Chunks drawn coarse whose meshes went.
            let gone: Vec<_> = current
                .keys()
                .filter(|coord| scene.mesh_chunk(**coord).is_none())
                .copied()
                .collect();
            plan.dropped.extend(gone);
            if level.is_some() {
                plan.planned = scene.mesh_chunks().len() as u64;
                plan.every_chunk = true;
            }
        }
    }
    plan
}

fn instances_by_id<'a>(
    instances: &'a [VoxelProjectionInstance<'a>],
) -> Vec<&'a VoxelProjectionInstance<'a>> {
    let mut values: Vec<_> = instances.iter().collect();
    values.sort_by(|left, right| left.instance_id.cmp(&right.instance_id));
    values
}

fn root_node(instance: &VoxelProjectionInstance<'_>, layer: RenderLayer) -> RenderNode {
    RenderNode {
        geometry: Geometry::Group,
        material: Material::DEFAULT,
        transform: instance.transform,
        visible: true,
        layer,
        shadow_casting: Default::default(),
        metadata: RenderMetadata {
            source_entity: None,
            source_scene_node: None,
            tags: vec![
                format!("voxel-asset:{}", instance.asset_id),
                "voxel-instance".to_string(),
                format!("voxel-instance:{}", instance.instance_id),
            ],
            label: Some(instance.instance_id.clone()),
        },
    }
}

fn chunk_node(instance_id: &str, chunk: &VoxelMeshChunk) -> RenderNode {
    RenderNode {
        geometry: Geometry::Cube,
        material: Material::DEFAULT,
        transform: Transform {
            translation: chunk.translation,
            ..Transform::IDENTITY
        },
        visible: true,
        layer: RenderLayer::Scene,
        shadow_casting: Default::default(),
        metadata: RenderMetadata {
            source_entity: None,
            source_scene_node: None,
            tags: vec![
                "voxel-chunk".to_string(),
                format!("voxel-instance:{instance_id}"),
            ],
            label: Some(format!(
                "{instance_id} [{}, {}, {}]",
                chunk.chunk[0], chunk.chunk[1], chunk.chunk[2]
            )),
        },
    }
}

pub fn voxel_mesh_payload(chunk: &VoxelMeshChunk) -> MeshPayloadDescriptor {
    voxel_mesh_payload_with_material_slots(
        chunk,
        &VoxelMaterialSlotMapping::default(),
        &BTreeMap::new(),
    )
}

fn voxel_mesh_payload_with_material_slots(
    chunk: &VoxelMeshChunk,
    material_slots: &VoxelMaterialSlotMapping,
    periods: &BTreeMap<u16, f64>,
) -> MeshPayloadDescriptor {
    let mut attributes = vec![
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
    ];
    // Cube faces carry face tile coordinates and reconstructed surfaces
    // box-projected ones, so every chunk carries uvs.
    attributes.push(MeshAttribute {
        name: MeshAttributeName::Uv,
        components: 2,
        kind: MeshAttributeKind::F32,
    });
    // Terrain layer weights and vertex occlusion travel as the chunk's
    // vertex colours: the weights' first three layers (the fourth is the
    // remainder) with the occlusion as alpha, or either alone.
    let layered = !chunk.layer_weights.is_empty();
    let occluded = !chunk.occlusion.is_empty();
    let colors = match (layered, occluded) {
        (true, true) => Some(
            chunk
                .layer_weights
                .as_chunks::<4>()
                .0
                .iter()
                .zip(chunk.occlusion.iter())
                .flat_map(|(weights, occlusion)| [weights[0], weights[1], weights[2], *occlusion])
                .collect(),
        ),
        (true, false) => Some(chunk.layer_weights.to_vec()),
        (false, true) => Some(
            chunk
                .occlusion
                .iter()
                .flat_map(|occlusion| [1.0, 1.0, 1.0, *occlusion])
                .collect(),
        ),
        (false, false) => None,
    };
    if colors.is_some() {
        attributes.push(MeshAttribute {
            name: MeshAttributeName::Color,
            components: 4,
            kind: MeshAttributeKind::F32,
        });
    }
    MeshPayloadDescriptor {
        layout: MeshBufferLayout {
            vertex_count: chunk.vertices,
            index_count: chunk.indices.len() as u32,
            index_width: MeshIndexWidth::U32,
            attributes,
        },
        groups: draw_groups(chunk.groups.iter().map(|group| MeshGroupDescriptor {
            material_slot: material_slots.renderer_slot(
                group.material_slot,
                group.state,
                group.direction,
            ),
            start: group.start,
            count: group.count,
        })),
        bounds: MeshBoundsDescriptor {
            min: chunk.bounds_min,
            max: chunk.bounds_max,
        },
        source: MeshPayloadSource::Inline {
            positions: chunk.positions.clone().into(),
            normals: chunk.normals.clone().into(),
            uvs: Some(chunk_tile_coordinates(chunk, material_slots, periods).into()),
            colors: colors.map(Into::into),
            indices: chunk.indices.clone().into(),
        },
        provenance: MeshProvenance::VoxelChunk,
        layer_weights: layered,
        layer_palette: chunk.layer_palette.to_vec(),
        billboard: false,
        vertex_occlusion: occluded,
        texture_space: Some(MeshTextureSpace {
            cell_size: chunk.voxel_size,
            origin: chunk.origin_voxel.map(|cell| cell as f32),
            plane_uvs: false,
        }),
        distance_field: chunk_distance_field(chunk),
        morph: None,
        product_data: None,
    }
}

/// A chunk's tile coordinates as its groups draw them. The mesher's start at
/// the chunk's origin voxel; each group adds its offset of that origin
/// (`voxel_tile_offset`), moved back by whole repeats of its material's
/// tiles. Far from the world origin absolute cells are too large for f32 to
/// place a texel (it steps 0.0078 cells at 110 km); the moved origin is
/// below one repeat, so the pattern is the same, runs on across chunks whose
/// origins moved by other whole repeats, and resolves as finely as at the
/// origin. A material without a period keeps absolute cells.
fn chunk_tile_coordinates(
    chunk: &VoxelMeshChunk,
    material_slots: &VoxelMaterialSlotMapping,
    periods: &BTreeMap<u16, f64>,
) -> Vec<f32> {
    let relative = &chunk.tile_coordinates;
    let mut drawn = relative.as_ref().clone();
    let origin = chunk.origin_voxel.map(|cell| cell as f64);
    let mut placed = vec![false; relative.len() / 2];
    for group in chunk.groups.iter() {
        let Some(direction) = group.direction else {
            continue;
        };
        let slot = material_slots.renderer_slot(group.material_slot, group.state, group.direction);
        let start = periods.get(&slot).map_or(origin, |period| {
            origin.map(|cell| wrap_by_period(cell, *period))
        });
        let offset = voxel_tile_offset(direction, group.state, start);
        let indices = &chunk.indices[group.start as usize..][..group.count as usize];
        for &index in indices {
            let vertex = index as usize;
            if std::mem::replace(&mut placed[vertex], true) {
                continue;
            }
            for (axis, offset) in offset.iter().enumerate() {
                let at = vertex * 2 + axis;
                drawn[at] = (f64::from(relative[at]) + offset) as f32;
            }
        }
    }
    drawn
}

/// Groups as the renderer draws them. A voxel mesh keeps a group per
/// material and face for face materials and texture bases; adjacent groups
/// that resolve to one material are one draw.
pub(crate) fn draw_groups(
    groups: impl IntoIterator<Item = MeshGroupDescriptor>,
) -> Vec<MeshGroupDescriptor> {
    let mut drawn: Vec<MeshGroupDescriptor> = Vec::new();
    for group in groups {
        match drawn.last_mut() {
            Some(last)
                if last.material_slot == group.material_slot
                    && last.start + last.count == group.start =>
            {
                last.count += group.count;
            }
            _ => drawn.push(group),
        }
    }
    drawn
}

/// A chunk's field over its box, when the mesher made one.
fn chunk_distance_field(chunk: &VoxelMeshChunk) -> Option<MeshDistanceField> {
    (!chunk.distance_field.is_empty()).then(|| MeshDistanceField {
        cells: engine_spatial::distance_field::FIELD_CELLS as u32,
        origin: [0.0; 3],
        extent: chunk.size.map(|voxels| voxels as f32 * chunk.voxel_size),
        data: chunk.distance_field.to_vec(),
    })
}

pub fn voxel_material_id(slot: u16) -> String {
    format!("voxel-material/{slot}")
}

#[derive(Debug, Clone, PartialEq)]
pub struct VoxelProjectionResult {
    pub frame: RenderFrameDiff,
    pub readout: VoxelProjectionReadout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelProjectionReadout {
    pub instance_count: usize,
    pub chunk_count: usize,
    pub source_revisions: BTreeMap<String, u64>,
}

/// Material errors are reported before any retained state changes. Handle
/// exhaustion (2^40 handles) is not recoverable.
#[derive(Debug, Clone, PartialEq)]
pub enum VoxelProjectionError {
    MissingMaterial { instance: String, slot: u16 },
    Handle(HandleAllocationError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_spatial::SurfaceMode;
    use engine_spatial::{
        DeferredChunkRebuild, MaterialVoxel, SurfaceMeshOptions, VoxelChunkIdentity,
        VoxelChunkPayload, VoxelChunkResidencyOperation, VoxelChunkResidencyService, VoxelEdit,
        VoxelEditService, WorldOrigin, WorldOriginRebaseRequest, WorldOriginRebaseService,
        WorldOriginState,
    };
    use render_model::MaterialUvStrategy;

    #[test]
    fn state_variant_and_rotation_resolve_face_materials_with_default_fallback() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            8,
            [MaterialVoxel {
                address: [0, 0, 0],
                material_slot: 1,
                state: (7 << 2) | 1,
            }],
        )
        .unwrap();
        let mapping = VoxelMaterialSlotMapping {
            base: BTreeMap::from([(1, 10)]),
            directional: BTreeMap::from([
                ((1, 0, Direction6::PosY), 11),
                ((1, 7, Direction6::PosZ), 12),
            ]),
        };
        let chunk = &scene.mesh_chunks().cloned().collect::<Vec<_>>()[0];
        let payload = voxel_mesh_payload_with_material_slots(chunk, &mapping, &BTreeMap::new());
        for source in chunk.groups.iter() {
            let expected = match source.direction.unwrap() {
                Direction6::PosZ => 12,
                Direction6::PosY => 11,
                _ => 10,
            };
            let rendered = payload
                .groups
                .iter()
                .find(|group| (group.start..group.start + group.count).contains(&source.start))
                .unwrap();
            assert_eq!(rendered.material_slot, expected);
        }
        let rotated = chunk
            .groups
            .iter()
            .position(|g| g.direction == Some(Direction6::PosZ))
            .unwrap();
        let vertex = chunk.indices[chunk.groups[rotated].start as usize] as usize;
        assert_eq!(&chunk.normals[vertex * 3..vertex * 3 + 3], &[1.0, 0.0, 0.0]);
    }

    #[test]
    fn a_slots_faces_without_face_materials_draw_as_one_group() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            8,
            [MaterialVoxel {
                address: [0, 0, 0],
                material_slot: 1,
                state: 0,
            }],
        )
        .unwrap();
        let chunk = &scene.mesh_chunks().cloned().collect::<Vec<_>>()[0];
        assert_eq!(chunk.groups.len(), 6);
        let mapping = VoxelMaterialSlotMapping {
            base: BTreeMap::from([(1, 10)]),
            directional: BTreeMap::new(),
        };
        let payload = voxel_mesh_payload_with_material_slots(chunk, &mapping, &BTreeMap::new());
        assert_eq!(
            payload.groups,
            [MeshGroupDescriptor {
                material_slot: 10,
                start: 0,
                count: chunk.indices.len() as u32,
            }]
        );
    }

    fn material(slot: u16) -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            texture_transform: None,
            stochastic_tiling: None,
            terrain_layers: None,
            shader: None,
            id: voxel_material_id(slot),
            color: [0.4, 0.5, 0.6, 1.0],
            texture: None,
            roughness: 1.0,
            metalness: 0.0,
            texture_tint: [1.0; 4],
            emission_color: [0.0; 3],
            emission_intensity: 0.0,
            uv_strategy: MaterialUvStrategy::Flat,
            alpha_mode: Default::default(),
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

    /// A material tiling a voxel surface every `scale` cells.
    fn tiled(slot: u16, scale: [f32; 2]) -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            voxel_surface: Some(render_model::VoxelSurfaceDescriptor {
                schema_version: 1,
                filter: render_model::TextureFilter::Nearest,
                wrap: render_model::TextureWrap::Repeat,
                alpha_mode: render_model::VoxelSurfaceAlphaModeDescriptor::Opaque,
                mapping: render_model::VoxelSurfaceMappingDescriptor::Repeat {
                    texture: "texture/ground".to_owned(),
                    texture_version: 1,
                    texture_content_hash: "0".repeat(64),
                    tile_scale_cells: scale,
                    tile_origin_cells: [0.0; 2],
                },
            }),
            ..material(slot)
        }
    }

    /// Cubes around the #11246 canyon benches, 110 km out, one turned.
    fn far_cubes() -> VoxelCollisionScene {
        let voxels = (0..3).flat_map(|x| {
            (0..2).map(move |z| MaterialVoxel {
                address: [110_250 + x, 7, -36_920 + z],
                material_slot: 1,
                state: u16::from(x == 1),
            })
        });
        VoxelCollisionScene::from_material_voxels(1.0, 8, voxels).unwrap()
    }

    #[test]
    fn far_chunk_tile_coordinates_start_within_their_materials_repeat() {
        let scene = far_cubes();
        let periods = BTreeMap::from([(1, 24.0)]);
        for chunk in scene.mesh_chunks() {
            let drawn =
                chunk_tile_coordinates(chunk, &VoxelMaterialSlotMapping::default(), &periods);
            let origin = chunk.origin_voxel.map(|cell| cell as f64);
            for group in chunk.groups.iter() {
                let offset = voxel_tile_offset(group.direction.unwrap(), group.state, origin);
                for &index in &chunk.indices[group.start as usize..][..group.count as usize] {
                    for (axis, offset) in offset.iter().enumerate() {
                        let at = index as usize * 2 + axis;
                        let absolute = f64::from(chunk.tile_coordinates[at]) + offset;
                        let kept = f64::from(drawn[at]);
                        // Below a repeat and a chunk, and moved by whole repeats.
                        assert!(kept.abs() <= 24.0 + 8.0, "{kept}");
                        let moved = (absolute - kept) / 24.0;
                        assert_eq!(moved, moved.round(), "{absolute} drawn at {kept}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_material_whose_tiles_change_republishes_its_chunks() {
        let scene = far_cubes();
        let instances = [VoxelProjectionInstance {
            instance_id: "canyon".to_owned(),
            asset_id: "voxel-object/canyon".to_owned(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let published = |projector: &mut VoxelRenderProjector, scale: [f32; 2]| {
            let materials = BTreeMap::from([(1, tiled(1, scale))]);
            let projected = projector.project(&instances, &materials).unwrap();
            projected
                .frame
                .ops
                .iter()
                .filter(|operation| matches!(operation, RenderDiff::ReplaceMeshPayload { .. }))
                .count()
        };
        let mut projector = VoxelRenderProjector::new();
        let chunks = published(&mut projector, [6.0, 8.0]);
        assert!(chunks > 0);
        // The same tiles again leave the chunks as they were.
        assert_eq!(published(&mut projector, [6.0, 8.0]), 0);
        // Tiles of 7 cells repeat by another period.
        assert_eq!(published(&mut projector, [7.0, 8.0]), chunks);
    }

    /// A dual-contoured floor three voxels thick across four 8³ chunks
    /// along x, keeping its coarse meshes.
    fn floor_scene() -> VoxelCollisionScene {
        let mut scene = floor_scene_without_coarse_meshes();
        scene.set_coarse_meshes(true);
        scene
    }

    fn floor_scene_without_coarse_meshes() -> VoxelCollisionScene {
        let voxels = (0..32).flat_map(|x| {
            (0..8).flat_map(move |z| {
                (0..3).map(move |y| MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: 1,
                })
            })
        });
        VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            8,
            voxels,
            SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring),
        )
        .unwrap()
    }

    /// The chunks a frame replaced, and whether each now draws its coarse
    /// mesh.
    fn replaced(
        projector: &VoxelRenderProjector,
        scene: &VoxelCollisionScene,
        frame: &RenderFrameDiff,
    ) -> BTreeMap<i64, bool> {
        let mapping = VoxelMaterialSlotMapping::default();
        (0..4)
            .filter_map(|x| {
                let handle = projector.chunk_handle("land", [x, 0, 0])?;
                frame.ops.iter().find_map(|operation| match operation {
                    RenderDiff::ReplaceMeshPayload {
                        handle: replaced,
                        payload,
                    } if *replaced == handle => {
                        let coarse = scene.coarse_mesh_chunk([x, 0, 0]).unwrap().unwrap();
                        let fine = scene.mesh_chunk([x, 0, 0]).unwrap();
                        let drawn = if *payload
                            == voxel_mesh_payload_with_material_slots(
                                &coarse,
                                &mapping,
                                &BTreeMap::new(),
                            ) {
                            // The scene's own coarse mesh is drawn.
                            assert_eq!(**scene.coarse_mesh([x, 0, 0]).unwrap(), coarse);
                            true
                        } else {
                            assert_eq!(
                                *payload,
                                voxel_mesh_payload_with_material_slots(
                                    fine,
                                    &mapping,
                                    &BTreeMap::new()
                                )
                            );
                            false
                        };
                        Some((x, drawn))
                    }
                    _ => None,
                })
            })
            .collect()
    }

    #[test]
    fn a_still_viewer_sees_a_level_change_only_when_a_coarse_chunk_goes() {
        let mut scene = floor_scene();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        projector.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [0.0, 4.0, 4.0],
                coarse_distance: 10.0,
            }),
        );
        fn instances(scene: &VoxelCollisionScene) -> [VoxelProjectionInstance<'_>; 1] {
            [VoxelProjectionInstance {
                instance_id: "land".to_string(),
                asset_id: "land".to_string(),
                transform: Transform::IDENTITY,
                scene,
            }]
        }
        projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(projector.coarse_chunk_count("land"), 2);
        assert!(!projector.level_of_detail_changed(&instances(&scene)));
        assert_eq!(projector.checked_chunks("land"), 0);

        // Emptying coarse chunk 3 removes its mesh.
        let cleared: Vec<_> = (24..32)
            .flat_map(|x| {
                (0..8)
                    .flat_map(move |z| (0..3).map(move |y| VoxelEdit::Clear { address: [x, y, z] }))
            })
            .collect();
        VoxelEditService::apply(&mut scene, &cleared).unwrap();
        assert!(scene.mesh_chunk([3, 0, 0]).is_none());
        assert!(projector.level_of_detail_changed(&instances(&scene)));
        projector.project(&instances(&scene), &materials).unwrap();
        // Chunk 2's coarse mesh is built off the edit: it is drawn from its
        // mesh meanwhile, and nothing else changes level.
        assert_eq!(projector.coarse_chunk_count("land"), 0);
        assert!(!projector.level_of_detail_changed(&instances(&scene)));
        DeferredChunkRebuild::coarse(&mut scene)
            .unwrap()
            .install(&mut scene)
            .unwrap();
        assert!(projector.level_of_detail_changed(&instances(&scene)));
        projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(projector.coarse_chunk_count("land"), 1);
        assert!(!projector.level_of_detail_changed(&instances(&scene)));
    }

    #[test]
    fn distant_chunks_draw_coarse_until_the_viewer_comes_back() {
        let scene = floor_scene();
        // A scene that keeps no coarse meshes draws every chunk fine.
        let plain = floor_scene_without_coarse_meshes();
        let mut fine = VoxelRenderProjector::new();
        fine.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [0.0, 4.0, 4.0],
                coarse_distance: 10.0,
            }),
        );
        fine.project(&land(&plain), &BTreeMap::from([(1, material(1))]))
            .unwrap();
        assert_eq!(fine.coarse_chunk_count("land"), 0);
        let instances = [VoxelProjectionInstance {
            instance_id: "land".to_string(),
            asset_id: "land".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        let at = |x: f64| {
            Some(VoxelLevelOfDetail {
                viewer: [x, 4.0, 4.0],
                coarse_distance: 10.0,
            })
        };
        projector.set_level_of_detail("land", at(0.0));
        // Chunk 1 is 8 away; chunks 2 and 3 are beyond 10 × 1.1.
        let first = projector.project(&instances, &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &first.frame),
            BTreeMap::from([(0, false), (1, false), (2, true), (3, true)])
        );
        assert!(!projector.level_of_detail_changed(&instances));

        // 11 away is within the hysteresis; 12 is not. A viewer that
        // stops there reads the chunks once.
        projector.set_level_of_detail("land", at(-3.0));
        assert!(!projector.level_of_detail_changed(&instances));
        assert_eq!(projector.checked_chunks("land"), 4);
        assert!(!projector.level_of_detail_changed(&instances));
        assert_eq!(projector.checked_chunks("land"), 0);
        projector.set_level_of_detail("land", at(-4.0));
        assert!(projector.level_of_detail_changed(&instances));
        let farther = projector.project(&instances, &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &farther.frame),
            BTreeMap::from([(1, true)])
        );

        // Back within the distance, chunk 1 is drawn fine again.
        projector.set_level_of_detail("land", at(-1.0));
        let nearer = projector.project(&instances, &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &nearer.frame),
            BTreeMap::from([(1, false)])
        );

        // Without a level of detail every chunk is drawn fine.
        projector.set_level_of_detail("land", None);
        assert!(projector.level_of_detail_changed(&instances));
        let off = projector.project(&instances, &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &off.frame),
            BTreeMap::from([(2, false), (3, false)])
        );
        assert!(projector
            .project(&instances, &materials)
            .unwrap()
            .frame
            .is_empty());
    }

    #[test]
    fn an_edit_within_two_voxels_rebuilds_a_coarse_neighbour() {
        let mut scene = floor_scene();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        projector.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [0.0, 4.0, 4.0],
                coarse_distance: 10.0,
            }),
        );
        fn instances(scene: &VoxelCollisionScene) -> [VoxelProjectionInstance<'_>; 1] {
            [VoxelProjectionInstance {
                instance_id: "land".to_string(),
                asset_id: "land".to_string(),
                transform: Transform::IDENTITY,
                scene,
            }]
        }
        projector.project(&instances(&scene), &materials).unwrap();
        // Two voxels short of chunk 2: only chunk 1's fine mesh depends on
        // it, but chunk 2's coarse lattice reads it.
        let receipt = VoxelEditService::apply(
            &mut scene,
            &[VoxelEdit::Clear {
                address: [14, 1, 4],
            }],
        )
        .unwrap();
        assert_eq!(receipt.dirty_mesh_chunks, [[1, 0, 0]]);
        // Chunk 2 is drawn from its mesh until its coarse mesh is rebuilt.
        let edited = projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &edited.frame),
            BTreeMap::from([(1, false), (2, false)])
        );
        DeferredChunkRebuild::coarse(&mut scene)
            .unwrap()
            .install(&mut scene)
            .unwrap();
        let rebuilt = projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &rebuilt.frame),
            BTreeMap::from([(2, true)])
        );
    }

    #[test]
    fn edits_since_the_last_projection_project_only_their_chunks() {
        let mut scene = floor_scene();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        projector.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [0.0, 4.0, 4.0],
                coarse_distance: 10.0,
            }),
        );
        fn instances(scene: &VoxelCollisionScene) -> [VoxelProjectionInstance<'_>; 1] {
            [VoxelProjectionInstance {
                instance_id: "land".to_string(),
                asset_id: "land".to_string(),
                transform: Transform::IDENTITY,
                scene,
            }]
        }
        projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(
            // Scatter time aside.
            VoxelInstanceProjectionReadout {
                scatter_microseconds: 0,
                ..projector.instance_projection("land")
            },
            VoxelInstanceProjectionReadout {
                compared_every_chunk: true,
                visited_chunks: 4,
                published_meshes: 4,
                coarse_planned: 4,
                scatter_microseconds: 0,
            }
        );
        // Two changes before the next projection, beyond the coarse chunks'
        // reach: chunk 1, drawn fine, loses only the coarse mesh it does not
        // draw.
        for address in [[2, 1, 4], [4, 1, 3]] {
            VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address }]).unwrap();
        }
        let edited = projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &edited.frame),
            BTreeMap::from([(0, false)])
        );
        assert_eq!(
            // Scatter time aside.
            VoxelInstanceProjectionReadout {
                scatter_microseconds: 0,
                ..projector.instance_projection("land")
            },
            VoxelInstanceProjectionReadout {
                compared_every_chunk: false,
                visited_chunks: 2,
                published_meshes: 1,
                coarse_planned: 2,
                scatter_microseconds: 0,
            }
        );
    }

    #[test]
    fn a_still_viewer_plans_level_of_detail_only_near_an_edit() {
        // The floor of `floor_scene`, sixteen chunks long.
        let voxels = (0..128).flat_map(|x| {
            (0..8).flat_map(move |z| {
                (0..3).map(move |y| MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: 1,
                })
            })
        });
        let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            8,
            voxels,
            SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring),
        )
        .unwrap();
        scene.set_coarse_meshes(true);
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        projector.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [0.0, 4.0, 4.0],
                coarse_distance: 10.0,
            }),
        );
        fn instances(scene: &VoxelCollisionScene) -> [VoxelProjectionInstance<'_>; 1] {
            [VoxelProjectionInstance {
                instance_id: "land".to_string(),
                asset_id: "land".to_string(),
                transform: Transform::IDENTITY,
                scene,
            }]
        }
        projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(projector.instance_projection("land").coarse_planned, 16);
        assert_eq!(projector.coarse_chunk_count("land"), 14);

        // Inside a fine chunk: its neighbours lose coarse meshes they do not
        // draw.
        VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [3, 1, 4] }]).unwrap();
        projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(
            // Scatter time aside.
            VoxelInstanceProjectionReadout {
                scatter_microseconds: 0,
                ..projector.instance_projection("land")
            },
            VoxelInstanceProjectionReadout {
                compared_every_chunk: false,
                visited_chunks: 2,
                published_meshes: 1,
                coarse_planned: 2,
                scatter_microseconds: 0,
            }
        );
        DeferredChunkRebuild::coarse(&mut scene)
            .unwrap()
            .install(&mut scene)
            .unwrap();

        // Inside coarse chunk 8: it and its coarse neighbours are drawn from
        // their meshes until their coarse meshes are rebuilt.
        VoxelEditService::apply(
            &mut scene,
            &[VoxelEdit::Clear {
                address: [68, 1, 4],
            }],
        )
        .unwrap();
        projector.project(&instances(&scene), &materials).unwrap();
        // Chunks 7 to 9, and 0 and 1 whose coarse meshes the last rebuild
        // installed.
        let edited = projector.instance_projection("land");
        assert!(!edited.compared_every_chunk);
        assert_eq!(edited.coarse_planned, 5);
        assert_eq!(projector.coarse_chunk_count("land"), 11);
        DeferredChunkRebuild::coarse(&mut scene)
            .unwrap()
            .install(&mut scene)
            .unwrap();
        projector.project(&instances(&scene), &materials).unwrap();
        assert_eq!(projector.instance_projection("land").coarse_planned, 3);
        assert_eq!(projector.coarse_chunk_count("land"), 14);

        // Moving the viewer chooses every chunk's level again.
        projector.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [20.0, 4.0, 4.0],
                coarse_distance: 10.0,
            }),
        );
        projector.project(&instances(&scene), &materials).unwrap();
        let moved = projector.instance_projection("land");
        assert!(moved.compared_every_chunk);
        assert_eq!(moved.coarse_planned, 16);
    }

    /// The floor of [`floor_scene`] across chunks 0 to 2 only, a stream's
    /// state before it admits chunk 3.
    fn streamed_floor_scene() -> VoxelCollisionScene {
        let voxels = (0..24).flat_map(|x| {
            (0..8).flat_map(move |z| {
                (0..3).map(move |y| MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: 1,
                })
            })
        });
        let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            8,
            voxels,
            SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring),
        )
        .unwrap();
        scene.set_coarse_meshes(true);
        scene
    }

    /// A solid 8³ chunk payload.
    fn solid_block() -> VoxelChunkPayload {
        VoxelChunkPayload::new([8; 3], vec![1; 512])
    }

    fn land(scene: &VoxelCollisionScene) -> [VoxelProjectionInstance<'_>; 1] {
        [VoxelProjectionInstance {
            instance_id: "land".to_string(),
            asset_id: "land".to_string(),
            transform: Transform::IDENTITY,
            scene,
        }]
    }

    #[test]
    fn a_deferred_admission_draws_coarse_as_it_installs() {
        let mut scene = streamed_floor_scene();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        projector.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [0.0, 4.0, 4.0],
                coarse_distance: 10.0,
            }),
        );
        // Chunk 2 lies beyond 10 × 1.1 and is drawn coarse.
        let first = projector.project(&land(&scene), &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &first.frame),
            BTreeMap::from([(0, false), (1, false), (2, true)])
        );

        // A stream admits chunk 3. Until its rebuild installs nothing shows;
        // then chunk 3 and chunk 2, whose coarse lattice reads into it, are
        // drawn from the coarse meshes built with it, and the projection
        // builds none.
        let (_, rebuild) = VoxelChunkResidencyService::apply_deferred(
            &mut scene,
            &[VoxelChunkResidencyOperation::Admit {
                chunk: VoxelChunkIdentity::new(3, 0, 0),
                payload: solid_block(),
            }],
        )
        .unwrap();
        assert!(projector
            .project(&land(&scene), &materials)
            .unwrap()
            .frame
            .is_empty());
        rebuild.install(&mut scene).unwrap();
        let admitted = projector.project(&land(&scene), &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &admitted.frame),
            BTreeMap::from([(2, true), (3, true)])
        );
        assert!(!projector.level_of_detail_changed(&land(&scene)));

        // Evicting it rebuilds chunk 2's coarse mesh the same way.
        let (_, rebuild) = VoxelChunkResidencyService::apply_deferred(
            &mut scene,
            &[VoxelChunkResidencyOperation::Evict {
                chunk: VoxelChunkIdentity::new(3, 0, 0),
            }],
        )
        .unwrap();
        rebuild.install(&mut scene).unwrap();
        let evicted = projector.project(&land(&scene), &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &evicted.frame),
            BTreeMap::from([(2, true)])
        );
        assert_eq!(projector.coarse_chunk_count("land"), 1);
    }

    #[test]
    fn a_synchronous_admission_draws_fine_until_its_coarse_meshes_install() {
        let mut scene = streamed_floor_scene();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        projector.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [0.0, 4.0, 4.0],
                coarse_distance: 10.0,
            }),
        );
        projector.project(&land(&scene), &materials).unwrap();
        // One synchronous change replaces chunk 1's voxels and admits chunk
        // 3: chunk 2 and 3 show their meshes until the coarse meshes they
        // lost are built.
        VoxelChunkResidencyService::apply(
            &mut scene,
            &[
                VoxelChunkResidencyOperation::Replace {
                    chunk: VoxelChunkIdentity::new(1, 0, 0),
                    payload: solid_block(),
                },
                VoxelChunkResidencyOperation::Admit {
                    chunk: VoxelChunkIdentity::new(3, 0, 0),
                    payload: solid_block(),
                },
            ],
        )
        .unwrap();
        assert!(scene.has_stale_coarse_meshes());
        let step = projector.project(&land(&scene), &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &step.frame),
            BTreeMap::from([(0, false), (1, false), (2, false), (3, false)])
        );
        DeferredChunkRebuild::coarse(&mut scene)
            .unwrap()
            .install(&mut scene)
            .unwrap();
        assert!(!scene.has_stale_coarse_meshes());
        let built = projector.project(&land(&scene), &materials).unwrap();
        assert_eq!(
            replaced(&projector, &scene, &built.frame),
            BTreeMap::from([(2, true), (3, true)])
        );
    }

    #[test]
    fn projects_engine_spatial_chunks_with_stable_handles() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            16,
            [MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        let instances = [VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        let first = projector.project(&instances, &materials).unwrap();
        let root = first
            .frame
            .ops
            .iter()
            .find_map(|operation| match operation {
                RenderDiff::Create { node, .. }
                    if node.metadata.tags.contains(&"voxel-instance".to_string()) =>
                {
                    Some(node)
                }
                _ => None,
            })
            .expect("voxel projection creates an instance root");
        assert!(root
            .metadata
            .tags
            .contains(&"voxel-instance:room".to_string()));
        assert!(root
            .metadata
            .tags
            .contains(&"voxel-asset:voxel-object/room".to_string()));
        let handle = projector.chunk_handle("room", [0, 0, 0]).unwrap();
        assert!(first.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::ReplaceMeshPayload { handle: actual, .. } if *actual == handle
        )));

        let second = projector.project(&instances, &materials).unwrap();
        assert!(second.frame.is_empty());
        assert_eq!(projector.chunk_handle("room", [0, 0, 0]), Some(handle));
    }

    #[test]
    fn a_chunk_payload_shares_the_scene_mesh_streams() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            16,
            [MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        let instances = [VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let materials = BTreeMap::from([(1, material(1))]);
        let projected = VoxelRenderProjector::new()
            .project(&instances, &materials)
            .unwrap();
        let payload = projected
            .frame
            .ops
            .iter()
            .find_map(|operation| match operation {
                RenderDiff::ReplaceMeshPayload { payload, .. } => Some(payload),
                _ => None,
            })
            .expect("the chunk's payload");
        let MeshPayloadSource::Inline {
            positions,
            normals,
            uvs,
            indices,
            ..
        } = &payload.source
        else {
            panic!("a voxel chunk's payload is inline");
        };
        // A refresh copies no positions, normals or indices: the payload holds
        // the scene's own streams. Its uvs are the chunk's tile coordinates
        // moved to its groups' origins (`chunk_tile_coordinates`): at the
        // world origin, the same values.
        let chunk = scene.mesh_chunk([0, 0, 0]).unwrap();
        assert_eq!(positions.as_ptr(), chunk.positions.as_ptr());
        assert_eq!(normals.as_ptr(), chunk.normals.as_ptr());
        assert_eq!(uvs.as_ref().unwrap().as_ref(), &chunk.tile_coordinates[..]);
        assert_eq!(indices.as_ptr(), chunk.indices.as_ptr());
    }

    #[test]
    fn active_publication_frontier_is_not_a_detached_baseline_revision() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            16,
            [MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        let instances = [VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let materials = BTreeMap::from([(1, material(1))]);
        let mut active = VoxelRenderProjector::new();
        active.project(&instances, &materials).unwrap();
        active.project(&instances, &materials).unwrap();
        let mut detached = VoxelRenderProjector::new();
        let baseline = detached.project(&instances, &materials).unwrap();

        assert_eq!(
            active.publication_frontier().map(|(_, revision)| revision),
            Some(2)
        );
        assert_eq!(
            baseline
                .frame
                .publication
                .as_ref()
                .map(|value| value.revision),
            Some(1)
        );
    }

    #[test]
    fn mapped_slots_rewrite_mesh_groups_and_refresh_payloads_when_the_mapping_changes() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            16,
            [MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        let instances = [VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let mut projector = VoxelRenderProjector::new();
        let first = projector
            .project_mapped(
                &instances,
                &BTreeMap::from([(4, material(4))]),
                &BTreeMap::from([("room".to_string(), BTreeMap::from([(1, 4)]))]),
            )
            .unwrap();
        assert!(first.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::ReplaceMeshPayload { payload, .. }
                if payload.groups.iter().all(|group| group.material_slot == 4)
        )));

        let remapped = projector
            .project_mapped(
                &instances,
                &BTreeMap::from([(5, material(5))]),
                &BTreeMap::from([("room".to_string(), BTreeMap::from([(1, 5)]))]),
            )
            .unwrap();
        assert!(remapped.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::ReplaceMeshPayload { payload, .. }
                if payload.groups.iter().all(|group| group.material_slot == 5)
        )));
    }

    #[test]
    fn world_origin_rebase_updates_chunk_transforms_without_replacing_stable_handles() {
        let mut scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            16,
            [MaterialVoxel {
                state: 0,
                address: [100_000, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        let mut origin = WorldOriginState::default();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        let project = |projector: &mut VoxelRenderProjector, scene: &VoxelCollisionScene| {
            projector
                .project(
                    &[VoxelProjectionInstance {
                        instance_id: "world".to_string(),
                        asset_id: "voxel-object/world".to_string(),
                        transform: Transform::IDENTITY,
                        scene,
                    }],
                    &materials,
                )
                .unwrap()
        };
        project(&mut projector, &scene);
        let root = projector.root_handle("world").unwrap();
        let chunk = projector.chunk_handle("world", [6_250, 0, 0]).unwrap();

        let request = WorldOriginRebaseRequest {
            target_origin: WorldOrigin::new([100_000, 0, 0]),
            entities: Vec::new(),
            exclude_outside_envelope: false,
        };
        let prepared = WorldOriginRebaseService.prepare(&origin, request).unwrap();
        (scene, _) = WorldOriginRebaseService
            .commit(&mut origin, &scene, &prepared)
            .unwrap();
        let update = project(&mut projector, &scene);

        assert_eq!(projector.root_handle("world"), Some(root));
        assert_eq!(projector.chunk_handle("world", [6_250, 0, 0]), Some(chunk));
        assert!(update.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::Update { handle, transform: Some(transform), .. }
                if *handle == chunk && transform.translation[0].abs() < 0.001
        )));
        assert!(!update.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::Destroy { .. } | RenderDiff::ReplaceMeshPayload { .. }
        )));
    }

    #[test]
    fn missing_material_rejects_without_projector_mutation() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            16,
            [MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 7,
            }],
        )
        .unwrap();
        let instances = [VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let mut projector = VoxelRenderProjector::new();
        assert!(matches!(
            projector.project(&instances, &BTreeMap::new()),
            Err(VoxelProjectionError::MissingMaterial { slot: 7, .. })
        ));
        assert_eq!(projector.root_handle("room"), None);
    }

    /// A mapped instance's slot that its mapping does not name has no
    /// material, even when a renderer slot of the same number holds another
    /// instance's material; the slot is resolved when a chunk uses it,
    /// including a chunk edited after the mapping was set.
    #[test]
    fn a_mapped_slot_without_a_mapping_is_missing_not_drawn_with_another_material() {
        let voxel = |address, material_slot| MaterialVoxel {
            state: 0,
            address,
            material_slot,
        };
        let mut scene =
            VoxelCollisionScene::from_material_voxels(1.0, 16, [voxel([0, 0, 0], 1)]).unwrap();
        let other =
            VoxelCollisionScene::from_material_voxels(1.0, 16, [voxel([0, 0, 0], 2)]).unwrap();
        let materials = BTreeMap::from([(2, material(2)), (4, material(4))]);
        let slots = BTreeMap::from([
            ("room".to_string(), BTreeMap::from([(1, 4)])),
            ("other".to_string(), BTreeMap::from([(2, 2)])),
        ]);
        fn instance<'a>(id: &str, scene: &'a VoxelCollisionScene) -> VoxelProjectionInstance<'a> {
            VoxelProjectionInstance {
                instance_id: id.to_string(),
                asset_id: format!("voxel-object/{id}"),
                transform: Transform::IDENTITY,
                scene,
            }
        }
        let mut projector = VoxelRenderProjector::new();
        projector
            .project_mapped(
                &[instance("room", &scene), instance("other", &other)],
                &materials,
                &slots,
            )
            .unwrap();
        // The room's edit uses slot 2, which only the other instance maps.
        VoxelEditService::apply(
            &mut scene,
            &[VoxelEdit::Set {
                address: [1, 0, 0],
                material_slot: 2,
            }],
        )
        .unwrap();
        assert_eq!(
            projector
                .project_mapped(
                    &[instance("room", &scene), instance("other", &other)],
                    &materials,
                    &slots,
                )
                .unwrap_err(),
            VoxelProjectionError::MissingMaterial {
                instance: "room".to_string(),
                slot: 2,
            }
        );
    }

    /// An instance that gains an explicit mapping on an unchanged scene is
    /// checked against it: an empty mapping leaves its slot unbound, and the
    /// refusal leaves the retained projection as it was.
    #[test]
    fn an_unchanged_instance_given_an_empty_mapping_is_checked() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            16,
            [MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        let instances = [VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        projector.project(&instances, &materials).unwrap();
        let root = projector.root_handle("room");
        assert_eq!(
            projector
                .project_mapped(
                    &instances,
                    &materials,
                    &BTreeMap::from([("room".to_string(), BTreeMap::new())]),
                )
                .unwrap_err(),
            VoxelProjectionError::MissingMaterial {
                instance: "room".to_string(),
                slot: 1,
            }
        );
        assert_eq!(projector.root_handle("room"), root);
        let unchanged = projector.project(&instances, &materials).unwrap();
        assert!(unchanged.frame.ops.is_empty());
    }

    /// Changing one material defines that material alone: no chunk payload
    /// is rewritten. Removing a material a retained chunk still uses is
    /// refused although the chunk did not change.
    #[test]
    fn a_changed_material_defines_only_itself_and_a_removed_one_is_still_resolved() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            4,
            (0..8).map(|x| MaterialVoxel {
                state: 0,
                address: [x * 4, 0, 0],
                material_slot: 1 + (x % 2) as u16,
            }),
        )
        .unwrap();
        let instances = [VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let mut materials = BTreeMap::from([(1, material(1)), (2, material(2))]);
        let mut projector = VoxelRenderProjector::new();
        projector.project(&instances, &materials).unwrap();
        materials.get_mut(&2).unwrap().color = [1.0, 0.0, 0.0, 1.0];
        let changed = projector.project(&instances, &materials).unwrap();
        assert_eq!(
            changed.frame.ops,
            vec![RenderDiff::DefineMaterial {
                material: materials[&2].clone(),
            }]
        );
        materials.remove(&2);
        assert!(matches!(
            projector.project(&instances, &materials),
            Err(VoxelProjectionError::MissingMaterial { slot: 2, .. })
        ));
        // The refusal left the retained materials as they were.
        materials.insert(2, material(2));
        let restored = projector.project(&instances, &materials).unwrap();
        assert_eq!(
            restored.frame.ops,
            vec![RenderDiff::DefineMaterial {
                material: material(2),
            }]
        );
    }

    #[test]
    fn textured_reconstructed_surface_projects_with_box_projected_uvs() {
        let scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            16,
            [MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 1,
            }],
            SurfaceMeshOptions {
                mode: SurfaceMode::MarchingCubes,
                ..SurfaceMeshOptions::default()
            },
        )
        .unwrap();
        let mut textured = material(1);
        textured.texture = Some("texture/voxel-atlas".to_string());
        let mut projector = VoxelRenderProjector::new();
        let result = projector
            .project(
                &[VoxelProjectionInstance {
                    instance_id: "room".to_string(),
                    asset_id: "voxel-object/room".to_string(),
                    transform: Transform::IDENTITY,
                    scene: &scene,
                }],
                &BTreeMap::from([(1, textured)]),
            )
            .unwrap();
        let uvs = result
            .frame
            .ops
            .iter()
            .find_map(|operation| match operation {
                RenderDiff::ReplaceMeshPayload { payload, .. } => match &payload.source {
                    MeshPayloadSource::Inline { uvs, .. } => uvs.clone(),
                    _ => None,
                },
                _ => None,
            })
            .expect("the chunk payload carries uvs");
        let vertices = scene.mesh_chunk([0, 0, 0]).unwrap().vertices as usize;
        assert_eq!(uvs.len(), vertices * 2);
    }

    #[test]
    fn boundary_edit_replaces_neighbor_once_and_destroys_emptied_chunk() {
        let mut scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            4,
            [
                MaterialVoxel {
                    state: 0,
                    address: [-1, 0, 0],
                    material_slot: 1,
                },
                MaterialVoxel {
                    state: 0,
                    address: [0, 0, 0],
                    material_slot: 1,
                },
                MaterialVoxel {
                    state: 0,
                    address: [8, 0, 0],
                    material_slot: 1,
                },
            ],
        )
        .unwrap();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        let project = |projector: &mut VoxelRenderProjector, scene: &VoxelCollisionScene| {
            projector
                .project(
                    &[VoxelProjectionInstance {
                        instance_id: "room".to_string(),
                        asset_id: "voxel-object/room".to_string(),
                        transform: Transform::IDENTITY,
                        scene,
                    }],
                    &materials,
                )
                .unwrap()
        };
        project(&mut projector, &scene);
        let left = projector.chunk_handle("room", [-1, 0, 0]).unwrap();
        let removed = projector.chunk_handle("room", [0, 0, 0]).unwrap();
        let unchanged = projector.chunk_handle("room", [2, 0, 0]).unwrap();
        VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [0, 0, 0] }]).unwrap();
        let update = project(&mut projector, &scene);
        assert_eq!(
            update
                .frame
                .ops
                .iter()
                .filter(|operation| matches!(operation, RenderDiff::ReplaceMeshPayload { .. }))
                .count(),
            1
        );
        assert!(update.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::ReplaceMeshPayload { handle, .. } if *handle == left
        )));
        assert!(update.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::Destroy { handle } if *handle == removed
        )));
        assert!(!update.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::ReplaceMeshPayload { handle, .. } if *handle == unchanged
        )));
        assert_eq!(projector.chunk_handle("room", [-1, 0, 0]), Some(left));
        assert_eq!(projector.chunk_handle("room", [2, 0, 0]), Some(unchanged));
    }

    #[test]
    fn a_replaced_scene_at_the_same_revision_is_projected_in_full() {
        let empty = VoxelCollisionScene::from_solid_voxels(1.0, 4, []).unwrap();
        let first = VoxelCollisionScene::from_solid_voxels(1.0, 4, [[0, 0, 0]]).unwrap();
        let second = VoxelCollisionScene::from_solid_voxels(1.0, 4, [[5, 0, 0]]).unwrap();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        let instance = |scene| VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene,
        };
        projector.project(&[instance(&empty)], &materials).unwrap();
        projector.project(&[instance(&first)], &materials).unwrap();
        let replaced = projector.chunk_handle("room", [0, 0, 0]).unwrap();
        let update = projector.project(&[instance(&second)], &materials).unwrap();
        assert!(update.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::Destroy { handle } if *handle == replaced
        )));
        assert!(projector.chunk_handle("room", [1, 0, 0]).is_some());
        assert_eq!(projector.chunk_handle("room", [0, 0, 0]), None);
    }

    #[test]
    fn independently_edited_clones_at_the_same_revision_are_projected_in_full() {
        let mut first = VoxelCollisionScene::from_solid_voxels(1.0, 4, [[0, 0, 0]]).unwrap();
        let mut second = first.clone();
        VoxelEditService::apply(
            &mut first,
            &[VoxelEdit::Set {
                address: [5, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        VoxelEditService::apply(
            &mut second,
            &[VoxelEdit::Set {
                address: [9, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        assert_eq!(first.source_revision(), second.source_revision());
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        let instance = |scene| VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene,
        };
        projector.project(&[instance(&first)], &materials).unwrap();
        projector.project(&[instance(&second)], &materials).unwrap();
        assert!(projector.chunk_handle("room", [2, 0, 0]).is_some());
        assert_eq!(projector.chunk_handle("room", [1, 0, 0]), None);
    }

    #[test]
    fn transform_only_update_does_not_require_a_voxel_revision() {
        let scene = VoxelCollisionScene::from_solid_voxels(1.0, 4, [[0, 0, 0]]).unwrap();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        let instance = |translation| VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform {
                translation,
                ..Transform::IDENTITY
            },
            scene: &scene,
        };
        projector
            .project(&[instance([0.0, 0.0, 0.0])], &materials)
            .unwrap();
        let root = projector.root_handle("room").unwrap();
        let update = projector
            .project(&[instance([2.0, 0.0, -1.0])], &materials)
            .unwrap();
        assert!(update.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::Update { handle, transform: Some(value), .. }
                if *handle == root && value.translation == [2.0, 0.0, -1.0]
        )));
        assert_eq!(projector.root_handle("room"), Some(root));
    }

    #[test]
    fn residency_admit_replace_and_evict_keep_exact_retained_handles() {
        let mut scene = VoxelCollisionScene::from_material_voxels(1.0, 2, []).unwrap();
        let materials = BTreeMap::from([(1, material(1))]);
        let mut projector = VoxelRenderProjector::new();
        let project = |projector: &mut VoxelRenderProjector, scene: &VoxelCollisionScene| {
            projector
                .project(
                    &[VoxelProjectionInstance {
                        instance_id: "terrain".to_string(),
                        asset_id: "voxel-object/terrain".to_string(),
                        transform: Transform::IDENTITY,
                        scene,
                    }],
                    &materials,
                )
                .unwrap()
        };
        project(&mut projector, &scene);
        let chunk = VoxelChunkIdentity::new(0, 0, 0);
        let untouched = VoxelChunkIdentity::new(2, 0, 0);
        let payload = |filled_index: usize| {
            let mut slots = vec![0; 8];
            slots[filled_index] = 1;
            VoxelChunkPayload::new([2; 3], slots)
        };
        VoxelChunkResidencyService::apply(
            &mut scene,
            &[
                VoxelChunkResidencyOperation::Admit {
                    chunk,
                    payload: payload(0),
                },
                VoxelChunkResidencyOperation::Admit {
                    chunk: untouched,
                    payload: payload(0),
                },
            ],
        )
        .unwrap();
        project(&mut projector, &scene);
        let handle = projector.chunk_handle("terrain", chunk.to_array()).unwrap();
        let untouched_handle = projector
            .chunk_handle("terrain", untouched.to_array())
            .unwrap();
        VoxelChunkResidencyService::apply(
            &mut scene,
            &[VoxelChunkResidencyOperation::Replace {
                chunk,
                payload: payload(7),
            }],
        )
        .unwrap();
        let replaced = project(&mut projector, &scene);
        assert_eq!(
            projector.chunk_handle("terrain", chunk.to_array()),
            Some(handle)
        );
        assert_eq!(
            projector.chunk_handle("terrain", untouched.to_array()),
            Some(untouched_handle)
        );
        assert_eq!(
            replaced
                .frame
                .ops
                .iter()
                .filter(|operation| matches!(operation, RenderDiff::ReplaceMeshPayload { .. }))
                .count(),
            1
        );
        VoxelChunkResidencyService::apply(
            &mut scene,
            &[VoxelChunkResidencyOperation::Evict { chunk }],
        )
        .unwrap();
        let evicted = project(&mut projector, &scene);
        assert!(evicted.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::Destroy { handle: actual } if *actual == handle
        )));
        assert_eq!(projector.chunk_handle("terrain", chunk.to_array()), None);
        assert_eq!(
            projector.chunk_handle("terrain", untouched.to_array()),
            Some(untouched_handle)
        );
    }

    /// A renderer that keeps only what a viewer can see, and refuses any
    /// operation on a handle it does not hold.
    #[derive(Default)]
    struct Renderer {
        nodes: BTreeMap<RenderHandle, Realized>,
        materials: BTreeMap<String, RenderMaterialDescriptor>,
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Realized {
        parent: Option<RenderHandle>,
        label: String,
        transform: Transform,
        payload: Option<MeshPayloadDescriptor>,
    }

    impl Renderer {
        fn apply(&mut self, frame: &RenderFrameDiff) {
            for operation in &frame.ops {
                match operation {
                    RenderDiff::DefineMaterial { material } => {
                        self.materials.insert(material.id.clone(), material.clone());
                    }
                    RenderDiff::Create {
                        handle,
                        parent,
                        node,
                    } => {
                        assert!(!self.nodes.contains_key(handle), "{handle:?} created twice");
                        if let Some(parent) = parent {
                            assert!(
                                self.nodes.contains_key(parent),
                                "parent {parent:?} not live"
                            );
                        }
                        self.nodes.insert(
                            *handle,
                            Realized {
                                parent: *parent,
                                label: node.metadata.label.clone().unwrap(),
                                transform: node.transform,
                                payload: None,
                            },
                        );
                    }
                    RenderDiff::Destroy { handle } => {
                        assert!(
                            self.nodes.contains_key(handle),
                            "destroy of stale {handle:?}"
                        );
                        let mut doomed = vec![*handle];
                        while let Some(next) = doomed.pop() {
                            self.nodes.remove(&next);
                            doomed.extend(
                                self.nodes
                                    .iter()
                                    .filter(|(_, node)| node.parent == Some(next))
                                    .map(|(child, _)| *child),
                            );
                        }
                    }
                    RenderDiff::Update {
                        handle, transform, ..
                    } => {
                        let node = self.nodes.get_mut(handle).expect("update of a live handle");
                        node.transform = transform.unwrap_or(node.transform);
                    }
                    RenderDiff::ReplaceMeshPayload { handle, payload } => {
                        let node = self
                            .nodes
                            .get_mut(handle)
                            .expect("payload of a live handle");
                        node.payload = Some(payload.clone());
                    }
                    other => panic!("unexpected operation {other:?}"),
                }
            }
        }

        /// The realized scene by label, with each parent's label.
        fn by_label(&self) -> BTreeMap<String, (Option<String>, Realized)> {
            self.nodes
                .values()
                .map(|node| {
                    let parent = node.parent.map(|parent| self.nodes[&parent].label.clone());
                    let mut node = node.clone();
                    node.parent = None;
                    (node.label.clone(), (parent, node))
                })
                .collect()
        }
    }

    struct Rng(u64);

    impl Rng {
        fn below(&mut self, bound: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % bound
        }

        fn address(&mut self) -> [i64; 3] {
            [
                self.below(12) as i64,
                self.below(6) as i64,
                self.below(12) as i64,
            ]
        }
    }

    struct Placed {
        id: &'static str,
        scene: VoxelCollisionScene,
        transform: Transform,
        present: bool,
    }

    #[test]
    fn incremental_projection_realizes_the_same_scene_as_a_fresh_attachment() {
        let mut rng = Rng(0x8797_5eed);
        let build = |mode, voxels: Vec<MaterialVoxel>| {
            VoxelCollisionScene::from_material_voxels_with_mesh_options(
                1.0,
                4,
                voxels,
                SurfaceMeshOptions {
                    mode,
                    ..SurfaceMeshOptions::default()
                },
            )
            .unwrap()
        };
        let terrain = |rng: &mut Rng| {
            (0..80)
                .map(|_| (rng.address(), 1 + rng.below(2) as u16))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .map(|(address, material_slot)| MaterialVoxel {
                    address,
                    material_slot,
                    state: 0,
                })
                .collect::<Vec<_>>()
        };
        let modes = [
            ("cubes", SurfaceMode::GreedyCubes),
            ("contoured", SurfaceMode::DualContouring),
            ("marched", SurfaceMode::MarchingCubes),
        ];
        let mut placed: Vec<Placed> = modes
            .iter()
            .map(|(id, mode)| Placed {
                id,
                scene: build(*mode, terrain(&mut rng)),
                transform: Transform::IDENTITY,
                present: true,
            })
            .collect();
        let materials: BTreeMap<_, _> = (1..=3).map(|slot| (slot, material(slot))).collect();
        // A mapping names every slot the scenes use.
        let remapped = VoxelMaterialSlotMapping {
            base: BTreeMap::from([(1, 1), (2, 3), (3, 3)]),
            directional: BTreeMap::new(),
        };
        let mut mapped = false;
        // A clone of the third scene, edited on its own and swapped in.
        let mut fork: Option<VoxelCollisionScene> = None;
        let mut origin = WorldOriginState::default();
        let mut projector = VoxelRenderProjector::new();
        let mut renderer = Renderer::default();
        let mut partial = 0;

        for step in 0..300 {
            let target = rng.below(3) as usize;
            let edits: Vec<_> = (0..=rng.below(4))
                .map(|_| {
                    let address = rng.address();
                    if rng.below(2) == 0 {
                        VoxelEdit::Clear { address }
                    } else {
                        VoxelEdit::Set {
                            address,
                            material_slot: 1 + rng.below(2) as u16,
                        }
                    }
                })
                .collect();
            let _ = VoxelEditService::apply(&mut placed[target].scene, &edits);
            if let Some(fork) = &mut fork {
                let address = rng.address();
                let _ = VoxelEditService::apply(
                    fork,
                    &[VoxelEdit::Set {
                        address,
                        material_slot: 1,
                    }],
                );
            }
            match rng.below(40) {
                0..=3 => {
                    placed[target].transform.translation = [rng.below(5) as f32, 0.0, 0.0];
                }
                4..=6 => mapped = !mapped,
                7..=9 => placed[2].present = !placed[2].present,
                // A replacement scene starts a new mesh state at revision zero.
                10 | 11 => {
                    let scene = &placed[1].scene;
                    let mut voxels = scene.material_voxels();
                    voxels.retain(|_| rng.below(4) != 0);
                    placed[1].scene = build(SurfaceMode::DualContouring, voxels);
                }
                12 => {
                    let scene = &mut placed[0].scene;
                    let target_origin = WorldOrigin::new([4 * rng.below(3) as i64, 0, 0]);
                    let request = WorldOriginRebaseRequest {
                        target_origin,
                        entities: Vec::new(),
                        exclude_outside_envelope: false,
                    };
                    let prepared = WorldOriginRebaseService.prepare(&origin, request).unwrap();
                    (*scene, _) = WorldOriginRebaseService
                        .commit(&mut origin, scene, &prepared)
                        .unwrap();
                }
                13 | 14 => match &mut fork {
                    None => fork = Some(placed[2].scene.clone()),
                    Some(fork) => std::mem::swap(fork, &mut placed[2].scene),
                },
                _ => {}
            }
            // Some steps let several revisions pass before projecting.
            if rng.below(5) == 0 {
                continue;
            }
            let instances: Vec<_> = placed
                .iter()
                .filter(|value| value.present)
                .map(|value| VoxelProjectionInstance {
                    instance_id: value.id.to_string(),
                    asset_id: format!("voxel-object/{}", value.id),
                    transform: value.transform,
                    scene: &value.scene,
                })
                .collect();
            let slots = if mapped {
                BTreeMap::from([("cubes".to_string(), remapped.clone())])
            } else {
                BTreeMap::new()
            };
            let update = projector
                .project_mapped_directional(&instances, &materials, &slots)
                .unwrap();
            let replaced = update
                .frame
                .ops
                .iter()
                .filter(|operation| matches!(operation, RenderDiff::ReplaceMeshPayload { .. }))
                .count();
            if replaced < update.readout.chunk_count {
                partial += 1;
            }
            renderer.apply(&update.frame);

            let mut attached = Renderer::default();
            attached.apply(
                &VoxelRenderProjector::new()
                    .project_mapped_directional(&instances, &materials, &slots)
                    .unwrap()
                    .frame,
            );
            let (incremental, fresh) = (renderer.by_label(), attached.by_label());
            let differing: Vec<_> = incremental
                .keys()
                .chain(fresh.keys())
                .filter(|label| incremental.get(*label) != fresh.get(*label))
                .collect();
            assert!(differing.is_empty(), "step {step}: {differing:?}");
            assert_eq!(renderer.materials, attached.materials, "step {step}");
        }
        // Most frames touch only some chunks.
        assert!(partial > 200, "{partial} partial frames");
    }
}

#[cfg(test)]
mod vertex_occlusion_tests {
    use super::*;
    use engine_spatial::{MaterialVoxel, SurfaceMeshOptions, SurfaceMode, VoxelCollisionScene};

    /// A greedy-cube scene with vertex occlusion carries one occlusion per
    /// vertex into its payload's colour alpha, flagged as such.
    #[test]
    fn a_greedy_scene_with_vertex_occlusion_publishes_occluded_colours() {
        let voxels = (0..4).flat_map(|x| {
            (0..4).map(move |z| MaterialVoxel {
                state: 0,
                address: [x, 0, z],
                material_slot: 1,
            })
        });
        let options = SurfaceMeshOptions {
            vertex_occlusion: 1.0,
            ..SurfaceMeshOptions::with_mode(SurfaceMode::GreedyCubes)
        };
        let scene =
            VoxelCollisionScene::from_material_voxels_with_mesh_options(1.0, 8, voxels, options)
                .unwrap();
        let chunk = scene.mesh_chunks().next().expect("one chunk");
        assert_eq!(
            chunk.occlusion.len(),
            chunk.positions.len() / 3,
            "one per vertex"
        );
        let payload = voxel_mesh_payload(chunk);
        assert!(payload.vertex_occlusion && !payload.layer_weights);
        let MeshPayloadSource::Inline { colors, .. } = &payload.source else {
            unreachable!()
        };
        assert_eq!(
            colors.as_ref().map(|colors| colors.len()),
            Some(chunk.occlusion.len() * 4),
            "the colours carry the occlusion"
        );
    }
}
