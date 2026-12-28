//! A surface to draw over the water, made from what the water knows: how high
//! each node stands and what pours through its openings.
//!
//! A node's surface is one smooth patch. Its corners stand at the mean of the
//! nodes that meet there and lean the way those do, so patches side by side
//! join without a crease. What pours is a sheet or a rope swept along the arc
//! it falls in, and where water stands behind voxels that can be seen through
//! its side is shown. Nothing here goes voxel by voxel through the water, so
//! the cost follows the nodes that have a surface. The queries read the same
//! patches: a point is under water where it is drawn so.

use std::{collections::BTreeMap, sync::Arc};

use voxel_pockets::{Change, Pockets, MAX_SIDE};

use crate::{
    body::{quads, Body, Standing},
    readings::{Readings, Wet},
    space::{Link, LinkId, NodeId, Space},
    Water, GRAVITY,
};

/// Water shallower than this is not drawn, m.
const FILM: f32 = 0.004;
/// A stream's flow under which none is drawn, m³/s.
const TRICKLE: f32 = 0.003;
/// What is left of the depth over a sill where the water goes over it.
const BRINK: f32 = 0.7;
/// Corners that lie this close to a plane are drawn as one, m.
const FLAT: f32 = 0.002;
/// Quads along an open patch that is not flat.
pub(crate) const FINE: usize = 4;
/// Points round a stream, and seconds between two rings of them.
const ROUND: usize = 10;
const RING_SECONDS: f32 = 0.045;
const MOST_RINGS: usize = 60;
/// Sides of a cell: low x, high x, low z, high z.
const SIDES: usize = 4;

/// Triangles in the place's metres: the level water's, then the sides of what
/// stands behind voxels that can be seen through, then the streams'.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// Where the level water's indices end, and where the sides' do.
    pub surface: usize,
    pub sides: usize,
}

/// A stream through the air, from the opening it leaves to what it strikes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stream {
    pub from: [f32; 3],
    pub to: [f32; 3],
    /// m³/s.
    pub flow: f32,
    /// How fast it goes at its end, m/s.
    pub speed: f32,
    /// Whether it ends on water or solid in the place, not at its edge.
    pub strikes: bool,
}

#[derive(Debug, Clone, Copy)]
struct Side {
    height: f32,
    node: NodeId,
}

/// A node's surface over the whole of its cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Patch {
    /// By corner, `x + 2 * z`: the height, and how it leans along x and z
    /// over a cell's width.
    height: [f32; 4],
    lean: [[f32; 2]; 4],
}

impl Patch {
    /// The height and its slope at a place in the cell, 0 to 1.
    pub fn at(&self, x: f32, z: f32) -> (f32, [f32; 2]) {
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
        (height, slope)
    }

    pub(crate) fn flat(&self) -> bool {
        let first = self.height[0];
        let leans = self.lean.iter().flatten();
        self.height.iter().all(|h| (h - first).abs() < FLAT)
            && leans.into_iter().all(|lean| lean.abs() < 2.0 * FLAT)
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
    /// 0 or 2, and whether what is seen through is on the high side.
    axis: u8,
    high: bool,
    /// The lowest voxel of water beside it, and how many it is high.
    voxel: [u16; 3],
    tall: u16,
}

/// What is drawn of one place's water.
#[derive(Debug, Clone)]
pub struct Sheet {
    /// The material slots that can be seen through.
    clear: [bool; 256],
    /// The nodes with water in them from the lowest up, and the ones right
    /// above.
    wet: Vec<NodeId>,
    /// By node: how high the water stands over or in it, NaN for none.
    stands: Vec<f32>,
    sides: Vec<[Option<Side>; SIDES]>,
    patches: Vec<Patch>,
    /// By node: its voxels as [`Standing::open`] has them, once asked for.
    open: Vec<Option<Arc<[u32]>>>,
    /// By the cell of what is seen through.
    panes: BTreeMap<u32, Vec<Pane>>,
}

impl Sheet {
    pub fn new(pockets: &Pockets, water: &Water, clear: [bool; 256]) -> Self {
        let mut sheet = Self {
            clear,
            wet: Vec::new(),
            stands: Vec::new(),
            sides: Vec::new(),
            patches: Vec::new(),
            open: Vec::new(),
            panes: BTreeMap::new(),
        };
        sheet.make_room(water.space());
        sheet.set_clear(pockets, water, clear);
        sheet
    }

