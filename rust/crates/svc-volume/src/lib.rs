//! Chunk-local voxel storage and deterministic volume APIs.
//!
//! # Lane
//!
//! `rust-service` — authoritative dense voxel storage behind a representation-safe
//! boundary (voxel-capability-03). Builds on `core-space` (grid/coords) and
//! `core-voxel` (values). It does **not** know about world partitioning,
//! generation, meshing, or rendering — those are separate lanes/capabilities.
//!
//! # Design soul
//!
//! - **Representation is hidden.** A chunk of one value holds that value, and
//!   others a byte a cell (`cells`); callers use `get`/`set`/`row`/`iter`.
//! - **No single global chunk size.** A [`VoxelChunk`] carries its own
//!   [`ChunkDims`] and [`GridId`] (from a [`VoxelGridSpec`]); terrain, object, and
//!   local grids store at different shapes through the same API.
//! - **Deterministic.** Storage index order is **X-fastest, then Y, then Z**,
//!   matching `core-space` region iteration, so iteration and fixtures are
//!   reproducible.
//!
//! A [`VoxelBody`] is a destructible object of its own: one small dense grid
//! with a pose, support and revisions, edited through [`VoxelBodies::edit`].

#![forbid(unsafe_code)]

mod body;
mod body_apart;
mod body_cut;
mod body_edit;
mod body_pieces;
mod cells;
mod surface_break;

pub use body::{
    CellMask, VoxelBody, VoxelBodyId, VoxelBodyKind, VoxelBodyMotion, VoxelBodyPose,
    VoxelBodyRevisions, VoxelBodyState, VoxelPalette,
};
pub use body_apart::{GluedParts, VoxelJolt, VoxelShatter};
pub use body_cut::{VoxelBodyBatch, VoxelBrush, VoxelBrushShape, VoxelPieces, VoxelScorch};
pub use body_edit::{
    RepaintedCell, VacatedCell, VacatedTo, VoxelBodies, VoxelBodyChild, VoxelBodyEdit,
    VoxelBodyPlan, VoxelBodyRubble,
};
pub use body_pieces::spread;
pub use cells::CellRow;
pub use surface_break::{
    BreakSide, BrokenSurface, SurfaceBreak, SurfaceSample, BROKEN_SURFACE_REACH,
};

use cells::Cells;
use core_space::{ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
use core_voxel::VoxelValue;
use std::collections::BTreeMap;

/// The density magnitude of a voxel without an explicit density: a solid
/// voxel reads `-0.5` and an empty one `+0.5`, which places a reconstructed
/// surface exactly on the cube face between them.
pub const DEFAULT_DENSITY_MAGNITUDE: f32 = 0.5;

/// A bounded access failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeError {
    /// A local coordinate (or region corner) was outside the chunk dimensions.
    OutOfBounds {
        local: LocalVoxelCoord,
        dims: ChunkDims,
    },
    /// A density array did not match the chunk, or an edge axis was not 0, 1
    /// or 2.
    InvalidDensity,
    /// Slots or states did not match the chunk, or a slot is one that no
    /// material has.
    InvalidCells,
}

impl core::fmt::Display for VolumeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            VolumeError::OutOfBounds { local, dims } => write!(
                f,
                "local voxel {:?} out of chunk bounds {:?}",
                local.to_array(),
                dims.to_array()
            ),
            VolumeError::InvalidDensity => {
                write!(f, "voxel densities must match the chunk's cell count")
            }
            VolumeError::InvalidCells => write!(
                f,
                "material slots and states must match the chunk's cell count, and slots be below 65536"
            ),
        }
    }
}

impl std::error::Error for VolumeError {}

