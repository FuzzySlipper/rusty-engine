//! Cubes of cells that are there only where something happens: where they are,
//! what lies beside a cell, a straight way through them and draws that repeat.
//! Nothing here knows what a cell holds.

use std::collections::BTreeMap;

/// Cells along a chunk's side.
pub const SIDE: usize = 16;
/// Cells in a chunk.
pub const CELLS: usize = SIDE * SIDE * SIDE;

/// A cell's place, y up.
pub type Cell = [i32; 3];

/// Faces are numbered by axis, the low side first.
pub(crate) const FACES: usize = 6;
pub(crate) const DOWN: usize = 2;
pub(crate) const UP: usize = 3;
pub(crate) const SIDES: [usize; 4] = [0, 1, 4, 5];

const NONE: u32 = u32::MAX;

/// A cell of a chunk that is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Spot {
    pub slot: u32,
    pub index: u16,
}

/// The chunk a cell is in, by its place in chunks.
pub fn chunk_of(cell: Cell) -> Cell {
    cell.map(|along| along.div_euclid(SIDE as i32))
}

/// A cell's number in its chunk.
pub fn index_of(cell: Cell) -> usize {
    let [x, y, z] = cell.map(|along| along.rem_euclid(SIDE as i32) as usize);
    x + SIDE * (y + SIDE * z)
}

pub fn cell_of(chunk: Cell, index: usize) -> Cell {
    let within = [index % SIDE, index / SIDE % SIDE, index / (SIDE * SIDE)];
    [0, 1, 2].map(|axis| chunk[axis] * SIDE as i32 + within[axis] as i32)
}

pub(crate) fn beside(cell: Cell, face: usize) -> Cell {
    let mut beside = cell;
    beside[face / 2] += if face % 2 == 1 { 1 } else { -1 };
    beside
}

#[derive(Debug, Clone)]
struct Chunk<T> {
    at: Cell,
    around: [u32; FACES],
    holds: T,
}

/// The chunks that are there, by slot, and by place in an order that does not
/// depend on when each came.
#[derive(Debug, Clone)]
pub(crate) struct Chunks<T> {
    slots: Vec<Option<Chunk<T>>>,
    free: Vec<u32>,
    places: BTreeMap<Cell, u32>,
}

impl<T> Default for Chunks<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            places: BTreeMap::new(),
        }
    }
}

impl<T> Chunks<T> {
    pub fn slot(&self, chunk: Cell) -> Option<u32> {
        self.places.get(&chunk).copied()
    }

    /// Slots in order of place.
    pub fn slots(&self) -> Vec<u32> {
        self.places.values().copied().collect()
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn put(&mut self, at: Cell, holds: T) -> u32 {
        if let Some(slot) = self.slot(at) {
            self.chunk_mut(slot).holds = holds;
            return slot;
        }
        let around = [0, 1, 2, 3, 4, 5].map(|face| self.slot(beside(at, face)).unwrap_or(NONE));
        let chunk = Some(Chunk { at, around, holds });
        let slot = if let Some(slot) = self.free.pop() {
            self.slots[slot as usize] = chunk;
            slot
        } else {
            self.slots.push(chunk);
            self.slots.len() as u32 - 1
        };
        self.places.insert(at, slot);
        self.join(around, slot);
        slot
    }

    pub fn take(&mut self, slot: u32) {
        let chunk = self.slots[slot as usize].take().expect("a chunk's slot");
        self.places.remove(&chunk.at);
        self.free.push(slot);
        self.join(chunk.around, NONE);
    }

    fn join(&mut self, around: [u32; FACES], slot: u32) {
        for (face, beside) in around.into_iter().enumerate() {
            if beside != NONE {
                self.chunk_mut(beside).around[face ^ 1] = slot;
            }
        }
    }

    fn chunk(&self, slot: u32) -> &Chunk<T> {
        self.slots[slot as usize].as_ref().expect("a chunk's slot")
    }

    fn chunk_mut(&mut self, slot: u32) -> &mut Chunk<T> {
        self.slots[slot as usize].as_mut().expect("a chunk's slot")
    }

    pub fn has(&self, slot: u32) -> bool {
        self.slots[slot as usize].is_some()
    }

    pub fn at(&self, slot: u32) -> Cell {
        self.chunk(slot).at
    }

    pub fn get(&self, slot: u32) -> &T {
        &self.chunk(slot).holds
    }

    pub fn get_mut(&mut self, slot: u32) -> &mut T {
        &mut self.chunk_mut(slot).holds
    }

    pub fn spot(&self, cell: Cell) -> Option<Spot> {
        Some(Spot {
            slot: self.slot(chunk_of(cell))?,
            index: index_of(cell) as u16,
        })
    }

    /// The first cell of a walk that `stops` it. Ground that is not there does
    /// not.
    pub fn meet(&self, walk: Walk, from: Cell, stops: impl Fn(&T, usize) -> bool) -> Option<Spot> {
        let mut at = self.spot(from);
        // The chunk last looked for where there is none.
        let mut missing = None;
        for (cell, face) in walk {
            at = match at {
                Some(spot) => self.beside(spot, face),
                None if missing == Some(chunk_of(cell)) => None,
                None => self.spot(cell),
            };
            match at {
                Some(spot) if stops(self.get(spot.slot), usize::from(spot.index)) => return at,
                Some(_) => {}
                None => missing = Some(chunk_of(cell)),
            }
        }
        None
    }

    pub fn cell(&self, spot: Spot) -> Cell {
        cell_of(self.at(spot.slot), usize::from(spot.index))
    }

    /// The cell across a face; none in a chunk that is not there.
    pub fn beside(&self, spot: Spot, face: usize) -> Option<Spot> {
        let index = usize::from(spot.index);
        let step = [1, SIDE, SIDE * SIDE][face / 2];
        let along = index / step % SIDE;
        let (edge, inner, beyond) = if face % 2 == 1 {
            (
                along == SIDE - 1,
                index + step,
                index.wrapping_sub(step * (SIDE - 1)),
            )
        } else {
            (
                along == 0,
                index.wrapping_sub(step),
                index + step * (SIDE - 1),
            )
        };
        if !edge {
            return Some(Spot {
                slot: spot.slot,
                index: inner as u16,
            });
        }
        let slot = self.chunk(spot.slot).around[face];
        (slot != NONE).then_some(Spot {
            slot,
            index: beyond as u16,
        })
    }
}

/// Walks the cells a line goes through, from a point in cells, for at most
/// `reach` cells: each cell after the first, and the face it is come to by.
pub(crate) struct Walk {
    at: Cell,
    step: [i32; 3],
    next: [f32; 3],
    every: [f32; 3],
    reach: f32,
}

impl Walk {
    pub fn new(from: [f32; 3], way: [f32; 3], reach: f32) -> Self {
        let at = from.map(|along| along.floor() as i32);
        let every = way.map(|along| 1.0 / along.abs().max(1e-9));
        let next = [0, 1, 2].map(|axis| {
            let into = from[axis] - at[axis] as f32;
            let left = if way[axis] > 0.0 { 1.0 - into } else { into };
            left * every[axis]
        });
        let step = way.map(|along| if along > 0.0 { 1 } else { -1 });
        Self {
            at,
            step,
            next,
            every,
            reach,
        }
    }
}

impl Iterator for Walk {
    type Item = (Cell, usize);

