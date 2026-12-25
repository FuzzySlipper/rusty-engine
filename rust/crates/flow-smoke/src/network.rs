//! What the awake part of a place is made of: bodies of air and of solid, and
//! what joins them, wired seam by seam from what [`voxel_pockets`] reads.

use std::{collections::HashMap, ops::Range, sync::Arc};

use voxel_pockets::{Contact, Node, Opening, Pockets};

use crate::{
    cells::Cells,
    flood::Flood,
    wind::{apart, Outdoors},
    Thermal,
};

/// A link's end when it leads past the place's edge.
pub(crate) const OUTSIDE: u32 = u32::MAX;
/// No slot: of a solid that sleeps.
pub(crate) const NONE: u32 = u32::MAX;
/// The axis of a duct, which runs along none.
pub(crate) const DUCT: u8 = 3;

/// A body of air: a pocket of an awake cell, or all of the sleeping air that
/// is connected.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Air {
    pub volume: f64,
    /// What of it is not under water, and the middle of that, in metres from
    /// the place's corner.
    pub room: f64,
    pub middle: [f64; 3],
    pub state: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Awake,
    /// It stands, and is as good as clean and cool.
    Asleep,
    /// The same, and it reaches the open: it takes and gives any amount.
    Open,
}

/// A body of solid of one material in an awake cell.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Solid {
    /// Joules per kelvin.
    pub capacity: f64,
}

/// A way for air from `low` to `high`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Link {
    pub low: u32,
    pub high: u32,
    /// The pockets it joins, whatever slots they have; none past the edge.
    pub nodes: [Option<Node>; 2],
    pub axis: u8,
    pub area: f64,
    /// Metres between the middles it joins.
    pub length: f64,
    /// The height of its middle, and for a duct of each end.
    pub heights: [f64; 2],
    /// The cross-section of the air on either side, for what a narrow opening
    /// costs: `own` by the volume there, `sections` at least as wide as all
    /// the links on that side.
    pub own: [f64; 2],
    pub sections: [f64; 2],
    /// Metres a second a fan in it drives the air at.
    pub fan: Option<f64>,
    /// Which ends are out of doors, where there is weather.
    pub out: [bool; 2],
    /// Voxels between the middles of what it joins, along its axis.
    pub apart: f64,
    /// What the outside presses with from the first end to the second, as
    /// metres squared per second squared.
    pub push: f64,
    /// Metres a second the wind carries air through it at, where both ends are
    /// out of doors.
    pub drift: Option<f64>,
}

/// A way for heat between an air and a solid.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Skin {
    pub air: u32,
    pub solid: u32,
    pub pocket: Node,
    /// All of the surface they share, and what of it is not under water.
    pub whole: f64,
    pub area: f64,
    /// Square metres and kelvin per watt, from the surface to the solid's
    /// middle.
    pub resistance: f64,
}

/// A way for heat between two solids, in watts per kelvin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bridge {
    pub solids: [u32; 2],
    pub conductance: f64,
}

/// Things that keep their number until they are taken away. A number not in
/// use holds something that does nothing.
#[derive(Debug, Clone)]
pub(crate) struct Slots<T> {
    items: Vec<T>,
    free: Vec<u32>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            free: Vec::new(),
        }
    }
}

/// What a slot not in use holds.
pub(crate) trait Idle {
    const IDLE: Self;
}

impl Idle for Air {
    const IDLE: Self = Self {
        volume: 1.0,
        room: 1.0,
        middle: [0.0; 3],
        state: State::Awake,
    };
}

impl Idle for Solid {
    const IDLE: Self = Self { capacity: 1.0 };
}

impl Idle for Link {
    const IDLE: Self = Self {
        low: OUTSIDE,
        high: OUTSIDE,
        nodes: [None; 2],
        axis: 0,
        area: 0.0,
        length: 1.0,
        heights: [0.0; 2],
        own: [f64::INFINITY; 2],
        sections: [f64::INFINITY; 2],
        fan: None,
        out: [false; 2],
        apart: 1.0,
        push: 0.0,
        drift: None,
    };
}

