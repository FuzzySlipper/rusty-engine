//! Smoke and heat through a voxel place: bodies of air a cell or less in size
//! that trade what they hold by the openings between them, and with the solid
//! they touch.
//!
//! [`Smoke`] runs over the pockets [`voxel_pockets`] reads. Only cells where
//! something happens, and those next to them, are wired and stepped: the rest
//! of the place sleeps, its air standing as one body for each part of it that
//! is connected. An edit wires again what it touched. Nothing is lost in any
//! of this but what the [`Accounts`] name.
//!
//! Metres, seconds, kilograms, joules and kelvin over the outside; smoke in
//! grams. Nothing here says what heat or smoke does to anything.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use voxel_pockets::{Change, Node, Pockets};

mod cells;
mod drawn;
mod network;
mod readings;
mod sources;
#[cfg(test)]
mod tests;
mod transport;
mod wind;

use cells::Cells;
pub use drawn::Drawn;
use network::{Air, Index, Link, Network, Solid, State, DUCT, OUTSIDE};
pub use readings::{Reading, Readings, Room};
use sources::Reach;
pub use sources::{Shaft, Source};
pub use transport::{lift, Account, Accounts, AIR_CAPACITY, AMBIENT, BREATH, SURFACE};
use transport::{Feed, Transport};
use wind::Outdoors;
pub use wind::Weather;

/// Seconds of one step.
pub const STEP: f64 = 0.1;
/// Steps between two looks for cells to wake: air crosses less than a cell in
/// that time. Every so many looks, cells may go to sleep too.
const LOOK: u32 = 5;
const DOZE: u32 = 8 * LOOK;
/// What wakes a cell: grams a cubic metre that 10 m of take a fiftieth of the
/// light, and warmth over the outside in air and in solid. It sleeps again
/// below half of each.
const SEEN: f64 = 2e-4;
const FELT: f64 = 0.1;
const HOT: f64 = 5.0;

/// What a voxel of a material does with heat, as a whole: a sheet metal wall
/// drawn a voxel thick is mostly hollow, so it holds little heat and still
/// passes it straight through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thermal {
    /// Watts per metre and kelvin.
    pub conductivity: f64,
    /// Joules per cubic metre and kelvin.
    pub capacity: f64,
}

impl Thermal {
    pub const STONE: Self = Self {
        conductivity: 1.5,
        capacity: 2.0e6,
    };
}

/// The part of a cell's air that a blow moves on at a time, and the most times
/// it does.
const GOES: f64 = 0.5;
const BLOWS: f64 = 24.0;

/// Smoke or heat put into a place at once: a grenade, a burst pipe, or water
/// thrown on a fire where it is less than nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Puff {
    pub min: [usize; 3],
    pub max: [usize; 3],
    pub joules: f64,
    pub smoke: f64,
    /// Joules burnt in that air, which uses it up.
    pub burnt: f64,
}

/// Air that something else drives from one voxel to another, as a blast does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blow {
    /// None for the open air.
    pub from: Option<[usize; 3]>,
    pub to: Option<[usize; 3]>,
    /// Cubic metres; less than nothing goes the other way.
    pub room: f64,
}

#[derive(Debug, Clone)]
struct Fire {
    source: Source,
    reach: Reach,
}

/// Smoke on its way out of the place at one spot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leaving {
    /// In voxels.
    pub at: [f64; 3],
    /// Metres a second it goes through there at.
    pub velocity: [f64; 3],
    /// Grams a second.
    pub smoke: f64,
    /// Kelvin.
    pub warmth: f64,
}

#[derive(Debug, Clone, Copy)]
struct Duct {
    shaft: Shaft,
    link: Option<u32>,
}

/// The smoke and the heat of one place.
#[derive(Debug, Clone)]
pub struct Smoke {
    /// Metres along a voxel's side.
    edge: f64,
    /// By the material byte of a voxel.
    materials: Arc<Vec<Thermal>>,
    /// Seconds in which half the smoke settles, if it does.
    half_life: Option<f64>,
    network: Network,
    transport: Transport,
    awake: Cells,
    /// The slots of the sleeping air.
    asleep: Vec<u32>,
    /// The weather, once there was any.
    outdoors: Option<Outdoors>,
    /// Joules in the solid of sleeping cells that hold any, by part.
    resting: Arc<BTreeMap<u32, Vec<f64>>>,
    fires: BTreeMap<u64, Fire>,
    ducts: BTreeMap<u64, Duct>,
    feeds: Vec<Feed>,
    /// Sources or shafts are not as the network has them.
    moved: bool,
    owed: f64,
    steps: u32,
}

/// Which seams are wired again beside those of cells that woke, went to sleep
/// or were edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Again {
    Touched,
    /// Those of every awake cell.
    Awake,
    All,
}

/// What a body of air held when its slot was taken.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    volume: f64,
    air: f64,
    smoke: f64,
    heat: f64,
    burnt: f64,
    pressure: f64,
}

