//! Density edits: write or blend the per-voxel density that places a
//! reconstructed surface between voxel centres.
//!
//! A density is negative inside, in voxel units (a solid voxel without one
//! reads -0.5, which puts the surface on its cube face). Solidity follows the
//! sign: an edit that makes a voxel's density negative makes it solid with a
//! material, and one that makes it zero or positive empties it. Only the
//! touched chunks' meshes and colliders are rebuilt. A failed rebuild restores
//! the scene exactly.

use std::collections::BTreeMap;

use core_space::{LocalVoxelCoord, VoxelCoord};
use core_voxel::{VoxelMaterialId, VoxelValue};
use svc_mesh::VoxelChange;
pub use svc_volume::EdgeCrossing;
use svc_volume::{VoxelChunk, DEFAULT_DENSITY_MAGNITUDE};

/// A crossing a stamp's caller found on the stamp's surface (#9504).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StampCrossing {
    /// The voxel's index in the stamp's box, x-fastest.
    pub index: u32,
    /// The edge's axis toward the voxel's +axis neighbour.
    pub axis: u8,
    /// The crossing as the chunk stores it.
    pub crossing: EdgeCrossing,
}

use crate::density_batch::{voxel_edges, Batch, Change, ChunkChanges, Sample};
use crate::voxel_edit::{validate_voxel_address, validate_voxel_material_slot};
use crate::{CollisionSceneError, VoxelCollisionScene, VoxelSourceRevision};

/// Voxels beyond a brush's bounds whose density a union or subtraction still
/// lowers or raises, so the surface near the brush is placed exactly.
const BRUSH_MARGIN_VOXELS: f64 = 2.0;

/// The largest number of voxels one edit batch may visit.
pub const MAX_DENSITY_EDIT_VOXELS: u64 = 16_777_216;

/// A brush in the scene's local frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoxelDensityShape {
    Sphere { center: [f64; 3], radius: f64 },
    Box { min: [f64; 3], max: [f64; 3] },
}

