//! Residency changes for canonical voxel chunks. Callers decide which chunks
//! to load, replace or unload; this module validates dense chunk payloads,
//! writes them into the scene and rebuilds only the changed chunks' meshes and
//! colliders.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use core_space::{ChunkCoord, ChunkDims, LocalVoxelCoord};
use serde::{Deserialize, Serialize};
use svc_volume::VoxelChunk;

use crate::surface_collision::in_parallel_by;
use crate::{
    ChunkRebuild, CollisionSceneError, StampCrossing, VoxelCollisionScene,
    VoxelProjectionRevisions, VoxelSourceRevision, MAX_VOXEL_COORDINATE_ABS,
};

/// Stable signed identity of one canonical world chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VoxelChunkIdentity {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

impl VoxelChunkIdentity {
    pub const ORIGIN: Self = Self { x: 0, y: 0, z: 0 };

    pub const fn new(x: i64, y: i64, z: i64) -> Self {
        Self { x, y, z }
    }

    pub const fn from_array(coordinate: [i64; 3]) -> Self {
        Self::new(coordinate[0], coordinate[1], coordinate[2])
    }

    pub const fn to_array(self) -> [i64; 3] {
        [self.x, self.y, self.z]
    }

    const fn to_chunk_coord(self) -> ChunkCoord {
        ChunkCoord::new(self.x, self.y, self.z)
    }
}

impl From<ChunkCoord> for VoxelChunkIdentity {
    fn from(coordinate: ChunkCoord) -> Self {
        Self::new(coordinate.x, coordinate.y, coordinate.z)
    }
}

impl From<VoxelChunkIdentity> for ChunkCoord {
    fn from(identity: VoxelChunkIdentity) -> Self {
        identity.to_chunk_coord()
    }
}

/// Complete dense local authority in X-fastest, then Y, then Z order.
///
/// Slot zero is empty. Every other slot names a semantic-neutral material entry.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelChunkPayload {
    pub dimensions: [u32; 3],
    pub material_slots: Vec<u16>,
    /// Empty means default state for every cell; otherwise exactly one entry per slot.
    pub states: Vec<u16>,
    /// Empty means the default density for every cell; otherwise one density
    /// per slot, in voxel units. Its magnitude places the surface; its sign
    /// follows whether the slot is solid. Reconstructed surfaces cross between
    /// samples where the densities say.
    pub densities: Vec<f32>,
    /// Where shapes and breaks said the surface crosses between two voxels,
    /// by the slot of the edge's lower voxel; an edge without one is read from
    /// the densities.
    pub crossings: Vec<StampCrossing>,
}

impl VoxelChunkPayload {
    pub fn new(dimensions: [u32; 3], material_slots: Vec<u16>) -> Self {
        Self {
            dimensions,
            material_slots,
            states: Vec::new(),
            densities: Vec::new(),
            crossings: Vec::new(),
        }
    }

    pub fn solid_voxel_count(&self) -> usize {
        self.material_slots
            .iter()
            .filter(|slot| **slot != 0)
            .count()
    }
}

/// One resident-set operation. Admit and Replace both make the chunk hold the
/// payload; Evict of a non-resident chunk changes nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum VoxelChunkResidencyOperation {
    Admit {
        chunk: VoxelChunkIdentity,
        payload: VoxelChunkPayload,
    },
    Replace {
        chunk: VoxelChunkIdentity,
        payload: VoxelChunkPayload,
    },
    /// The chunk holds these cells, which whoever asks has made for the grid
    /// of the scene's [`VoxelCollisionScene::voxel_world`].
    Put {
        chunk: VoxelChunkIdentity,
        cells: Arc<VoxelChunk>,
    },
    Evict {
        chunk: VoxelChunkIdentity,
    },
}

impl VoxelChunkResidencyOperation {
    pub const fn chunk(&self) -> VoxelChunkIdentity {
        match self {
            Self::Admit { chunk, .. }
            | Self::Replace { chunk, .. }
            | Self::Put { chunk, .. }
            | Self::Evict { chunk, .. } => *chunk,
        }
    }
}

/// Stable readout for one resident chunk without exposing mutable authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResidentVoxelChunk {
    pub chunk: VoxelChunkIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoxelChunkResidencyRejection {
    InvalidCellStates {
        operation_index: usize,
    },
    /// Densities must be one per slot.
    InvalidDensities {
        operation_index: usize,
    },
    /// A crossing names a slot of the chunk and an axis from 0 to 2.
    InvalidCrossings {
        operation_index: usize,
    },
    ChunkCoordinateOutOfBounds {
        operation_index: usize,
        chunk: VoxelChunkIdentity,
        axis: usize,
        voxel_min: i64,
        voxel_max_inclusive: i64,
        limit: i64,
    },
    PayloadDimensionsMismatch {
        operation_index: usize,
        chunk: VoxelChunkIdentity,
        expected: [u32; 3],
        actual: [u32; 3],
    },
    PayloadSlotCountMismatch {
        operation_index: usize,
        chunk: VoxelChunkIdentity,
        expected: usize,
        actual: usize,
    },
    /// Every operation already matched the resident set.
    NoChanges {
        retained: Vec<VoxelChunkIdentity>,
    },
}

