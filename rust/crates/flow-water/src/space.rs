//! The bodies of air of a place as water reads them: how much room each has
//! at each height, and the openings between them with their heights and what a
//! stream loses on its way through.

use voxel_pockets::{Change, Opening, Pocket, Pockets};

/// A node's place in [`Space::nodes`], its own until its cell is edited; ids
/// of nodes that went are used again.
pub type NodeId = u32;
/// A link's place in [`Space::links`].
pub type LinkId = u32;

/// The share of an opening that a stream fills which comes to its sharp edges
/// from all round.
const SQUEEZE: f32 = 0.61;
/// Widths past an opening after which a stream strikes its walls again, and
/// after which it fills all that is between them.
const SHORT: f32 = 0.5;
const LONG: f32 = 1.5;

/// Air that water may stand in: a pocket of the place, or what an opening at
/// the place's edge leads to.
#[derive(Debug, Clone)]
pub struct Node {
    /// None past the edge.
    pub pocket: Option<voxel_pockets::Node>,
    /// The height of its lowest and highest point.
    pub floor: f32,
    pub top: f32,
    pub volume: f32,
    pub centre: [f32; 3],
    /// The area of its lowest layer, and the share of it that is solid.
    pub foot: f32,
    pub bed: f32,
    /// Its horizontal area by layer from its floor up, a layer being as high
    /// as a voxel; none where all are its foot's.
    areas: Option<Box<[f32]>>,
}

impl Node {
    /// The room under a height.
    pub fn volume_below(&self, height: f32) -> f32 {
        let height = height - self.floor;
        let Some(areas) = &self.areas else {
            return self.foot * height.clamp(0.0, self.top - self.floor);
        };
        let edge = (self.top - self.floor) / areas.len() as f32;
        let mut sum = 0.0;
        let mut left = height;
        for area in areas {
            if left <= 0.0 {
                break;
            }
            sum += area * left.min(edge);
            left -= edge;
        }
        sum
    }

    /// How high so much water stands in it and how wide it is there.
    pub fn level_of(&self, volume: f32) -> (f32, f32) {
        let Some(areas) = &self.areas else {
            return (self.floor + volume / self.foot, self.foot);
        };
        let edge = (self.top - self.floor) / areas.len() as f32;
        let mut left = volume;
        let mut height = self.floor;
        for &area in areas {
            if left < area * edge {
                return (height + left / area, area);
            }
            left -= area * edge;
            height += edge;
        }
        (self.top, self.foot)
    }

    /// Whether it is as wide at every height.
    pub fn is_straight(&self) -> bool {
        self.areas.is_none()
    }
}

/// An opening between two nodes.
#[derive(Debug, Clone)]
pub struct Link {
    /// The one on the lower side of the opening first.
    pub nodes: [NodeId; 2],
    /// 0 or 2 for an opening between neighbours side by side, 1 for one
    /// between a node and the one above it.
    pub axis: u8,
    pub area: f32,
    /// The height of its lowest and highest point: a side opening's sill and
    /// lintel, and the one height of a vertical link.
    pub sill: f32,
    pub lintel: f32,
    /// How far apart the two nodes' middles are along its axis.
    pub length: f32,
    /// The head times gravity that a stream pays for the square of the speed
    /// it takes on here, out of its first node and out of its second: a half
    /// in a tunnel, more through its mouth and most through a hole in a
    /// plate.
    pub entry: [f32; 2],
    /// The box about it, flat along its axis.
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// A side opening's width by layer from its sill up; none where all are
    /// as wide as the first.
    widths: Option<Box<[f32]>>,
}