impl Smoke {
    /// `edge` is a voxel's, in metres.
    pub fn new(edge: f64) -> Self {
        Self {
            edge,
            materials: Arc::new(vec![Thermal::STONE; usize::from(u8::MAX) + 1]),
            half_life: None,
            network: Network::default(),
            transport: Transport::default(),
            awake: Cells::default(),
            asleep: Vec::new(),
            outdoors: None,
            resting: Arc::default(),
            fires: BTreeMap::new(),
            ducts: BTreeMap::new(),
            feeds: Vec::new(),
            moved: false,
            owed: 0.0,
            steps: 0,
        }
    }

    /// Seconds in which half the smoke settles on what it touches; none keeps
    /// it for good where it cannot get out.
    pub fn set_half_life(&mut self, seconds: Option<f64>) {
        self.half_life = seconds;
    }

    /// What voxels of a material do with heat. What is warm already keeps its
    /// heat.
    pub fn set_material(&mut self, pockets: &Pockets, material: u8, thermal: Thermal) {
        if self.materials[usize::from(material)] == thermal {
            return;
        }
        Arc::make_mut(&mut self.materials)[usize::from(material)] = thermal;
        let awake = self.awake.clone();
        self.arrange(pockets, pockets, &Change::default(), awake, Again::Awake);
    }

    /// Sets what is outside; until then it is still, and what is out of doors
    /// is no other than what is within. Air that nothing happens in is not
    /// moved by it: a place that rests goes on resting.
    pub fn set_weather(&mut self, pockets: &Pockets, weather: Weather) {
        match &mut self.outdoors {
            Some(outdoors) if outdoors.weather == weather => {}
            Some(outdoors) => {
                outdoors.weather = weather;
                self.moved = true;
            }
            None => {
                self.outdoors = Some(Outdoors::read(pockets, self.edge, weather));
                if !self.network.air_of.is_empty() {
                    let awake = self.awake.clone();
                    self.arrange(pockets, pockets, &Change::default(), awake, Again::All);
                }
            }
        }
    }

    /// Sets a source by the product's own number, or takes it away.
    pub fn set_source(&mut self, pockets: &Pockets, id: u64, source: Option<Source>) {
        self.moved = true;
        match source {
            Some(source) => {
                let source = Source {
                    min: source.min,
                    max: within(pockets, source.max),
                    ..source
                };
                let reach = source.reach(pockets);
                self.fires.insert(id, Fire { source, reach });
            }
            None => {
                self.fires.remove(&id);
            }
        }
    }

    /// Sets a shaft by the product's own number, or takes it away.
    pub fn set_shaft(&mut self, id: u64, shaft: Option<Shaft>) {
        self.moved = true;
        let link = self.ducts.remove(&id).and_then(|duct| duct.link);
        match (shaft, link) {
            (Some(shaft), link) => {
                self.ducts.insert(id, Duct { shaft, link });
            }
            (None, Some(link)) => {
                self.network.links.take(link);
                self.transport.speed[link as usize] = 0.0;
            }
            (None, None) => {}
        }
    }

    /// Puts smoke and heat into boxes of voxels at once.
    pub fn puff(&mut self, pockets: &Pockets, puffs: &[Puff]) {
        let mut into = Reach::default();
        for puff in puffs {
            let reach = Source {
                min: puff.min,
                max: within(pockets, puff.max),
                watts: puff.joules,
                smoke: puff.smoke,
                radiant: 0.0,
                burnt: puff.burnt,
            }
            .reach(pockets);
            into.airs.extend(reach.airs);
            into.solids.extend(reach.solids);
        }
        self.put(pockets, &into);
    }

    /// Puts joules, grams and joules burnt into bodies of air, and joules into
    /// solids, at once.
    pub fn give(
        &mut self,
        pockets: &Pockets,
        airs: Vec<(Node, [f64; 3])>,
        solids: Vec<(Node, f64)>,
    ) {
        self.put(pockets, &Reach { airs, solids });
    }

