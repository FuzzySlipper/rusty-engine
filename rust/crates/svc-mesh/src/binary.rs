//! Binary greedy meshing of cube cells: bitboard words instead of cells.
//!
//! A box of cells and the one-cell halo around it become bitboards, one
//! word per row of cells along each axis: which cells occlude, which are
//! see-through, and the bits of each cell's kind (its material slot and
//! state). A cell of a reconstructed material has no faces here, and shades
//! corners. It hides no cube's face, for its surface need not cover that,
//! but those a see-through cube shows it where nothing else is to be seen
//! ([`TypedBoards::covered_by_smooth`]). A face is visible where a word of solid cells has a clear bit in
//! the word across the face, a corner's occlusion level is two bits worked
//! out for a whole row at a time, and faces merge where a row's words agree
//! with themselves one cell along and with the next row.
//!
//! Boxes up to [`MAX_U64_EDGE`] cells along every axis run on 64-bit words;
//! wider boxes up to [`MAX_EDGE`] (including 64³ chunks and 32³ chunks'
//! half-cube relief) run on 128-bit words in one pass without splitting
//! across midplanes.
//!
//! The rectangles are those of [`crate::greedy_merge_faces`], in its order:
//! the first open face of a plane starts one, which grows along `u` and then
//! by whole rows along `v`. A chunk's payload is the same whichever made it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign, Not, Shl, Shr};
use std::sync::LazyLock;

use core_space::Direction6;
use core_voxel::{SideCover, VoxelShape, VoxelValue};
use svc_cube_faces::{in_plane_axes, Cut};
use svc_volume::CellRow;

use crate::{Quad, SurfaceMeshOptions, OPEN_CORNERS};

/// The longest edge of a box of cells whose rows fit a 64-bit word with their
/// halo.
const MAX_U64_EDGE: usize = 62;

/// The longest edge of a box of cells whose rows fit a word with their halo.
pub(crate) const MAX_EDGE: usize = 126;

/// The visible faces of a box of cells, merged.
pub(crate) struct MergedFaces {
    /// Ordered by slot, state, direction, plane, corner levels and place.
    pub quads: Vec<Quad>,
    /// Visible unit faces before merging.
    pub source_faces: u32,
    /// Faces a neighbour hides.
    pub faces_culled: u32,
}

trait Word:
    Copy
    + Default
    + PartialEq
    + BitAnd<Output = Self>
    + BitAndAssign
    + BitOr<Output = Self>
    + BitOrAssign
    + BitXor<Output = Self>
    + BitXorAssign
    + Not<Output = Self>
    + Shl<usize, Output = Self>
    + Shr<usize, Output = Self>
{
    const BITS: usize;
    const ZERO: Self;
    const ONE: Self;
    const MAX: Self;

    fn trailing_zeros(self) -> u32;
    fn trailing_ones(self) -> u32;
    fn count_ones(self) -> u32;
    fn low_bit(self, bit: u32) -> u8;
    /// The low `half` bits of every `2 * half`.
    fn transpose_mask(half: usize) -> Self;
}

impl Word for u64 {
    const BITS: usize = 64;
    const ZERO: Self = 0;
    const ONE: Self = 1;
    const MAX: Self = u64::MAX;

    #[inline]
    fn trailing_zeros(self) -> u32 {
        u64::trailing_zeros(self)
    }

    #[inline]
    fn trailing_ones(self) -> u32 {
        u64::trailing_ones(self)
    }

    #[inline]
    fn count_ones(self) -> u32 {
        u64::count_ones(self)
    }

    #[inline]
    fn low_bit(self, bit: u32) -> u8 {
        ((self >> bit) & 1) as u8
    }

    #[inline]
    fn transpose_mask(half: usize) -> Self {
        u64::MAX / ((1_u64 << half) + 1)
    }
}

impl Word for u128 {
    const BITS: usize = 128;
    const ZERO: Self = 0;
    const ONE: Self = 1;
    const MAX: Self = u128::MAX;

    #[inline]
    fn trailing_zeros(self) -> u32 {
        u128::trailing_zeros(self)
    }

    #[inline]
    fn trailing_ones(self) -> u32 {
        u128::trailing_ones(self)
    }

    #[inline]
    fn count_ones(self) -> u32 {
        u128::count_ones(self)
    }

    #[inline]
    fn low_bit(self, bit: u32) -> u8 {
        ((self >> bit) & 1) as u8
    }

    #[inline]
    fn transpose_mask(half: usize) -> Self {
        u128::MAX / ((1_u128 << half) + 1)
    }
}

/// One bit per cell of the padded box, as rows along each axis.
///
/// The faces across an axis are read as rows along their `u` with one row
/// per `v` ([`in_plane_axes`]), so each axis has its own copy, in the order
/// its transpose leaves it ([`TypedBoards::row_steps`]).
struct Board<W> {
    /// Bits along y, by x then z: the faces across x.
    across_x: Vec<W>,
    /// Bits along z, by x then y: the faces across y.
    across_y: Vec<W>,
    /// Bits along x, by z then y: the faces across z.
    across_z: Vec<W>,
}

impl<W> Default for Board<W> {
    fn default() -> Self {
        Self {
            across_x: Vec::new(),
            across_y: Vec::new(),
            across_z: Vec::new(),
        }
    }
}

impl<W> Board<W> {
    fn across(&self, axis: usize) -> &[W] {
        match axis {
            0 => &self.across_x,
            1 => &self.across_y,
            _ => &self.across_z,
        }
    }
}

/// One plane of faces, by row of the padded box. What a row holds but for
/// `open` is read only where it has open faces, so a plane's is written over
/// the last one's.
struct Plane<W> {
    /// The faces no rectangle covers yet.
    open: Vec<W>,
    /// Faces like the next one along their row.
    along: Vec<W>,
    /// Faces like the one in the next row.
    next: Vec<W>,
    /// The low and high bits of the *closing* of each corner (3 less its
    /// level), so an open face's are clear, in `cube_corner_levels`' order.
    levels: Vec<[W; 8]>,
}

