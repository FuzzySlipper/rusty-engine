//! Wiring a place anew where it changed: which of its cells are awake, what
//! air and what solid there is, and where what either held is now.
//!
//! All of it goes by what changed: a wall that burns through a voxel at a time
//! has a place of any size arranged many times a second.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use voxel_pockets::{Change, Node, Pocket, Pockets};

use crate::{
    asleep::{ways, Body, Front, Joining},
    cells::Cells,
    network::{Air, Idle, Index, Link, Solid, State, NONE},
    Smoke,
};

/// What is wired again beside what woke, went to sleep or was edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Again<'a> {
    /// These cells.
    Also(&'a [u32]),
    /// All that is awake, for what its solid is made of.
    Awake,
    All,
}

/// What a body of air held before.
#[derive(Debug, Clone, Copy)]
struct Held {
    volume: f64,
    air: f64,
    smoke: f64,
    heat: f64,
    burnt: f64,
    steam: f64,
    pressure: f64,
    /// It is still there, and has what it does not give away.
    stays: bool,
}

/// What is given by a body of air to another, or to none, as shares of all it
/// held. In order: what is added up must come to the same in every run.
type Gives = BTreeMap<(u32, Option<u32>), f64>;

/// Where most of each old pocket went, and how many voxels of it.
type Renamed = HashMap<Node, (Node, u32)>;

fn nodes(pockets: &Pockets, cell: u32) -> impl Iterator<Item = Node> {
    (0..pockets.pockets(cell).len() as u16).map(move |index| Node { cell, index })
}

