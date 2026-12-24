//! Where open voxels part into rooms: by how wide it is around each voxel,
//! looked at together with the cells about its own, so that it matters
//! neither how a wall lies in the cell nor which way it runs.

use crate::MAX_SIDE;

/// A throat is narrower than this many voxels to each side of its middle one,
/// so up to twice as many wide: a doorway a metre wide in 12.5 cm voxels. One
/// voxel less and the air before and behind that doorway is one room wherever
/// its cell reaches both, which lets twice too much air pass each way.
const WIDEST: usize = 4;

/// A cell of `side` voxels an edge and one more to each side of it: bit `x` of
/// the row of `y` and `z`. There is a row more on every side, with nothing in
/// it, for all to have four beside them.
#[derive(Clone)]
pub(crate) struct Open {
    wide: usize,
    rows: Vec<u64>,
    /// The first and the last row that a room has anything in.
    span: [usize; 2],
}

/// Some voxels, by row.
type Ring = Vec<(usize, u64)>;

/// The room of each voxel of the cell in the middle of `whole`, x fastest, or
/// none where it is solid.
///
/// A box of three voxels a side fits everywhere in a way that wide, one of
/// five, of seven and of nine in wider ones. Where a wider box fits on both
/// sides of a place and not in it, the place is a throat and the sides are
/// rooms; every other voxel goes to the room that reaches it first.
pub(crate) fn rooms(whole: Open) -> Vec<Option<u16>> {
    let side = whole.wide / 3;
    let none = Open::none(whole.wide);
    let mut own = none.clone();
    for row in own.middle() {
        own.rows[row] = whole.rows[row] & own.middle_bits();
    }
    let mut widths = vec![whole];
    for _ in 0..WIDEST.min(side) {
        widths.push(widths.last().expect("one").shrunk());
    }
    let mut rooms: Vec<Open> = Vec::new();
    let mut taken = none.clone();
    let (mut ring, mut new) = (Ring::new(), Ring::new());
    // What is not in the cell matters only as long as it can still grow into it.
    while let Some(within) = widths.pop().filter(|_| own.first(&taken).is_some()) {
        // Those that are there grow through what is a step narrower, all at
        // one pace, and what none of them reaches is a room of that width.
        taken.beside(&within, 0..within.rows.len(), &mut ring);
        while !ring.is_empty() {
            for room in &mut rooms {
                room.grow(&ring, &mut new, &mut taken);
            }
            if own.first(&taken).is_none() {
                break;
            }
            // What is beside those before it was taken or is shut.
            let rows = taken.rows_about(&ring);
            taken.beside(&within, rows, &mut ring);
        }
        // Nothing grows any more after the last width, so what none has reached
        // by then matters in the cell alone.
        let left = if widths.is_empty() { &own } else { &within };
        while let Some(at) = left.first(&taken) {
            let mut room = none.clone();
            room.fill(at, &within, &taken);
            for (taken, own) in taken.rows.iter_mut().zip(&room.rows) {
                *taken |= own;
            }
            rooms.push(room);
        }
    }
    let mut told = Vec::with_capacity(side.pow(3));
    for z in 0..side {
        for y in 0..side {
            let row = none.row(side + y, side + z);
            told.extend((0..side).map(|x| {
                let own = |room: &Open| room.rows[row] >> (side + x) & 1 == 1;
                rooms.iter().position(own).map(|room| room as u16)
            }));
        }
    }
    told
}

impl Open {
    /// `row` tells which of the voxels along x are open, from `-side` up to
    /// `2 * side`, at some y and z in the same range.
    pub fn read(side: usize, row: impl Fn(i64, i64) -> u64) -> Self {
        let wide = 3 * side;
        let mut whole = Self::none(wide);
        for y in 0..wide {
            for z in 0..wide {
                let at = whole.row(y, z);
                whole.rows[at] = row(y as i64 - side as i64, z as i64 - side as i64);
            }
        }
        whole
    }

    /// Whether there is solid on two opposite sides of the cell, as there is
    /// where a way as wide as the cell narrows in it.
    pub fn between(&self) -> bool {
        let side = self.wide / 3;
        let bits = |third: usize| ((1_u64 << side) - 1) << (third * side);
        let solid = |x: usize, y: usize, z: usize| {
            (y * side..(y + 1) * side).any(|y| {
                (z * side..(z + 1) * side).any(|z| !self.rows[self.row(y, z)] & bits(x) != 0)
            })
        };
        solid(0, 1, 1) && solid(2, 1, 1)
            || solid(1, 0, 1) && solid(1, 2, 1)
            || solid(1, 1, 0) && solid(1, 1, 2)
    }

    fn none(wide: usize) -> Self {
        Self {
            wide,
            rows: vec![0; (wide + 2).pow(2)],
            span: [usize::MAX, 0],
        }
    }

    fn row(&self, y: usize, z: usize) -> usize {
        z + 1 + (self.wide + 2) * (y + 1)
    }

    /// The rows of the cell in the middle, and the bits of its voxels in them.
    fn middle(&self) -> impl Iterator<Item = usize> + use<> {
        let (side, first, down) = (
            self.wide / 3,
            self.row(self.wide / 3, self.wide / 3),
            self.wide + 2,
        );
        (0..side).flat_map(move |y| (0..side).map(move |z| first + z + down * y))
    }