impl Link {
    /// Its area under `upper`, its widest layer there, and the head that
    /// `upper` has over it, less `share` of what `back` has, summed over that
    /// area.
    pub fn press(&self, upper: f32, back: f32, share: f32) -> (f32, f32, f32) {
        let over = |head: f32, low: f32, high: f32| {
            let top = high.min(head);
            if top > low {
                (top - low) * (head - 0.5 * (top + low))
            } else {
                0.0
            }
        };
        let drive = |low: f32, high: f32| over(upper, low, high) - share * over(back, low, high);
        let Some(widths) = &self.widths else {
            let width = self.area / (self.lintel - self.sill);
            let wet = width * (upper.min(self.lintel) - self.sill).max(0.0);
            return (wet, width, width * drive(self.sill, self.lintel));
        };
        let edge = (self.lintel - self.sill) / widths.len() as f32;
        let (mut wet, mut widest, mut sum) = (0.0, 0.0_f32, 0.0);
        for (layer, &width) in widths.iter().enumerate() {
            let low = self.sill + layer as f32 * edge;
            let deep = (upper - low).min(edge);
            if deep <= 0.0 {
                break;
            }
            wet += width * deep;
            widest = widest.max(width);
            sum += width * drive(low, low + edge);
        }
        (wet, widest, sum)
    }
}

/// What an edit did to the nodes and links. The ids in `removed` and
/// `links_removed` may be in use again by the added ones: move the amounts out
/// of the first before writing to the second.
#[derive(Debug, Default)]
pub struct Edited {
    pub removed: Vec<(NodeId, Node)>,
    pub added: Vec<NodeId>,
    pub links_removed: Vec<(LinkId, Link)>,
    pub links_added: Vec<LinkId>,
}

/// The ids of a cell's nodes, by its pockets' numbers.
#[derive(Debug, Clone, Default)]
enum Ids {
    #[default]
    None,
    One(NodeId),
    Many(Box<[NodeId]>),
}

impl Ids {
    fn slice(&self) -> &[NodeId] {
        match self {
            Self::None => &[],
            Self::One(id) => std::slice::from_ref(id),
            Self::Many(ids) => ids,
        }
    }
}

/// A place's nodes and links.
#[derive(Debug, Clone, Default)]
pub struct Space {
    /// Metres along a voxel, and voxels along a cell.
    edge: f32,
    side: usize,
    dims: [usize; 3],
    nodes: Vec<Option<Node>>,
    links: Vec<Option<Link>>,
    /// Each node's links.
    joins: Vec<Vec<LinkId>>,
    free_nodes: Vec<NodeId>,
    free_links: Vec<LinkId>,
    by_cell: Vec<Ids>,
}

impl Space {
    /// `edge` is a voxel's, in metres.
    pub fn new(pockets: &Pockets, edge: f32) -> Self {
        let mut space = Self {
            edge,
            side: pockets.side(),
            dims: pockets.dims(),
            by_cell: vec![Ids::None; pockets.cell_count()],
            ..Self::default()
        };
        let mut edited = Edited::default();
        let cells = 0..pockets.cell_count() as u32;
        for cell in cells.clone() {
            space.add_nodes(pockets, cell, &mut edited);
        }
        for cell in cells {
            let [own, _, x, _, y, _, z] = pockets.seams_of(cell);
            for seam in [own, x, y, z] {
                space.add_links(pockets, seam, &mut edited);
            }
            // The place's low edge is no cell's high side.
            let place = pockets.cell_place(cell);
            for (axis, &along) in place.iter().enumerate() {
                let [_, x, _, y, _, z, _] = pockets.seams_of(cell);
                if along == 0 {
                    space.add_links(pockets, [x, y, z][axis], &mut edited);
                }
            }
        }
        space
    }

    pub fn edge(&self) -> f32 {
        self.edge
    }

    /// Voxels along a cell's side.
    pub fn side(&self) -> usize {
        self.side
    }

    /// Whether an opening between two nodes side by side ends under solid, and
    /// does not go on in the cells above.
    pub(crate) fn roofed(&self, link: &Link) -> bool {
        let past = 0.5 * self.edge();
        let top = ((link.sill + past) / self.cell()).floor() + 1.0;
        if link.lintel < top * self.cell() - past {
            return true;
        }
        let (along, across) = (link.axis as usize, 2 - link.axis as usize);
        let goes_on = |other: &Link| {
            other.axis == link.axis
                && (other.min[along] - link.min[along]).abs() < past
                && (other.sill - link.lintel).abs() < past
                && other.min[across] < link.max[across] - past
                && link.min[across] < other.max[across] - past
        };
        let linked = |node: NodeId| self.links_of(node).iter().map(|&id| self.link(id));
        !link.nodes.iter().any(|&node| {
            let above = linked(node).filter(|up| up.axis == 1 && up.nodes[0] == node);
            above.into_iter().any(|up| linked(up.nodes[1]).any(goes_on))
        })
    }