impl Smoke {
    /// Wires the place for the cells `awake`, after an edit from `was` to `is`
    /// if there was one, and moves what the air and the solid held to where
    /// it is now.
    pub(crate) fn arrange(
        &mut self,
        was: &Pockets,
        is: &Pockets,
        change: &Change,
        awake: Cells,
        again: Again,
    ) {
        let cells = is.cell_count();
        let first = self.network.air_of.is_empty();
        if first && awake.is_empty() {
            return;
        }
        let edited = |cell: u32| change.cells.binary_search(&cell).is_ok();
        let mut touched = Cells::none(is);
        touched.extend(awake.iter().filter(|cell| !self.awake.has(*cell)));
        touched.extend(self.awake.iter().filter(|cell| !awake.has(*cell)));
        touched.extend(change.cells.iter().copied());
        match again {
            Again::Also(cells) => touched.extend(cells.iter().copied()),
            Again::Awake => {}
            Again::All => touched.extend(0..cells as u32),
        }
        let rewired = (again == Again::Awake).then(|| awake.iter());
        let mut seams: Vec<u32> = (touched.iter())
            .chain(rewired.into_iter().flatten())
            .flat_map(|cell| is.seams_of(cell))
            .collect();
        seams.sort_unstable();
        seams.dedup();
        if first && self.outdoors.is_some() {
            // Ways from shelter into the weather are wired wherever they are.
            seams = (0..is.seam_count() as u32).collect();
        }

        // What is taken out: links with their speeds, and the air and the
        // solid of what was touched.
        let mut gone: Vec<(Link, f64)> = Vec::new();
        for seam in &seams {
            for (slot, link) in self.network.unwire(*seam) {
                let speed = std::mem::take(&mut self.transport.speed[slot as usize]);
                gone.push((link, speed));
            }
        }
        let old_air = self.network.air_of.clone();
        let mut held: HashMap<u32, Held> = HashMap::new();
        let mut heats: HashMap<u32, Vec<f64>> = HashMap::new();
        for cell in touched.iter() {
            if self.awake.has(cell) {
                for &slot in old_air.cell(cell) {
                    held.insert(slot, self.take_air(slot));
                }
                let slots = self.network.solid_of.cell(cell).to_vec();
                let taken = slots.into_iter().map(|slot| {
                    self.network.solid.take(slot);
                    std::mem::take(&mut self.transport.solid_heat[slot as usize])
                });
                heats.insert(cell, taken.collect());
                continue;
            }
            if !first {
                for node in nodes(was, cell) {
                    let slot = old_air.slot(node).expect("all air has a slot") as u32;
                    held.entry(slot).or_insert_with(|| self.holds(slot));
                    let body = self.asleep.get_mut(&slot).expect("sleeping air");
                    body.take(Body::of(was, node));
                }
            }
            if let Some(resting) = self.resting.get(&cell) {
                heats.insert(cell, resting.to_vec());
            }
        }

        // The new slots.
        let count_air = |cell: u32| is.pockets(cell).len();
        let count_solid = |cell: u32| is.parts(cell).len();
        let (mut air_of, mut solid_of) = if first {
            (Index::of(cells, count_air), Index::of(cells, count_solid))
        } else {
            (
                old_air.edited(&change.cells, count_air),
                (self.network.solid_of).edited(&change.cells, count_solid),
            )
        };
        for cell in touched.iter() {
            air_of.cell_mut(cell).fill(NONE);
            solid_of.cell_mut(cell).fill(NONE);
        }
        for cell in touched.iter().filter(|cell| awake.has(*cell)) {
            for (index, pocket) in is.pockets(cell).iter().enumerate() {
                let index = index as u16;
                let slot = self.put_air(self.air_in(pocket, Node { cell, index }), first);
                air_of.cell_mut(cell)[usize::from(index)] = slot;
            }
        }
        let parted = self.join(is, &touched, &awake, &mut air_of, &mut held);

        self.network.parted |= !parted.is_empty();

        // Where the air of each old pocket goes.
        let volume = |voxels: u64| voxels as f64 * self.edge.powi(3);
        let mut gives: Gives = BTreeMap::new();
        for ((from, to), voxels) in parted {
            let part = volume(voxels) / held[&from].volume;
            *gives.entry((from, Some(to))).or_default() += part;
        }
        let mut renamed: Renamed = HashMap::new();
        if !first {
            let mut give = |from: Node, to: Option<Node>, share: f64| {
                let slot = old_air.slot(from).expect("all air has a slot") as u32;
                let voxels = was.pockets(from.cell)[usize::from(from.index)].voxels;
                let part = share * volume(voxels.into()) / held[&slot].volume;
                let to = to.map(|to| air_of.slot(to).expect("all air has a slot") as u32);
                *gives.entry((slot, to)).or_default() += part;
            };
            // Air pressed out of voxels that were filled goes to what is left
            // of its pocket.
            let mut left: HashMap<Node, u32> = HashMap::new();
            for moved in &change.pockets {
                if let (Some(from), Some(_)) = (moved.from, moved.to) {
                    *left.entry(from).or_default() += moved.voxels;
                }
            }
            for moved in &change.pockets {
                let Some(from) = moved.from else { continue };
                match (moved.to, left.get(&from)) {
                    (Some(_), Some(left)) => {
                        give(from, moved.to, f64::from(moved.voxels) / f64::from(*left));
                    }
                    (None, None) => give(from, None, 1.0),
                    _ => {}
                }
                if let Some(to) = moved.to {
                    let most = renamed.entry(from).or_insert((to, moved.voxels));
                    if most.1 < moved.voxels {
                        *most = (to, moved.voxels);
                    }
                }
            }
            for cell in touched.iter().filter(|cell| !edited(*cell)) {
                for node in nodes(is, cell) {
                    give(node, Some(node), 1.0);
                }
            }
        }
        let now = |node: Node| match edited(node.cell) {
            true => renamed.get(&node).map(|(to, _)| *to),
            false => Some(node),
        };
        self.hand_on(gives, &held, |from| {
            // The whole pocket was filled: what was there is pushed through
            // its openings to the air beyond, wherever that is now.
            (gone.iter())
                .filter_map(|(link, _)| {
                    let to = match (link.low == from, link.high == from) {
                        (true, false) => link.nodes[1]?,
                        (false, true) => link.nodes[0]?,
                        _ => return None,
                    };
                    // One under water is no way.
                    (link.area > 0.0).then_some((air_of.slot(now(to)?)?, link.area))
                })
                .collect()
        });
        self.measure_asleep(first);
        for cell in touched.iter().filter(|cell| awake.has(*cell)) {
            // It was handed on as if there were no water.
            for slot in air_of.cell(cell) {
                let Air { volume, room, .. } = self.network.air[*slot as usize];
                if room != volume {
                    self.transport.air[*slot as usize] *= room / volume;
                }
            }
        }

        self.lay_solid(was, is, change, &touched, &awake, heats, &mut solid_of);
        if again == Again::Awake {
            for cell in awake.iter().filter(|cell| !touched.has(*cell)) {
                for (index, part) in is.parts(cell).iter().enumerate() {
                    let slot = solid_of.cell(cell)[index] as usize;
                    self.network.solid[slot] = self.solid(part.voxels, part.material);
                }
            }
        }

        self.network.air_of = Arc::new(air_of);
        self.network.solid_of = Arc::new(solid_of);
        self.awake = awake;
        for seam in &seams {
            self.network.wire(
                is,
                *seam,
                &self.materials,
                self.edge,
                &self.awake,
                self.outdoors.as_ref(),
            );
        }
        self.transport.fit(&self.network);
        // The air's motion holds wherever the same two airs still meet.
        let mut speeds: HashMap<_, Vec<(f64, f64)>> = HashMap::new();
        for (link, speed) in gone {
            let nodes = link.nodes.map(|node| node.and_then(now));
            let was = speeds.entry((nodes, link.axis)).or_default();
            was.push((link.heights[0], speed));
        }
        let mut new = Vec::new();
        for seam in &seams {
            for &slot in self.network.links_in(*seam) {
                let link = &self.network.links[slot as usize];
                let was = speeds.get(&(link.nodes, link.axis)).into_iter().flatten();
                let height = link.heights[0];
                let nearest =
                    was.min_by(|a, b| (a.0 - height).abs().total_cmp(&(b.0 - height).abs()));
                match nearest {
                    Some((_, speed)) => self.transport.speed[slot as usize] = *speed,
                    None => new.push(slot as usize),
                }
            }
        }
        self.connect(is);
        // Air that wakes out of doors was going with the wind already.
        for slot in new {
            self.transport.speed[slot] = self.network.links[slot].drift.unwrap_or(0.0);
        }
    }

