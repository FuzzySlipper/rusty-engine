//! A destructible voxel body: a small dense grid with a pose, shot apart by
//! edits ([`crate::VoxelBodies::commit`]).
//!
//! # Coordinates
//!
//! Right-handed and Y-up. A body's local origin is the minimum corner of cell
//! `(0, 0, 0)`, so cell `i` covers `i * cell_size` to `(i + 1) * cell_size` and
//! has its centre at `(i + 0.5) * cell_size`. The collider, the drawing and the
//! crop offset of a piece all use this frame, and the body's pose places its
//! origin, not its centre of mass. Dense transfers go X-fastest, then Y, then
//! Z.
//!
//! A body's grid never changes shape. An edit empties cells and the occupied
//! bounds shrink inside the same grid, so a cell keeps its coordinates and the
//! origin keeps its place for as long as the body lives. A piece that comes
//! loose is a new body cropped to its own cells.
//!
//! # Materials
//!
//! A cell is the scene's own [`VoxelValue`]: its material slot and its state,
//! which holds the quarter turns and the variant that a presentation's face
//! bindings are looked up by. Nothing in a body narrows it. [`VoxelPalette`] is
//! the separate, smaller encoding a renderer may upload.
//!
//! # Surfaces
//!
//! A body taken from a reconstructed surface keeps it
//! ([`VoxelBody::with_surface`]): its cells have the scene's densities and
//! crossings, and its grid an empty cell on every side, which the surface
//! reads. An edit breaks that surface as the scene's broke
//! ([`crate::SurfaceBreak`]), in the body and in every piece. A body without
//! one is made of cubes.

use std::collections::HashMap;
use std::sync::Arc;

use core_space::{
    ChunkDims, GridId, LocalVoxelCoord, LocalVoxelRegion, VoxelCoord, WorldPos, WorldVec,
};
use core_voxel::VoxelValue;

use crate::body_apart::GluedParts;
use crate::{BrokenSurface, EdgeCrossing, VolumeError, VoxelChunk};

/// One body's identity, kept by the surviving piece through every edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoxelBodyId(pub u64);

/// Where a body's local origin stands in the world, and how it is turned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelBodyPose {
    pub translation: WorldPos,
    /// Unit quaternion in x/y/z/w order.
    pub rotation: [f64; 4],
}

impl VoxelBodyPose {
    pub const IDENTITY: Self = Self::at(WorldPos::ORIGIN);

    /// Unturned, with its origin at `translation`.
    pub const fn at(translation: WorldPos) -> Self {
        Self {
            translation,
            rotation: [0.0, 0.0, 0.0, 1.0],
        }
    }

    /// The world place of a point in the body's frame, in metres.
    pub fn to_world(self, local: [f64; 3]) -> WorldPos {
        let [x, y, z] = rotate(self.rotation, local);
        self.translation + WorldVec::new(x, y, z)
    }

    /// The point of the body's frame, in metres, at a place in the world.
    pub fn to_local(self, world: WorldPos) -> [f64; 3] {
        let [x, y, z, w] = self.rotation;
        let from = world - self.translation;
        rotate([-x, -y, -z, w], [from.x, from.y, from.z])
    }
}

pub(crate) fn rotate([qx, qy, qz, qw]: [f64; 4], [x, y, z]: [f64; 3]) -> [f64; 3] {
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let axis = [qx, qy, qz];
    let twice = cross(axis, [x, y, z]).map(|value| value * 2.0);
    let turned = cross(axis, twice);
    [
        x + twice[0] * qw + turned[0],
        y + twice[1] * qw + turned[1],
        z + twice[2] * qw + turned[2],
    ]
}

/// One count for each kind of fact about a body, raised when that fact changes
/// and never otherwise. A commit raises each at most once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoxelBodyRevisions {
    /// The body moved or turned.
    pub pose: u64,
    /// Cells that stayed solid changed value: drawing changes, collision and
    /// mass do not.
    pub material: u64,
    /// Cells became empty.
    pub occupancy: u64,
}

/// Whether a body is held where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoxelBodyMotion {
    /// It has a support cell left.
    Fixed,
    /// It has none, and is free to fall.
    Moving,
}

/// A body's counts, bounds and revisions at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelBodyState {
    pub solid_count: u32,
    /// The smallest box holding every solid cell; `None` for a body without
    /// one.
    pub occupied: Option<LocalVoxelRegion>,
    /// How many support cells are still solid.
    pub support_count: u32,
    pub revisions: VoxelBodyRevisions,
}

impl VoxelBodyState {
    pub const fn motion(&self) -> VoxelBodyMotion {
        if self.support_count > 0 {
            VoxelBodyMotion::Fixed
        } else {
            VoxelBodyMotion::Moving
        }
    }
}

