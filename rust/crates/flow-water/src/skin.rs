//! A surface to draw over water that is only known by the node, or by the
//! particle: smoothed along the open voxels, never through a wall, with the
//! streams that fall from one body to the next.

use voxel_bodies_fixture::Grid;

use crate::{
    run::Run,
    scenes::GLASS,
    space::{VOXEL_METRES, VOXEL_VOLUME},
    GRAVITY,
};

/// A stream's flow under which none is drawn, m³/s.
const TRICKLE: f32 = 0.003;
/// The share of a voxel over a floor that shows as wet.
const FILM: f32 = 0.04;

/// A triangle mesh in metres.
#[derive(Debug, Clone, Default)]
pub struct Mesh {
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    /// The surface's triangles, then those of its steep sides.
    pub indices: Vec<u32>,
    /// How many of the indices are the surface's.
    pub surface: usize,
}

/// Where a stream strikes.
#[derive(Debug, Clone, Copy)]
pub struct Splash {
    pub at: [f32; 3],
    pub flow: f32,
    pub speed: f32,
}

/// Where a stream leaves a body of water.
struct Mouth {
    axis: usize,
    min: [f32; 3],
    max: [f32; 3],
    flow: f32,
    speed: f32,
}

impl Mouth {
    /// Whether both are openings side by side in one plane.
    fn meets(&self, other: &Self) -> bool {
        const GAP: f32 = 0.01;
        self.axis == other.axis
            && self.flow.signum() == other.flow.signum()
            && (0..3).all(|k| {
                self.min[k] <= other.max[k] + GAP
                    && other.min[k] <= self.max[k] + GAP
                    && (k != 1 || (self.min[1] - other.min[1]).abs() < GAP)
            })
    }

    fn join(&mut self, other: &Self) {
        let flow = self.flow + other.flow;
        self.speed = (self.speed * self.flow + other.speed * other.flow) / flow;
        self.flow = flow;
        for k in 0..3 {
            self.min[k] = self.min[k].min(other.min[k]);
            self.max[k] = self.max[k].max(other.max[k]);
        }
    }
}

#[derive(Debug, Clone)]
pub struct Skin {
    size: [usize; 3],
    /// 1 where a voxel is open, by layer (y), then row (z).
    open: Vec<f32>,
    glass: Vec<bool>,
    fill: Vec<f32>,
    next: Vec<f32>,
    /// The layers that hold water.
    wet: Vec<bool>,
    corners: Vec<u32>,
    pub splashes: Vec<Splash>,
}

impl Skin {
    pub fn new(grid: &Grid) -> Self {
        let size = grid.dims.map(|edge| edge as usize);
        let voxels = size.iter().product();
        let mut skin = Self {
            size,
            open: vec![0.0; voxels],
            glass: vec![false; voxels],
            fill: vec![0.0; voxels],
            next: vec![0.0; voxels],
            wet: vec![false; size[1]],
            corners: vec![u32::MAX; size.iter().map(|edge| edge + 1).product()],
            splashes: Vec::new(),
        };
        skin.read(grid);
        skin
    }

    /// Reads the solids again, after an edit.
    pub fn read(&mut self, grid: &Grid) {
        for index in 0..grid.cells.len() {
            let at = grid.cell(index).map(|at| at as usize);
            let to = self.index(at);
            self.open[to] = f32::from(u8::from(grid.cells[index] == 0));
            self.glass[to] = grid.cells[index] == GLASS;
        }
    }

    /// Whether the voxel at a point is under the surface.
    pub fn wets(&self, point: [f32; 3]) -> bool {
        let at = point.map(|at| (at / VOXEL_METRES).max(0.0) as usize);
        (0..3).all(|k| at[k] < self.size[k]) && self.fill[self.index(at)] > 0.5
    }

    fn index(&self, [x, y, z]: [usize; 3]) -> usize {
        x + self.size[0] * (z + self.size[2] * y)
    }

    fn clear(&mut self) {
        self.fill.fill(0.0);
        self.wet.fill(false);
        self.splashes.clear();
    }

    /// The water as `run` has it now.
    pub fn of_run(&mut self, run: &Run, smooth: usize) -> Mesh {
        self.clear();
        run.each_standing(|at, share| {
            let to = self.index(at);
            self.fill[to] = share.min(1.0);
            self.wet[at[1]] = true;
        });
        self.smooth(smooth);
        self.streams(run);
        self.mesh()
    }