    /// Metres along a cell's side.
    pub fn cell(&self) -> f32 {
        self.edge * self.side as f32
    }

    pub fn nodes(&self) -> &[Option<Node>] {
        &self.nodes
    }

    pub fn links(&self) -> &[Option<Link>] {
        &self.links
    }

    pub fn node(&self, id: NodeId) -> &Node {
        self.nodes[id as usize].as_ref().expect("a node in use")
    }

    pub fn link(&self, id: LinkId) -> &Link {
        self.links[id as usize].as_ref().expect("a link in use")
    }

    pub fn links_of(&self, id: NodeId) -> &[LinkId] {
        &self.joins[id as usize]
    }

    /// The node of a pocket.
    pub fn id(&self, pocket: voxel_pockets::Node) -> NodeId {
        self.by_cell[pocket.cell as usize].slice()[usize::from(pocket.index)]
    }

    pub fn cell_nodes(&self, cell: u32) -> &[NodeId] {
        self.by_cell[cell as usize].slice()
    }

    pub fn cell_place(&self, cell: u32) -> [usize; 3] {
        let ([x, y, _], cell) = (self.dims, cell as usize);
        [cell % x, cell / x % y, cell / (x * y)]
    }

    /// The voxel a point is in; none past the edge.
    pub fn voxel_at(&self, point: [f32; 3]) -> Option<[usize; 3]> {
        let at = point.map(|along| along / self.edge);
        let size = self.dims.map(|cells| (cells * self.side) as f32);
        (0..3)
            .all(|axis| (0.0..size[axis]).contains(&at[axis]))
            .then(|| at.map(|along| along as usize))
    }

    /// The bytes it holds.
    pub fn bytes(&self) -> usize {
        use std::mem::size_of_val;
        let nodes = self
            .nodes
            .iter()
            .flatten()
            .filter_map(|node| node.areas.as_ref());
        let links = self
            .links
            .iter()
            .flatten()
            .filter_map(|link| link.widths.as_ref());
        size_of_val(&*self.nodes)
            + size_of_val(&*self.links)
            + size_of_val(&*self.joins)
            + size_of_val(&*self.by_cell)
            + nodes
                .chain(links)
                .map(|layers| size_of_val(&**layers))
                .sum::<usize>()
            + self
                .joins
                .iter()
                .map(|joins| size_of_val(&**joins))
                .sum::<usize>()
    }

    /// Reads the cells of a change again, with the links to those about them.
    pub fn edit(&mut self, pockets: &Pockets, change: &Change) -> Edited {
        let mut edited = Edited::default();
        for &cell in &change.cells {
            for id in std::mem::take(&mut self.by_cell[cell as usize]).slice() {
                for link in std::mem::take(&mut self.joins[*id as usize]) {
                    self.remove_link(link, &mut edited);
                }
                let node = self.nodes[*id as usize].take().expect("a node in use");
                edited.removed.push((*id, node));
                self.free_nodes.push(*id);
            }
        }
        for &cell in &change.cells {
            self.add_nodes(pockets, cell, &mut edited);
        }
        let seams = change.cells.iter().flat_map(|cell| pockets.seams_of(*cell));
        let mut seams: Vec<u32> = seams.collect();
        seams.sort_unstable();
        seams.dedup();
        for seam in seams {
            self.add_links(pockets, seam, &mut edited);
        }
        for (_, link) in &edited.links_removed {
            self.read_bed(link.nodes[1]);
        }
        edited
    }