impl std::fmt::Display for VoxelChunkResidencyRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for VoxelChunkResidencyRejection {}

#[derive(Debug)]
pub enum VoxelChunkResidencyApplyError {
    Rejected(VoxelChunkResidencyRejection),
    /// Rebuilding a changed chunk failed; the change was reverted.
    ProjectionBuild(CollisionSceneError),
}

impl std::fmt::Display for VoxelChunkResidencyApplyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(rejection) => rejection.fmt(formatter),
            Self::ProjectionBuild(error) => write!(formatter, "projection rebuild failed: {error}"),
        }
    }
}

impl std::error::Error for VoxelChunkResidencyApplyError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelChunkResidencyReceipt {
    pub revision_before: VoxelSourceRevision,
    pub accepted_revision: VoxelSourceRevision,
    pub admitted: Vec<VoxelChunkIdentity>,
    pub replaced: Vec<VoxelChunkIdentity>,
    pub evicted: Vec<VoxelChunkIdentity>,
    pub retained: Vec<VoxelChunkIdentity>,
    pub dirty_chunks: Vec<VoxelChunkIdentity>,
    pub resident_chunk_count: usize,
    pub resident_solid_voxel_count: usize,
    pub projections: VoxelProjectionRevisions,
    pub rebuilt_mesh_chunks: usize,
    pub reused_mesh_chunks: usize,
    pub removed_mesh_chunks: usize,
    /// Wall time spent validating and writing the voxels and accounting
    /// the changed chunks.
    pub write_microseconds: u64,
    /// Wall time spent rebuilding the meshes and colliders the change
    /// reaches, or, for a deferred change, preparing the worker's copy of
    /// what it reads and starting it.
    pub rebuild_microseconds: u64,
}

fn microseconds_since(started: Instant) -> u64 {
    started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}

#[derive(Debug, Default, Clone, Copy)]
pub struct VoxelChunkResidencyService;

impl VoxelChunkResidencyService {
    pub fn resident_chunk(
        scene: &VoxelCollisionScene,
        identity: VoxelChunkIdentity,
    ) -> Option<ResidentVoxelChunk> {
        scene
            .voxel_world
            .get(identity.to_chunk_coord())
            .map(|_| ResidentVoxelChunk { chunk: identity })
    }

    pub fn resident_chunks(scene: &VoxelCollisionScene) -> Vec<ResidentVoxelChunk> {
        scene
            .voxel_world
            .resident_chunks()
            .map(|(coordinate, _)| ResidentVoxelChunk {
                chunk: coordinate.into(),
            })
            .collect()
    }

    /// Apply operations in order. Invalid payloads reject the batch before
    /// anything changes.
    pub fn apply(
        scene: &mut VoxelCollisionScene,
        operations: &[VoxelChunkResidencyOperation],
    ) -> Result<VoxelChunkResidencyReceipt, VoxelChunkResidencyApplyError> {
        let started = Instant::now();
        let written = write(scene, operations)?;
        let mut write_microseconds = microseconds_since(started);
        let started = Instant::now();
        let rebuild =
            match scene.rebuild_chunks(&written.changed, &written.dirty, &written.field_dirty) {
                Ok(rebuild) => rebuild,
                Err(error) => {
                    put_back(scene, written.previous);
                    return Err(VoxelChunkResidencyApplyError::ProjectionBuild(error));
                }
            };
        let mut rebuild_microseconds = microseconds_since(started);
        let started = Instant::now();
        account(scene, &written.previous);
        write_microseconds += microseconds_since(started);
        let started = Instant::now();
        scene.publish_local_change(&written.dirty, &written.field_dirty, rebuild);
        rebuild_microseconds += microseconds_since(started);
        Ok(VoxelChunkResidencyReceipt {
            write_microseconds,
            rebuild_microseconds,
            ..receipt(scene, written)
        })
    }

