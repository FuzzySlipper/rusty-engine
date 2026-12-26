//! Air spreading from cells over the lattice, a step in every direction at a
//! time, across chunks.
//!
//! It goes by whole rows of cells, a bit each, so it is quick however winding
//! the way is. It spreads from both ends of a way until they meet, and once
//! from an end that ways have in common. It counts steps along the axes; a way
//! is as long as it is once pulled tight (`pull.rs`).

use super::pull::{centre, Global};
use super::*;

/// Cells in a row, along x, with the start in the middle.
const ROW: i64 = u128::BITS as i64;
/// How far rows are looked at along y and z, in cells either way.
const HALF: i64 = 48;
const SIDE: i64 = 2 * HALF + 1;
/// Not looked at yet, and beyond reach.
const NO_ROW: u16 = u16::MAX;
const OUTSIDE: u16 = u16::MAX - 1;

/// A row of cells, bit by bit along x.
struct Row {
    /// Its place beside the start, along y and z.
    at: [i64; 2],
    /// By axis: the cell joins the next one along it.
    links: [u128; 3],
    /// The rows below and above it along y, and along z.
    beside: [u16; 4],
}

/// The rows around a start.
pub(super) struct Flood<'a> {
    graph: &'a AirGraph,
    start: Global,
    /// The chunks in reach, from the lowest on.
    chunks: Vec<Option<&'a AirChunk>>,
    low: AirChunkKey,
    many: [i64; 3],
    rows: Vec<Row>,
    by_place: Vec<u16>,
    /// The rows air spread over, counted each step it did.
    pub spread: u32,
    /// Every chunk it came to, or stood beside, is built as the world is now.
    pub current: bool,
}

/// What one end has reached.
struct Reach {
    from: Global,
    /// By row, its place in `held`.
    by_row: Vec<u16>,
    held: Vec<Held>,
    /// The rows reached by the last step.
    front: Vec<u16>,
    steps: u32,
}

/// What an end has reached of one row.
#[derive(Clone, Copy, Default)]
struct Held {
    reached: u128,
    /// The steps to each cell reached, modulo 3: neighbours are one apart.
    steps: [u128; 2],
    /// The cells reached by the last step, and by this one.
    front: u128,
    next: u128,
}

impl Held {
    fn count(&self, bit: u128) -> u32 {
        u32::from(self.steps[0] & bit != 0) + 2 * u32::from(self.steps[1] & bit != 0)
    }
}

impl Reach {
    fn new(from: Global, row: u16, bit: u128) -> Self {
        let mut reach = Self {
            from,
            by_row: Vec::new(),
            held: Vec::new(),
            front: vec![row],
            steps: 0,
        };
        let first = reach.at(row);
        first.reached = bit;
        first.front = bit;
        reach
    }

    fn at(&mut self, row: u16) -> &mut Held {
        let row = usize::from(row);
        if row >= self.by_row.len() {
            self.by_row.resize(row + 64, NO_ROW);
        }
        if self.by_row[row] == NO_ROW {
            self.by_row[row] = self.held.len() as u16;
            self.held.push(Held::default());
        }
        &mut self.held[usize::from(self.by_row[row])]
    }

    fn held(&self, row: u16) -> Option<&Held> {
        let held = *self.by_row.get(usize::from(row))?;
        self.held.get(usize::from(held))
    }

    #[inline(always)]
    fn spread(&mut self, row: u16, cells: u128, planes: [u128; 2], next: &mut Vec<u16>) {
        let held = self.at(row);
        let new = cells & !held.reached;
        if new == 0 {
            return;
        }
        if held.next == 0 {
            next.push(row);
        }
        held.next |= new;
        held.reached |= new;
        held.steps[0] |= new & planes[0];
        held.steps[1] |= new & planes[1];
    }
}

