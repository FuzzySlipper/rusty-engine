//! A surface to draw over water, made from what the water knows: how high
//! each node stands and what pours through its openings.
//!
//! A node's surface is one smooth patch. Its corners stand at the mean of the
//! nodes that meet there and lean the way those do, so patches side by side
//! join without a crease. What pours is a sheet or a rope swept along the arc
//! it falls in, and where water stands behind glass its side is shown.
//! Nothing here goes voxel by voxel through the water, so the cost follows the
//! nodes that have a surface.

use voxel_bodies_fixture::Grid;

use crate::{
    scenes::GLASS,
    skin::{Mesh, Splash},
    space::{Link, NodeId, Space, CELL_METRES, CELL_VOXELS, VOXEL_METRES},
    Water, GRAVITY,
};

const N: usize = CELL_VOXELS;
/// Water shallower than this is not drawn, m.
const FILM: f32 = 0.004;
/// A stream's flow under which none is drawn, m³/s.
const TRICKLE: f32 = 0.003;
/// What is left of the depth over a sill where the water goes over it.
const BRINK: f32 = 0.7;
/// Corners that lie this close to a plane are drawn as one, m.
const FLAT: f32 = 0.002;
/// Quads along an open patch that is not flat.
const FINE: usize = 4;
/// Points round a stream, and seconds between two rings of them.
const ROUND: usize = 10;
const RING_SECONDS: f32 = 0.045;
const MOST_RINGS: usize = 60;

/// Sides of a cell: low x, high x, low z, high z.
const SIDES: usize = 4;

#[derive(Debug, Clone, Copy)]
struct Side {
    height: f32,
    node: NodeId,
}

#[derive(Debug, Clone, Copy, Default)]
struct Patch {
    /// By corner, `x + 2 * z`: the height, and how it leans along x and z
    /// over a cell's width.
    height: [f32; 4],
    lean: [[f32; 2]; 4],
}

impl Patch {
    /// The height and its slope at a place in the cell, 0 to 1.
    fn at(&self, x: f32, z: f32) -> (f32, [f32; 2]) {
        let ([x0, x1, x2, x3], [dx0, dx1, dx2, dx3]) = hermite(x);
        let ([z0, z1, z2, z3], [dz0, dz1, dz2, dz3]) = hermite(z);
        let (mut height, mut slope) = (0.0, [0.0; 2]);
        let along = [(x0, x1, dx0, dx1), (x2, x3, dx2, dx3)];
        let across = [(z0, z1, dz0, dz1), (z2, z3, dz2, dz3)];
        for corner in 0..4 {
            let (fx, gx, dfx, dgx) = along[corner % 2];
            let (fz, gz, dfz, dgz) = across[corner / 2];
            let (h, [lx, lz]) = (self.height[corner], self.lean[corner]);
            height += h * fx * fz + lx * gx * fz + lz * fx * gz;
            slope[0] += h * dfx * fz + lx * dgx * fz + lz * dfx * gz;
            slope[1] += h * fx * dfz + lx * gx * dfz + lz * fx * dgz;
        }
        (height, slope.map(|slope| slope / CELL_METRES))
    }

    fn flat(&self) -> bool {
        let first = self.height[0];
        self.height.iter().all(|h| (h - first).abs() < FLAT)
            && self
                .lean
                .iter()
                .flatten()
                .all(|lean| lean.abs() < 2.0 * FLAT)
    }
}

/// The weights of a height and a lean at 0, then at 1, and their slopes.
fn hermite(t: f32) -> ([f32; 4], [f32; 4]) {
    let (s, tt) = (1.0 - t, t * t);
    (
        [
            (1.0 + 2.0 * t) * s * s,
            t * s * s,
            tt * (3.0 - 2.0 * t),
            tt * (t - 1.0),
        ],
        [
            6.0 * tt - 6.0 * t,
            1.0 - 4.0 * t + 3.0 * tt,
            6.0 * t - 6.0 * tt,
            3.0 * tt - 2.0 * t,
        ],
    )
}