    /// Takes a link away, and the outside it leads to.
    fn remove_link(&mut self, id: LinkId, edited: &mut Edited) {
        let Some(link) = self.links[id as usize].take() else {
            return;
        };
        self.free_links.push(id);
        for node in link.nodes {
            self.joins[node as usize].retain(|join| *join != id);
            let outside = self.nodes[node as usize].take_if(|node| node.pocket.is_none());
            if let Some(outside) = outside {
                edited.removed.push((node, outside));
                self.free_nodes.push(node);
            }
        }
        edited.links_removed.push((id, link));
    }

    fn add_node(&mut self, node: Node, edited: &mut Edited) -> NodeId {
        let id = place(&mut self.nodes, &mut self.free_nodes, node);
        if self.joins.len() < self.nodes.len() {
            self.joins.push(Vec::new());
        }
        edited.added.push(id);
        id
    }

    fn add_nodes(&mut self, pockets: &Pockets, cell: u32, edited: &mut Edited) {
        let base = self.cell_place(cell)[1] as f32 * self.cell();
        let read: Vec<NodeId> = (0_u16..)
            .zip(pockets.pockets(cell))
            .map(|(index, pocket)| {
                let mut node = self.measure(pocket, base);
                node.pocket = Some(voxel_pockets::Node { cell, index });
                self.add_node(node, edited)
            })
            .collect();
        self.by_cell[cell as usize] = match *read {
            [] => Ids::None,
            [id] => Ids::One(id),
            _ => Ids::Many(read.into_boxed_slice()),
        };
    }

    fn measure(&self, pocket: &Pocket, base: f32) -> Node {
        let face = self.edge * self.edge;
        let layers = &pocket.by_layer[..self.side];
        let first = layers.iter().position(|&count| count > 0).unwrap_or(0);
        let last = layers.iter().rposition(|&count| count > 0).unwrap_or(0);
        let layers = &layers[first..=last];
        let foot = f32::from(layers[0]) * face;
        let same = layers.iter().all(|&count| count == layers[0]);
        Node {
            pocket: None,
            floor: base + first as f32 * self.edge,
            top: base + (last + 1) as f32 * self.edge,
            volume: pocket.voxels as f32 * face * self.edge,
            centre: pocket.middle.map(|along| along * self.edge),
            foot,
            bed: 1.0,
            areas: (!same).then(|| layers.iter().map(|&n| f32::from(n) * face).collect()),
        }
    }

    /// Adds the links of one seam: inside a cell, or across the face between
    /// two, or at the place's edge.
    fn add_links(&mut self, pockets: &Pockets, seam: u32, edited: &mut Edited) {
        for opening in pockets.openings_in(seam) {
            if self.is_wide(pockets, opening) {
                let corner = self.corner_of(opening);
                let faces = [corner, corner.map(|along| along + self.side as i32)];
                let area = self.cell() * self.cell();
                self.add_link(opening, area, faces, None, [0.5; 2], edited);
                continue;
            }
            let face = opening.area / opening.faces as f32 * self.edge * self.edge;
            for faces in self.faces(pockets, opening) {
                let mut widths = vec![0.0; self.side];
                let mut min = faces[0];
                let mut max = faces[0];
                let area = face * faces.len() as f32;
                let floor = self.corner_of(opening)[1];
                for at in &faces {
                    for k in 0..3 {
                        min[k] = min[k].min(at[k]);
                        max[k] = max[k].max(at[k] + 1);
                    }
                    if opening.axis != 1 {
                        widths[(at[1] - floor) as usize] += face / self.edge;
                    }
                }
                let widths = (opening.axis != 1)
                    .then(|| widths[(min[1] - floor) as usize..(max[1] - floor) as usize].into());
                let entry = self.entry(pockets, usize::from(opening.axis), &faces);
                self.add_link(opening, area, [min, max], widths, entry, edited);
            }
        }
    }

