use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::Direction6;
use engine_spatial::{VoxelCollisionScene, VoxelMeshChunk, VoxelSurface};
use render_model::{
    wrap_by_period, CubeFaceRun, CubeFacesPayload, Geometry, Material, MaterialAlphaModeDescriptor,
    MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor, MeshBufferLayout,
    MeshDistanceField, MeshGroupDescriptor, MeshIndexWidth, MeshPayloadDescriptor,
    MeshPayloadSource, MeshProvenance, MeshStream, MeshTextureSpace, RenderDiff, RenderFrameDiff,
    RenderHandle, RenderLayer, RenderMaterialDescriptor, RenderMetadata, RenderNode, ShadowCasting,
    Transform, VoxelSurfaceAlphaModeDescriptor, CUBE_RELIEF_TAG, SCENE_OF_CUBES_TAG,
};
use svc_cube_faces::{CubeShape, PackedFace, FACE_INDICES};
use svc_mesh::texture_mapping::voxel_tile_offset;

use crate::cube_levels::{DrawnPieces, Piece, PieceCheck, SeamKind};
use crate::voxel_scatter::{scatter_changed, ScatterProjection, ScatterSnapshot};
use crate::{RenderHandleNamespace, StableHandleRegistry, VoxelScatterField, VoxelScatterReadout};

/// One voxel scene to project. `instance_id` is the retained key and must be
/// unique within a projection.
#[derive(Debug)]
pub struct VoxelProjectionInstance<'a> {
    pub instance_id: String,
    pub asset_id: String,
    pub transform: Transform,
    pub scene: &'a VoxelCollisionScene,
}

/// Draw an instance's distant chunks coarse: reconstructed ones from their
/// coarse meshes ([`VoxelCollisionScene::coarse_mesh_chunk`]), cubes from their
/// levels ([`VoxelCollisionScene::cube_levels`]). A scene that keeps the two
/// apart (`SurfaceMeshOptions::cubes_apart`) has one for each.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelLevelOfDetail {
    /// The viewer, in the instance's scene space.
    pub viewer: [f64; 3],
    /// A chunk farther than this from the viewer is drawn coarse. It switches
    /// to coarse at [`COARSE_HYSTERESIS`] times the distance and back within
    /// the distance, so a viewer at the boundary does not flip it. Each
    /// further level of cubes is drawn from twice the distance of the last.
    pub coarse_distance: f64,
    /// How far off a chunk of cubes has its relief at most: 0 for none.
    pub relief_distance: f64,
    /// What a narrow view sees larger. Cubes alone heed it.
    pub zoom: Option<Zoom>,
}

/// A view narrower than an ordinary one, which sees what it looks at as if
/// it were nearer: the levels there go by a longer distance, and those
/// around it stay as they are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom {
    /// The way it looks, of length 1.
    pub toward: [f64; 3],
    /// From there to its corners, in radians.
    pub half_angle: f64,
    /// How many times larger than an ordinary view it draws.
    pub times: f64,
}

impl VoxelLevelOfDetail {
    /// For a viewer nobody has seen yet, from whose place everything is far.
    pub const FAR: Self = Self {
        viewer: [f64::INFINITY; 3],
        coarse_distance: 1.0,
        relief_distance: 0.0,
        zoom: None,
    };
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

    /// The source slots of which a group may draw with another renderer slot
    /// than under `before`, or with one of `renewed`.
    fn changed_since(&self, before: &Self, renewed: &BTreeSet<u16>) -> BTreeSet<u16> {
        fn changed<'a, K: Ord>(
            before: &'a BTreeMap<K, u16>,
            now: &'a BTreeMap<K, u16>,
            renewed: &'a BTreeSet<u16>,
        ) -> impl Iterator<Item = &'a K> {
            let gone = before.keys().filter(|key| !now.contains_key(key));
            now.iter()
                .filter(|(key, slot)| before.get(key) != Some(slot) || renewed.contains(slot))
                .map(|(key, _)| key)
                .chain(gone)
        }
        // A slot without a mapping draws as its own.
        let own = renewed.iter().filter(|slot| !self.base.contains_key(slot));
        let faces = changed(&before.directional, &self.directional, renewed);
        changed(&before.base, &self.base, renewed)
            .chain(own)
            .chain(faces.map(|(slot, ..)| slot))
            .copied()
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ChunkSnapshot {
    content_hash: u64,
    field_hash: u64,
    translation: [f32; 3],
    closed_solid: bool,
    shadow_casting: ShadowCasting,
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
    /// Its root was said to be of a scene that draws far cubes wider, and of
    /// ones with relief.
    cubes: bool,
    relief: bool,
    chunks: BTreeMap<DrawnMesh, ChunkSnapshot>,
    /// Whole-cube `ShadowCasting::Only` siblings for level-0 chunks in relief
    /// scenes so shadows, indirect probes, and ray-tracing stay on whole cubes
    /// while view nodes swap whole-cube and relief meshes.
    shadow_chunks: BTreeMap<[i64; 3], ChunkSnapshot>,
    /// The reconstructed surfaces of a scene that keeps them apart from cubes
    /// ([`VoxelMeshChunk::smooth`]), fine or coarse.
    smooth_chunks: BTreeMap<[i64; 3], ChunkSnapshot>,
    /// Whether level-0 view chunks were last created with
    /// `ShadowCasting::ViewOnly` paired with `shadow_chunks`
    /// (`ShadowCasting::Only`).
    shadow_decoupled: bool,
    /// Whether this scene's non-`non_occluding` materials were all closed rigid
    /// opaque casters during the last projection.
    closed_solid: bool,
    /// The pieces a scene's cubes are drawn in while it has a level of
    /// detail.
    pieces: DrawnPieces,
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
        drawn: DrawnMesh,
    },
    /// Whole-cube shadow/probe caster sibling for a level-0 chunk whose view
    /// mesh may carry half-cube relief.
    ChunkShadow {
        instance: String,
        coord: [i64; 3],
    },
    /// A chunk's reconstructed surface beside its cubes.
    Smooth {
        instance: String,
        coord: [i64; 3],
    },
    /// A chunk's patch of one scatter (`voxel_scatter`).
    Scatter {
        instance: String,
        chunk: [i64; 3],
        scatter: usize,
    },
}

/// One mesh an instance is drawn with: a chunk, a section of a level, or the
/// seam on one side of either.
pub(crate) type DrawnMesh = (Piece, Option<Direction6>);

impl VoxelRenderKey {
    pub(crate) fn chunk(instance: &str, chunk: [i64; 3]) -> Self {
        Self::Chunk {
            instance: instance.to_owned(),
            drawn: ((0, chunk), None),
        }
    }

    pub(crate) fn smooth(instance: &str, coord: [i64; 3]) -> Self {
        Self::Smooth {
            instance: instance.to_owned(),
            coord,
        }
    }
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
    /// What the slot mapping draws otherwise than when the chunks were sent.
    remapped: Remapped<'a>,
    visit: ChunkVisit,
    coarse: CoarsePlan,
    /// Whether the scene keeps reconstructed surfaces apart from cubes: the
    /// coarse meshes are of those alone then.
    apart: bool,
}

/// Which chunks are sent again though their meshes are the ones sent.
enum Remapped<'a> {
    None,
    /// Those with a group that draws with another renderer slot than under
    /// the mapping `before`, or with one of `renewed`.
    Groups {
        before: VoxelMaterialSlotMapping,
        now: &'a VoxelMaterialSlotMapping,
        renewed: &'a BTreeSet<u16>,
        /// The source slots of such groups: few, where a scene has many
        /// groups to ask about.
        slots: BTreeSet<u16>,
    },
    All,
}

impl<'a> Remapped<'a> {
    fn of(
        before: &VoxelMaterialSlotMapping,
        now: &'a VoxelMaterialSlotMapping,
        renewed: &'a BTreeSet<u16>,
    ) -> Self {
        let slots = now.changed_since(before, renewed);
        if slots.is_empty() {
            return Self::None;
        }
        Self::Groups {
            before: before.clone(),
            now,
            renewed,
            slots,
        }
    }