    /// The same of particles, eight to a voxel.
    pub fn of_particles(&mut self, places: &[[f32; 3]], smooth: usize) -> Mesh {
        self.clear();
        for place in places {
            let at = place.map(|at| at as usize);
            if (0..3).all(|k| at[k] < self.size[k]) {
                let to = self.index(at);
                self.fill[to] = (self.fill[to] + 0.125).min(1.0);
                self.wet[at[1]] = true;
            }
        }
        self.smooth(smooth);
        self.mesh()
    }

    /// Levels out the steps between nodes, along open voxels of a layer.
    fn smooth(&mut self, passes: usize) {
        let [width, _, depth] = self.size;
        let layer = width * depth;
        for y in (0..self.size[1]).filter(|&y| self.wet[y]) {
            let open = &self.open[y * layer..][..layer];
            let fill = &mut self.fill[y * layer..][..layer];
            let next = &mut self.next[y * layer..][..layer];
            for _ in 0..passes {
                blend(fill, next, open, 1);
                blend(next, fill, open, width);
            }
        }
    }

    /// Water that has left one body and not yet reached the next.
    fn streams(&mut self, run: &Run) {
        let still = self.fill.clone();
        let water = &run.water;
        let mut mouths: Vec<Mouth> = Vec::new();
        for (id, link) in run.space.links().iter().enumerate() {
            let Some(link) = link else { continue };
            let (speed, flow) = water.flow(id as u32);
            if flow.abs() < TRICKLE {
                continue;
            }
            let from = link.nodes[usize::from(flow < 0.0)];
            let to = link.nodes[usize::from(flow > 0.0)];
            let stands = water.level(from) - run.space.node(from).floor.max(link.sill);
            let below = water.level(to).max(run.space.node(to).floor);
            let falls = link.axis == 1 && flow < 0.0;
            // Out of a body of water and into the air.
            if stands < 0.25 * VOXEL_METRES || below > link.sill - 0.5 * VOXEL_METRES {
                continue;
            }
            if link.axis == 1 && !falls {
                continue;
            }
            let mut mouth = Mouth {
                axis: link.axis as usize,
                min: link.min,
                max: link.max,
                flow,
                speed: speed.abs().max(0.3),
            };
            // One hole over several cells pours as one.
            while let Some(other) = mouths.iter().position(|other| other.meets(&mouth)) {
                mouth.join(&mouths.swap_remove(other));
            }
            mouths.push(mouth);
        }
        for mouth in mouths {
            let Mouth { axis, min, max, .. } = mouth;
            let (speed, flow) = (mouth.speed, mouth.flow);
            let falls = axis == 1;
            let mut at: [f32; 3] = std::array::from_fn(|k| (min[k] + max[k]) * 0.5);
            let area = flow.abs() / speed;
            let mut way = [0.0; 3];
            way[axis] = speed.copysign(flow);
            let half = |k: usize| (max[k] - min[k]) * 0.5;
            let mut reach = [0.0; 3];
            if falls {
                let share = (area / (4.0 * half(0) * half(2))).min(1.0).sqrt();
                reach = [half(0) * share, 0.0, half(2) * share];
            } else {
                let across = 2 - axis;
                reach[across] = half(across);
                let thick = (area / (2.0 * half(across))).min(2.0 * half(1)) * 0.5;
                reach[1] = thick;
                reach[axis] = thick;
                at[1] = min[1] + thick;
            }
            self.stream(&still, at, way, reach, flow.abs());
        }
    }

    fn stream(
        &mut self,
        still: &[f32],
        mut at: [f32; 3],
        mut way: [f32; 3],
        reach: [f32; 3],
        flow: f32,
    ) {
        let speed = |way: [f32; 3]| way.iter().map(|v| v * v).sum::<f32>().sqrt();
        let first = speed(way);
        for step in 0..400 {
            let now = speed(way);
            // It thins as it falls, but not to nothing.
            let thin = (first / now).sqrt();
            let half = reach.map(|half| (half * thin / VOXEL_METRES).max(0.8));
            let voxel = at.map(|at| at / VOXEL_METRES);
            let here = voxel.map(|at| at.max(0.0) as usize);
            let inside = (0..3).all(|k| voxel[k] >= 0.0 && here[k] < self.size[k]);
            let index = if inside { self.index(here) } else { 0 };
            if !inside || (step > 3 && (self.open[index] == 0.0 || still[index] >= 0.5)) {
                if inside {
                    self.splashes.push(Splash {
                        at,
                        flow,
                        speed: now,
                    });
                }
                return;
            }
            let low = |k: usize| (voxel[k] - half[k] - 1.0).max(0.0) as usize;
            let high =
                |k: usize| ((voxel[k] + half[k] + 1.0).max(0.0) as usize).min(self.size[k] - 1);
            for y in low(1)..=high(1) {
                for z in low(2)..=high(2) {
                    for x in low(0)..=high(0) {
                        let to = self.index([x, y, z]);
                        if self.open[to] == 0.0 {
                            continue;
                        }
                        let off = [x, y, z];
                        let out: [f32; 3] = std::array::from_fn(|k| {
                            ((off[k] as f32 + 0.5 - voxel[k]).abs() - half[k] + 0.7).max(0.0)
                        });
                        let far = out.iter().map(|v| v * v).sum::<f32>().sqrt();
                        let share = (1.2 - far).clamp(0.0, 1.0);
                        self.fill[to] = self.fill[to].max(share);
                        self.wet[y] = true;
                    }
                }
            }
            let time = 0.6 * VOXEL_METRES / now;
            for k in 0..3 {
                at[k] += way[k] * time;
            }
            way[1] -= GRAVITY * time;
        }
    }