    /// Apply operations as [`Self::apply`] does, writing the voxels now and
    /// rebuilding the changed chunks' meshes and colliders on a worker
    /// thread. Until the returned rebuild is installed, the scene's meshes
    /// and colliders stay as they were and its projection revisions name
    /// the revision before. Further deferred changes may follow before it
    /// installs; install the rebuilds in the order they were made, and
    /// before any other change to the scene.
    pub fn apply_deferred(
        scene: &mut VoxelCollisionScene,
        operations: Vec<VoxelChunkResidencyOperation>,
    ) -> Result<(VoxelChunkResidencyReceipt, DeferredChunkRebuild), VoxelChunkResidencyApplyError>
    {
        let started = Instant::now();
        let written = write(scene, &operations)?;
        account(scene, &written.previous);
        let write_microseconds = microseconds_since(started);
        let started = Instant::now();
        scene
            .projected_revision
            .get_or_insert(written.revision_before);
        scene.source_revision = scene.source_revision.next();
        // The coarse meshes the change reaches build with its meshes, with
        // any a synchronous change left to build.
        let coarse = scene.coarse_chunks.is_some().then(|| {
            let mut coarse = crate::coarse_reach(&scene.voxel_world, &written.changed);
            coarse.extend(scene.take_stale_coarse());
            coarse
        });
        scene
            .deferring
            .push((scene.source_revision, written.dirty.clone()));
        let snapshot =
            scene.rebuild_snapshot_for(&written.dirty, &written.field_dirty, coarse.as_ref());
        let (changed, dirty, field_dirty) = (
            written.changed.clone(),
            written.dirty.clone(),
            written.field_dirty.clone(),
        );
        let coarse_built = coarse.clone();
        let build = move || {
            core_threads::run_without_boosts();
            // Given back here, not on the thread that made the change.
            drop(operations);
            snapshot.source().rebuild(
                &changed,
                &dirty,
                &field_dirty,
                coarse_built.as_ref(),
                &BTreeMap::new(),
            )
        };
        let rebuild = DeferredChunkRebuild {
            accepted: scene.source_revision,
            global_sync_state: scene.global_sync_state,
            sync_seq: scene.sync_seq,
            coarse_only: false,
            changed: written.changed.clone(),
            dirty: written.dirty.clone(),
            field_dirty: written.field_dirty.clone(),
            previous: first_previous(&written.previous),
            coarse,
            built: match std::thread::Builder::new()
                .name("rusty-voxel-residency".to_owned())
                .spawn(build)
            {
                Ok(worker) => Built::Building(worker),
                // No thread to spare: build here, as a synchronous change does.
                Err(_) => Built::Ready(scene.rebuild_chunks(
                    &written.changed,
                    &written.dirty,
                    &written.field_dirty,
                )),
            },
        };
        let receipt = VoxelChunkResidencyReceipt {
            write_microseconds,
            rebuild_microseconds: microseconds_since(started),
            ..receipt(scene, written)
        };
        Ok((receipt, rebuild))
    }
}

/// A deferred residency change's meshes and colliders, building on a worker
/// thread ([`VoxelChunkResidencyService::apply_deferred`]).
pub struct DeferredChunkRebuild {
    /// The source revision the change wrote.
    accepted: VoxelSourceRevision,
    /// The scene's last whole-world synchronous rebuild when the change was made.
    global_sync_state: u64,
    /// The scene's synchronous local-edit sequence when the change was made.
    sync_seq: u64,
    /// True for a standalone [`Self::coarse`] follow-up (not registered in
    /// `scene.deferring`).
    coarse_only: bool,
    changed: BTreeSet<ChunkCoord>,
    dirty: BTreeSet<ChunkCoord>,
    field_dirty: BTreeSet<ChunkCoord>,
    /// Each changed chunk as it was before, to put back if a mesh fails.
    previous: BTreeMap<ChunkCoord, Option<Arc<VoxelChunk>>>,
    /// The chunks whose coarse meshes it builds, when the scene keeps them.
    coarse: Option<BTreeSet<ChunkCoord>>,
    built: Built,
}

enum Built {
    Building(std::thread::JoinHandle<Result<ChunkRebuild, CollisionSceneError>>),
    Ready(Result<ChunkRebuild, CollisionSceneError>),
}

impl DeferredChunkRebuild {
    /// Build on a worker thread the coarse meshes synchronous changes left
    /// the scene without ([`VoxelCollisionScene::has_stale_coarse_meshes`]),
    /// to install as a deferred change is, in order with the others; `None`
    /// when there are none. Until it installs those chunks are drawn from
    /// their meshes.
    pub fn coarse(scene: &mut VoxelCollisionScene) -> Option<Self> {
        let coarse = scene.take_stale_coarse();
        if coarse.is_empty() {
            return None;
        }
        let none = BTreeSet::new();
        let snapshot = scene.rebuild_snapshot_for(&none, &none, Some(&coarse));
        let coarse_built = coarse.clone();
        let build = move || {
            core_threads::run_without_boosts();
            let none = BTreeSet::new();
            snapshot
                .source()
                .rebuild(&none, &none, &none, Some(&coarse_built), &BTreeMap::new())
        };
        Some(Self {
            accepted: scene.source_revision,
            global_sync_state: scene.global_sync_state,
            sync_seq: scene.sync_seq,
            coarse_only: true,
            changed: BTreeSet::new(),
            dirty: BTreeSet::new(),
            field_dirty: BTreeSet::new(),
            previous: BTreeMap::new(),
            built: match std::thread::Builder::new()
                .name("rusty-voxel-coarse".to_owned())
                .spawn(build)
            {
                Ok(worker) => Built::Building(worker),
                Err(_) => Built::Ready(scene.rebuild_source().rebuild(
                    &none,
                    &none,
                    &none,
                    Some(&coarse),
                    &BTreeMap::new(),
                )),
            },
            coarse: Some(coarse),
        })
    }