    fn redraws(&self, chunk: &VoxelMeshChunk) -> bool {
        let Self::Groups {
            before,
            now,
            renewed,
            slots,
        } = self
        else {
            return matches!(self, Self::All);
        };
        chunk.groups.iter().any(|group| {
            let own = group.material_slot;
            slots.contains(&own) && {
                let slot = now.mapped_slot(own, group.state, group.direction);
                slot != before.mapped_slot(own, group.state, group.direction)
                    || renewed.contains(&slot.unwrap_or(own))
            }
        })
    }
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
    smooth_levels: BTreeMap<String, VoxelLevelOfDetail>,
    scatter_fields: BTreeMap<String, VoxelScatterField>,
    /// Instances drawn in a layer other than the scene's.
    layers: BTreeMap<String, RenderLayer>,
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
            smooth_levels: BTreeMap::new(),
            scatter_fields: BTreeMap::new(),
            layers: BTreeMap::new(),
        }
    }

    /// Draw `instance_id`'s distant chunks coarse from the next projection
    /// on, or every chunk at full resolution with `None`. In a scene that keeps
    /// them apart from reconstructed surfaces, its cubes.
    pub fn set_level_of_detail(&mut self, instance_id: &str, level: Option<VoxelLevelOfDetail>) {
        set_level(&mut self.levels, instance_id, level);
    }

    /// [`Self::set_level_of_detail`] for the reconstructed surfaces of a scene
    /// that keeps them apart from cubes.
    pub fn set_smooth_level_of_detail(
        &mut self,
        instance_id: &str,
        level: Option<VoxelLevelOfDetail>,
    ) {
        set_level(&mut self.smooth_levels, instance_id, level);
    }

    /// The level an instance's chunks are drawn from their coarse meshes by.
    fn chunk_level(
        &self,
        instance_id: &str,
        scene: &VoxelCollisionScene,
    ) -> Option<VoxelLevelOfDetail> {
        let levels = if scene.mesh_options().cubes_apart() {
            &self.smooth_levels
        } else {
            &self.levels
        };
        (levels.get(instance_id).copied()).filter(|_| scene.keeps_coarse_chunks())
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
    pub fn scatter_changed(&mut self, instances: &[VoxelProjectionInstance<'_>]) -> bool {
        let mut changed = false;
        for instance in instances {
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
            let coarse = drawn_coarse(&previous.coarse, &previous.pieces);
            if scatter_changed(
                &mut previous.scatter,
                instance.scene,
                self.scatter_fields.get(&instance.instance_id),
                &coarse,
            ) {
                changed = true;
                break;
            }
        }
        changed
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
    ///
    /// The pieces cubes are drawn in are chosen here, one scene's a call.
    pub fn level_of_detail_changed(&mut self, instances: &[VoxelProjectionInstance<'_>]) -> bool {
        let (mut chosen, mut changed) = (false, false);
        for instance in instances {
            let scene = instance.scene;
            let level = self.chunk_level(&instance.instance_id, scene);
            let piece_level = (self.levels.get(&instance.instance_id).copied())
                .filter(|_| scene.cube_levels().is_some());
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
            if scene.cube_levels().is_some() || previous.pieces.is_chosen() {
                let check = match &piece_level {
                    Some(level) => previous.pieces.check(scene, level, !chosen),
                    None if previous.pieces.is_chosen() => PieceCheck::Change,
                    None => PieceCheck::Stay,
                };
                chosen |= check == PieceCheck::Chosen;
                changed |= check == PieceCheck::Change;
            }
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
                changed = true;
                continue;
            }
            previous.unchanged_at = Some(at);
        }
        changed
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
    ) -> VoxelProjectionResult {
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
    ) -> VoxelProjectionResult {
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
    ) -> VoxelProjectionResult {
        let empty_mapping = VoxelMaterialSlotMapping::default();
        // A material that went is forgotten; a changed or added one is
        // defined below. A slot without a material draws with the renderer's
        // fallback.
        let material_removed = self
            .last_materials
            .keys()
            .any(|slot| !materials.contains_key(slot));
        // Chunks' tile coordinates start where their materials' tile repeats
        // allow (`tile_origin`): a material whose repeats changed redraws
        // the chunks that wear it.
        let periods: BTreeMap<u16, f64> = materials
            .iter()
            .filter_map(|(slot, material)| Some((*slot, material.voxel_tile_period()?)))
            .collect();
        let renewed: BTreeSet<u16> = self
            .last_materials
            .iter()
            .filter(|(slot, held)| held.voxel_tile_period() != periods.get(slot).copied())
            .map(|(slot, _)| *slot)
            .collect();

        // Plan every instance before any retained state changes.
        let mut plans = Vec::with_capacity(instances.len());
        for instance in instances_by_id(instances) {
            let mapping = material_slots.get(&instance.instance_id);
            let mapped = mapping.is_some();
            let slots = mapping.unwrap_or(&empty_mapping);
            let scene = instance.scene;
            let previous = self.continued(instance);
            let remapped = match previous {
                Some(previous) if previous.mapped != mapped => Remapped::All,
                Some(previous) if previous.material_slots != *slots || !renewed.is_empty() => {
                    Remapped::of(&previous.material_slots, slots, &renewed)
                }
                _ => Remapped::None,
            };
            let visit = match previous
                .filter(|_| matches!(remapped, Remapped::None))
                .and_then(|previous| scene.dirty_chunks_since(previous.mesh_state))
            {
                Some(dirty) if dirty.is_empty() => ChunkVisit::None,
                Some(dirty) => ChunkVisit::Dirty(dirty),
                None => ChunkVisit::All,
            };
            let coarse = plan_coarse(
                previous,
                scene,
                self.chunk_level(&instance.instance_id, scene),
                &visit,
            );
            plans.push(InstancePlan {
                instance,
                slots,
                mapped,
                remapped,
                visit,
                coarse,
                apart: scene.mesh_options().cubes_apart(),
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
                self.smooth_levels.remove(&instance_id);
                self.scatter_fields.remove(&instance_id);
                self.layers.remove(&instance_id);
            }
            let previous = self
                .last_instances
                .remove(&instance_id)
                .expect("retired voxel instance is retained");
            for drawn in previous.chunks.keys() {
                self.registry.remove(&VoxelRenderKey::Chunk {
                    instance: instance_id.clone(),
                    drawn: *drawn,
                });
            }
            for coord in previous.shadow_chunks.keys() {
                self.registry.remove(&VoxelRenderKey::ChunkShadow {
                    instance: instance_id.clone(),
                    coord: *coord,
                });
            }
            for coord in previous.smooth_chunks.keys() {
                let key = VoxelRenderKey::smooth(&instance_id, *coord);
                self.registry.remove(&key);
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

        let mut unbound_slots = BTreeMap::new();
        for plan in &mut plans {
            let instance = plan.instance;
            let scene = instance.scene;
            let root_key = VoxelRenderKey::Root(instance.instance_id.clone());
            let layer = self.layer_of(&instance.instance_id);
            let earlier = operations.len();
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
                    // Its materials may have become cubes since, or have been
                    // given relief.
                    let cubes = snapshot.cubes || scene.has_cube_levels();
                    let relief = snapshot.relief || scene.reliefs().is_some();
                    if (snapshot.cubes, snapshot.relief) != (cubes, relief) {
                        (snapshot.cubes, snapshot.relief) = (cubes, relief);
                        operations.push(RenderDiff::Update {
                            handle,
                            transform: None,
                            material: None,
                            visible: None,
                            metadata: Some(root_node(instance, layer).metadata),
                        });
                    }
                    if !matches!(plan.remapped, Remapped::None) {
                        snapshot.material_slots = plan.slots.clone();
                        snapshot.mapped = plan.mapped;
                    }
                    (snapshot, handle)
                }
                Entry::Vacant(entry) => {
                    let handle = self.registry.allocate(root_key);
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
                        cubes: scene.has_cube_levels(),
                        relief: scene.reliefs().is_some(),
                        chunks: BTreeMap::new(),
                        shadow_chunks: BTreeMap::new(),
                        smooth_chunks: BTreeMap::new(),
                        shadow_decoupled: false,
                        closed_solid: false,
                        pieces: DrawnPieces::default(),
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
            let level_changes: BTreeSet<_> = drawn.keys().chain(&dropped).copied().collect();
            for coord in &dropped {
                snapshot.coarse.remove(coord);
            }
            snapshot.coarse.extend(drawn);
            let coarse = &snapshot.coarse;
            let apart = plan.apart;
            // A chunk drawn coarse shows its coarse mesh.
            let drawn = |coord: [i64; 3]| {
                let coarse = coarse.get(&coord).filter(|_| !apart).map(Arc::as_ref);
                coarse.or_else(|| scene.mesh_chunk(coord))
            };
            // Of the two meshes of a chunk, those that show something.
            let drawn =
                |coord: [i64; 3]| drawn(coord).filter(|chunk| !apart || !chunk.groups.is_empty());
            let smooth = |coord: [i64; 3]| {
                let chunk = scene.mesh_chunk(coord).filter(|_| apart)?;
                let mesh = coarse.get(&coord).or(chunk.smooth.as_ref())?;
                (!mesh.groups.is_empty()).then_some(&**mesh)
            };
            let non_occluding = &scene.mesh_options().non_occluding;
            let closed_solid =
                scene_closed_solid(materials, plan.slots, plan.mapped, non_occluding);
            let closed_mode_changed = snapshot.closed_solid != closed_solid;
            snapshot.closed_solid = closed_solid;
            let mut chunks = ChunkProjection {
                registry: &mut self.registry,
                operations: &mut operations,
                instance_id: &instance.instance_id,
                root,
                retained: &mut snapshot.chunks,
                shadow_retained: &mut snapshot.shadow_chunks,
                smooth_retained: &mut snapshot.smooth_chunks,
                slots: plan.slots,
                periods: &periods,
                remapped: &plan.remapped,
                mapped: plan.mapped,
                closed_solid,
                non_occluding,
                visited: 0,
                published: 0,
                unbound: BTreeSet::new(),
            };
            if apart || !chunks.smooth_retained.is_empty() {
                let coords: BTreeSet<_> = match &plan.visit {
                    ChunkVisit::None => level_changes.clone(),
                    ChunkVisit::Dirty(dirty) => {
                        level_changes.iter().chain(dirty).copied().collect()
                    }
                    ChunkVisit::All => (chunks.smooth_retained.keys().copied())
                        .chain(scene.mesh_chunks().map(|chunk| chunk.chunk))
                        .collect(),
                };
                let meshes: Vec<_> = (coords.into_iter())
                    .map(|coord| (coord, smooth(coord)))
                    .collect();
                let payloads = chunks.smooth_payloads(&meshes);
                for ((coord, mesh), payload) in meshes.into_iter().zip(payloads) {
                    chunks.project_smooth(coord, mesh, payload);
                }
            }
            // Cubes with a level of detail are drawn in the pieces chosen for
            // them, whichever of the scene's chunks changed.
            let pieces = &mut snapshot.pieces;
            let decouple = scene.reliefs().is_some();
            let shadow_mode_changed = snapshot.shadow_decoupled != decouple;
            let mut recreated_level0 = Vec::new();
            if shadow_mode_changed {
                // Existing level-0 view nodes carry the old `ShadowCasting`
                // policy; recreate them under the new policy.
                recreated_level0 = chunks
                    .retained
                    .keys()
                    .copied()
                    .filter(|((piece_level, _), _)| *piece_level == 0)
                    .collect();
                for &drawn in &recreated_level0 {
                    chunks.project_mesh(drawn, None);
                }
                if !decouple {
                    let shadows: Vec<_> = chunks.shadow_retained.keys().copied().collect();
                    for coord in shadows {
                        chunks.project_shadow_chunk(coord, None);
                    }
                }
                snapshot.shadow_decoupled = decouple;
            }
            let level = self
                .levels
                .get(&instance.instance_id)
                .filter(|_| scene.cube_levels().is_some());
            let mut visit = &plan.visit;
            if let Some(level) = level {
                visit = &ChunkVisit::None;
                let every_mesh = !matches!(plan.remapped, Remapped::None)
                    || !pieces.is_chosen()
                    || shadow_mode_changed
                    || closed_mode_changed;
                let first = chunks.operations.len();
                let changes = pieces.update(scene, level);
                let coarse = (changes.refined.iter())
                    .filter_map(|piece| chunks.handle_of((*piece, None)))
                    .collect();
                let mut changed: BTreeSet<DrawnMesh> = changes
                    .pieces
                    .iter()
                    .map(|piece| (*piece, None))
                    .chain(
                        changes
                            .seams
                            .iter()
                            .map(|(piece, side)| (*piece, Some(*side))),
                    )
                    .collect();
                if every_mesh {
                    changed.extend(chunks.retained.keys());
                    changed.extend(recreated_level0);
                }
                for drawn in changed {
                    let (mesh, view_shadow) = match drawn {
                        (piece, None) => (
                            pieces.mesh(piece),
                            if decouple && piece.0 == 0 {
                                ShadowCasting::ViewOnly
                            } else {
                                ShadowCasting::Cast
                            },
                        ),
                        (piece, Some(side)) => match pieces.seam_entry((piece, side)) {
                            Some(seam) => (
                                Some(&seam.mesh),
                                if decouple && seam.kind == SeamKind::Relief {
                                    ShadowCasting::ViewOnly
                                } else {
                                    ShadowCasting::Cast
                                },
                            ),
                            None => (None, ShadowCasting::Cast),
                        },
                    };
                    chunks.project_mesh_with_shadow(drawn, mesh, view_shadow);
                    if decouple && drawn.0 .0 == 0 && drawn.1.is_none() {
                        let coord = drawn.0 .1;
                        let plain = mesh.and_then(|_| scene.mesh_chunk(coord));
                        chunks.project_shadow_chunk(coord, plain);
                    }
                }
                if changes.detail_alone && !every_mesh {
                    chunks.keep_light(first, coarse);
                }
            } else {
                if pieces.is_chosen() {
                    *pieces = DrawnPieces::default();
                    let far: Vec<_> = chunks.retained.keys().copied().collect();
                    for drawn in far {
                        if drawn.0 .0 > 0 || drawn.1.is_some() {
                            chunks.project_mesh(drawn, None);
                        }
                    }
                    visit = &ChunkVisit::All;
                } else if shadow_mode_changed || closed_mode_changed {
                    visit = &ChunkVisit::All;
                }
            }
            let project_plain = |chunks: &mut ChunkProjection<'_>, coord: [i64; 3], mesh| {
                if decouple {
                    chunks.project_mesh_with_shadow(
                        ((0, coord), None),
                        mesh,
                        ShadowCasting::ViewOnly,
                    );
                    let plain = mesh.and_then(|_| scene.mesh_chunk(coord));
                    chunks.project_shadow_chunk(coord, plain);
                } else {
                    chunks.project(coord, mesh);
                }
            };
            let mut level_changes = if apart {
                BTreeSet::new()
            } else {
                level_changes
            };
            match visit {
                ChunkVisit::None => {}
                ChunkVisit::Dirty(coords) => {
                    for coord in coords {
                        level_changes.remove(coord);
                        project_plain(&mut chunks, *coord, drawn(*coord));
                    }
                }
                ChunkVisit::All => {
                    level_changes.clear();
                    let gone: Vec<_> = chunks
                        .retained
                        .keys()
                        .map(|((_, coord), _)| *coord)
                        .filter(|coord| scene.mesh_chunk(*coord).is_none())
                        .collect();
                    for coord in gone {
                        project_plain(&mut chunks, coord, None);
                    }
                    for chunk in scene.mesh_chunks() {
                        project_plain(&mut chunks, chunk.chunk, drawn(chunk.chunk));
                    }
                }
            }
            for coord in level_changes {
                project_plain(&mut chunks, coord, drawn(coord));
            }
            if !chunks.unbound.is_empty() {
                unbound_slots.insert(
                    instance.instance_id.clone(),
                    std::mem::take(&mut chunks.unbound),
                );
            }
            snapshot.last_projection = VoxelInstanceProjectionReadout {
                compared_every_chunk: every_chunk || matches!(visit, ChunkVisit::All),
                visited_chunks: chunks.visited,
                published_meshes: chunks.published,
                coarse_planned: planned,
                scatter_microseconds: 0,
            };
            let started = std::time::Instant::now();
            let as_before = operations.len() == earlier;
            ScatterProjection {
                registry: &mut self.registry,
                instance_id: &instance.instance_id,
                snapshot: &mut snapshot.scatter,
                operations: &mut operations,
            }
            .project(
                scene,
                self.scatter_fields.get(&instance.instance_id),
                &drawn_coarse(&snapshot.coarse, &snapshot.pieces),
                as_before,
            );
            snapshot.last_projection.scatter_microseconds =
                started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
            snapshot.mesh_state = scene.mesh_state();
            snapshot.source_revision = scene.source_revision().raw();
        }

        let frame = RenderFrameDiff { ops: operations };
        VoxelProjectionResult {
            readout: VoxelProjectionReadout {
                instance_count: self.last_instances.len(),
                chunk_count: self
                    .last_instances
                    .values()
                    .map(|value| value.chunks.len() + value.smooth_chunks.len())
                    .sum(),
                source_revisions: self
                    .last_instances
                    .iter()
                    .map(|(id, value)| (id.clone(), value.source_revision))
                    .collect(),
                unbound_slots,
            },
            frame,
        }
    }

    /// How many of an instance's projected chunks are drawn coarse.
    pub fn coarse_chunk_count(&self, instance_id: &str) -> usize {
        self.last_instances.get(instance_id).map_or(0, |instance| {
            instance.coarse.len() + instance.pieces.section_count()
        })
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
        self.registry
            .handle_of(&VoxelRenderKey::chunk(instance_id, chunk))
    }

    /// The node of a chunk's reconstructed surface, where that is apart from
    /// its cubes.
    pub fn smooth_handle(&self, instance_id: &str, chunk: [i64; 3]) -> Option<RenderHandle> {
        self.registry
            .handle_of(&VoxelRenderKey::smooth(instance_id, chunk))
    }
}

fn set_level(
    levels: &mut BTreeMap<String, VoxelLevelOfDetail>,
    instance_id: &str,
    level: Option<VoxelLevelOfDetail>,
) {
    match level {
        Some(level) => {
            levels.insert(instance_id.to_owned(), level);
        }
        None => {
            levels.remove(instance_id);
        }
    }
}

/// Whether a chunk is drawn otherwise than from its own mesh: its
/// reconstructed surface, where it has one beside its cubes.
fn drawn_coarse<'a>(
    coarse: &'a BTreeMap<[i64; 3], Arc<VoxelMeshChunk>>,
    pieces: &'a DrawnPieces,
) -> impl Fn(&VoxelMeshChunk) -> bool + 'a {
    |chunk| {
        coarse.contains_key(&chunk.chunk)
            || chunk.smooth.is_none()
                && pieces.is_chosen()
                && pieces.mesh((0, chunk.chunk)).is_none()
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
    retained: &'a mut BTreeMap<DrawnMesh, ChunkSnapshot>,
    shadow_retained: &'a mut BTreeMap<[i64; 3], ChunkSnapshot>,
    smooth_retained: &'a mut BTreeMap<[i64; 3], ChunkSnapshot>,
    slots: &'a VoxelMaterialSlotMapping,
    /// Each renderer slot's tile repeat (`voxel_tile_period`).
    periods: &'a BTreeMap<u16, f64>,
    remapped: &'a Remapped<'a>,
    /// Whether the instance is mapped: only a mapped instance's slots can
    /// be unbound.
    mapped: bool,
    closed_solid: bool,
    non_occluding: &'a BTreeSet<u16>,
    /// Chunks projected so far, and the meshes sent for them.
    visited: u64,
    published: u64,
    /// Source slots the sent meshes' groups use with no renderer slot
    /// mapped, found where each group's slot is looked up.
    unbound: BTreeSet<u16>,
}

/// A mesh's payload, and its groups' source slots that no renderer slot is
/// mapped to.
struct SentPayload {
    payload: MeshPayloadDescriptor,
    unbound: BTreeSet<u16>,
}

/// Whether `chunk` is sent to a node that was as `previous`, or to a new one.
fn is_sent(
    previous: Option<&ChunkSnapshot>,
    chunk: &VoxelMeshChunk,
    closed_solid: bool,
    remapped: &Remapped<'_>,
) -> bool {
    previous.is_none_or(|previous| {
        previous.content_hash != chunk.content_hash
            || previous.closed_solid != closed_solid
            || remapped.redraws(chunk)
    })
}

impl ChunkProjection<'_> {
    fn handle_of(&self, drawn: DrawnMesh) -> Option<RenderHandle> {
        self.registry.handle_of(&VoxelRenderKey::Chunk {
            instance: self.instance_id.to_string(),
            drawn,
        })
    }

    /// The operations from the `first` on draw what was drawn at other
    /// levels of detail, and finer than `coarse`.
    fn keep_light(&mut self, first: usize, coarse: Vec<RenderHandle>) {
        let handles: Vec<_> = (self.operations[first..].iter())
            .filter_map(|operation| match operation {
                RenderDiff::Create { handle, .. }
                | RenderDiff::Destroy { handle }
                | RenderDiff::ReplaceMeshPayload { handle, .. } => Some(*handle),
                _ => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !handles.is_empty() {
            let change = RenderDiff::ChangeDetail { handles, coarse };
            self.operations.insert(first, change);
        }
    }

    /// Bring one chunk to the scene's mesh: create, replace, move or destroy.
    fn project(&mut self, coord: [i64; 3], chunk: Option<&VoxelMeshChunk>) {
        self.project_mesh(((0, coord), None), chunk);
    }

    fn project_mesh(&mut self, drawn: DrawnMesh, chunk: Option<&VoxelMeshChunk>) {
        self.project_mesh_with_shadow(drawn, chunk, ShadowCasting::Cast);
    }

    fn project_mesh_with_shadow(
        &mut self,
        drawn: DrawnMesh,
        chunk: Option<&VoxelMeshChunk>,
        shadow_casting: ShadowCasting,
    ) {
        self.visited += 1;
        let key = VoxelRenderKey::Chunk {
            instance: self.instance_id.to_string(),
            drawn,
        };
        // Single-sided LOD skirt seams are open strips, not closed volumes.
        let closed = self.closed_solid && drawn.1.is_none();
        let previous = self.retained.remove(&drawn);
        let node = (key, drawn, shadow_casting);
        if let Some(now) = self.bring(node, previous, chunk, closed, None) {
            self.retained.insert(drawn, now);
        }
    }

    fn project_shadow_chunk(&mut self, coord: [i64; 3], chunk: Option<&VoxelMeshChunk>) {
        let key = VoxelRenderKey::ChunkShadow {
            instance: self.instance_id.to_string(),
            coord,
        };
        let previous = self.shadow_retained.remove(&coord);
        let node = (key, ((0, coord), None), ShadowCasting::Only);
        if let Some(now) = self.bring(node, previous, chunk, self.closed_solid, None) {
            self.shadow_retained.insert(coord, now);
        }
    }

    /// The payloads of those reconstructed surfaces that [`Self::bring`] will
    /// send. A chunk's tiles take some tenths of a millisecond to place, and
    /// dozens of chunks come at once.
    fn smooth_payloads(
        &self,
        meshes: &[([i64; 3], Option<&VoxelMeshChunk>)],
    ) -> Vec<Option<SentPayload>> {
        let (retained, remapped) = (&*self.smooth_retained, self.remapped);
        let (slots, periods, non_occluding) = (self.slots, self.periods, self.non_occluding);
        let sent = |(coord, mesh): &([i64; 3], Option<&VoxelMeshChunk>)| {
            let previous = retained.get(coord);
            mesh.is_some_and(|mesh| is_sent(previous, mesh, false, remapped))
        };
        let helpers = meshes.iter().filter(|mesh| sent(mesh)).count();
        core_threads::share(helpers.saturating_sub(1), meshes, |mesh| {
            let chunk = mesh.1.filter(|_| sent(mesh))?;
            let mut unbound = BTreeSet::new();
            let payload = voxel_mesh_payload_with_material_slots(
                chunk,
                slots,
                periods,
                false,
                non_occluding,
                Some(&mut unbound),
            );
            Some(SentPayload { payload, unbound })
        })
    }

    /// Bring a chunk's reconstructed surface to what is drawn of it beside its
    /// cubes, with its payload if one is sent.
    fn project_smooth(
        &mut self,
        coord: [i64; 3],
        chunk: Option<&VoxelMeshChunk>,
        payload: Option<SentPayload>,
    ) {
        self.visited += 1;
        let key = VoxelRenderKey::smooth(self.instance_id, coord);
        let previous = self.smooth_retained.remove(&coord);
        let node = (key, ((0, coord), None), ShadowCasting::Cast);
        if let Some(now) = self.bring(node, previous, chunk, false, payload) {
            self.smooth_retained.insert(coord, now);
        }
    }

    /// Bring one node from what it was to `chunk`: create, replace, move or
    /// destroy. Returns what it is now.
    fn bring(
        &mut self,
        (key, drawn, shadow_casting): (VoxelRenderKey, DrawnMesh, ShadowCasting),
        mut previous: Option<ChunkSnapshot>,
        chunk: Option<&VoxelMeshChunk>,
        closed_solid: bool,
        payload: Option<SentPayload>,
    ) -> Option<ChunkSnapshot> {
        // One that casts otherwise is made anew.
        let stays = chunk.is_some()
            && previous.is_none_or(|previous| previous.shadow_casting == shadow_casting);
        if !stays && previous.take().is_some() {
            let handle = self
                .registry
                .remove(&key)
                .expect("retained voxel chunk has a render handle");
            self.operations.push(RenderDiff::Destroy { handle });
        }
        let chunk = chunk?;
        let now = ChunkSnapshot {
            content_hash: chunk.content_hash,
            field_hash: chunk.field_hash,
            translation: chunk.translation,
            closed_solid,
            shadow_casting,
        };
        let handle = match previous {
            Some(_) => self
                .registry
                .handle_of(&key)
                .expect("retained voxel chunk has a render handle"),
            None => {
                let is_smooth = matches!(key, VoxelRenderKey::Smooth { .. });
                let handle = self.registry.allocate(key);
                let mut node = chunk_node(self.instance_id, drawn, chunk);
                if let Some(label) = node.metadata.label.as_mut().filter(|_| is_smooth) {
                    label.push_str(" smooth");
                }
                node.shadow_casting = shadow_casting;
                self.operations.push(RenderDiff::Create {
                    handle,
                    parent: Some(self.root),
                    node,
                });
                handle
            }
        };
        // A caster alone is its view node's twin, which counts for both.
        let is_twin = shadow_casting == ShadowCasting::Only;
        if is_sent(previous.as_ref(), chunk, closed_solid, self.remapped) {
            self.published += u64::from(!is_twin);
            let SentPayload { payload, unbound } = payload.unwrap_or_else(|| {
                let mut unbound = BTreeSet::new();
                let payload = voxel_mesh_payload_with_material_slots(
                    chunk,
                    self.slots,
                    self.periods,
                    closed_solid,
                    self.non_occluding,
                    Some(&mut unbound),
                );
                SentPayload { payload, unbound }
            });
            if self.mapped && !is_twin {
                self.unbound.extend(unbound);
            }
            self.operations
                .push(RenderDiff::ReplaceMeshPayload { handle, payload });
        } else if !is_twin
            && previous.is_some_and(|previous| previous.field_hash != chunk.field_hash)
        {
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
        Some(now)
    }
}

/// Checks that every group of an instance's chunks resolves to a defined
/// material: through the instance's mapping when it has one.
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
    level: Option<VoxelLevelOfDetail>,
    visit: &ChunkVisit,
) -> CoarsePlan {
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
    let mut tags = vec![
        format!("voxel-asset:{}", instance.asset_id),
        "voxel-instance".to_string(),
        format!("voxel-instance:{}", instance.instance_id),
    ];
    if instance.scene.has_cube_levels() {
        tags.push(SCENE_OF_CUBES_TAG.to_string());
    }
    if instance.scene.reliefs().is_some() {
        tags.push(CUBE_RELIEF_TAG.to_string());
    }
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
            tags,
            label: Some(instance.instance_id.clone()),
        },
        in_place_of: None,
    }
}

fn chunk_node(
    instance_id: &str,
    ((level, [x, y, z]), side): DrawnMesh,
    chunk: &VoxelMeshChunk,
) -> RenderNode {
    let mut label = format!("{instance_id} [{x}, {y}, {z}]");
    if level > 0 {
        label += &format!(" level {level}");
    }
    if let Some(side) = side {
        label += &format!(" seam {side:?}");
    }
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
            label: Some(label),
        },
        in_place_of: None,
    }
}

