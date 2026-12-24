//! What can pass through a coarse cell of fine voxels.
//!
//! A [`Space`] cuts a box of voxels into cells of [`CELL_VOXELS`] a side and
//! reads each cell's open voxels as **nodes** (the volumes a simulation keeps
//! its amounts in) and **links** (the openings between them, inside a cell and
//! across its faces). A node knows how much room it has at each height, a link
//! how much of it is open at each height and where. Nothing here knows what
//! flows: water, smoke and heat keep their own amounts by node and link id.
//!
//! [`Split`] says how a cell becomes nodes, from "one node that only knows how
//! full of solid it is" to "a node a voxel", so that one simulation can run on
//! all of them and differ in the geometry alone.
//!
//! `voxel_pockets` is the reading that smoke and water share; what is here is
//! the ladder it is compared on.
//!
//! What counts as open is the caller's: glass is solid to water and open to
//! light, so a simulation that sees other openings builds a space of its own.
//!
//! Coordinates are right-handed and y up, in metres from the space's corner.

mod rooms;
mod split;

pub use split::Split;

/// Voxels along a cell's edge.
pub const CELL_VOXELS: usize = 8;
/// Metres along a voxel's edge.
pub const VOXEL_METRES: f32 = 0.125;
/// Metres along a cell's edge.
pub const CELL_METRES: f32 = CELL_VOXELS as f32 * VOXEL_METRES;
/// The area of one voxel's face, m².
pub const VOXEL_AREA: f32 = VOXEL_METRES * VOXEL_METRES;
/// The volume of one voxel, m³.
pub const VOXEL_VOLUME: f32 = VOXEL_AREA * VOXEL_METRES;

const N: usize = CELL_VOXELS;
/// The share of an opening that a stream fills which comes to its sharp edges
/// from all round.
const SQUEEZE: f32 = 0.61;
/// Widths past an opening after which a stream strikes its walls again, and
/// after which it fills all that is between them.
const SHORT: f32 = 0.5;
const LONG: f32 = 1.5;
const NONE: u16 = u16::MAX;

/// Some of a cell's voxels: bit `x + 8 * z` of word `y`.
pub type Mask = [u64; N];

/// A node's place in [`Space::nodes`]. A node keeps its id until its cell is
/// edited; ids of nodes that went are used again.
pub type NodeId = u32;
/// A link's place in [`Space::links`].
pub type LinkId = u32;

/// A volume a simulation keeps its amounts in.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub cell: u32,
    /// Its voxels.
    pub voxels: Mask,
    /// Its horizontal area in each of the cell's voxel layers, m².
    pub areas: [f32; N],
    /// The height of its lowest and highest point.
    pub floor: f32,
    pub top: f32,
    pub volume: f32,
    pub centre: [f32; 3],
}

/// An opening between two nodes.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    /// The one on the lower side of the opening first.
    pub nodes: [NodeId; 2],
    /// 0 or 2 for an opening between neighbours side by side, 1 for one
    /// between a node and the one above it.
    pub axis: u8,
    /// The open area in each of the cell's voxel layers, m². All of a
    /// vertical link's is in the first.
    pub areas: [f32; N],
    pub area: f32,
    /// The height of its lowest and highest point: a side opening's sill and
    /// lintel, and the one height of a vertical link.
    pub sill: f32,
    pub lintel: f32,
    /// How far apart the two nodes' middles are along its axis.
    pub length: f32,
    /// The box about it, flat along its axis.
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// The head times gravity that a stream pays for the square of the speed
    /// it takes on here, out of its first node and out of its second: a half
    /// in a tunnel, more through its mouth and most through a hole in a
    /// plate.
    pub entry: [f32; 2],
}

/// What an edit did to the nodes and links. The ids in `removed` and
/// `links_removed` may be in use again by the added ones: move the amounts out
/// of the first before writing to the second.
#[derive(Debug, Default)]
pub struct Change {
    pub removed: Vec<(NodeId, Node)>,
    pub added: Vec<NodeId>,
    pub links_removed: Vec<(LinkId, Link)>,
    pub links_added: Vec<LinkId>,
}

