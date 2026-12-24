//! A press: the underside of a shape goes down into a soft ground, its sides
//! slump to as steep as the ground stands, and what it pressed out heaps up
//! beside it.

use std::sync::Arc;

use crate::{parts, settled, Cell, GroundMarks, Mark, Tile, CELLS, MOST_GROUNDS, STEP};

/// A turn: a unit quaternion x, y, z, w.
pub type Turn = [f32; 4];

/// A shape about its middle, by its half extents. A cylinder's and a
/// capsule's axis is y, of radius `half[0]`; a capsule's half height leaves
/// its ends out.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Box,
    Ellipsoid,
    Cylinder,
    Capsule,
    /// A sole over the box's width and length, turned about the vertical
    /// alone by what the turn does to its length.
    Stamp(Arc<Stamp>),
}

/// The underside of a sole: how high each cell of a grid over it is above
/// its lowest, metres, x fastest, from its left at the front (−z). A NaN or
/// negative cell touches nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct Stamp {
    pub across: usize,
    pub along: usize,
    pub relief: Vec<f32>,
}

/// One press.
#[derive(Debug, Clone, PartialEq)]
pub struct Press {
    /// The soft ground, 1 to 7.
    pub ground: u8,
    pub shape: Shape,
    /// Where it stands, in the grid's metres: the shape's middle over the
    /// ground, and the ground's height there.
    pub at: [f64; 3],
    /// Where it came from, pressing all the way.
    pub from: Option<[f64; 3]>,
    pub turn: Turn,
    pub half: [f32; 3],
    /// Up from the ground, of any length above 0.
    pub normal: [f32; 3],
    /// How far its lowest part goes below the ground's surface, metres.
    pub sink: f32,
}

/// What a press did.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pressed {
    /// Ground pressed out that was not already, cubic metres.
    pub volume: f64,
    /// Cells it went into.
    pub cells: u32,
}

/// The most cells a press's rectangle may have.
const MOST_CELLS: i64 = 1 << 22;
/// Places a cell is tested at, a side.
const TAPS: i32 = 3;

/// What a press works in, kept between presses.
#[derive(Clone, Default)]
pub(crate) struct Scratch {
    /// How far the shape goes down at each cell.
    sink: Vec<f32>,
    /// What each cell's mark was.
    before: Vec<Mark>,
    /// Ground pressed out of each cell, and that spread.
    out: Vec<f32>,
    spread: Vec<f32>,
    line: Vec<f32>,
    /// The cells of a tile that it changes.
    laid: Vec<(usize, Cell)>,
}

/// The cells a press works on.
#[derive(Clone, Copy)]
struct Rect {
    first: [i64; 2],
    across: usize,
    down: usize,
}

/// `v` turned back by `turn`.
fn turned_back([x, y, z, w]: Turn, v: [f32; 3]) -> [f32; 3] {
    let u = [-x, -y, -z];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let t = cross(u, v).map(|v| 2.0 * v);
    let s = cross(u, t);
    std::array::from_fn(|i| v[i] + w * t[i] + s[i])
}

/// The rows of the matrix that turns by `turn`: how much of each of the
/// shape's axes lies along x, then along y and z. An axis of the shape is a
/// column.
fn rows(turn: Turn) -> [[f32; 3]; 3] {
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|axis| turned_back(turn, axis))
}

/// How far up a ray meets a slab of half width `half`, going in and out.
fn slab(from: f32, along: f32, half: f32) -> (f32, f32) {
    if along.abs() < 1e-6 {
        return if from.abs() <= half {
            (f32::NEG_INFINITY, f32::INFINITY)
        } else {
            (f32::INFINITY, f32::NEG_INFINITY)
        };
    }
    let (a, b) = ((-half - from) / along, (half - from) / along);
    (a.min(b), a.max(b))
}

/// Where a ray goes into the quadric a t² + 2 b t + c ≤ 0.
fn quadric(a: f32, b: f32, c: f32) -> (f32, f32) {
    if a < 1e-9 {
        return if c <= 0.0 {
            (f32::NEG_INFINITY, f32::INFINITY)
        } else {
            (f32::INFINITY, f32::NEG_INFINITY)
        };
    }
    let square = b * b - a * c;
    if square < 0.0 {
        return (f32::INFINITY, f32::NEG_INFINITY);
    }
    let root = square.sqrt();
    ((-b - root) / a, (-b + root) / a)
}