pub fn voxel_mesh_payload(chunk: &VoxelMeshChunk) -> MeshPayloadDescriptor {
    voxel_mesh_payload_with_material_slots(
        chunk,
        &VoxelMaterialSlotMapping::default(),
        &BTreeMap::new(),
        false,
        &BTreeSet::new(),
        None,
    )
}

/// Whether `material` is a closed rigid opaque shadow caster whose voxels
/// keep adjacent opaque faces sealed when meshed as occluding.
fn is_closed_opaque_material(material: &RenderMaterialDescriptor) -> bool {
    material.alpha_mode == MaterialAlphaModeDescriptor::Opaque
        && !material.double_sided
        && material.wind.is_none()
        && material.shader.is_none()
        && material.color[3] >= 1.0
        && material
            .voxel_surface
            .as_ref()
            .is_none_or(|surface| surface.alpha_mode == VoxelSurfaceAlphaModeDescriptor::Opaque)
}

/// Whether every occluding material slot in this voxel scene resolves to a
/// closed rigid opaque caster, so adjacent chunks share no un-emitted seam
/// against a masked, blended, double-sided, swaying or custom-shader cell.
fn scene_closed_solid(
    materials: &BTreeMap<u16, RenderMaterialDescriptor>,
    slots: &VoxelMaterialSlotMapping,
    mapped: bool,
    non_occluding: &BTreeSet<u16>,
) -> bool {
    if !mapped {
        return materials.iter().all(|(slot, material)| {
            non_occluding.contains(slot) || is_closed_opaque_material(material)
        });
    }
    let base_ok = slots.base.iter().all(|(source, renderer)| {
        non_occluding.contains(source)
            || materials
                .get(renderer)
                .is_none_or(is_closed_opaque_material)
    });
    let dir_ok = slots.directional.iter().all(|((source, _, _), renderer)| {
        non_occluding.contains(source)
            || materials
                .get(renderer)
                .is_none_or(is_closed_opaque_material)
    });
    base_ok && dir_ok
}

