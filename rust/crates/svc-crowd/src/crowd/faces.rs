//! The walls in the cells bodies come into. A cell has closed sides, but not
//! how near a wall is there: the crowd asks for that where somebody walks, and
//! keeps bodies clear of it.

use super::*;

/// Cells whose walls are asked for in an update. Each costs some 10 µs, once
/// until other walls stand there.
const ASKS: usize = 16;
/// What of its radius a body that looks where to go keeps from walls: who
/// stands at one still sees along it.
const PASSES: f32 = 0.9;

/// A stretch of a wall seen from above, in metres from the middle of the cell
/// it bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    ends: [[f32; 2]; 2],
    /// Away from the wall.
    out: [f32; 2],
    /// How far from it the body stands that the ground is made for. Nobody is
    /// kept further off, so that all its ways stay open.
    most: f32,
}

impl Face {
    /// Between two points of a wall, before a body that stands at `stand`.
    pub fn new(ends: [[f32; 2]; 2], stand: [f32; 2]) -> Self {
        let near = nearest(ends, stand).0;
        let along = [0, 1].map(|axis| ends[1][axis] - ends[0][axis]);
        let off = [0, 1].map(|axis| stand[axis] - near[axis]);
        let out = match unit(along) {
            Some(([x, z], _)) if dot([-z, x], off) < 0.0 => [z, -x],
            Some(([x, z], _)) => [-z, x],
            None => unit(off).map_or([0.0; 2], |(out, _)| out),
        };
        let most = off[0].hypot(off[1]);
        Self { ends, out, most }
    }

    /// The point nearest `at` that is `radius` from the wall, on its side.
    fn clear(&self, at: [f32; 2], radius: f32) -> [f32; 2] {
        let (near, beside) = nearest(self.ends, at);
        let off = [0, 1].map(|axis| at[axis] - near[axis]);
        let far = off[0].hypot(off[1]);
        let behind = beside && dot(off, self.out) < 0.0;
        let radius = radius.min(self.most);
        if far >= radius && !behind {
            return at;
        }
        let out = if beside || far < 1e-4 {
            self.out
        } else {
            off.map(|off| off / far)
        };
        [0, 1].map(|axis| near[axis] + out[axis] * radius)
    }
}

/// Metres between two stretches.
fn between(a: [[f32; 2]; 2], b: [[f32; 2]; 2]) -> f32 {
    let side = |[from, to]: [[f32; 2]; 2], at: [f32; 2]| {
        (to[0] - from[0]) * (at[1] - from[1]) - (to[1] - from[1]) * (at[0] - from[0])
    };
    let parts = |of: [[f32; 2]; 2], by: [[f32; 2]; 2]| side(by, of[0]) * side(by, of[1]) < 0.0;
    if parts(a, b) && parts(b, a) {
        return 0.0;
    }
    let far = |stretch, at| apart(nearest(stretch, at).0, at);
    (far(a, b[0]).min(far(a, b[1]))).min(far(b, a[0]).min(far(b, a[1])))
}

/// The point of a stretch nearest another, and whether it lies between its ends.
fn nearest([from, to]: [[f32; 2]; 2], at: [f32; 2]) -> ([f32; 2], bool) {
    let along = [to[0] - from[0], to[1] - from[1]];
    let long = dot(along, along);
    if long < 1e-8 {
        return (from, false);
    }
    let share = dot([at[0] - from[0], at[1] - from[1]], along) / long;
    let held = share.clamp(0.0, 1.0);
    let near = [0, 1].map(|axis| from[axis] + along[axis] * held);
    (near, share == held)
}

/// What is known of the walls of a ground.
#[derive(Debug, Default)]
pub(super) struct Faces {
    /// Each with which walls it was asked of.
    cells: HashMap<u32, (u32, Vec<Face>)>,
    walls: u32,
}

impl Faces {
    /// Others stand there now. Those known count until they are asked again.
    pub(super) fn renew(&mut self) {
        self.walls += 1;
    }