/// A set of a body's cells, one bit each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellMask {
    dims: ChunkDims,
    /// Rows along x, Y then Z, each starting on a new word.
    words: Vec<u64>,
    count: u32,
}

impl CellMask {
    pub fn new(dims: ChunkDims) -> Self {
        let words = dims.x().div_ceil(64) as usize * dims.y() as usize * dims.z() as usize;
        Self {
            dims,
            words: vec![0; words],
            count: 0,
        }
    }

    pub fn dims(&self) -> ChunkDims {
        self.dims
    }

    /// How many cells are in the set.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// The row of cells along x at `y`, `z`: bit `x % 64` of word `x / 64`.
    pub fn row(&self, y: u32, z: u32) -> &[u64] {
        let width = self.dims.x().div_ceil(64) as usize;
        let start = width * (y as usize + self.dims.y() as usize * z as usize);
        &self.words[start..start + width]
    }

    fn bit(&self, cell: LocalVoxelCoord) -> Option<(usize, u64)> {
        (cell.x < self.dims.x() && cell.y < self.dims.y() && cell.z < self.dims.z())
            .then(|| self.at(cell))
    }

    /// Every word: the grid's cells in storage order, each row padded to whole
    /// words.
    pub(crate) fn words(&self) -> &[u64] {
        &self.words
    }

    /// The word and bit of a cell inside the grid.
    pub(crate) fn at(&self, cell: LocalVoxelCoord) -> (usize, u64) {
        let width = self.dims.x().div_ceil(64) as usize;
        let row = cell.y as usize + self.dims.y() as usize * cell.z as usize;
        (width * row + (cell.x / 64) as usize, 1 << (cell.x % 64))
    }

    /// The words that hold `region`, each with the bits inside it.
    pub(crate) fn words_of(&self, region: LocalVoxelRegion) -> Vec<(usize, u64)> {
        let (min, max) = (region.min, region.max);
        let mut words = Vec::new();
        for z in min.z..max.z {
            for y in min.y..max.y {
                for column in min.x / 64..max.x.div_ceil(64) {
                    let from = min.x.max(column * 64) - column * 64;
                    let to = max.x.min(column * 64 + 64) - column * 64;
                    let bits = u64::MAX >> (64 - (to - from)) << from;
                    words.push((self.at(LocalVoxelCoord::new(column * 64, y, z)).0, bits));
                }
            }
        }
        words
    }

    /// The cells that are the set bits of `bits` in `word`.
    pub(crate) fn cells_of(
        &self,
        word: usize,
        bits: u64,
    ) -> impl Iterator<Item = LocalVoxelCoord> + use<> {
        let width = self.dims.x().div_ceil(64) as usize;
        let rows = self.dims.y() as usize;
        let row = word / width;
        std::iter::successors((bits != 0).then_some(bits), |rest| {
            let rest = rest & (rest - 1);
            (rest != 0).then_some(rest)
        })
        .map(move |rest| {
            LocalVoxelCoord::new(
                (word % width) as u32 * 64 + rest.trailing_zeros(),
                (row % rows) as u32,
                (row / rows) as u32,
            )
        })
    }

    /// Visit the words beside `word` with the cells there that touch `bits` of
    /// it by a face. Cells of `word` itself are not visited.
    pub(crate) fn beside_words(&self, word: usize, bits: u64, mut visit: impl FnMut(usize, u64)) {
        let width = self.dims.x().div_ceil(64) as usize;
        let layer = width * self.dims.y() as usize;
        let (column, in_layer) = (word % width, word % layer);
        if column > 0 && bits & 1 != 0 {
            visit(word - 1, 1 << 63);
        }
        if column + 1 < width && bits >> 63 != 0 {
            visit(word + 1, 1);
        }
        if in_layer >= width {
            visit(word - width, bits);
        }
        if in_layer + width < layer {
            visit(word + width, bits);
        }
        if word >= layer {
            visit(word - layer, bits);
        }
        if word + layer < self.words.len() {
            visit(word + layer, bits);
        }
    }

    /// The bits of `word` that touch a set bit of `cells` by a face.
    pub(crate) fn beside(&self, cells: &[u64], word: usize) -> u64 {
        let mut touching = cells[word] << 1 | cells[word] >> 1;
        self.beside_words(word, u64::MAX, |beside, reached| {
            // The word to a side is met by one bit of each.
            touching |= match reached {
                1 => cells[beside] << 63,
                bits if bits == 1 << 63 => cells[beside] >> 63,
                _ => cells[beside],
            };
        });
        touching
    }