/// Drawn material slots whose every contributing group came from a
/// `non_occluding` source slot.
pub(crate) fn drawn_non_occluding_slots(
    source_and_drawn: impl IntoIterator<Item = (u16, u16)>,
    non_occluding: &BTreeSet<u16>,
) -> Vec<u16> {
    if non_occluding.is_empty() {
        return Vec::new();
    }
    let mut occluding = BTreeSet::new();
    let mut see_through = BTreeSet::new();
    for (source, drawn) in source_and_drawn {
        if non_occluding.contains(&source) {
            see_through.insert(drawn);
        } else {
            occluding.insert(drawn);
        }
    }
    see_through.difference(&occluding).copied().collect()
}

/// A chunk's payload, its groups drawn with their renderer slots. A group
/// whose slot `material_slots` does not map draws as its own slot, and the
/// slot goes into `unbound` when given.
fn voxel_mesh_payload_with_material_slots(
    chunk: &VoxelMeshChunk,
    material_slots: &VoxelMaterialSlotMapping,
    periods: &BTreeMap<u16, f64>,
    closed_solid: bool,
    non_occluding: &BTreeSet<u16>,
    mut unbound: Option<&mut BTreeSet<u16>>,
) -> MeshPayloadDescriptor {
    // Vertex occlusion is the chunk's vertex colours; the terrain layer
    // weights are their own stream.
    let layered = !chunk.layer_weights.is_empty();
    let groups = chunk.groups.iter().map(|group| TiledGroup {
        slot: material_slots.renderer_slot(group.material_slot, group.state, group.direction),
        state: group.state,
        direction: group.direction,
        start: group.start,
        count: group.count,
    });
    let non_occluding_slots = if closed_solid {
        drawn_non_occluding_slots(
            chunk.groups.iter().map(|group| {
                (
                    group.material_slot,
                    material_slots.renderer_slot(group.material_slot, group.state, group.direction),
                )
            }),
            non_occluding,
        )
    } else {
        Vec::new()
    };
    let origin = chunk.origin_voxel;
    let (source, occluded) = match &chunk.surface {
        VoxelSurface::Cubes { faces, shape } => (
            cube_faces_source(faces.clone(), *shape, groups, origin, periods),
            shape.corner_light.is_some(),
        ),
        VoxelSurface::Triangles(triangles) => {
            let occluded = !triangles.occlusion.is_empty();
            let uvs = placed_tile_coordinates(
                triangles.tile_coordinates.clone().into(),
                &triangles.indices,
                groups,
                origin,
                periods,
            );
            let source = MeshPayloadSource::Inline {
                positions: triangles.positions.clone().into(),
                normals: triangles.normals.clone().into(),
                uvs: Some(uvs),
                colors: occluded.then(|| triangles.occlusion.clone().into()),
                indices: triangles.indices.clone().into(),
            };
            (source, occluded)
        }
    };
    MeshPayloadDescriptor {
        layout: MeshBufferLayout {
            vertex_count: chunk.vertices,
            index_count: chunk.index_count(),
            index_width: MeshIndexWidth::U32,
            attributes: voxel_attributes(occluded),
        },
        groups: draw_groups(chunk.groups.iter().map(|group| {
            MeshGroupDescriptor {
                material_slot: material_slots
                    .mapped_slot(group.material_slot, group.state, group.direction)
                    .unwrap_or_else(|| {
                        if let Some(unbound) = unbound.as_deref_mut() {
                            unbound.insert(group.material_slot);
                        }
                        group.material_slot
                    }),
                start: group.start,
                count: group.count,
            }
        })),
        bounds: MeshBoundsDescriptor {
            min: chunk.bounds_min,
            max: chunk.bounds_max,
        },
        source,
        provenance: MeshProvenance::VoxelChunk,
        layer_weights: layered.then(|| chunk.layer_weights.clone().into()),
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
        water_bed: None,
        closed_solid: (closed_solid && matches!(chunk.surface, VoxelSurface::Cubes { .. }))
            .then_some(non_occluding_slots),
    }
}