    /// The surface where a voxel is half full, by surface nets: one corner
    /// for each eight voxels that it passes between.
    fn mesh(&mut self) -> Mesh {
        let [width, height, depth] = self.size;
        let mut mesh = Mesh::default();
        let mut used = Vec::new();
        let steps = [1, width * depth, width];
        for y in 0..height {
            // Its own water, or some of the layer below to close over.
            if !self.wet[y] && !(y > 0 && self.wet[y - 1]) {
                continue;
            }
            for z in 0..depth {
                for x in 0..width {
                    let at = [x, y, z];
                    let index = self.index(at);
                    for axis in 0..3 {
                        if at[axis] == 0 {
                            continue;
                        }
                        let before = index - steps[axis];
                        let Some(rises) = self.crosses(before, index, axis) else {
                            continue;
                        };
                        // The four corners about the edge between the two.
                        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                        let quad = [[0, 0], [1, 0], [1, 1], [0, 1]].map(|[du, dv]| {
                            let mut cell = at;
                            cell[u] += du;
                            cell[v] += dv;
                            self.corner(cell, &mut mesh, &mut used)
                        });
                        let [a, b, c, d] = quad;
                        // Out of the water: towards `index` where it falls.
                        if rises {
                            mesh.indices.extend([a, c, b, a, d, c]);
                        } else {
                            mesh.indices.extend([a, b, c, a, c, d]);
                        }
                    }
                }
            }
        }
        for at in used {
            self.corners[at] = u32::MAX;
        }
        normals(&mut mesh);
        by_steepness(&mut mesh);
        mesh
    }

    /// Whether the surface passes between two voxels along `axis`, and
    /// whether the water is in the second.
    fn crosses(&self, a: usize, b: usize, axis: usize) -> Option<bool> {
        let dry = |i: usize| self.open[i] == 0.0 && !self.glass[i];
        let (before, after) = (self.fill[a], self.fill[b]);
        if dry(b) {
            return None;
        }
        if dry(a) {
            // A film on a floor.
            return (axis == 1 && after > FILM && after <= 0.5).then_some(false);
        }
        ((before > 0.5) != (after > 0.5)).then_some(after > 0.5)
    }

    /// How far from the first voxel's middle to the second's it passes.
    fn share(&self, a: usize, b: usize) -> f32 {
        let solid = self.open[a] == 0.0 && !self.glass[a];
        let (before, after) = (if solid { 1.0 } else { self.fill[a] }, self.fill[b]);
        ((0.5 - before) / (after - before)).clamp(0.0, 1.0)
    }

