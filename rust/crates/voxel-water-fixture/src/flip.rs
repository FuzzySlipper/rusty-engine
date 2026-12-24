//! A finer simulation to judge the others by: incompressible water carried by
//! particles over a grid of one cell a voxel (FLIP; Zhu and Bridson 2005),
//! eight particles to a full voxel. It shares no flow rule with
//! [`flow_water::Water`], only the voxels.

use voxel_bodies_fixture::Grid;

use crate::{
    scenes::{Act, Scene},
    VOXEL as VOXEL_METRES,
};

const PER_VOXEL: f64 = 8.0;
const GRAVITY: f32 = 9.81;
/// How much of the particles' own motion a step keeps.
const KEEP: f32 = 0.97;
/// How much of a crowded cell's excess a step spreads out.
const SPREAD: f32 = 0.08;
const EDGE: f32 = 1.0e-3;
/// The most particles a voxel keeps. A layer one voxel thick has no pressure
/// to spread with, so without this a stream packs all its water in there.
const PACKED: f32 = 12.0;

pub struct Flip {
    dims: [usize; 3],
    stride: [usize; 3],
    solid: Vec<bool>,
    /// In voxels, and m/s.
    places: Vec<[f32; 3]>,
    speeds: Vec<[f32; 3]>,
    /// Speeds through the low face of each cell on each axis.
    faces: [Vec<f32>; 3],
    before: [Vec<f32>; 3],
    weights: [Vec<f32>; 3],
    /// Particles in each cell.
    count: Vec<f32>,
    fluid: Vec<bool>,
    pressure: Vec<f32>,
    /// Particles gone over the high x edge.
    pub left: usize,
    pub time: f64,
}