/// The nodes and links of one cell.
#[derive(Debug, Clone, Default)]
struct Record {
    nodes: Vec<NodeId>,
    /// Inside it, then across its high x, y and z faces.
    links: [Vec<LinkId>; 4],
}

/// A box of cells, read as nodes and links.
#[derive(Debug, Clone)]
pub struct Space {
    cells: [usize; 3],
    split: Split,
    open: Vec<Mask>,
    records: Vec<Record>,
    nodes: Vec<Option<Node>>,
    links: Vec<Option<Link>>,
    free_nodes: Vec<NodeId>,
    free_links: Vec<LinkId>,
}

impl Space {
    /// Reads the cells whose open voxels are given, x fastest, then y, then z.
    pub fn new(cells: [usize; 3], open: Vec<Mask>, split: Split) -> Self {
        assert_eq!(open.len(), cells.iter().product::<usize>());
        let mut space = Self {
            cells,
            split,
            records: vec![Record::default(); open.len()],
            open,
            nodes: Vec::new(),
            links: Vec::new(),
            free_nodes: Vec::new(),
            free_links: Vec::new(),
        };
        let mut change = Change::default();
        for cell in 0..space.open.len() {
            space.add_nodes(cell, &mut change);
        }
        for cell in 0..space.open.len() {
            for face in 0..4 {
                space.add_links(cell, face, &mut change);
            }
        }
        space
    }

    pub fn cells(&self) -> [usize; 3] {
        self.cells
    }

    pub fn split(&self) -> Split {
        self.split
    }

    /// Every node by id; none where an id is free.
    pub fn nodes(&self) -> &[Option<Node>] {
        &self.nodes
    }

    pub fn links(&self) -> &[Option<Link>] {
        &self.links
    }

    /// The open voxels of each cell.
    pub fn open(&self) -> &[Mask] {
        &self.open
    }

    pub fn cell_index(&self, [x, y, z]: [usize; 3]) -> usize {
        x + self.cells[0] * (y + self.cells[1] * z)
    }

    pub fn cell_place(&self, cell: usize) -> [usize; 3] {
        let [width, height, _] = self.cells;
        [cell % width, cell / width % height, cell / (width * height)]
    }

    pub fn cell_nodes(&self, cell: usize) -> &[NodeId] {
        &self.records[cell].nodes
    }

    /// The voxel a point is in, if the space reaches there.
    pub fn voxel_at(&self, point: [f32; 3]) -> Option<[usize; 3]> {
        let mut voxel = [0; 3];
        for axis in 0..3 {
            let at = (point[axis] / VOXEL_METRES).floor();
            if !(at >= 0.0 && at < (self.cells[axis] * N) as f32) {
                return None;
            }
            voxel[axis] = at as usize;
        }
        Some(voxel)
    }

    /// The node that holds a voxel, or none where it is solid.
    pub fn node_at(&self, voxel: [usize; 3]) -> Option<NodeId> {
        let cell = self.cell_index(voxel.map(|at| at / N));
        let [x, y, z] = voxel.map(|at| at % N);
        let bit = 1_u64 << (x + N * z);
        if self.open[cell][y] & bit == 0 {
            return None;
        }
        let nodes = &self.records[cell].nodes;
        if self.split == Split::Blocks(1) {
            let below: u32 = self.open[cell][..y].iter().map(|w| w.count_ones()).sum();
            let before = (self.open[cell][y] & (bit - 1)).count_ones();
            return Some(nodes[(below + before) as usize]);
        }
        let holds = |id: &&NodeId| self.node(**id).voxels[y] & bit != 0;
        nodes.iter().find(holds).copied()
    }

    pub fn node(&self, id: NodeId) -> &Node {
        self.nodes[id as usize].as_ref().expect("a node in use")
    }

    pub fn link(&self, id: LinkId) -> &Link {
        self.links[id as usize].as_ref().expect("a link in use")
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len() - self.free_nodes.len()
    }

    pub fn link_count(&self) -> usize {
        self.links.len() - self.free_links.len()
    }