/// The height, over its middle, of the lowest part of `shape` above a place
/// `offset` from it over the ground, turned by the [`rows`] `turn`; infinite
/// beside it.
fn underside(shape: &Shape, turn: [[f32; 3]; 3], half: [f32; 3], offset: [f32; 2]) -> f32 {
    let from = std::array::from_fn(|i| turn[0][i] * offset[0] + turn[2][i] * offset[1]);
    let up = turn[1];
    let meet = |spans: &[(f32, f32)]| {
        let into = spans.iter().fold(f32::NEG_INFINITY, |t, s| t.max(s.0));
        let out = spans.iter().fold(f32::INFINITY, |t, s| t.min(s.1));
        if into <= out {
            into
        } else {
            f32::INFINITY
        }
    };
    let round = |from: [f32; 3], up: [f32; 3], axes: &[usize]| {
        let sum = |of: &dyn Fn(usize) -> f32| axes.iter().map(|&axis| of(axis)).sum::<f32>();
        quadric(
            sum(&|i| up[i] * up[i]),
            sum(&|i| up[i] * from[i]),
            sum(&|i| from[i] * from[i]) - 1.0,
        )
    };
    match shape {
        Shape::Box => meet(&[0, 1, 2].map(|i| slab(from[i], up[i], half[i]))),
        Shape::Ellipsoid => {
            let by = |v: [f32; 3]| std::array::from_fn(|i| v[i] / half[i]);
            meet(&[round(by(from), by(up), &[0, 1, 2])])
        }
        Shape::Cylinder | Shape::Capsule => {
            let by = |v: [f32; 3]| v.map(|v| v / half[0]);
            let body = meet(&[
                round(by(from), by(up), &[0, 2]),
                slab(from[1], up[1], half[1]),
            ]);
            if *shape == Shape::Cylinder {
                return body;
            }
            [-half[1], half[1]].into_iter().fold(body, |lowest, end| {
                let from = by([from[0], from[1] - end, from[2]]);
                lowest.min(meet(&[round(from, by(up), &[0, 1, 2])]))
            })
        }
        Shape::Stamp(_) => f32::INFINITY,
    }
}

impl Stamp {
    /// Its relief at `at`, 0 to 1 over its width and length.
    fn relief(&self, at: [f32; 2]) -> f32 {
        if at.iter().any(|v| !(0.0..1.0).contains(v)) {
            return f32::INFINITY;
        }
        let x = (at[0] * self.across as f32) as usize;
        let z = (at[1] * self.along as f32) as usize;
        match self.relief.get(z * self.across + x) {
            Some(relief) if *relief >= 0.0 => *relief,
            _ => f32::INFINITY,
        }
    }
}

impl Press {
    /// How far its shape reaches over the ground from its middle, x and z.
    fn reach(&self) -> [f32; 2] {
        let rows = rows(self.turn);
        let half = match self.shape {
            Shape::Cylinder => [self.half[0], self.half[1], self.half[0]],
            Shape::Capsule => [self.half[0], self.half[1] + self.half[0], self.half[0]],
            Shape::Stamp(_) => {
                let reach = self.half[0].hypot(self.half[2]);
                return [reach; 2];
            }
            Shape::Box | Shape::Ellipsoid => self.half,
        };
        [0, 2].map(|axis| {
            (0..3)
                .map(|i| rows[axis][i].abs() * half[i])
                .sum::<f32>()
                .max(0.0)
        })
    }

    /// The middles it presses at on its way, the last where it stands.
    fn way(&self, cell: f64) -> Vec<[f64; 2]> {
        let to = [self.at[0], self.at[2]];
        let Some(from) = self.from.map(|from| [from[0], from[2]]) else {
            return vec![to];
        };
        let apart = (to[0] - from[0]).hypot(to[1] - from[1]);
        let least = self.half[0].min(self.half[2]).max(0.0);
        let step = (f64::from(least) / 3.0).max(cell * 0.5);
        let steps = (apart / step).ceil().clamp(1.0, 4096.0) as usize;
        (1..=steps)
            .map(|step| {
                let share = step as f64 / steps as f64;
                std::array::from_fn(|i| from[i] + (to[i] - from[i]) * share)
            })
            .collect()
    }
}