impl<'a> Flood<'a> {
    /// `within` one chunk alone, or as far as rows go.
    pub fn new(graph: &'a AirGraph, start: Global, within: Option<AirChunkKey>) -> Self {
        let n = N as i64;
        let reach = [ROW / 2, HALF, HALF];
        let low = [0, 1, 2].map(|axis| (start[axis] - reach[axis]).div_euclid(n));
        // A row's last cell is one short of its reach. One chunk beyond along
        // each axis, whose faces are asked.
        let last = [ROW / 2 - 1, HALF, HALF];
        let many = [0, 1, 2].map(|axis| (start[axis] + last[axis]).div_euclid(n) + 2 - low[axis]);
        let mut chunks = Vec::with_capacity(many.iter().product::<i64>() as usize);
        for z in 0..many[2] {
            for y in 0..many[1] {
                for x in 0..many[0] {
                    let key = [low[0] + x, low[1] + y, low[2] + z];
                    let inside = within.is_none_or(|within| within == key);
                    chunks
                        .push((inside.then(|| graph.chunks.get(&key)).flatten()).map(Arc::as_ref));
                }
            }
        }
        Self {
            graph,
            start,
            chunks,
            low,
            many,
            rows: Vec::with_capacity(1024),
            by_place: vec![NO_ROW; (SIDE * SIDE) as usize],
            spread: 0,
            current: true,
        }
    }

    /// The ways from the start to each of `goals`, cell by cell, of at most
    /// `most` steps. Each is the same whatever the other goals are.
    pub fn ways(&mut self, goals: &[Global], most: u32) -> Vec<Option<Vec<Global>>> {
        let mut ways = vec![None; goals.len()];
        let mut here = self.reach(self.start).expect("the start is in reach");
        let mut there: Vec<(usize, Reach)> = (goals.iter().enumerate())
            .filter_map(|(index, goal)| Some((index, self.reach(*goal)?)))
            .collect();
        loop {
            there.retain(|(index, reach)| {
                let met = self.met(&here, reach);
                if let Some(met) = met {
                    let mut way = self.back(&here, met);
                    way.reverse();
                    way.extend(self.back(reach, met).into_iter().skip(1));
                    ways[*index] = Some(way);
                }
                let on = met.is_none()
                    && here.steps + reach.steps < most
                    && !here.front.is_empty()
                    && !reach.front.is_empty();
                if !on {
                    self.current &= self.is_current(reach);
                }
                on
            });
            if there.is_empty() {
                break;
            }
            // In turn, and each goal by itself, so that none depends on
            // another.
            if there[0].1.steps < here.steps {
                for (_, reach) in &mut there {
                    self.step(reach);
                }
            } else {
                self.step(&mut here);
            }
        }
        self.current &= self.is_current(&here);
        ways
    }

    /// The nearest of `goals` and the way to it.
    pub fn nearest(&mut self, goals: &[Global]) -> Option<(usize, Vec<Global>)> {
        let mut here = self.reach(self.start).expect("the start is in reach");
        loop {
            let found = goals.iter().position(|goal| {
                self.held(*goal)
                    .and_then(|(row, bit)| Some(here.held(row)?.reached & bit != 0))
                    .unwrap_or(false)
            });
            if let Some(index) = found {
                let mut way = self.back(&here, goals[index]);
                way.reverse();
                return Some((index, way));
            }
            if here.front.is_empty() {
                return None;
            }
            self.step(&mut here);
        }
    }

    fn reach(&mut self, from: Global) -> Option<Reach> {
        let row = self.row([from[1] - self.start[1], from[2] - self.start[2]])?;
        let (_, bit) = self.held(from)?;
        Some(Reach::new(from, row, bit))
    }

    /// A cell both have just come to, on the straightest way between them.
    fn met(&self, here: &Reach, there: &Reach) -> Option<Global> {
        let mut best: Option<(f64, Global)> = None;
        for &row in &there.front {
            let Some(other) = here.held(row) else {
                continue;
            };
            let mut both = other.front & there.held(row).expect("it is on its front").front;
            while both != 0 {
                let along = i64::from(both.trailing_zeros()) - ROW / 2;
                both &= both - 1;
                let [y, z] = self.rows[usize::from(row)].at;
                let cell = [self.start[0] + along, self.start[1] + y, self.start[2] + z];
                let metres = distance(centre(cell), centre(here.from))
                    + distance(centre(cell), centre(there.from));
                if best.is_none_or(|best| (metres, cell) < best) {
                    best = Some((metres, cell));
                }
            }
        }
        best.map(|best| best.1)
    }

    /// The cells from `cell` back to where it was reached from.
    fn back(&self, reach: &Reach, cell: Global) -> Vec<Global> {
        let mut cells = vec![cell];
        let mut at = cell;
        while at != reach.from {
            at = self.before(reach, at);
            cells.push(at);
        }
        cells
    }