/// The attributes of a voxel mesh. Cube faces carry face tile coordinates and
/// reconstructed surfaces box-projected ones, so every one has uvs; its
/// colours are its occlusion alone.
pub(crate) fn voxel_attributes(occluded: bool) -> Vec<MeshAttribute> {
    [
        (MeshAttributeName::Position, 3),
        (MeshAttributeName::Normal, 3),
        (MeshAttributeName::Uv, 2),
    ]
    .into_iter()
    .chain(occluded.then_some((MeshAttributeName::Color, 1)))
    .map(|(name, components)| MeshAttribute {
        name,
        components,
        kind: MeshAttributeKind::F32,
    })
    .collect()
}

/// The faces of one mesh group, for placing their tiles.
pub(crate) struct TiledGroup {
    /// The renderer slot the group draws with.
    pub slot: u16,
    pub state: u16,
    pub direction: Option<Direction6>,
    /// Its indices.
    pub start: u32,
    pub count: u32,
}

/// Where the tiles of a voxel mesh's groups in `slot` start: `origin`, the
/// mesh's origin voxel, moved back by whole repeats of their material's
/// tiles, which `periods` has by renderer slot. Far from the world origin
/// absolute cells are too large for f32 to place a texel (it steps 0.0078
/// cells at 110 km); the moved origin is below one repeat, so the pattern is
/// the same, runs on across chunks whose origins moved by other whole
/// repeats, and resolves as finely as at the origin. A material without a
/// period keeps absolute cells.
fn tile_origin(slot: u16, origin: [i64; 3], periods: &BTreeMap<u16, f64>) -> [f64; 3] {
    let origin = origin.map(|cell| cell as f64);
    periods.get(&slot).map_or(origin, |period| {
        origin.map(|cell| wrap_by_period(cell, *period))
    })
}

/// `relative` tile coordinates with each group's offset of its origin added
/// ([`tile_origin`], `voxel_tile_offset`). A reconstructed surface has none
/// to add, and keeps the stream it came with.
pub(crate) fn placed_tile_coordinates(
    relative: MeshStream<f32>,
    indices: &[u32],
    groups: impl IntoIterator<Item = TiledGroup>,
    origin: [i64; 3],
    periods: &BTreeMap<u16, f64>,
) -> MeshStream<f32> {
    let offsets = |group: TiledGroup| {
        let start = tile_origin(group.slot, origin, periods);
        let offset = voxel_tile_offset(group.direction?, group.state, start);
        Some((group, offset))
    };
    let groups: Vec<_> = groups.into_iter().filter_map(offsets).collect();
    if groups.iter().all(|(_, offset)| *offset == [0.0; 2]) {
        return relative;
    }
    let (from, _) = relative.as_chunks::<2>();
    let mut drawn = from.to_vec();
    let mut placed = vec![false; from.len()];
    for (group, offset) in groups {
        for &index in &indices[group.start as usize..][..group.count as usize] {
            let vertex = index as usize;
            if !std::mem::replace(&mut placed[vertex], true) {
                let [u, v] = from[vertex].map(f64::from);
                drawn[vertex] = [(u + offset[0]) as f32, (v + offset[1]) as f32];
            }
        }
    }
    drawn.into_flattened().into()
}