impl VoxelDensityShape {
    /// Signed distance from `point` in world units, negative inside.
    fn distance(self, point: [f64; 3]) -> f64 {
        match self {
            Self::Sphere { center, radius } => {
                let delta: [f64; 3] = std::array::from_fn(|axis| point[axis] - center[axis]);
                (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt() - radius
            }
            Self::Box { min, max } => {
                let q: [f64; 3] = std::array::from_fn(|axis| {
                    let center = (min[axis] + max[axis]) * 0.5;
                    let half = (max[axis] - min[axis]) * 0.5;
                    (point[axis] - center).abs() - half
                });
                let outside = q.map(|value| value.max(0.0));
                (outside[0] * outside[0] + outside[1] * outside[1] + outside[2] * outside[2]).sqrt()
                    + q[0].max(q[1]).max(q[2]).min(0.0)
            }
        }
    }

    /// The signed distance's gradient at `point`: the surface normal there,
    /// pointing out of the shape.
    fn gradient(self, point: [f64; 3]) -> [f64; 3] {
        match self {
            Self::Sphere { center, .. } => {
                let delta: [f64; 3] = std::array::from_fn(|axis| point[axis] - center[axis]);
                normalized(delta)
            }
            Self::Box { min, max } => {
                let local: [f64; 3] =
                    std::array::from_fn(|axis| point[axis] - (min[axis] + max[axis]) * 0.5);
                let q: [f64; 3] =
                    std::array::from_fn(|axis| local[axis].abs() - (max[axis] - min[axis]) * 0.5);
                if q.iter().any(|value| *value > 0.0) {
                    normalized(std::array::from_fn(|axis| {
                        q[axis].max(0.0) * local[axis].signum()
                    }))
                } else {
                    let axis = (0..3)
                        .max_by(|a, b| q[*a].total_cmp(&q[*b]))
                        .expect("three axes");
                    let mut normal = [0.0; 3];
                    normal[axis] = if local[axis] < 0.0 { -1.0 } else { 1.0 };
                    normal
                }
            }
        }
    }

    fn bounds(self) -> ([f64; 3], [f64; 3]) {
        match self {
            Self::Sphere { center, radius } => {
                (center.map(|c| c - radius), center.map(|c| c + radius))
            }
            Self::Box { min, max } => (min, max),
        }
    }

    fn is_valid(self) -> bool {
        match self {
            Self::Sphere { center, radius } => {
                center.iter().all(|value| value.is_finite()) && radius.is_finite() && radius > 0.0
            }
            Self::Box { min, max } => (0..3).all(|axis| {
                min[axis].is_finite() && max[axis].is_finite() && min[axis] < max[axis]
            }),
        }
    }
}

/// How a brush changes the densities it covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoxelDensityOperation {
    /// Union: each density becomes the smaller of itself and the brush's
    /// signed distance. Newly solid voxels take the edit's material.
    Add,
    /// Subtraction: each density becomes the larger of itself and the
    /// negated signed distance.
    Subtract,
    /// Move each density inside the brush toward the mean of its six
    /// neighbours by `strength` (0 to 1]. Newly solid voxels take the most
    /// common solid neighbour's material, or the edit's.
    Smooth { strength: f32 },
    /// Give every solid voxel inside the brush the edit's material; densities
    /// are unchanged.
    Paint,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VoxelDensityEdit {
    /// Replace the densities of a box of voxels, `size` from `min`, in
    /// x-fastest order. Where a density is negative the voxel is solid with
    /// the matching material, or keeps its own material when that is zero.
    Region {
        min: [i64; 3],
        size: [u32; 3],
        densities: Vec<f32>,
        materials: Vec<u16>,
    },
    Brush {
        shape: VoxelDensityShape,
        operation: VoxelDensityOperation,
        material_slot: u16,
    },
    /// A brush of any shape: the signed distance (voxel units, negative
    /// inside) to its surface at the centre of each voxel of a box, `size`
    /// from `min`, in x-fastest order, applied as a brush applies its own.
    /// The caller samples the shape (an implicit field, #9505); the box
    /// should reach [`STAMP_MARGIN_VOXELS`] past the shape for Add and
    /// Subtract, as a brush's does ([`density_stamp_box`]).
    Stamp {
        min: [i64; 3],
        size: [u32; 3],
        distances: Vec<f32>,
        /// Crossings the caller knows (#9504): for a voxel of the box
        /// (x-fastest index) and an axis, where the shape's surface crosses
        /// the voxel's edge toward its +axis neighbour and its normal there.
        /// Kept, as a brush keeps its own, where the stamp made the voxel on
        /// its side of the crossing.
        crossings: Vec<StampCrossing>,
        operation: VoxelDensityOperation,
        material_slot: u16,
    },
    /// Voxels and the crossings between them as they are to be: what a body
    /// leaves or brings ([`VoxelCollisionScene::detach_voxels`]).
    Voxels {
        voxels: Vec<VoxelSample>,
        /// By the edge's lower voxel and axis.
        crossings: Vec<([i64; 3], usize, EdgeCrossing)>,
    },
}

/// One voxel of [`VoxelDensityEdit::Voxels`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelSample {
    pub address: [i64; 3],
    pub value: VoxelValue,
    /// Its magnitude is kept; its sign follows the value.
    pub density: f32,
}

/// How far past its shape a stamp's box reaches for Add and Subtract, in
/// voxels: the margin a brush lowers or raises densities within.
pub const STAMP_MARGIN_VOXELS: f64 = BRUSH_MARGIN_VOXELS;

/// The voxel box a stamp of `operation` over the world box `low`..`high` (in
/// the scene's frame) covers: the voxels whose centres lie within it, grown
/// by the brush margin for Add and Subtract. Returns the first voxel and the
/// size.
pub fn density_stamp_box(
    scene: &VoxelCollisionScene,
    low: [f64; 3],
    high: [f64; 3],
    operation: VoxelDensityOperation,
) -> ([i64; 3], [u32; 3]) {
    let (first, last) = brush_voxels(
        scene,
        VoxelDensityShape::Box {
            min: low,
            max: high,
        },
        operation_margin(operation),
    );
    let size = std::array::from_fn(|axis| {
        (last[axis] - first[axis] + 1).clamp(0, i64::from(u32::MAX)) as u32
    });
    (first, size)
}

/// The centre of a voxel in the scene's frame, where a stamp's distances
/// are sampled.
pub fn density_voxel_center(scene: &VoxelCollisionScene, address: [i64; 3]) -> [f64; 3] {
    voxel_center(scene, address)
}