/// Fixed-size, chunk-local voxel storage: a value for every cell.
///
/// How they are held is private (`cells`), behind the get/set/row/iter API.
///
/// A chunk may also carry one density per voxel, negative inside, which
/// reconstructed surfaces use to place the surface between samples. Solidity
/// stays authoritative: [`density`](Self::density) returns the stored
/// magnitude with the sign of the voxel's solidity, so the two never disagree.
#[derive(Debug, Clone)]
pub struct VoxelChunk {
    grid_id: GridId,
    dims: ChunkDims,
    cells: Cells,
    densities: Option<Densities>,
    /// Hermite crossings: for a voxel's edge to its +x, +y or +z neighbour
    /// (key `index * 3 + axis`), where the surface crosses it (the fraction
    /// along the edge, 0 to 1) and its unit normal there, pointing out of the
    /// solid, packed as 16-bit values. Sparse: only edges a shaped edit wrote
    /// carry one (#9504).
    normals: Option<BTreeMap<u32, [i16; 4]>>,
}

/// The solid voxels of a chunk ([`VoxelChunk::solid_rows`]).
#[derive(Debug, Clone, Copy)]
pub struct SolidRows<'a> {
    cells: cells::SolidCells<'a>,
    width: usize,
    height: usize,
}

impl SolidRows<'_> {
    /// The row along x at `y`, `z`, which are within the chunk, a bit each.
    #[inline]
    pub fn row(&self, y: usize, z: usize) -> u64 {
        let first = self.width * (y + self.height * z);
        self.cells.row(first, self.width)
    }
}

/// Where a surface crosses a voxel edge, as Hermite data for the mesher
/// (#9504).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeCrossing {
    /// The fraction along the edge from its lower voxel's centre, 0 to 1.
    pub at: f32,
    /// The surface's unit normal there, pointing out of the solid.
    pub normal: [f32; 3],
}

/// A crossing as signed 16-bit components: the normal's, then the fraction.
fn pack_crossing(crossing: EdgeCrossing) -> [i16; 4] {
    let scale = f32::from(i16::MAX);
    let [x, y, z] = crossing
        .normal
        .map(|value| (value.clamp(-1.0, 1.0) * scale).round() as i16);
    [
        x,
        y,
        z,
        (crossing.at.clamp(0.0, 1.0) * scale).round() as i16,
    ]
}

fn unpack_crossing(packed: [i16; 4]) -> EdgeCrossing {
    let scale = f32::from(i16::MAX);
    EdgeCrossing {
        at: f32::from(packed[3]) / scale,
        normal: [packed[0], packed[1], packed[2]].map(|value| f32::from(value) / scale),
    }
}

/// Per-voxel densities, compared bit for bit so a chunk stays `Eq`.
#[derive(Debug, Clone)]
struct Densities(Box<[f32]>);

impl PartialEq for Densities {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .0
                .iter()
                .zip(other.0.iter())
                .all(|(left, right)| left.to_bits() == right.to_bits())
    }
}

impl Eq for Densities {}

/// Two chunks of a grid that hold the same.
impl PartialEq for VoxelChunk {
    fn eq(&self, other: &Self) -> bool {
        self.grid_id == other.grid_id && self.same_content(other)
    }
}

impl Eq for VoxelChunk {}

impl VoxelChunk {
    /// A new chunk of `dims`, all [`VoxelValue::Empty`].
    pub fn new(grid_id: GridId, dims: ChunkDims) -> Self {
        Self::filled(grid_id, dims, VoxelValue::EMPTY)
    }

    /// A new chunk uniformly filled with `value`.
    pub fn filled(grid_id: GridId, dims: ChunkDims, value: VoxelValue) -> Self {
        Self {
            grid_id,
            dims,
            cells: Cells::One(value),
            densities: None,
            normals: None,
        }
    }

    /// A new empty chunk whose dims/grid come from a [`VoxelGridSpec`].
    pub fn from_spec(spec: &VoxelGridSpec) -> Self {
        Self::new(spec.id(), spec.chunk_dims())
    }

    /// Reconstruct a chunk from its cell values in storage order (X-fastest), e.g.
    /// when decoding a snapshot. `values.len()` must equal `dims.volume()`.
    pub fn from_values(
        grid_id: GridId,
        dims: ChunkDims,
        values: &[VoxelValue],
    ) -> Result<Self, VolumeError> {
        Self::from_cells(grid_id, dims, values.iter().copied())
    }