    /// Says anew which materials can be seen through.
    pub fn set_clear(&mut self, pockets: &Pockets, water: &Water, clear: [bool; 256]) {
        self.clear = clear;
        self.panes.clear();
        for cell in 0..pockets.cell_count() as u32 {
            self.read_panes(pockets, water.space(), cell);
        }
    }

    /// Reads what an edit changed, once the water has been taken over it.
    pub fn edit(&mut self, pockets: &Pockets, water: &Water, change: &Change) {
        let space = water.space();
        self.make_room(space);
        for &cell in &change.cells {
            for &id in space.cell_nodes(cell) {
                self.open[id as usize] = None;
            }
        }
        let mut cells = change.cells.clone();
        for &cell in &change.cells {
            let place = pockets.cell_place(cell);
            for axis in [0, 2] {
                for along in [place[axis].wrapping_sub(1), place[axis] + 1] {
                    if along < pockets.dims()[axis] {
                        let mut beside = place;
                        beside[axis] = along;
                        cells.push(pockets.cell_at(beside));
                    }
                }
            }
        }
        cells.sort_unstable();
        cells.dedup();
        for cell in cells {
            self.panes.remove(&cell);
            self.read_panes(pockets, space, cell);
        }
    }

    fn make_room(&mut self, space: &Space) {
        let nodes = space.nodes().len();
        self.stands.resize(nodes, f32::NAN);
        self.sides.resize(nodes, [None; SIDES]);
        self.patches.resize(nodes, Patch::default());
        self.open.resize(nodes, None);
    }

    /// Finds the faces of one cell's see-through voxels with air beside them.
    fn read_panes(&mut self, pockets: &Pockets, space: &Space, cell: u32) {
        let parts = pockets.parts(cell);
        if !parts
            .iter()
            .any(|part| self.clear[usize::from(part.material)])
        {
            return;
        }
        let side = pockets.side();
        let last = pockets.dims().map(|cells| cells * side);
        let corner = pockets.cell_place(cell).map(|along| along * side);
        let is_clear = |at: [usize; 3]| {
            (pockets.part_at(at)).is_some_and(|part| {
                self.clear[usize::from(parts[usize::from(part.index)].material)]
            })
        };
        let mut panes = Vec::new();
        for axis in [0, 2] {
            // Water on the low side of the voxel has it on its high side.
            for high in [true, false] {
                for column in 0..side * side {
                    let mut open: Option<Pane> = None;
                    for y in 0..side {
                        let at = [
                            corner[0] + column % side,
                            corner[1] + y,
                            corner[2] + column / side,
                        ];
                        let mut beside = at;
                        beside[axis] = if high {
                            at[axis].wrapping_sub(1)
                        } else {
                            at[axis] + 1
                        };
                        let node = (beside[axis] < last[axis] && is_clear(at))
                            .then(|| pockets.pocket_at(beside))
                            .flatten()
                            .map(|pocket| space.id(pocket));
                        match (&mut open, node) {
                            (Some(pane), Some(node)) if pane.node == node => pane.tall += 1,
                            _ => {
                                panes.extend(open.take());
                                open = node.map(|node| Pane {
                                    node,
                                    axis: axis as u8,
                                    high,
                                    voxel: beside.map(|along| along as u16),
                                    tall: 1,
                                });
                            }
                        }
                    }
                    panes.extend(open);
                }
            }
        }
        if !panes.is_empty() {
            self.panes.insert(cell, panes);
        }
    }