    /// The chunks the change admitted, replaced or evicted.
    pub fn changed_chunks(&self) -> impl Iterator<Item = VoxelChunkIdentity> + '_ {
        self.changed
            .iter()
            .map(|coordinate| VoxelChunkIdentity::from(*coordinate))
    }

    /// Whether the meshes and colliders are built, so [`Self::install`]
    /// will not wait.
    pub fn is_built(&self) -> bool {
        match &self.built {
            Built::Building(worker) => runtime_replay::ready("chunks", || worker.is_finished()),
            Built::Ready(_) => true,
        }
    }

    fn is_stale(&self, scene: &VoxelCollisionScene) -> bool {
        if scene.global_sync_state != self.global_sync_state {
            return true;
        }
        // Standalone coarse rebuilds do not register in `scene.deferring`, so
        // `publish_local_change` may not populate `sync_touched` when no
        // residency rebuild is in flight. Invalidate whenever any synchronous
        // edit or residency revision landed after this coarse snapshot.
        if self.coarse_only {
            return scene.sync_seq != self.sync_seq || scene.source_revision != self.accepted;
        }
        if scene.sync_seq == self.sync_seq {
            return false;
        }
        let halo = scene.snapshot_halo();
        let within = |a: ChunkCoord, b: ChunkCoord, span: i64| {
            (a.x - b.x)
                .abs()
                .max((a.y - b.y).abs())
                .max((a.z - b.z).abs())
                <= span
        };
        scene
            .sync_touched
            .iter()
            .filter(|(_, &seq)| seq > self.sync_seq)
            .any(|(&touched, _)| {
                self.changed
                    .iter()
                    .chain(self.dirty.iter())
                    .chain(self.field_dirty.iter())
                    .any(|&chunk| within(chunk, touched, halo))
                    || self
                        .coarse
                        .as_ref()
                        .is_some_and(|coarse| coarse.iter().any(|&chunk| within(chunk, touched, 1)))
            })
    }

    /// Wait for the meshes and colliders and install them, so the scene's
    /// projections show its voxels up to this change. Deferred changes made
    /// after it install after it, and theirs replace its chunks they share.
    /// A scene a synchronous change rebuilt since rebuilds this change's
    /// chunks here instead. A chunk whose mesh fails to build puts the
    /// change's chunks back as they were, as
    /// [`VoxelChunkResidencyService::apply`] does, unless a later change
    /// wrote over them, and returns the error.
    pub fn install(self, scene: &mut VoxelCollisionScene) -> Result<(), CollisionSceneError> {
        let stale = self.is_stale(scene);
        let built = match self.built {
            Built::Building(worker) => worker.join().expect("chunk meshing does not panic"),
            Built::Ready(built) => built,
        };
        if !self.coarse_only {
            scene
                .deferring
                .retain(|(revision, _)| *revision != self.accepted);
            // Changes after this one are still building.
            scene.projected_revision =
                (scene.source_revision != self.accepted).then_some(self.accepted);
            if scene.deferring.is_empty() {
                scene.sync_touched.clear();
            }
        } else if stale {
            // Discard obsolete coarse meshes and keep their stale markers so
            // the next coarse follow-up rebuilds from the newer voxels.
            if let Some(coarse) = self.coarse {
                scene.restore_stale_coarse(coarse);
            }
            return Ok(());
        }
        let built = if !stale {
            built
        } else {
            scene.rebuild_chunks(&self.changed, &self.dirty, &self.field_dirty)
        };
        match built {
            Ok(rebuild) => {
                let coarse_built = rebuild.built_coarse();
                scene.publish_rebuild(&self.dirty, rebuild);
                // A rebuild made again here built no coarse meshes: those
                // left to it are left to the next.
                if !coarse_built {
                    if let Some(coarse) = self.coarse {
                        scene.restore_stale_coarse(coarse);
                    }
                }
                Ok(())
            }
            Err(error) if scene.source_revision != self.accepted => Err(error),
            Err(error) => {
                if let Some(levels) = &mut scene.cube_levels {
                    levels.changed(self.previous.keys().copied());
                }
                for (coordinate, before) in self.previous {
                    scene.account_chunk(coordinate, None, false);
                    match before {
                        Some(chunk) => {
                            scene.account_chunk(coordinate, Some(&chunk), true);
                            scene.voxel_world.insert_shared(coordinate, chunk);
                        }
                        None => {
                            scene.voxel_world.remove_shared(coordinate);
                        }
                    }
                }
                scene.source_revision = scene.source_revision.next();
                Err(error)
            }
        }
    }
}