    fn middle_bits(&self) -> u64 {
        ((1 << (self.wide / 3)) - 1) << (self.wide / 3)
    }

    fn has(&mut self, row: usize) {
        self.span = [self.span[0].min(row), self.span[1].max(row)];
    }

    /// One voxel that is open here and not taken.
    fn first(&self, taken: &Self) -> Option<(usize, u64)> {
        let mut free = (self.rows.iter().zip(&taken.rows)).map(|(open, taken)| open & !taken);
        let row = free.position(|free| free != 0)?;
        let free = self.rows[row] & !taken.rows[row];
        Some((row, free.isolate_lowest_one()))
    }

    /// Its voxels in a row, and what is beside any of its own by a face.
    fn about(&self, row: usize) -> u64 {
        let (rows, own, down) = (&self.rows, self.rows[row], self.wide + 2);
        own | own << 1
            | own >> 1
            | rows[row - 1]
            | rows[row + 1]
            | rows[row - down]
            | rows[row + down]
    }

    /// Takes all it reaches from one voxel of what is open in `within` and not
    /// taken.
    fn fill(&mut self, (first, voxel): (usize, u64), within: &Self, taken: &Self) {
        self.rows[first] = voxel;
        self.has(first);
        let mut ring = Marks::default();
        ring.add(first, self.wide + 2);
        while !ring.is_empty() {
            let rows = std::mem::take(&mut ring);
            for row in rows.iter() {
                let free = within.rows[row] & !taken.rows[row];
                let own = self.rows[row];
                if own == free {
                    continue;
                }
                let mut next = self.about(row) & free;
                loop {
                    let along = (next | next << 1 | next >> 1) & free;
                    if along == next {
                        break;
                    }
                    next = along;
                }
                if next != own {
                    self.rows[row] = next;
                    self.has(row);
                    ring.add(row, self.wide + 2);
                }
            }
        }
    }

    /// The voxels in some rows that are beside its own by a face and open in
    /// `within`.
    fn beside(&self, within: &Self, rows: impl Iterator<Item = usize>, ring: &mut Ring) {
        ring.clear();
        for row in rows {
            let free = within.rows[row] & !self.rows[row];
            if free != 0 {
                let next = self.about(row) & free;
                if next != 0 {
                    ring.push((row, next));
                }
            }
        }
    }

    /// The rows of some voxels and those beside them, in order.
    fn rows_about(&self, ring: &Ring) -> impl Iterator<Item = usize> {
        let mut rows = Marks::default();
        for (row, _) in ring {
            rows.add(*row, self.wide + 2);
        }
        rows.iter()
    }

    /// Takes those of the voxels in `ring` that are beside its own and that no
    /// other has.
    fn grow(&mut self, ring: &Ring, new: &mut Ring, taken: &mut Self) {
        new.clear();
        let [first, last] = self.span;
        let near = ring.partition_point(|(row, _)| row + self.wide + 2 < first);
        let near = ring[near..].iter();
        for (row, ring) in near.take_while(|(row, _)| *row <= last + self.wide + 2) {
            let own = self.about(*row) & ring & !taken.rows[*row];
            if own != 0 {
                new.push((*row, own));
            }
        }
        for (row, own) in new {
            self.has(*row);
            self.rows[*row] |= *own;
            taken.rows[*row] |= *own;
        }
    }

    /// The voxels whose 26 neighbours are all open too; what lies beyond
    /// counts as open.
    fn shrunk(&self) -> Self {
        let (wide, down) = (self.wide, self.wide + 2);
        let whole = (1_u64 << wide) - 1;
        let mut all = vec![whole; self.rows.len()];
        for y in 0..wide {
            let rows = self.row(y, 0)..self.row(y, wide);
            all[rows.clone()].copy_from_slice(&self.rows[rows]);
        }
        let mut across = vec![whole; self.rows.len()];
        for y in 0..wide {
            for row in self.row(y, 0)..self.row(y, wide) {
                across[row] = all[row - 1] & all[row] & all[row + 1];
            }
        }
        let mut shrunk = Self::none(wide);
        for y in 0..wide {
            for row in self.row(y, 0)..self.row(y, wide) {
                let open = across[row - down] & across[row] & across[row + down];
                shrunk.rows[row] = open & (open << 1 | 1) & (open >> 1 | 1 << (wide - 1));
            }
        }
        shrunk
    }
}

/// The most rows there are.
const ROWS: usize = (3 * MAX_SIDE + 2).pow(2);

/// Some of the rows.
#[derive(Clone, Copy)]
struct Marks([u64; ROWS.div_ceil(64)]);

impl Default for Marks {
    fn default() -> Self {
        Self([0; ROWS.div_ceil(64)])
    }
}

impl Marks {
    /// Marks a row and the four beside it.
    fn add(&mut self, row: usize, down: usize) {
        for row in [row, row - 1, row + 1, row - down, row + down] {
            self.0[row / 64] |= 1 << (row % 64);
        }
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }

    fn iter(self) -> impl Iterator<Item = usize> {
        (self.0.into_iter().enumerate()).flat_map(|(word, mut left)| {
            std::iter::from_fn(move || {
                let bit = (left != 0).then(|| left.trailing_zeros() as usize)?;
                left &= left - 1;
                Some(64 * word + bit)
            })
        })
    }
}