    /// The surfaces and the streams of the water as it is now, and what the
    /// calls read of it.
    pub fn read(&mut self, pockets: &Pockets, water: &Water) -> (Mesh, Readings) {
        let space = water.space();
        self.stand(water);
        self.meet(water);
        self.bend();
        let mut mesh = Mesh::default();
        self.surfaces(pockets, water, &mut mesh);
        mesh.surface = mesh.indices.len();
        self.behind_glass(space, &mut mesh);
        mesh.sides = mesh.indices.len();
        let mut streams = Vec::new();
        for mouth in mouths(pockets, water) {
            streams.push(self.stream(pockets, water, &mouth, &mut mesh));
        }
        let mut wet: Vec<Wet> = (self.wet.iter())
            .filter_map(|&id| self.reading(water, id))
            .collect();
        wet.sort_unstable_by_key(|wet| wet.node);
        let readings = Readings {
            edge: space.edge(),
            cell: space.cell(),
            nodes: wet.iter().map(|wet| wet.node).collect(),
            wet,
            streams,
        };
        (mesh, readings)
    }

    fn reading(&self, water: &Water, id: NodeId) -> Option<Wet> {
        let state = &water.nodes[id as usize];
        let node = water.space().node(id);
        let height = self.stands[id as usize];
        (state.volume > 0.0 || !height.is_nan()).then(|| Wet {
            node: node.pocket.expect("in the place"),
            volume: state.volume,
            share: (state.volume as f32 / node.volume).min(1.0),
            head: state.head,
            falling: state.falling.min(1.0),
            velocity: state.through,
            surface: (!height.is_nan()).then_some(self.patches[id as usize]),
        })
    }

    /// How high the water stands over each node: in a full one as high as in
    /// what is above it, and in the air over a full one as high as below.
    fn stand(&mut self, water: &Water) {
        let space = water.space();
        for &id in &self.wet {
            self.stands[id as usize] = f32::NAN;
            self.sides[id as usize] = [None; SIDES];
        }
        self.wet.clear();
        let nodes = space.nodes().iter().zip(&water.nodes).enumerate();
        self.wet.extend(nodes.filter_map(|(id, (node, state))| {
            let inside = || node.as_ref().is_some_and(|node| node.pocket.is_some());
            (state.volume > 0.0 && inside()).then_some(id as NodeId)
        }));
        // From the lowest up, so a surface goes up through a stack of nodes
        // in one sweep, and back down it in another.
        let floor = |id: NodeId| space.node(id).floor;
        (self.wet).sort_unstable_by(|a, b| floor(*a).total_cmp(&floor(*b)).then(a.cmp(b)));
        for &id in &self.wet {
            let (node, state) = (space.node(id), &water.nodes[id as usize]);
            if state.falling <= 0.5 && state.level - node.floor >= FILM {
                self.stands[id as usize] = state.level;
            }
        }
        for at in (0..self.wet.len()).rev() {
            let id = self.wet[at];
            let node = space.node(id);
            let own = self.stands[id as usize];
            if own.is_nan() || own < node.top - FILM {
                continue;
            }
            for link in space.links_of(id).iter().map(|&link| space.link(link)) {
                if link.axis == 1 && link.nodes[0] == id {
                    let above = self.stands[link.nodes[1] as usize];
                    if above > self.stands[id as usize] {
                        self.stands[id as usize] = above;
                    }
                }
            }
        }
        let quarter = 0.25 * space.cell();
        for at in 0..self.wet.len() {
            let id = self.wet[at];
            let below = self.stands[id as usize];
            if below.is_nan() {
                continue;
            }
            for link in space.links_of(id).iter().map(|&link| space.link(link)) {
                if link.axis != 1 || link.nodes[0] != id {
                    continue;
                }
                let above = link.nodes[1];
                let (node, state) = (space.node(above), &water.nodes[above as usize]);
                let dry = self.stands[above as usize].is_nan() && state.falling <= 0.5;
                if dry && below > node.floor - quarter && !state.held {
                    self.stands[above as usize] = below;
                    if state.volume <= 0.0 {
                        self.wet.push(above);
                    }
                }
            }
        }
    }

    /// What each node's water meets beside it.
    fn meet(&mut self, water: &Water) {
        let space = water.space();
        for &id in &self.wet {
            let here = self.stands[id as usize];
            if here.is_nan() {
                continue;
            }
            let mut sums = [(0.0, 0.0, 0.0_f32, NodeId::MAX); SIDES];
            for link in space.links_of(id).iter().map(|&link| space.link(link)) {
                if link.axis == 1 {
                    continue;
                }
                let first = link.nodes[0] == id;
                let there = link.nodes[usize::from(first)];
                let Some(height) = self.beside(water, link, here, there) else {
                    continue;
                };
                let sum = &mut sums[usize::from(link.axis) + usize::from(first)];
                sum.0 += height * link.area;
                sum.1 += link.area;
                if link.area > sum.2 {
                    (sum.2, sum.3) = (link.area, there);
                }
            }
            self.sides[id as usize] = sums.map(|(sum, area, _, node)| {
                (area > 0.0).then_some(Side {
                    height: sum / area,
                    node,
                })
            });
        }
    }