/// A run of voxel faces that water shows its side through.
#[derive(Debug, Clone, Copy)]
struct Pane {
    node: NodeId,
    /// 0 or 2, and whether the glass is on the high side.
    axis: u8,
    high: bool,
    /// The voxel of the cell at its foot, and how many it is high.
    voxel: [u8; 3],
    tall: u8,
}

#[derive(Debug, Clone, Default)]
pub struct Sheet {
    /// By node: how high the water stands over or in it, NaN for none.
    stands: Vec<f32>,
    sides: Vec<[Option<Side>; SIDES]>,
    patches: Vec<Patch>,
    panes: Vec<Pane>,
    pub splashes: Vec<Splash>,
}

impl Sheet {
    pub fn new(space: &Space, grid: &Grid) -> Self {
        let mut sheet = Self::default();
        sheet.read(space, grid);
        sheet
    }

    /// Finds the glass again, after an edit.
    pub fn read(&mut self, space: &Space, grid: &Grid) {
        self.panes.clear();
        let dims = grid.dims.map(|edge| edge as usize);
        for (id, node) in space.nodes().iter().enumerate() {
            let Some(node) = node else { continue };
            let corner = space.cell_place(node.cell as usize).map(|at| at * N);
            let holds = |[x, y, z]: [usize; 3]| node.voxels[y] >> (x + N * z) & 1 == 1;
            for axis in [0, 2] {
                for high in [false, true] {
                    let glass = |at: [usize; 3]| {
                        let mut to: [usize; 3] = std::array::from_fn(|k| corner[k] + at[k]);
                        if high {
                            to[axis] += 1;
                        } else {
                            to[axis] = to[axis].wrapping_sub(1);
                        }
                        to[axis] < dims[axis] && grid.get(to.map(|at| at as u32)) == GLASS
                    };
                    for column in 0..N * N {
                        let (x, z) = (column % N, column / N);
                        let mut y = 0;
                        while y < N {
                            let from = y;
                            while y < N && holds([x, y, z]) && glass([x, y, z]) {
                                y += 1;
                            }
                            if y > from {
                                self.panes.push(Pane {
                                    node: id as u32,
                                    axis: axis as u8,
                                    high,
                                    voxel: [x as u8, from as u8, z as u8],
                                    tall: (y - from) as u8,
                                });
                            }
                            y += 1;
                        }
                    }
                }
            }
        }
    }

    /// The height of the drawn surface over a point in a node, where it has
    /// water.
    pub fn height(&self, space: &Space, point: [f32; 3]) -> Option<f32> {
        let node = space.node_at(space.voxel_at(point)?)? as usize;
        let [x, z] = [point[0], point[2]].map(|at| (at / CELL_METRES).fract());
        (!self.stands.get(node)?.is_nan()).then(|| self.patches[node].at(x, z).0)
    }

    /// Whether a point is under the drawn surface.
    pub fn wets(&self, space: &Space, point: [f32; 3]) -> bool {
        self.height(space, point)
            .is_some_and(|height| point[1] < height)
    }

    /// The water as it is now.
    pub fn of(&mut self, space: &Space, water: &Water) -> Mesh {
        self.stand(space, water);
        self.meet(space, water);
        self.bend();
        let mut mesh = Mesh::default();
        self.surfaces(space, water, &mut mesh);
        mesh.surface = mesh.indices.len();
        self.behind_glass(space, &mut mesh);
        self.streams(space, water, &mut mesh);
        mesh
    }

