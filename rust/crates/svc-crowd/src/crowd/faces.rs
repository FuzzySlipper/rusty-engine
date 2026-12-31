//! The walls in the cells bodies come into. A cell has closed sides, but not
//! how near a wall is there: the crowd asks for that where somebody walks, and
//! keeps bodies clear of it.

use super::*;
use crate::WAYS;

/// Cells whose walls are asked for in an update. Each costs some 10 µs, once
/// until other walls stand there.
const ASKS: usize = 16;
/// What of its radius a body that looks where to go keeps from walls: who
/// stands at one still sees along it.
const PASSES: f32 = 0.9;
/// What of its radius a step may hold it off its way and still be no hindrance:
/// a little more than what it does not keep.
const HELD_OFF: f32 = 0.15;
/// How straight against its way that is where it stops it: elsewhere it slides
/// on along the wall.
const AGAINST: f32 = 0.8;
/// The same at the edge of the ground, where the least that it is held off
/// stops who goes that straight at it.
const SQUARE: f32 = 0.95;
/// Metres up or down to a cell beside its own that somebody may stand in.
const LEVEL: f32 = 0.5;
/// Metres off its way that are none.
const GIVES: f32 = 0.001;

/// A stretch of a wall seen from above, in metres from the middle of the cell
/// it is in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    ends: [[f32; 2]; 2],
    /// How near the ground's own body comes to it on its ways. Nobody is kept
    /// further off, so that all of them stay open.
    most: f32,
}

impl Face {
    /// Between two points of a wall, for a cell with those straight ways.
    pub fn new(ends: [[f32; 2]; 2], ways: &[[[f32; 2]; 2]]) -> Self {
        let near = ways
            .iter()
            .map(|way| between(*way, ends))
            .filter(|far| *far > 0.0);
        let most = near.fold(f32::INFINITY, f32::min);
        Self { ends, most }
    }

    /// How near the ground's own body comes to it.
    pub fn most(&self) -> f32 {
        self.most
    }

    /// The point nearest `at` that is `radius` from the wall, on the side of it
    /// that `from` is on.
    fn clear(&self, from: [f32; 2], at: [f32; 2], radius: f32) -> [f32; 2] {
        let near = nearest(self.ends, at);
        let off = [0, 1].map(|axis| at[axis] - near[axis]);
        let far = off[0].hypot(off[1]);
        let through = parted([from, at], self.ends);
        let radius = radius.min(self.most);
        if far >= radius && !through {
            return at;
        }
        let out = if through || far < 1e-4 {
            let [[ax, az], [bx, bz]] = self.ends;
            let ([x, z], _) = unit([az - bz, bx - ax]).unwrap_or_default();
            let side = dot([from[0] - ax, from[1] - az], [x, z]).signum();
            [x * side, z * side]
        } else {
            off.map(|off| off / far)
        };
        [0, 1].map(|axis| near[axis] + out[axis] * radius)
    }
}

/// Whether two stretches cross.
fn parted(a: [[f32; 2]; 2], b: [[f32; 2]; 2]) -> bool {
    let side = |[from, to]: [[f32; 2]; 2], at: [f32; 2]| {
        (to[0] - from[0]) * (at[1] - from[1]) - (to[1] - from[1]) * (at[0] - from[0])
    };
    let parts = |of: [[f32; 2]; 2], by: [[f32; 2]; 2]| side(by, of[0]) * side(by, of[1]) < 0.0;
    parts(a, b) && parts(b, a)
}

/// Metres between two stretches.
fn between(a: [[f32; 2]; 2], b: [[f32; 2]; 2]) -> f32 {
    if parted(a, b) {
        return 0.0;
    }
    let far = |stretch, at| apart(nearest(stretch, at), at);
    (far(a, b[0]).min(far(a, b[1]))).min(far(b, a[0]).min(far(b, a[1])))
}

