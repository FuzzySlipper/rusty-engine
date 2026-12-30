//! Local voxel edits. A batch is validated, written into the scene's chunks,
//! and then only the touched chunks' meshes and colliders are rebuilt. The
//! scene is never copied or rebuilt whole.
//!
//! The product owns undo: an edit batch reports what changed, and the product
//! can apply the inverse edits itself.

use std::collections::BTreeMap;

use crate::{CollisionSceneError, VoxelCollisionScene};
use core_space::{ChunkCoord, LocalVoxelCoord, VoxelCoord};
use core_voxel::{VoxelMaterialId, VoxelState, VoxelValue};
use serde::{Deserialize, Serialize};
use svc_mesh::VoxelChange;
use svc_volume::VoxelChunk;

pub use core_space::MAX_VOXEL_COORDINATE_ABS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoxelAuthorityValidationError {
    CoordinateOutOfBounds {
        address: [i64; 3],
        axis: usize,
        limit: i64,
    },
    InvalidState {
        state: u16,
    },
    /// Slot zero is empty, so a solid voxel cannot name it.
    InvalidMaterialSlot {
        material_slot: u16,
    },
}

impl std::fmt::Display for VoxelAuthorityValidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for VoxelAuthorityValidationError {}

/// Apply the same coordinate bound to authored, imported, restored, and
/// live-edited voxel authority, so meshing never meets a coordinate its `f32`
/// tile coordinates cannot hold.
pub fn validate_voxel_address(address: [i64; 3]) -> Result<(), VoxelAuthorityValidationError> {
    for (axis, coordinate) in address.into_iter().enumerate() {
        if coordinate.unsigned_abs() > MAX_VOXEL_COORDINATE_ABS as u64 {
            return Err(VoxelAuthorityValidationError::CoordinateOutOfBounds {
                address,
                axis,
                limit: MAX_VOXEL_COORDINATE_ABS,
            });
        }
    }
    Ok(())
}

pub fn validate_voxel_material_slot(
    material_slot: u16,
) -> Result<(), VoxelAuthorityValidationError> {
    if material_slot == 0 {
        return Err(VoxelAuthorityValidationError::InvalidMaterialSlot { material_slot });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct VoxelSourceRevision(u64);

impl VoxelSourceRevision {
    pub const INITIAL: Self = Self(0);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }

    pub fn checked_next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }

    pub(crate) const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

/// The deliberately small operation family required by the first product proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum VoxelEdit {
    SetState {
        address: [i64; 3],
        material_slot: u16,
        state: u16,
    },
    Set {
        address: [i64; 3],
        material_slot: u16,
    },
    Clear {
        address: [i64; 3],
    },
}

impl VoxelEdit {
    pub const fn address(self) -> [i64; 3] {
        match self {
            Self::Set { address, .. }
            | Self::SetState { address, .. }
            | Self::Clear { address } => address,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoxelEditRejection {
    InvalidState {
        edit_index: usize,
        state: u16,
    },
    CoordinateOutOfBounds {
        edit_index: usize,
        address: [i64; 3],
        axis: usize,
        limit: i64,
    },
    InvalidMaterialSlot {
        edit_index: usize,
        material_slot: u16,
    },
    /// Every edit already matched the scene.
    NoChanges,
}

impl std::fmt::Display for VoxelEditRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for VoxelEditRejection {}

#[derive(Debug)]
pub enum VoxelEditApplyError {
    Rejected(VoxelEditRejection),
    /// Rebuilding a touched chunk failed; the edit was reverted.
    ProjectionBuild(CollisionSceneError),
}

impl std::fmt::Display for VoxelEditApplyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(rejection) => rejection.fmt(formatter),
            Self::ProjectionBuild(error) => write!(formatter, "projection rebuild failed: {error}"),
        }
    }
}

impl std::error::Error for VoxelEditApplyError {}

/// The source revision each projection reflects. Local changes update every
/// projection together, so they always match the scene's revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelProjectionRevisions {
    collision: VoxelSourceRevision,
    mesh: VoxelSourceRevision,
}

impl VoxelProjectionRevisions {
    pub const fn coherent(revision: VoxelSourceRevision) -> Self {
        Self {
            collision: revision,
            mesh: revision,
        }
    }

    pub const fn collision(self) -> VoxelSourceRevision {
        self.collision
    }

    pub const fn mesh(self) -> VoxelSourceRevision {
        self.mesh
    }