    /// How high the water stands over each node: in a full one as high as in
    /// what is above it, and in the air over a full one as high as below.
    fn stand(&mut self, space: &Space, water: &Water) {
        let nodes = space.nodes();
        self.stands.clear();
        self.stands
            .extend(nodes.iter().enumerate().map(|(id, node)| {
                let Some(node) = node else { return f32::NAN };
                let level = water.level(id as u32);
                if water.falling(id as u32) > 0.5 || level - node.floor < FILM {
                    return f32::NAN;
                }
                level
            }));
        // Cells are in order of their height within a column, so one sweep up
        // and one down carry a surface through a stack of full nodes.
        let own = self.stands.clone();
        let mut order: Vec<NodeId> = (0..nodes.len() as u32)
            .filter(|&id| nodes[id as usize].is_some())
            .collect();
        order.sort_unstable_by_key(|&id| space.cell_place(space.node(id).cell as usize)[1]);
        let up = |stands: &mut [f32], id: NodeId| {
            let (node, id) = (space.node(id), id as usize);
            if own[id].is_nan() || own[id] < node.top - FILM {
                return;
            }
            for &link in water.links_of(id as u32) {
                let link = space.link(link);
                if link.axis == 1 && link.nodes[0] as usize == id {
                    let above = stands[link.nodes[1] as usize];
                    if above > stands[id] {
                        stands[id] = above;
                    }
                }
            }
        };
        for &id in order.iter().rev() {
            up(&mut self.stands, id);
        }
        for &id in &order {
            let node = space.node(id);
            if !self.stands[id as usize].is_nan() || water.falling(id) > 0.5 {
                continue;
            }
            for &link in water.links_of(id) {
                let link = space.link(link);
                if link.axis == 1 && link.nodes[1] == id {
                    let below = self.stands[link.nodes[0] as usize];
                    if below > node.floor - 0.25 * CELL_METRES {
                        self.stands[id as usize] = below;
                    }
                }
            }
        }
    }

    /// What each node's water meets beside it.
    fn meet(&mut self, space: &Space, water: &Water) {
        self.sides.clear();
        self.sides.resize(space.nodes().len(), [None; SIDES]);
        for id in 0..self.stands.len() {
            let here = self.stands[id];
            if here.is_nan() {
                continue;
            }
            let mut sums = [(0.0, 0.0, 0.0_f32, NodeId::MAX); SIDES];
            for &link in water.links_of(id as u32) {
                let link = space.link(link);
                if link.axis == 1 {
                    continue;
                }
                let first = link.nodes[0] as usize == id;
                let there = link.nodes[usize::from(first)];
                let Some(height) = self.beside(space, link, here, there) else {
                    continue;
                };
                let sum = &mut sums[usize::from(link.axis) + usize::from(first)];
                sum.0 += height * link.area;
                sum.1 += link.area;
                if link.area > sum.2 {
                    (sum.2, sum.3) = (link.area, there);
                }
            }
            self.sides[id] = sums.map(|(sum, area, _, node)| {
                (area > 0.0).then(|| Side {
                    height: sum / area,
                    node,
                })
            });
        }
    }

    /// How high the water stands beyond an opening, as the surface sees it
    /// that stands at `here`: none where the surface does not go through.
    fn beside(&self, space: &Space, link: &Link, here: f32, there: NodeId) -> Option<f32> {
        if here <= link.sill {
            return None;
        }
        let brink = link.sill + BRINK * (here - link.sill);
        let height = self.stands[there as usize];
        if height.is_nan() {
            let drops = space.node(there).floor < link.sill - 0.5 * VOXEL_METRES;
            return Some(if drops { brink } else { link.sill });
        }
        if link.lintel < here.min(height) - FILM {
            return None;
        }
        Some(height.max(brink.min(link.sill)))
    }

    /// Bends each node's patch between its neighbours.
    fn bend(&mut self) {
        self.patches.clear();
        self.patches.resize(self.stands.len(), Patch::default());
        for id in 0..self.stands.len() {
            let here = self.stands[id];
            if here.is_nan() {
                continue;
            }
            let sides = self.sides[id];
            let mut patch = Patch::default();
            for corner in 0..4 {
                let (high_x, high_z) = (corner % 2, corner / 2);
                let (x, z) = (sides[high_x], sides[2 + high_z]);
                let past = |side: Option<Side>, turn: usize| {
                    let side = side?;
                    self.sides.get(side.node as usize)?[turn].map(|side| side.height)
                };
                let far = match (past(x, 2 + high_z), past(z, high_x)) {
                    (Some(a), Some(b)) => Some(0.5 * (a + b)),
                    (a, b) => a.or(b),
                };
                let (x, z) = (x.map(|side| side.height), z.map(|side| side.height));
                let met = [Some(here), x, z, far];
                let (sum, count) = (met.iter().flatten())
                    .fold((0.0, 0.0), |(sum, count), h| (sum + h, count + 1.0));
                patch.height[corner] = sum / count;
                // Outwards is up the axis on the high side.
                let lean = |near: [Option<f32>; 2], far: [Option<f32>; 2], high: usize| {
                    let (mut sum, mut count) = (0.0, 0.0);
                    for (near, far) in near.into_iter().zip(far) {
                        if let (Some(near), Some(far)) = (near, far) {
                            sum += far - near;
                            count += 1.0;
                        }
                    }
                    let lean = if count > 0.0 { sum / count } else { 0.0 };
                    if high == 1 {
                        lean
                    } else {
                        -lean
                    }
                };
                patch.lean[corner] = [
                    lean([Some(here), z], [x, far], high_x),
                    lean([Some(here), x], [z, far], high_z),
                ];
            }
            self.patches[id] = patch;
        }
    }