/// The point of a stretch nearest another.
fn nearest([from, to]: [[f32; 2]; 2], at: [f32; 2]) -> [f32; 2] {
    let along = [to[0] - from[0], to[1] - from[1]];
    let long = dot(along, along).max(1e-8);
    let share = dot([at[0] - from[0], at[1] - from[1]], along) / long;
    [0, 1].map(|axis| from[axis] + along[axis] * share.clamp(0.0, 1.0))
}

/// Where a line comes into a square about nothing and where it leaves it, if it
/// does.
fn crossings([from, to]: [[f32; 2]; 2], half: f32) -> [Option<[f32; 2]>; 2] {
    let (mut enters, mut leaves) = (0.0f32, 1.0f32);
    for axis in [0, 1] {
        let way = to[axis] - from[axis];
        if way != 0.0 {
            let sides = [-half, half].map(|side| (side - from[axis]) / way);
            enters = enters.max(sides[0].min(sides[1]));
            leaves = leaves.min(sides[0].max(sides[1]));
        }
    }
    let at = |share: f32| [0, 1].map(|axis| from[axis] + (to[axis] - from[axis]) * share);
    let crosses = enters <= leaves;
    [
        (crosses && enters > 0.0).then(|| at(enters)),
        (crosses && leaves < 1.0).then(|| at(leaves)),
    ]
}

/// What is known of the walls of a ground.
#[derive(Debug, Default)]
pub(super) struct Faces {
    cells: HashMap<u32, Known>,
    walls: u32,
}

/// What is known of the walls in and by a cell.
#[derive(Debug, Default)]
struct Known {
    /// Which walls of the ground those were.
    walls: u32,
    /// Where the ground's own body stands.
    stand: [f32; 2],
    faces: Vec<Face>,
}

impl Faces {
    /// Others stand there now. Those known count until they are asked again, so that
    /// nobody is pushed into one meanwhile, but not where the ground opened: who came
    /// in where a wall is gone would be held off it.
    pub(super) fn renew(&mut self, was: &Ground, is: &Ground) {
        self.walls += 1;
        self.cells.retain(|cell, _| !is.opened_about(was, *cell));
    }

    /// Where a body may be in a cell that is to be at `at`. Who is put there
    /// gets to the side of the walls on which the cell is.
    fn clear(&self, cell: u32, from: Option<[f32; 2]>, at: [f32; 2], radius: f32) -> [f32; 2] {
        let Some(known) = self.cells.get(&cell) else {
            return at;
        };
        let from = from.unwrap_or(known.stand);
        let mut free = at;
        // Out of one it may have come into another.
        for _ in 0..3 {
            let last = free;
            let once = |at, face: &Face| face.clear(from, at, radius);
            free = known.faces.iter().fold(free, once);
            if free == last {
                break;
            }
        }
        free
    }
}