impl GroundMarks {
    /// Press a shape into the ground. None where the press asks for more
    /// cells than there is any use for, or for a ground there is none of.
    pub fn press(&mut self, press: &Press) -> Option<Pressed> {
        let id = usize::from(press.ground);
        if !(1..=MOST_GROUNDS).contains(&id) || press.at.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let ground = self.grounds[id];
        let cell = self.grid.cell_size;
        let sink = press.sink.min(crate::MOST_PRESSED * STEP);
        if sink <= 0.0 {
            return Some(Pressed::default());
        }
        let way = press.way(cell);
        let reach = press.reach();
        let fall = ground.slope.max(0.05) * cell as f32;
        // Its sides, then its rim.
        let margin = (sink / fall).ceil() as i64 + rim_cells(sink, cell) * 2 + 2;
        let rect = {
            let bound = |axis: usize, far: bool| {
                let edge = way.iter().map(|at| at[axis]);
                let edge = if far {
                    edge.fold(f64::NEG_INFINITY, f64::max) + f64::from(reach[axis])
                } else {
                    edge.fold(f64::INFINITY, f64::min) - f64::from(reach[axis])
                };
                (edge / cell).floor() as i64
            };
            let first = [0, 1].map(|axis| bound(axis, false) - margin);
            let last = [0, 1].map(|axis| bound(axis, true) + margin);
            let size = [0, 1].map(|axis| last[axis] - first[axis] + 1);
            if size.iter().any(|size| *size <= 0 || *size > MOST_CELLS)
                || size[0] * size[1] > MOST_CELLS
            {
                return None;
            }
            Rect {
                first,
                across: size[0] as usize,
                down: size[1] as usize,
            }
        };
        self.presses += 1;
        let mut scratch = std::mem::take(&mut self.scratch);
        sink_in(press, sink, &way, cell, rect, &mut scratch.sink);
        slump(&mut scratch.sink, rect, fall);
        let mut all = Pressed::default();
        for level in self.grid.levels(press.at[1]) {
            let pressed = self.lay(press.ground, level, rect, sink, &mut scratch);
            if level == self.grid.level(press.at[1]) {
                all = pressed;
            }
        }
        self.scratch = scratch;
        self.forget();
        Some(all)
    }

    /// Put what `scratch.sink` goes down by into the marks of a level.
    fn lay(&mut self, id: u8, level: i32, rect: Rect, sink: f32, scratch: &mut Scratch) -> Pressed {
        let Rect { across, down, .. } = rect;
        let area = self.grid.cell_size * self.grid.cell_size;
        let mut pressed = Pressed::default();
        self.area(level, rect.first, across, down, &mut scratch.before);
        scratch.out.clear();
        for (goes, mark) in scratch.sink.iter().zip(&scratch.before) {
            // A mark is kept in steps: standing in one presses nothing.
            let mut out = goes - mark.pressed;
            if out < STEP || out.is_nan() {
                out = 0.0;
            } else {
                pressed.volume += f64::from(out) * area;
                pressed.cells += 1;
            }
            scratch.out.push(out);
        }
        if pressed.cells == 0 {
            return pressed;
        }
        let rim = self.grounds[usize::from(id)].rim.clamp(0.0, 1.0);
        let heap = if rim > 0.0 {
            let reach = rim_cells(sink, self.grid.cell_size) as usize;
            spread(
                &scratch.out,
                &mut scratch.spread,
                &mut scratch.line,
                rect,
                reach,
            );
            // Only ground nothing has gone into takes any.
            let takes = |at: usize| {
                if scratch.sink[at] > 0.0 || scratch.before[at].pressed > 0.0 {
                    0.0
                } else {
                    scratch.spread[at]
                }
            };
            let room: f32 = (0..across * down).map(takes).sum();
            let out: f32 = scratch.out.iter().sum();
            if room > 0.0 {
                rim * out / room
            } else {
                0.0
            }
        } else {
            0.0
        };
        let mut laid = std::mem::take(&mut scratch.laid);
        let most = sink * 0.6;
        let after = |at: usize| {
            let before = scratch.before[at];
            let goes = scratch.sink[at];
            if goes > 0.0 {
                // What had heaped up there is trodden in with it.
                let kept = if goes >= before.pressed {
                    0.0
                } else {
                    before.rim
                };
                (before.pressed.max(goes), kept)
            } else if heap > 0.0 && before.pressed == 0.0 {
                let added = scratch.spread[at] * heap;
                let rim = if added > 0.0 {
                    (before.rim + added).min(most.max(before.rim))
                } else {
                    before.rim
                };
                (0.0, rim)
            } else {
                (before.pressed, before.rim)
            }
        };
        for (key, part) in parts(level, rect.first, across, down) {
            for (place, at) in part.cells(rect.first, across) {
                let before = scratch.before[at];
                let after = after(at);
                if after != (before.pressed, before.rim) {
                    laid.push((place, Cell::new(after.0, after.1, id)));
                }
            }
            self.put(key, &laid);
            laid.clear();
        }
        scratch.laid = laid;
        pressed
    }