    fn surfaces(&self, space: &Space, water: &Water, mesh: &mut Mesh) {
        for (id, node) in space.nodes().iter().enumerate() {
            let Some(node) = node else { continue };
            // Its own surface, not one it only knows of from above or below.
            let level = water.level(id as u32);
            if self.stands[id].is_nan() || self.stands[id] != level {
                continue;
            }
            let base = space
                .cell_place(node.cell as usize)
                .map(|at| at as f32 * CELL_METRES);
            let layer = (((level - base[1]) / VOXEL_METRES) as usize).min(N - 1);
            let mut mask = node.voxels[layer];
            if level >= node.top - FILM {
                // It has a surface where there is air above, not a ceiling.
                let mut over = 0;
                for &link in water.links_of(id as u32) {
                    let link = space.link(link);
                    if link.axis == 1 && link.nodes[0] as usize == id {
                        over |= space.node(link.nodes[1]).voxels[0];
                    }
                }
                mask &= over;
            }
            if mask == 0 {
                continue;
            }
            let patch = &self.patches[id];
            let quads = match (mask == u64::MAX, patch.flat()) {
                (true, true) => 1,
                (true, false) => FINE,
                (false, _) => N,
            };
            grid_of(mesh, patch, base, quads, |x, z| {
                quads != N || mask >> (x + N * z) & 1 == 1
            });
        }
    }

    fn behind_glass(&self, space: &Space, mesh: &mut Mesh) {
        for pane in &self.panes {
            let node = pane.node as usize;
            if self.stands[node].is_nan() {
                continue;
            }
            let base = space
                .cell_place(space.node(pane.node).cell as usize)
                .map(|at| at as f32 * CELL_METRES);
            let voxel = pane.voxel.map(|at| f32::from(at) * VOXEL_METRES);
            let foot = base[1] + voxel[1];
            let top = foot + f32::from(pane.tall) * VOXEL_METRES;
            let axis = usize::from(pane.axis);
            let ends = [0.0, VOXEL_METRES].map(|along| {
                let mut at = [voxel[0], 0.0, voxel[2]];
                at[axis] += if pane.high { VOXEL_METRES } else { 0.0 };
                at[2 - axis] += along;
                let place = [at[0] / CELL_METRES, at[2] / CELL_METRES];
                let height = self.patches[node].at(place[0], place[1]).0;
                ([base[0] + at[0], base[2] + at[2]], height.min(top))
            });
            if ends.iter().all(|&(_, height)| height <= foot) {
                continue;
            }
            let first = (mesh.positions.len() / 3) as u32;
            let mut normal = [0.0; 3];
            normal[axis] = if pane.high { 1.0 } else { -1.0 };
            for ([x, z], height) in ends {
                mesh.positions.extend([x, foot, z, x, height.max(foot), z]);
                mesh.normals.extend(normal);
                mesh.normals.extend(normal);
            }
            let turned = pane.high == (axis == 2);
            mesh.indices.extend(
                if turned {
                    [0, 2, 3, 0, 3, 1]
                } else {
                    [0, 3, 2, 0, 1, 3]
                }
                .map(|i| first + i),
            );
        }
    }

