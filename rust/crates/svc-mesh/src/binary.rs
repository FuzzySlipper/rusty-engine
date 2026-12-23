//! Binary greedy meshing of cube cells: 64-bit words instead of cells.
//!
//! A box of cells and the one-cell halo around it become bitboards, one
//! word per row of cells along each axis: which cells occlude, which are
//! see-through, and the bits of each cell's kind (its material slot and
//! state). A face is visible where a word of solid cells has a clear bit in
//! the word across the face, a corner's occlusion level is two bits worked
//! out for a whole row at a time, and faces merge where a row's words agree
//! with themselves one cell along and with the next row.
//!
//! The rectangles are those of [`crate::greedy_merge_faces`], in its order:
//! the first open face of a plane starts one, which grows along `u` and then
//! by whole rows along `v`. A chunk's payload is the same whichever made it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use core_space::Direction6;
use core_voxel::VoxelValue;

use crate::{in_plane_axes, Quad, OPEN_CORNERS};

/// The longest edge of a box of cells whose rows fit a word with their halo.
pub(crate) const MAX_EDGE: usize = 62;

/// Bits and rows of a board's block.
const WORD: usize = 64;

/// The visible faces of a box of cells, merged.
pub(crate) struct CubeFaces {
    /// Ordered by slot, state, direction, plane, corner levels and place.
    pub quads: Vec<Quad>,
    /// Visible unit faces before merging.
    pub source_faces: u32,
    /// Faces a neighbour hides.
    pub faces_culled: u32,
}

/// One bit per cell of the padded box, as rows along each axis.
///
/// The faces across an axis are read as rows along their `u` with one row
/// per `v` ([`in_plane_axes`]), so each axis has its own copy, in the order
/// its transpose leaves it ([`Boards::row_at`]).
#[derive(Default)]
struct Board {
    /// Bits along y, by x then z: the faces across x.
    across_x: Vec<u64>,
    /// Bits along z, by x then y: the faces across y.
    across_y: Vec<u64>,
    /// Bits along x, by z then y: the faces across z.
    across_z: Vec<u64>,
}

impl Board {
    fn across(&self, axis: usize) -> &[u64] {
        match axis {
            0 => &self.across_x,
            1 => &self.across_y,
            _ => &self.across_z,
        }
    }
}

/// The bitboards of one box of cells, kept to be filled again.
#[derive(Default)]
pub(crate) struct Boards {
    /// Cells along each axis, without and with the halo.
    size: [usize; 3],
    padded: [usize; 3],
    occluding: Board,
    see_through: Board,
    any_see_through: bool,
    /// The bits of each solid cell's index into `kinds`.
    kind_bits: Vec<Board>,
    kind_boards: usize,
    kinds: Vec<Kind>,
    kind_index: BTreeMap<u32, u32>,
    /// The kinds met lately, by a hash of their encoding.
    recent: Vec<(u32, u32)>,
    /// Merged quads by kind, and one plane's.
    by_kind: Vec<Vec<Quad>>,
    plane: Vec<(u32, u8, Quad)>,
}

#[derive(Clone, Copy)]
struct Kind {
    slot: u16,
    state: u16,
    see_through: bool,
}

const RECENT: usize = 64;

thread_local! {
    static BOARDS: RefCell<Boards> = RefCell::default();
}

/// Runs `mesh` with this thread's boards, cleared for a box of `size` cells.
pub(crate) fn with_boards<T>(size: [usize; 3], mesh: impl FnOnce(&mut Boards) -> T) -> T {
    BOARDS.with_borrow_mut(|boards| {
        boards.clear(size);
        mesh(boards)
    })
}

impl Boards {
    fn clear(&mut self, size: [usize; 3]) {
        debug_assert!(size.iter().all(|edge| (1..=MAX_EDGE).contains(edge)));
        self.size = size;
        self.padded = size.map(|edge| edge + 2);
        self.any_see_through = false;
        self.kind_boards = 0;
        self.kinds.clear();
        self.kind_index.clear();
        self.recent.clear();
        self.recent.resize(RECENT, (0, 0));
        let words = self.padded[1] * self.padded[2];
        for board in [&mut self.occluding, &mut self.see_through] {
            board.across_z.clear();
            board.across_z.resize(words, 0);
        }
    }