/// A mesh of cubes with its groups' tiles placed ([`tile_origin`]). It shares
/// the faces with whoever keeps them.
pub(crate) fn cube_faces_source(
    faces: Arc<Vec<PackedFace>>,
    shape: CubeShape,
    groups: impl IntoIterator<Item = TiledGroup>,
    origin: [i64; 3],
    periods: &BTreeMap<u16, f64>,
) -> MeshPayloadSource {
    let mut runs: Vec<CubeFaceRun> = Vec::new();
    for group in groups {
        let faces = group.count / FACE_INDICES as u32;
        let tile_origin = tile_origin(group.slot, origin, periods);
        match runs.last_mut() {
            Some(last) if last.tile_origin == tile_origin => last.faces += faces,
            _ => runs.push(CubeFaceRun { faces, tile_origin }),
        }
    }
    MeshPayloadSource::CubeFaces(Box::new(CubeFacesPayload {
        faces: faces.into(),
        shape,
        runs,
    }))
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
    /// For each mapped instance whose meshes this projection sent, the
    /// source slots their groups use with no renderer slot mapped. Each
    /// draws with the renderer slot of the same number.
    pub unbound_slots: BTreeMap<String, BTreeSet<u16>>,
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
        let payload = voxel_mesh_payload_with_material_slots(
            chunk,
            &mapping,
            &BTreeMap::new(),
            false,
            &BTreeSet::new(),
            None,
        );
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
        let triangles = chunk.triangles();
        let vertex = triangles.indices[chunk.groups[rotated].start as usize] as usize;
        assert_eq!(triangles.normals[vertex * 3..][..3], [1.0, 0.0, 0.0]);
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
        let payload = voxel_mesh_payload_with_material_slots(
            chunk,
            &mapping,
            &BTreeMap::new(),
            false,
            &BTreeSet::new(),
            None,
        );
        assert_eq!(
            payload.groups,
            [MeshGroupDescriptor {
                material_slot: 10,
                start: 0,
                count: chunk.index_count(),
            }]
        );
    }

    fn material(slot: u16) -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            color: [0.4, 0.5, 0.6, 1.0],
            alpha_mode: Default::default(),
            ..RenderMaterialDescriptor::plain(voxel_material_id(slot))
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
                    texture_identity: "0".repeat(64),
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
            let slots = VoxelMaterialSlotMapping::default();
            let payload = voxel_mesh_payload_with_material_slots(
                chunk,
                &slots,
                &periods,
                false,
                &BTreeSet::new(),
                None,
            );
            let MeshPayloadSource::CubeFaces(cubes) = payload.source else {
                panic!("a chunk of cubes is drawn from its faces");
            };
            let drawn: Vec<_> = cubes.vertices().flatten().map(|at| at.tile).collect();
            let triangles = chunk.triangles();
            let origin = chunk.origin_voxel.map(|cell| cell as f64);
            for group in chunk.groups.iter() {
                let offset = voxel_tile_offset(group.direction.unwrap(), group.state, origin);
                for &index in &triangles.indices[group.start as usize..][..group.count as usize] {
                    for (axis, offset) in offset.iter().enumerate() {
                        let at = index as usize;
                        let relative = triangles.tile_coordinates[at * 2 + axis];
                        let absolute = f64::from(relative) + offset;
                        let kept = f64::from(drawn[at][axis]);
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
            let projected = projector.project(&instances, &materials);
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
                                true,
                                &BTreeSet::new(),
                                None,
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
                                    &BTreeMap::new(),
                                    true,
                                    &BTreeSet::new(),
                                    None,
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
                relief_distance: 0.0,
                zoom: None,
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
        projector.project(&instances(&scene), &materials);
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
        projector.project(&instances(&scene), &materials);
        // Chunk 2's coarse mesh is built off the edit: it is drawn from its
        // mesh meanwhile, and nothing else changes level.
        assert_eq!(projector.coarse_chunk_count("land"), 0);
        assert!(!projector.level_of_detail_changed(&instances(&scene)));
        DeferredChunkRebuild::coarse(&mut scene)
            .unwrap()
            .install(&mut scene)
            .unwrap();
        assert!(projector.level_of_detail_changed(&instances(&scene)));
        projector.project(&instances(&scene), &materials);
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
                relief_distance: 0.0,
                zoom: None,
            }),
        );
        fine.project(&land(&plain), &BTreeMap::from([(1, material(1))]));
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
                relief_distance: 0.0,
                zoom: None,
            })
        };
        projector.set_level_of_detail("land", at(0.0));
        // Chunk 1 is 8 away; chunks 2 and 3 are beyond 10 × 1.1.
        let first = projector.project(&instances, &materials);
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
        let farther = projector.project(&instances, &materials);
        assert_eq!(
            replaced(&projector, &scene, &farther.frame),
            BTreeMap::from([(1, true)])
        );

        // Back within the distance, chunk 1 is drawn fine again.
        projector.set_level_of_detail("land", at(-1.0));
        let nearer = projector.project(&instances, &materials);
        assert_eq!(
            replaced(&projector, &scene, &nearer.frame),
            BTreeMap::from([(1, false)])
        );

        // Without a level of detail every chunk is drawn fine.
        projector.set_level_of_detail("land", None);
        assert!(projector.level_of_detail_changed(&instances));
        let off = projector.project(&instances, &materials);
        assert_eq!(
            replaced(&projector, &scene, &off.frame),
            BTreeMap::from([(2, false), (3, false)])
        );
        assert!(projector.project(&instances, &materials).frame.is_empty());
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
                relief_distance: 0.0,
                zoom: None,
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
        projector.project(&instances(&scene), &materials);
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
        let edited = projector.project(&instances(&scene), &materials);
        assert_eq!(
            replaced(&projector, &scene, &edited.frame),
            BTreeMap::from([(1, false), (2, false)])
        );
        DeferredChunkRebuild::coarse(&mut scene)
            .unwrap()
            .install(&mut scene)
            .unwrap();
        let rebuilt = projector.project(&instances(&scene), &materials);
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
                relief_distance: 0.0,
                zoom: None,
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
        projector.project(&instances(&scene), &materials);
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
        let edited = projector.project(&instances(&scene), &materials);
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
                relief_distance: 0.0,
                zoom: None,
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
        projector.project(&instances(&scene), &materials);
        assert_eq!(projector.instance_projection("land").coarse_planned, 16);
        assert_eq!(projector.coarse_chunk_count("land"), 14);

        // Inside a fine chunk: its neighbours lose coarse meshes they do not
        // draw.
        VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [3, 1, 4] }]).unwrap();
        projector.project(&instances(&scene), &materials);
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
        projector.project(&instances(&scene), &materials);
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
        projector.project(&instances(&scene), &materials);
        assert_eq!(projector.instance_projection("land").coarse_planned, 3);
        assert_eq!(projector.coarse_chunk_count("land"), 14);

        // Moving the viewer chooses every chunk's level again.
        projector.set_level_of_detail(
            "land",
            Some(VoxelLevelOfDetail {
                viewer: [20.0, 4.0, 4.0],
                coarse_distance: 10.0,
                relief_distance: 0.0,
                zoom: None,
            }),
        );
        projector.project(&instances(&scene), &materials);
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
                relief_distance: 0.0,
                zoom: None,
            }),
        );
        // Chunk 2 lies beyond 10 × 1.1 and is drawn coarse.
        let first = projector.project(&land(&scene), &materials);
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
            vec![VoxelChunkResidencyOperation::Admit {
                chunk: VoxelChunkIdentity::new(3, 0, 0),
                payload: solid_block(),
            }],
        )
        .unwrap();
        assert!(projector
            .project(&land(&scene), &materials)
            .frame
            .is_empty());
        rebuild.install(&mut scene).unwrap();
        let admitted = projector.project(&land(&scene), &materials);
        assert_eq!(
            replaced(&projector, &scene, &admitted.frame),
            BTreeMap::from([(2, true), (3, true)])
        );
        assert!(!projector.level_of_detail_changed(&land(&scene)));

        // Evicting it removes chunk 3 alone: chunk 2 keeps the coarse mesh
        // it had beside it.
        let (_, rebuild) = VoxelChunkResidencyService::apply_deferred(
            &mut scene,
            vec![VoxelChunkResidencyOperation::Evict {
                chunk: VoxelChunkIdentity::new(3, 0, 0),
            }],
        )
        .unwrap();
        rebuild.install(&mut scene).unwrap();
        let evicted = projector.project(&land(&scene), &materials);
        assert_eq!(
            replaced(&projector, &scene, &evicted.frame),
            BTreeMap::new()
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
                relief_distance: 0.0,
                zoom: None,
            }),
        );
        projector.project(&land(&scene), &materials);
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
        let step = projector.project(&land(&scene), &materials);
        assert_eq!(
            replaced(&projector, &scene, &step.frame),
            BTreeMap::from([(0, false), (1, false), (2, false), (3, false)])
        );
        DeferredChunkRebuild::coarse(&mut scene)
            .unwrap()
            .install(&mut scene)
            .unwrap();
        assert!(!scene.has_stale_coarse_meshes());
        let built = projector.project(&land(&scene), &materials);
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
        let first = projector.project(&instances, &materials);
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

        let second = projector.project(&instances, &materials);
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
        let projected = VoxelRenderProjector::new().project(&instances, &materials);
        let payload = projected
            .frame
            .ops
            .iter()
            .find_map(|operation| match operation {
                RenderDiff::ReplaceMeshPayload { payload, .. } => Some(payload),
                _ => None,
            })
            .expect("the chunk's payload");
        // The payload holds the scene's own faces, and its groups' offsets
        // place their tiles (`tile_origin`): at the world origin, nowhere else.
        let MeshPayloadSource::CubeFaces(cubes) = &payload.source else {
            panic!("a chunk of cubes is drawn from its faces");
        };
        let chunk = scene.mesh_chunk([0, 0, 0]).unwrap();
        let VoxelSurface::Cubes { faces, .. } = &chunk.surface else {
            panic!("a chunk of cubes holds its faces");
        };
        assert_eq!(cubes.faces.as_ptr(), faces.as_ptr());
        let drawn: Vec<_> = cubes.vertices().flatten().flat_map(|at| at.tile).collect();
        assert_eq!(drawn, *chunk.triangles().tile_coordinates);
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
        let first = projector.project_mapped(
            &instances,
            &BTreeMap::from([(4, material(4))]),
            &BTreeMap::from([("room".to_string(), BTreeMap::from([(1, 4)]))]),
        );
        assert!(first.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::ReplaceMeshPayload { payload, .. }
                if payload.groups.iter().all(|group| group.material_slot == 4)
        )));

        let remapped = projector.project_mapped(
            &instances,
            &BTreeMap::from([(5, material(5))]),
            &BTreeMap::from([("room".to_string(), BTreeMap::from([(1, 5)]))]),
        );
        assert!(remapped.frame.ops.iter().any(|operation| matches!(
            operation,
            RenderDiff::ReplaceMeshPayload { payload, .. }
                if payload.groups.iter().all(|group| group.material_slot == 5)
        )));
    }

    /// A scene that wears a new material sends the chunks that wear it, not
    /// all it has.
    #[test]
    fn a_changed_mapping_sends_only_the_chunks_it_draws_otherwise() {
        // Each cube in a chunk of its own.
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            4,
            [(0, 1, 0), (4, 2, 0), (8, 2, 4)].map(|(x, material_slot, state)| MaterialVoxel {
                state,
                address: [x, 0, 0],
                material_slot,
            }),
        )
        .unwrap();
        let instances = [VoxelProjectionInstance {
            instance_id: "room".to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let mut projector = VoxelRenderProjector::new();
        type Faces<'a> = &'a [((u16, u16, Direction6), u16)];
        let mut sent = |base: &[(u16, u16)], faces: Faces, repeats: Option<u16>| {
            let materials = [4, 5, 6].map(|slot| match repeats {
                Some(repeats) if repeats == slot => (slot, tiled(slot, [8.0; 2])),
                _ => (slot, material(slot)),
            });
            let mapping = VoxelMaterialSlotMapping {
                base: base.iter().copied().collect(),
                directional: faces.iter().copied().collect(),
            };
            let result = projector.project_mapped_directional(
                &instances,
                &materials.into(),
                &BTreeMap::from([("room".to_string(), mapping)]),
            );
            let meshes = result
                .frame
                .ops
                .iter()
                .filter_map(|operation| match operation {
                    RenderDiff::ReplaceMeshPayload { payload, .. } => Some(payload),
                    _ => None,
                });
            meshes
                .map(|mesh| {
                    mesh.groups
                        .iter()
                        .map(|group| group.material_slot)
                        .collect()
                })
                .collect::<Vec<BTreeSet<_>>>()
        };
        let up = |variant| (2, variant, Direction6::PosY);
        let slots = |slots: &[u16]| slots.iter().copied().collect::<BTreeSet<_>>();
        let worn = [(1, 4), (2, 5)];
        let all = [slots(&[4]), slots(&[5]), slots(&[5])];
        assert_eq!(sent(&worn, &[], None), all);
        // A slot no chunk wears comes, and goes.
        assert!(sent(&[(1, 4), (2, 5), (3, 6)], &[], None).is_empty());
        assert!(sent(&worn, &[], None).is_empty());
        // One face of the second slot's variant is another material's, then
        // of all its cubes, then of none.
        let two = [slots(&[5, 6])];
        assert_eq!(sent(&worn, &[(up(1), 6)], None), two);
        assert_eq!(sent(&worn, &[(up(0), 6)], None), two);
        assert_eq!(sent(&worn, &[], None), all[1..]);
        // Its material's tiles repeat, and are placed by that.
        assert_eq!(sent(&worn, &[], Some(5)), all[1..]);
        assert!(sent(&worn, &[], Some(5)).is_empty());
    }

    /// Two scenes number their slots alike, and one draws with the renderer
    /// slot of the other's number: what changes of one sends nothing of the
    /// other. A slot that is no longer mapped is reported, though it draws
    /// with its own number as before.
    #[test]
    fn a_changed_mapping_sends_nothing_of_a_scene_that_draws_as_before() {
        let scene = VoxelCollisionScene::from_material_voxels(
            1.0,
            4,
            [MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 1,
            }],
        )
        .unwrap();
        let instances = ["a", "b"].map(|room| VoxelProjectionInstance {
            instance_id: room.to_string(),
            asset_id: "voxel-object/room".to_string(),
            transform: Transform::IDENTITY,
            scene: &scene,
        });
        let mut projector = VoxelRenderProjector::new();
        // The rooms sent, and those with an unbound slot.
        let mut sent = |a: &[(u16, u16)], repeats: f32| {
            let materials = BTreeMap::from([(0, material(0)), (1, tiled(1, [repeats; 2]))]);
            let rooms = [("a", a), ("b", &[(1, 0)])];
            let mapping =
                rooms.map(|(room, slots)| (room.to_string(), slots.iter().copied().collect()));
            let result = projector.project_mapped(&instances, &materials, &mapping.into());
            let sent = ["a", "b"].map(|room| {
                let chunk = projector.chunk_handle(room, [0; 3]).unwrap();
                result.frame.ops.iter().any(|operation| {
                    matches!(operation, RenderDiff::ReplaceMeshPayload { handle, .. } if *handle == chunk)
                })
            });
            (
                sent,
                result.readout.unbound_slots.into_keys().collect::<Vec<_>>(),
            )
        };
        assert_eq!(sent(&[(1, 1)], 2.0), ([true; 2], vec![]));
        assert_eq!(sent(&[(1, 1)], 4.0), ([true, false], vec![]));
        assert_eq!(sent(&[], 4.0), ([true, false], vec!["a".to_string()]));
        assert_eq!(sent(&[], 4.0), ([false; 2], vec![]));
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
            projector.project(
                &[VoxelProjectionInstance {
                    instance_id: "world".to_string(),
                    asset_id: "voxel-object/world".to_string(),
                    transform: Transform::IDENTITY,
                    scene,
                }],
                &materials,
            )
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

    /// Changing one material defines that material alone: no chunk payload
    /// is rewritten. Removing a material a retained chunk still uses
    /// rewrites nothing, and restoring it defines it again.
    #[test]
    fn a_changed_material_defines_only_itself_and_a_removed_one_is_forgotten() {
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
        projector.project(&instances, &materials);
        materials.get_mut(&2).unwrap().color = [1.0, 0.0, 0.0, 1.0];
        let changed = projector.project(&instances, &materials);
        assert_eq!(
            changed.frame.ops,
            vec![RenderDiff::DefineMaterial {
                material: materials[&2].clone(),
            }]
        );
        materials.remove(&2);
        let removed = projector.project(&instances, &materials);
        assert!(removed.frame.ops.is_empty());
        materials.insert(2, material(2));
        let restored = projector.project(&instances, &materials);
        assert_eq!(
            restored.frame.ops,
            vec![RenderDiff::DefineMaterial {
                material: material(2),
            }]
        );
    }

    #[test]
    fn a_retained_scene_is_tagged_once_its_far_cubes_can_be_drawn_wider() {
        let scene = |chunk_size, mode| {
            VoxelCollisionScene::from_material_voxels_with_mesh_options(
                1.0,
                chunk_size,
                [MaterialVoxel {
                    state: 0,
                    address: [0, 0, 0],
                    material_slot: 1,
                }],
                SurfaceMeshOptions::with_mode(mode),
            )
            .unwrap()
        };
        let mut projector = VoxelRenderProjector::new();
        let mut tagged = |scene: &VoxelCollisionScene| {
            let result = projector.project(
                &[VoxelProjectionInstance {
                    instance_id: "room".to_string(),
                    asset_id: "session".to_string(),
                    transform: Transform::IDENTITY,
                    scene,
                }],
                &BTreeMap::from([(1, material(1))]),
            );
            result.frame.ops.iter().any(|operation| {
                let metadata = match operation {
                    RenderDiff::Create { node, .. } => Some(&node.metadata),
                    RenderDiff::Update { metadata, .. } => metadata.as_ref(),
                    _ => None,
                };
                metadata.is_some_and(|metadata| {
                    metadata.tags.iter().any(|tag| tag == SCENE_OF_CUBES_TAG)
                })
            })
        };
        assert!(!tagged(&scene(16, SurfaceMode::MarchingCubes)));
        // Chunks of an odd edge have no levels.
        assert!(!tagged(&scene(15, SurfaceMode::GreedyCubes)));
        assert!(tagged(&scene(16, SurfaceMode::GreedyCubes)));
        // Said once.
        assert!(!tagged(&scene(16, SurfaceMode::GreedyCubes)));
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
        let result = projector.project(
            &[VoxelProjectionInstance {
                instance_id: "room".to_string(),
                asset_id: "voxel-object/room".to_string(),
                transform: Transform::IDENTITY,
                scene: &scene,
            }],
            &BTreeMap::from([(1, textured)]),
        );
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
            projector.project(
                &[VoxelProjectionInstance {
                    instance_id: "room".to_string(),
                    asset_id: "voxel-object/room".to_string(),
                    transform: Transform::IDENTITY,
                    scene,
                }],
                &materials,
            )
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
        projector.project(&[instance(&empty)], &materials);
        projector.project(&[instance(&first)], &materials);
        let replaced = projector.chunk_handle("room", [0, 0, 0]).unwrap();
        let update = projector.project(&[instance(&second)], &materials);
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
        projector.project(&[instance(&first)], &materials);
        projector.project(&[instance(&second)], &materials);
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
        projector.project(&[instance([0.0, 0.0, 0.0])], &materials);
        let root = projector.root_handle("room").unwrap();
        let update = projector.project(&[instance([2.0, 0.0, -1.0])], &materials);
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
            projector.project(
                &[VoxelProjectionInstance {
                    instance_id: "terrain".to_string(),
                    asset_id: "voxel-object/terrain".to_string(),
                    transform: Transform::IDENTITY,
                    scene,
                }],
                &materials,
            )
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
                SurfaceMeshOptions::with_mode(mode),
            )
            .unwrap()
        };
        let cubes = engine_spatial::MaterialSurface {
            mode: SurfaceMode::GreedyCubes,
            character: Default::default(),
        };
        let beside_cubes = SurfaceMeshOptions {
            materials: engine_spatial::SurfaceMaterials::new([(2, cubes)]).unwrap(),
            ..SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring)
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
        let voxels = terrain(&mut rng);
        placed.push(Placed {
            id: "contoured beside cubes",
            scene: VoxelCollisionScene::from_material_voxels_with_mesh_options(
                1.0,
                4,
                voxels,
                beside_cubes,
            )
            .unwrap(),
            transform: Transform::IDENTITY,
            present: true,
        });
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
            let target = rng.below(4) as usize;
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
            let update = projector.project_mapped_directional(&instances, &materials, &slots);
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
        let payload = voxel_mesh_payload(chunk);
        assert!(payload.vertex_occlusion && payload.layer_weights.is_none());
        let MeshPayloadSource::CubeFaces(cubes) = &payload.source else {
            unreachable!()
        };
        let MeshPayloadSource::Inline { colors, .. } = cubes.inline() else {
            unreachable!()
        };
        let shades: Vec<_> = colors.unwrap().to_vec();
        assert_eq!(shades.len(), chunk.vertices as usize, "one per vertex");
        assert_eq!(
            shades,
            *chunk.triangles().occlusion,
            "the colours carry the occlusion"
        );
    }

    #[test]
    fn relief_chunks_keep_whole_cube_shadow_siblings_across_relief_swaps() {
        let voxels = (0..8).flat_map(|z| {
            (0..8).flat_map(move |y| {
                (0..8).map(move |x| MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: 1,
                })
            })
        });
        let options = SurfaceMeshOptions::with_mode(SurfaceMode::GreedyCubes);
        let mut scene =
            VoxelCollisionScene::from_material_voxels_with_mesh_options(0.5, 8, voxels, options)
                .unwrap();
        scene.set_coarse_meshes(true);
        let cut = [
            "########", "#......#", "#......#", "#......#", "#......#", "#......#", "#......#",
            "########",
        ]
        .iter()
        .flat_map(|row| row.bytes().map(|b| b == b'.'))
        .collect();
        let relief = Arc::new(svc_mesh::CubeRelief::new(8, cut, 1, 0.0).unwrap());
        scene.set_reliefs(Arc::new(svc_mesh::Reliefs::of([(1, relief)])));
        let materials = BTreeMap::from([(
            1,
            RenderMaterialDescriptor::plain(crate::voxel_material_id(1)),
        )]);

        let mut projector = VoxelRenderProjector::new();
        // Start far enough that the chunk is level 0 whole-cube (no relief yet).
        projector.set_level_of_detail(
            "hall",
            Some(VoxelLevelOfDetail {
                viewer: [20.0, 2.0, 2.0],
                coarse_distance: 40.0,
                relief_distance: 8.0,
                zoom: None,
            }),
        );
        fn instance(scene: &VoxelCollisionScene) -> VoxelProjectionInstance<'_> {
            VoxelProjectionInstance {
                instance_id: "hall".to_owned(),
                asset_id: "hall".to_owned(),
                transform: Transform::IDENTITY,
                scene,
            }
        }
        let is_chunk = |node: &RenderNode| node.metadata.tags.iter().any(|t| t == "voxel-chunk");
        let first = projector.project(&[instance(&scene)], &materials);
        let mut shadow_only_handles = BTreeSet::new();
        let mut view_none_handles = BTreeSet::new();
        for op in &first.frame.ops {
            if let RenderDiff::Create { handle, node, .. } = op {
                if is_chunk(node) {
                    match node.shadow_casting {
                        ShadowCasting::Only => {
                            shadow_only_handles.insert(*handle);
                        }
                        ShadowCasting::ViewOnly => {
                            view_none_handles.insert(*handle);
                        }
                        ShadowCasting::None | ShadowCasting::Cast => {
                            panic!("level-0 relief chunk should decouple")
                        }
                    }
                }
            }
        }
        assert_eq!(shadow_only_handles.len(), 1);
        assert_eq!(view_none_handles.len(), 1);

        // Move viewer close so relief builds and swaps in on the view node.
        scene.keep_relief(&BTreeSet::from([[0, 0, 0]]));
        let _ = scene.relief([0, 0, 0]);
        scene.await_relief(&[[0, 0, 0]], std::time::Duration::from_secs(5));
        scene.take_in_relief();
        projector.set_level_of_detail(
            "hall",
            Some(VoxelLevelOfDetail {
                viewer: [2.0, 2.0, 2.0],
                coarse_distance: 40.0,
                relief_distance: 8.0,
                zoom: None,
            }),
        );
        let swap = projector.project(&[instance(&scene)], &materials);
        let touched_shadow = swap.frame.ops.iter().any(|op| match op {
            RenderDiff::Create { handle, .. }
            | RenderDiff::Destroy { handle }
            | RenderDiff::ReplaceMeshPayload { handle, .. }
            | RenderDiff::Update { handle, .. } => shadow_only_handles.contains(handle),
            _ => false,
        });
        assert!(
            !touched_shadow,
            "relief swap must not touch the whole-cube shadow sibling"
        );
        let replaced_view = swap.frame.ops.iter().any(|op| {
            matches!(
                op,
                RenderDiff::ReplaceMeshPayload { handle, .. } if view_none_handles.contains(handle)
            )
        });
        assert!(replaced_view, "relief swap should update the view node");

        // Clearing all reliefs tears down the shadow-only sibling and restores `Cast`.
        scene.set_reliefs(Arc::new(svc_mesh::Reliefs::default()));
        let plain = projector.project(&[instance(&scene)], &materials);
        let destroyed_shadow = plain.frame.ops.iter().any(|op| {
            matches!(op, RenderDiff::Destroy { handle } if shadow_only_handles.contains(handle))
        });
        let created_cast = plain.frame.ops.iter().any(|op| {
            matches!(
                op,
                RenderDiff::Create { node, .. }
                    if is_chunk(node) && node.shadow_casting == ShadowCasting::Cast
            )
        });
        assert!(destroyed_shadow && created_cast);
    }

    #[test]
    fn mixed_level_relief_scene_keeps_level_seams_casting_two_sided_and_relief_seams_view_only() {
        const EDGE: u32 = 4;
        let voxels = (-24..24).flat_map(|x: i64| {
            (-24..24).flat_map(move |z: i64| {
                let high = 5 + (x / 6 + z / 9).rem_euclid(5) + (x * z).rem_euclid(3);
                (0..high).map(move |y| MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: 1 + (y == high - 1) as u16,
                })
            })
        });
        let options = SurfaceMeshOptions::with_mode(SurfaceMode::GreedyCubes);
        let mut scene =
            VoxelCollisionScene::from_material_voxels_with_mesh_options(0.5, EDGE, voxels, options)
                .unwrap();
        scene.set_coarse_meshes(true);
        let cut = vec![true, false, false, false];
        let bricks = Arc::new(svc_mesh::CubeRelief::new(2, cut, 0, 0.0).unwrap());
        let reliefs = svc_mesh::Reliefs::of([1, 2].map(|slot| (slot, bricks.clone())));
        scene.set_reliefs(Arc::new(reliefs));

        let materials = BTreeMap::from([
            (
                1,
                RenderMaterialDescriptor::plain(crate::voxel_material_id(1)),
            ),
            (
                2,
                RenderMaterialDescriptor::plain(crate::voxel_material_id(2)),
            ),
        ]);
        fn instance(scene: &VoxelCollisionScene) -> VoxelProjectionInstance<'_> {
            VoxelProjectionInstance {
                instance_id: "hills".to_owned(),
                asset_id: "hills".to_owned(),
                transform: Transform::IDENTITY,
                scene,
            }
        }

        let mut projector = VoxelRenderProjector::new();
        let mut live_shadow = BTreeMap::<RenderHandle, ShadowCasting>::new();
        let mut live_closed = BTreeMap::<RenderHandle, bool>::new();
        let apply = |ops: &[RenderDiff],
                     live_shadow: &mut BTreeMap<RenderHandle, ShadowCasting>,
                     live_closed: &mut BTreeMap<RenderHandle, bool>| {
            for op in ops {
                match op {
                    RenderDiff::Create { handle, node, .. } => {
                        live_shadow.insert(*handle, node.shadow_casting);
                    }
                    RenderDiff::ReplaceMeshPayload { handle, payload } => {
                        live_closed.insert(*handle, payload.closed_solid.is_some());
                    }
                    RenderDiff::Destroy { handle } => {
                        live_shadow.remove(handle);
                        live_closed.remove(handle);
                    }
                    _ => {}
                }
            }
        };

        let all_chunks: Vec<_> = scene.mesh_chunks().map(|chunk| chunk.chunk).collect();
        let verify_state = |projector: &VoxelRenderProjector,
                            live_shadow: &BTreeMap<RenderHandle, ShadowCasting>,
                            live_closed: &BTreeMap<RenderHandle, bool>|
         -> (usize, usize) {
            let state = projector
                .last_instances
                .get("hills")
                .expect("projected hills");
            let mut level0_level_seams = 0usize;
            let mut level0_relief_seams = 0usize;
            for (&drawn, snapshot) in &state.chunks {
                let handle = projector
                    .registry
                    .handle_of(&VoxelRenderKey::Chunk {
                        instance: "hills".to_owned(),
                        drawn,
                    })
                    .expect("live chunk handle");
                let actual_shadow = live_shadow[&handle];
                let actual_closed = live_closed[&handle];
                assert_eq!(actual_shadow, snapshot.shadow_casting);
                match drawn {
                    ((0, _), None) => {
                        assert_eq!(actual_shadow, ShadowCasting::ViewOnly);
                    }
                    ((0, coord), Some(side)) => {
                        let seam = state
                            .pieces
                            .seam_entry(((0, coord), side))
                            .expect("retained seam has entry");
                        assert!(!actual_closed, "seams must cast two-sided");
                        match seam.kind {
                            SeamKind::Level => {
                                assert_eq!(
                                    actual_shadow,
                                    ShadowCasting::Cast,
                                    "level-0 LOD seam must cast shadows and contribute to GI"
                                );
                                level0_level_seams += 1;
                            }
                            SeamKind::Relief => {
                                assert_eq!(
                                    actual_shadow,
                                    ShadowCasting::ViewOnly,
                                    "relief-only seam must stay ViewOnly"
                                );
                                level0_relief_seams += 1;
                            }
                        }
                    }
                    ((_, _), Some(_)) => {
                        assert_eq!(actual_shadow, ShadowCasting::Cast);
                        assert!(!actual_closed, "coarser LOD seams must cast two-sided");
                    }
                    ((_, _), None) => {
                        assert_eq!(actual_shadow, ShadowCasting::Cast);
                    }
                }
            }
            (level0_level_seams, level0_relief_seams)
        };

        // Step 1: relief near viewer, coarser pieces farther out -> both seam kinds exist.
        let lod_a = VoxelLevelOfDetail {
            viewer: [0.0, 6.0, 0.0],
            coarse_distance: 6.0,
            relief_distance: 3.0,
            zoom: None,
        };
        projector.set_level_of_detail("hills", Some(lod_a));
        let frame = projector.project(&[instance(&scene)], &materials);
        apply(&frame.frame.ops, &mut live_shadow, &mut live_closed);
        scene.await_relief(&all_chunks, std::time::Duration::from_secs(30));
        scene.take_in_relief();
        let frame = projector.project(&[instance(&scene)], &materials);
        apply(&frame.frame.ops, &mut live_shadow, &mut live_closed);

        let (level_a, relief_a) = verify_state(&projector, &live_shadow, &live_closed);
        assert!(
            level_a > 0 && relief_a > 0,
            "expected both level-0 LOD seams ({level_a}) and relief-only seams ({relief_a})"
        );

        // Record relief-only seam keys so we can pull the coarse boundary right onto them.
        let relief_sides_a: BTreeSet<_> = projector.last_instances["hills"]
            .chunks
            .keys()
            .copied()
            .filter(|&drawn| {
                matches!(drawn, ((0, _), Some(_)))
                    && projector.last_instances["hills"]
                        .pieces
                        .seam_entry((drawn.0, drawn.1.unwrap()))
                        .is_some_and(|seam| seam.kind == SeamKind::Relief)
            })
            .collect();
        assert!(!relief_sides_a.is_empty());

        // Step 2: pull coarse_distance in to relief_distance so former relief-only
        // boundaries become level-0 <-> level-1 seams (and recreate with Cast).
        let lod_b = VoxelLevelOfDetail {
            viewer: [0.0, 6.0, 0.0],
            coarse_distance: 3.0,
            relief_distance: 3.0,
            zoom: None,
        };
        projector.set_level_of_detail("hills", Some(lod_b));
        let frame = projector.project(&[instance(&scene)], &materials);
        apply(&frame.frame.ops, &mut live_shadow, &mut live_closed);
        scene.await_relief(&all_chunks, std::time::Duration::from_secs(30));
        scene.take_in_relief();
        let frame = projector.project(&[instance(&scene)], &materials);
        apply(&frame.frame.ops, &mut live_shadow, &mut live_closed);

        let (level_b, _) = verify_state(&projector, &live_shadow, &live_closed);
        assert!(level_b > 0);
        let transitioned = relief_sides_a.iter().any(|&drawn| {
            projector.last_instances["hills"]
                .pieces
                .seam_entry((drawn.0, drawn.1.unwrap()))
                .is_some_and(|seam| seam.kind == SeamKind::Level)
        });
        assert!(
            transitioned,
            "at least one former relief-only seam should transition to a level seam"
        );
    }
}