impl Flip {
    pub fn new(grid: &Grid, scene: &Scene) -> Self {
        let dims = grid.dims.map(|edge| edge as usize);
        // One more cell each way holds the high faces.
        let stride = [1, dims[0] + 1, (dims[0] + 1) * (dims[1] + 1)];
        let cells = stride[2] * (dims[2] + 1);
        let mut flip = Self {
            dims,
            stride,
            solid: vec![true; cells],
            places: Vec::new(),
            speeds: Vec::new(),
            faces: [(); 3].map(|()| vec![0.0; cells]),
            before: [(); 3].map(|()| vec![0.0; cells]),
            weights: [(); 3].map(|()| vec![0.0; cells]),
            count: vec![0.0; cells],
            fluid: vec![false; cells],
            pressure: vec![0.0; cells],
            left: 0,
            time: 0.0,
        };
        flip.read(grid);
        let mut seed = 1_u32;
        let mut jitter = || {
            seed = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
            (seed >> 16) as f32 / 65_536.0 * 0.4 - 0.2
        };
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let at = [x, y, z];
                    let wet = scene.water.iter().any(|w| w.contains(at.map(|k| k as u32)));
                    if !wet || flip.solid[flip.index(at)] {
                        continue;
                    }
                    for part in 0..8 {
                        flip.places.push(std::array::from_fn(|k| {
                            at[k] as f32 + 0.25 + 0.5 * (part >> k & 1) as f32 + jitter()
                        }));
                        flip.speeds.push([0.0; 3]);
                    }
                }
            }
        }
        flip
    }

    fn index(&self, [x, y, z]: [usize; 3]) -> usize {
        x + y * self.stride[1] + z * self.stride[2]
    }

    fn cell(&self, place: [f32; 3]) -> usize {
        self.index(place.map(|at| at as usize))
    }

    /// Takes the voxels as they are, and moves what a new one closed on to
    /// the nearest open voxel, upwards if it can.
    pub fn read(&mut self, grid: &Grid) {
        for z in 0..self.dims[2] {
            for y in 0..self.dims[1] {
                for x in 0..self.dims[0] {
                    let at = self.index([x, y, z]);
                    self.solid[at] = grid.get([x as u32, y as u32, z as u32]) != 0;
                }
            }
        }
        for at in 0..self.places.len() {
            let place = self.places[at];
            if !self.solid[self.cell(place)] {
                continue;
            }
            'search: for reach in 1..12_i32 {
                for (axis, way) in [(1, 1), (0, 1), (0, -1), (2, 1), (2, -1), (1, -1)] {
                    let mut to = place;
                    to[axis] += (reach * way) as f32;
                    let inside = (0..3).all(|k| to[k] >= 0.0 && to[k] < self.dims[k] as f32);
                    if inside && !self.solid[self.cell(to)] {
                        self.places[at] = to;
                        break 'search;
                    }
                }
            }
        }
    }

    /// Water in the space, m³, by a test of the voxel it is in.
    pub fn volume(&self, inside: impl Fn([u32; 3]) -> bool) -> f64 {
        let within = |place: &&[f32; 3]| inside(place.map(|at| at as u32));
        let held = self.places.iter().filter(within).count();
        held as f64 / PER_VOXEL * f64::from(VOXEL_METRES.powi(3))
    }

    pub fn left_volume(&self) -> f64 {
        self.left as f64 / PER_VOXEL * f64::from(VOXEL_METRES.powi(3))
    }

    pub fn places(&self) -> &[[f32; 3]] {
        &self.places
    }

    /// The longest step that moves nothing by more than most of a voxel.
    pub fn stable_step(&self) -> f32 {
        let fastest =
            (self.speeds.iter().flatten()).fold(1.0_f32, |max, speed| max.max(speed.abs()));
        (0.7 * VOXEL_METRES / fastest).min(1.0 / 90.0)
    }

    pub fn step(&mut self, dt: f32) {
        self.carry(dt);
        self.unpack();
        self.gather();
        for axis in 0..3 {
            let (from, to) = (&self.faces[axis], &mut self.before[axis]);
            to.copy_from_slice(from);
        }
        self.press();
        self.scatter();
        self.time += f64::from(dt);
    }

    fn carry(&mut self, dt: f32) {
        let mut at = 0;
        while at < self.places.len() {
            let (mut place, mut speed) = (self.places[at], self.speeds[at]);
            speed[1] -= GRAVITY * dt;
            let mut gone = false;
            for axis in 0..3 {
                let was = place[axis];
                let moved = (speed[axis] * dt / VOXEL_METRES).clamp(-0.95, 0.95);
                place[axis] = was + moved;
                if axis == 0 && place[0] >= self.dims[0] as f32 {
                    gone = true;
                    break;
                }
                let outside = place[axis] < 0.0 || place[axis] >= self.dims[axis] as f32;
                if outside || self.solid[self.cell(place)] {
                    place[axis] = if moved > 0.0 {
                        was.floor() + 1.0 - EDGE
                    } else {
                        was.floor() + EDGE
                    };
                    speed[axis] = 0.0;
                }
            }
            if gone {
                self.left += 1;
                self.places.swap_remove(at);
                self.speeds.swap_remove(at);
                continue;
            }
            self.places[at] = place;
            self.speeds[at] = speed;
            at += 1;
        }
    }

    /// Moves what a voxel has no room for to the nearest that has.
    fn unpack(&mut self) {
        self.count.fill(0.0);
        for at in 0..self.places.len() {
            let cell = self.cell(self.places[at]);
            self.count[cell] += 1.0;
        }
        let mut seen = std::collections::HashMap::new();
        for at in 0..self.places.len() {
            let place = self.places[at];
            let cell = self.cell(place);
            if self.count[cell] <= PACKED {
                continue;
            }
            let (kept, last) = seen.entry(cell).or_insert((0.0, cell));
            *kept += 1.0;
            if *kept <= PACKED {
                continue;
            }
            let room = |cell: usize| self.count[cell] < PER_VOXEL as f32;
            if !room(*last) {
                let Some(found) = self.nearest(cell, room) else {
                    continue;
                };
                *last = found;
            }
            let to = *last;
            self.count[to] += 1.0;
            let z = to / self.stride[2];
            let y = to % self.stride[2] / self.stride[1];
            let x = to % self.stride[1];
            self.places[at] = std::array::from_fn(|k| [x, y, z][k] as f32 + place[k].fract());
        }
    }

    /// The first open voxel, by the steps to it, that `is` holds for.
    fn nearest(&self, from: usize, is: impl Fn(usize) -> bool) -> Option<usize> {
        const FAR: usize = 4_000;
        let mut queue = vec![from];
        let mut met = std::collections::HashSet::from([from]);
        let mut next = 0;
        while next < queue.len() && next < FAR {
            let cell = queue[next];
            next += 1;
            if is(cell) {
                return Some(cell);
            }
            let x = cell % self.stride[1];
            for (stride, inside) in [
                (self.stride[0] as isize, x + 1 < self.dims[0]),
                (-(self.stride[0] as isize), x > 0),
                (self.stride[2] as isize, true),
                (-(self.stride[2] as isize), true),
                (self.stride[1] as isize, true),
                (-(self.stride[1] as isize), true),
            ] {
                let to = cell.wrapping_add_signed(stride);
                if inside && to < self.solid.len() && !self.solid[to] && met.insert(to) {
                    queue.push(to);
                }
            }
        }
        None
    }

    /// The eight samples about a place for values that stand half a voxel in
    /// on every axis but `axis`.
    fn around(&self, place: [f32; 3], axis: usize) -> [(usize, f32); 8] {
        let mut base = [0; 3];
        let mut share = [0.0; 3];
        for k in 0..3 {
            let at = if k == axis { place[k] } else { place[k] - 0.5 };
            let at = at.clamp(0.0, self.dims[k] as f32 - EDGE);
            base[k] = at as usize;
            share[k] = at - base[k] as f32;
        }
        let first = self.index(base);
        std::array::from_fn(|corner| {
            let mut index = first;
            let mut weight = 1.0;
            for k in 0..3 {
                if corner >> k & 1 == 1 {
                    index += self.stride[k];
                    weight *= share[k];
                } else {
                    weight *= 1.0 - share[k];
                }
            }
            (index, weight)
        })
    }

    fn gather(&mut self) {
        for axis in 0..3 {
            let mut faces = std::mem::take(&mut self.faces[axis]);
            let mut weights = std::mem::take(&mut self.weights[axis]);
            faces.fill(0.0);
            weights.fill(0.0);
            for (place, speed) in self.places.iter().zip(&self.speeds) {
                for (index, weight) in self.around(*place, axis) {
                    faces[index] += weight * speed[axis];
                    weights[index] += weight;
                }
            }
            for (index, face) in faces.iter_mut().enumerate() {
                let low = index.checked_sub(self.stride[axis]);
                let closed = self.solid[index] || low.is_none_or(|low| self.solid[low]);
                let edge = axis == 0 && index % self.stride[1] == self.dims[0];
                *face = if weights[index] > 0.0 && (!closed || edge) {
                    *face / weights[index]
                } else {
                    0.0
                };
            }
            self.faces[axis] = faces;
            self.weights[axis] = weights;
        }
        self.count.fill(0.0);
        self.fluid.fill(false);
        for at in 0..self.places.len() {
            let place = self.places[at];
            let cell = self.cell(place);
            self.fluid[cell] = true;
            self.count[cell] += 1.0;
        }
    }

    /// Makes the water neither spread nor crowd: a conjugate gradient solve
    /// for the pressure, over the wet cells.
    fn press(&mut self) {
        let cells: Vec<usize> = (0..self.fluid.len()).filter(|&at| self.fluid[at]).collect();
        let mut slot = vec![u32::MAX; self.fluid.len()];
        for (at, &cell) in cells.iter().enumerate() {
            slot[cell] = at as u32;
        }
        let mut near = vec![[u32::MAX; 6]; cells.len()];
        let mut open = vec![0.0_f32; cells.len()];
        let mut need = vec![0.0_f32; cells.len()];
        let mut push: Vec<f32> = cells.iter().map(|&cell| self.pressure[cell]).collect();
        for (at, &cell) in cells.iter().enumerate() {
            let mut spreads = 0.0;
            for axis in 0..3 {
                let stride = self.stride[axis];
                let (low, high) = (cell.wrapping_sub(stride), cell + stride);
                spreads += self.faces[axis][high] - self.faces[axis][cell];
                let inside = axis != 0 || high % self.stride[1] != self.dims[0];
                if low < self.solid.len() && !self.solid[low] {
                    open[at] += 1.0;
                    near[at][axis * 2] = slot[low];
                }
                if !inside || !self.solid[high] {
                    open[at] += 1.0;
                    near[at][axis * 2 + 1] = slot[high];
                }
            }
            // Inside, what is sparse closes up again; at a surface it is air.
            let inside = (0..6).all(|way| near[at][way] != u32::MAX);
            let crowd = self.count[cell] / PER_VOXEL as f32 - 1.0;
            let crowd = crowd.clamp(if inside { -0.5 } else { 0.0 }, 1.0);
            need[at] = -spreads + SPREAD * crowd * VOXEL_METRES * 90.0;
        }
        let apply = |x: &[f32], out: &mut [f32]| {
            for (at, out) in out.iter_mut().enumerate() {
                let mut sum = open[at] * x[at];
                for &other in &near[at] {
                    if other != u32::MAX {
                        sum -= x[other as usize];
                    }
                }
                *out = sum;
            }
        };
        let dot =
            |a: &[f32], b: &[f32]| -> f64 { a.iter().zip(b).map(|(a, b)| f64::from(a * b)).sum() };
        let mut work = vec![0.0; cells.len()];
        apply(&push, &mut work);
        let mut rest: Vec<f32> = need.iter().zip(&work).map(|(b, a)| b - a).collect();
        let scale = |rest: &[f32]| -> Vec<f32> {
            rest.iter()
                .zip(&open)
                .map(|(r, d)| r / d.max(1.0))
                .collect()
        };
        let mut scaled = scale(&rest);
        let mut way = scaled.clone();
        let mut size = dot(&rest, &scaled);
        let goal = dot(&need, &need) * 1.0e-6 + 1.0e-9;
        for _ in 0..300 {
            if dot(&rest, &rest) <= goal || size == 0.0 {
                break;
            }
            apply(&way, &mut work);
            let along = dot(&way, &work);
            if along <= 0.0 {
                break;
            }
            let step = (size / along) as f32;
            for at in 0..cells.len() {
                push[at] += step * way[at];
                rest[at] -= step * work[at];
            }
            scaled = scale(&rest);
            let next = dot(&rest, &scaled);
            let keep = (next / size) as f32;
            size = next;
            for at in 0..cells.len() {
                way[at] = scaled[at] + keep * way[at];
            }
        }
        self.pressure.fill(0.0);
        for (at, &cell) in cells.iter().enumerate() {
            self.pressure[cell] = push[at];
        }
        for axis in 0..3 {
            let stride = self.stride[axis];
            for &cell in &cells {
                if cell >= stride && !self.solid[cell - stride] {
                    let other = self.pressure[cell - stride];
                    self.faces[axis][cell] -= self.pressure[cell] - other;
                }
                let high = cell + stride;
                let edge = axis == 0 && high % self.stride[1] == self.dims[0];
                if edge || !self.solid[high] && !self.fluid[high] {
                    self.faces[axis][high] += self.pressure[cell];
                }
            }
        }
    }

    fn scatter(&mut self) {
        for at in 0..self.places.len() {
            let place = self.places[at];
            for axis in 0..3 {
                let (mut sum, mut gained, mut weights) = (0.0, 0.0, 0.0);
                for (index, weight) in self.around(place, axis) {
                    let low = index.wrapping_sub(self.stride[axis]);
                    let wet = self.fluid[index] || low < self.fluid.len() && self.fluid[low];
                    if wet {
                        sum += weight * self.faces[axis][index];
                        gained += weight * (self.faces[axis][index] - self.before[axis][index]);
                        weights += weight;
                    }
                }
                if weights > 0.0 {
                    let speed = &mut self.speeds[at][axis];
                    *speed = (1.0 - KEEP) * sum / weights + KEEP * (*speed + gained / weights);
                }
            }
        }
    }
}

/// Plays a scene on particles and calls `each` every `every` seconds.
pub fn play(scene: &Scene, every: f64, mut each: impl FnMut(&Flip, &Grid)) {
    let mut grid = scene.grid.clone();
    let mut flip = Flip::new(&grid, scene);
    let mut acts = scene.acts.iter().peekable();
    let mut next = 0.0;
    while flip.time < scene.seconds {
        if flip.time >= next {
            each(&flip, &grid);
            next += every;
        }
        let mut changed = false;
        while let Some((_, act)) = acts.next_if(|(at, _)| *at <= flip.time) {
            let _: &Act = act;
            Scene::perform(&mut grid, act);
            changed = true;
        }
        if changed {
            flip.read(&grid);
        }
        let dt = flip.stable_step();
        flip.step(dt);
    }
    each(&flip, &grid);
}