    /// Whether it is as wide as the cells and so is the air all about it: a
    /// place in the middle of a hall, which nothing squeezes.
    fn is_wide(&self, pockets: &Pockets, opening: &Opening) -> bool {
        if opening.faces as usize != self.side * self.side {
            return false;
        }
        let axis = usize::from(opening.axis);
        let empty = (self.side * self.side * self.side) as u32;
        let ends = [opening.low, opening.high].into_iter().flatten();
        ends.map(|end| self.cell_place(end.cell)).all(|place| {
            [(axis + 1) % 3, (axis + 2) % 3].into_iter().all(|k| {
                let last = self.dims[k] - 1;
                [place[k].saturating_sub(1), (place[k] + 1).min(last)]
                    .into_iter()
                    .all(|along| {
                        let mut beside = place;
                        beside[k] = along;
                        matches!(pockets.pockets(pockets.cell_at(beside)), [one] if one.voxels == empty)
                    })
            })
        })
    }

    /// The lowest voxel of the cell on an opening's low side, past the edge
    /// too.
    fn corner_of(&self, opening: &Opening) -> [i32; 3] {
        let side = self.side as i32;
        let corner = |cell: u32| self.cell_place(cell).map(|along| along as i32 * side);
        match (opening.low, opening.high) {
            (Some(low), _) => corner(low.cell),
            (None, Some(high)) => {
                let mut corner = corner(high.cell);
                corner[usize::from(opening.axis)] -= side;
                corner
            }
            (None, None) => [0; 3],
        }
    }

    /// The voxels on an opening's low side. A floor inside a cell that lies
    /// at several heights comes in as many parts.
    fn faces(&self, pockets: &Pockets, opening: &Opening) -> Vec<Vec<[i32; 3]>> {
        let side = self.side as i32;
        let axis = usize::from(opening.axis);
        let corner = self.corner_of(opening);
        let inside = opening
            .low
            .is_some_and(|low| Some(low.cell) == opening.high.map(|h| h.cell));
        let along = if inside { 0..side - 1 } else { side - 1..side };
        let holds = |at: [i32; 3], node: Option<voxel_pockets::Node>| match node {
            Some(node) => pockets.pocket_at(at.map(|along| along as usize)) == Some(node),
            None => true,
        };
        let mut parts = Vec::new();
        for along in along {
            let mut faces = Vec::new();
            for v in 0..side {
                for u in 0..side {
                    let mut at = corner;
                    at[axis] += along;
                    at[(axis + 1) % 3] += u;
                    at[(axis + 2) % 3] += v;
                    let mut over = at;
                    over[axis] += 1;
                    if holds(at, opening.low) && holds(over, opening.high) {
                        faces.push(at);
                    }
                }
            }
            if !faces.is_empty() {
                parts.push(faces);
            }
        }
        if axis != 1 {
            parts = vec![parts.concat()];
        }
        parts
    }

    fn add_link(
        &mut self,
        opening: &Opening,
        area: f32,
        [min, max]: [[i32; 3]; 2],
        widths: Option<Box<[f32]>>,
        entry: [f32; 2],
        edited: &mut Edited,
    ) {
        let axis = usize::from(opening.axis);
        let edge = self.edge;
        let [mut min, max] = [min, max].map(|at| at.map(|along| along as f32 * edge));
        if opening.low.map(|low| low.cell) == opening.high.map(|high| high.cell) && axis != 1 {
            min[axis] = opening.plane * edge;
        } else {
            min[axis] = max[axis];
        }
        let mut max = max;
        max[axis] = min[axis];
        let ends = [opening.low, opening.high].map(|end| end.map(|pocket| self.id(pocket)));
        let inner = ends.iter().flatten().next().expect("a pocket on one side");
        let apart = |id: NodeId| (self.node(id).centre[axis] - min[axis]).abs();
        let length: f32 = match ends {
            [Some(low), Some(high)] => self.node(high).centre[axis] - self.node(low).centre[axis],
            _ => 2.0 * apart(*inner),
        };
        // What is past the edge: ground a cell lower than the opening, or
        // the open air under it, as wide as the opening itself.
        let outside = || Node {
            pocket: None,
            floor: min[1] - self.cell(),
            top: max[1].max(min[1] + edge),
            volume: f32::MAX,
            centre: [0, 1, 2].map(|k| {
                let past = if k == axis { length * 0.5 } else { 0.0 };
                0.5 * (min[k] + max[k]) + if ends[0].is_none() { -past } else { past }
            }),
            foot: area,
            bed: 1.0,
            areas: None,
        };
        let past = ends.contains(&None).then(outside);
        let past = past.map(|node| self.add_node(node, edited));
        let nodes = ends.map(|end| end.or(past).expect("both ends"));
        let link = Link {
            nodes,
            axis: opening.axis,
            area,
            sill: min[1],
            lintel: max[1],
            length: length.max(edge),
            entry,
            min,
            max,
            widths,
        };
        let id = place(&mut self.links, &mut self.free_links, link);
        for node in nodes {
            self.joins[node as usize].push(id);
        }
        edited.links_added.push(id);
        self.read_bed(nodes[1]);
    }