impl Idle for Skin {
    const IDLE: Self = Self {
        air: 0,
        solid: 0,
        pocket: Node { cell: 0, index: 0 },
        whole: 0.0,
        area: 0.0,
        resistance: 1.0,
    };
}

impl Idle for Bridge {
    const IDLE: Self = Self {
        solids: [0; 2],
        conductance: 0.0,
    };
}

impl<T: Idle> Slots<T> {
    pub fn put(&mut self, item: T) -> u32 {
        match self.free.pop() {
            Some(slot) => {
                self.items[slot as usize] = item;
                slot
            }
            None => {
                self.items.push(item);
                self.items.len() as u32 - 1
            }
        }
    }

    pub fn take(&mut self, slot: u32) -> T {
        self.free.push(slot);
        std::mem::replace(&mut self.items[slot as usize], T::IDLE)
    }

    pub fn in_use(&self) -> usize {
        self.items.len() - self.free.len()
    }
}

impl<T> std::ops::Deref for Slots<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.items
    }
}

impl<T> std::ops::DerefMut for Slots<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.items
    }
}

/// Every node's slot, by cell and index.
#[derive(Debug, Clone, Default)]
pub struct Index {
    /// Each cell's first node, and one past the last cell's.
    first: Vec<u32>,
    slots: Vec<u32>,
}

impl Index {
    /// An index with room for as many nodes in each cell as `count` says,
    /// none of them with a slot.
    pub(crate) fn of(cells: usize, count: impl Fn(u32) -> usize) -> Self {
        let mut first = Vec::with_capacity(cells + 1);
        let mut nodes = 0;
        for cell in 0..cells as u32 {
            first.push(nodes);
            nodes += count(cell) as u32;
        }
        first.push(nodes);
        Self {
            first,
            slots: vec![NONE; nodes as usize],
        }
    }

    /// The same with as many nodes in the cells of `edited`, in order, as
    /// `count` says now, none of those with a slot.
    pub(crate) fn edited(&self, edited: &[u32], count: impl Fn(u32) -> usize) -> Self {
        let cells = self.first.len() - 1;
        let mut first = Vec::with_capacity(cells + 1);
        let mut slots = Vec::with_capacity(self.slots.len() + edited.len());
        let mut from = 0;
        for to in edited.iter().map(|cell| *cell as usize).chain([cells]) {
            let nodes = self.first[from] as usize..self.first[to] as usize;
            let moved = (slots.len() as u32).wrapping_sub(self.first[from]);
            first.extend(self.first[from..to].iter().map(|at| at.wrapping_add(moved)));
            slots.extend_from_slice(&self.slots[nodes]);
            first.push(slots.len() as u32);
            if to < cells {
                slots.resize(slots.len() + count(to as u32), NONE);
            }
            from = to + 1;
        }
        Self { first, slots }
    }

    pub fn is_empty(&self) -> bool {
        self.first.is_empty()
    }

    /// The slots of one cell's nodes.
    pub fn cell(&self, cell: u32) -> &[u32] {
        let [first, end] = [0, 1].map(|past| self.first[cell as usize + past] as usize);
        &self.slots[first..end]
    }

    pub(crate) fn cell_mut(&mut self, cell: u32) -> &mut [u32] {
        let [first, end] = [0, 1].map(|past| self.first[cell as usize + past] as usize);
        &mut self.slots[first..end]
    }

    /// A node's slot, if it has one.
    pub fn slot(&self, node: Node) -> Option<usize> {
        let slot = self.cell(node.cell)[usize::from(node.index)];
        (slot != NONE).then_some(slot as usize)
    }
}