    /// Bytes the geometry holds.
    pub fn bytes(&self) -> usize {
        let ids: usize = (self.records.iter())
            .map(|record| record.nodes.len() + record.links.iter().map(Vec::len).sum::<usize>())
            .sum();
        std::mem::size_of_val(&*self.open)
            + std::mem::size_of_val(&*self.records)
            + ids * std::mem::size_of::<NodeId>()
            + std::mem::size_of_val(&*self.nodes)
            + std::mem::size_of_val(&*self.links)
    }

    /// Gives cells other open voxels and reads again what that reaches: the
    /// cells themselves and the links to the six about each.
    pub fn edit(&mut self, cells: impl IntoIterator<Item = (usize, Mask)>) -> Change {
        let mut change = Change::default();
        let mut edited = Vec::new();
        for (cell, open) in cells {
            if self.open[cell] != open {
                self.open[cell] = open;
                edited.push(cell);
            }
        }
        if self.split == Split::Rooms {
            // How wide it is in a cell changes with the cells about it.
            let changed = std::mem::take(&mut edited);
            for &cell in &changed {
                let place = self.cell_place(cell);
                let about = |axis: usize| {
                    place[axis].saturating_sub(1)..(place[axis] + 2).min(self.cells[axis])
                };
                for z in about(2) {
                    for y in about(1) {
                        edited.extend(about(0).map(|x| self.cell_index([x, y, z])));
                    }
                }
            }
            edited.sort_unstable();
            edited.dedup();
            edited.retain(|&cell| changed.contains(&cell) || !self.same_nodes(cell));
        }
        // The faces whose links went with them, by the cell on the low side.
        let mut faces = Vec::with_capacity(edited.len() * 7);
        for &cell in &edited {
            faces.extend((0..4).map(|face| (cell, face)));
            let place = self.cell_place(cell);
            for (axis, &at) in place.iter().enumerate() {
                if at > 0 {
                    faces.push((cell - self.stride(axis), axis + 1));
                }
            }
        }
        faces.sort_unstable();
        faces.dedup();
        for &(cell, face) in &faces {
            for id in std::mem::take(&mut self.records[cell].links[face]) {
                let link = self.links[id as usize].take().expect("a link in use");
                change.links_removed.push((id, link));
                self.free_links.push(id);
            }
        }
        for &cell in &edited {
            for id in std::mem::take(&mut self.records[cell].nodes) {
                let node = self.nodes[id as usize].take().expect("a node in use");
                change.removed.push((id, node));
                self.free_nodes.push(id);
            }
        }
        for &cell in &edited {
            self.add_nodes(cell, &mut change);
        }
        for &(cell, face) in &faces {
            self.add_links(cell, face, &mut change);
        }
        change
    }

    /// The open voxels of a cell beside `cell`, 1 along an axis for its own
    /// place. Past the space's edge they are as at the edge.
    fn near(&self, cell: usize, by: [usize; 3]) -> Mask {
        let place = self.cell_place(cell);
        let mut mirrored = false;
        let at = std::array::from_fn(|axis| {
            let at = (place[axis] + by[axis]).wrapping_sub(1);
            if at >= self.cells[axis] {
                mirrored = true;
                place[axis]
            } else {
                at
            }
        });
        let mut mask = self.open[self.cell_index(at)];
        if mirrored {
            for axis in 0..3 {
                let to = (place[axis] + by[axis]).wrapping_sub(1);
                if to >= self.cells[axis] {
                    let edge = if by[axis] == 0 { 0 } else { N - 1 };
                    mask = std::array::from_fn(|y| match axis {
                        1 => mask[edge],
                        0 => (mask[y] >> edge & split::COLUMN) * 0xff,
                        _ => (mask[y] >> (N * edge) & split::ROW) * split::COLUMN,
                    });
                }
            }
        }
        mask
    }

    fn stride(&self, axis: usize) -> usize {
        [1, self.cells[0], self.cells[0] * self.cells[1]][axis]
    }

    /// Whether a cell read again would have the nodes it has.
    fn same_nodes(&self, cell: usize) -> bool {
        let nodes = self.split.nodes(|dx, dy, dz| self.near(cell, [dx, dy, dz]));
        let held = &self.records[cell].nodes;
        nodes.len() == held.len()
            && (held.iter().zip(&nodes)).all(|(&id, voxels)| self.node(id).voxels == *voxels)
    }