    /// The share of a node's lowest layer that is solid.
    fn read_bed(&mut self, id: NodeId) {
        let Some(node) = &self.nodes[id as usize] else {
            return;
        };
        let open: f32 = (self.joins[id as usize].iter())
            .map(|&link| self.link(link))
            .filter(|link| link.axis == 1 && link.nodes[1] == id && link.sill <= node.floor)
            .map(|link| link.area)
            .sum();
        let bed = (1.0 - open / node.foot).clamp(0.0, 1.0);
        self.nodes[id as usize].as_mut().expect("read above").bed = bed;
    }

    /// What [`Link::entry`] says, by the opening's voxels on its low side.
    ///
    /// A stream that comes to sharp edges from all round fills only some of
    /// the opening. Where walls go on from there for more than about a width
    /// it spreads again between them and gets back some of what it paid, and
    /// where they have led it for that long it has paid already.
    fn entry(&self, pockets: &Pockets, axis: usize, faces: &[[i32; 3]]) -> [f32; 2] {
        // Past the place's edge it is as at the edge.
        let last = self.dims.map(|cells| (cells * self.side) as i32 - 1);
        let is_open = |at: [i32; 3]| {
            let at = [0, 1, 2].map(|k| at[k].clamp(0, last[k]) as usize);
            pockets.pocket_at(at).is_some()
        };
        // The voxels that frame it, on the low side, but not where the same
        // hole goes on in the next cell.
        let mut frame = Vec::with_capacity(faces.len() * 2);
        for &face in faces {
            for side in [(axis + 1) % 3, (axis + 2) % 3] {
                for step in [-1, 1] {
                    let mut at = face;
                    at[side] += step;
                    let mut over = at;
                    over[axis] += 1;
                    if !(is_open(at) && is_open(over)) {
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
            let share = |places: &[[i32; 3]], open: bool| {
                let there = |at: &&[i32; 3]| {
                    let mut at = **at;
                    at[axis] += along;
                    is_open(at) == open
                };
                places.iter().filter(there).count() as f32 / places.len() as f32
            };
            share(faces, true) * share(&frame, false)
        };
        // How many widths its walls go on, on the low side and on the high.
        // Those that do for a cell are taken to go on for good: an edit reads
        // no further cells again.
        let runs = [false, true].map(|high| {
            let mut goes_on = 0.0;
            for step in 0..self.side as i32 {
                let walled = walled(high, step);
                if walled < 0.5 {
                    return goes_on;
                }
                goes_on += walled / width;
                if goes_on >= LONG {
                    break;
                }
            }
            LONG
        });
        let fills = |run: f32| ((run - SHORT) / (LONG - SHORT)).clamp(0.0, 1.0);
        [0, 1].map(|from| {
            let led = fills(runs[from]);
            let after = fills(runs[0] + runs[1]);
            let squeezed = SQUEEZE + (1.0 - SQUEEZE) * led;
            0.5 / (squeezed * squeezed) - after * (1.0 / squeezed - 1.0)
        })
    }
}

fn place<T>(items: &mut Vec<Option<T>>, free: &mut Vec<u32>, item: T) -> u32 {
    if let Some(id) = free.pop() {
        items[id as usize] = Some(item);
        return id;
    }
    items.push(Some(item));
    items.len() as u32 - 1
}