    /// Where a body may be in a cell that is to be at `at` from its middle.
    pub(super) fn clear(&self, cell: u32, at: [f32; 2], radius: f32) -> [f32; 2] {
        let faces = self.cells.get(&cell).map_or(&[][..], |(_, faces)| faces);
        let once = |at, face: &Face| face.clear(at, radius);
        let first = faces.iter().fold(at, once);
        if faces.len() < 2 || first == at {
            return first;
        }
        // Out of one it may have come into another.
        faces.iter().fold(first, once)
    }
}

impl Floor {
    /// The cell a straight line from a point in a cell to another ends in, if a
    /// body can go along it past the walls that are known and `may` go into
    /// each cell on it.
    pub(super) fn sees(
        &self,
        walker: &Walker,
        to: [f32; 2],
        mut may: impl FnMut(u32) -> bool,
    ) -> Option<u32> {
        let (ground, at) = (&self.ground, flat(walker.at));
        let radius = walker.radius();
        let passes = |cell: u32| {
            let Some((_, faces)) = self
                .faces
                .cells
                .get(&cell)
                .filter(|(_, all)| !all.is_empty())
            else {
                return true;
            };
            let middle = flat(ground.middle(cell));
            let line = [at, to].map(|at| [at[0] - middle[0], at[1] - middle[1]]);
            let least = |face: &Face| radius.min(face.most) * PASSES;
            (faces.iter()).all(|face| between(line, face.ends) >= least(face))
        };
        if !passes(walker.cell) {
            return None;
        }
        ground.line(walker.cell, at, to, |cell| may(cell) && passes(cell))
    }

    /// The point nearest another at which a body may stand in a cell.
    pub(super) fn within(&self, cell: u32, point: [f32; 2], radius: f32) -> [f32; 2] {
        let clear = |cell, at| self.faces.clear(cell, at, radius);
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
        let clear = |cell, at| self.faces.clear(cell, at, radius);
        self.ground.go(cell, from, to, &clear)
    }
}

impl Walker {
    /// How wide it is as it has turned.
    pub(super) fn radius(&self) -> f32 {
        self.body.radius * (1.0 - SIDEWAYS * self.slim)
    }
}

impl Crowd {
    /// Asks for the walls of cells somebody has come into.
    pub(super) fn mind_faces(&mut self, walls: &mut dyn Collision) {
        let mut asks = ASKS;
        let mut asked: Vec<(u64, u32)> = Vec::new();
        for walker in &mut self.walkers {
            let (ground, cell) = (walker.body.ground, walker.cell);
            if (ground, cell) == walker.looked || walker.body.mover != Mover::Crowd {
                continue;
            }
            let floor = self.floors.iter_mut().find(|floor| floor.id == ground);
            let Some(floor) = floor.filter(|_| cell != NONE) else {
                continue;
            };
            let known = floor.faces.cells.get(&cell);
            if known.is_none_or(|(of, _)| *of != floor.faces.walls) {
                let shut = [0, 1, 2, 3].map(|way| floor.ground.step(cell, way) == NONE);
                let mut faces = Vec::new();
                if shut != [false; 4] {
                    if asks == 0 {
                        continue;
                    }
                    asks -= 1;
                    walls.faces(
                        ground,
                        floor.ground.cells()[cell as usize],
                        shut,
                        &mut faces,
                    );
                    asked.push((ground, cell));
                }
                (floor.faces.cells).insert(cell, (floor.faces.walls, faces));
            }
            walker.looked = (ground, cell);
        }
        if asked.is_empty() {
            return;
        }
        // Who only stands there is moved by nothing else.
        for index in 0..self.walkers.len() {
            let walker = &self.walkers[index];
            let on = (walker.body.ground, walker.cell);
            if walker.body.mover != Mover::Crowd
                || walker.flies.is_some()
                || walker.afloat
                || !asked.contains(&on)
            {
                continue;
            }
            let Some(floor) = self.floor(on.0) else {
                continue;
            };
            let [x, z] = floor.within(on.1, flat(walker.at), walker.radius());
            let at = [x, floor.ground.floor(on.1, [x, z]), z];
            if flat(walker.at) != [x, z] {
                self.walkers[index].at = at;
            }
        }
    }
}