/// Operations written into a scene's voxels, before their chunks rebuild.
struct Written {
    revision_before: VoxelSourceRevision,
    /// The chunks each operation replaced, in order, for accounting and for
    /// putting back if a mesh fails to build.
    previous: Vec<(ChunkCoord, Option<Arc<VoxelChunk>>)>,
    admitted: Vec<VoxelChunkIdentity>,
    replaced: Vec<VoxelChunkIdentity>,
    evicted: Vec<VoxelChunkIdentity>,
    retained: Vec<VoxelChunkIdentity>,
    changed: BTreeSet<ChunkCoord>,
    dirty: BTreeSet<ChunkCoord>,
    field_dirty: BTreeSet<ChunkCoord>,
}

/// Payloads a helping thread is asked in for: packing one of 32³ cells takes a
/// tenth of a millisecond, one of 16³ an eighth of that.
const PAYLOADS_PER_THREAD: usize = 4;

/// Validate every operation, then write them in order. Invalid payloads
/// reject the batch before anything changes.
fn write(
    scene: &mut VoxelCollisionScene,
    operations: &[VoxelChunkResidencyOperation],
) -> Result<Written, VoxelChunkResidencyApplyError> {
    let chunk_size = scene.chunk_size;
    let grid_id = scene.voxel_world.grid().id();
    let numbered: Vec<_> = operations.iter().enumerate().collect();
    let is_made = |operation: &VoxelChunkResidencyOperation| {
        use VoxelChunkResidencyOperation::{Evict, Put};
        matches!(operation, Put { .. } | Evict { .. })
    };
    let per_thread = if operations.iter().all(is_made) {
        usize::MAX
    } else {
        PAYLOADS_PER_THREAD
    };
    let validated = in_parallel_by(per_thread, &numbered, |(operation_index, operation)| {
        let identity = operation.chunk();
        validate_chunk_identity(identity, chunk_size).map_err(
            |(axis, voxel_min, voxel_max_inclusive)| {
                VoxelChunkResidencyApplyError::Rejected(
                    VoxelChunkResidencyRejection::ChunkCoordinateOutOfBounds {
                        operation_index,
                        chunk: identity,
                        axis,
                        voxel_min,
                        voxel_max_inclusive,
                        limit: MAX_VOXEL_COORDINATE_ABS,
                    },
                )
            },
        )?;
        let contents = match operation {
            VoxelChunkResidencyOperation::Admit { payload, .. }
            | VoxelChunkResidencyOperation::Replace { payload, .. } => Some(
                validate_payload(operation_index, identity, chunk_size, grid_id, payload)
                    .map(Arc::new)?,
            ),
            VoxelChunkResidencyOperation::Put { cells, .. } => Some(Arc::clone(cells)),
            VoxelChunkResidencyOperation::Evict { .. } => None,
        };
        Ok((identity, contents))
    });
    let validated = validated.into_iter().collect::<Result<Vec<_>, _>>()?;

    let revision_before = scene.source_revision;
    let mut previous: Vec<(ChunkCoord, Option<Arc<VoxelChunk>>)> = Vec::new();
    let (mut admitted, mut replaced, mut evicted, mut retained) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (identity, contents) in validated {
        let coordinate = identity.to_chunk_coord();
        let current = scene.voxel_world.get(coordinate);
        match contents {
            Some(chunk) => {
                if current.is_some_and(|current| current.same_content(&chunk)) {
                    retained.push(identity);
                    continue;
                }
                if current.is_some() {
                    replaced.push(identity);
                } else {
                    admitted.push(identity);
                }
                previous.push((
                    coordinate,
                    scene.voxel_world.insert_shared(coordinate, chunk),
                ));
            }
            None => match scene.voxel_world.remove_shared(coordinate) {
                Some(chunk) => {
                    evicted.push(identity);
                    previous.push((coordinate, Some(chunk)));
                }
                None => retained.push(identity),
            },
        }
    }
    if previous.is_empty() {
        return Err(VoxelChunkResidencyApplyError::Rejected(
            VoxelChunkResidencyRejection::NoChanges { retained },
        ));
    }

    let changed: BTreeSet<ChunkCoord> =
        previous.iter().map(|(coordinate, _)| *coordinate).collect();
    // An evicted chunk loses its own mesh and collider, but its neighbours
    // keep theirs, the border they had with it included: a stream evicts
    // behind the player, and remeshing the trailing edge was half its
    // neighbour work. An admitted or replaced chunk remeshes its neighbours.
    let dirty = changed
        .iter()
        .flat_map(|coordinate| match scene.voxel_world.get(*coordinate) {
            Some(_) => scene.mesh_neighbourhood(*coordinate),
            None => vec![*coordinate],
        })
        .collect();
    let field_dirty = changed
        .iter()
        .filter(|coordinate| scene.voxel_world.get(**coordinate).is_some())
        .flat_map(|coordinate| scene.field_neighbourhood(*coordinate))
        .collect();
    Ok(Written {
        revision_before,
        previous,
        admitted,
        replaced,
        evicted,
        retained,
        changed,
        dirty,
        field_dirty,
    })
}