    /// The cell before `cell`: of those one step nearer, the one along the
    /// axis on which it has farthest to go.
    fn before(&self, reach: &Reach, cell: Global) -> Global {
        let (row, bit) = self.held(cell).expect("it is reached");
        let steps = reach.held(row).expect("it is reached").count(bit);
        let mut best = (i64::MIN, cell);
        for axis in 0..3 {
            for up in [false, true] {
                let mut beside = cell;
                beside[axis] += if up { 1 } else { -1 };
                let Some((other, other_bit)) = self.held(beside) else {
                    continue;
                };
                let lower = if up { (row, bit) } else { (other, other_bit) };
                let joined = self.rows[usize::from(lower.0)].links[axis] & lower.1 != 0;
                let nearer = reach.held(other).is_some_and(|there| {
                    there.reached & other_bit != 0 && (there.count(other_bit) + 1) % 3 == steps
                });
                if joined && nearer {
                    let away = reach.from[axis] - cell[axis];
                    let away = if up { away } else { -away };
                    if away > best.0 {
                        best = (away, beside);
                    }
                }
            }
        }
        best.1
    }

    /// Whether every chunk within or beside what was reached is built as the
    /// world is now.
    fn is_current(&self, reach: &Reach) -> bool {
        let mut low = [i64::MAX; 3];
        let mut high = [i64::MIN; 3];
        for (row, held) in self.rows.iter().zip(&reach.by_row) {
            let Some(held) = reach.held.get(usize::from(*held)) else {
                continue;
            };
            if held.reached == 0 {
                continue;
            }
            let first = i64::from(held.reached.trailing_zeros()) - ROW / 2;
            let last = ROW / 2 - 1 - i64::from(held.reached.leading_zeros());
            let [y, z] = row.at;
            for (axis, (from, to)) in [(first, last), (y, y), (z, z)].into_iter().enumerate() {
                low[axis] = low[axis].min(self.start[axis] + from - 1);
                high[axis] = high[axis].max(self.start[axis] + to + 1);
            }
        }
        let [low, high] = [low, high].map(|cell| cell.map(|value| value.div_euclid(N as i64)));
        (low[2]..=high[2]).all(|z| {
            (low[1]..=high[1]).all(|y| (low[0]..=high[0]).all(|x| self.graph.current([x, y, z])))
        })
    }

    fn step(&mut self, reach: &mut Reach) {
        reach.steps += 1;
        let planes = [1, 2].map(|bit| if reach.steps % 3 == bit { u128::MAX } else { 0 });
        self.spread += reach.front.len() as u32;
        let front = std::mem::take(&mut reach.front);
        let mut next = Vec::with_capacity(front.len() + 64);
        for &index in &front {
            let cells = reach.at(index).front;
            let row = &self.rows[usize::from(index)];
            let (links, beside) = (row.links, row.beside);
            let along = (cells & links[0]) << 1 | (cells >> 1) & links[0];
            reach.spread(index, along, planes, &mut next);
            for (side, mut other) in beside.into_iter().enumerate() {
                let axis = 1 + side / 2;
                let up = side % 2 == 1;
                let mut passing = if up { cells & links[axis] } else { cells };
                if passing == 0 {
                    continue;
                }
                if other == NO_ROW {
                    other = self.look(index, side);
                }
                if other == OUTSIDE {
                    continue;
                }
                if !up {
                    passing &= self.rows[usize::from(other)].links[axis];
                }
                if passing != 0 {
                    reach.spread(other, passing, planes, &mut next);
                }
            }
        }
        for &index in &front {
            reach.at(index).front = 0;
        }
        for &index in &next {
            let held = reach.at(index);
            held.front = std::mem::take(&mut held.next);
        }
        reach.front = next;
    }

    /// The row on a side of another, looked at for the first time from there.
    fn look(&mut self, index: u16, side: usize) -> u16 {
        let mut at = self.rows[usize::from(index)].at;
        at[side / 2] += if side % 2 == 1 { 1 } else { -1 };
        let other = self.row(at).unwrap_or(OUTSIDE);
        self.rows[usize::from(index)].beside[side] = other;
        other
    }