    /// As [`from_values`](Self::from_values), of values that are nowhere
    /// written out.
    pub fn from_cells(
        grid_id: GridId,
        dims: ChunkDims,
        values: impl ExactSizeIterator<Item = VoxelValue> + Clone,
    ) -> Result<Self, VolumeError> {
        if values.len() as u64 != dims.volume() {
            return Err(VolumeError::OutOfBounds {
                local: LocalVoxelCoord::new(values.len() as u32, 0, 0),
                dims,
            });
        }
        Ok(Self {
            grid_id,
            dims,
            cells: Cells::from_values(values),
            densities: None,
            normals: None,
        })
    }

    /// As [`from_values`](Self::from_values), of cells that are given by their
    /// material slots, 0 for none, and their states
    /// ([`core_voxel::VoxelState::raw`]), which may be empty for the default.
    pub fn from_slots<T: Copy + PartialEq + Into<u32>>(
        grid_id: GridId,
        dims: ChunkDims,
        slots: &[T],
        states: &[T],
    ) -> Result<Self, VolumeError> {
        let count = dims.volume() as usize;
        if slots.len() != count || !(states.is_empty() || states.len() == count) {
            return Err(VolumeError::InvalidCells);
        }
        Ok(Self {
            grid_id,
            dims,
            cells: Cells::from_slots(slots, states).ok_or(VolumeError::InvalidCells)?,
            densities: None,
            normals: None,
        })
    }

    pub fn grid_id(&self) -> GridId {
        self.grid_id
    }

    pub fn dims(&self) -> ChunkDims {
        self.dims
    }

    /// Whether `local` is within the chunk dimensions.
    #[inline]
    pub fn in_bounds(&self, local: LocalVoxelCoord) -> bool {
        local.x < self.dims.x() && local.y < self.dims.y() && local.z < self.dims.z()
    }

    /// How many cells it has.
    #[inline]
    fn count(&self) -> usize {
        self.dims.volume() as usize
    }

    /// Flat storage index for a local coordinate (X-fastest), if in bounds.
    #[inline]
    fn index(&self, local: LocalVoxelCoord) -> Option<usize> {
        if !self.in_bounds(local) {
            return None;
        }
        let (dx, dy) = (self.dims.x() as usize, self.dims.y() as usize);
        Some(local.x as usize + dx * (local.y as usize + dy * local.z as usize))
    }

    /// Decode a flat index back to a local coordinate (inverse of [`index`]).
    fn delinearize(&self, idx: usize) -> LocalVoxelCoord {
        let dx = self.dims.x() as usize;
        let dy = self.dims.y() as usize;
        let x = idx % dx;
        let rem = idx / dx;
        let y = rem % dy;
        let z = rem / dy;
        LocalVoxelCoord::new(x as u32, y as u32, z as u32)
    }

    /// The voxel at `local`, or `None` if out of bounds.
    #[inline]
    pub fn get(&self, local: LocalVoxelCoord) -> Option<VoxelValue> {
        self.index(local).map(|i| self.cells.at(i))
    }