    /// Water that has left one body and not yet reached the next.
    fn streams(&mut self, space: &Space, water: &Water, mesh: &mut Mesh) {
        self.splashes.clear();
        for mouth in mouths(space, water) {
            self.stream(space, water, &mouth, mesh);
        }
    }

    fn stream(&mut self, space: &Space, water: &Water, mouth: &Mouth, mesh: &mut Mesh) {
        let Mouth { axis, min, max, .. } = *mouth;
        let half = |k: usize| (max[k] - min[k]) * 0.5;
        let mut at: [f32; 3] = std::array::from_fn(|k| (min[k] + max[k]) * 0.5);
        let area = mouth.flow.abs() / mouth.speed;
        let mut way = [0.0; 3];
        way[axis] = mouth.speed.copysign(mouth.flow);
        // Its cross-section: along `across`, and at right angles to that and
        // to the way it goes.
        let (across, mut wide, mut thick) = if axis == 1 {
            let share = (area / (4.0 * half(0) * half(2))).min(1.0).sqrt();
            (0, half(0) * share, half(2) * share)
        } else {
            let across = 2 - axis;
            let thick = (area / (2.0 * half(across))).min(2.0 * half(1)) * 0.5;
            at[1] = min[1] + thick;
            (across, half(across), thick)
        };
        let mut side = [0.0; 3];
        side[across] = 1.0;
        let length = |v: [f32; 3]| v.iter().map(|v| v * v).sum::<f32>().sqrt();
        let mut before = None;
        let mut speed = mouth.speed;
        for ring in 0..MOST_RINGS {
            let now = length(way);
            // It thins as it falls.
            let thin = (speed / now).sqrt();
            (wide, thick, speed) = (wide * thin, thick * thin, now);
            let along = way.map(|v| v / now);
            let other = [
                along[1] * side[2] - along[2] * side[1],
                along[2] * side[0] - along[0] * side[2],
                along[0] * side[1] - along[1] * side[0],
            ];
            let first = (mesh.positions.len() / 3) as u32;
            // What wobbles goes down with the water.
            let left = water.time() as f32 - ring as f32 * RING_SECONDS;
            let loose = (ring as f32 / 6.0).min(1.0);
            for point in 0..ROUND {
                let angle = point as f32 * std::f32::consts::TAU / ROUND as f32;
                let (sin, cos) = angle.sin_cos();
                let sway = (left * 23.0 + angle * 2.0).sin() + (left * 37.0 - angle * 3.0).sin();
                let size = 1.0 + 0.09 * sway * loose;
                // A rounded box: wide sheets keep their edges.
                let round = |v: f32| v.signum() * v.abs().sqrt();
                let (u, v) = (round(cos) * wide * size, round(sin) * thick * size);
                let out: [f32; 3] = std::array::from_fn(|k| side[k] * u + other[k] * v);
                let normal: [f32; 3] =
                    std::array::from_fn(|k| side[k] * cos * thick + other[k] * sin * wide);
                let size = length(normal).max(1.0e-6);
                mesh.positions.extend((0..3).map(|k| at[k] + out[k]));
                mesh.normals.extend(normal.map(|v| v / size));
            }
            if let Some(before) = before {
                for point in 0..ROUND as u32 {
                    let next = (point + 1) % ROUND as u32;
                    let quad = [before + point, before + next, first + next, first + point];
                    let [a, b, c, d] = quad;
                    mesh.indices.extend([a, b, c, a, c, d]);
                }
            }
            before = Some(first);
            // On to the next, unless it strikes something on the way there.
            let parts = 4;
            let time = RING_SECONDS / parts as f32;
            for part in 0..parts {
                let next: [f32; 3] = std::array::from_fn(|k| at[k] + way[k] * time);
                let struck = match space.voxel_at(next) {
                    None => Some(false),
                    Some(voxel) => match space.node_at(voxel) {
                        None => Some(true),
                        Some(node) => (water.falling(node) <= 0.5
                            && next[1] < self.stands[node as usize]
                            && ring + part > 1)
                            .then_some(true),
                    },
                };
                if let Some(splashes) = struck {
                    if splashes {
                        self.splashes.push(Splash {
                            at,
                            flow: mouth.flow.abs(),
                            speed: now,
                        });
                    }
                    // A last ring goes a little into what it strikes.
                    let rings = (mesh.positions.len() / 3 - ROUND)..mesh.positions.len() / 3;
                    for point in rings {
                        for k in 0..3 {
                            mesh.positions[point * 3 + k] += along[k] * VOXEL_METRES * 0.5;
                        }
                    }
                    return;
                }
                at = next;
                way[1] -= GRAVITY * time;
            }
        }
    }
}