fn operation_margin(operation: VoxelDensityOperation) -> f64 {
    match operation {
        VoxelDensityOperation::Add | VoxelDensityOperation::Subtract => BRUSH_MARGIN_VOXELS,
        _ => 0.0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoxelDensityRejection {
    InvalidRegion {
        edit_index: usize,
    },
    InvalidBrush {
        edit_index: usize,
    },
    InvalidMaterialSlot {
        edit_index: usize,
        material_slot: u16,
    },
    /// A region density made an empty voxel solid without naming a material.
    MissingMaterial {
        edit_index: usize,
        address: [i64; 3],
    },
    CoordinateOutOfBounds {
        edit_index: usize,
    },
    TooManyVoxels {
        voxels: u64,
        limit: u64,
    },
    NoChanges,
}

impl std::fmt::Display for VoxelDensityRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for VoxelDensityRejection {}

#[derive(Debug)]
pub enum VoxelDensityApplyError {
    Rejected(VoxelDensityRejection),
    /// Rebuilding a touched chunk failed; the edit was reverted.
    ProjectionBuild(CollisionSceneError),
}

impl std::fmt::Display for VoxelDensityApplyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(rejection) => rejection.fmt(formatter),
            Self::ProjectionBuild(error) => write!(formatter, "projection rebuild failed: {error}"),
        }
    }
}