    /// Gives the sleeping air of what was touched the slots of the bodies it
    /// is in now, and the bodies that were parted or joined by it theirs. What
    /// it says is how many voxels that were not touched went from one body to
    /// another.
    fn join(
        &mut self,
        pockets: &Pockets,
        touched: &Cells,
        awake: &Cells,
        air_of: &mut Index,
        held: &mut HashMap<u32, Held>,
    ) -> BTreeMap<(u32, u32), u64> {
        let first = self.network.air_of.is_empty();
        let all = first.then(|| 0..pockets.cell_count() as u32);
        let about = (!first).then(|| touched.iter());
        let outdoors = self.outdoors.as_ref();
        let (out, loose): (Vec<Node>, Vec<Node>) = (all.into_iter().flatten())
            .chain(about.into_iter().flatten())
            .filter(|cell| !awake.has(*cell))
            .flat_map(|cell| nodes(pockets, cell))
            .partition(|node| outdoors.is_some_and(|all| all.holds(pockets, *node)));
        let beside = (touched.iter())
            .filter(|cell| !first && !self.awake.has(*cell))
            .flat_map(|cell| ways(pockets, cell))
            .filter_map(|(_, beyond)| beyond)
            .filter(|cell| !awake.has(*cell) && !touched.has(*cell))
            .flat_map(|cell| nodes(pockets, cell));
        let fronts = Joining::new(pockets, awake, outdoors, air_of).find(loose, beside);

        if !out.is_empty() {
            let known = self.asleep.iter().find(|(_, body)| body.outdoors);
            let known = known.map(|(slot, _)| *slot);
            let slot = known.unwrap_or_else(|| self.new_body(true));
            for node in out {
                air_of.cell_mut(node.cell)[usize::from(node.index)] = slot;
                let body = self.asleep.get_mut(&slot).expect("a body");
                body.add(Body::of(pockets, node));
            }
        }
        let mut kept: BTreeSet<u32> = fronts.iter().filter_map(Front::goes_on).collect();
        let mut parted = BTreeMap::new();
        for front in fronts.iter().filter(|front| !front.nodes.is_empty()) {
            let slot = front.goes_on().unwrap_or_else(|| {
                // All of it was found: it is the body that most of it was.
                let mut were: BTreeMap<u32, u64> = BTreeMap::new();
                for node in &front.nodes {
                    let slot = air_of.cell(node.cell)[usize::from(node.index)];
                    if slot != NONE && !kept.contains(&slot) {
                        *were.entry(slot).or_default() += Body::of(pockets, *node).voxels;
                    }
                }
                let most =
                    (were.into_iter()).max_by_key(|(slot, voxels)| (*voxels, Reverse(*slot)));
                most.map_or_else(|| self.new_body(false), |(slot, _)| slot)
            });
            kept.insert(slot);
            for node in &front.nodes {
                let at = &mut air_of.cell_mut(node.cell)[usize::from(node.index)];
                let was = std::mem::replace(at, slot);
                if was == slot {
                    continue;
                }
                let size = Body::of(pockets, *node);
                if was != NONE {
                    held.entry(was).or_insert_with(|| self.holds(was));
                    self.asleep.get_mut(&was).expect("a body").take(size);
                    *parted.entry((was, slot)).or_default() += size.voxels;
                }
                self.asleep.get_mut(&slot).expect("a body").add(size);
            }
        }
        parted
    }