    /// The cells of the set and all that share at least a corner with one.
    pub fn grown(&self) -> Self {
        let width = self.dims.x().div_ceil(64) as usize;
        let layer = width * self.dims.y() as usize;
        let last = u64::MAX >> (width as u32 * 64 - self.dims.x());
        let rows = self.words.chunks_exact(width).flat_map(|row| {
            (0..width).map(move |at| {
                let before = at.checked_sub(1).map_or(0, |at| row[at] >> 63);
                let after = row.get(at + 1).map_or(0, |next| next << 63);
                let all = row[at] | row[at] << 1 | row[at] >> 1 | before | after;
                all & if at + 1 == width { last } else { u64::MAX }
            })
        });
        let mut words: Vec<u64> = rows.collect();
        // Then along y, within each layer, and along z.
        for (span, step) in [(layer, width), (words.len(), layer)] {
            for part in words.chunks_exact_mut(span) {
                let from = part.to_vec();
                for (at, word) in part.iter_mut().enumerate() {
                    let before = at.checked_sub(step).map_or(0, |at| from[at]);
                    *word |= before | from.get(at + step).copied().unwrap_or(0);
                }
            }
        }
        let count = words.iter().map(|word| word.count_ones()).sum();
        Self {
            dims: self.dims,
            words,
            count,
        }
    }

    /// Whether `cell` is in the set; false outside the grid.
    pub fn contains(&self, cell: LocalVoxelCoord) -> bool {
        self.bit(cell)
            .is_some_and(|(word, bit)| self.words[word] & bit != 0)
    }

    /// Add `cell`. Returns whether it was new; a cell outside the grid is not
    /// added.
    pub fn insert(&mut self, cell: LocalVoxelCoord) -> bool {
        let Some((word, bit)) = self.bit(cell) else {
            return false;
        };
        let new = self.words[word] & bit == 0;
        self.words[word] |= bit;
        self.count += u32::from(new);
        new
    }

    /// Take `cell` out. Returns whether it was there.
    pub fn remove(&mut self, cell: LocalVoxelCoord) -> bool {
        let held = self.contains(cell);
        if let (true, Some((word, bit))) = (held, self.bit(cell)) {
            self.words[word] &= !bit;
            self.count -= 1;
        }
        held
    }

    /// The cells in the set, X-fastest, then Y, then Z.
    pub fn iter(&self) -> impl Iterator<Item = LocalVoxelCoord> + '_ {
        self.words
            .iter()
            .enumerate()
            .flat_map(|(word, &bits)| self.cells_of(word, bits))
    }
}

/// Small numbers for the distinct cell values of a body, for a renderer that
/// uploads less than a whole [`VoxelValue`] per cell.
///
/// Entry 0 is always empty. Entries are only added, so a number means the same
/// value for as long as the body lives, and a piece starts with its parent's
/// palette, so its cells keep their numbers. Two different values never share
/// one: a palette past 256 entries needs wider indices, not a second meaning
/// for a byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoxelPalette {
    values: Vec<VoxelValue>,
    entries: HashMap<VoxelValue, u32>,
}

impl Default for VoxelPalette {
    fn default() -> Self {
        Self {
            values: vec![VoxelValue::EMPTY],
            entries: HashMap::from([(VoxelValue::EMPTY, 0)]),
        }
    }
}

impl VoxelPalette {
    /// Every value, by entry.
    pub fn values(&self) -> &[VoxelValue] {
        &self.values
    }

    /// The entry of a value the body has held.
    pub fn entry(&self, value: VoxelValue) -> Option<u32> {
        self.entries.get(&value).copied()
    }

    fn add(&mut self, value: VoxelValue) {
        let next = self.values.len() as u32;
        if let std::collections::hash_map::Entry::Vacant(entry) = self.entries.entry(value) {
            entry.insert(next);
            self.values.push(value);
        }
    }
}

/// A destructible voxel object. See the [module](self) for its coordinates and
/// materials.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelBody {
    /// Shared with whoever meshes them, and with the bodies of its kind.
    cells: Arc<VoxelChunk>,
    pub(crate) known: Arc<Known>,
    cell_size: f64,
    texture_origin: VoxelCoord,
    /// How many six-connected pieces the solid cells are in, when the last
    /// split found out and no cell has left since.
    pub(crate) pieces: Option<u32>,
    pose: VoxelBodyPose,
    pub(crate) revisions: VoxelBodyRevisions,
    kind: Option<VoxelBodyKind>,
    parts: Option<Arc<GluedParts>>,
    /// Where its brittle cells crack; its pieces have the same.
    pub(crate) grain: u64,
}

/// Objects of one kind are copies of one body and share all but their pose, as
/// long as no cell of theirs changes. What is made of the cells of one, such
/// as a mesh or a collision shape, serves them all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoxelBodyKind(pub u64);

/// What is known of a body's cells beside their values.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Known {
    pub palette: VoxelPalette,
    solid: CellMask,
    support: CellMask,
    protected: CellMask,
    /// How many solid cells stand in each plane across x, y and z, so the
    /// occupied bounds follow an edit without a scan of the grid.
    planes: [Vec<u32>; 3],
}