impl FloorView<'_> {
    /// The cell a straight line from a point in a cell to another ends in, if a
    /// body can go along it past the walls that are known and `may` go into
    /// each cell on it.
    pub(super) fn sees(
        &self,
        walker: &Walker,
        to: [f32; 2],
        mut may: impl FnMut(u32) -> bool,
    ) -> Option<u32> {
        let (ground, at) = (self.ground, flat(walker.at));
        let radius = walker.radius();
        let way = unit([to[0] - at[0], to[1] - at[1]]);
        let passes = |cell: u32| {
            let middle = flat(ground.middle(cell));
            let line = [at, to].map(|at| [at[0] - middle[0], at[1] - middle[1]]);
            // Where it comes in and goes out, no step may hold it off its way:
            // it would stay there.
            let half = ground.size() * 0.5;
            let stays = |at: [f32; 2]| {
                let on = [at[0] + middle[0], at[1] + middle[1]];
                let from = Some(line[0]);
                let clear = |cell, _, at| self.faces.clear(cell, from, at, radius);
                let free = |held: [f32; 2], least: f32, against: f32, crosses: bool| {
                    let off = unit([held[0] - on[0], held[1] - on[1]]);
                    let hinders = off.filter(|(_, far)| *far > least).zip(way);
                    hinders.is_none_or(|((off, _), (way, _))| {
                        let into = dot(off, way);
                        if into <= -against {
                            return false;
                        }
                        if crosses && into < 0.0 {
                            // Sliding along a cut corner must still cross this side.
                            let slide = [0, 1].map(|axis| way[axis] - into * off[axis]);
                            for axis in [0, 1] {
                                if at[axis].abs() >= half - 1e-4 && slide[axis] * way[axis] <= 0.0 {
                                    return false;
                                }
                            }
                        }
                        true
                    })
                };
                let held = ground.within(cell, on, &clear);
                held == on
                    || free(held, radius * HELD_OFF, AGAINST, false)
                        && free(ground.within(cell, on, &|_, _, at| at), GIVES, SQUARE, true)
            };
            if !crossings(line, half).into_iter().flatten().all(stays) {
                return false;
            }
            let Some(known) = self.faces.cells.get(&cell) else {
                return true;
            };
            let least = |face: &Face| radius.min(face.most) * PASSES;
            (known.faces.iter())
                .all(|face| !parted(line, face.ends) && between(line, face.ends) >= least(face))
        };
        let middle = flat(ground.middle(walker.cell));
        let line = [at, to].map(|at| [at[0] - middle[0], at[1] - middle[1]]);
        let enters = crossings(line, ground.size() * 0.5)[0];
        let comes_in = |enters| ground.comes_in(walker.cell, [line[0], enters]);
        if !enters.is_none_or(comes_in) || !passes(walker.cell) {
            return None;
        }
        ground.line(walker.cell, at, to, |cell| may(cell) && passes(cell))
    }

    /// Whether a wall that is known in or by a cell is between two points.
    pub(super) fn parts(&self, cell: u32, line: [[f32; 2]; 2]) -> bool {
        let middle = flat(self.ground.middle(cell));
        let line = line.map(|at| [at[0] - middle[0], at[1] - middle[1]]);
        let known = self.faces.cells.get(&cell);
        known.is_some_and(|known| known.faces.iter().any(|face| parted(line, face.ends)))
    }

    /// Whether a body of `radius` fits straight along `line` past the walls
    /// known in or by `cell`.
    pub(super) fn clears(&self, cell: u32, line: [[f32; 2]; 2], radius: f32) -> bool {
        let middle = flat(self.ground.middle(cell));
        let line = line.map(|at| [at[0] - middle[0], at[1] - middle[1]]);
        let Some(known) = self.faces.cells.get(&cell) else {
            return true;
        };
        known.faces.iter().all(|face| {
            let least = radius
                .min(face.most)
                .min(apart(nearest(face.ends, line[0]), line[0]))
                .min(apart(nearest(face.ends, line[1]), line[1]))
                * PASSES;
            !parted(line, face.ends) && between(line, face.ends) >= least
        })
    }

    /// The cell in which somebody stands who goes to a point of a cell, and where,
    /// as near the point as can be. A point on the edge of its cell may be behind a
    /// wall from where one stands in that cell: then it is in the cell beside, if a
    /// way leads there.
    pub(super) fn end(&self, walker: &Walker, cell: u32, point: [f32; 2]) -> (u32, [f32; 2]) {
        let (radius, leaps) = (walker.body.radius, walker.body.leaps);
        let half = self.ground.size() * 0.5;
        let end = |cell: u32| {
            let (at, middle) = (
                self.within(cell, point, radius),
                flat(self.ground.middle(cell)),
            );
            [0, 1].map(|axis| at[axis].clamp(middle[axis] - half, middle[axis] + half))
        };
        let over = self.over(cell, point, radius);
        if over != NONE && self.ground.joined(walker.cell, over, leaps) {
            let there = end(over);
            if ![cell, over]
                .iter()
                .any(|by| self.parts(*by, [there, point]))
            {
                return (over, there);
            }
        }
        (cell, end(cell))
    }

    /// The cell beside its own from which somebody goes on who has a wall between it
    /// and where one stands in its own. Who goes round the end of a wall may come
    /// into such a cell, the further the less room it takes.
    pub(super) fn over(&self, own: u32, at: [f32; 2], radius: f32) -> u32 {
        let ground = self.ground;
        let clear = |cell: u32| {
            let line = [at, self.stand(cell)];
            [own, cell].into_iter().all(|by| {
                let middle = flat(ground.middle(by));
                let line = line.map(|at| [at[0] - middle[0], at[1] - middle[1]]);
                let known = self.faces.cells.get(&by);
                let mut faces = known.into_iter().flat_map(|known| &known.faces);
                let least = |face: &Face| radius.min(face.most) * PASSES;
                faces.all(|face| between(line, face.ends) >= least(face))
            })
        };
        if clear(own) {
            return NONE;
        }
        let middle = flat(ground.middle(own));
        let [x, y, z] = ground.cells()[own as usize];
        let floor = ground.middle(own)[1];
        let near = |(dx, dz): (i32, i32)| {
            let off = (at[0] - middle[0]) * dx as f32 + (at[1] - middle[1]) * dz as f32;
            off > 0.0
        };
        let beside = (WAYS[..4].iter()).filter(|way| near(**way));
        let cells = beside
            .flat_map(|(dx, dz)| [0, 1, -1].map(|rise| ground.cell_at(x + dx, y + rise, z + dz)));
        let mut cells = cells.filter(|cell| {
            *cell != NONE
                && !ground.closed(*cell)
                && (ground.middle(*cell)[1] - floor).abs() < LEVEL
                && clear(*cell)
        });
        cells.next().unwrap_or(NONE)
    }

    /// How much of a metre along the ground is level, for who goes some way from a
    /// point: less the steeper it is, up or down.
    pub(super) fn level(&self, cell: u32, at: [f32; 2], way: [f32; 2]) -> f32 {
        /// Metres over which the slope is taken.
        const OVER: f32 = 0.1;
        let Some((way, _)) = unit(way) else {
            return 1.0;
        };
        let on = [0, 1].map(|axis| at[axis] + way[axis] * OVER);
        let rise = self.ground.floor(cell, on) - self.ground.floor(cell, at);
        OVER / OVER.hypot(rise)
    }

    /// Where the ground's own body stands in a cell: steps lead from there to
    /// where it stands in the next.
    pub(super) fn stand(&self, cell: u32) -> [f32; 2] {
        let middle = flat(self.ground.middle(cell));
        let known = self.faces.cells.get(&cell);
        let off = known.map_or(self.ground.stand(cell), |known| known.stand);
        [middle[0] + off[0], middle[1] + off[1]]
    }

    /// The point nearest another at which a body may stand in a cell.
    pub(super) fn within(&self, cell: u32, point: [f32; 2], radius: f32) -> [f32; 2] {
        let clear = |cell, from, at| self.faces.clear(cell, from, at, radius);
        self.ground.within(cell, point, &clear)
    }

    /// Takes a body from a point in a cell towards another, along walls.
    pub(super) fn go(
        &self,
        cell: u32,
        from: [f32; 2],
        to: [f32; 2],
        radius: f32,
    ) -> (u32, [f32; 2]) {
        let ground = self.ground;
        let clear = |cell: u32, from: Option<[f32; 2]>, at: [f32; 2]| {
            if self.faces.cells.contains_key(&cell) {
                return self.faces.clear(cell, from, at, radius);
            }
            // Not known yet: what is known beside it reaches a little into it.
            let beside = (0..WAYS.len()).map(|way| ground.step(cell, way));
            let known = beside.filter(|to| self.faces.cells.contains_key(to));
            known.fold(at, |at, known| {
                let (one, other) = (ground.middle(known), ground.middle(cell));
                let off = [other[0] - one[0], other[2] - one[2]];
                let there = |at: [f32; 2]| [at[0] + off[0], at[1] + off[1]];
                let free = self.faces.clear(known, from.map(there), there(at), radius);
                match free == there(at) {
                    true => at,
                    false => [free[0] - off[0], free[1] - off[1]],
                }
            })
        };
        self.ground.go(cell, from, to, &clear)
    }
}