impl<W: Word> Default for Plane<W> {
    fn default() -> Self {
        Self {
            open: Vec::new(),
            along: Vec::new(),
            next: Vec::new(),
            levels: Vec::new(),
        }
    }
}

impl<W: Word> Plane<W> {
    fn prepare(&mut self, rows: usize) {
        if self.open.len() < rows {
            self.open.resize(rows, W::ZERO);
            self.along.resize(rows, W::ZERO);
            self.next.resize(rows, W::ZERO);
            self.levels.resize(rows, [W::ZERO; 8]);
        }
        self.levels[..rows].fill([W::ZERO; 8]);
    }
}

/// The bitboards of one box of cells, kept to be filled again.
struct TypedBoards<W: Word> {
    /// Cells along each axis, without and with the halo.
    size: [usize; 3],
    padded: [usize; 3],
    occluding: Board<W>,
    see_through: Board<W>,
    any_see_through: bool,
    /// The occluding cells of reconstructed materials.
    shading: Board<W>,
    any_shading: bool,
    /// All reconstructed cells, as rows along x.
    smooth: Vec<W>,
    any_smooth: bool,
    /// The bits of each solid cell's index into `kinds`.
    kind_bits: Vec<Board<W>>,
    kind_boards: usize,
    kinds: Vec<Kind>,
    kind_index: BTreeMap<u32, u32>,
    /// The kinds met lately, by a hash of their encoding.
    recent: Vec<(u32, u32)>,
    /// The cells that are cut, those of the halo too. They stand in none of
    /// the boards above: their sides are in those below, by
    /// [`Direction6::ALL`], and the rest of them is `cut_faces`.
    cut_cells: Vec<CutCell>,
    whole_sides: [Board<W>; 6],
    /// Sides that cover all or half of what is beside them.
    covered_sides: [Board<W>; 6],
    /// Merged quads by kind, and one plane's.
    by_kind: Vec<Vec<Quad>>,
    plane: Vec<(u32, u8, Quad)>,
    plane_faces: Plane<W>,
}

impl<W: Word> Default for TypedBoards<W> {
    fn default() -> Self {
        Self {
            size: [0; 3],
            padded: [0; 3],
            occluding: Board::default(),
            see_through: Board::default(),
            any_see_through: false,
            shading: Board::default(),
            any_shading: false,
            smooth: Vec::new(),
            any_smooth: false,
            kind_bits: Vec::new(),
            kind_boards: 0,
            kinds: Vec::new(),
            kind_index: BTreeMap::new(),
            recent: Vec::new(),
            cut_cells: Vec::new(),
            whole_sides: Default::default(),
            covered_sides: Default::default(),
            by_kind: Vec::new(),
            plane: Vec::new(),
            plane_faces: Plane::default(),
        }
    }
}

/// Handle to this thread's bitboards, sized to the box being meshed.
pub(crate) struct Boards<'a>(BoardsKind<'a>);

enum BoardsKind<'a> {
    Narrow(&'a mut TypedBoards<u64>),
    Wide(&'a mut TypedBoards<u128>),
}

impl Boards<'_> {
    /// Puts `cells` in the padded box from `x` along the row at `y`, `z`:
    /// the halo is at 0 and past the box's edge, and the box between. Cells
    /// never put in are empty.
    pub(crate) fn put_row(
        &mut self,
        at: [usize; 3],
        cells: CellRow<'_>,
        options: &SurfaceMeshOptions,
    ) {
        match &mut self.0 {
            BoardsKind::Narrow(boards) => boards.put_row(at, cells, options),
            BoardsKind::Wide(boards) => boards.put_row(at, cells, options),
        }
    }

    /// Whether cubes and a reconstructed material touch in the box or at it
    /// ([`crate::CubeFaces::touches_smooth`]).
    pub(crate) fn touches_smooth(&self) -> bool {
        match &self.0 {
            BoardsKind::Narrow(boards) => boards.touches_smooth(),
            BoardsKind::Wide(boards) => boards.touches_smooth(),
        }
    }

    /// The merged visible faces of the cells put in. With `occluded` faces
    /// carry their corners' levels and merge only with equal ones.
    pub(crate) fn faces(&mut self, occluded: bool) -> MergedFaces {
        match &mut self.0 {
            BoardsKind::Narrow(boards) => boards.faces(occluded),
            BoardsKind::Wide(boards) => boards.faces(occluded),
        }
    }
}

/// What each shape covers of each side of its cell, by [`Direction6`], and the
/// corners of its cut.
struct CutSides {
    shape: VoxelShape,
    sides: [SideCover; 6],
    corners: Vec<u8>,
}

static CUT_SIDES: LazyLock<Vec<CutSides>> = LazyLock::new(|| {
    let sides = |shape: VoxelShape| CutSides {
        shape,
        sides: Direction6::ALL.map(|side| shape.side(side.axis().index(), side.is_positive())),
        corners: shape.cut().collect(),
    };
    VoxelShape::all().map(sides).collect()
});

/// A cell that is cut, by its place in the padded box.
#[derive(Clone, Copy)]
struct CutCell {
    at: [usize; 3],
    kind: u32,
    shape: &'static CutSides,
}

#[derive(Clone, Copy)]
struct Kind {
    slot: u16,
    state: u16,
    see_through: bool,
    reconstructed: bool,
    /// [`MaterialSurface::draws_exact_blocks`](crate::MaterialSurface).
    exact: bool,
}

const RECENT: usize = 64;

thread_local! {
    static BOARDS_64: RefCell<TypedBoards<u64>> = RefCell::default();
    static BOARDS_128: RefCell<TypedBoards<u128>> = RefCell::default();
}