    fn add_nodes(&mut self, cell: usize, change: &mut Change) {
        let base = self.cell_place(cell).map(|at| at as f32 * CELL_METRES);
        for voxels in self.split.nodes(|dx, dy, dz| self.near(cell, [dx, dy, dz])) {
            let mut node = measure(cell as u32, voxels, base);
            if self.split == Split::Fraction {
                // It knows how much room there is, not where.
                node.areas = [node.volume / CELL_METRES; N];
                node.floor = base[1];
                node.top = base[1] + CELL_METRES;
                node.centre = base.map(|at| at + CELL_METRES * 0.5);
            }
            let id = place(&mut self.nodes, &mut self.free_nodes, node);
            self.records[cell].nodes.push(id);
            change.added.push(id);
        }
    }

    /// The links inside a cell (`face` 0) or across its high face on axis
    /// `face - 1`.
    fn add_links(&mut self, cell: usize, face: usize, change: &mut Change) {
        let place_of = self.cell_place(cell);
        if face > 0 && place_of[face - 1] + 1 == self.cells[face - 1] {
            return;
        }
        let base = place_of.map(|at| at as f32 * CELL_METRES);
        let beyond = if face == 0 {
            cell
        } else {
            cell + self.stride(face - 1)
        };
        let found = if self.split == Split::Fraction {
            self.fraction_link(cell, beyond, face, base)
        } else {
            self.openings(cell, beyond, face, base)
        };
        for link in found {
            let id = place(&mut self.links, &mut self.free_links, link);
            self.records[cell].links[face].push(id);
            change.links_added.push(id);
        }
    }

    fn fraction_link(&self, cell: usize, beyond: usize, face: usize, base: [f32; 3]) -> Vec<Link> {
        let (Some(&low), Some(&high)) = (
            self.records[cell].nodes.first(),
            self.records[beyond].nodes.first(),
        ) else {
            return Vec::new();
        };
        if face == 0 {
            return Vec::new();
        }
        let axis = face - 1;
        let full = CELL_METRES * CELL_METRES * CELL_METRES;
        let share = self.node(low).volume.min(self.node(high).volume) / full;
        let area = share * CELL_METRES * CELL_METRES;
        let mut areas = [0.0; N];
        if axis == 1 {
            areas[0] = area;
        } else {
            areas = [area / N as f32; N];
        }
        let mut min = base;
        let max = base.map(|at| at + CELL_METRES);
        min[axis] = max[axis];
        vec![Link {
            nodes: [low, high],
            axis: axis as u8,
            areas,
            area,
            sill: min[1],
            lintel: max[1],
            length: CELL_METRES,
            min,
            max,
            entry: [0.5; 2],
        }]
    }