/// What one seam was wired with.
#[derive(Debug, Clone, Default)]
struct Wired {
    links: Vec<u32>,
    skins: Vec<u32>,
    bridges: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Network {
    pub air: Slots<Air>,
    pub solid: Slots<Solid>,
    pub links: Slots<Link>,
    pub skins: Slots<Skin>,
    pub bridges: Slots<Bridge>,
    pub air_of: Arc<Index>,
    pub solid_of: Arc<Index>,
    pub flood: Flood,
    wired: HashMap<u32, Wired>,
    /// Links that were put in since it was last settled, and the ends of those
    /// that were taken out.
    fresh: Vec<u32>,
    loose: Vec<u32>,
    /// Sleeping air that no link was wired again at has another slot.
    pub parted: bool,
    /// Each air's links, in order: where they begin in `around`, and how many
    /// they are.
    of: Vec<[u32; 2]>,
    pub around: Vec<u32>,
}

impl Network {
    /// Where an air's links are in [`Self::around`].
    pub fn at(&self, air: usize) -> Range<usize> {
        let [first, count] = self
            .of
            .get(air)
            .map_or([0; 2], |of| of.map(|at| at as usize));
        first..first + count
    }

    pub fn join(&mut self, link: Link) -> u32 {
        let slot = self.links.put(link);
        self.fresh.push(slot);
        slot
    }

    pub fn part(&mut self, slot: u32) -> Link {
        let link = self.links.take(slot);
        self.loose.extend([link.low, link.high]);
        link
    }

    fn end(&self, node: Option<Node>) -> u32 {
        node.and_then(|node| self.air_of.slot(node))
            .map_or(OUTSIDE, |slot| slot as u32)
    }

    /// Takes a seam's links and all else out, and gives its links by slot.
    pub fn unwire(&mut self, seam: u32) -> Vec<(u32, Link)> {
        let Some(wired) = self.wired.remove(&seam) else {
            return Vec::new();
        };
        for skin in wired.skins {
            self.skins.take(skin);
        }
        for bridge in wired.bridges {
            self.bridges.take(bridge);
        }
        let links = wired.links.into_iter();
        links.map(|slot| (slot, self.part(slot))).collect()
    }

    /// Joins what meets in a seam of a cell that is `awake`, and the ways from
    /// shelter into the weather if there is any. `edge` is a voxel's, in
    /// metres.
    pub fn wire(
        &mut self,
        pockets: &Pockets,
        seam: u32,
        materials: &[Thermal],
        edge: f64,
        awake: &Cells,
        outdoors: Option<&Outdoors>,
    ) {
        let mut wired = Wired::default();
        for link in self.ways(pockets, seam, edge, awake, outdoors) {
            wired.links.push(self.join(link));
        }
        for contact in pockets.contacts_in(seam) {
            self.touch(pockets, contact, materials, edge, &mut wired);
        }
        if !(wired.links.is_empty() && wired.skins.is_empty() && wired.bridges.is_empty()) {
            self.wired.insert(seam, wired);
        }
    }

    /// The links of a seam as they are now.
    fn ways(
        &self,
        pockets: &Pockets,
        seam: u32,
        edge: f64,
        awake: &Cells,
        outdoors: Option<&Outdoors>,
    ) -> Vec<Link> {
        let mut links = Vec::new();
        let wakes = |node: Option<Node>| node.is_some_and(|node| awake.has(node.cell));
        for opening in pockets.openings_in(seam) {
            let leads_out = || {
                outdoors.is_some_and(|outdoors| {
                    let [low, high] = outdoors.sides(pockets, [opening.low, opening.high]);
                    low != high
                })
            };
            if wakes(opening.low) || wakes(opening.high) || leads_out() {
                self.open(pockets, opening, edge, awake, &mut links);
            }
        }
        links
    }

    /// Measures again what a seam was wired with, after water rose or fell in
    /// a cell beside it.
    pub fn measure(
        &mut self,
        pockets: &Pockets,
        seam: u32,
        edge: f64,
        awake: &Cells,
        outdoors: Option<&Outdoors>,
    ) {
        if !self.wired.contains_key(&seam) {
            return;
        }
        let ways = self.ways(pockets, seam, edge, awake, outdoors);
        let wired = &self.wired[&seam];
        for (slot, way) in wired.links.iter().zip(ways) {
            let link = &mut self.links.items[*slot as usize];
            (link.area, link.length, link.heights) = (way.area, way.length, way.heights);
            (link.own, link.sections) = (way.own, way.sections);
            self.fresh.push(*slot);
        }
        for skin in &wired.skins {
            let skin = &mut self.skins.items[*skin as usize];
            skin.area = skin.whole * (1.0 - self.flood.share(skin.pocket));
        }
    }