/// Where a stream leaves a body of water.
#[derive(Debug, Clone, Copy)]
struct Mouth {
    axis: usize,
    min: [f32; 3],
    max: [f32; 3],
    flow: f32,
    speed: f32,
}

/// Every opening that pours into the air; one hole over several cells pours
/// as one.
fn mouths(space: &Space, water: &Water) -> Vec<Mouth> {
    const GAP: f32 = 0.01;
    let mut mouths: Vec<Mouth> = Vec::new();
    for (id, link) in space.links().iter().enumerate() {
        let Some(link) = link else { continue };
        let (speed, flow) = water.flow(id as u32);
        if flow.abs() < TRICKLE || (link.axis == 1 && flow > 0.0) {
            continue;
        }
        let from = link.nodes[usize::from(flow < 0.0)];
        let to = link.nodes[usize::from(flow > 0.0)];
        let stands = water.level(from) - space.node(from).floor.max(link.sill);
        let below = water.level(to).max(space.node(to).floor);
        // Out of a body of water and into the air.
        if stands < 0.25 * VOXEL_METRES || below > link.sill - 0.5 * VOXEL_METRES {
            continue;
        }
        let mut mouth = Mouth {
            axis: link.axis as usize,
            min: link.min,
            max: link.max,
            flow,
            speed: speed.abs().max(0.3),
        };
        let beside = |a: &Mouth, b: &Mouth| {
            a.axis == b.axis
                && a.flow.signum() == b.flow.signum()
                && (0..3).all(|k| {
                    a.min[k] <= b.max[k] + GAP
                        && b.min[k] <= a.max[k] + GAP
                        && (k != 1 || (a.min[1] - b.min[1]).abs() < GAP)
                })
        };
        while let Some(at) = mouths.iter().position(|other| beside(other, &mouth)) {
            let other = mouths.swap_remove(at);
            let flow = mouth.flow + other.flow;
            mouth.speed = (mouth.speed * mouth.flow + other.speed * other.flow) / flow;
            mouth.flow = flow;
            for k in 0..3 {
                mouth.min[k] = mouth.min[k].min(other.min[k]);
                mouth.max[k] = mouth.max[k].max(other.max[k]);
            }
        }
        mouths.push(mouth);
    }
    mouths
}

/// A patch as quads, those that are `shown`.
fn grid_of(
    mesh: &mut Mesh,
    patch: &Patch,
    base: [f32; 3],
    quads: usize,
    shown: impl Fn(usize, usize) -> bool,
) {
    let mut ids = [[u32::MAX; N + 1]; N + 1];
    let edge = 1.0 / quads as f32;
    for z in 0..quads {
        for x in 0..quads {
            if !shown(x, z) {
                continue;
            }
            let [a, b, c, d] = [(x, z), (x, z + 1), (x + 1, z + 1), (x + 1, z)].map(|(x, z)| {
                if ids[z][x] == u32::MAX {
                    ids[z][x] = (mesh.positions.len() / 3) as u32;
                    let (u, v) = (x as f32 * edge, z as f32 * edge);
                    let (height, [along, across]) = patch.at(u, v);
                    let size = (along * along + across * across + 1.0).sqrt().recip();
                    mesh.positions.extend([
                        base[0] + u * CELL_METRES,
                        height,
                        base[2] + v * CELL_METRES,
                    ]);
                    mesh.normals.extend([-along * size, size, -across * size]);
                }
                ids[z][x]
            });
            mesh.indices.extend([a, b, c, a, c, d]);
        }
    }
}