/// Undo a write whose chunks did not rebuild.
fn put_back(scene: &mut VoxelCollisionScene, previous: Vec<(ChunkCoord, Option<Arc<VoxelChunk>>)>) {
    for (coordinate, chunk) in previous.into_iter().rev() {
        match chunk {
            Some(chunk) => {
                scene.voxel_world.insert_shared(coordinate, chunk);
            }
            None => {
                scene.voxel_world.remove_shared(coordinate);
            }
        }
    }
}

/// Each changed chunk as it was before the first operation on it.
fn first_previous(
    previous: &[(ChunkCoord, Option<Arc<VoxelChunk>>)],
) -> BTreeMap<ChunkCoord, Option<Arc<VoxelChunk>>> {
    let mut first = BTreeMap::new();
    for (coordinate, chunk) in previous {
        first.entry(*coordinate).or_insert_with(|| chunk.clone());
    }
    first
}

/// Account each changed chunk once: out with what was there first, in with
/// what is there now.
fn account(scene: &mut VoxelCollisionScene, previous: &[(ChunkCoord, Option<Arc<VoxelChunk>>)]) {
    let mut first = BTreeMap::new();
    for (coordinate, chunk) in previous {
        first.entry(*coordinate).or_insert(chunk);
    }
    for (coordinate, before) in first {
        if let Some(before) = before {
            scene.account_chunk(coordinate, Some(before), false);
        }
        scene.account_chunk(coordinate, None, true);
    }
}

fn receipt(scene: &VoxelCollisionScene, written: Written) -> VoxelChunkResidencyReceipt {
    let update = &scene.mesh_update;
    // A deferred change has rebuilt nothing yet.
    let rebuilt = update.source_revision == scene.source_revision;
    VoxelChunkResidencyReceipt {
        revision_before: written.revision_before,
        accepted_revision: scene.source_revision,
        admitted: written.admitted,
        replaced: written.replaced,
        evicted: written.evicted,
        retained: written.retained,
        dirty_chunks: written
            .dirty
            .into_iter()
            .map(VoxelChunkIdentity::from)
            .collect(),
        resident_chunk_count: scene.resident_chunk_count(),
        resident_solid_voxel_count: scene.solid_voxel_count,
        projections: scene.projection_revisions(),
        rebuilt_mesh_chunks: if rebuilt { update.rebuilt_chunks } else { 0 },
        reused_mesh_chunks: if rebuilt {
            update.reused_chunks
        } else {
            scene.mesh_chunks.len()
        },
        removed_mesh_chunks: if rebuilt { update.removed_chunks } else { 0 },
        write_microseconds: 0,
        rebuild_microseconds: 0,
    }
}