impl std::error::Error for VoxelDensityApplyError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelDensityReceipt {
    pub revision_before: VoxelSourceRevision,
    pub accepted_revision: VoxelSourceRevision,
    /// Voxels whose density or material changed.
    pub changed_voxels: usize,
    /// Voxels that became solid or empty.
    pub solidity_changes: usize,
    pub changed_min: [i64; 3],
    pub changed_max_inclusive: [i64; 3],
    pub solid_voxel_count: usize,
    pub dirty_mesh_chunks: Vec<[i64; 3]>,
    pub rebuilt_mesh_chunks: usize,
    pub reused_mesh_chunks: usize,
    pub removed_mesh_chunks: usize,
    pub mesh_microseconds: u64,
    /// Crossing normals the batch stored for the surfaces its brushes and
    /// stamps cut (#9504). A voxel the batch changed loses its other edges'
    /// normals.
    pub hermite_normals: usize,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct VoxelDensityEditService;

impl VoxelDensityEditService {
    /// Apply a batch in order; later edits see earlier ones. An invalid edit
    /// rejects the batch before anything is written.
    pub fn apply(
        scene: &mut VoxelCollisionScene,
        edits: &[VoxelDensityEdit],
    ) -> Result<VoxelDensityReceipt, VoxelDensityApplyError> {
        let reject = |rejection| VoxelDensityApplyError::Rejected(rejection);
        let mut visited = 0_u64;
        for (edit_index, edit) in edits.iter().enumerate() {
            visited = visited.saturating_add(validate(scene, edit_index, edit).map_err(reject)?);
        }
        // Crash guard: the working copy holds a sample per visited voxel.
        if visited > MAX_DENSITY_EDIT_VOXELS {
            return Err(reject(VoxelDensityRejection::TooManyVoxels {
                voxels: visited,
                limit: MAX_DENSITY_EDIT_VOXELS,
            }));
        }

        // Evaluate every edit against a working copy of the samples it reads.
        let mut batch = Batch::new(&scene.voxel_world);
        for (edit_index, edit) in edits.iter().enumerate() {
            let number = edit_index as u32 + 1;
            // Take one voxel's part of a brush into `updates` when the brush
            // changes it.
            let visit = |batch: &mut Batch<'_>,
                         address: [i64; 3],
                         distance: f32,
                         updates: &mut Vec<([i64; 3], Sample)>| {
                let (VoxelDensityEdit::Brush {
                    operation,
                    material_slot,
                    ..
                }
                | VoxelDensityEdit::Stamp {
                    operation,
                    material_slot,
                    ..
                }) = edit
                else {
                    return;
                };
                let before = batch.read(address);
                let read_at = |at| batch.read(at);
                if let Some(after) = operate(
                    *operation,
                    *material_slot,
                    address,
                    distance,
                    before,
                    read_at,
                ) {
                    if sets_density(*operation, distance, after.density) {
                        batch.win(address, number);
                    }
                    if before != after {
                        updates.push((address, after));
                    }
                }
            };
            match edit {
                VoxelDensityEdit::Region {
                    min,
                    size,
                    densities,
                    materials,
                } => {
                    let mut index = 0;
                    for z in 0..i64::from(size[2]) {
                        for y in 0..i64::from(size[1]) {
                            for x in 0..i64::from(size[0]) {
                                let address = [min[0] + x, min[1] + y, min[2] + z];
                                let density = densities[index];
                                let named = materials.get(index).copied().unwrap_or(0);
                                index += 1;
                                let before = batch.read(address);
                                let material = if density < 0.0 {
                                    match (named, before.material) {
                                        (0, Some(existing)) => Some(existing),
                                        (0, None) => {
                                            return Err(reject(
                                                VoxelDensityRejection::MissingMaterial {
                                                    edit_index,
                                                    address,
                                                },
                                            ))
                                        }
                                        (slot, _) => Some(slot),
                                    }
                                } else {
                                    None
                                };
                                // An earlier edit's crossings on this voxel no
                                // longer describe its surface.
                                batch.write(address, before.with(material, density));
                            }
                        }
                    }
                }
                VoxelDensityEdit::Brush {
                    shape, operation, ..
                } => {
                    let voxel_size = scene.voxel_size;
                    let (low, high) = brush_voxels(scene, *shape, operation_margin(*operation));
                    let mut updates = Vec::new();
                    for z in low[2]..=high[2] {
                        for y in low[1]..=high[1] {
                            for x in low[0]..=high[0] {
                                let address = [x, y, z];
                                let center = voxel_center(scene, address);
                                let distance = (shape.distance(center) / voxel_size) as f32;
                                visit(&mut batch, address, distance, &mut updates);
                            }
                        }
                    }
                    let outward = if *operation == VoxelDensityOperation::Subtract {
                        -1.0
                    } else {
                        1.0
                    };
                    // A crossing of the brush's own surface: where the shape's
                    // distance is zero along the edge, and its normal there.
                    let normal_at = |address: [i64; 3], axis: usize| {
                        let start = voxel_center(scene, address);
                        let at = |t: f64| {
                            let mut point = start;
                            point[axis] += t * voxel_size;
                            point
                        };
                        let t = edge_root(|t| shape.distance(at(t)))?;
                        Some(EdgeCrossing {
                            at: t as f32,
                            normal: shape.gradient(at(t)).map(|value| (value * outward) as f32),
                        })
                    };
                    record_edits(&mut batch, number, updates, *operation, normal_at);
                }
                VoxelDensityEdit::Stamp {
                    min,
                    size,
                    distances,
                    crossings,
                    operation,
                    ..
                } => {
                    let mut updates = Vec::new();
                    let mut index = 0;
                    for z in 0..i64::from(size[2]) {
                        for y in 0..i64::from(size[1]) {
                            for x in 0..i64::from(size[0]) {
                                let address = [min[0] + x, min[1] + y, min[2] + z];
                                let distance = distances[index];
                                index += 1;
                                visit(&mut batch, address, distance, &mut updates);
                            }
                        }
                    }
                    let known: BTreeMap<([i64; 3], usize), EdgeCrossing> = crossings
                        .iter()
                        .map(|crossing| {
                            let index = i64::from(crossing.index);
                            let (sx, sy) = (i64::from(size[0]), i64::from(size[1]));
                            let address = [
                                min[0] + index % sx,
                                min[1] + (index / sx) % sy,
                                min[2] + index / (sx * sy),
                            ];
                            ((address, usize::from(crossing.axis)), crossing.crossing)
                        })
                        .collect();
                    let normal_at =
                        |address: [i64; 3], axis: usize| known.get(&(address, axis)).copied();
                    record_edits(&mut batch, number, updates, *operation, normal_at);
                }
                VoxelDensityEdit::Voxels { voxels, crossings } => {
                    for voxel in voxels {
                        let after = Sample {
                            material: voxel.value.material().map(VoxelMaterialId::raw),
                            state: voxel.value.state(),
                            density: match voxel.value.is_solid() {
                                true => -voxel.density.abs(),
                                false => voxel.density.abs(),
                            },
                        };
                        batch.write(voxel.address, after);
                    }
                    for &(lower, axis, crossing) in crossings {
                        batch.set_crossing(lower, axis, crossing);
                    }
                }
            }
        }

        let chunks = batch.changes();
        if chunks.iter().all(|chunk| chunk.voxels.is_empty()) {
            return Err(reject(VoxelDensityRejection::NoChanges));
        }

        let revision_before = scene.source_revision;
        let grid = scene.voxel_world.grid();
        let mut created = Vec::new();
        let mut gained_densities = Vec::new();
        // The crossings the batch replaced, to put back if a mesh fails.
        let mut crossings_before = Vec::new();
        let mut hermite_normals = 0;
        let mut solidity_changes = 0;
        let mut changes = Vec::new();
        for ChunkChanges {
            chunk: coordinate,
            voxels,
            edges,
        } in &chunks
        {
            for change in voxels {
                let kind = if change.before.material.is_some() != change.after.material.is_some() {
                    solidity_changes += 1;
                    VoxelChange::Solidity
                } else if change.before.material != change.after.material {
                    VoxelChange::Material
                } else {
                    VoxelChange::Density
                };
                changes.push((change.voxel, kind));
            }
            hermite_normals += edges.iter().filter(|edge| edge.crossing.is_some()).count();
            if scene.voxel_world.get(*coordinate).is_none() {
                // An empty voxel makes no chunk, nor does a crossing.
                if voxels.iter().all(|change| change.after.material.is_none()) {
                    continue;
                }
                scene
                    .voxel_world
                    .insert(*coordinate, VoxelChunk::from_spec(&grid));
                created.push(*coordinate);
            }
            let chunk = scene
                .voxel_world
                .get_mut(*coordinate)
                .expect("resident chunk");
            let had_densities = chunk.has_densities();
            for change in voxels {
                write(chunk, change.local, change.after);
            }
            if chunk.has_densities() && !had_densities {
                gained_densities.push(*coordinate);
            }
            for edge in edges {
                let before = chunk.edge_crossing(edge.local, edge.axis);
                if chunk
                    .set_edge_crossing(edge.local, edge.axis, edge.crossing)
                    .expect("local coordinate from the grid, axis below 3")
                {
                    crossings_before.push((*coordinate, edge.local, edge.axis, before));
                    if edge.alone {
                        changes.push((
                            grid.chunk_local_to_voxel(*coordinate, edge.local),
                            VoxelChange::Density,
                        ));
                    }
                }
            }
        }
        let edit = scene.edit_reach(&changes);
        let rebuild = match scene.rebuild_edited(&edit) {
            Ok(rebuild) => rebuild,
            Err(error) => {
                for changes in &chunks {
                    if let Some(chunk) = scene.voxel_world.get_mut(changes.chunk) {
                        for change in &changes.voxels {
                            write(chunk, change.local, change.before);
                        }
                    }
                }
                for (coordinate, local, axis, crossing) in crossings_before {
                    if let Some(chunk) = scene.voxel_world.get_mut(coordinate) {
                        chunk
                            .set_edge_crossing(local, axis, crossing)
                            .expect("local coordinate from the grid, axis below 3");
                    }
                }
                for coordinate in gained_densities {
                    if let Some(chunk) = scene.voxel_world.get_mut(coordinate) {
                        chunk
                            .set_densities(None)
                            .expect("dropping densities is valid");
                    }
                }
                for coordinate in created {
                    scene.voxel_world.remove(coordinate);
                }
                return Err(VoxelDensityApplyError::ProjectionBuild(error));
            }
        };
        for changes in &chunks {
            let solid = |sample: fn(&Change) -> Sample| {
                changes
                    .voxels
                    .iter()
                    .filter(|change| sample(change).material.is_some())
                    .count()
            };
            scene.account_voxels(
                changes.chunk,
                solid(|change| change.after),
                solid(|change| change.before),
            );
        }
        scene.publish_local_change(&edit.dirty, &edit.field_dirty, rebuild);

        let bound = |pick: fn(i64, i64) -> i64| {
            [0, 1, 2].map(|axis| {
                chunks
                    .iter()
                    .flat_map(|chunk| &chunk.voxels)
                    .map(|change| change.voxel.to_array()[axis])
                    .reduce(pick)
                    .expect("at least one change")
            })
        };
        let update = &scene.mesh_update;
        Ok(VoxelDensityReceipt {
            revision_before,
            accepted_revision: scene.source_revision,
            changed_voxels: chunks.iter().map(|chunk| chunk.voxels.len()).sum(),
            solidity_changes,
            changed_min: bound(i64::min),
            changed_max_inclusive: bound(i64::max),
            solid_voxel_count: scene.solid_voxel_count,
            dirty_mesh_chunks: update.dirty_chunks.clone(),
            rebuilt_mesh_chunks: update.rebuilt_chunks,
            reused_mesh_chunks: update.reused_chunks,
            removed_mesh_chunks: update.removed_chunks,
            mesh_microseconds: update.mesh_microseconds,
            hermite_normals,
        })
    }
}

/// What a brush operation makes of one voxel at `distance` (voxel units,
/// negative inside) from the brush's surface, or `None` when it leaves the
/// voxel as it is. `before` is the batch's current sample of the voxel, and
/// `read` gives that at any address.
fn operate(
    operation: VoxelDensityOperation,
    material_slot: u16,
    address: [i64; 3],
    distance: f32,
    before: Sample,
    read: impl Fn([i64; 3]) -> Sample,
) -> Option<Sample> {
    Some(match operation {
        VoxelDensityOperation::Add => {
            let density = before.density.min(distance);
            let solid = before.material.or(Some(material_slot));
            before.with(solid.filter(|_| density < 0.0), density)
        }
        VoxelDensityOperation::Subtract => {
            let density = before.density.max(-distance);
            before.with(before.material.filter(|_| density < 0.0), density)
        }
        VoxelDensityOperation::Smooth { strength } => {
            if distance >= 0.0 {
                return None;
            }
            let neighbours = SIX.map(|offset| read(add(address, offset)));
            let mean = neighbours.iter().map(|n| n.density).sum::<f32>() / 6.0;
            let density = before.density + strength * (mean - before.density);
            let material = if density < 0.0 {
                before
                    .material
                    .or_else(|| most_common(neighbours.iter().filter_map(|n| n.material)))
                    .or(Some(material_slot))
            } else {
                None
            };
            before.with(material, density)
        }
        VoxelDensityOperation::Paint => {
            if distance >= 0.0 || before.material.is_none() {
                return None;
            }
            before.with(Some(material_slot), before.density)
        }
    })
}

/// Where `distance` (along an edge, `t` from 0 to 1) is zero, by bisection,
/// if it changes sign over the edge.
fn edge_root(distance: impl Fn(f64) -> f64) -> Option<f64> {
    let (mut low, mut high) = (0.0, 1.0);
    let start_inside = distance(low) < 0.0;
    if (distance(high) < 0.0) == start_inside {
        return None;
    }
    for _ in 0..24 {
        let middle = (low + high) * 0.5;
        if (distance(middle) < 0.0) == start_inside {
            low = middle;
        } else {
            high = middle;
        }
    }
    Some((low + high) * 0.5)
}

/// Whether a brush's distance set a voxel's density: the brush, not what was
/// there, places the surface at that voxel.
fn sets_density(operation: VoxelDensityOperation, distance: f32, density: f32) -> bool {
    match operation {
        VoxelDensityOperation::Add => density.to_bits() == distance.to_bits(),
        VoxelDensityOperation::Subtract => density.to_bits() == (-distance).to_bits(),
        _ => false,
    }
}

/// Fold the updates of edit `number`, one brush, into the batch: the voxels
/// whose shape it changed lose their edges' crossings, then every one of
/// those that
/// is the brush's own surface takes the brush's crossing there
/// (`normal_at(lower voxel, axis)`: where the shape crosses the edge and its
/// normal, `None` when it does not). A crossing is the brush's when the brush
/// set the voxel on its own side of it (the empty one it carved, or the solid
/// one it added): where the brush's surface passes near ground it did not
/// make, a crossing between that ground's solid and empty voxels keeps the
/// ground's own estimate. The mesher puts a stored crossing at its stored
/// place, not where the densities put it, so normal and place agree even
/// where the densities beside the brush were not its distances.
fn record_edits(
    batch: &mut Batch<'_>,
    number: u32,
    updates: Vec<([i64; 3], Sample)>,
    operation: VoxelDensityOperation,
    normal_at: impl Fn([i64; 3], usize) -> Option<EdgeCrossing>,
) {
    for (address, after) in &updates {
        batch.write(*address, *after);
    }
    if !matches!(
        operation,
        VoxelDensityOperation::Add | VoxelDensityOperation::Subtract
    ) {
        // Smoothing and paint place no surface of their own.
        return;
    }
    for (address, sample) in &updates {
        for (lower, axis) in voxel_edges(*address) {
            let other = if lower == *address {
                let mut next = lower;
                next[axis] += 1;
                next
            } else {
                lower
            };
            let solid = sample.density < 0.0;
            if solid == (batch.read(other).density < 0.0) {
                continue;
            }
            // The brush's side: what Subtract leaves empty, what Add makes
            // solid.
            let own = if solid == (operation == VoxelDensityOperation::Add) {
                *address
            } else {
                other
            };
            // An edge between two changed voxels is met from both.
            if !batch.won(own, number) || !batch.is_cleared(lower, axis) {
                continue;
            }
            if let Some(crossing) = normal_at(lower, axis) {
                batch.set_crossing(lower, axis, crossing);
            }
        }
    }
}

/// Clear the crossing normals of every edge touching a voxel: its surface is
/// no longer the shape that wrote them. A chunk that is not resident has no
/// edges to clear.
pub(crate) fn clear_voxel_edge_normals(scene: &mut VoxelCollisionScene, address: [i64; 3]) {
    let grid = scene.voxel_world.grid();
    for (edge, axis) in voxel_edges(address) {
        let (coordinate, local) =
            grid.voxel_to_chunk_local(VoxelCoord::new(edge[0], edge[1], edge[2]));
        // Asked first: writing copies a chunk another world shares.
        let stored = scene
            .voxel_world
            .get(coordinate)
            .and_then(|chunk| chunk.edge_crossing(local, axis));
        if stored.is_some() {
            scene
                .voxel_world
                .get_mut(coordinate)
                .expect("resident chunk")
                .set_edge_crossing(local, axis, None)
                .expect("local coordinate from the grid, axis below 3");
        }
    }
}

fn normalized(vector: [f64; 3]) -> [f64; 3] {
    let length = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
    if length > f64::EPSILON {
        vector.map(|value| value / length)
    } else {
        [0.0, 1.0, 0.0]
    }
}

const SIX: [[i64; 3]; 6] = [
    [-1, 0, 0],
    [1, 0, 0],
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
];

fn add(left: [i64; 3], right: [i64; 3]) -> [i64; 3] {
    [left[0] + right[0], left[1] + right[1], left[2] + right[2]]
}

fn most_common(materials: impl Iterator<Item = u16>) -> Option<u16> {
    let mut counts = BTreeMap::<u16, u8>::new();
    for material in materials {
        *counts.entry(material).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|(left, left_count), (right, right_count)| {
            left_count.cmp(right_count).then_with(|| right.cmp(left))
        })
        .map(|(material, _)| material)
}

fn voxel_center(scene: &VoxelCollisionScene, address: [i64; 3]) -> [f64; 3] {
    let center = scene
        .voxel_world
        .grid()
        .voxel_center_world(VoxelCoord::new(address[0], address[1], address[2]));
    [center.x, center.y, center.z]
}

/// The inclusive voxel range whose centres lie within the brush's bounds
/// grown by `margin` voxels.
fn brush_voxels(
    scene: &VoxelCollisionScene,
    shape: VoxelDensityShape,
    margin: f64,
) -> ([i64; 3], [i64; 3]) {
    let grid = scene.voxel_world.grid();
    let (low, high) = shape.bounds();
    let grow = margin * scene.voxel_size;
    let first = grid.world_to_voxel(core_space::WorldPos::new(
        low[0] - grow,
        low[1] - grow,
        low[2] - grow,
    ));
    let last = grid.world_to_voxel(core_space::WorldPos::new(
        high[0] + grow,
        high[1] + grow,
        high[2] + grow,
    ));
    (first.to_array(), last.to_array())
}

/// How many voxels a box of these extents holds; one past `u64` saturates,
/// so a size no edit can cover is refused rather than wrapping to a small count.
pub fn voxel_count(extents: impl IntoIterator<Item = u64>) -> u64 {
    extents
        .into_iter()
        .try_fold(1_u64, u64::checked_mul)
        .unwrap_or(u64::MAX)
}

/// The voxels an edit visits, after checking it.
fn validate(
    scene: &VoxelCollisionScene,
    edit_index: usize,
    edit: &VoxelDensityEdit,
) -> Result<u64, VoxelDensityRejection> {
    let check_material = |material_slot: u16| {
        validate_voxel_material_slot(material_slot).map_err(|_| {
            VoxelDensityRejection::InvalidMaterialSlot {
                edit_index,
                material_slot,
            }
        })
    };
    let check_range = |low: [i64; 3], high: [i64; 3]| {
        if validate_voxel_address(low).is_err() || validate_voxel_address(high).is_err() {
            return Err(VoxelDensityRejection::CoordinateOutOfBounds { edit_index });
        }
        Ok(voxel_count(
            (0..3).map(|axis| (high[axis] - low[axis] + 1).max(0) as u64),
        ))
    };
    match edit {
        VoxelDensityEdit::Region {
            min,
            size,
            densities,
            materials,
        } => {
            let count = voxel_count(size.iter().map(|value| u64::from(*value)));
            // Crash guard: the region reads one density, and material, per voxel.
            if count == 0
                || densities.len() as u64 != count
                || !(materials.is_empty() || materials.len() as u64 == count)
            {
                return Err(VoxelDensityRejection::InvalidRegion { edit_index });
            }
            let high: [i64; 3] = std::array::from_fn(|axis| min[axis] + i64::from(size[axis]) - 1);
            check_range(*min, high)
        }
        VoxelDensityEdit::Brush {
            shape,
            operation,
            material_slot,
        } => {
            if !shape.is_valid() {
                return Err(VoxelDensityRejection::InvalidBrush { edit_index });
            }
            if let VoxelDensityOperation::Smooth { strength } = operation {
                if !(strength.is_finite() && *strength > 0.0 && *strength <= 1.0) {
                    return Err(VoxelDensityRejection::InvalidBrush { edit_index });
                }
            }
            check_material(*material_slot)?;
            let (low, high) = brush_voxels(scene, *shape, operation_margin(*operation));
            check_range(low, high)
        }
        VoxelDensityEdit::Stamp {
            min,
            size,
            distances,
            crossings,
            operation,
            material_slot,
        } => {
            let count = voxel_count(size.iter().map(|value| u64::from(*value)));
            // Crash guard: the stamp reads one distance per voxel, and each
            // crossing indexes a voxel and an axis.
            if count == 0
                || distances.len() as u64 != count
                || !crossings
                    .iter()
                    .all(|crossing| u64::from(crossing.index) < count && crossing.axis < 3)
            {
                return Err(VoxelDensityRejection::InvalidRegion { edit_index });
            }
            if let VoxelDensityOperation::Smooth { strength } = operation {
                if !(strength.is_finite() && *strength > 0.0 && *strength <= 1.0) {
                    return Err(VoxelDensityRejection::InvalidBrush { edit_index });
                }
            }
            check_material(*material_slot)?;
            let high: [i64; 3] = std::array::from_fn(|axis| min[axis] + i64::from(size[axis]) - 1);
            check_range(*min, high)
        }
        VoxelDensityEdit::Voxels { voxels, .. } => Ok(voxels.len() as u64),
    }
}

fn write(chunk: &mut VoxelChunk, local: LocalVoxelCoord, sample: Sample) {
    let value = match sample.material {
        Some(material_slot) => {
            VoxelValue::solid(VoxelMaterialId::new(material_slot)).with_state(sample.state)
        }
        None => VoxelValue::EMPTY,
    };
    chunk
        .set(local, value)
        .expect("local coordinate from the grid");
    if chunk.has_densities()
        || sample.density.abs().to_bits() != DEFAULT_DENSITY_MAGNITUDE.to_bits()
    {
        chunk
            .set_density(local, sample.density)
            .expect("local coordinate from the grid");
    }
}

#[cfg(test)]
mod tests {
    use super::voxel_count;

    #[test]
    fn a_voxel_count_past_u64_saturates_instead_of_wrapping() {
        assert_eq!(voxel_count([2, 3, 4]), 24);
        // 2^31 · 2^31 · 4 is 2^64, which a wrapping product reads as 0.
        assert_eq!(voxel_count([1 << 31, 1 << 31, 4]), u64::MAX);
        assert_eq!(voxel_count([u64::from(u32::MAX); 3]), u64::MAX);
    }
}