    /// The slots of a seam's links.
    pub fn links_in(&self, seam: u32) -> &[u32] {
        self.wired.get(&seam).map_or(&[], |wired| &wired.links)
    }

    /// The links of an opening. One under water is none, but it is there.
    fn open(
        &self,
        pockets: &Pockets,
        opening: &Opening,
        edge: f64,
        awake: &Cells,
        links: &mut Vec<Link>,
    ) {
        let axis = usize::from(opening.axis);
        let cell_edge = pockets.side() as f64 * edge;
        let plane = f64::from(opening.plane) * edge;
        let nodes = [opening.low, opening.high];
        let ends = nodes.map(|node| self.end(node));
        // To the middle of a pocket, or half a cell on where it is not known.
        let near = nodes.map(|node| node.filter(|node| awake.has(node.cell)));
        let reaches = [0, 1].map(|side| match near[side] {
            Some(_) => {
                let middle = self.air[ends[side] as usize].middle[axis];
                (middle - plane).abs().max(edge * 0.5)
            }
            None => cell_edge * 0.5,
        });
        let between = apart(pockets, opening);
        let mut join = |area: f64, height: f64| {
            let sections = [0, 1].map(|side| match near[side] {
                Some(_) => {
                    let room = self.air[ends[side] as usize].room;
                    (room / (2.0 * reaches[side])).max(area)
                }
                None => f64::INFINITY,
            });
            links.push(Link {
                low: ends[0],
                high: ends[1],
                nodes,
                axis: opening.axis,
                area,
                length: reaches[0] + reaches[1],
                heights: [height; 2],
                own: sections,
                sections,
                fan: None,
                out: [false; 2],
                apart: between,
                push: 0.0,
                drift: None,
            });
        };
        let face = edge * edge;
        // How high water stands on either side, from the cell's floor.
        let levels = nodes.map(|node| {
            let node = node?;
            let pocket = &pockets.pockets(node.cell)[usize::from(node.index)];
            Some(self.flood.dry(pocket, node)?.level)
        });
        let full = || {
            let mut nodes = nodes.into_iter().flatten();
            nodes.any(|node| self.flood.is_full(node))
        };
        let wet = levels != [None; 2];
        if axis == 1 {
            // Water that stands on the plane from above falls through.
            let below = levels[0].zip(opening.low).is_some_and(|(level, low)| {
                let floor = (pockets.cell_place(low.cell)[1] * pockets.side()) as f64;
                floor + level >= f64::from(opening.plane)
            });
            let area = if wet && (below || full()) {
                0.0
            } else {
                f64::from(opening.area) * face
            };
            join(area, plane);
            return;
        }
        // The lower and the upper half of a side opening are two links, so
        // warm air can leave over cool air that enters.
        let inner = opening.low.or(opening.high).expect("a pocket");
        let floor = pockets.cell_place(inner.cell)[1] as f64 * cell_edge;
        let square = f64::from(opening.area) / f64::from(opening.faces);
        let layers = &opening.by_layer[..pockets.side()];
        let dry = halves(layers, 0.0);
        if !wet {
            for (faces, middle) in dry {
                join(faces * square * face, floor + middle * edge);
            }
            return;
        }
        let level = levels.into_iter().flatten().fold(0.0, f64::max);
        // Its topmost layer is open until that is covered: what is pressed out
        // from under a ceiling goes by more than a slit.
        let top = layers.iter().rposition(|faces| *faces > 0).unwrap_or(0) as f64;
        let over = match full() || level >= top + 1.0 {
            true => Vec::new(),
            false => halves(layers, level.min(top)),
        };
        for (half, (_, middle)) in dry.into_iter().enumerate() {
            let (faces, middle) = over.get(half).copied().unwrap_or((0.0, middle));
            join(faces * square * face, floor + middle * edge);
        }
    }