    /// The voxels of the row along x at `y`, `z`, which are within the chunk.
    #[inline]
    pub fn row(&self, y: u32, z: u32) -> CellRow<'_> {
        let (dx, dy) = (self.dims.x() as usize, self.dims.y() as usize);
        let start = dx * (y as usize + dy * z as usize);
        self.cells.row(start, dx)
    }

    /// Which of its voxels are solid, to be read by the row. A row is no
    /// longer than 64 voxels.
    pub fn solid_rows(&self) -> SolidRows<'_> {
        SolidRows {
            cells: self.cells.solid(),
            width: self.dims.x() as usize,
            height: self.dims.y() as usize,
        }
    }

    /// Set the voxel at `local`. Returns whether the value changed.
    pub fn set(&mut self, local: LocalVoxelCoord, value: VoxelValue) -> Result<bool, VolumeError> {
        let idx = self.index(local).ok_or(VolumeError::OutOfBounds {
            local,
            dims: self.dims,
        })?;
        let count = self.count();
        Ok(self.cells.replace(idx, value, count) != value)
    }

    /// Deterministic iterator over `(local, value)` in storage order (X-fastest).
    pub fn iter(&self) -> impl Iterator<Item = (LocalVoxelCoord, VoxelValue)> + '_ {
        let [_, height, depth] = self.dims.to_array();
        (0..depth).flat_map(move |z| {
            (0..height).flat_map(move |y| {
                let cells = self.row(y, z).iter();
                (0..).map(move |x| LocalVoxelCoord::new(x, y, z)).zip(cells)
            })
        })
    }

    /// The signed density at `local`: the stored magnitude (or
    /// [`DEFAULT_DENSITY_MAGNITUDE`]) negated for a solid voxel.
    #[inline]
    pub fn density(&self, local: LocalVoxelCoord) -> Option<f32> {
        let index = self.index(local)?;
        Some(self.density_at(index))
    }

    #[inline]
    fn density_at(&self, index: usize) -> f32 {
        let magnitude = self
            .densities
            .as_ref()
            .map_or(DEFAULT_DENSITY_MAGNITUDE, |values| values.0[index].abs());
        if self.cells.at(index).is_empty() {
            magnitude
        } else {
            -magnitude
        }
    }

    /// Whether any voxel carries an explicit density.
    pub fn has_densities(&self) -> bool {
        self.densities.is_some()
    }

    /// Every signed density in storage order, or `None` when the chunk uses
    /// the default magnitude everywhere.
    pub fn densities(&self) -> Option<Vec<f32>> {
        self.densities
            .as_ref()
            .map(|_| (0..self.count()).map(|i| self.density_at(i)).collect())
    }

    /// Replace every density (storage order), or drop them with `None`.
    /// Only magnitudes are kept; signs follow solidity. Densities are
    /// trusted: the mesher reads a NaN or infinite magnitude as a finite one.
    pub fn set_densities(&mut self, values: Option<&[f32]>) -> Result<bool, VolumeError> {
        let next = match values {
            Some(values) => {
                if values.len() != self.count() {
                    return Err(VolumeError::InvalidDensity);
                }
                Some(Densities(values.iter().map(|v| v.abs()).collect()))
            }
            None => None,
        };
        if next == self.densities {
            return Ok(false);
        }
        self.densities = next;
        Ok(true)
    }

    /// Set one voxel's density magnitude. The first explicit density gives
    /// every other voxel the default magnitude.
    pub fn set_density(&mut self, local: LocalVoxelCoord, value: f32) -> Result<bool, VolumeError> {
        let index = self.index(local).ok_or(VolumeError::OutOfBounds {
            local,
            dims: self.dims,
        })?;
        let magnitude = value.abs();
        let count = self.count();
        let values = self.densities.get_or_insert_with(|| {
            Densities(vec![DEFAULT_DENSITY_MAGNITUDE; count].into_boxed_slice())
        });
        if values.0[index].to_bits() == magnitude.to_bits() {
            return Ok(false);
        }
        values.0[index] = magnitude;
        Ok(true)
    }

    /// The stored crossing of `local`'s edge toward its neighbour along `axis`
    /// (0 x, 1 y, 2 z), if a shaped edit wrote one.
    pub fn edge_crossing(&self, local: LocalVoxelCoord, axis: usize) -> Option<EdgeCrossing> {
        let index = self.index(local)?;
        self.normals
            .as_ref()?
            .get(&((index * 3 + axis) as u32))
            .map(|packed| unpack_crossing(*packed))
    }

    /// Store (or with `None` clear) the crossing of `local`'s edge toward its
    /// neighbour along `axis`. Returns whether it changed.
    pub fn set_edge_crossing(
        &mut self,
        local: LocalVoxelCoord,
        axis: usize,
        crossing: Option<EdgeCrossing>,
    ) -> Result<bool, VolumeError> {
        let index = self.index(local).ok_or(VolumeError::OutOfBounds {
            local,
            dims: self.dims,
        })?;
        // A larger axis would alias another voxel's key. Packing clamps the
        // fraction and normal into their 16-bit range.
        if axis > 2 {
            return Err(VolumeError::InvalidDensity);
        }
        let key = (index * 3 + axis) as u32;
        Ok(match crossing {
            Some(value) => {
                let packed = pack_crossing(value);
                let table = self.normals.get_or_insert_with(Default::default);
                table.insert(key, packed) != Some(packed)
            }
            None => {
                let removed = self
                    .normals
                    .as_mut()
                    .is_some_and(|table| table.remove(&key).is_some());
                if self.normals.as_ref().is_some_and(|table| table.is_empty()) {
                    self.normals = None;
                }
                removed
            }
        })
    }

    /// Every stored crossing: (local voxel, axis, crossing).
    pub fn edge_crossings(
        &self,
    ) -> impl Iterator<Item = (LocalVoxelCoord, usize, EdgeCrossing)> + '_ {
        self.normals.iter().flat_map(move |table| {
            table.iter().map(move |(key, normal)| {
                let key = *key as usize;
                (self.delinearize(key / 3), key % 3, unpack_crossing(*normal))
            })
        })
    }

    /// The stored crossings of the voxels from `from` up to `to`, without
    /// reading the others when the box is small beside the table.
    pub fn edge_crossings_within(
        &self,
        from: [u32; 3],
        to: [u32; 3],
        mut found: impl FnMut(LocalVoxelCoord, usize, EdgeCrossing),
    ) {
        let Some(table) = &self.normals else {
            return;
        };
        let rows = to[1].saturating_sub(from[1]) as usize * to[2].saturating_sub(from[2]) as usize;
        if rows < table.len() {
            for z in from[2]..to[2] {
                for y in from[1]..to[1] {
                    let row = self.dims.x() * (y + self.dims.y() * z);
                    for (key, packed) in table.range((row + from[0]) * 3..(row + to[0]) * 3) {
                        let local = LocalVoxelCoord::new(key / 3 - row, y, z);
                        found(local, *key as usize % 3, unpack_crossing(*packed));
                    }
                }
            }
            return;
        }
        for (local, axis, crossing) in self.edge_crossings() {
            let at = [local.x, local.y, local.z];
            if (0..3).all(|k| (from[k]..to[k]).contains(&at[k])) {
                found(local, axis, crossing);
            }
        }
    }

    /// How many crossings the chunk stores.
    pub fn edge_crossing_count(&self) -> usize {
        self.normals.as_ref().map_or(0, |table| table.len())
    }

    /// Drop every stored crossing. Returns whether any were stored.
    pub fn clear_edge_crossings(&mut self) -> bool {
        self.normals.take().is_some()
    }

    /// `true` if every cell is [`VoxelValue::Empty`].
    pub fn is_empty(&self) -> bool {
        self.cells.all_empty(self.count())
    }

    /// Whether some cell may be one `wanted` says yes to: without reading the
    /// cells where few values are named, so also for one that is no longer
    /// there.
    pub fn may_hold(&self, mut wanted: impl FnMut(VoxelValue) -> bool) -> bool {
        self.cells.values().iter().any(|value| wanted(*value))
    }

    /// How many cells are solid.
    pub fn solid_count(&self) -> usize {
        let (solid, count) = (self.cells.solid(), self.count());
        (0..count)
            .step_by(64)
            .map(|first| solid.row(first, (count - first).min(64)).count_ones() as usize)
            .sum()
    }

    /// Whether `other` holds the same voxels, densities and crossings, on
    /// whichever grid.
    pub fn same_content(&self, other: &Self) -> bool {
        self.dims == other.dims
            && self.cells.same(&other.cells, self.count())
            && self.densities == other.densities
            && self.normals == other.normals
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_space::ChunkDims;

    fn dims(n: u32) -> ChunkDims {
        ChunkDims::cubic(n).unwrap()
    }

    fn chunk(n: u32) -> VoxelChunk {
        VoxelChunk::new(GridId::new(0), dims(n))
    }

    fn l(x: u32, y: u32, z: u32) -> LocalVoxelCoord {
        LocalVoxelCoord::new(x, y, z)
    }

    #[test]
    fn a_new_chunk_is_empty() {
        let c = chunk(8);
        assert!(c.is_empty());
        assert_eq!(c.iter().count(), 8 * 8 * 8);
    }

    #[test]
    fn get_set_roundtrip_and_bounds() {
        let mut c = chunk(4);
        assert_eq!(c.get(l(1, 2, 3)), Some(VoxelValue::EMPTY));
        assert_eq!(c.set(l(1, 2, 3), VoxelValue::solid_raw(5)), Ok(true));
        assert_eq!(c.get(l(1, 2, 3)), Some(VoxelValue::solid_raw(5)));
        assert_eq!(c.solid_count(), 1);
        // Out of bounds:
        assert_eq!(c.get(l(4, 0, 0)), None);
        assert_eq!(
            c.set(l(0, 9, 0), VoxelValue::solid_raw(1)),
            Err(VolumeError::OutOfBounds {
                local: l(0, 9, 0),
                dims: dims(4)
            }),
        );
    }

    #[test]
    fn a_set_says_whether_the_value_changed() {
        let mut c = chunk(4);
        assert_eq!(c.set(l(0, 0, 0), VoxelValue::solid_raw(2)), Ok(true));
        assert_eq!(c.set(l(0, 0, 0), VoxelValue::solid_raw(2)), Ok(false));
        assert_eq!(c.set(l(0, 0, 0), VoxelValue::EMPTY), Ok(true));
    }

    #[test]
    fn iteration_is_x_fastest_and_matches_get() {
        let mut c = VoxelChunk::new(GridId::new(0), ChunkDims::new(2, 2, 1).unwrap());
        c.set(l(1, 0, 0), VoxelValue::solid_raw(9)).unwrap();
        let coords: Vec<_> = c.iter().map(|(loc, _)| loc.to_array()).collect();
        assert_eq!(coords, vec![[0, 0, 0], [1, 0, 0], [0, 1, 0], [1, 1, 0]]);
        for (loc, v) in c.iter() {
            assert_eq!(c.get(loc), Some(v));
        }
    }

    #[test]
    fn chunks_hold_the_same_content_by_shape_and_values() {
        let mut a = chunk(4);
        a.set(l(2, 2, 2), VoxelValue::solid_raw(3)).unwrap();
        let mut b = VoxelChunk::new(GridId::new(9), dims(4));
        assert!(!a.same_content(&b));
        b.set(l(2, 2, 2), VoxelValue::solid_raw(3)).unwrap();
        assert!(a.same_content(&b), "whichever grid");
        // Both all-empty, same cell count, but different shape.
        let flat = VoxelChunk::new(GridId::new(0), ChunkDims::new(4, 1, 1).unwrap());
        let tall = VoxelChunk::new(GridId::new(0), ChunkDims::new(1, 4, 1).unwrap());
        assert!(!flat.same_content(&tall));
    }

    #[test]
    fn the_same_api_serves_two_different_grid_specs() {
        // A coarse terrain grid and a fine object grid use the same storage API at
        // different shapes — no terrain-only assumption is baked in.
        let terrain =
            VoxelGridSpec::new(GridId::new(1), 2.0, ChunkDims::cubic(32).unwrap()).unwrap();
        let object =
            VoxelGridSpec::new(GridId::new(2), 0.1, ChunkDims::new(8, 8, 16).unwrap()).unwrap();
        let mut tc = VoxelChunk::from_spec(&terrain);
        let mut oc = VoxelChunk::from_spec(&object);
        assert_eq!(tc.grid_id(), GridId::new(1));
        assert_eq!(oc.grid_id(), GridId::new(2));
        assert_eq!(tc.set(l(31, 31, 31), VoxelValue::solid_raw(1)), Ok(true));
        assert_eq!(oc.set(l(7, 7, 15), VoxelValue::solid_raw(1)), Ok(true));
        // The object grid's tall axis is addressable where a cube of 8 would not be.
        assert_eq!(oc.get(l(0, 0, 15)), Some(VoxelValue::EMPTY));
        assert_eq!(tc.get(l(0, 0, 15)), Some(VoxelValue::EMPTY));
    }
}