    fn openings(&self, cell: usize, beyond: usize, face: usize, base: [f32; 3]) -> Vec<Link> {
        let (low, high) = (&self.records[cell].nodes, &self.records[beyond].nodes);
        if low.is_empty() || high.is_empty() || (face == 0 && low.len() < 2) {
            return Vec::new();
        }
        let labels = self.labels(low);
        let other = if face == 0 { labels } else { self.labels(high) };
        // Every pair of touching voxels of two nodes, keyed by the pair, the
        // axis and, between a node and the one above, the height.
        let mut pairs: Vec<(u64, [u8; 3])> = Vec::with_capacity(N * N);
        let mut touch = |axis: usize, from: [usize; 3], to: [usize; 3]| {
            let (a, b) = (labels[voxel_index(from)], other[voxel_index(to)]);
            if a != NONE && b != NONE && (face != 0 || a != b) {
                let height = if axis == 1 { from[1] as u64 + 1 } else { 0 };
                let key = u64::from(a) << 32 | u64::from(b) << 16 | (axis as u64) << 8 | height;
                pairs.push((key, from.map(|at| at as u8)));
            }
        };
        if face == 0 {
            for axis in 0..3 {
                let mut limit = [N; 3];
                limit[axis] -= 1;
                for z in 0..limit[2] {
                    for y in 0..limit[1] {
                        for x in 0..limit[0] {
                            let mut to = [x, y, z];
                            to[axis] += 1;
                            touch(axis, [x, y, z], to);
                        }
                    }
                }
            }
        } else {
            let axis = face - 1;
            let (first, second) = [(1, 2), (0, 2), (0, 1)][axis];
            for v in 0..N {
                for u in 0..N {
                    let mut from = [0; 3];
                    (from[axis], from[first], from[second]) = (N - 1, u, v);
                    let mut to = from;
                    to[axis] = 0;
                    touch(axis, from, to);
                }
            }
        }
        pairs.sort_unstable_by_key(|pair| pair.0);
        (pairs.chunk_by(|a, b| a.0 == b.0))
            .map(|pairs| {
                let key = pairs[0].0;
                let axis = (key >> 8 & 0xff) as usize;
                let nodes = [
                    low[(key >> 32) as usize],
                    high[(key >> 16 & 0xffff) as usize],
                ];
                let mut areas = [0.0; N];
                let mut min = [u8::MAX; 3];
                let mut max = [0; 3];
                for (_, from) in pairs {
                    let layer = if axis == 1 { 0 } else { from[1] as usize };
                    areas[layer] += VOXEL_AREA;
                    for k in 0..3 {
                        min[k] = min[k].min(from[k]);
                        max[k] = max[k].max(from[k] + 1);
                    }
                }
                min[axis] = max[axis];
                let metres = |at: [u8; 3]| {
                    std::array::from_fn(|k| base[k] + f32::from(at[k]) * VOXEL_METRES)
                };
                let (min, max): ([f32; 3], [f32; 3]) = (metres(min), metres(max));
                let apart = (self.node(nodes[1]).centre[axis] - self.node(nodes[0]).centre[axis])
                    .max(VOXEL_METRES);
                Link {
                    nodes,
                    axis: axis as u8,
                    areas,
                    area: areas.iter().sum(),
                    sill: min[1],
                    lintel: max[1],
                    length: apart,
                    min,
                    max,
                    entry: self.entry(cell, axis, pairs.iter().map(|pair| pair.1)),
                }
            })
            .collect()
    }

    /// What [`Link::entry`] says, by the opening's voxels on its low side.
    ///
    /// A stream that comes to sharp edges from all round fills only some of
    /// the opening. Where walls go on from there for more than about a width
    /// it spreads again between them and gets back some of what it paid, and
    /// where they have led it for that long it has paid already.
    fn entry(
        &self,
        cell: usize,
        axis: usize,
        faces: impl ExactSizeIterator<Item = [u8; 3]>,
    ) -> [f32; 2] {
        let corner = self.cell_place(cell).map(|at| (at * N) as i32);
        let faces: Vec<[i32; 3]> = faces
            .map(|at| std::array::from_fn(|k| corner[k] + i32::from(at[k])))
            .collect();
        // The voxels that frame it, on the low side, but not where the same
        // hole goes on in the next cell.
        let mut frame = Vec::with_capacity(faces.len() * 2);
        for &face in &faces {
            for side in [(axis + 1) % 3, (axis + 2) % 3] {
                for step in [-1, 1] {
                    let mut at = face;
                    at[side] += step;
                    let mut over = at;
                    over[axis] += 1;
                    if !(self.is_open(at) && self.is_open(over)) {
                        frame.push(at);
                    }
                }
            }
        }
        if frame.is_empty() {
            return [0.5; 2];
        }
        let width = 4.0 * faces.len() as f32 / frame.len() as f32;
        // The share of the frame that is wall, so many voxels to one side.
        let walled = |high: bool, step: i32| {
            let along = if high { 1 + step } else { -step };
            let there = |at: &[i32; 3], open: bool| {
                let mut at = *at;
                at[axis] += along;
                self.is_open(at) == open
            };
            let open = faces.iter().filter(|at| there(at, true)).count() as f32;
            let wall = frame.iter().filter(|at| there(at, false)).count() as f32;
            open / faces.len() as f32 * wall / frame.len() as f32
        };
        // How many widths its walls go on, on the low side and on the high.
        let runs = [false, true].map(|high| {
            let mut goes_on = 0.0;
            for step in 0..(LONG * width).ceil() as i32 {
                let walled = walled(high, step);
                if walled < 0.5 {
                    break;
                }
                goes_on += walled / width;
            }
            goes_on
        });
        let fills = |run: f32| ((run - SHORT) / (LONG - SHORT)).clamp(0.0, 1.0);
        [0, 1].map(|from| {
            let led = fills(runs[from]);
            let after = fills(runs[0] + runs[1]);
            let squeezed = SQUEEZE + (1.0 - SQUEEZE) * led;
            0.5 / (squeezed * squeezed) - after * (1.0 / squeezed - 1.0)
        })
    }