    /// How high the water stands beyond an opening, as the surface sees it
    /// that stands at `here`: none where the surface does not go through.
    fn beside(&self, water: &Water, link: &Link, here: f32, there: NodeId) -> Option<f32> {
        if here <= link.sill {
            return None;
        }
        let space = water.space();
        // A hole that is under water on one side is no way for a surface.
        if link.lintel < here - FILM && space.roofed(link) {
            return None;
        }
        let brink = link.sill + BRINK * (here - link.sill);
        let state = &water.nodes[there as usize];
        let height = match state.held {
            true if state.head > link.sill => state.head,
            true => return Some(brink),
            false => self.stands[there as usize],
        };
        if height.is_nan() {
            let drops = space.node(there).floor < link.sill - 0.5 * space.edge();
            return Some(if drops { brink } else { link.sill });
        }
        if link.lintel < here.min(height) - FILM
            || link.lintel < height - FILM && space.roofed(link)
        {
            return None;
        }
        Some(height.max(brink.min(link.sill)))
    }

    /// Bends each node's patch between its neighbours.
    fn bend(&mut self) {
        for &id in &self.wet {
            let here = self.stands[id as usize];
            if here.is_nan() {
                continue;
            }
            let sides = self.sides[id as usize];
            let mut patch = Patch::default();
            for corner in 0..4 {
                let (high_x, high_z) = (corner % 2, corner / 2);
                let (x, z) = (sides[high_x], sides[2 + high_z]);
                let past = |side: Option<Side>, turn: usize| {
                    let side = side?;
                    self.sides[side.node as usize][turn].map(|side| side.height)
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
            self.patches[id as usize] = patch;
        }
    }

    fn surfaces(&self, pockets: &Pockets, water: &Water, mesh: &mut Mesh) {
        let space = water.space();
        let (side, edge, cell) = (space.side(), space.edge(), space.cell());
        let height = pockets.dims()[1] * side;
        for &id in &self.wet {
            // Its own surface, not one it only knows of from above or below.
            let level = water.nodes[id as usize].level;
            if self.stands[id as usize] != level {
                continue;
            }
            let node = space.node(id);
            let pocket = node.pocket.expect("in the place");
            let place = space.cell_place(pocket.cell);
            let corner = place.map(|along| along * side);
            let base = [place[0] as f32 * cell, place[2] as f32 * cell];
            let full = level >= node.top - FILM;
            let whole = whole(space, id, full);
            let patch = &self.patches[id as usize];
            let quads = quads(patch, whole, side);
            if whole {
                grid_of(mesh, patch, base, cell, quads, |_, _| true);
                continue;
            }
            // It has a surface where there is air above, not a ceiling.
            let from = ((node.floor / edge).round() as usize).max(corner[1]);
            let to = (node.top / edge).round() as usize - 1;
            let layer = ((level / edge) as usize).clamp(from, to);
            grid_of(mesh, patch, base, cell, quads, |x, z| {
                let at = [corner[0] + x, layer, corner[2] + z];
                pockets.pocket_at(at) == Some(pocket)
                    && (!full
                        || layer + 1 == height
                        || pockets.pocket_at([at[0], layer + 1, at[2]]).is_some())
            });
        }
    }

    /// Where the water stands that was last read ([`Self::read`]).
    pub fn body(&mut self, pockets: &Pockets, water: &Water) -> Body {
        let space = water.space();
        let side = space.side();
        let mut standing = Vec::new();
        for &id in &self.wet {
            let stands = self.stands[id as usize];
            if stands.is_nan() {
                continue;
            }
            let node = space.node(id);
            let pocket = node.pocket.expect("in the place");
            let patch = self.patches[id as usize];
            let full = stands >= node.top - FILM;
            // As `surfaces` draws them.
            let quads = if stands == water.nodes[id as usize].level {
                quads(&patch, whole(space, id, full), side) as u32
            } else {
                0
            };
            let open = if node.volume > 0.999 * space.cell().powi(3) {
                None
            } else {
                let open = self.open[id as usize].get_or_insert_with(|| {
                    let mut open = vec![0; side.pow(3).div_ceil(32)];
                    for (voxel, inside) in pockets.pockets_in(pocket.cell).enumerate() {
                        if inside == Some(usize::from(pocket.index)) {
                            open[voxel / 32] |= 1 << (voxel % 32);
                        }
                    }
                    open.into()
                });
                Some(open.clone())
            };
            standing.push(Standing {
                cell: pocket.cell,
                patch,
                quads,
                open,
            });
        }
        standing.sort_by_key(|standing| standing.cell);
        Body {
            edge: space.edge(),
            side: side as u32,
            dims: pockets.dims().map(|cells| cells as u32),
            standing,
        }
    }

    fn behind_glass(&self, space: &Space, mesh: &mut Mesh) {
        let (edge, cell) = (space.edge(), space.cell());
        for pane in self.panes.values().flatten() {
            if self.stands[pane.node as usize].is_nan() {
                continue;
            }
            let corner = pane.voxel.map(|along| f32::from(along) * edge);
            let foot = corner[1];
            let top = foot + f32::from(pane.tall) * edge;
            let axis = usize::from(pane.axis);
            let base = [corner[0], corner[2]].map(|along| (along / cell + 1.0e-3).floor() * cell);
            let ends = [0.0, edge].map(|along| {
                let mut at = corner;
                at[axis] += if pane.high { edge } else { 0.0 };
                at[2 - axis] += along;
                let place = [(at[0] - base[0]) / cell, (at[2] - base[1]) / cell];
                let height = self.patches[pane.node as usize].at(place[0], place[1]).0;
                ([at[0], at[2]], height.min(top))
            });
            if ends.iter().all(|&(_, height)| height <= foot) {
                continue;
            }
            let first = mesh.positions.len() as u32;
            let mut normal = [0.0; 3];
            normal[axis] = if pane.high { 1.0 } else { -1.0 };
            for ([x, z], height) in ends {
                mesh.positions
                    .extend([[x, foot, z], [x, height.max(foot), z]]);
                mesh.normals.extend([normal; 2]);
            }
            let turned = pane.high == (axis == 2);
            let quad = if turned {
                [0, 2, 3, 0, 3, 1]
            } else {
                [0, 3, 2, 0, 1, 3]
            };
            mesh.indices.extend(quad.map(|i| first + i));
        }
    }

    /// Water that has left one body and not yet reached the next.
    fn stream(&self, pockets: &Pockets, water: &Water, mouth: &Mouth, mesh: &mut Mesh) -> Stream {
        let Mouth { axis, min, max, .. } = *mouth;
        let space = water.space();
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
        let from = at;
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
            let first = mesh.positions.len();
            // What wobbles goes down with the water.
            let left = water.time() - f64::from(ring as f32 * RING_SECONDS);
            let [fast, faster] =
                [23.0, 37.0].map(|rate| (left * rate).rem_euclid(std::f64::consts::TAU) as f32);
            let loose = (ring as f32 / 6.0).min(1.0);
            for point in 0..ROUND {
                let angle = point as f32 * std::f32::consts::TAU / ROUND as f32;
                let (sin, cos) = angle.sin_cos();
                let sway = (fast + angle * 2.0).sin() + (faster - angle * 3.0).sin();
                let size = 1.0 + 0.09 * sway * loose;
                // A rounded box: wide sheets keep their edges.
                let round = |v: f32| v.signum() * v.abs().sqrt();
                let (u, v) = (round(cos) * wide * size, round(sin) * thick * size);
                let normal: [f32; 3] =
                    std::array::from_fn(|k| side[k] * cos * thick + other[k] * sin * wide);
                let size = length(normal).max(1.0e-6);
                (mesh.positions).push(std::array::from_fn(|k| at[k] + side[k] * u + other[k] * v));
                mesh.normals.push(normal.map(|v| v / size));
            }
            if let Some(before) = before {
                for point in 0..ROUND {
                    let next = (point + 1) % ROUND;
                    let quad = [before + point, before + next, first + next, first + point];
                    let [a, b, c, d] = quad.map(|at| at as u32);
                    mesh.indices.extend([a, b, c, a, c, d]);
                }
            }
            before = Some(first);
            // On to the next, unless it strikes something on the way there.
            let parts = 4;
            let time = RING_SECONDS / parts as f32;
            for part in 0..parts {
                let next: [f32; 3] = std::array::from_fn(|k| at[k] + way[k] * time);
                let struck = match space.voxel_at(next).map(|voxel| pockets.pocket_at(voxel)) {
                    None => Some(false),
                    Some(None) => Some(true),
                    Some(Some(pocket)) => {
                        let node = space.id(pocket);
                        (next[1] < mouth.foot
                            && water.falling(node) <= 0.5
                            && next[1] < self.stands[node as usize]
                            && ring + part > 1)
                            .then_some(true)
                    }
                };
                if let Some(strikes) = struck {
                    // The last ring goes a little into what it strikes.
                    for point in &mut mesh.positions[first..] {
                        for (at, along) in point.iter_mut().zip(along) {
                            *at += along * space.edge() * 0.5;
                        }
                    }
                    return Stream {
                        from,
                        to: at,
                        flow: mouth.flow.abs(),
                        speed: now,
                        strikes,
                    };
                }
                at = next;
                way[1] -= GRAVITY * time;
            }
        }
        Stream {
            from,
            to: at,
            flow: mouth.flow.abs(),
            speed,
            strikes: false,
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
    /// Under this height it can strike water. Over it is what it came from.
    foot: f32,
}

/// Every opening that pours into the air; one hole over several cells pours
/// as one.
fn mouths(pockets: &Pockets, water: &Water) -> Vec<Mouth> {
    const GAP: f32 = 0.01;
    let space = water.space();
    let mut mouths: Vec<Mouth> = Vec::new();
    let mut flowing = water.awake_links.clone();
    flowing.sort_unstable();
    let pours = |id: LinkId| {
        let flow = water.flow(id).1;
        flow.abs() >= TRICKLE && (space.link(id).axis != 1 || flow < 0.0)
    };
    flowing.retain(|&id| pours(id));
    let falls = Falls::new(water, &flowing);
    let box_of = |id: LinkId| {
        let link = space.link(id);
        let (speed, flow) = water.flow(id);
        Mouth {
            axis: link.axis as usize,
            min: link.min,
            max: link.max,
            flow,
            speed: speed.abs().max(0.3),
            foot: f32::INFINITY,
        }
    };
    // What a node with a kerb in it gives to those beside it falls already.
    let mut kerbs: BTreeMap<(NodeId, LinkId), Mouth> = BTreeMap::new();
    for &id in &flowing {
        let link = space.link(id);
        if link.axis == 1 && ends_in_air(water, &falls, id) {
            let over = over_kerb(pockets, space, link.nodes[1], &box_of(id));
            kerbs.extend(over.map(|over| ((link.nodes[1], id), over)));
        }
    }
    for id in flowing {
        let link = space.link(id);
        let from = link.nodes[usize::from(water.flow(id).1 < 0.0)];
        let stands = water.level(from) - space.node(from).floor.max(link.sill);
        let kerb = kerbs.get(&(from, id)).copied();
        // Out of a body of water and into the air.
        let thin = kerb.is_none() && stands < 0.25 * space.edge();
        if thin || !ends_in_air(water, &falls, id) || is_stream(water, &falls, from, &kerbs) {
            continue;
        }
        let mut mouth = kerb.unwrap_or_else(|| box_of(id));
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
            mouth.foot = mouth.foot.min(other.foot);
            for k in 0..3 {
                mouth.min[k] = mouth.min[k].min(other.min[k]);
                mouth.max[k] = mouth.max[k].max(other.max[k]);
            }
        }
        mouths.push(mouth);
    }
    mouths
}

/// Where water comes over a kerb to the opening under a node. Both sides of a
/// kerb a voxel high are one node, whose opening lies deeper than its water
/// falls from. None where no side of the opening has a kerb along it, or several do.
fn over_kerb(pockets: &Pockets, space: &Space, from: NodeId, mouth: &Mouth) -> Option<Mouth> {
    let edge = space.edge();
    let voxel = |at: f32| (at / edge).round() as usize;
    // An opening may lie right under the place's top, or in it.
    let top = pockets.dims()[1] * pockets.side();
    let inside = |at: [usize; 3]| {
        let pocket = (at[1] < top).then(|| pockets.pocket_at(at)).flatten();
        pocket.is_some_and(|pocket| space.id(pocket) == from)
    };
    let [low, high] = [mouth.min.map(voxel), mouth.max.map(voxel)];
    let floor = low[1];
    let mut found = None;
    for (axis, up) in [(0, false), (0, true), (2, false), (2, true)] {
        let across = 2 - axis;
        // Past the cell is another node.
        let side = if up { high[axis] } else { low[axis] };
        if side % pockets.side() == 0 {
            continue;
        }
        // From the opening on over the kerb to where the water stands.
        let is_kerb = |along: &usize| {
            let mut at = [0; 3];
            at[across] = *along;
            let within = side % pockets.side();
            let most = if up { pockets.side() - within } else { within };
            for past in 0..most {
                at[axis] = if up { side + past } else { side - past - 1 };
                let [foot, over] = [floor, floor + 1].map(|height| {
                    at[1] = height;
                    inside(at)
                });
                if foot || !over {
                    return foot && past > 0;
                }
            }
            false
        };
        let kerb: Vec<usize> = (low[across]..high[across]).filter(is_kerb).collect();
        let (Some(first), Some(last)) = (kerb.first(), kerb.last()) else {
            continue;
        };
        if 2 * kerb.len() < high[across] - low[across] {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let (mut min, mut max) = (mouth.min, mouth.max);
        let plane = if up { max[axis] } else { min[axis] };
        (min[axis], max[axis]) = (plane, plane);
        (min[across], max[across]) = (*first as f32 * edge, (last + 1) as f32 * edge);
        min[1] = (floor + 1) as f32 * edge;
        max[1] = min[1] + space.cell();
        // As fast as water goes over an edge by itself.
        let flow = mouth.flow.abs();
        let speed = (GRAVITY * flow / (max[across] - min[across])).cbrt();
        found = Some(Mouth {
            axis,
            min,
            max,
            flow: if up { -flow } else { flow },
            speed: speed.max(0.3),
            foot: floor as f32 * edge,
        });
    }
    found
}

/// Whether what flows through a link has air to fall through behind it.
fn ends_in_air(water: &Water, falls: &Falls, id: LinkId) -> bool {
    let space = water.space();
    let link = space.link(id);
    let to = link.nodes[usize::from(water.flow(id).1 > 0.0)];
    // What falls past a sill does not stand against it.
    let below = if falls.past(water, id, to) {
        space.node(to).floor
    } else {
        water.level(to).max(space.node(to).floor)
    };
    let from = link.nodes[usize::from(water.flow(id).1 < 0.0)];
    let hole = link.axis != 1 && water.head(from) > link.lintel && space.roofed(link);
    // What shoots out of a hole does so over water that reaches into it.
    let foot = if hole {
        0.5 * (link.sill + link.lintel)
    } else {
        link.sill - 0.5 * space.edge()
    };
    below <= foot
}

/// The shafts and the open air that water falls through, each of nodes side by
/// side, and what comes into it from outside by the side it comes from.
#[derive(Default)]
struct Falls {
    /// The first node of the same air.
    air: BTreeMap<NodeId, NodeId>,
    comes: BTreeMap<NodeId, [f32; 4]>,
}

impl Falls {
    fn new(water: &Water, flowing: &[LinkId]) -> Self {
        let mut falls = Self::default();
        let space = water.space();
        let is_air = |node: NodeId| water.falling(node) > 0.5;
        for &id in flowing.iter().filter(|&&id| space.link(id).axis != 1) {
            let link = space.link(id);
            let flow = water.flow(id).1;
            let into = link.nodes[usize::from(flow > 0.0)];
            let from = link.nodes[usize::from(flow < 0.0)];
            if !is_air(into) || is_air(from) {
                continue;
            }
            if !falls.air.contains_key(&into) {
                let mut reached = vec![into];
                falls.air.insert(into, into);
                while let Some(node) = reached.pop() {
                    for &side in space.links_of(node) {
                        let link = space.link(side);
                        let beside = link.nodes[usize::from(link.nodes[0] == node)];
                        if link.axis != 1 && is_air(beside) && !falls.air.contains_key(&beside) {
                            falls.air.insert(beside, into);
                            reached.push(beside);
                        }
                    }
                }
            }
            let comes = falls.comes.entry(falls.air[&into]).or_default();
            comes[side_of(water, id)] += flow.abs();
        }
        falls
    }

    /// Whether what comes in at a side falls by itself. In a hole that fills
    /// from several it runs together first.
    fn past(&self, water: &Water, id: LinkId, to: NodeId) -> bool {
        const MOST: f32 = 0.75;
        let comes = self.air.get(&to).and_then(|air| self.comes.get(air));
        water.space().link(id).axis != 1
            && comes
                .is_some_and(|comes| comes[side_of(water, id)] > MOST * comes.iter().sum::<f32>())
    }
}

/// Which way water goes through an opening at the side.
fn side_of(water: &Water, id: LinkId) -> usize {
    let axis = usize::from(water.space().link(id).axis);
    axis + usize::from(water.flow(id).1 > 0.0)
}

/// Whether what falls through a node came into it as a stream, which goes on
/// from where it began.
fn is_stream(
    water: &Water,
    falls: &Falls,
    node: NodeId,
    kerbs: &BTreeMap<(NodeId, LinkId), Mouth>,
) -> bool {
    if water.falling(node) <= 0.5 {
        return false;
    }
    let (mut fell, mut ran) = (0.0, 0.0);
    for &id in water.space().links_of(node) {
        let flow = water.flow(id).1;
        let link = water.space().link(id);
        let [to, from] = [flow > 0.0, flow < 0.0].map(|at| link.nodes[usize::from(at)]);
        if flow == 0.0 || to != node {
            continue;
        }
        let over = link.axis != 1
            && kerbs
                .range((from, 0)..=(from, LinkId::MAX))
                .next()
                .is_some();
        *(if over || ends_in_air(water, falls, id) {
            &mut fell
        } else {
            &mut ran
        }) += flow.abs();
    }
    fell > ran
}

/// Whether a node's surface covers its cell: open all the way across, and,
/// where it is `full`, above as well.
fn whole(space: &Space, id: NodeId, full: bool) -> bool {
    let node = space.node(id);
    node.is_straight()
        && node.foot > space.cell().powi(2) * 0.999
        && (!full
            || (space.links_of(id).iter().map(|&link| space.link(link)))
                .any(|link| link.axis == 1 && link.nodes[0] == id && link.area > node.foot * 0.999))
}

/// A patch as quads, those that are `shown`.
fn grid_of(
    mesh: &mut Mesh,
    patch: &Patch,
    base: [f32; 2],
    cell: f32,
    quads: usize,
    shown: impl Fn(usize, usize) -> bool,
) {
    let mut ids = [[u32::MAX; MAX_SIDE + 1]; MAX_SIDE + 1];
    let edge = 1.0 / quads as f32;
    for z in 0..quads {
        for x in 0..quads {
            if !shown(x, z) {
                continue;
            }
            let [a, b, c, d] = [(x, z), (x, z + 1), (x + 1, z + 1), (x + 1, z)].map(|(x, z)| {
                if ids[z][x] == u32::MAX {
                    ids[z][x] = mesh.positions.len() as u32;
                    let (u, v) = (x as f32 * edge, z as f32 * edge);
                    let (height, slope) = patch.at(u, v);
                    let [along, across] = slope.map(|slope| slope / cell);
                    let size = (along * along + across * across + 1.0).sqrt().recip();
                    (mesh.positions).push([base[0] + u * cell, height, base[1] + v * cell]);
                    (mesh.normals).push([-along * size, size, -across * size]);
                }
                ids[z][x]
            });
            mesh.indices.extend([a, b, c, a, c, d]);
        }
    }
}