fn validate_payload(
    operation_index: usize,
    identity: VoxelChunkIdentity,
    chunk_size: u32,
    grid_id: core_space::GridId,
    payload: &VoxelChunkPayload,
) -> Result<VoxelChunk, VoxelChunkResidencyApplyError> {
    // Crash guard: `VoxelChunk::from_cells` takes exactly one slot per cell
    // of the scene's chunk.
    let expected_dimensions = [chunk_size; 3];
    if payload.dimensions != expected_dimensions {
        return Err(VoxelChunkResidencyApplyError::Rejected(
            VoxelChunkResidencyRejection::PayloadDimensionsMismatch {
                operation_index,
                chunk: identity,
                expected: expected_dimensions,
                actual: payload.dimensions,
            },
        ));
    }
    let dimensions = ChunkDims::cubic(chunk_size).expect("scene has validated chunk dimensions");
    let expected_slot_count = dimensions.volume() as usize;
    if payload.material_slots.len() != expected_slot_count {
        return Err(VoxelChunkResidencyApplyError::Rejected(
            VoxelChunkResidencyRejection::PayloadSlotCountMismatch {
                operation_index,
                chunk: identity,
                expected: expected_slot_count,
                actual: payload.material_slots.len(),
            },
        ));
    }
    // Crash guard: each slot reads its state by index.
    if !payload.states.is_empty() && payload.states.len() != expected_slot_count {
        return Err(VoxelChunkResidencyApplyError::Rejected(
            VoxelChunkResidencyRejection::InvalidCellStates { operation_index },
        ));
    }
    // Crash guard: `set_densities` takes one density per slot.
    if !payload.densities.is_empty() && payload.densities.len() != expected_slot_count {
        return Err(VoxelChunkResidencyApplyError::Rejected(
            VoxelChunkResidencyRejection::InvalidDensities { operation_index },
        ));
    }
    let (slots, states) = (&payload.material_slots, &payload.states);
    let mut chunk = VoxelChunk::from_slots(grid_id, dimensions, slots, states)
        .expect("validated payload length exactly matches dimensions");
    if !payload.densities.is_empty() {
        chunk
            .set_densities(Some(&payload.densities))
            .expect("validated densities match the chunk");
    }
    let size = chunk_size as usize;
    for StampCrossing {
        index,
        axis,
        crossing,
    } in &payload.crossings
    {
        // Crash guard: a crossing is kept by its slot and axis.
        let index = *index as usize;
        if index >= expected_slot_count || *axis > 2 {
            return Err(VoxelChunkResidencyApplyError::Rejected(
                VoxelChunkResidencyRejection::InvalidCrossings { operation_index },
            ));
        }
        let local = [index % size, index / size % size, index / (size * size)];
        let [x, y, z] = local.map(|at| at as u32);
        chunk
            .set_edge_crossing(
                LocalVoxelCoord::new(x, y, z),
                usize::from(*axis),
                Some(*crossing),
            )
            .expect("the crossing is within the chunk");
    }
    Ok(chunk)
}