    fn new_body(&mut self, outdoors: bool) -> u32 {
        let slot = self.put_air(Air::IDLE, false);
        let body = Body {
            outdoors,
            ..Body::default()
        };
        self.asleep.insert(slot, body);
        slot
    }

    /// Moves what bodies of air held. `beyond` gives the air that one opened
    /// on, by its slot and the area of the way there.
    fn hand_on(
        &mut self,
        gives: Gives,
        held: &HashMap<u32, Held>,
        beyond: impl Fn(u32) -> Vec<(usize, f64)>,
    ) {
        let transport = &mut self.transport;
        for ((from, to), part) in gives {
            let held = held[&from];
            if held.stays && to == Some(from) {
                continue;
            }
            let [air, smoke, heat, burnt, steam] =
                [held.air, held.smoke, held.heat, held.burnt, held.steam].map(|all| all * part);
            let mut add = |to: usize, share: f64| {
                transport.air[to] += air * share;
                transport.smoke[to] += smoke * share;
                transport.heat[to] += heat * share;
                transport.burnt[to] += burnt * share;
                transport.steam[to] += steam * share;
            };
            if held.stays {
                add(from as usize, -1.0);
            }
            if let Some(to) = to {
                add(to as usize, 1.0);
                if part > 0.5 {
                    transport.pressure[to as usize] = held.pressure;
                }
                continue;
            }
            let beyond = beyond(from);
            let area: f64 = beyond.iter().map(|(_, area)| area).sum();
            for (to, opening) in &beyond {
                add(*to, opening / area);
            }
            if beyond.is_empty() {
                transport.accounts.smoke.removed += smoke;
                transport.accounts.heat.removed += heat;
                transport.accounts.burnt.removed += burnt;
                transport.accounts.steam.removed += steam;
            }
        }
    }

    /// After the sleeping bodies changed: how large each is now and whether it
    /// is open. One that nothing is left of gives up its slot.
    fn measure_asleep(&mut self, full: bool) {
        let mut empty = Vec::new();
        for (slot, body) in &self.asleep {
            if body.voxels == 0 {
                empty.push(*slot);
                continue;
            }
            // Shelter that the weather comes into has a way there of its own.
            let open = body.outdoors || (self.outdoors.is_none() && body.ways_out > 0);
            let volume = body.voxels as f64 * self.edge.powi(3);
            self.network.air[*slot as usize] = Air {
                volume,
                room: volume,
                state: if open { State::Open } else { State::Asleep },
                ..Air::IDLE
            };
            if open || full {
                self.transport.air[*slot as usize] = volume;
            }
        }
        for slot in empty {
            self.asleep.remove(&slot);
            self.take_air(slot);
        }
    }