impl Walker {
    /// How wide it is as it has turned.
    pub(super) fn radius(&self) -> f32 {
        self.body.radius * (1.0 - (1.0 - self.body.narrows) * self.slim)
    }
}

impl Crowd {
    /// Asks for the walls of cells somebody has come into.
    pub(super) fn mind_faces(&mut self, walls: &mut dyn Collision) {
        let mut asks = ASKS;
        let mut asked: Vec<(u64, u32, u32)> = Vec::new();
        let (mut put, mut pressed) = (Vec::new(), Vec::new());
        for (index, walker) in self.walkers.iter_mut().enumerate() {
            let (ground, view, cell) = (walker.body.ground, walker.view, walker.cell);
            if walker.body.mover != Mover::Crowd
                || (view == 0 && (ground, 0, cell) == walker.looked)
            {
                continue;
            }
            let floor = self.floors.iter_mut().find(|floor| floor.id == ground);
            let Some(floor) = floor.filter(|_| cell != NONE) else {
                continue;
            };
            let (view_ground, faces, faces_id) = floor.ground_and_faces_mut(view);
            if (ground, faces_id, cell) == walker.looked {
                continue;
            }
            let known = faces.cells.get(&cell);
            if known.is_none_or(|known| known.walls != faces.walls) {
                let cells = view_ground.cells();
                let ways = (0..WAYS.len()).map(|way| view_ground.step(cell, way));
                let open: Vec<u32> = ways.filter(|to| *to != NONE).collect();
                // A wall in the cell beside may reach a body in one that is open
                // to all sides, or have shifted where one stands without closing
                // any step.
                let shut = |cell: u32| {
                    view_ground.stand(cell) != [0.0, 0.0]
                        || (0..WAYS.len()).any(|way| view_ground.step(cell, way) == NONE)
                };
                let walled = open.len() < WAYS.len()
                    || view_ground.stand(cell) != [0.0, 0.0]
                    || open.iter().any(|to| shut(*to));
                let open: Vec<[i32; 3]> = open.iter().map(|to| cells[*to as usize]).collect();
                let mut known = Known {
                    walls: faces.walls,
                    stand: view_ground.stand(cell),
                    faces: Vec::new(),
                };
                if walled {
                    if asks == 0 {
                        continue;
                    }
                    asks -= 1;
                    let at = cells[cell as usize];
                    known.stand = walls.faces(ground, at, &open, &mut known.faces);
                    asked.push((ground, faces_id, cell));
                }
                faces.cells.insert(cell, known);
            }
            if std::mem::take(&mut walker.pressed) {
                pressed.push(index);
            } else if walker.looked.2 == NONE {
                put.push(index);
            }
            walker.looked = (ground, faces_id, cell);
        }
        for index in pressed {
            let walker = &self.walkers[index];
            let (cell, at) = (walker.cell, walker.out.unwrap_or(walker.at));
            if walker.flies.is_some() || walker.afloat {
                continue;
            }
            if let Some(view) = self.view_of(walker) {
                let [x, z] = view.within(cell, flat(at), walker.radius());
                let to = [x, view.ground.floor(cell, [x, z]), z];
                self.walkers[index].comes_out(to);
            }
        }
        if asked.is_empty() {
            return;
        }
        // Who only stands there is moved by nothing else.
        for index in 0..self.walkers.len() {
            let walker = &self.walkers[index];
            if walker.body.mover != Mover::Crowd
                || walker.flies.is_some()
                || walker.afloat
                || walker.out.is_some()
            {
                continue;
            }
            let Some(floor) = self.floor(walker.body.ground) else {
                continue;
            };
            let on = (walker.body.ground, floor.faces_of(walker.view), walker.cell);
            if !asked.contains(&on) {
                continue;
            }
            let view = floor.view(walker.view);
            let (at, radius) = (flat(walker.at), walker.radius());
            let [x, z] = if put.contains(&index) {
                view.within(on.2, at, radius)
            } else {
                view.go(on.2, at, at, radius).1
            };
            let at = [x, view.ground.floor(on.2, [x, z]), z];
            if put.contains(&index) {
                self.walkers[index].at = at;
            } else if flat(walker.at) != [x, z] {
                self.walkers[index].comes_out(at);
            }
        }
    }
}