    fn next(&mut self) -> Option<(Cell, usize)> {
        let axis = (0..3).min_by(|a, b| self.next[*a].total_cmp(&self.next[*b]))?;
        if self.next[axis] > self.reach {
            return None;
        }
        self.at[axis] += self.step[axis];
        self.next[axis] += self.every[axis];
        Some((self.at, 2 * axis + usize::from(self.step[axis] > 0)))
    }
}

/// Even draws from 0 up to 1 that depend only on what they are named by, so a
/// run repeats whatever order its cells are gone through in.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Draws(u64);

impl Draws {
    pub fn of(seed: u64, step: u64, cell: Cell) -> Self {
        let [x, y, z] = cell.map(|along| u64::from(along as u32));
        let mut key = mix(seed);
        for part in [step, x | y << 32, z] {
            key = mix(key ^ part);
        }
        Self(key)
    }

    pub fn draw(&mut self) -> f32 {
        self.0 = mix(self.0);
        (self.0 >> 40) as f32 / (1_u32 << 24) as f32
    }

    /// Any direction, all alike.
    pub fn direction(&mut self) -> [f32; 3] {
        let up = 2.0 * self.draw() - 1.0;
        let turn = std::f32::consts::TAU * self.draw();
        let out = (1.0 - up * up).max(0.0).sqrt();
        [out * turn.cos(), up, out * turn.sin()]
    }
}

/// Which piece of about `size` cells a cell is of, where things crack: all that
/// lies nearer to a piece's middle than to any other's.
pub(crate) fn piece(seed: u64, cell: Cell, size: f32) -> Cell {
    let middle = cell.map(|along| (along as f32 + 0.5) / size);
    let first = middle.map(|along| along.floor() as i32 - 1);
    let beside = (0..27).map(|at| [at % 3, at / 3 % 3, at / 9]);
    let pieces = beside.map(|to| [0, 1, 2].map(|axis| first[axis] + to[axis]));
    let far = |piece: &Cell| {
        let mut draws = Draws::of(seed, 0, *piece);
        let apart = [0, 1, 2].map(|axis| piece[axis] as f32 + draws.draw() - middle[axis]);
        apart.iter().map(|along| along * along).sum::<f32>()
    };
    (pieces.min_by(|one, other| far(one).total_cmp(&far(other)))).expect("27 of them")
}

fn mix(value: u64) -> u64 {
    let value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_finds_its_neighbours_within_and_across_chunks() {
        let mut chunks = Chunks::default();
        for at in [[-1, 0, 0], [0, 0, 0], [0, 1, 0]] {
            chunks.put(at, ());
        }
        for cell in [[0, 15, 3], [-1, 4, 0], [7, 16, 15], [5, 5, 5]] {
            let spot = chunks.spot(cell).expect("there");
            assert_eq!(chunks.cell(spot), cell);
            for face in 0..FACES {
                let expected = chunks.spot(beside(cell, face));
                assert_eq!(chunks.beside(spot, face), expected, "{cell:?} {face}");
            }
        }
        let slot = chunks.slot([-1, 0, 0]).expect("there");
        chunks.take(slot);
        let edge = chunks.spot([0, 3, 3]).expect("there");
        assert_eq!(chunks.beside(edge, 0), None);
    }

    #[test]
    fn a_walk_goes_through_every_cell_on_its_way() {
        let steps: Vec<(Cell, usize)> = Walk::new([0.5; 3], [0.8, -0.6, 0.0], 5.0).collect();
        let cells: Vec<Cell> = steps.iter().map(|(cell, _)| *cell).collect();
        assert_eq!([steps[0].1, steps[1].1], [1, DOWN]);
        assert_eq!(cells[..3], [[1, 0, 0], [1, -1, 0], [2, -1, 0]]);
        let steps = |a: &Cell, b: &Cell| (0..3).map(|axis| (a[axis] - b[axis]).abs()).sum::<i32>();
        assert!(cells.windows(2).all(|pair| steps(&pair[0], &pair[1]) == 1));
    }
}