impl VoxelBody {
    /// A body of `dims` cells of `cell_size` metres from its values, X-fastest.
    /// It stands at the origin without support.
    pub fn new(
        dims: ChunkDims,
        cell_size: f64,
        values: &[VoxelValue],
    ) -> Result<Self, VolumeError> {
        let cells = VoxelChunk::from_values(GridId::new(0), dims, values)?;
        let mut palette = VoxelPalette::default();
        let mut solid = CellMask::new(dims);
        let mut planes = dims.to_array().map(|size| vec![0; size as usize]);
        for (cell, value) in cells.iter().filter(|(_, value)| value.is_solid()) {
            palette.add(value);
            solid.insert(cell);
            for (plane, at) in planes.iter_mut().zip(cell.to_array()) {
                plane[at as usize] += 1;
            }
        }
        Ok(Self {
            cells: Arc::new(cells),
            known: Arc::new(Known {
                palette,
                solid,
                support: CellMask::new(dims),
                protected: CellMask::new(dims),
                planes,
            }),
            cell_size,
            texture_origin: VoxelCoord::ORIGIN,
            pieces: None,
            pose: VoxelBodyPose::IDENTITY,
            revisions: VoxelBodyRevisions::default(),
            kind: None,
            parts: None,
            grain: 0,
        })
    }