    /// Lays the solid of what was touched. It keeps its heat where it stays,
    /// and takes it along where it goes.
    #[allow(clippy::too_many_arguments)]
    fn lay_solid(
        &mut self,
        was: &Pockets,
        is: &Pockets,
        change: &Change,
        touched: &Cells,
        awake: &Cells,
        heats: HashMap<u32, Vec<f64>>,
        solid_of: &mut Index,
    ) {
        let mut warm: HashMap<u32, Vec<f64>> = HashMap::new();
        for (cell, heats) in &heats {
            if change.cells.binary_search(cell).is_err() {
                warm.insert(*cell, heats.clone());
            }
        }
        for moved in &change.parts {
            let Some(from) = moved.from else { continue };
            let Some(heats) = heats.get(&from.cell) else {
                continue;
            };
            let whole = was.parts(from.cell)[usize::from(from.index)].voxels;
            let heat = heats[usize::from(from.index)] * f64::from(moved.voxels) / f64::from(whole);
            match moved.to {
                Some(to) => {
                    let parts = is.parts(to.cell).len();
                    let warm = warm.entry(to.cell).or_insert_with(|| vec![0.0; parts]);
                    warm[usize::from(to.index)] += heat;
                }
                None => self.transport.accounts.heat.removed += heat,
            }
        }
        for cell in touched.iter() {
            let heats = warm.remove(&cell);
            // A reader may have the list: it is another only if this is.
            let rests = (heats.as_ref())
                .filter(|heats| !awake.has(cell) && heats.iter().any(|heat| *heat != 0.0));
            if self.resting.get(&cell).map(|was| &**was) != rests.map(Vec::as_slice) {
                let resting = Arc::make_mut(&mut self.resting);
                match rests {
                    Some(heats) => resting.insert(cell, heats.as_slice().into()),
                    None => resting.remove(&cell),
                };
            }
            if !awake.has(cell) {
                continue;
            }
            for (index, part) in is.parts(cell).iter().enumerate() {
                let solid = self.solid(part.voxels, part.material);
                let slot = self.network.solid.put(solid);
                self.transport.fit(&self.network);
                self.transport.solid_heat[slot as usize] =
                    heats.as_ref().map_or(0.0, |heats| heats[index]);
                solid_of.cell_mut(cell)[index] = slot;
            }
        }
    }

    fn solid(&self, voxels: u32, material: u8) -> Solid {
        let volume = f64::from(voxels) * self.edge.powi(3);
        Solid {
            capacity: volume * self.materials[usize::from(material)].capacity,
        }
    }

    fn holds(&self, slot: u32) -> Held {
        let index = slot as usize;
        let transport = &self.transport;
        let Air { volume, room, .. } = self.network.air[index];
        let air = transport.air[index];
        Held {
            volume,
            // As much as it would be without water.
            air: if room == volume {
                air
            } else {
                air * volume / room
            },
            smoke: transport.smoke[index],
            heat: transport.heat[index],
            burnt: transport.burnt[index],
            steam: transport.steam[index],
            pressure: transport.pressure[index],
            stays: true,
        }
    }

    /// The air of a pocket that is awake.
    pub(crate) fn air_in(&self, pocket: &Pocket, node: Node) -> Air {
        let volume = f64::from(pocket.voxels) * self.edge.powi(3);
        let mut air = Air {
            volume,
            room: volume,
            middle: pocket.middle.map(|along| f64::from(along) * self.edge),
            state: State::Awake,
        };
        if let Some(dry) = self.network.flood.dry(pocket, node) {
            air.room = volume * dry.share;
            air.middle[1] = dry.middle * self.edge;
        }
        air
    }

    fn take_air(&mut self, slot: u32) -> Held {
        let held = self.holds(slot);
        let index = slot as usize;
        let transport = &mut self.transport;
        self.network.air.take(slot);
        transport.air[index] = 1.0;
        for all in [
            &mut transport.smoke,
            &mut transport.heat,
            &mut transport.burnt,
            &mut transport.steam,
            &mut transport.pressure,
        ] {
            all[index] = 0.0;
        }
        Held {
            stays: false,
            ..held
        }
    }

    /// A slot for air that holds nothing yet, or as much air as there is room
    /// for if it is `full`.
    fn put_air(&mut self, air: Air, full: bool) -> u32 {
        let slot = self.network.air.put(air);
        self.transport.fit(&self.network);
        self.transport.air[slot as usize] = if full { air.volume } else { 0.0 };
        slot
    }
}