    pub const fn is_coherent_with(self, authority: VoxelSourceRevision) -> bool {
        self.collision.0 == authority.0 && self.mesh.0 == authority.0
    }
}

/// Typed gameplay/tooling consequence of one accepted transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelEditFact {
    pub revision: VoxelSourceRevision,
    pub changed_voxels: usize,
    pub changed_min: [i64; 3],
    pub changed_max_inclusive: [i64; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelEditReceipt {
    pub revision_before: VoxelSourceRevision,
    pub accepted_revision: VoxelSourceRevision,
    pub solid_voxel_count: usize,
    pub projections: VoxelProjectionRevisions,
    pub fact: VoxelEditFact,
    pub dirty_mesh_chunks: Vec<[i64; 3]>,
    pub rebuilt_mesh_chunks: usize,
    pub reused_mesh_chunks: usize,
    pub removed_mesh_chunks: usize,
}

type Cell = Option<(u16, u16)>;

/// A cell the batch changes.
struct Change {
    chunk: ChunkCoord,
    local: LocalVoxelCoord,
    address: [i64; 3],
    before: Cell,
    after: Cell,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct VoxelEditService;

impl VoxelEditService {
    /// Apply a batch of edits. Invalid edits reject the batch before anything
    /// is written; a later edit to the same address wins.
    pub fn apply(
        scene: &mut VoxelCollisionScene,
        edits: &[VoxelEdit],
    ) -> Result<VoxelEditReceipt, VoxelEditApplyError> {
        let grid = scene.voxel_world.grid();
        // By chunk, so that each is looked up once and not for every cell.
        let mut chunks = BTreeMap::<ChunkCoord, Vec<_>>::new();
        for (edit_index, edit) in edits.iter().copied().enumerate() {
            validate_edit(edit_index, edit).map_err(VoxelEditApplyError::Rejected)?;
            let [x, y, z] = edit.address();
            let (chunk, local) = grid.voxel_to_chunk_local(VoxelCoord::new(x, y, z));
            chunks.entry(chunk).or_default().push((local, edit));
        }
        let mut changes = Vec::with_capacity(edits.len());
        for (chunk, mut cells) in chunks {
            // Stable: the last edit of a cell stays its last.
            cells.sort_by_key(|(local, _)| (local.z, local.y, local.x));
            let resident = scene.voxel_world.get(chunk);
            for (at, &(local, edit)) in cells.iter().enumerate() {
                if cells.get(at + 1).is_some_and(|(next, _)| *next == local) {
                    continue;
                }
                let after = match edit {
                    VoxelEdit::Set { material_slot, .. } => Some((material_slot, 0)),
                    VoxelEdit::SetState {
                        material_slot,
                        state,
                        ..
                    } => Some((material_slot, state)),
                    VoxelEdit::Clear { .. } => None,
                };
                let before = resident
                    .and_then(|cells| cells.get(local))
                    .and_then(|value| Some((value.material()?.raw(), value.state().raw())));
                if before != after {
                    changes.push(Change {
                        chunk,
                        local,
                        address: edit.address(),
                        before,
                        after,
                    });
                }
            }
        }
        if changes.is_empty() {
            return Err(VoxelEditApplyError::Rejected(VoxelEditRejection::NoChanges));
        }

        let revision_before = scene.source_revision;
        let mut created = Vec::new();
        write_cells(scene, &changes, |change| change.after, &mut created);
        let changed: Vec<_> = changes
            .iter()
            .map(|change| {
                let [x, y, z] = change.address;
                let kind = if change.before.is_some() == change.after.is_some() {
                    VoxelChange::Material
                } else {
                    VoxelChange::Solidity
                };
                (VoxelCoord::new(x, y, z), kind)
            })
            .collect();
        let edit = scene.edit_reach(&changed);
        let rebuild = match scene.rebuild_edited(&edit) {
            Ok(rebuild) => rebuild,
            Err(error) => {
                write_cells(scene, &changes, |change| change.before, &mut Vec::new());
                for coordinate in created {
                    scene.voxel_world.remove(coordinate);
                }
                return Err(VoxelEditApplyError::ProjectionBuild(error));
            }
        };
        for run in runs(&changes) {
            let solid = |cell: fn(&Change) -> Cell| {
                run.iter().filter(|change| cell(change).is_some()).count()
            };
            let (added, removed) = (solid(|change| change.after), solid(|change| change.before));
            scene.account_voxels(run[0].chunk, added, removed);
        }
        scene.publish_local_change(&edit.dirty, &edit.field_dirty, rebuild);

        let bound = |pick: fn(i64, i64) -> i64| {
            [0, 1, 2].map(|axis| {
                changes
                    .iter()
                    .map(|change| change.address[axis])
                    .reduce(pick)
                    .expect("at least one change")
            })
        };
        let update = &scene.mesh_update;
        Ok(VoxelEditReceipt {
            revision_before,
            accepted_revision: scene.source_revision,
            solid_voxel_count: scene.solid_voxel_count,
            projections: scene.projection_revisions(),
            fact: VoxelEditFact {
                revision: scene.source_revision,
                changed_voxels: changes.len(),
                changed_min: bound(i64::min),
                changed_max_inclusive: bound(i64::max),
            },
            dirty_mesh_chunks: update.dirty_chunks.clone(),
            rebuilt_mesh_chunks: update.rebuilt_chunks,
            reused_mesh_chunks: update.reused_chunks,
            removed_mesh_chunks: update.removed_chunks,
        })
    }
}

fn validate_edit(edit_index: usize, edit: VoxelEdit) -> Result<(), VoxelEditRejection> {
    let address = edit.address();
    if let Err(VoxelAuthorityValidationError::CoordinateOutOfBounds { axis, limit, .. }) =
        validate_voxel_address(address)
    {
        return Err(VoxelEditRejection::CoordinateOutOfBounds {
            edit_index,
            address,
            axis,
            limit,
        });
    }
    if let VoxelEdit::Set { material_slot, .. } | VoxelEdit::SetState { material_slot, .. } = edit {
        if validate_voxel_material_slot(material_slot).is_err() {
            return Err(VoxelEditRejection::InvalidMaterialSlot {
                edit_index,
                material_slot,
            });
        }
    }
    if let VoxelEdit::SetState { state, .. } = edit {
        // Crash guard: `write_cell` encodes the state in 15 bits.
        if VoxelState::from_raw(state).is_none() {
            return Err(VoxelEditRejection::InvalidState { edit_index, state });
        }
    }
    Ok(())
}

/// The changes of each chunk.
fn runs(changes: &[Change]) -> impl Iterator<Item = &[Change]> {
    changes.chunk_by(|a, b| a.chunk == b.chunk)
}

/// Write each change's `cell`, creating a chunk when a solid voxel lands
/// outside the resident set.
fn write_cells(
    scene: &mut VoxelCollisionScene,
    changes: &[Change],
    cell: impl Fn(&Change) -> Cell,
    created: &mut Vec<ChunkCoord>,
) {
    let grid = scene.voxel_world.grid();
    for run in runs(changes) {
        let coordinate = run[0].chunk;
        if scene.voxel_world.get(coordinate).is_none() {
            if run.iter().all(|change| cell(change).is_none()) {
                continue;
            }
            scene
                .voxel_world
                .insert(coordinate, VoxelChunk::from_spec(&grid));
            created.push(coordinate);
        }
        let chunk = scene
            .voxel_world
            .get_mut(coordinate)
            .expect("resident chunk");
        for change in run {
            let value = match cell(change) {
                Some((material_slot, state)) => {
                    VoxelValue::solid(VoxelMaterialId::new(material_slot))
                        .with_state(VoxelState::from_raw(state).expect("validated state"))
                }
                None => VoxelValue::EMPTY,
            };
            chunk
                .set(change.local, value)
                .expect("local coordinate from the grid");
        }
        // The surface beside a voxel that came or went is no longer the shape
        // that wrote its crossing normals. Another material moves nothing. A
        // voxel's edges are its own chunk's or a lower
        // neighbour's, and few chunks have any.
        let ChunkCoord { x, y, z } = coordinate;
        let has_normals = [(x, y, z), (x - 1, y, z), (x, y - 1, z), (x, y, z - 1)]
            .into_iter()
            .filter_map(|(x, y, z)| scene.voxel_world.get(ChunkCoord::new(x, y, z)))
            .any(|chunk| chunk.edge_crossing_count() > 0);
        if has_normals {
            let reshaped = |change: &&Change| change.before.is_some() != change.after.is_some();
            for change in run.iter().filter(reshaped) {
                crate::voxel_density::clear_voxel_edge_normals(scene, change.address);
            }
        }
    }
}