    /// Cells of a tile, by their places in it.
    fn put(&mut self, key: crate::TileKey, cells: &[(usize, Cell)]) {
        let filled = self.tiles.get(&key).map(|tile| tile.filled);
        let plain = || cells.iter().all(|(_, cell)| *cell == Cell::default());
        if cells.is_empty() || filled.is_none() && plain() {
            return;
        }
        // The other cells have to have had what was laid into them, or these
        // would have it twice over.
        if filled.is_some_and(|filled| filled != self.filled) {
            self.settle_now(key);
        }
        let filled = self.filled;
        let tile = self.tiles.entry(key).or_insert_with(|| Tile {
            cells: vec![Cell::default(); CELLS],
            pressed_at: 0,
            filled,
            grounds: 0,
        });
        tile.pressed_at = self.presses;
        let mut changed = false;
        for (place, cell) in cells {
            if tile.cells[*place] != *cell {
                tile.cells[*place] = *cell;
                tile.grounds |= 1 << cell.ground();
                changed = true;
            }
        }
        if changed {
            self.changed.insert(key);
        }
    }

    /// Take what is still to come out of a tile's cells, plainly.
    fn settle_now(&mut self, key: crate::TileKey) {
        let tile = &self.tiles[&key];
        let laid = self.laid(tile);
        let cells = tile
            .cells
            .iter()
            .map(|cell| {
                let mark = settled(*cell, &laid);
                Cell::new(mark.pressed, mark.rim, mark.ground)
            })
            .collect();
        let filled = self.filled;
        let tile = self.tiles.get_mut(&key).expect("the tile is here");
        tile.cells = cells;
        tile.filled = filled;
        self.changed.insert(key);
    }
}

/// How far a rim reaches beside a mark `sink` deep, in cells.
fn rim_cells(sink: f32, cell: f64) -> i64 {
    ((f64::from(sink) * 0.7 / cell).round() as i64).clamp(1, 24)
}