    /// Carries what is in the air along where something else drives it.
    pub fn blow(&mut self, pockets: &Pockets, blows: &[Blow]) {
        if self.awake.is_empty() {
            return;
        }
        // From one body of air to the next, whichever voxels of them it was.
        let mut ways: BTreeMap<[Option<Node>; 2], f64> = BTreeMap::new();
        for Blow { from, to, room } in blows {
            let ends = [from, to].map(|at| at.map(|at| pockets.pocket_at(at)));
            let (from, to) = match ends {
                [Some(None), _] | [_, Some(None)] => continue,
                [from, to] => (from.flatten(), to.flatten()),
            };
            if from < to {
                *ways.entry([from, to]).or_default() += room;
            } else if from > to {
                *ways.entry([to, from]).or_default() -= room;
            }
        }
        let ways: Vec<([Option<Node>; 2], f64)> = (ways.into_iter())
            .map(|([one, other], room)| match room < 0.0 {
                true => ([other, one], -room),
                false => ([one, other], room),
            })
            .collect();
        // It may come to all that is down the wind of where there is any.
        let mut down: BTreeMap<Node, Vec<Node>> = BTreeMap::new();
        for ([from, to], _) in &ways {
            if let (Some(from), Some(to)) = (from, to) {
                down.entry(*from).or_default().push(*to);
            }
        }
        let mut awake = self.awake.clone();
        let mut next: Vec<Node> = (down.keys().copied())
            .filter(|node| awake.has(node.cell))
            .collect();
        while let Some(node) = next.pop() {
            for to in down.remove(&node).unwrap_or_default() {
                awake.add(to.cell);
                next.push(to);
            }
        }
        if !awake.within(&self.awake) {
            self.arrange(pockets, pockets, &Change::default(), awake, Again::Touched);
        }
        let Transport {
            smoke,
            heat,
            burnt,
            accounts,
            ..
        } = &mut self.transport;
        let slot = |node: Option<Node>| node.and_then(|node| self.network.air_of.slot(node));
        let ways: Vec<(usize, Option<usize>, f64)> = (ways.into_iter())
            .filter_map(|([from, to], room)| Some((slot(from)?, slot(to), room)))
            .collect();
        let mut goes = vec![0.0; smoke.len()];
        for (from, _, room) in &ways {
            goes[*from] += room / self.network.air[*from].volume;
        }
        let most = goes.iter().fold(0.0_f64, |most, share| most.max(*share));
        let steps = (most / GOES).ceil().clamp(1.0, BLOWS);
        for _ in 0..steps as usize {
            let had = [smoke.clone(), heat.clone(), burnt.clone()];
            for (from, to, room) in &ways {
                let share = room / self.network.air[*from].volume / goes[*from].max(steps);
                let takes = had.each_ref().map(|had| had[*from] * share);
                for (amounts, takes) in [&mut *smoke, heat, burnt].into_iter().zip(takes) {
                    amounts[*from] -= takes;
                    if let Some(to) = to {
                        amounts[*to] += takes;
                    }
                }
                if to.is_none() {
                    accounts.smoke.vented += takes[0];
                    accounts.heat.vented += takes[1];
                    accounts.burnt.vented += takes[2];
                }
            }
        }
        self.moved = true;
    }

    /// Whether nothing happens: a run would find nothing to do.
    pub fn rests(&self, pockets: &Pockets) -> bool {
        self.awake.is_empty() && self.held_awake(pockets).is_empty()
    }

    /// Carries what is there over to the pockets after an edit of them.
    pub fn edit(&mut self, was: &Pockets, is: &Pockets, change: &Change) {
        for fire in self.fires.values_mut() {
            // Light finds its way anew however far the edit is; the air that
            // a source fills changes only with its own cells.
            let near = || is.cells_of(fire.source.min, fire.source.max);
            if fire.source.radiant != 0.0 || near().iter().any(|cell| change.cells.contains(cell)) {
                fire.reach = fire.source.reach(is);
            }
        }
        // Shelter that came or went elsewhere than in the cells edited, as
        // where a roof goes and the room under it is one no more.
        let moved = (self.outdoors.as_mut()).is_some_and(|outdoors| outdoors.edit(was, is, change));
        if self.network.air_of.is_empty() {
            return;
        }
        let again = if moved { Again::All } else { Again::Touched };
        self.arrange(was, is, change, self.awake.clone(), again);
    }

    /// Runs time, in whole steps, and says how many; what is less than one
    /// waits for the next.
    pub fn run(&mut self, pockets: &Pockets, seconds: f64) -> u32 {
        self.owed += seconds;
        let mut steps = 0;
        while self.owed >= STEP - 1e-9 {
            if self.rests(pockets) {
                self.owed = 0.0;
                break;
            }
            self.owed -= STEP;
            self.step(pockets);
            steps += 1;
        }
        steps
    }

    fn step(&mut self, pockets: &Pockets) {
        if self.moved || self.steps.is_multiple_of(LOOK) {
            self.stir(pockets);
        }
        if self.moved {
            self.connect(pockets);
        }
        self.transport.step(&self.network, &self.feeds, STEP);
        if self.outdoors.is_some() {
            self.transport.blow_away(&self.network, &self.asleep);
        }
        if let Some(half_life) = self.half_life {
            self.transport.thin(STEP, half_life);
        }
        self.steps += 1;
    }

    /// Cells that stay awake whatever is in them: those a source gives to, and
    /// the ends of a shaft with a fan in it.
    fn held_awake(&self, pockets: &Pockets) -> Cells {
        let mut cells = Cells::none(pockets);
        for fire in self.fires.values().filter(|fire| fire.source.gives()) {
            cells.extend(fire.reach.cells());
        }
        for Duct { shaft, .. } in self.ducts.values() {
            if shaft.fan.is_some_and(|speed| speed != 0.0) {
                let ends = self.ends(pockets, shaft).into_iter().flatten();
                cells.extend(ends.map(|node| node.cell));
            }
        }
        cells
    }