fn validate_chunk_identity(
    identity: VoxelChunkIdentity,
    chunk_size: u32,
) -> Result<(), (usize, i64, i64)> {
    let extent = i64::from(chunk_size);
    for (axis, coordinate) in identity.to_array().into_iter().enumerate() {
        let voxel_min = coordinate.checked_mul(extent).unwrap_or_else(|| {
            if coordinate.is_negative() {
                i64::MIN
            } else {
                i64::MAX
            }
        });
        let voxel_max_inclusive = voxel_min.checked_add(extent - 1).unwrap_or(i64::MAX);
        if voxel_min < -MAX_VOXEL_COORDINATE_ABS || voxel_max_inclusive > MAX_VOXEL_COORDINATE_ABS {
            return Err((axis, voxel_min, voxel_max_inclusive));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use svc_mesh::{SurfaceMeshOptions, SurfaceMode};

    #[test]
    fn a_worker_snapshot_shares_chunks_and_keeps_them_through_an_edit() {
        let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            8,
            (0..16).flat_map(|x| {
                (0..8).map(move |z| crate::MaterialVoxel {
                    state: 0,
                    address: [x, 0, z],
                    material_slot: 1,
                })
            }),
            SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring),
        )
        .unwrap();
        let chunk = ChunkCoord::new(1, 0, 0);
        let snapshot = scene.rebuild_snapshot(&BTreeSet::from([ChunkCoord::new(0, 0, 0)]));
        let held = snapshot.world.get_shared(chunk).unwrap();
        assert!(Arc::ptr_eq(
            held,
            scene.voxel_world.get_shared(chunk).unwrap()
        ));
        let before = held.clone();
        // An edit while the worker holds the chunk copies that chunk alone.
        crate::VoxelEditService::apply(
            &mut scene,
            &[crate::VoxelEdit::Clear { address: [9, 0, 3] }],
        )
        .unwrap();
        assert!(!Arc::ptr_eq(
            held,
            scene.voxel_world.get_shared(chunk).unwrap()
        ));
        assert!(held.same_content(&before));
        assert!(!scene.voxel_world.get(chunk).unwrap().same_content(&before));
        let untouched = ChunkCoord::new(0, 0, 0);
        assert!(Arc::ptr_eq(
            snapshot.world.get_shared(untouched).unwrap(),
            scene.voxel_world.get_shared(untouched).unwrap()
        ));
    }

    #[test]
    fn sync_edit_invalidates_deferred_rebuild_within_neighbor_halo_only() {
        let edge = 8u32;
        let payload = VoxelChunkPayload::new([edge; 3], vec![1u16; (edge as usize).pow(3)]);
        let mut scene = VoxelCollisionScene::from_material_voxels(1.0, edge, []).unwrap();
        let admit = |coord: [i64; 3]| VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::from(ChunkCoord::new(coord[0], coord[1], coord[2])),
            payload: payload.clone(),
        };
        VoxelChunkResidencyService::apply(&mut scene, &[admit([1, 0, 0]), admit([10, 0, 0])])
            .unwrap();
        let (_, rebuild) =
            VoxelChunkResidencyService::apply_deferred(&mut scene, vec![admit([0, 0, 0])]).unwrap();
        while !rebuild.is_built() {
            std::thread::yield_now();
        }
        assert!(!rebuild.is_stale(&scene));

        // Edit strictly inside far chunk (10, 0, 0): must not invalidate (0, 0, 0).
        crate::VoxelEditService::apply(
            &mut scene,
            &[crate::VoxelEdit::Clear {
                address: [84, 4, 4],
            }],
        )
        .unwrap();
        assert!(!rebuild.is_stale(&scene));

        // Edit strictly inside halo neighbor (1, 0, 0) (not touching border x=8,
        // so only (1, 0, 0) enters sync_touched): must invalidate (0, 0, 0).
        crate::VoxelEditService::apply(
            &mut scene,
            &[crate::VoxelEdit::Clear {
                address: [12, 4, 4],
            }],
        )
        .unwrap();
        assert!(rebuild.is_stale(&scene));
        rebuild.install(&mut scene).unwrap();
    }

    #[test]
    fn standalone_coarse_rebuild_does_not_overwrite_newer_sync_edit() {
        let edge = 8u32;
        let voxels = (0..edge as i64).flat_map(|z| {
            (0..4i64).flat_map(move |y| {
                (0..edge as i64).map(move |x| crate::MaterialVoxel {
                    address: [x, y, z],
                    material_slot: 1,
                    state: 0,
                })
            })
        });
        let options = SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring);
        let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            edge,
            voxels,
            options.clone(),
        )
        .unwrap();
        scene.set_coarse_meshes(true);
        assert!(scene.coarse_mesh_chunk([0, 0, 0]).is_some());

        // First synchronous edit marks (0, 0, 0) coarse stale with no pending
        // residency work (`scene.deferring` is empty).
        crate::VoxelEditService::apply(
            &mut scene,
            &[crate::VoxelEdit::Clear { address: [2, 3, 2] }],
        )
        .unwrap();
        assert!(scene.has_stale_coarse_meshes());

        // Start standalone coarse follow-up from the post-edit-1 voxels.
        let obsolete = DeferredChunkRebuild::coarse(&mut scene).expect("coarse rebuild");
        while !obsolete.is_built() {
            std::thread::yield_now();
        }

        // Second synchronous edit on the same still-meshed chunk while the
        // coarse follow-up is in flight.
        crate::VoxelEditService::apply(
            &mut scene,
            &[
                crate::VoxelEdit::Clear { address: [4, 3, 4] },
                crate::VoxelEdit::Clear { address: [5, 3, 4] },
                crate::VoxelEdit::Clear { address: [4, 3, 5] },
                crate::VoxelEdit::Clear { address: [5, 3, 5] },
            ],
        )
        .unwrap();
        assert!(obsolete.is_stale(&scene));

        // Installing the obsolete follow-up must NOT install its stale mesh or
        // clear the stale marker.
        obsolete.install(&mut scene).unwrap();
        assert!(scene.has_stale_coarse_meshes());
        assert!(scene.coarse_mesh([0, 0, 0]).is_none());

        // The next standalone coarse follow-up builds and installs a coarse
        // mesh matching a fresh build of the current voxels.
        let current = DeferredChunkRebuild::coarse(&mut scene).expect("re-queued coarse rebuild");
        current.install(&mut scene).unwrap();
        assert!(!scene.has_stale_coarse_meshes());
        let installed = scene
            .coarse_mesh([0, 0, 0])
            .expect("updated kept coarse mesh");

        let mut fresh = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            edge,
            (0..edge as i64).flat_map(|z| {
                (0..4i64).flat_map(move |y| {
                    (0..edge as i64).filter_map(move |x| {
                        let cleared = matches!(
                            [x, y, z],
                            [2, 3, 2] | [4, 3, 4] | [5, 3, 4] | [4, 3, 5] | [5, 3, 5]
                        );
                        (!cleared).then_some(crate::MaterialVoxel {
                            address: [x, y, z],
                            material_slot: 1,
                            state: 0,
                        })
                    })
                })
            }),
            options,
        )
        .unwrap();
        fresh.set_coarse_meshes(true);
        let expected = fresh
            .coarse_mesh([0, 0, 0])
            .expect("fresh kept coarse mesh");
        assert_eq!(installed.content_hash, expected.content_hash);
    }
}
