//! A way through cells pulled tight over the lattice itself, across chunks:
//! straight wherever its cells see each other.

use std::collections::HashMap;

use super::*;

/// Cells along each side of a brick, the unit of what is read.
const BRICK: i64 = 8;
const BRICK_CELLS: usize = (BRICK * BRICK * BRICK) as usize;
const UNREAD: u8 = u8::MAX;
const NO_BRICK: u32 = u32::MAX;
/// Times a way is pulled tight at most, and what a pull must gain to go on.
const PULLS: usize = 6;
const PULL_GAIN_METRES: f64 = 0.05;

/// A cell by its coordinates over all chunks.
pub(super) type Global = [i64; 3];

pub(super) fn global(chunk: AirChunkKey, cell: usize) -> Global {
    let at = coordinates(cell);
    [0, 1, 2].map(|axis| chunk[axis] * N as i64 + at[axis] as i64)
}

pub(super) fn cell_of(point: [f64; 3]) -> Global {
    point.map(|value| (value / AIR_CELL_METRES).floor() as i64)
}

pub(super) fn centre(cell: Global) -> [f64; 3] {
    cell.map(|value| (value as f64 + 0.5) * AIR_CELL_METRES)
}

/// A way from cell to cell.
pub(super) struct Tight {
    pub metres: f64,
    /// The cells' centres it turns at, its two ends among them.
    pub points: Vec<[f64; 3]>,
}

impl Tight {
    /// It with its ends, past those of its corners the walls let it pass.
    pub fn between(self, walls: SoundWalls<'_>, start: &Anchor, end: &Anchor) -> AirRoute {
        let mut waypoints = vec![start.point];
        let mut ahead = self.points.into_iter().chain([end.point]).peekable();
        while let Some(point) = ahead.next() {
            let from = waypoints[waypoints.len() - 1];
            if !(ahead.peek()).is_some_and(|next| walls.segment_clear(from, *next)) {
                waypoints.push(point);
            }
        }
        AirRoute {
            metres: (waypoints.windows(2))
                .map(|leg| distance(leg[0], leg[1]))
                .sum(),
            waypoints,
        }
    }
}

struct Brick<'a> {
    /// Its lowest cell.
    low: Global,
    chunk: Option<&'a AirChunk>,
    /// The directions each cell joins in; [`UNREAD`] until asked.
    joins: [u8; BRICK_CELLS],
    beside: [u32; 6],
}

/// The cells looked at to pull ways tight.
pub(super) struct Pull<'a> {
    graph: &'a AirGraph,
    bricks: Vec<Brick<'a>>,
    by_place: HashMap<Global, u32, std::hash::BuildHasherDefault<NodeHasher>>,
    /// It came to a chunk that is not built as the world is now.
    pub incomplete: bool,
}

/// A brick and a cell in it.
type At = (u32, u16);

impl<'a> Pull<'a> {
    pub fn new(graph: &'a AirGraph) -> Self {
        Self {
            graph,
            bricks: Vec::new(),
            by_place: HashMap::default(),
            incomplete: false,
        }
    }

    /// The way through `points`, pulled tight; none if two of them in turn
    /// do not see each other.
    pub fn through(&mut self, points: &[Global]) -> Option<Tight> {
        let mut cells = vec![points[0]];
        for pair in points.windows(2) {
            if !self.sees(pair[0], pair[1]) {
                return None;
            }
            push_line(&mut cells, pair[1]);
        }
        Some(self.tightened(cells))
    }

    /// A way pulled tight from either end in turn until that gains little:
    /// straight wherever its cells see each other.
    pub fn tightened(&mut self, mut cells: Vec<Global>) -> Tight {
        let (mut metres, mut corners) = self.pulled(&cells);
        for turn in 1..=PULLS {
            cells.clear();
            cells.push(corners[corners.len() - 1]);
            for corner in corners.iter().rev().skip(1) {
                push_line(&mut cells, *corner);
            }
            let (shorter, tighter) = self.pulled(&cells);
            let gained = metres - shorter;
            corners = tighter;
            metres = shorter;
            if turn % 2 == 0 && gained < PULL_GAIN_METRES {
                break;
            }
        }
        Tight {
            metres,
            points: corners.into_iter().map(centre).collect(),
        }
    }

    /// The corners of a way once each sees the farthest it can along it.
    fn pulled(&mut self, cells: &[Global]) -> (f64, Vec<Global>) {
        let mut corners = vec![cells[0]];
        let mut metres = 0.0;
        let mut here = 0;
        while here + 1 < cells.len() {
            // Farther and farther while it is seen, then halfway back.
            let mut seen = here + 1;
            let mut stride = 2;
            let mut hidden = cells.len();
            while here + stride < hidden {
                if self.sees(cells[here], cells[here + stride]) {
                    seen = here + stride;
                    stride *= 2;
                } else {
                    hidden = here + stride;
                }
            }
            while seen + 1 < hidden {
                let middle = (seen + hidden) / 2;
                if self.sees(cells[here], cells[middle]) {
                    seen = middle;
                } else {
                    hidden = middle;
                }
            }
            metres += distance(centre(cells[here]), centre(cells[seen]));
            corners.push(cells[seen]);
            here = seen;
        }
        (metres, corners)
    }