    /// Wakes the cells next to where something happens, and now and then puts
    /// those to sleep that nothing has happened in.
    fn stir(&mut self, pockets: &Pockets) {
        let mut busy = self.held_awake(pockets);
        let mut stays = busy.clone();
        for cell in self.awake.iter() {
            let happens = self.happens(cell);
            if happens >= 1.0 {
                busy.add(cell);
            }
            if happens >= 0.5 {
                stays.add(cell);
            }
        }
        if let Some(outdoors) = &self.outdoors {
            let ahead = STEP * f64::from(LOOK) / (pockets.side() as f64 * self.edge);
            let run = outdoors.weather.wind.map(|speed| speed * ahead);
            let carried = |cells: &mut Cells| {
                let from: Vec<u32> = (cells.iter())
                    .filter(|cell| {
                        let nodes = 0..pockets.pockets(*cell).len() as u16;
                        (nodes.map(|index| Node { cell: *cell, index }))
                            .any(|node| outdoors.holds(pockets, node))
                    })
                    .collect();
                cells.extend(downwind(pockets, from, run));
            };
            carried(&mut busy);
            carried(&mut stays);
        }
        busy.spread(pockets);
        stays.spread(pockets);
        if self.steps.is_multiple_of(DOZE) && !self.awake.within(&stays) {
            stays.extend(busy.iter());
            self.arrange(pockets, pockets, &Change::default(), stays, Again::Touched);
        } else if !busy.within(&self.awake) {
            busy.extend(self.awake.iter());
            self.arrange(pockets, pockets, &Change::default(), busy, Again::Touched);
        }
    }

    /// How much happens in an awake cell, as a share of what wakes one.
    fn happens(&self, cell: u32) -> f64 {
        let mut most = 0.0_f64;
        for &slot in self.network.air_of.cell(cell) {
            let slot = slot as usize;
            let density = self.transport.smoke[slot] / self.network.air[slot].volume;
            most = most
                .max(density / SEEN)
                .max(self.transport.warmth(slot).abs() / FELT);
        }
        for &slot in self.network.solid_of.cell(cell) {
            let slot = slot as usize;
            let warmth = self.transport.solid_heat[slot] / self.network.solid[slot].capacity;
            most = most.max(warmth.abs() / HOT);
        }
        most
    }

    /// Wakes what `into` reaches and gives it that. No smoke is taken that is
    /// not there.
    fn put(&mut self, pockets: &Pockets, into: &Reach) {
        let mut awake = Cells::none(pockets);
        awake.extend(into.cells());
        if !awake.within(&self.awake) {
            awake.extend(self.awake.iter());
            self.arrange(pockets, pockets, &Change::default(), awake, Again::Touched);
        }
        let feed = self.feed(into);
        let accounts = &mut self.transport.accounts;
        for (air, [joules, grams, burnt]) in feed.airs {
            let smoke = &mut self.transport.smoke[air as usize];
            let grams = grams.max(-*smoke);
            *smoke += grams;
            self.transport.heat[air as usize] += joules;
            self.transport.burnt[air as usize] += burnt;
            accounts.smoke.added += grams;
            accounts.heat.added += joules;
            accounts.burnt.added += burnt;
        }
        for (solid, joules) in feed.solids {
            self.transport.solid_heat[solid as usize] += joules;
            accounts.heat.added += joules;
        }
    }

    fn feed(&self, reach: &Reach) -> Feed {
        reach.feed(
            |node| self.network.air_of.slot(node),
            |node| self.network.solid_of.slot(node),
        )
    }

    /// The pockets a shaft joins; none for an end that is outside or shut.
    fn ends(&self, pockets: &Pockets, shaft: &Shaft) -> [Option<Node>; 2] {
        [shaft.from, shaft.to].map(|at| {
            let voxel = inside(pockets, at)?;
            pockets.pocket_at(voxel)
        })
    }