    /// Whether a voxel is open; past the space's edge as at the edge.
    fn is_open(&self, voxel: [i32; 3]) -> bool {
        let at: [usize; 3] =
            std::array::from_fn(|k| voxel[k].clamp(0, (self.cells[k] * N) as i32 - 1) as usize);
        let [x, y, z] = at.map(|at| at % N);
        self.open[self.cell_index(at.map(|at| at / N))][y] >> (x + N * z) & 1 == 1
    }

    /// Each voxel's place in a cell's list of nodes.
    fn labels(&self, nodes: &[NodeId]) -> [u16; N * N * N] {
        let mut labels = [NONE; N * N * N];
        for (label, &id) in nodes.iter().enumerate() {
            for (y, &word) in self.node(id).voxels.iter().enumerate() {
                let mut word = word;
                while word != 0 {
                    let bit = word.trailing_zeros() as usize;
                    labels[y * N * N + bit] = label as u16;
                    word &= word - 1;
                }
            }
        }
        labels
    }
}

/// The open voxels of a box of cells, from what says whether one is open.
pub fn open_masks(cells: [usize; 3], open: impl Fn([usize; 3]) -> bool) -> Vec<Mask> {
    let mut masks = Vec::with_capacity(cells.iter().product());
    for z in 0..cells[2] {
        for y in 0..cells[1] {
            for x in 0..cells[0] {
                masks.push(open_mask([x, y, z], &open));
            }
        }
    }
    masks
}

/// The open voxels of one cell, from what says whether one is open.
pub fn open_mask([x, y, z]: [usize; 3], open: impl Fn([usize; 3]) -> bool) -> Mask {
    let mut mask = [0; N];
    for (layer, word) in mask.iter_mut().enumerate() {
        for bit in 0..N * N {
            if open([x * N + bit % N, y * N + layer, z * N + bit / N]) {
                *word |= 1 << bit;
            }
        }
    }
    mask
}

fn voxel_index([x, y, z]: [usize; 3]) -> usize {
    x + N * z + N * N * y
}

fn place<T>(items: &mut Vec<Option<T>>, free: &mut Vec<u32>, item: T) -> u32 {
    if let Some(id) = free.pop() {
        items[id as usize] = Some(item);
        return id;
    }
    items.push(Some(item));
    items.len() as u32 - 1
}

fn measure(cell: u32, voxels: Mask, base: [f32; 3]) -> Node {
    let mut areas = [0.0; N];
    let mut sum = [0_u32; 3];
    let mut count = 0;
    for (y, &word) in voxels.iter().enumerate() {
        let here = word.count_ones();
        areas[y] = here as f32 * VOXEL_AREA;
        count += here;
        sum[1] += here * (2 * y as u32 + 1);
        for k in 0..N {
            let across = 2 * k as u32 + 1;
            sum[0] += (word & split::COLUMN << k).count_ones() * across;
            sum[2] += (word & split::ROW << (k * N)).count_ones() * across;
        }
    }
    let first = voxels.iter().position(|&word| word != 0).unwrap_or(0);
    let last = voxels.iter().rposition(|&word| word != 0).unwrap_or(0);
    Node {
        cell,
        voxels,
        areas,
        floor: base[1] + first as f32 * VOXEL_METRES,
        top: base[1] + (last + 1) as f32 * VOXEL_METRES,
        volume: count as f32 * VOXEL_VOLUME,
        centre: std::array::from_fn(|k| {
            base[k] + sum[k] as f32 / (2 * count.max(1)) as f32 * VOXEL_METRES
        }),
    }
}