    fn touch(
        &mut self,
        pockets: &Pockets,
        contact: &Contact,
        materials: &[Thermal],
        edge: f64,
        wired: &mut Wired,
    ) {
        // Heat goes nowhere in solid that sleeps.
        let Some(solid) = self.solid_of.slot(contact.part) else {
            return;
        };
        let conductivity = |part: Node| {
            let part = &pockets.parts(part.cell)[usize::from(part.index)];
            materials[usize::from(part.material)].conductivity
        };
        let area = f64::from(contact.faces) * edge * edge;
        let into = f64::from(contact.part_depth) * edge / conductivity(contact.part);
        if !contact.other_is_part {
            wired.skins.push(self.skins.put(Skin {
                air: self.end(Some(contact.other)),
                solid: solid as u32,
                pocket: contact.other,
                whole: area,
                area: area * (1.0 - self.flood.share(contact.other)),
                resistance: into,
            }));
            return;
        }
        let Some(other) = self.solid_of.slot(contact.other) else {
            return;
        };
        let beyond = f64::from(contact.other_depth) * edge / conductivity(contact.other);
        wired.bridges.push(self.bridges.put(Bridge {
            solids: [solid as u32, other as u32],
            conductance: area / (into + beyond),
        }));
    }

    /// After the wiring changed: makes each air as wide as all the links on one
    /// side of it, and lists each air's links. What the wind does to a link
    /// follows from where its ends are.
    pub fn settle(&mut self, pockets: &Pockets, outdoors: Option<&mut Outdoors>) {
        let fresh = std::mem::take(&mut self.fresh);
        if let Some(outdoors) = outdoors {
            if outdoors.settle(pockets) {
                let all: Vec<u32> = (0..self.links.items.len() as u32).collect();
                self.blow(pockets, outdoors, &all);
            } else {
                self.blow(pockets, outdoors, &fresh);
            }
        }
        let parted = std::mem::take(&mut self.parted);
        if parted {
            self.point_anew();
        }
        self.list(fresh, parted);
    }
}

impl Network {
    /// Lists the links of the airs that some came to or went from, or of all
    /// of them, and measures those links again.
    fn list(&mut self, fresh: Vec<u32>, all: bool) {
        let loose = std::mem::take(&mut self.loose);
        self.of.resize(self.air.len(), [0; 2]);
        // What lists were moved from is left empty till that is most of it.
        if all || self.around.len() > 4 * self.links.len() {
            let all = 0..self.links.len() as u32;
            let mut ends = self.ends(all);
            ends.sort_unstable();
            ends.dedup();
            self.around.clear();
            self.of.fill([0; 2]);
            for links in ends.chunk_by(|one, next| one.0 == next.0) {
                self.write(links[0].0, links.iter().map(|end| end.1).collect());
            }
            return;
        }
        let mut ends = self.ends(fresh.into_iter());
        let mut airs: Vec<u32> = loose.into_iter().filter(|end| *end != OUTSIDE).collect();
        airs.extend(ends.iter().map(|end| end.0));
        airs.sort_unstable();
        airs.dedup();
        for air in &airs {
            let old = self.around[self.at(*air as usize)].iter();
            let stays = |link: &&u32| {
                let link = &self.links[**link as usize];
                link.low == *air || link.high == *air
            };
            ends.extend(old.filter(stays).map(|link| (*air, *link)));
        }
        ends.sort_unstable();
        ends.dedup();
        for air in airs {
            let from = ends.partition_point(|end| end.0 < air);
            let links = ends[from..].iter().take_while(|end| end.0 == air);
            self.write(air, links.map(|end| end.1).collect());
        }
    }

    /// The airs that some links end in, each with its link.
    fn ends(&self, links: impl Iterator<Item = u32>) -> Vec<(u32, u32)> {
        let ends = links.flat_map(|index| {
            let link = &self.links[index as usize];
            [(link.low, index), (link.high, index)]
        });
        ends.filter(|(air, _)| *air != OUTSIDE).collect()
    }

