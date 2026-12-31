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

use std::{collections::BTreeMap, sync::Arc};

use voxel_pockets::{Change, Node, Pockets};

mod arrange;
mod asleep;
mod cells;
mod drawn;
mod flood;
mod network;
mod readings;
mod sources;
#[cfg(test)]
mod tests;
mod transport;
mod wind;

use arrange::Again;
use asleep::Body;
use cells::Cells;
pub use drawn::{Drawn, Shows};
use flood::Flood;
use network::{Link, Network, DUCT, OUTSIDE};
pub use readings::{Reading, Readings, Room};
use sources::Reach;
pub use sources::{Shaft, Source};
pub use transport::{holds, lift, Account, Accounts, AIR_CAPACITY, AMBIENT, BREATH, SURFACE};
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
/// The same of steam that shows, which hides far less.
const SEEN_MIST: f64 = 3e-3;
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
    /// Grams.
    pub steam: f64,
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
    /// The sleeping air by its slots.
    asleep: BTreeMap<u32, Body>,
    /// The weather, once there was any.
    outdoors: Option<Outdoors>,
    /// Joules in the solid of sleeping cells that hold any, by part.
    resting: Arc<BTreeMap<u32, Arc<[f64]>>>,
    fires: BTreeMap<u64, Fire>,
    ducts: BTreeMap<u64, Duct>,
    feeds: Vec<Feed>,
    /// Sources or shafts are not as the network has them.
    moved: bool,
    owed: f64,
    steps: u32,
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
            asleep: BTreeMap::new(),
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
                outdoors.set(weather);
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
                self.network.part(link);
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
                steam: puff.steam,
            }
            .reach(pockets);
            into.airs.extend(reach.airs);
            into.solids.extend(reach.solids);
        }
        self.put(pockets, &into);
    }

    /// Puts joules, grams of smoke, joules burnt and grams of steam into bodies
    /// of air, and joules into solids, at once.
    pub fn give(
        &mut self,
        pockets: &Pockets,
        airs: Vec<(Node, [f64; 4])>,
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
            self.arrange(
                pockets,
                pockets,
                &Change::default(),
                awake,
                Again::Also(&[]),
            );
        }
        let Transport {
            smoke,
            heat,
            burnt,
            steam,
            accounts,
            ..
        } = &mut self.transport;
        let slot = |node: Option<Node>| node.and_then(|node| self.network.air_of.slot(node));
        let full = |node: &Option<Node>| node.is_some_and(|node| self.network.flood.is_full(node));
        let ways: Vec<(usize, Option<usize>, f64)> = (ways.into_iter())
            .filter(|(ends, _)| !ends.iter().any(full))
            .filter_map(|([from, to], room)| Some((slot(from)?, slot(to), room)))
            .collect();
        let mut goes = vec![0.0; smoke.len()];
        for (from, _, room) in &ways {
            goes[*from] += room / self.network.air[*from].room;
        }
        let most = goes.iter().fold(0.0_f64, |most, share| most.max(*share));
        let steps = (most / GOES).ceil().clamp(1.0, BLOWS);
        for _ in 0..steps as usize {
            let had = [smoke.clone(), heat.clone(), burnt.clone(), steam.clone()];
            for (from, to, room) in &ways {
                let share = room / self.network.air[*from].room / goes[*from].max(steps);
                let takes = had.each_ref().map(|had| had[*from] * share);
                for (amounts, takes) in [&mut *smoke, heat, burnt, steam].into_iter().zip(takes) {
                    amounts[*from] -= takes;
                    if let Some(to) = to {
                        amounts[*to] += takes;
                    }
                }
                if to.is_none() {
                    accounts.smoke.vented += takes[0];
                    accounts.heat.vented += takes[1];
                    accounts.burnt.vented += takes[2];
                    accounts.steam.vented += takes[3];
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
        self.network.flood.edit(is, change);
        // Shelter comes and goes elsewhere than in the cells edited too, as
        // where a roof goes and the room under it is one no more.
        let outdoors = self.outdoors.as_mut();
        let moved = outdoors.map_or_else(Vec::new, |outdoors| outdoors.edit(was, is, change));
        if self.network.air_of.is_empty() {
            return;
        }
        self.arrange(was, is, change, self.awake.clone(), Again::Also(&moved));
    }

    /// Takes in where water stands: by the pockets' nodes, in order, the share
    /// of each that it fills. None stands in others, but in the cells `but`, in
    /// order, which are left as they are. It rises and falls there as time runs,
    /// and pushes out what is in the air by the ways that are open. What is
    /// given to a pocket full of water is not taken.
    pub fn set_water(
        &mut self,
        pockets: &Pockets,
        water: impl Iterator<Item = (Node, f64)>,
        but: &[u32],
    ) {
        self.network.flood.set(water, but);
        // Nothing is there to be pushed out where the air sleeps.
        let awake = &self.awake;
        let moved = (self.network.flood).leap(|node| !awake.has(node.cell));
        if self.make_room(pockets, &moved) {
            self.connect(pockets);
        }
    }

    /// Has the air go by the water that rose or fell in some pockets. Says
    /// whether there is any to.
    fn make_room(&mut self, pockets: &Pockets, moved: &[Node]) -> bool {
        if moved.is_empty() || self.network.air_of.is_empty() {
            return false;
        }
        let filled = |flood: &Flood, node: &Node| flood.is_full(*node);
        let awake = &self.awake;
        // From below, so that what goes up is not lost on the way.
        let mut fills: Vec<Node> = (moved.iter())
            .filter(|node| awake.has(node.cell) && filled(&self.network.flood, node))
            .copied()
            .collect();
        fills.sort_by_key(|node| (pockets.cell_place(node.cell)[1], *node));
        for node in fills {
            self.let_out(node);
        }
        for node in moved.iter().filter(|node| self.awake.has(node.cell)) {
            let pocket = &pockets.pockets(node.cell)[usize::from(node.index)];
            let slot = self.network.air_of.slot(*node).expect("all air has a slot");
            self.network.air[slot] = self.air_in(pocket, *node);
        }
        let mut seams: Vec<u32> = (moved.iter())
            .flat_map(|node| pockets.seams_of(node.cell))
            .collect();
        seams.sort_unstable();
        seams.dedup();
        for seam in seams {
            (self.network).measure(
                pockets,
                seam,
                self.edge,
                &self.awake,
                self.outdoors.as_ref(),
            );
        }
        true
    }

    /// Hands on what is left in a pocket that filled up, by the ways that were
    /// open until now.
    fn let_out(&mut self, node: Node) {
        let (network, transport) = (&self.network, &mut self.transport);
        let slot = network.air_of.slot(node).expect("all air has a slot");
        let mut ways: Vec<(u32, f64)> = Vec::new();
        for link in &network.around[network.at(slot)] {
            let link = &network.links[*link as usize];
            let far = usize::from(link.low == slot as u32);
            let shut = link.nodes[far].is_some_and(|node| network.flood.is_full(node));
            if link.area > 0.0 && !shut {
                ways.push(([link.low, link.high][far], link.area));
            }
        }
        transport.pressure[slot] = 0.0;
        let open: f64 = ways.iter().map(|(_, area)| area).sum();
        if ways.is_empty() {
            return;
        }
        let accounts = &mut transport.accounts;
        for (held, vented) in [
            (&mut transport.air, None),
            (&mut transport.smoke, Some(&mut accounts.smoke.vented)),
            (&mut transport.heat, Some(&mut accounts.heat.vented)),
            (&mut transport.burnt, Some(&mut accounts.burnt.vented)),
        ] {
            let all = std::mem::take(&mut held[slot]);
            let mut out = 0.0;
            for (to, area) in &ways {
                let part = all * area / open;
                match *to {
                    OUTSIDE => out += part,
                    to => held[to as usize] += part,
                }
            }
            if let Some(vented) = vented {
                *vented += out;
            }
        }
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
        self.moved |= self.outdoors.as_mut().is_some_and(Outdoors::tick);
        if self.moved || self.steps.is_multiple_of(LOOK) {
            self.stir(pockets);
        }
        let risen = self.network.flood.rise();
        if self.make_room(pockets, &risen) | self.moved {
            self.connect(pockets);
        }
        self.transport.step(&self.network, &self.feeds, STEP);
        if self.outdoors.is_some() {
            self.transport
                .blow_away(&self.network, self.asleep.keys().copied());
        }
        if !self.network.flood.is_empty() {
            self.transport.ease(&self.network);
        }
        if let Some(half_life) = self.half_life {
            self.transport.thin(STEP, half_life);
        }
        self.transport.settle_steam(STEP);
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
        // Smoke that water has shut in stays there, and wakes nothing.
        stays.extend(self.shut_in());
        if self.steps.is_multiple_of(DOZE) && !self.awake.within(&stays) {
            stays.extend(busy.iter());
            self.arrange(
                pockets,
                pockets,
                &Change::default(),
                stays,
                Again::Also(&[]),
            );
        } else if !busy.within(&self.awake) {
            busy.extend(self.awake.iter());
            self.arrange(pockets, pockets, &Change::default(), busy, Again::Also(&[]));
        }
    }

    /// The awake cells with a pocket full of water that has smoke in it.
    fn shut_in(&self) -> Vec<u32> {
        let full = (self.network.flood.shares()).map(|(node, _)| node);
        full.filter(|node| self.awake.has(node.cell) && self.network.flood.is_full(*node))
            .filter(|node| {
                let slot = self.network.air_of.slot(*node).expect("all air has a slot");
                self.transport.smoke[slot] / self.network.air[slot].volume >= 0.5 * SEEN
            })
            .map(|node| node.cell)
            .collect()
    }

    /// How much happens in an awake cell, as a share of what wakes one.
    fn happens(&self, cell: u32) -> f64 {
        let mut most = 0.0_f64;
        for (index, &slot) in self.network.air_of.cell(cell).iter().enumerate() {
            let slot = slot as usize;
            let index = index as u16;
            if self.network.flood.is_full(Node { cell, index }) {
                continue;
            }
            let density = self.transport.smoke[slot] / self.network.air[slot].volume;
            let mist = self.transport.mist(slot) / self.network.air[slot].volume;
            most = most
                .max(density / SEEN)
                .max(mist / SEEN_MIST)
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
            self.arrange(
                pockets,
                pockets,
                &Change::default(),
                awake,
                Again::Also(&[]),
            );
        }
        let feed = self.feed(into);
        let accounts = &mut self.transport.accounts;
        for (air, [joules, grams, burnt, steam]) in feed.airs {
            let smoke = &mut self.transport.smoke[air as usize];
            let grams = grams.max(-*smoke);
            *smoke += grams;
            self.transport.heat[air as usize] += joules;
            self.transport.burnt[air as usize] += burnt;
            self.transport.steam[air as usize] += steam;
            accounts.smoke.added += grams;
            accounts.heat.added += joules;
            accounts.burnt.added += burnt;
            accounts.steam.added += steam;
        }
        for (solid, joules) in feed.solids {
            self.transport.solid_heat[solid as usize] += joules;
            accounts.heat.added += joules;
        }
    }

    fn feed(&self, reach: &Reach) -> Feed {
        let flood = &self.network.flood;
        reach.feed(
            |node| (!flood.is_full(node)).then(|| self.network.air_of.slot(node))?,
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
                self.network.part(link);
                std::mem::take(&mut self.transport.speed[link as usize])
            });
            let nodes = self.ends(pockets, &shaft);
            let outside = [shaft.from, shaft.to].map(|at| inside(pockets, at).is_none());
            // An end in solid or under water is shut.
            let under = |node: Node, at: [f64; 3]| {
                let pocket = &pockets.pockets(node.cell)[usize::from(node.index)];
                let floor = pockets.cell_place(node.cell)[1] * pockets.side();
                (self.network.flood).covers(pocket, node, at[1] - floor as f64)
            };
            let shut = (0..2).any(|end| match nodes[end] {
                Some(node) => under(node, [shaft.from, shaft.to][end]),
                None => !outside[end],
            });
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
                let link = self.network.join(Link {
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
            let density = transport.smoke[from as usize] / network.air[from as usize].room;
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
        let mut water = vec![0.0; network.air.len()];
        let wet = network.flood.shares();
        for (node, share) in wet.filter(|(node, _)| self.awake.has(node.cell)) {
            water[network.air_of.slot(node).expect("all air has a slot")] = share as f32;
        }
        // By air and axis: what goes through its links, and their area.
        let mut through = vec![[[0.0; 2]; 3]; network.air.len()];
        for (link, speed) in network.links.iter().zip(&transport.speed) {
            let axis = usize::from(link.axis);
            if axis == usize::from(DUCT) {
                continue;
            }
            let high = (link.high != link.low).then_some(link.high);
            for end in [Some(link.low), high].into_iter().flatten() {
                if end != OUTSIDE {
                    let through = &mut through[end as usize][axis];
                    through[0] += speed * link.area;
                    through[1] += link.area;
                }
            }
        }
        let airs = (0..network.air.len()).map(|slot| {
            if water[slot] == 1.0 {
                return Reading {
                    water: 1.0,
                    ..Reading::default()
                };
            }
            let room = network.air[slot].room;
            // Air that stands has no one way it goes; out of doors that is the
            // wind's.
            let state = network.air[slot].state;
            let wind = self.outdoors.as_ref().map(|all| all.weather.wind);
            let flow = match (state, wind) {
                (network::State::Awake, _) | (_, None) => through[slot].map(|[flow, area]| {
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
                smoke: (transport.smoke[slot] / room) as f32,
                warmth: transport.warmth(slot) as f32,
                burnt: (transport.burnt[slot] / room) as f32,
                mist: (transport.mist(slot) / room) as f32,
                flow,
                water: water[slot],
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
            steam: total(&transport.steam),
            heat: total(
                (transport.heat.iter())
                    .chain(&transport.solid_heat)
                    .chain(self.resting.values().flat_map(|heats| heats.iter())),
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