    /// Puts `cells` in the padded box from `x` along the row at `y`, `z`:
    /// the halo is at 0 and past the box's edge, and the box between. Cells
    /// never put in are empty.
    pub(crate) fn put_row(
        &mut self,
        [x, y, z]: [usize; 3],
        cells: &[VoxelValue],
        non_occluding: &BTreeSet<u16>,
    ) {
        let word = z * self.padded[1] + y;
        let mut start = 0;
        while start < cells.len() {
            let value = cells[start];
            let length = cells[start..]
                .iter()
                .position(|other| *other != value)
                .unwrap_or(cells.len() - start);
            if value.is_solid() {
                let run = low_bits(length) << (x + start);
                let kind = self.kind_of(value, non_occluding);
                if self.kinds[kind as usize].see_through {
                    self.see_through.across_z[word] |= run;
                    self.any_see_through = true;
                } else {
                    self.occluding.across_z[word] |= run;
                }
                let mut bits = kind;
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    self.kind_bits[bit].across_z[word] |= run;
                    bits &= bits - 1;
                }
            }
            start += length;
        }
    }

    fn kind_of(&mut self, value: VoxelValue, non_occluding: &BTreeSet<u16>) -> u32 {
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
            self.kinds.push(Kind {
                slot,
                state: value.state().raw(),
                see_through: non_occluding.contains(&slot),
            });
            let boards = (u32::BITS - next.leading_zeros()) as usize;
            while self.kind_boards < boards {
                if self.kind_bits.len() == self.kind_boards {
                    self.kind_bits.push(Board::default());
                }
                let board = &mut self.kind_bits[self.kind_boards].across_z;
                board.clear();
                board.resize(self.padded[1] * self.padded[2], 0);
                self.kind_boards += 1;
            }
        }
        self.recent[at] = (encoded, kind);
        kind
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

    /// The merged visible faces of the cells put in. With `occluded` faces
    /// carry their corners' levels and merge only with equal ones.
    pub(crate) fn faces(&mut self, occluded: bool) -> CubeFaces {
        let padded = self.padded;
        for board in std::iter::once(&mut self.occluding)
            .chain(self.any_see_through.then_some(&mut self.see_through))
            .chain(&mut self.kind_bits[..self.kind_boards])
        {
            board.turn(padded);
        }
        for bucket in &mut self.by_kind {
            bucket.clear();
        }
        if self.by_kind.len() < self.kinds.len() {
            self.by_kind.resize_with(self.kinds.len(), Vec::new);
        }
        let mut by_kind = std::mem::take(&mut self.by_kind);
        let mut plane_quads = std::mem::take(&mut self.plane);
        let mut source_faces = 0;
        let mut plane_faces = Plane::default();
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
        let mut order: Vec<usize> = (0..self.kinds.len()).collect();
        order.sort_unstable_by_key(|kind| (self.kinds[*kind].slot, self.kinds[*kind].state));
        let mut quads = Vec::with_capacity(by_kind.iter().map(Vec::len).sum());
        for kind in order {
            quads.extend_from_slice(&by_kind[kind]);
        }
        self.by_kind = by_kind;
        self.plane = plane_quads;
        CubeFaces {
            quads,
            source_faces,
            faces_culled: self.solid_cells() * 6 - source_faces,
        }
    }

    /// The box's solid cells, without the halo.
    fn solid_cells(&self) -> u32 {
        let within = low_bits(self.size[0]) << 1;
        let mut cells = 0;
        for z in 1..=self.size[2] {
            for y in 1..=self.size[1] {
                let at = z * self.padded[1] + y;
                let solid = self.occluding.across_z[at] | self.see_through.across_z[at];
                cells += (solid & within).count_ones();
            }
        }
        cells
    }

    /// The faces of `plane` that no neighbour in `dir` hides, as rows along
    /// `u`, and how many there are. An occluding neighbour hides a face, and
    /// so does a see-through one of the face's own slot.
    fn visible(&self, dir: Direction6, plane: usize, open: &mut [u64; WORD]) -> u32 {
        let axis = dir.axis().index();
        let (u_axis, v_axis) = in_plane_axes(dir);
        let (to_plane, to_row) = self.row_steps(axis);
        let within = low_bits(self.size[u_axis]) << 1;
        let occluding = self.occluding.across(axis);
        let own = plane * to_plane;
        let across = across(dir, plane) * to_plane;
        let mut visible = 0;
        // Growth along `v` stops here.
        open[self.size[v_axis] + 1] = 0;
        for (row, open) in (1..=self.size[v_axis]).zip(&mut open[1..]) {
            let step = row * to_row;
            let mut faces = occluding[own + step];
            if self.any_see_through {
                let see_through = self.see_through.across(axis);
                faces |= see_through[own + step];
                let beside = see_through[own + step] & see_through[across + step] & within;
                faces &= !self.same_slot(axis, own + step, across + step, beside);
            }
            faces &= !occluding[across + step] & within;
            *open = faces;
            visible += faces.count_ones();
        }
        visible
    }

    /// The bits of `cells` whose cells in two rows have the same slot.
    fn same_slot(&self, axis: usize, first: usize, second: usize, cells: u64) -> u64 {
        if cells == 0 {
            return 0;
        }
        let mut differs = 0;
        for board in &self.kind_bits[..self.kind_boards] {
            let words = board.across(axis);
            differs |= words[first] ^ words[second];
        }
        let mut same = cells & !differs;
        // Another kind may be the same slot in another state.
        let mut others = cells & differs;
        while others != 0 {
            let bit = others.trailing_zeros();
            let slot = |at| self.kinds[self.kind_at(axis, at, bit) as usize].slot;
            if slot(first) == slot(second) {
                same |= 1 << bit;
            }
            others &= others - 1;
        }
        same
    }

    fn kind_at(&self, axis: usize, at: usize, bit: u32) -> u32 {
        self.kind_bits[..self.kind_boards]
            .iter()
            .enumerate()
            .fold(0, |kind, (index, board)| {
                kind | (((board.across(axis)[at] >> bit) & 1) as u32) << index
            })
    }

    /// Which open faces of a plane may merge with the next along their row
    /// and with the one in the next row.
    fn link(&self, dir: Direction6, plane: usize, occluded: bool, faces: &mut Plane) {
        let axis = dir.axis().index();
        let (_, v_axis) = in_plane_axes(dir);
        let (to_plane, to_row) = self.row_steps(axis);
        let rows = self.size[v_axis];
        if occluded {
            let above = across(dir, plane) * to_plane;
            let occluding = self.occluding.across(axis);
            for row in 1..=rows {
                if faces.open[row] != 0 {
                    let around = [row - 1, row, row + 1].map(|row| occluding[above + row * to_row]);
                    faces.levels[row] = corner_level_bits(around, dir.is_positive());
                }
            }
        }
        for row in 1..=rows {
            if faces.open[row] == 0 {
                continue;
            }
            let at = plane * to_plane + row * to_row;
            let (mut along, mut next) = (u64::MAX, u64::MAX);
            for board in &self.kind_bits[..self.kind_boards] {
                let words = board.across(axis);
                along &= !(words[at] ^ (words[at] >> 1));
                next &= !(words[at] ^ words[at + to_row]);
            }
            if occluded {
                for (bits, below) in faces.levels[row].iter().zip(&faces.levels[row + 1]) {
                    along &= !(bits ^ (bits >> 1));
                    next &= !(bits ^ below);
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
        faces: &mut Plane,
        quads: &mut Vec<(u32, u8, Quad)>,
    ) {
        let axis = dir.axis().index();
        let (u_axis, v_axis) = in_plane_axes(dir);
        let (to_plane, to_row) = self.row_steps(axis);
        for row in 1..=self.size[v_axis] {
            while faces.open[row] != 0 {
                let open = faces.open[row];
                let first = open.trailing_zeros();
                let joined = faces.along[row] & open & (open >> 1);
                let length = 1 + (joined >> first).trailing_ones();
                let run = low_bits(length as usize) << first;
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
                    },
                ));
            }
        }
    }
}