    /// The row a cell is in, if that has been looked at, and its bit there.
    fn held(&self, cell: Global) -> Option<(u16, u128)> {
        let along = cell[0] - self.start[0] + ROW / 2;
        if !(0..ROW).contains(&along) {
            return None;
        }
        let place = place([cell[1] - self.start[1], cell[2] - self.start[2]])?;
        let row = self.by_place[place];
        (row != NO_ROW).then_some((row, 1 << along))
    }

    fn row(&mut self, at: [i64; 2]) -> Option<u16> {
        let place = place(at)?;
        if self.by_place[place] == NO_ROW {
            self.by_place[place] = self.rows.len() as u16;
            let links = self.links([at[0] + self.start[1], at[1] + self.start[2]]);
            self.rows.push(Row {
                at,
                links,
                beside: [NO_ROW; 4],
            });
        }
        Some(self.by_place[place])
    }

    /// What joins what along the row at `y` and `z`, and from it upwards.
    fn links(&self, [y, z]: [i64; 2]) -> [u128; 3] {
        let n = N as i64;
        let start = self.start[0] - ROW / 2;
        let [below, behind] = [y, z].map(|value| value.div_euclid(n));
        let [y, z] = [y, z].map(|value| value.rem_euclid(n) as usize);
        let place = (below - self.low[1] + (behind - self.low[2]) * self.many[1]) * self.many[0];
        let place = place as usize;
        let above = self.many[0] as usize;
        let beyond = above * self.many[1] as usize;
        let mut links = [0; 3];
        for x in 0..self.many[0] as usize - 1 {
            let Some(chunk) = self.chunks[place + x] else {
                continue;
            };
            let mut part = chunk.row_links(y, z);
            let passes = |other: usize, axis| {
                self.chunks[other].map_or(0, |other| other.row_passes(axis, y, z))
            };
            if part[0] >> (N - 1) != 0 {
                part[0] &= passes(place + x + 1, 0) | u32::MAX >> 1;
            }
            if y == N - 1 && part[1] != 0 {
                part[1] &= passes(place + x + above, 1);
            }
            if z == N - 1 && part[2] != 0 {
                part[2] &= passes(place + x + beyond, 2);
            }
            let along = (self.low[0] + x as i64) * n - start;
            for (whole, bits) in links.iter_mut().zip(part) {
                *whole |= if along >= 0 {
                    u128::from(bits) << along
                } else {
                    u128::from(bits >> -along)
                };
            }
        }
        links
    }
}

fn place([y, z]: [i64; 2]) -> Option<usize> {
    let reach = -HALF..=HALF;
    (reach.contains(&y) && reach.contains(&z)).then(|| ((y + HALF) + (z + HALF) * SIDE) as usize)
}

impl AirChunk {
    /// By axis, which cells of the row at `y` and `z` join the next one along
    /// it; at the chunk's high faces, as far as this chunk knows.
    fn row_links(&self, y: usize, z: usize) -> [u32; 3] {
        let mut links = match &self.body {
            Body::Open => return [u32::MAX; 3],
            Body::Solid => return [0; 3],
            Body::Mixed(mixed) => {
                let first = index([0, y, z]);
                (mixed.links.each_ref()).map(|links| (links[first / 64] >> (first % 64)) as u32)
            }
        };
        links[0] &= u32::MAX >> 1;
        links[0] |= u32::from(self.passes(0, 1, y * N + z)) << (N - 1);
        if y == N - 1 {
            links[1] = row_of(|x| self.passes(1, 1, x * N + z));
        }
        if z == N - 1 {
            links[2] = row_of(|x| self.passes(2, 1, x * N + y));
        }
        links
    }

    /// Which cells of the row on its low face across `axis` pass that face;
    /// along x, its first cell as the last of the row before.
    fn row_passes(&self, axis: usize, y: usize, z: usize) -> u32 {
        match axis {
            0 => u32::from(self.passes(0, 0, y * N + z)) << (N - 1),
            1 => row_of(|x| self.passes(1, 0, x * N + z)),
            _ => row_of(|x| self.passes(2, 0, x * N + y)),
        }
    }
}

fn row_of(passes: impl Fn(usize) -> bool) -> u32 {
    (0..N).fold(0, |row, x| row | u32::from(passes(x)) << x)
}