    /// Joins the shafts' ends, and finds what each source gives to.
    fn connect(&mut self, pockets: &Pockets) {
        self.moved = false;
        let ids: Vec<u64> = self.ducts.keys().copied().collect();
        for id in ids {
            let Duct { shaft, link } = self.ducts[&id];
            let speed = link.map_or(0.0, |link| {
                self.network.links.take(link);
                std::mem::take(&mut self.transport.speed[link as usize])
            });
            let nodes = self.ends(pockets, &shaft);
            let outside = [shaft.from, shaft.to].map(|at| inside(pockets, at).is_none());
            // An end in solid is shut.
            let shut = (0..2).any(|end| nodes[end].is_none() && !outside[end]);
            let wakes = |node: &Option<Node>| node.is_some_and(|node| self.awake.has(node.cell));
            let outdoors = self.outdoors.as_ref();
            let out = outdoors.map_or([false; 2], |outdoors| outdoors.sides(pockets, nodes));
            // One from shelter into the weather draws while the house sleeps.
            let leads_out = out[0] != out[1];
            let link = (!shut && (leads_out || nodes.iter().any(wakes))).then(|| {
                let ends = nodes.map(|node| {
                    node.and_then(|node| self.network.air_of.slot(node))
                        .map_or(OUTSIDE, |slot| slot as u32)
                });
                let way = [0, 1, 2].map(|axis| (shaft.to[axis] - shaft.from[axis]) * self.edge);
                let length = way.iter().map(|along| along * along).sum::<f64>().sqrt();
                let heights = [shaft.from[1] * self.edge, shaft.to[1] * self.edge];
                let link = self.network.links.put(Link {
                    low: ends[0],
                    high: ends[1],
                    nodes,
                    axis: DUCT,
                    area: shaft.area,
                    length: length.max(self.edge),
                    heights,
                    own: [f64::INFINITY; 2],
                    sections: [f64::INFINITY; 2],
                    fan: shaft.fan,
                    out,
                    push: outdoors.map_or(0.0, |all| all.press(out, way, heights)),
                    ..network::Idle::IDLE
                });
                self.transport.fit(&self.network);
                self.transport.speed[link as usize] = speed;
                link
            });
            self.ducts.get_mut(&id).expect("a shaft").link = link;
        }
        self.network.settle(pockets, self.outdoors.as_mut());
        self.feeds = (self.fires.values())
            .filter(|fire| fire.source.gives())
            .map(|fire| self.feed(&fire.reach))
            .collect();
    }