/// One plane of faces, by row of the padded box. What a row holds but for
/// `open` is read only where it has open faces, so a plane's is written over
/// the last one's.
struct Plane {
    /// The faces no rectangle covers yet.
    open: [u64; WORD],
    /// Faces like the next one along their row.
    along: [u64; WORD],
    /// Faces like the one in the next row.
    next: [u64; WORD],
    /// The low and high bits of the *closing* of each corner (3 less its
    /// level), so an open face's are clear, in `cube_corner_levels`' order.
    levels: [[u64; 8]; WORD],
}

impl Default for Plane {
    fn default() -> Self {
        Self {
            open: [0; WORD],
            along: [0; WORD],
            next: [0; WORD],
            levels: [[0; 8]; WORD],
        }
    }
}

/// The plane a plane's faces look into.
fn across(dir: Direction6, plane: usize) -> usize {
    if dir.is_positive() {
        plane + 1
    } else {
        plane - 1
    }
}

/// The `count` lowest bits, for a count below [`WORD`].
fn low_bits(count: usize) -> u64 {
    (1 << count) - 1
}

/// How closed the four corners of a row of faces are, two bits each, from
/// the occluding cells of the rows before, at and after it in the plane they
/// look into: the rule of `OcclusionField::cube_corner_levels`.
fn corner_level_bits([before, at, after]: [u64; 3], positive: bool) -> [u64; 8] {
    // The cell one step back or on along the row, at each face's own bit.
    let (back, on) = (|word: u64| word << 1, |word: u64| word >> 1);
    let closing = |side_u: u64, side_v: u64, corner: u64| {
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
fn levels_at(bits: &[u64; 8], face: u32) -> ([u8; 4], u8) {
    let mut levels = OPEN_CORNERS;
    let mut key = 0;
    for (corner, level) in levels.iter_mut().enumerate() {
        let bit = |word: u64| ((word >> face) & 1) as u8;
        *level -= bit(bits[corner * 2]) | bit(bits[corner * 2 + 1]) << 1;
        key = key << 2 | *level;
    }
    (levels, key)
}

impl Board {
    /// Turn the rows along x into rows along y and along z.
    fn turn(&mut self, padded: [usize; 3]) {
        let [_, y_cells, z_cells] = padded;
        self.across_x.clear();
        self.across_x.resize(WORD * z_cells, 0);
        for y in 0..y_cells {
            for z in 0..z_cells {
                self.across_x[y * z_cells + z] = self.across_z[z * y_cells + y];
            }
        }
        transpose(&mut self.across_x, z_cells, y_cells.max(padded[0]));
        self.across_y.clear();
        self.across_y.extend_from_slice(&self.across_z);
        self.across_y.resize(WORD * y_cells, 0);
        transpose(&mut self.across_y, y_cells, z_cells.max(padded[0]));
    }
}

/// Transpose `blocks` bit matrices side by side: row `r` of block `b` is
/// `words[r * blocks + b]`, and bit `c` of it becomes bit `r` of row `c`.
/// Rows and bits from `extent` on are clear.
fn transpose(words: &mut [u64], blocks: usize, extent: usize) {
    let mut half = if extent <= WORD / 2 {
        WORD / 4
    } else {
        WORD / 2
    };
    let rows = half * 2;
    while half != 0 {
        // The low `half` bits of every `2 * half`.
        let mask = u64::MAX / ((1 << half) + 1);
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