/// Runs `mesh` with this thread's boards, cleared for a box of `size` cells.
pub(crate) fn with_boards<T>(size: [usize; 3], mesh: impl FnOnce(&mut Boards<'_>) -> T) -> T {
    if size.iter().all(|&edge| edge <= MAX_U64_EDGE) {
        BOARDS_64.with_borrow_mut(|boards| {
            boards.clear(size);
            mesh(&mut Boards(BoardsKind::Narrow(boards)))
        })
    } else {
        BOARDS_128.with_borrow_mut(|boards| {
            boards.clear(size);
            mesh(&mut Boards(BoardsKind::Wide(boards)))
        })
    }
}

impl<W: Word> TypedBoards<W> {
    fn clear(&mut self, size: [usize; 3]) {
        debug_assert!(size.iter().all(|&edge| (1..=W::BITS - 2).contains(&edge)));
        self.size = size;
        self.padded = size.map(|edge| edge + 2);
        self.any_see_through = false;
        self.any_shading = false;
        self.any_smooth = false;
        self.kind_boards = 0;
        self.kinds.clear();
        self.kind_index.clear();
        self.recent.clear();
        self.recent.resize(RECENT, (0, 0));
        let words = self.padded[1] * self.padded[2];
        for board in [
            &mut self.occluding,
            &mut self.see_through,
            &mut self.shading,
        ] {
            board.across_z.clear();
            board.across_z.resize(words, W::ZERO);
        }
        self.cut_cells.clear();
    }

    fn put_row(&mut self, [x, y, z]: [usize; 3], cells: CellRow<'_>, options: &SurfaceMeshOptions) {
        let word = z * self.padded[1] + y;
        let mut start = 0;
        for (value, length) in cells.runs() {
            if value.is_solid() {
                let run = low_bits::<W>(length) << (x + start);
                if value.state().is_cut() {
                    self.put_cut([x + start, y, z], length, value, options);
                    start += length;
                    continue;
                }
                let kind = self.kind_of(value, options);
                self.put_kind(kind, word, run);
                if !self.put_shading(kind, word, run) {
                    self.put_whole(kind, word, run);
                }
            }
            start += length;
        }
    }

    /// Puts in a run of a reconstructed kind; false for another.
    #[inline]
    fn put_shading(&mut self, kind: u32, word: usize, run: W) -> bool {
        let kind = self.kinds[kind as usize];
        if !kind.reconstructed {
            return false;
        }
        if !self.any_smooth {
            self.any_smooth = true;
            self.smooth.clear();
            let words = self.padded[1] * self.padded[2];
            self.smooth.resize(words, W::ZERO);
        }
        self.smooth[word] |= run;
        if !kind.see_through {
            self.shading.across_z[word] |= run;
            self.any_shading = true;
        }
        true
    }

    #[inline]
    fn put_whole(&mut self, kind: u32, word: usize, run: W) {
        if self.kinds[kind as usize].see_through {
            self.see_through.across_z[word] |= run;
            self.any_see_through = true;
        } else {
            self.occluding.across_z[word] |= run;
        }
    }

    #[inline]
    fn put_kind(&mut self, kind: u32, word: usize, run: W) {
        let mut bits = kind;
        while bits != 0 {
            let bit = bits.trailing_zeros() as usize;
            self.kind_bits[bit].across_z[word] |= run;
            bits &= bits - 1;
        }
    }

    /// Puts a run of cells that are cut alike in. Glass is drawn whole.
    #[cold]
    fn put_cut(
        &mut self,
        [x, y, z]: [usize; 3],
        length: usize,
        value: VoxelValue,
        options: &SurfaceMeshOptions,
    ) {
        let (word, run) = (z * self.padded[1] + y, low_bits::<W>(length) << x);
        let kind = self.kind_of(value.with_state(value.state().plain()), options);
        self.put_kind(kind, word, run);
        if self.put_shading(kind, word, run) {
            return;
        }
        let mut shapes = CUT_SIDES.iter();
        let shape = shapes.find(|sides| sides.shape == value.state().shape());
        let Some(shape) = shape.filter(|_| !self.kinds[kind as usize].see_through) else {
            return self.put_whole(kind, word, run);
        };
        if self.cut_cells.is_empty() {
            let words = self.padded[1] * self.padded[2];
            for board in self.whole_sides.iter_mut().chain(&mut self.covered_sides) {
                board.across_z.clear();
                board.across_z.resize(words, W::ZERO);
            }
        }
        let cells = (x..x + length).map(|x| [x, y, z]);
        (self.cut_cells).extend(cells.map(|at| CutCell { at, kind, shape }));
        for side in Direction6::ALL {
            let cover = shape.sides[side as usize];
            if cover == SideCover::Whole {
                self.whole_sides[side as usize].across_z[word] |= run;
            }
            if cover != SideCover::Open {
                self.covered_sides[side as usize].across_z[word] |= run;
            }
        }
    }

    fn kind_of(&mut self, value: VoxelValue, options: &SurfaceMeshOptions) -> u32 {
        // A solid cell never encodes as 0, so an empty entry matches none.
        let encoded = value.to_encoded();
        let at = (encoded.wrapping_mul(0x9e37_79b1) >> 26) as usize;
        if self.recent[at].0 == encoded {
            return self.recent[at].1;
        }
        let next = self.kinds.len() as u32;
        let kind = *self.kind_index.entry(encoded).or_insert(next);
        if kind == next {
            let slot = value.material().map_or(0, |material| material.raw());
            let surface = options.surface(slot);
            self.kinds.push(Kind {
                slot,
                state: value.state().raw(),
                see_through: options.non_occluding.contains(&slot),
                reconstructed: surface.mode.is_reconstructed(),
                exact: surface.draws_exact_blocks(),
            });
            let boards = (u32::BITS - next.leading_zeros()) as usize;
            while self.kind_boards < boards {
                if self.kind_bits.len() == self.kind_boards {
                    self.kind_bits.push(Board::default());
                }
                let board = &mut self.kind_bits[self.kind_boards].across_z;
                board.clear();
                board.resize(self.padded[1] * self.padded[2], W::ZERO);
                self.kind_boards += 1;
            }
        }
        self.recent[at] = (encoded, kind);
        kind
    }

    /// Whether a cube in the box touches a reconstructed cell, or such a cell in
    /// the box a cube ([`crate::CubeFaces::touches_smooth`]). See-through cubes
    /// do not count: a surface goes on beneath them.
    fn touches_smooth(&self) -> bool {
        if !self.any_smooth {
            return false;
        }
        let mut cubes = self.occluding.across_z.clone();
        for cell in &self.cut_cells {
            cubes[cell.at[2] * self.padded[1] + cell.at[1]] |= W::ONE << cell.at[0];
        }
        let within = low_bits::<W>(self.size[0]) << 1;
        let touch = |row: W, others: &[W], at: usize| {
            let row = row & within;
            if row == W::ZERO {
                return false;
            }
            let layers = [at - self.padded[1], at, at + self.padded[1]];
            let near = layers.iter().flat_map(|at| &others[at - 1..=at + 1]);
            let near = near.fold(W::ZERO, |near, row| near | *row);
            row & (near | near << 1 | near >> 1) != W::ZERO
        };
        (1..=self.size[2]).any(|z| {
            (1..=self.size[1]).any(|y| {
                let at = z * self.padded[1] + y;
                touch(cubes[at], &self.smooth, at) || touch(self.smooth[at], &cubes, at)
            })
        })
    }

    /// Where the rows across `axis` are in a board: the steps to the next
    /// plane and to the next row of a plane.
    fn row_steps(&self, axis: usize) -> (usize, usize) {
        match axis {
            0 => (self.padded[2], 1),
            1 => (1, self.padded[1]),
            _ => (self.padded[1], 1),
        }
    }

    fn faces(&mut self, occluded: bool) -> MergedFaces {
        let padded = self.padded;
        if self.any_shading && !self.cut_cells.is_empty() {
            self.make_whole_beside_smooth();
        }
        for board in std::iter::once(&mut self.occluding)
            .chain(self.any_see_through.then_some(&mut self.see_through))
            .chain(self.any_shading.then_some(&mut self.shading))
            .chain(&mut self.kind_bits[..self.kind_boards])
        {
            board.turn(padded);
        }
        if !self.cut_cells.is_empty() {
            for board in self.whole_sides.iter_mut().chain(&mut self.covered_sides) {
                board.turn(padded);
            }
        }
        for bucket in &mut self.by_kind {
            bucket.clear();
        }
        if self.by_kind.len() < self.kinds.len() {
            self.by_kind.resize_with(self.kinds.len(), Vec::new);
        }
        let max_rows = self.padded[0].max(self.padded[1]).max(self.padded[2]);
        let mut by_kind = std::mem::take(&mut self.by_kind);
        let mut plane_quads = std::mem::take(&mut self.plane);
        let mut plane_faces = std::mem::take(&mut self.plane_faces);
        plane_faces.prepare(max_rows);
        let mut source_faces = 0;
        for dir in Direction6::ALL {
            let axis = dir.axis().index();
            for plane in 1..=self.size[axis] {
                let visible = self.visible(dir, plane, &mut plane_faces.open);
                if visible == 0 {
                    continue;
                }
                source_faces += visible;
                self.link(dir, plane, occluded, &mut plane_faces);
                plane_quads.clear();
                self.merge(dir, plane, &mut plane_faces, &mut plane_quads);
                if occluded {
                    plane_quads.sort_by_key(|(_, levels, _)| *levels);
                }
                for (kind, _, quad) in &plane_quads {
                    by_kind[*kind as usize].push(*quad);
                }
            }
        }
        source_faces += self.cut_faces(occluded, &mut by_kind);
        let mut order: Vec<usize> = (0..self.kinds.len()).collect();
        order.sort_unstable_by_key(|kind| (self.kinds[*kind].slot, self.kinds[*kind].state));
        let mut quads = Vec::with_capacity(by_kind.iter().map(Vec::len).sum());
        for kind in order {
            quads.extend_from_slice(&by_kind[kind]);
        }
        self.by_kind = by_kind;
        self.plane = plane_quads;
        self.plane_faces = plane_faces;
        MergedFaces {
            quads,
            source_faces,
            faces_culled: (self.solid_cells() * 6).saturating_sub(source_faces),
        }
    }

    /// Makes cells whole that are cut open toward a reconstructed material: its
    /// surface goes round a cube as one that is whole, so there would be a hole.
    #[cold]
    fn make_whole_beside_smooth(&mut self) {
        let mut cells = std::mem::take(&mut self.cut_cells);
        cells.retain(|cell| {
            let open = Direction6::ALL.into_iter().any(|side| {
                let mut beside = cell.at;
                let axis = side.axis().index();
                let step = if side.is_positive() { 1 } else { -1 };
                let Some(to) = beside[axis].checked_add_signed(step) else {
                    return false;
                };
                beside[axis] = to;
                cell.shape.sides[side as usize] != SideCover::Whole
                    && to < self.padded[axis]
                    && self.holds(&self.shading, beside)
            });
            if open {
                let word = cell.at[2] * self.padded[1] + cell.at[1];
                let bit = W::ONE << cell.at[0];
                self.occluding.across_z[word] |= bit;
                for board in self.whole_sides.iter_mut().chain(&mut self.covered_sides) {
                    board.across_z[word] &= !bit;
                }
            }
            !open
        });
        self.cut_cells = cells;
    }

    fn holds(&self, board: &Board<W>, [x, y, z]: [usize; 3]) -> bool {
        board.across_z[z * self.padded[1] + y].low_bit(x as u32) != 0
    }

    /// The box's solid cells, without the halo.
    fn solid_cells(&self) -> u32 {
        let within = low_bits::<W>(self.size[0]) << 1;
        let mut cells = 0;
        for z in 1..=self.size[2] {
            for y in 1..=self.size[1] {
                let at = z * self.padded[1] + y;
                let solid = self.occluding.across_z[at] | self.see_through.across_z[at];
                cells += (solid & within).count_ones();
            }
        }
        let edge = |at: &CutCell| (0..3).all(|axis| (1..=self.size[axis]).contains(&at.at[axis]));
        cells + self.cut_cells.iter().filter(|cell| edge(cell)).count() as u32
    }

    /// The faces of `plane` that no neighbour in `dir` hides, as rows along
    /// `u`, and how many there are. An occluding neighbour hides a face, and
    /// so does a see-through one of the face's own slot.
    fn visible(&self, dir: Direction6, plane: usize, open: &mut [W]) -> u32 {
        let axis = dir.axis().index();
        let (u_axis, v_axis) = in_plane_axes(dir);
        let (to_plane, to_row) = self.row_steps(axis);
        let within = low_bits::<W>(self.size[u_axis]) << 1;
        let occluding = self.occluding.across(axis);
        let own = plane * to_plane;
        let across = across(dir, plane) * to_plane;
        let mut visible = 0;
        // Growth along `v` stops here.
        open[self.size[v_axis] + 1] = W::ZERO;
        for (row, open) in (1..=self.size[v_axis]).zip(&mut open[1..]) {
            let step = row * to_row;
            let mut faces = occluding[own + step];
            if self.any_see_through {
                let see_through = self.see_through.across(axis);
                faces |= see_through[own + step];
                let beside = see_through[own + step] & see_through[across + step] & within;
                faces &= !self.same_slot(axis, own + step, across + step, beside);
                if self.any_shading {
                    let smooth = self.shading.across(axis)[across + step];
                    let beside = see_through[own + step] & smooth & within;
                    faces &= !self.covered_by_smooth(axis, own + step, across + step, beside);
                }
            }
            faces &= !occluding[across + step] & within;
            *open = faces;
            visible += faces.count_ones();
        }
        if !self.cut_cells.is_empty() {
            return self.visible_beside_cut(dir, plane, open);
        }
        visible
    }

    /// Puts the sides of cells that are cut with `open`, and takes out those
    /// that they cover. Of what is half covered, `cut_faces` has the other half.
    #[cold]
    fn visible_beside_cut(&self, dir: Direction6, plane: usize, open: &mut [W]) -> u32 {
        let axis = dir.axis().index();
        let (u_axis, v_axis) = in_plane_axes(dir);
        let (to_plane, to_row) = self.row_steps(axis);
        let within = low_bits::<W>(self.size[u_axis]) << 1;
        let whole = self.whole_sides[dir as usize].across(axis);
        let covered = self.covered_sides[dir as usize ^ 1].across(axis);
        let occluding = self.occluding.across(axis);
        let (own, across) = (plane * to_plane, across(dir, plane) * to_plane);
        let mut visible = 0;
        for (row, open) in (1..=self.size[v_axis]).zip(&mut open[1..]) {
            let step = row * to_row;
            let cut = whole[own + step] & !occluding[across + step] & within;
            *open = (*open | cut) & !covered[across + step];
            visible += open.count_ones();
        }
        visible
    }

    /// The bits of `cells`, see-through cubes of row `own` before a
    /// reconstructed material in row `across`, whose faces toward it can go.
    ///
    /// Reconstructed surfaces meet a see-through cube as they meet air, so
    /// that surface lies at or near the face: exactly on it where both
    /// densities are equal, as on a flat bed under water, where the two would
    /// fight in depth.
    ///
    /// A dual-contoured Blocky solid without roughness meshes its block
    /// exactly, so its surface is the face wherever it is drawn and stands in
    /// for it. Any other placement leaves some space between face and surface,
    /// which opens only into that solid's neighbours across the face's plane.
    /// When each of those is solid or the cube's own material, nothing but the
    /// material can be seen there and the surface stands in for the face. A
    /// neighbour that is air or another see-through material (a shore) keeps
    /// the face: a Smooth or Sharp surface rounds away from it there, leaving
    /// it partly exposed rather than lying on it.
    fn covered_by_smooth(&self, axis: usize, own: usize, across: usize, cells: W) -> W {
        let mut covered = W::ZERO;
        let mut left = cells;
        let to_row = self.row_steps(axis).1;
        while left != W::ZERO {
            let bit = left.trailing_zeros();
            left &= !(W::ONE << bit as usize);
            let kind = |at, bit| self.kinds[self.kind_at(axis, at, bit) as usize];
            let slot = kind(own, bit).slot;
            let closed = |at: usize, bit: u32| {
                let holds = |board: &Board<W>| board.across(axis)[at].low_bit(bit) != 0;
                holds(&self.occluding)
                    || holds(&self.shading)
                    || (holds(&self.see_through) && kind(at, bit).slot == slot)
                    || self.holds_cut(axis, at, bit)
            };
            let around = [across - to_row, across, across + to_row];
            if kind(across, bit).exact
                || around
                    .iter()
                    .all(|at| (bit - 1..=bit + 1).all(|bit| closed(*at, bit)))
            {
                covered |= W::ONE << bit as usize;
            }
        }
        covered
    }

    /// Whether the cell at `bit` of row `at` across `axis` is one that is cut.
    fn holds_cut(&self, axis: usize, at: usize, bit: u32) -> bool {
        !self.cut_cells.is_empty() && {
            let [_, y_cells, z_cells] = self.padded;
            let bit = bit as usize;
            self.cut_at(match axis {
                0 => [at / z_cells, bit, at % z_cells],
                1 => [at / y_cells, at % y_cells, bit],
                _ => [bit, at % y_cells, at / y_cells],
            })
            .is_some()
        }
    }

    /// The bits of `cells` whose cells in two rows have the same slot.
    fn same_slot(&self, axis: usize, first: usize, second: usize, cells: W) -> W {
        if cells == W::ZERO {
            return W::ZERO;
        }
        let mut differs = W::ZERO;
        for board in &self.kind_bits[..self.kind_boards] {
            let words = board.across(axis);
            differs |= words[first] ^ words[second];
        }
        let mut same = cells & !differs;
        // Another kind may be the same slot in another state.
        let mut others = cells & differs;
        while others != W::ZERO {
            let bit = others.trailing_zeros();
            let slot = |at| self.kinds[self.kind_at(axis, at, bit) as usize].slot;
            if slot(first) == slot(second) {
                same |= W::ONE << bit as usize;
            }
            others &= !(W::ONE << bit as usize);
        }
        same
    }

    fn kind_at(&self, axis: usize, at: usize, bit: u32) -> u32 {
        self.kind_bits[..self.kind_boards]
            .iter()
            .enumerate()
            .fold(0, |kind, (index, board)| {
                kind | u32::from(board.across(axis)[at].low_bit(bit)) << index
            })
    }

    /// Which open faces of a plane may merge with the next along their row
    /// and with the one in the next row.
    fn link(&self, dir: Direction6, plane: usize, occluded: bool, faces: &mut Plane<W>) {
        let axis = dir.axis().index();
        let (_, v_axis) = in_plane_axes(dir);
        let (to_plane, to_row) = self.row_steps(axis);
        let rows = self.size[v_axis];
        if occluded {
            let above = across(dir, plane) * to_plane;
            let occluding = self.occluding.across(axis);
            let shading = self.any_shading.then(|| self.shading.across(axis));
            for row in 1..=rows {
                if faces.open[row] != W::ZERO {
                    let around = [row - 1, row, row + 1].map(|row| {
                        let at = above + row * to_row;
                        shading.map_or(occluding[at], |shading| occluding[at] | shading[at])
                    });
                    faces.levels[row] = corner_level_bits(around, dir.is_positive());
                }
            }
        }
        for row in 1..=rows {
            if faces.open[row] == W::ZERO {
                continue;
            }
            let at = plane * to_plane + row * to_row;
            let (mut along, mut next) = (W::MAX, W::MAX);
            for board in &self.kind_bits[..self.kind_boards] {
                let words = board.across(axis);
                along &= !(words[at] ^ (words[at] >> 1));
                next &= !(words[at] ^ words[at + to_row]);
            }
            if occluded {
                for (bits, below) in faces.levels[row].iter().zip(&faces.levels[row + 1]) {
                    along &= !(*bits ^ (*bits >> 1));
                    next &= !(*bits ^ *below);
                }
            }
            faces.along[row] = along;
            faces.next[row] = next;
        }
    }

    /// Cover a plane's open faces with rectangles.
    fn merge(
        &self,
        dir: Direction6,
        plane: usize,
        faces: &mut Plane<W>,
        quads: &mut Vec<(u32, u8, Quad)>,
    ) {
        let axis = dir.axis().index();
        let (u_axis, v_axis) = in_plane_axes(dir);
        let (to_plane, to_row) = self.row_steps(axis);
        for row in 1..=self.size[v_axis] {
            while faces.open[row] != W::ZERO {
                let open = faces.open[row];
                let first = open.trailing_zeros();
                let joined = faces.along[row] & open & (open >> 1);
                let length = 1 + (joined >> first as usize).trailing_ones();
                let run = low_bits::<W>(length as usize) << first as usize;
                faces.open[row] &= !run;
                let mut end = row + 1;
                while faces.next[end - 1] & faces.open[end] & run == run {
                    faces.open[end] &= !run;
                    end += 1;
                }
                let kind = self.kind_at(axis, plane * to_plane + row * to_row, first);
                let Kind { slot, state, .. } = self.kinds[kind as usize];
                let (occlusion, key) = levels_at(&faces.levels[row], first);
                let mut coordinate = [0_i64; 3];
                coordinate[axis] = plane as i64 - 1;
                coordinate[u_axis] = i64::from(first) - 1;
                coordinate[v_axis] = row as i64 - 1;
                quads.push((
                    kind,
                    key,
                    Quad {
                        state,
                        slot,
                        coordinate,
                        dir,
                        u_length: length,
                        v_length: (end - row) as u32,
                        occlusion,
                        cut: None,
                    },
                ));
            }
        }
    }

    /// The faces about the cells that are cut which are no squares: where they
    /// are cut, the half sides they have, and the half sides they leave of what
    /// is beside them. Returns how many there were before slopes of a row came
    /// together. A cell with any has its quads in the order of their
    /// directions again.
    fn cut_faces(&self, occluded: bool, by_kind: &mut [Vec<Quad>]) -> u32 {
        if self.cut_cells.is_empty() {
            return 0;
        }
        let within = |at: [usize; 3]| (0..3).all(|axis| (1..=self.size[axis]).contains(&at[axis]));
        let held = |board: &Board<W>, [x, y, z]: [usize; 3]| {
            board.across_z[z * self.padded[1] + y].low_bit(x as u32) != 0
        };
        let levels = |at: [usize; 3], corners: [u8; 3], out: [i32; 3]| {
            let [a, b, c] = if occluded {
                corners.map(|corner| self.cut_level(at, corner, out))
            } else {
                [OPEN_CORNERS[0]; 3]
            };
            [a, b, c, a]
        };
        let mut count = 0;
        let mut touched = BTreeSet::new();
        let mut slopes = Vec::new();
        let mut push = |kind: u32, quad: Quad| {
            count += 1;
            touched.insert(kind);
            by_kind[kind as usize].push(quad);
        };
        let quad = |kind: u32, at: [usize; 3], dir, occlusion, cut| {
            let Kind { slot, state, .. } = self.kinds[kind as usize];
            Quad {
                state,
                slot,
                coordinate: at.map(|edge| edge as i64 - 1),
                dir,
                u_length: 1,
                v_length: 1,
                occlusion,
                cut: Some(cut),
            }
        };
        for &CutCell { at, kind, shape } in &self.cut_cells {
            for side in Direction6::ALL {
                let axis = side.axis().index();
                let step = if side.is_positive() { 1 } else { -1 };
                let mut out = [0; 3];
                out[axis] = step;
                let mut beside = at;
                let Some(to) = at[axis].checked_add_signed(step as isize) else {
                    continue;
                };
                if to >= self.padded[axis] {
                    continue;
                }
                beside[axis] = to;
                let SideCover::Half(half) = shape.sides[side as usize] else {
                    continue;
                };
                let other = self.cut_at(beside);
                let cover = other.map(|other| other.shape.sides[side as usize ^ 1]);
                // The corners of a cell's side as the cell across it has them.
                let across = |corners: [u8; 3]| corners.map(|corner| corner ^ 1 << axis);
                let hidden = held(&self.occluding, beside)
                    || match cover {
                        Some(SideCover::Whole) => true,
                        Some(SideCover::Half(theirs)) => across(theirs) == half,
                        _ => false,
                    };
                if within(at) && !hidden {
                    let corners = wound(half, out);
                    let levels = levels(at, corners, out);
                    push(kind, quad(kind, at, side, levels, Cut::triangle(corners)));
                }
                // What it leaves of a whole side beside it.
                let whole = cover == Some(SideCover::Whole)
                    || held(&self.occluding, beside)
                    || held(&self.see_through, beside);
                if within(beside) && whole {
                    let out = out.map(|step| -step);
                    let corners = wound(across(rest_of_side(half, axis)), out);
                    let levels = levels(beside, corners, out);
                    let kind = match other {
                        Some(other) => other.kind,
                        None => self.kind_at(
                            2,
                            beside[2] * self.padded[1] + beside[1],
                            beside[0] as u32,
                        ),
                    };
                    push(
                        kind,
                        quad(
                            kind,
                            beside,
                            Direction6::ALL[side as usize ^ 1],
                            levels,
                            Cut::triangle(corners),
                        ),
                    );
                }
            }
            if !within(at) {
                continue;
            }
            let CutSides { shape, corners, .. } = shape;
            let faces = shape.faces();
            let out = faces.map(i32::from);
            // Its picture lies on it from above or below, as on a roof, and
            // from the side on an upright one.
            let axis = if faces[1] != 0 { 1 } else { 0 };
            let dir = Direction6::ALL[2 * axis + usize::from(faces[axis] < 0)];
            if let Some(along) = faces.iter().position(|step| *step == 0) {
                // From a near corner to the far one beside it, and on up or down.
                let mut near = corners.iter().filter(|corner| *corner >> along & 1 == 0);
                let near = [(); 2].map(|()| *near.next().expect("two of its four corners"));
                let far = 1 << along;
                let mut slope = [near[0], near[0] | far, near[1] | far];
                if !faces_out(slope, out) {
                    slope = [near[1], near[1] | far, near[0] | far];
                }
                let [a, b, c, d] = match occluded {
                    true => [slope[0], slope[1], slope[2], slope[2] & !far]
                        .map(|corner| self.cut_level(at, corner, out)),
                    false => OPEN_CORNERS,
                };
                let row = [(along + 1) % 3, (along + 2) % 3].map(|axis| at[axis]);
                let cut = Cut::running(slope);
                let quad = quad(kind, at, dir, [a, b, c, d], cut);
                slopes.push(((along, row, shape, at[along]), kind, quad));
            } else {
                let corners = wound([corners[0], corners[1], corners[2]], out);
                let levels = levels(at, corners, out);
                push(kind, quad(kind, at, dir, levels, Cut::triangle(corners)));
            }
        }
        // A row of one slope is one face.
        slopes.sort_by_key(|(place, ..)| *place);
        let mut runs = slopes.into_iter().peekable();
        while let Some(((along, row, shape, from), kind, mut quad)) = runs.next() {
            let mut length = 1;
            while let Some((place, ..)) = runs.next_if(|(place, other, next)| {
                *place == (along, row, shape, from + length)
                    && *other == kind
                    && next.occlusion == quad.occlusion
                    && quad.occlusion[0] == quad.occlusion[1]
                    && quad.occlusion[2] == quad.occlusion[3]
            }) {
                length = place.3 + 1 - from;
                count += 1;
            }
            if in_plane_axes(quad.dir).0 == along {
                quad.u_length = length as u32;
            } else {
                quad.v_length = length as u32;
            }
            count += 1;
            touched.insert(kind);
            by_kind[kind as usize].push(quad);
        }
        for kind in touched {
            by_kind[kind as usize].sort_by_key(|quad| quad.dir);
        }
        count
    }

    /// The cell there, if it is cut. They were put in the order of their places.
    fn cut_at(&self, at: [usize; 3]) -> Option<&CutCell> {
        let place = |[x, y, z]: [usize; 3]| [z, y, x];
        let found = (self.cut_cells).binary_search_by_key(&place(at), |cell| place(cell.at));
        Some(&self.cut_cells[found.ok()?])
    }

    /// How open a corner of a cell is to where a face of it looks, `out`: of
    /// the cells about the corner that lie that way, how many are empty.
    fn cut_level(&self, at: [usize; 3], corner: u8, out: [i32; 3]) -> u8 {
        let to = |bit: u8, axis: usize| i32::from(bit >> axis & 1) * 2 - 1;
        let closed = (0..8_u8).filter(|cell| {
            let before: i32 = (0..3).map(|axis| out[axis] * to(*cell, axis)).sum();
            if before <= 0 {
                return false;
            }
            let place: [isize; 3] = std::array::from_fn(|axis| {
                at[axis] as isize + (to(corner, axis) + to(*cell, axis)) as isize / 2
            });
            let inside = (0..3).all(|axis| (0..self.padded[axis] as isize).contains(&place[axis]));
            inside && {
                let row = place[2] as usize * self.padded[1] + place[1] as usize;
                let closing = self.occluding.across_z[row] | self.shading.across_z[row];
                closing.low_bit(place[0] as u32) != 0
            }
        });
        3 - closed.count().min(3) as u8
    }
}

/// Whether corners of a cell are wound to face `out`.
fn faces_out(corners: [u8; 3], out: [i32; 3]) -> bool {
    let at = |corner: u8, axis: usize| i32::from(corner >> axis & 1);
    let [a, b, c] = corners;
    let along: i32 = (0..3)
        .map(|axis| {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let across = (at(b, u) - at(a, u)) * (at(c, v) - at(a, v))
                - (at(b, v) - at(a, v)) * (at(c, u) - at(a, u));
            across * out[axis]
        })
        .sum();
    along > 0
}

fn wound([a, b, c]: [u8; 3], out: [i32; 3]) -> [u8; 3] {
    if faces_out([a, b, c], out) {
        [a, b, c]
    } else {
        [a, c, b]
    }
}

/// The corners of the half of a cell's side, across `axis`, that `half` leaves.
fn rest_of_side(half: [u8; 3], axis: usize) -> [u8; 3] {
    let side = half[0] & 1 << axis;
    let (u, v) = (1 << ((axis + 1) % 3), 1 << ((axis + 2) % 3));
    let missing = [0, u, v, u | v]
        .map(|corner| corner | side)
        .into_iter()
        .find(|corner| !half.contains(corner))
        .expect("a half has three of four corners");
    [missing, missing ^ u, missing ^ v]
}

/// The plane a plane's faces look into.
fn across(dir: Direction6, plane: usize) -> usize {
    if dir.is_positive() {
        plane + 1
    } else {
        plane - 1
    }
}

/// The `count` lowest bits, up to all of them: a row of the longest box alike
/// with its halo on both sides.
fn low_bits<W: Word>(count: usize) -> W {
    match count {
        0 => W::ZERO,
        _ => W::MAX >> (W::BITS - count),
    }
}

/// How closed the four corners of a row of faces are, two bits each, from
/// the occluding cells of the rows before, at and after it in the plane they
/// look into: the rule of `OcclusionField::cube_corner_levels`.
fn corner_level_bits<W: Word>([before, at, after]: [W; 3], positive: bool) -> [W; 8] {
    // The cell one step back or on along the row, at each face's own bit.
    let (back, on) = (|word: W| word << 1, |word: W| word >> 1);
    let closing = |side_u: W, side_v: W, corner: W| {
        let both = side_u & side_v;
        let either = side_u ^ side_v;
        [both | (either ^ corner), both | (either & corner)]
    };
    let [a, b, c, d] = [
        closing(back(at), before, back(before)),
        closing(on(at), before, on(before)),
        closing(on(at), after, on(after)),
        closing(back(at), after, back(after)),
    ];
    let [b, d] = if positive { [b, d] } else { [d, b] };
    [a[0], a[1], b[0], b[1], c[0], c[1], d[0], d[1]]
}

/// A face's corner levels, and a key that orders them as they compare.
fn levels_at<W: Word>(bits: &[W; 8], face: u32) -> ([u8; 4], u8) {
    let mut levels = OPEN_CORNERS;
    let mut key = 0;
    for (corner, level) in levels.iter_mut().enumerate() {
        *level -= bits[corner * 2].low_bit(face) | bits[corner * 2 + 1].low_bit(face) << 1;
        key = key << 2 | *level;
    }
    (levels, key)
}

impl<W: Word> Board<W> {
    /// Turn the rows along x into rows along y and along z.
    fn turn(&mut self, padded: [usize; 3]) {
        let [_, y_cells, z_cells] = padded;
        self.across_x.clear();
        self.across_x.resize(W::BITS * z_cells, W::ZERO);
        for y in 0..y_cells {
            for z in 0..z_cells {
                self.across_x[y * z_cells + z] = self.across_z[z * y_cells + y];
            }
        }
        transpose(&mut self.across_x, z_cells, y_cells.max(padded[0]));
        self.across_y.clear();
        self.across_y.extend_from_slice(&self.across_z);
        self.across_y.resize(W::BITS * y_cells, W::ZERO);
        transpose(&mut self.across_y, y_cells, z_cells.max(padded[0]));
    }
}

/// Transpose `blocks` bit matrices side by side: row `r` of block `b` is
/// `words[r * blocks + b]`, and bit `c` of it becomes bit `r` of row `c`.
/// Rows and bits from `extent` on are clear.
fn transpose<W: Word>(words: &mut [W], blocks: usize, extent: usize) {
    let mut half = if extent <= W::BITS / 2 {
        W::BITS / 4
    } else {
        W::BITS / 2
    };
    let rows = half * 2;
    while half != 0 {
        let mask = W::transpose_mask(half);
        for pair in words[..rows * blocks].chunks_exact_mut(2 * half * blocks) {
            let (upper, lower) = pair.split_at_mut(half * blocks);
            for (upper, lower) in upper.iter_mut().zip(lower) {
                let swapped = ((*upper >> half) ^ *lower) & mask;
                *lower ^= swapped;
                *upper ^= swapped << half;
            }
        }
        half /= 2;
    }
}

#[cfg(test)]
#[path = "binary_tests.rs"]
mod tests;