    fn write(&mut self, air: u32, links: Vec<u32>) {
        let [first, count] = &mut self.of[air as usize];
        if links.len() > *count as usize {
            *first = self.around.len() as u32;
            self.around.extend(&links);
        } else {
            self.around[*first as usize..][..links.len()].copy_from_slice(&links);
        }
        *count = links.len() as u32;
        // An air is as wide as all the links on one side of it.
        let mut open = [[0.0; 2]; 4];
        for link in &links {
            let link = &self.links.items[*link as usize];
            for (side, end) in [link.high, link.low].into_iter().enumerate() {
                if end == air {
                    open[usize::from(link.axis)][side] += link.area;
                }
            }
        }
        for link in &links {
            let link = &mut self.links.items[*link as usize];
            for (side, end) in [link.high, link.low].into_iter().enumerate() {
                if end == air {
                    let all = open[usize::from(link.axis)][side];
                    link.sections[1 - side] = link.own[1 - side].max(all);
                }
            }
        }
    }

    fn point_anew(&mut self) {
        for index in 0..self.links.items.len() {
            let nodes = self.links.items[index].nodes;
            for (side, node) in nodes.into_iter().enumerate() {
                if node.is_some() {
                    let end = self.end(node);
                    let link = &mut self.links.items[index];
                    *[&mut link.low, &mut link.high][side] = end;
                }
            }
        }
        for index in 0..self.skins.items.len() {
            if self.skins.items[index].whole > 0.0 {
                self.skins.items[index].air = self.end(Some(self.skins.items[index].pocket));
            }
        }
    }

    /// What the wind does to some of the links.
    fn blow(&mut self, pockets: &Pockets, outdoors: &mut Outdoors, links: &[u32]) {
        let mut streams = false;
        for link in links {
            let link = &mut self.links.items[*link as usize];
            if link.area == 0.0 || link.axis == DUCT {
                continue;
            }
            link.out = outdoors.sides(pockets, link.nodes);
            let mut way = [0.0; 3];
            way[usize::from(link.axis)] = 1.0;
            link.drift = None;
            link.push = outdoors.press(link.out, way, link.heights);
            if link.out == [true; 2] {
                link.drift = Some(0.0);
                streams = true;
            }
        }
        if !streams {
            return;
        }
        outdoors.flow(pockets);
        for link in links {
            let link = &mut self.links.items[*link as usize];
            if let Some(drift) = &mut link.drift {
                *drift = outdoors.drift(link.nodes, usize::from(link.axis), link.apart);
            }
        }
    }
}

/// A side opening's lower and upper half by area: the faces and the middle
/// height of each in voxels, or one when it is a single layer. What is not
/// `over` a height is left out.
fn halves(by_layer: &[u16], over: f64) -> Vec<(f64, f64)> {
    // How much of each layer is.
    let part = |layer: usize| (layer as f64 + 1.0 - over).clamp(0.0, 1.0);
    let areas = (by_layer.iter().enumerate()).map(|(at, layer)| f64::from(*layer) * part(at));
    let half = areas.fold(0.0, |sum, area| sum + area) * 0.5;
    let layers = by_layer.iter().filter(|layer| **layer > 0).count();
    let mut found = [[0.0_f64; 2]; 2];
    let mut below = 0.0;
    for (layer, area) in by_layer.iter().enumerate() {
        let part = part(layer);
        let area = f64::from(*area) * part;
        let height = (layer as f64).max(over);
        let lower = if layers < 2 {
            area
        } else {
            (half - below).clamp(0.0, area)
        };
        let split = if area > 0.0 { lower / area } else { 0.0 };
        found[0][0] += lower;
        found[0][1] += lower * (height + split * 0.5 * part);
        found[1][0] += area - lower;
        found[1][1] += (area - lower) * (height + split * part + (1.0 - split) * 0.5 * part);
        below += area;
    }
    found
        .into_iter()
        .filter(|[area, _]| *area > 0.0)
        .map(|[area, moment]| (area, moment / area))
        .collect()
}