    /// Construct a cropped piece directly from its solid cells and parent
    /// palette without allocating a dense `Vec<VoxelValue>` or re-scanning
    /// empty cells.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_piece(
        dims: ChunkDims,
        cell_size: f64,
        palette: VoxelPalette,
        cells: impl IntoIterator<Item = (LocalVoxelCoord, VoxelValue, bool, bool)>,
    ) -> Self {
        let mut chunk = VoxelChunk::new(GridId::new(0), dims);
        let mut solid = CellMask::new(dims);
        let mut support = CellMask::new(dims);
        let mut protected = CellMask::new(dims);
        let mut planes = dims.to_array().map(|size| vec![0; size as usize]);
        for (at, value, is_support, is_protected) in cells {
            chunk.set(at, value).expect("piece cell in bounds");
            solid.insert(at);
            if is_support {
                support.insert(at);
            }
            if is_protected {
                protected.insert(at);
            }
            for (plane, coord) in planes.iter_mut().zip(at.to_array()) {
                plane[coord as usize] += 1;
            }
        }
        Self {
            cells: Arc::new(chunk),
            known: Arc::new(Known {
                palette,
                solid,
                support,
                protected,
                planes,
            }),
            cell_size,
            texture_origin: VoxelCoord::ORIGIN,
            pieces: None,
            pose: VoxelBodyPose::IDENTITY,
            revisions: VoxelBodyRevisions::default(),
            kind: None,
            parts: None,
            grain: 0,
        }
    }

    /// Glued together from parts, as its pieces are.
    pub fn with_parts(mut self, parts: Arc<GluedParts>) -> Self {
        self.parts = Some(parts);
        self
    }

    pub fn parts(&self) -> Option<&Arc<GluedParts>> {
        self.parts.as_ref()
    }

    pub(crate) fn grain(&self) -> u64 {
        self.grain
    }

    /// The same body as the one all objects of `kind` are copies of: a clone of
    /// it costs no more for more cells.
    pub fn of_kind(mut self, kind: VoxelBodyKind) -> Self {
        self.kind = Some(kind);
        self
    }

    /// The kind it is an unchanged copy of.
    pub fn kind(&self) -> Option<VoxelBodyKind> {
        self.kind
    }

    /// The same body held by the solid cells among `cells`. It stays fixed
    /// while one of them is left.
    pub fn with_support(mut self, cells: impl IntoIterator<Item = LocalVoxelCoord>) -> Self {
        let mut support = CellMask::new(self.dims());
        for cell in cells {
            if self.solid().contains(cell) {
                support.insert(cell);
            }
        }
        Arc::make_mut(&mut self.known).support = support;
        self
    }

    /// The same body with the solid cells among `cells` proof against every
    /// brush. They can still leave with a piece that comes loose, and stay
    /// protected in it.
    pub fn with_protected(mut self, cells: impl IntoIterator<Item = LocalVoxelCoord>) -> Self {
        let mut protected = CellMask::new(self.dims());
        for cell in cells {
            if self.solid().contains(cell) {
                protected.insert(cell);
            }
        }
        Arc::make_mut(&mut self.known).protected = protected;
        self
    }

    /// The same body standing at `pose`.
    pub fn with_pose(mut self, pose: VoxelBodyPose) -> Self {
        self.pose = pose;
        self
    }

    /// The same body with its textures placed as if cell `(0, 0, 0)` were cell
    /// `origin` of a scene.
    pub fn with_texture_origin(mut self, origin: VoxelCoord) -> Self {
        self.texture_origin = origin;
        self
    }

    /// The same body on a reconstructed surface: a signed density for every
    /// cell, X-fastest, and the crossings known of the edges between them, each
    /// by its lower cell and axis. The cells on the sides of the grid are empty.
    /// The surface a body's [`cells`](Self::cells) have makes it again.
    pub fn with_surface(
        mut self,
        densities: &[f32],
        crossings: impl IntoIterator<Item = (LocalVoxelCoord, usize, EdgeCrossing)>,
    ) -> Result<Self, VolumeError> {
        let cells = Arc::make_mut(&mut self.cells);
        cells.set_densities(Some(densities))?;
        let dims = cells.dims();
        for (cell, axis, crossing) in crossings {
            let mut upper = cell.to_array();
            if let Some(at) = upper.get_mut(axis) {
                *at = at.saturating_add(1);
            }
            let [x, y, z] = upper;
            let local = LocalVoxelCoord::new(x, y, z);
            if !cells.in_bounds(local) {
                return Err(VolumeError::OutOfBounds { local, dims });
            }
            cells.set_edge_crossing(cell, axis, Some(crossing))?;
        }
        Ok(self)
    }

    /// The same body with its surface broken where its cells were taken from
    /// others, by a break at texture addresses.
    pub fn with_break(mut self, broken: &BrokenSurface) -> Self {
        self.break_surface(std::iter::empty(), broken);
        self
    }

    /// Whether the body has a reconstructed surface; else it is made of cubes.
    pub fn has_surface(&self) -> bool {
        self.cells.has_densities()
    }

    pub fn dims(&self) -> ChunkDims {
        self.cells.dims()
    }

    /// The edge of a cell in metres.
    pub fn cell_size(&self) -> f64 {
        self.cell_size
    }

    /// The value of every cell.
    pub fn cells(&self) -> &Arc<VoxelChunk> {
        &self.cells
    }

    /// The value at `cell`: empty outside the grid.
    pub fn value(&self, cell: LocalVoxelCoord) -> VoxelValue {
        self.cells.get(cell).unwrap_or_default()
    }

    /// The solid cells.
    pub fn solid(&self) -> &CellMask {
        &self.known.solid
    }

    /// Has some support cells hold it no more.
    pub(crate) fn let_go(&mut self, cells: &[LocalVoxelCoord]) {
        let support = &mut Arc::make_mut(&mut self.known).support;
        for &cell in cells {
            support.remove(cell);
        }
    }

    /// The support cells that are still solid. A body without any is free.
    pub fn support(&self) -> &CellMask {
        &self.known.support
    }

    /// The cells no brush removes ([`VoxelBody::with_protected`]).
    pub fn protected(&self) -> &CellMask {
        &self.known.protected
    }

    pub fn palette(&self) -> &VoxelPalette {
        &self.known.palette
    }

    /// The cell that cell `(0, 0, 0)` is for placing textures: tile coordinates
    /// come from a cell's coordinates plus this
    /// (`svc_mesh::texture_mapping::voxel_tile_offset`). A body taken from a
    /// scene keeps the address it came from and a piece its place in its
    /// parent, so a texture does not jump when either comes loose.
    pub fn texture_origin(&self) -> VoxelCoord {
        self.texture_origin
    }

    pub fn pose(&self) -> VoxelBodyPose {
        self.pose
    }

    /// Move the body. An edit places its pieces from this pose, so a simulated
    /// body takes its solver's pose before it is edited.
    pub fn set_pose(&mut self, pose: VoxelBodyPose) {
        if self.pose != pose {
            self.pose = pose;
            self.revisions.pose += 1;
        }
    }

    pub fn revisions(&self) -> VoxelBodyRevisions {
        self.revisions
    }

    /// The smallest box holding every solid cell; `None` when none is left.
    pub fn occupied(&self) -> Option<LocalVoxelRegion> {
        let mut min = [0; 3];
        let mut max = [0; 3];
        for (axis, plane) in self.known.planes.iter().enumerate() {
            min[axis] = plane.iter().position(|&count| count > 0)? as u32;
            max[axis] = plane.iter().rposition(|&count| count > 0)? as u32 + 1;
        }
        let corner = |[x, y, z]: [u32; 3]| LocalVoxelCoord::new(x, y, z);
        Some(LocalVoxelRegion::new(corner(min), corner(max)))
    }

    pub fn state(&self) -> VoxelBodyState {
        VoxelBodyState {
            solid_count: self.solid().count(),
            occupied: self.occupied(),
            support_count: self.support().count(),
            revisions: self.revisions,
        }
    }

    /// A cell's minimum corner in the body's frame, in metres.
    pub fn cell_min(&self, cell: LocalVoxelCoord) -> [f64; 3] {
        cell.to_array().map(|at| f64::from(at) * self.cell_size)
    }

    /// A cell's centre in the body's frame, in metres.
    pub fn cell_center(&self, cell: LocalVoxelCoord) -> [f64; 3] {
        cell.to_array()
            .map(|at| (f64::from(at) + 0.5) * self.cell_size)
    }

    /// The solid cell with its centre nearest a point of the body's frame, and
    /// how far that is, both in metres. It looks around the point first, so it
    /// costs by the distance and not by the grid. `None` for a body without a
    /// solid cell.
    pub fn nearest_cell(&self, local: [f64; 3]) -> Option<(LocalVoxelCoord, f64)> {
        let occupied = self.occupied()?;
        let (first, end) = (occupied.min.to_array(), occupied.max.to_array());
        // In cells, from cell centre to cell centre.
        let at = local.map(|at| at / self.cell_size - 0.5);
        let apart = |cell: [f64; 3]| {
            let away = |axis: usize| (cell[axis] - at[axis]).powi(2);
            (away(0) + away(1) + away(2)).sqrt()
        };
        let edge = |axis: usize| at[axis].clamp(f64::from(first[axis]), f64::from(end[axis] - 1));
        let mut reach = apart(std::array::from_fn(edge)) + 1.0;
        loop {
            // Every cell within `reach`, and some a little farther.
            let from = |axis: usize| (at[axis] - reach).ceil().max(f64::from(first[axis])) as u32;
            let to =
                |axis: usize| (at[axis] + reach + 1.0).floor().min(f64::from(end[axis])) as u32;
            let region = LocalVoxelRegion::new(
                LocalVoxelCoord::new(from(0), from(1), from(2)),
                LocalVoxelCoord::new(to(0), to(1), to(2)),
            );
            let solid = self.solid();
            let nearest = solid
                .words_of(region)
                .into_iter()
                .flat_map(|(word, bits)| solid.cells_of(word, bits & solid.words[word]))
                .map(|cell| (cell, apart(cell.to_array().map(f64::from))))
                .min_by(|(_, a), (_, b)| a.total_cmp(b));
            if let Some((cell, cells)) =
                nearest.filter(|&(_, cells)| cells <= reach || region == occupied)
            {
                return Some((cell, cells * self.cell_size));
            }
            reach *= 2.0;
        }
    }

    /// Empty the solid cells among `cells`, and say of each what it was.
    pub(crate) fn vacate(
        &mut self,
        cells: &[LocalVoxelCoord],
        mut left: impl FnMut(LocalVoxelCoord, VoxelValue),
    ) {
        if !cells.iter().any(|&cell| self.solid().contains(cell)) {
            return;
        }
        self.kind = None;
        self.pieces = None;
        // Once for all of them: a copy is made here of what others share.
        let (grid, known) = (
            Arc::make_mut(&mut self.cells),
            Arc::make_mut(&mut self.known),
        );
        for &cell in cells {
            if !known.solid.remove(cell) {
                continue;
            }
            known.support.remove(cell);
            known.protected.remove(cell);
            for (plane, at) in known.planes.iter_mut().zip(cell.to_array()) {
                plane[at as usize] -= 1;
            }
            let value = grid.get(cell).unwrap_or_default();
            grid.set(cell, VoxelValue::EMPTY)
                .expect("a solid cell is inside the grid");
            left(cell, value);
        }
    }

    /// Give a solid cell another solid value. Returns the value it had, or
    /// `None` when nothing changed.
    pub(crate) fn repaint(
        &mut self,
        cell: LocalVoxelCoord,
        value: VoxelValue,
    ) -> Option<VoxelValue> {
        let before = self.value(cell);
        if before.is_empty() || value.is_empty() || before == value {
            return None;
        }
        self.kind = None;
        if self.palette().entry(value).is_none() {
            Arc::make_mut(&mut self.known).palette.add(value);
        }
        Arc::make_mut(&mut self.cells)
            .set(cell, value)
            .expect("a solid cell is inside the grid");
        Some(before)
    }

    /// Break the surface where the `vacated` cells left it, by a break at
    /// texture addresses.
    pub(crate) fn break_surface(
        &mut self,
        vacated: impl Iterator<Item = LocalVoxelCoord>,
        broken: &BrokenSurface,
    ) {
        const INSIDE: &str = "a surface's cells are inside its grid";
        let origin = self.texture_origin.to_array();
        let local = |at: [i64; 3]| {
            let [x, y, z] = std::array::from_fn(|axis| (at[axis] - origin[axis]) as u32);
            LocalVoxelCoord::new(x, y, z)
        };
        self.kind = None;
        let cells = Arc::make_mut(&mut self.cells);
        for cell in vacated {
            for axis in 0..3 {
                let mut lower = cell.to_array();
                lower[axis] -= 1;
                for [x, y, z] in [cell.to_array(), lower] {
                    let edge = LocalVoxelCoord::new(x, y, z);
                    cells.set_edge_crossing(edge, axis, None).expect(INSIDE);
                }
            }
        }
        for &(at, density) in &broken.densities {
            // Those past the grid touch no cell of the body.
            if cells.in_bounds(local(at)) {
                cells.set_density(local(at), density).expect(INSIDE);
            }
        }
        for &(at, axis, crossing) in &broken.crossings {
            let crossing = Some(crossing);
            cells
                .set_edge_crossing(local(at), axis, crossing)
                .expect(INSIDE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(x: u32, y: u32, z: u32) -> LocalVoxelCoord {
        LocalVoxelCoord::new(x, y, z)
    }

    #[test]
    fn a_grown_set_holds_all_that_share_a_corner() {
        let dims = ChunkDims::new(130, 5, 4).unwrap();
        let mut mask = CellMask::new(dims);
        for cell in [l(0, 0, 0), l(63, 2, 1), l(64, 4, 3), l(129, 3, 2)] {
            mask.insert(cell);
        }
        let mut near = CellMask::new(dims);
        for cell in mask.iter() {
            for at in 0..27 {
                let along = |at: u32, step: u32| (at + step).wrapping_sub(1);
                near.insert(l(
                    along(cell.x, at % 3),
                    along(cell.y, at / 3 % 3),
                    along(cell.z, at / 9),
                ));
            }
        }
        assert_eq!(mask.grown(), near);
    }

    /// The search that widens finds what looking at every cell does, from
    /// inside, beside and far off a body with few cells left.
    #[test]
    fn the_nearest_cell_is_the_nearest_of_all() {
        let dims = ChunkDims::new(70, 20, 30).unwrap();
        let values: Vec<_> = (0..dims.volume())
            .map(|at| VoxelValue::solid_raw(u16::from(at * 7919 % 997 == 0)))
            .collect();
        let body = VoxelBody::new(dims, 0.25, &values).unwrap();
        for at in 0..400_i32 {
            let local = [at * 37 % 101 - 40, at * 53 % 47 - 20, at * 71 % 59 - 25]
                .map(|at| f64::from(at) * 0.5 + 0.1);
            let apart = |cell| {
                let away = std::iter::zip(body.cell_center(cell), local);
                away.map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt()
            };
            let nearest = body.solid().iter().map(apart).fold(f64::MAX, f64::min);
            let (cell, found) = body.nearest_cell(local).unwrap();
            assert!((found - nearest).abs() < 1e-9, "{local:?}");
            assert!((apart(cell) - nearest).abs() < 1e-9, "{local:?}");
        }
    }

    #[test]
    fn values_arrive_x_fastest_and_the_first_cell_starts_at_the_origin() {
        let dims = ChunkDims::new(3, 2, 1).unwrap();
        let values: Vec<_> = (0..6)
            .map(|at| match at {
                0 => VoxelValue::EMPTY,
                slot => VoxelValue::solid_raw(slot),
            })
            .collect();
        let body = VoxelBody::new(dims, 0.125, &values).unwrap();
        assert_eq!(body.value(l(2, 0, 0)), VoxelValue::solid_raw(2));
        assert_eq!(body.value(l(0, 1, 0)), VoxelValue::solid_raw(3));
        assert_eq!(body.value(l(3, 0, 0)), VoxelValue::EMPTY, "outside");
        assert_eq!(body.cell_min(l(0, 0, 0)), [0.0; 3]);
        assert_eq!(body.cell_center(l(2, 1, 0)), [0.3125, 0.1875, 0.0625]);
        let state = body.state();
        assert_eq!(state.solid_count, 5);
        assert_eq!(state.motion(), VoxelBodyMotion::Moving);
        assert!(VoxelBody::new(dims, 0.125, &values[1..]).is_err());
    }

    #[test]
    fn bounds_shrink_with_the_cells_and_an_empty_body_has_none() {
        let dims = ChunkDims::new(4, 3, 2).unwrap();
        let mut values = vec![VoxelValue::EMPTY; 24];
        let solid = [l(0, 1, 0), l(3, 1, 1)];
        for cell in solid {
            values[(cell.x + 4 * (cell.y + 3 * cell.z)) as usize] = VoxelValue::solid_raw(1);
        }
        let mut body = VoxelBody::new(dims, 1.0, &values).unwrap();
        assert_eq!(
            body.occupied(),
            Some(LocalVoxelRegion::new(l(0, 1, 0), l(4, 2, 2)))
        );
        let mut left = Vec::new();
        for _ in 0..2 {
            body.vacate(&solid[..1], |cell, value| left.push((cell, value)));
        }
        assert_eq!(left, [(solid[0], VoxelValue::solid_raw(1))]);
        assert_eq!(body.occupied(), Some(LocalVoxelRegion::of(solid[1])));
        body.vacate(&solid[1..], |_, _| {});
        assert_eq!(body.occupied(), None);
        assert_eq!(body.state().solid_count, 0);
    }

    #[test]
    fn a_mask_wider_than_a_word_lists_its_cells_in_storage_order() {
        let mut mask = CellMask::new(ChunkDims::new(70, 2, 2).unwrap());
        let cells = [
            l(0, 0, 0),
            l(63, 0, 0),
            l(64, 0, 0),
            l(69, 1, 0),
            l(5, 0, 1),
        ];
        for cell in cells.iter().rev() {
            assert!(mask.insert(*cell));
            assert!(!mask.insert(*cell));
        }
        assert!(!mask.insert(l(70, 0, 0)), "outside the grid");
        assert_eq!(mask.iter().collect::<Vec<_>>(), cells);
        assert_eq!(mask.row(0, 0), [1 | 1 << 63, 1]);
        assert!(mask.remove(l(64, 0, 0)));
        assert!(!mask.remove(l(64, 0, 0)));
        assert_eq!(mask.count(), 4);
    }

    #[test]
    fn support_is_the_solid_cells_named() {
        let dims = ChunkDims::new(2, 1, 1).unwrap();
        let body = VoxelBody::new(dims, 1.0, &[VoxelValue::EMPTY, VoxelValue::solid_raw(1)])
            .unwrap()
            .with_support([l(0, 0, 0), l(9, 0, 0)]);
        assert_eq!(body.support().count(), 0, "neither holds anything");
        let body = body.with_support([l(1, 0, 0)]);
        assert_eq!(body.state().motion(), VoxelBodyMotion::Fixed);
    }

    #[test]
    fn only_a_move_raises_the_pose_revision_and_a_pose_goes_both_ways() {
        let dims = ChunkDims::cubic(1).unwrap();
        let mut body = VoxelBody::new(dims, 1.0, &[VoxelValue::solid_raw(1)]).unwrap();
        let half = std::f64::consts::FRAC_1_SQRT_2;
        // A quarter turn about +Y carries +X to -Z.
        let pose = VoxelBodyPose {
            translation: WorldPos::new(1.0, 2.0, 3.0),
            rotation: [0.0, half, 0.0, half],
        };
        body.set_pose(pose);
        body.set_pose(pose);
        assert_eq!(
            body.revisions(),
            VoxelBodyRevisions {
                pose: 1,
                ..Default::default()
            }
        );
        let world = pose.to_world([2.0, 0.0, 0.0]);
        assert!((world.x - 1.0).abs() < 1e-12 && (world.z - 1.0).abs() < 1e-12);
        let local = pose.to_local(world);
        assert!((local[0] - 2.0).abs() < 1e-12 && local[2].abs() < 1e-12);
    }

    #[test]
    fn bodies_of_a_kind_share_their_cells_until_one_is_cut() {
        use crate::{VoxelBodies, VoxelBodyPlan};
        let dims = ChunkDims::new(4, 1, 1).unwrap();
        let value = VoxelValue::solid_raw(1);
        let made = VoxelBody::new(dims, 0.25, &[value; 4]).unwrap();
        let chair = made.with_support([l(0, 0, 0)]).of_kind(VoxelBodyKind(7));
        let mut bodies = VoxelBodies::default();
        let [one, other] = [0; 2].map(|_| bodies.insert(chair.clone()));
        let shares = |bodies: &VoxelBodies, id| {
            let body = bodies.get(id).unwrap();
            let shares = Arc::ptr_eq(&body.cells, &chair.cells);
            assert_eq!(shares, Arc::ptr_eq(&body.known, &chair.known));
            assert_eq!(body.kind(), shares.then_some(VoxelBodyKind(7)));
            shares
        };
        assert!(shares(&bodies, one) && shares(&bodies, other));
        let plan = VoxelBodyPlan {
            destroyed: vec![l(3, 0, 0)],
            ..VoxelBodyPlan::default()
        };
        bodies.commit(one, &plan).expect("a cut");
        assert!(!shares(&bodies, one) && shares(&bodies, other));
        assert_eq!(bodies.get(one).unwrap().state().solid_count, 3);
        assert_eq!(bodies.get(other).unwrap().state().solid_count, 4);
        let paint = VoxelValue::solid_raw(2);
        let plan = VoxelBodyPlan {
            repainted: vec![(l(1, 0, 0), paint)],
            ..VoxelBodyPlan::default()
        };
        bodies.commit(other, &plan).expect("a coat");
        assert!(!shares(&bodies, other));
        assert_eq!(chair.value(l(1, 0, 0)), value);
    }
}