    /// Whether the straight line between two cells' centres crosses only
    /// joined cells.
    fn sees(&mut self, from: Global, to: Global) -> bool {
        let mut at = self.at(from);
        let mut line = Line::between(from, to);
        for direction in &mut line {
            match self.step(at, direction) {
                Some(next) => at = next,
                None => return false,
            }
        }
        true
    }

    fn place(&self, at: At) -> Global {
        let low = self.bricks[at.0 as usize].low;
        let cell = i64::from(at.1);
        [
            low[0] + cell % BRICK,
            low[1] + cell / BRICK % BRICK,
            low[2] + cell / (BRICK * BRICK),
        ]
    }

    fn at(&mut self, cell: Global) -> At {
        let low = cell.map(|value| value.div_euclid(BRICK) * BRICK);
        let local = [0, 1, 2].map(|axis| cell[axis] - low[axis]);
        let inside = local[0] + BRICK * (local[1] + BRICK * local[2]);
        (self.brick(low), inside as u16)
    }

    fn brick(&mut self, low: Global) -> u32 {
        *self.by_place.entry(low).or_insert_with(|| {
            let key = low.map(|value| value.div_euclid(N as i64));
            self.bricks.push(Brick {
                low,
                chunk: self.graph.chunks.get(&key).map(Arc::as_ref),
                joins: [UNREAD; BRICK_CELLS],
                beside: [NO_BRICK; 6],
            });
            (self.bricks.len() - 1) as u32
        })
    }

    /// The cell beside `at`, if they join.
    fn step(&mut self, at: At, direction: u8) -> Option<At> {
        let cell = usize::from(at.1);
        let mut joins = self.bricks[at.0 as usize].joins[cell];
        if joins == UNREAD {
            joins = self.read_joins(at);
            self.bricks[at.0 as usize].joins[cell] = joins;
        }
        if joins & (1 << direction) == 0 {
            return None;
        }
        let axis = usize::from(direction / 2);
        let up = direction % 2 == 1;
        let stride = [1, BRICK as u16, (BRICK * BRICK) as u16][axis];
        let along = at.1 / stride % BRICK as u16;
        if up && along + 1 < BRICK as u16 {
            return Some((at.0, at.1 + stride));
        }
        if !up && along > 0 {
            return Some((at.0, at.1 - stride));
        }
        let across = stride * (BRICK as u16 - 1);
        let next = if up { at.1 - across } else { at.1 + across };
        let mut beside = self.bricks[at.0 as usize].beside[usize::from(direction)];
        if beside == NO_BRICK {
            let mut low = self.bricks[at.0 as usize].low;
            low[axis] += if up { BRICK } else { -BRICK };
            beside = self.brick(low);
            self.bricks[at.0 as usize].beside[usize::from(direction)] = beside;
        }
        Some((beside, next))
    }

    fn read_joins(&mut self, at: At) -> u8 {
        let place = self.place(at);
        let Some(chunk) = self.bricks[at.0 as usize].chunk else {
            return 0;
        };
        let key = place.map(|value| value.div_euclid(N as i64));
        let local = place.map(|value| value.rem_euclid(N as i64) as usize);
        let mut joins = 0;
        for direction in 0..6_u8 {
            let axis = usize::from(direction / 2);
            let up = direction % 2 == 1;
            let edge = local[axis] == if up { N - 1 } else { 0 };
            let joined = if edge {
                let [first, second] = ACROSS[axis];
                let bit = local[first] * N + local[second];
                let mut beyond = key;
                beyond[axis] += if up { 1 } else { -1 };
                let passes = chunk.passes(axis, usize::from(up), bit);
                self.incomplete |= passes && !self.graph.current(beyond);
                passes
                    && (self.graph.chunks.get(&beyond))
                        .is_some_and(|chunk| chunk.passes(axis, usize::from(!up), bit))
            } else {
                let cell = index(local);
                match &chunk.body {
                    Body::Open => true,
                    Body::Solid => false,
                    Body::Mixed(mixed) => {
                        let lower = if up { cell } else { cell - STRIDE[axis] };
                        get(&mixed.links[axis], lower)
                    }
                }
            };
            joins |= u8::from(joined) << direction;
        }
        joins
    }
}

/// Adds the cells of the straight line on from the last of `cells`.
fn push_line(cells: &mut Vec<Global>, to: Global) {
    let mut at = cells[cells.len() - 1];
    for direction in Line::between(at, to) {
        at[usize::from(direction / 2)] += if direction % 2 == 1 { 1 } else { -1 };
        cells.push(at);
    }
}

/// The steps from cell to cell along the straight line between two cells'
/// centres, each a direction.
struct Line {
    left: i64,
    up: [bool; 3],
    next: [f64; 3],
    delta: [f64; 3],
}

impl Line {
    fn between(from: Global, to: Global) -> Self {
        let span = [0, 1, 2].map(|axis| to[axis] - from[axis]);
        let delta = span.map(|value| 1.0 / value.unsigned_abs() as f64);
        Self {
            left: span.iter().map(|value| value.abs()).sum(),
            up: span.map(|value| value > 0),
            next: delta.map(|value| value * 0.5),
            delta,
        }
    }
}

impl Iterator for Line {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let axis = if self.next[0] <= self.next[1] && self.next[0] <= self.next[2] {
            0
        } else if self.next[1] <= self.next[2] {
            1
        } else {
            2
        };
        self.next[axis] += self.delta[axis];
        Some(axis as u8 * 2 + u8::from(self.up[axis]))
    }
}