    /// The corner between the voxels at `cell` and one less on every axis.
    fn corner(&mut self, cell: [usize; 3], mesh: &mut Mesh, used: &mut Vec<usize>) -> u32 {
        let [width, height, _] = self.size;
        let slot = cell[0] + (width + 1) * (cell[1] + (height + 1) * cell[2]);
        if self.corners[slot] != u32::MAX {
            return self.corners[slot];
        }
        let voxel = |off: [usize; 3]| {
            let at: [usize; 3] = std::array::from_fn(|k| (cell[k] + off[k]).wrapping_sub(1));
            (0..3).all(|k| at[k] < self.size[k]).then(|| self.index(at))
        };
        let (mut sum, mut count) = ([0.0; 3], 0.0);
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            // Of the four edges along an axis, those in a solid follow the
            // rest, so the water meets its walls.
            let (mut shares, mut met) = (0.0, 0.0);
            let mut edges = [[0.0; 3]; 4];
            let mut kept = 0;
            for (du, dv) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let mut off = [0; 3];
                off[u] = du;
                off[v] = dv;
                let a = voxel(off);
                off[axis] = 1;
                let b = voxel(off);
                let mut place = [0.0; 3];
                place[u] = du as f32 - 0.5;
                place[v] = dv as f32 - 0.5;
                let solid =
                    |i: Option<usize>| i.is_none_or(|i| self.open[i] == 0.0 && !self.glass[i]);
                let crossed = match (a, b) {
                    (Some(a), Some(b)) => self.crosses(a, b, axis).map(|_| self.share(a, b)),
                    _ => None,
                };
                if let Some(share) = crossed {
                    shares += share;
                    met += 1.0;
                    sum[axis] += share - 0.5;
                    sum[u] += place[u];
                    sum[v] += place[v];
                    count += 1.0;
                } else if solid(a) || solid(b) {
                    edges[kept] = place;
                    kept += 1;
                }
            }
            if met > 0.0 {
                for place in &edges[..kept] {
                    sum[axis] += shares / met - 0.5;
                    sum[u] += place[u];
                    sum[v] += place[v];
                    count += 1.0;
                }
            }
        }
        let id = (mesh.positions.len() / 3) as u32;
        for k in 0..3 {
            let off = if count > 0.0 { sum[k] / count } else { 0.0 };
            mesh.positions.push((cell[k] as f32 + off) * VOXEL_METRES);
        }
        self.corners[slot] = id;
        used.push(slot);
        id
    }

    /// The water that the skin holds, m³: what it adds or hides of the
    /// nodes'.
    pub fn volume(&self) -> f64 {
        self.fill.iter().map(|&share| f64::from(share)).sum::<f64>() * f64::from(VOXEL_VOLUME)
    }
}

/// One pass of a blur along rows `step` apart. A solid neighbour counts as
/// the voxel itself, so nothing seeps through.
fn blend(from: &[f32], to: &mut [f32], open: &[f32], step: usize) {
    let count = from.len();
    // The first and last rows are the scene's rim.
    to[..step].copy_from_slice(&from[..step]);
    to[count - step..].copy_from_slice(&from[count - step..]);
    let inner = count - 2 * step;
    let (low, here, high) = (&from[..inner], &from[step..][..inner], &from[2 * step..]);
    let (low_open, open, high_open) = (&open[..inner], &open[step..][..inner], &open[2 * step..]);
    let to = &mut to[step..][..inner];
    for i in 0..inner {
        let fill = here[i];
        let more = low_open[i] * (low[i] - fill) + high_open[i] * (high[i] - fill);
        to[i] = open[i] * (fill + 0.25 * more);
    }
}

/// Sorts the level triangles before the steep.
fn by_steepness(mesh: &mut Mesh) {
    let (mut level, mut steep) = (Vec::with_capacity(mesh.indices.len()), Vec::new());
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c]: [[f32; 3]; 3] =
            triangle.map(|i| std::array::from_fn(|k| mesh.positions[i as usize * 3 + k]));
        let (u, v): ([f32; 3], [f32; 3]) = (
            std::array::from_fn(|k| b[k] - a[k]),
            std::array::from_fn(|k| c[k] - a[k]),
        );
        let up = u[2] * v[0] - u[0] * v[2];
        let across = (u[1] * v[2] - u[2] * v[1]).hypot(u[0] * v[1] - u[1] * v[0]);
        if up > across {
            level.extend(triangle);
        } else {
            steep.extend(triangle);
        }
    }
    mesh.surface = level.len();
    level.append(&mut steep);
    mesh.indices = level;
}

fn normals(mesh: &mut Mesh) {
    mesh.normals = vec![0.0; mesh.positions.len()];
    let point = |positions: &[f32], i: u32| -> [f32; 3] {
        std::array::from_fn(|k| positions[i as usize * 3 + k])
    };
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|i| point(&mesh.positions, i));
        let (u, v): ([f32; 3], [f32; 3]) = (
            std::array::from_fn(|k| b[k] - a[k]),
            std::array::from_fn(|k| c[k] - a[k]),
        );
        let normal = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        for &i in triangle {
            for k in 0..3 {
                mesh.normals[i as usize * 3 + k] += normal[k];
            }
        }
    }
    for normal in mesh.normals.as_chunks_mut::<3>().0 {
        let length = normal.iter().map(|v| v * v).sum::<f32>().sqrt();
        *normal = if length > 0.0 {
            normal.map(|v| v / length)
        } else {
            [0.0, 1.0, 0.0]
        };
    }
}