/// How far down the shape goes at each cell, the mean over places in it.
fn sink_in(press: &Press, sink: f32, way: &[[f64; 2]], cell: f64, rect: Rect, into: &mut Vec<f32>) {
    into.clear();
    into.resize(rect.across * rect.down, 0.0);
    let rows = rows(press.turn);
    // The way the shape's length points over the ground.
    let along = {
        let z = [rows[0][2], rows[2][2]];
        let length = z[0].hypot(z[1]);
        if length > 1e-6 {
            z.map(|v| v / length)
        } else {
            [0.0, 1.0]
        }
    };
    let normal = press.normal;
    let rise = if normal[1] > 1e-3 {
        [-normal[0] / normal[1], -normal[2] / normal[1]]
    } else {
        [0.0, 0.0]
    };
    let over = |offset: [f32; 2]| -> f32 {
        if let Shape::Stamp(stamp) = &press.shape {
            let x = offset[0] * along[1] - offset[1] * along[0];
            let z = offset[0] * along[0] + offset[1] * along[1];
            return stamp.relief([
                x / (2.0 * press.half[0]) + 0.5,
                z / (2.0 * press.half[2]) + 0.5,
            ]);
        }
        underside(&press.shape, rows, press.half, offset)
            - rise[0] * offset[0]
            - rise[1] * offset[1]
    };
    let reach = press.reach();
    // How far its lowest part hangs below its middle.
    let lowest = if matches!(press.shape, Shape::Stamp(_)) {
        0.0
    } else {
        let step = (cell as f32 * 0.5).min(reach[0].min(reach[1]).max(1e-3) * 0.5);
        let counts = reach.map(|reach| ((reach / step).ceil() as i32).min(16));
        let mut lowest = f32::INFINITY;
        for z in -counts[1]..=counts[1] {
            for x in -counts[0]..=counts[0] {
                let share = [
                    x as f32 / counts[0].max(1) as f32,
                    z as f32 / counts[1].max(1) as f32,
                ];
                // Not on the very edge, which a ray up may miss.
                lowest = lowest.min(over([0, 1].map(|i| share[i] * reach[i] * 0.999)));
            }
        }
        lowest
    };
    if !lowest.is_finite() {
        return;
    }
    let taps = (TAPS * TAPS) as f32;
    for middle in way {
        // Cells it may reach, from the middle's own.
        let bound = |axis: usize, side: f64| {
            let edge = middle[axis] + side * f64::from(reach[axis]);
            let size = [rect.across, rect.down][axis] as i64;
            ((edge / cell).floor() as i64 - rect.first[axis]).clamp(0, size - 1)
        };
        for z in bound(1, -1.0)..=bound(1, 1.0) {
            for x in bound(0, -1.0)..=bound(0, 1.0) {
                let corner: [f32; 2] = std::array::from_fn(|axis| {
                    let at = rect.first[axis] + [x, z][axis];
                    (at as f64 * cell - middle[axis]) as f32
                });
                let mut sum = 0.0;
                for tap in 0..TAPS * TAPS {
                    let part = [tap % TAPS, tap / TAPS]
                        .map(|v| (v as f32 + 0.5) / TAPS as f32 * cell as f32);
                    let high = over([corner[0] + part[0], corner[1] + part[1]]) - lowest;
                    sum += (sink - high).max(0.0);
                }
                let place = &mut into[z as usize * rect.across + x as usize];
                *place = place.max(sum / taps);
            }
        }
    }
}

/// Nothing stands steeper beside a deeper cell than falls `fall` over a
/// cell: two sweeps, each cell from the ones about it already done.
fn slump(sink: &mut [f32], rect: Rect, fall: f32) {
    let (across, down) = (rect.across as i64, rect.down as i64);
    let corner = fall * std::f32::consts::SQRT_2;
    let mut sweep = |x: i64, z: i64, beside: [(i64, i64, f32); 4]| {
        let at = (z * across + x) as usize;
        let mut deepest = sink[at];
        for (dx, dz, fall) in beside {
            let (x, z) = (x + dx, z + dz);
            if x >= 0 && z >= 0 && x < across && z < down {
                deepest = deepest.max(sink[(z * across + x) as usize] - fall);
            }
        }
        sink[at] = deepest;
    };
    for z in 0..down {
        for x in 0..across {
            sweep(
                x,
                z,
                [
                    (-1, 0, fall),
                    (0, -1, fall),
                    (-1, -1, corner),
                    (1, -1, corner),
                ],
            );
        }
    }
    for z in (0..down).rev() {
        for x in (0..across).rev() {
            sweep(
                x,
                z,
                [(1, 0, fall), (0, 1, fall), (1, 1, corner), (-1, 1, corner)],
            );
        }
    }
}

/// `from` spread over `reach` cells each way, twice, so it dies out evenly.
fn spread(from: &[f32], into: &mut Vec<f32>, line: &mut Vec<f32>, rect: Rect, reach: usize) {
    into.clear();
    into.extend_from_slice(from);
    let wide = (2 * reach + 1) as f32;
    let mut run = |into: &mut [f32], start: usize, step: usize, count: usize| {
        line.clear();
        line.extend((0..count).map(|i| into[start + i * step]));
        let mut sum: f32 = line.iter().take(reach).sum();
        for i in 0..count {
            if let Some(next) = line.get(i + reach) {
                sum += next;
            }
            if i > reach {
                sum -= line[i - reach - 1];
            }
            into[start + i * step] = sum.max(0.0) / wide;
        }
    };
    for _ in 0..2 {
        for z in 0..rect.down {
            run(into, z * rect.across, 1, rect.across);
        }
        for x in 0..rect.across {
            run(into, x, rect.across, rect.down);
        }
    }
}