    /// Wires the place for the cells `awake`, after an edit from `was` to `is`
    /// if there was one, and moves what the air and the solid held to where
    /// it is now.
    fn arrange(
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
        // Sleeping air is joined anew when there is more or less of it.
        let all_ways = again == Again::All || (first && self.outdoors.is_some());
        let regroup = first
            || all_ways
            || !touched.is_empty()
            || change.cells.iter().any(|cell| !awake.has(*cell));
        touched.extend(change.cells.iter().copied());
        let mut seams: Vec<u32> = (touched.iter())
            .chain(
                (again == Again::Awake)
                    .then_some(&awake)
                    .into_iter()
                    .flat_map(Cells::iter),
            )
            .flat_map(|cell| is.seams_of(cell))
            .collect();
        seams.sort_unstable();
        seams.dedup();
        if all_ways {
            seams = (0..is.seam_count() as u32).collect();
        }

        // What is taken out: links with their speeds, the air of what was
        // touched, and the sleeping air if it is joined anew.
        let mut gone: Vec<(Link, f64)> = Vec::new();
        for seam in &seams {
            for (slot, link) in self.network.unwire(*seam) {
                gone.push((
                    link,
                    std::mem::take(&mut self.transport.speed[slot as usize]),
                ));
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
            } else if let Some(resting) = self.resting.get(&cell) {
                heats.insert(cell, resting.clone());
            }
        }
        if regroup {
            for slot in std::mem::take(&mut self.asleep) {
                held.insert(slot, self.take_air(slot));
            }
        }

        // The new slots.
        let mut air_of = Index::of(cells, |cell| is.pockets(cell).len());
        let mut solid_of = Index::of(cells, |cell| is.parts(cell).len());
        for cell in 0..cells as u32 {
            if touched.has(cell) {
                continue;
            }
            if awake.has(cell) || !regroup {
                air_of.cell_mut(cell).copy_from_slice(old_air.cell(cell));
            }
            if awake.has(cell) {
                let slots = self.network.solid_of.cell(cell);
                solid_of.cell_mut(cell).copy_from_slice(slots);
            }
        }
        for cell in touched.iter().filter(|cell| awake.has(*cell)) {
            for (index, pocket) in is.pockets(cell).iter().enumerate() {
                let volume = f64::from(pocket.voxels) * self.edge.powi(3);
                let slot = self.put_air(
                    Air {
                        volume,
                        middle: pocket.middle.map(|along| f64::from(along) * self.edge),
                        state: State::Awake,
                    },
                    first,
                );
                air_of.cell_mut(cell)[index] = slot;
            }
        }
        if regroup {
            self.group(is, &awake, &mut air_of, first);
        }

        // Where the air of each old pocket goes.
        let volume = |pockets: &Pockets, node: Node| {
            f64::from(pockets.pockets(node.cell)[usize::from(node.index)].voxels)
                * self.edge.powi(3)
        };
        // In order: what is added up must come to the same in every run.
        let mut gives: BTreeMap<(u32, Option<u32>), f64> = BTreeMap::new();
        let mut renamed: HashMap<Node, (Node, u32)> = HashMap::new();
        if !first {
            let mut give = |from: Node, to: Option<Node>, share: f64| {
                let slot = old_air.slot(from).expect("all air has a slot") as u32;
                let part = share * volume(was, from) / held[&slot].volume;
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
            for cell in 0..cells as u32 {
                let moves = touched.has(cell) || (regroup && !awake.has(cell));
                if moves && !edited(cell) {
                    for index in 0..is.pockets(cell).len() as u16 {
                        let node = Node { cell, index };
                        give(node, Some(node), 1.0);
                    }
                }
            }
        }
        let now = |node: Node| match edited(node.cell) {
            true => renamed.get(&node).map(|(to, _)| *to),
            false => Some(node),
        };
        for ((from, to), part) in gives {
            let held = held[&from];
            let [air, smoke, heat, burnt] =
                [held.air, held.smoke, held.heat, held.burnt].map(|all| all * part);
            let transport = &mut self.transport;
            if let Some(to) = to {
                let to = to as usize;
                if self.network.air[to].state != State::Open {
                    transport.air[to] += air;
                }
                transport.smoke[to] += smoke;
                transport.heat[to] += heat;
                transport.burnt[to] += burnt;
                if part > 0.5 {
                    transport.pressure[to] = held.pressure;
                }
                continue;
            }
            // The whole pocket was filled: what was there is pushed through
            // its openings to the air beyond, wherever that is now.
            let beyond: Vec<(usize, f64)> = (gone.iter())
                .filter_map(|(link, _)| {
                    let to = match (link.low == from, link.high == from) {
                        (true, false) => link.nodes[1]?,
                        (false, true) => link.nodes[0]?,
                        _ => return None,
                    };
                    Some((air_of.slot(now(to)?)?, link.area))
                })
                .collect();
            let area: f64 = beyond.iter().map(|(_, area)| area).sum();
            for (to, opening) in &beyond {
                let share = opening / area;
                transport.air[*to] += air * share;
                transport.smoke[*to] += smoke * share;
                transport.heat[*to] += heat * share;
                transport.burnt[*to] += burnt * share;
            }
            if beyond.is_empty() {
                transport.accounts.smoke.removed += smoke;
                transport.accounts.heat.removed += heat;
                transport.accounts.burnt.removed += burnt;
            }
        }

        // Solid keeps its heat where it stays, and takes it along where it
        // goes.
        let mut warm: HashMap<u32, Vec<f64>> = HashMap::new();
        for (cell, heats) in &heats {
            if !edited(*cell) {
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
        let mut resting = std::mem::take(&mut self.resting);
        let still = Arc::make_mut(&mut resting);
        for cell in touched.iter() {
            let heats = warm.remove(&cell);
            if !awake.has(cell) {
                match heats.filter(|heats| heats.iter().any(|heat| *heat != 0.0)) {
                    Some(heats) => still.insert(cell, heats),
                    None => still.remove(&cell),
                };
                continue;
            }
            still.remove(&cell);
            for (index, part) in is.parts(cell).iter().enumerate() {
                let slot = self
                    .network
                    .solid
                    .put(self.solid(part.voxels, part.material));
                self.transport.fit(&self.network);
                self.transport.solid_heat[slot as usize] =
                    heats.as_ref().map_or(0.0, |heats| heats[index]);
                solid_of.cell_mut(cell)[index] = slot;
            }
        }
        self.resting = resting;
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

    fn solid(&self, voxels: u32, material: u8) -> Solid {
        let volume = f64::from(voxels) * self.edge.powi(3);
        Solid {
            capacity: volume * self.materials[usize::from(material)].capacity,
        }
    }

    fn take_air(&mut self, slot: u32) -> Held {
        let index = slot as usize;
        let transport = &mut self.transport;
        Held {
            volume: self.network.air.take(slot).volume,
            air: std::mem::replace(&mut transport.air[index], 1.0),
            smoke: std::mem::take(&mut transport.smoke[index]),
            heat: std::mem::take(&mut transport.heat[index]),
            burnt: std::mem::take(&mut transport.burnt[index]),
            pressure: std::mem::take(&mut transport.pressure[index]),
        }
    }

    /// A slot for air that holds nothing yet, or as much air as there is room
    /// for if it is `full`.
    fn put_air(&mut self, air: Air, full: bool) -> u32 {
        let slot = self.network.air.put(air);
        self.transport.fit(&self.network);
        let full = full || air.state == State::Open;
        self.transport.air[slot as usize] = if full { air.volume } else { 0.0 };
        slot
    }

    /// Gives each part of the sleeping air that is connected one slot, out of
    /// doors apart from what is in shelter if there is weather.
    fn group(&mut self, pockets: &Pockets, awake: &Cells, air_of: &mut Index, full: bool) {
        let full_cell = pockets.side().pow(3) as u32;
        let whole = |cell: u32| {
            let all = pockets.pockets(cell);
            all.len() == 1 && all[0].voxels == full_cell
        };
        for cell in 0..pockets.cell_count() as u32 {
            if awake.has(cell) {
                continue;
            }
            for index in 0..pockets.pockets(cell).len() as u16 {
                let node = Node { cell, index };
                if air_of.slot(node).is_some() {
                    continue;
                }
                let slot = self.network.air.put(<Air as network::Idle>::IDLE);
                air_of.cell_mut(cell)[usize::from(index)] = slot;
                let outdoors = self.outdoors.as_ref();
                let is_out = |node: Node| outdoors.is_some_and(|all| all.holds(pockets, node));
                let out = is_out(node);
                let (mut volume, mut open) = (0.0, out);
                let mut next = vec![node];
                while let Some(node) = next.pop() {
                    let pocket = &pockets.pockets(node.cell)[usize::from(node.index)];
                    volume += f64::from(pocket.voxels) * self.edge.powi(3);
                    for (seam, beyond) in ways(pockets, node.cell) {
                        // Two cells of nothing but air are open to each other.
                        if let Some(beyond) = beyond.filter(|cell| whole(node.cell) && whole(*cell))
                        {
                            let next_to = Node {
                                cell: beyond,
                                index: 0,
                            };
                            if !awake.has(beyond)
                                && air_of.cell(beyond)[0] == network::NONE
                                && is_out(next_to) == out
                            {
                                air_of.cell_mut(beyond)[0] = slot;
                                next.push(next_to);
                            }
                            continue;
                        }
                        for opening in pockets.openings_in(seam) {
                            let beyond = match (opening.low, opening.high) {
                                (Some(low), high) if low == node => high,
                                (low, Some(high)) if high == node => low,
                                _ => continue,
                            };
                            let Some(beyond) = beyond else {
                                // Shelter that the weather comes into has a
                                // way there of its own.
                                open |= outdoors.is_none();
                                continue;
                            };
                            if !awake.has(beyond.cell)
                                && air_of.slot(beyond).is_none()
                                && is_out(beyond) == out
                            {
                                air_of.cell_mut(beyond.cell)[usize::from(beyond.index)] = slot;
                                next.push(beyond);
                            }
                        }
                    }
                }
                let air = Air {
                    volume,
                    middle: [0.0; 3],
                    state: if open { State::Open } else { State::Asleep },
                };
                self.network.air[slot as usize] = air;
                self.transport.fit(&self.network);
                let full = full || open;
                self.transport.air[slot as usize] = if full { volume } else { 0.0 };
                self.asleep.push(slot);
            }
        }
    }

    /// The pockets each opening joins, none for the open air, and the cubic
    /// metres a second that go through it from the first to the second.
    pub fn flows(&self) -> impl Iterator<Item = (Option<Node>, Option<Node>, f64)> + '_ {
        let links = self.network.links.iter().zip(&self.transport.speed);
        links.map(|(link, speed)| (link.nodes[0], link.nodes[1], speed * link.area))
    }

    /// The smoke that leaves the place now, by where it does: past its edge, by
    /// a shaft, or into the air out of doors that nothing happens in.
    pub fn leaving(&self, pockets: &Pockets) -> Vec<Leaving> {
        let (network, transport) = (&self.network, &self.transport);
        let shafts: BTreeMap<u32, &Shaft> = (self.ducts.values())
            .filter_map(|duct| Some((duct.link?, &duct.shaft)))
            .collect();
        let mut all: BTreeMap<(Option<Node>, Option<Node>, u8, u64), Leaving> = BTreeMap::new();
        for (index, link) in network.links.iter().enumerate() {
            let speed = transport.speed[index];
            let ends = [link.low, link.high];
            let onward = usize::from(speed > 0.0);
            let (from, to) = (ends[1 - onward], ends[onward]);
            let gone = |end: u32| {
                end == OUTSIDE || network.air[end as usize].state == network::State::Open
            };
            if speed == 0.0 || link.area == 0.0 || gone(from) || !gone(to) {
                continue;
            }
            let density = transport.smoke[from as usize] / network.air[from as usize].volume;
            if density < SEEN {
                continue;
            }
            let middle = |node: Node| {
                let pocket = &pockets.pockets(node.cell)[usize::from(node.index)];
                pocket.middle.map(f64::from)
            };
            let mut velocity = [0.0; 3];
            let at = match shafts.get(&(index as u32)) {
                Some(shaft) => {
                    let way = [0, 1, 2].map(|axis| shaft.to[axis] - shaft.from[axis]);
                    let long = way.iter().map(|along| along * along).sum::<f64>().sqrt();
                    velocity = way.map(|along| along / long.max(1e-9) * speed);
                    [shaft.from, shaft.to][onward]
                }
                None => {
                    let axis = usize::from(link.axis);
                    velocity[axis] = speed;
                    let near = link.nodes[1 - onward].map_or([0.0; 3], middle);
                    let mut at = near;
                    match link.nodes[onward].map(middle) {
                        Some(far) => at = [0, 1, 2].map(|axis| 0.5 * (near[axis] + far[axis])),
                        None => {
                            let side = pockets.side() as f64;
                            at[axis] = ((near[axis] / side).floor() + onward as f64) * side;
                        }
                    }
                    at
                }
            };
            let duct = if link.axis == DUCT { index as u64 } else { 0 };
            let known = all
                .entry((link.nodes[0], link.nodes[1], link.axis, duct))
                .or_insert(Leaving {
                    at,
                    velocity,
                    smoke: 0.0,
                    warmth: transport.warmth(from as usize),
                });
            known.smoke += density * speed.abs() * link.area;
        }
        all.into_values().collect()
    }

    /// What is there now, for others to read.
    pub fn readings(&self) -> Readings {
        let (network, transport) = (&self.network, &self.transport);
        let airs = (0..network.air.len()).map(|slot| {
            let volume = network.air[slot].volume;
            let mut through = [[0.0; 2]; 3];
            let [from, to] = [0, 1].map(|past| network.first.get(slot + past).copied());
            let around = from
                .zip(to)
                .map_or(0..0, |(from, to)| from as usize..to as usize);
            for link in &network.around[around] {
                let (link, speed) = (
                    &network.links[*link as usize],
                    transport.speed[*link as usize],
                );
                if let Some(through) = through.get_mut(usize::from(link.axis)) {
                    through[0] += speed * link.area;
                    through[1] += link.area;
                }
            }
            // Air that stands has no one way it goes; out of doors that is the
            // wind's.
            let state = network.air[slot].state;
            let wind = self.outdoors.as_ref().map(|all| all.weather.wind);
            let flow = match (state, wind) {
                (network::State::Awake, _) | (_, None) => through.map(|[flow, area]| {
                    if area > 0.0 {
                        (flow / area) as f32
                    } else {
                        0.0
                    }
                }),
                (network::State::Asleep, _) => [0.0; 3],
                (network::State::Open, Some([x, z])) => [x as f32, 0.0, z as f32],
            };
            Reading {
                smoke: (transport.smoke[slot] / volume) as f32,
                warmth: transport.warmth(slot) as f32,
                burnt: (transport.burnt[slot] / volume) as f32,
                flow,
            }
        });
        let solids = transport.solid_heat.iter().zip(network.solid.iter());
        Readings {
            airs: airs.collect(),
            solids: solids
                .map(|(heat, solid)| (heat / solid.capacity) as f32)
                .collect(),
            air_of: network.air_of.clone(),
            solid_of: network.solid_of.clone(),
            resting: self.resting.clone(),
            materials: self.materials.clone(),
            edge: self.edge,
            accounts: transport.accounts,
            smoke: total(&transport.smoke),
            burnt: total(&transport.burnt),
            heat: total(
                (transport.heat.iter())
                    .chain(&transport.solid_heat)
                    .chain(self.resting.values().flatten()),
            ),
            cells: self.awake.len() as u32,
            nodes: network.air.in_use() as u32,
        }
    }
}

/// Adds up from zero: a plain sum of nothing is minus zero.
fn total<'a>(amounts: impl IntoIterator<Item = &'a f64>) -> f64 {
    amounts.into_iter().fold(0.0, |sum, amount| sum + amount)
}

/// A cell's seams, each with the cell beyond it: none for what meets inside
/// the cell and past the place's edge.
fn ways(pockets: &Pockets, cell: u32) -> [(u32, Option<u32>); 7] {
    let (dims, place) = (pockets.dims(), pockets.cell_place(cell));
    let seams = pockets.seams_of(cell);
    let mut ways = [(seams[0], None); 7];
    let mut step = 1;
    for axis in 0..3 {
        let low = (place[axis] > 0).then(|| cell - step);
        let high = (place[axis] + 1 < dims[axis]).then(|| cell + step);
        ways[1 + 2 * axis] = (seams[1 + 2 * axis], low);
        ways[2 + 2 * axis] = (seams[2 + 2 * axis], high);
        step *= dims[axis] as u32;
    }
    ways
}

/// The cells that air comes through as it goes `run` cells along x and z.
fn downwind(pockets: &Pockets, from: Vec<u32>, run: [f64; 2]) -> Vec<u32> {
    let dims = pockets.dims();
    let turns = run[0].abs().max(run[1].abs()).ceil() as usize;
    let mut cells = Vec::with_capacity(from.len() * turns);
    for cell in from {
        let [x, y, z] = pockets.cell_place(cell);
        for turn in 1..=turns {
            let share = turn as f64 / turns as f64;
            let x = x as f64 + (run[0] * share).round();
            let z = z as f64 + (run[1] * share).round();
            if x < 0.0 || z < 0.0 || x >= dims[0] as f64 || z >= dims[2] as f64 {
                break;
            }
            cells.push(pockets.cell_at([x as usize, y, z as usize]));
        }
    }
    cells
}

fn within(pockets: &Pockets, corner: [usize; 3]) -> [usize; 3] {
    let dims = pockets.dims();
    [0, 1, 2].map(|axis| corner[axis].min(dims[axis] * pockets.side()))
}

/// The voxel a point is in, none past the place's edge.
fn inside(pockets: &Pockets, at: [f64; 3]) -> Option<[usize; 3]> {
    let size = pockets.dims().map(|cells| (cells * pockets.side()) as f64);
    (0..3)
        .all(|axis| (0.0..size[axis]).contains(&at[axis]))
        .then(|| at.map(|along| along as usize))
}
