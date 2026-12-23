//! A scene played on a coarse transport or on the reference, with the
//! readings a player would take.

use std::time::{Duration, Instant};

use voxel_pockets::{Node, Pockets};

use crate::network::{Border, Facts, Network};
use crate::reference::Reference;
use crate::scene::{Act, Scene, Span, BEND, PASSAGE, ROOM, VOXEL, WALL};
use crate::transport::{Accounts, Source, Transport, AIR_CAPACITY};

/// Air, smoke and heat at one place.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    /// Grams a cubic metre.
    pub smoke: f64,
    /// Kelvin over the outside.
    pub warmth: f64,
    /// Joules over the outside in a cubic metre of room. Air pressed into
    /// less room has more than its warmth says.
    pub heat: f64,
}

/// What an edit cost: finding the facts again, and moving the amounts over.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EditCost {
    pub cells: usize,
    pub read: Duration,
    pub follow: Duration,
}

/// The scene on coarse cells.
pub struct Coarse {
    pub facts: Facts,
    pub scene: Scene,
    pub pockets: Pockets,
    pub network: Network,
    pub transport: Transport,
    fire: Source,
    /// All the fire gives, to the air and as light.
    watts: f64,
    /// From which cell of x on the place sleeps.
    asleep: Option<(usize, Border)>,
    pub edits: Vec<EditCost>,
}

impl Coarse {
    /// `side` voxels to a cell's edge.
    pub fn new(scene: Scene, facts: Facts, side: usize) -> Self {
        let pockets = facts.read(&scene.voxels, side);
        let network = Network::build(facts, &pockets, &scene.materials);
        let transport = Transport::still(&network);
        let mut coarse = Self {
            facts,
            scene,
            pockets,
            network,
            transport,
            fire: Source::default(),
            watts: 0.0,
            asleep: None,
            edits: Vec::new(),
        };
        coarse.place_fire();
        coarse
    }

    fn place_fire(&mut self) {
        let span = self.scene.fire();
        let share = 1.0 / span.count() as f64;
        let mut airs: std::collections::BTreeMap<u32, f64> = Default::default();
        for voxel in span.voxels() {
            if let Some(air) = self.air_at(voxel) {
                *airs.entry(air).or_default() += share;
            }
        }
        self.fire.airs = airs.into_iter().collect();
        self.shine();
    }

    /// Finds again what the fire shines on.
    fn shine(&mut self) {
        let radiant = self.scene.variant.radiant;
        self.fire.watts = self.watts * (1.0 - radiant);
        self.fire.shone_on.clear();
        if radiant == 0.0 || self.watts == 0.0 {
            return;
        }
        let mut solids: std::collections::BTreeMap<u32, f64> = Default::default();
        for (voxel, share) in self.scene.shone_on(&self.scene.voxels) {
            if let Some(solid) = self.solid_index(voxel) {
                *solids.entry(solid as u32).or_default() += share * radiant * self.watts;
            }
        }
        self.fire.shone_on = solids.into_iter().collect();
    }

    /// Puts the place to sleep past a plane of x, in cells, until it wakes.
    pub fn sleep(&mut self, from: usize, border: Border) {
        self.asleep = Some((from, border));
        self.shut_sleeping();
    }

    fn shut_sleeping(&mut self) {
        let Some((from, border)) = self.asleep else {
            return;
        };
        let across = self.pockets.dims()[0];
        self.network
            .sleep(|cell| cell as usize % across >= from, border);
        for (link, speed) in self.network.links.iter().zip(&mut self.transport.speed) {
            if link.area == 0.0 {
                *speed = 0.0;
            }
        }
    }

    /// Wakes everything, and spreads what crossed into the sleeping air
    /// meanwhile over all of it.
    pub fn wake(&mut self) {
        let Some((from, _)) = self.asleep.take() else {
            return;
        };
        self.network = Network::build(self.facts, &self.pockets, &self.scene.materials);
        let across = self.pockets.dims()[0];
        let slept: Vec<usize> = (0..self.network.air.len())
            .filter(|air| self.network.air[*air].cell as usize % across >= from)
            .collect();
        let volume: f64 = slept.iter().map(|air| self.network.air[*air].volume).sum();
        let [smoke, heat] = std::mem::take(&mut self.transport.accounts.lent);
        for air in slept {
            let share = self.network.air[air].volume / volume;
            self.transport.smoke[air] += smoke * share;
            self.transport.heat[air] += heat * share;
        }
    }

    /// The air a voxel is part of.
    pub fn air_at(&self, voxel: [usize; 3]) -> Option<u32> {
        self.network.air_at(self.pockets.pocket_at(voxel)?)
    }

    pub fn act(&mut self, act: Act) {
        if let Act::Fire { watts, smoke } = act {
            self.watts = watts;
            self.fire.smoke = smoke;
            self.shine();
            return;
        }
        self.change(&self.scene.changes(act));
    }

    /// Fills a box with a material, or empties it.
    pub fn fill(&mut self, span: Span, material: u8) {
        self.change(&[(span, material)]);
    }

    fn change(&mut self, spans: &[(Span, u8)]) {
        let mut cells = Vec::new();
        for &(span, material) in spans {
            let mut changed = false;
            for voxel in span.voxels() {
                changed |= self.scene.voxels.set(voxel, material);
            }
            if changed {
                cells.extend(self.pockets.cells_of(span.0, span.1));
            }
        }
        let old = self.pockets.clone();
        let started = Instant::now();
        let change = self.pockets.edit(&self.scene.voxels, cells);
        let read = started.elapsed();
        let started_following = Instant::now();
        let next = Network::build(self.facts, &self.pockets, &self.scene.materials);
        let material = |node: Node, new: bool| {
            let pockets = if new { &self.pockets } else { &old };
            pockets.parts(node.cell)[usize::from(node.index)].material
        };
        let carry = self.network.carry(&next, &change, material);
        self.transport.follow(&self.network, &next, &carry);
        self.network = next;
        self.edits.push(EditCost {
            cells: change.cells.len(),
            read,
            follow: started_following.elapsed(),
        });
        self.shut_sleeping();
        self.place_fire();
    }

    pub fn step(&mut self, seconds: f64) {
        self.transport
            .step(&self.network, std::slice::from_ref(&self.fire), seconds);
    }

    pub fn read(&self, voxel: [usize; 3]) -> Reading {
        self.air_at(voxel).map_or(Reading::default(), |air| {
            let air = air as usize;
            Reading {
                // In the room there is: air pressed into less has more in it.
                smoke: self.transport.smoke[air] / self.network.air[air].volume,
                warmth: self.transport.warmth(air),
                heat: self.transport.heat[air] / self.network.air[air].volume,
            }
        })
    }

    /// Metres a second along each axis, about a voxel.
    pub fn flow(&self, voxel: [usize; 3]) -> [f64; 3] {
        let Some(air) = self.air_at(voxel) else {
            return [0.0; 3];
        };
        let mut through = [[0.0; 2]; 3];
        for (link, speed) in self.network.links.iter().zip(&self.transport.speed) {
            if link.low == air || link.high == air {
                let axis = usize::from(link.axis);
                through[axis][0] += speed * link.area;
                through[axis][1] += link.area;
            }
        }
        through.map(|[flow, area]| if area > 0.0 { flow / area } else { 0.0 })
    }

    pub fn solid(&self, voxel: [usize; 3]) -> f64 {
        self.solid_index(voxel).map_or(0.0, |solid| {
            self.transport.solid_heat[solid] / self.network.solid[solid].capacity
        })
    }

    fn solid_index(&self, voxel: [usize; 3]) -> Option<usize> {
        let part = self.pockets.part_at(voxel)?;
        let material = self.pockets.parts(part.cell)[usize::from(part.index)].material;
        Some(self.network.solid_at(part, material)? as usize)
    }

    pub fn held(&self) -> (f64, f64, f64) {
        (
            self.transport.smoke.iter().sum(),
            self.transport.heat.iter().sum(),
            self.transport.solid_heat.iter().sum(),
        )
    }

    /// Nodes that hold smoke or warmth a player could tell from none.
    pub fn active(&self) -> usize {
        (0..self.network.air.len())
            .filter(|air| {
                self.transport.density(*air) > 1e-4 || self.transport.warmth(*air).abs() > 0.05
            })
            .count()
    }

    /// The fastest air through any link, in metres a second.
    pub fn fastest(&self) -> f64 {
        self.transport
            .speed
            .iter()
            .fold(0.0, |most, speed| speed.abs().max(most))
    }

    /// Cubic metres a second between the room's air and that beyond the
    /// partition, out of the room and into it. A node that holds some of both
    /// is on the side it has more of, so the cut may lie to one side of the
    /// partition and never through a node.
    pub fn through_partition(&self) -> [f64; 2] {
        let mut sides = vec![[0_u32; 2]; self.network.air.len()];
        let offset = self.scene.variant.offset;
        for (side, spans) in [&[ROOM][..], &[WALL, PASSAGE, BEND]]
            .into_iter()
            .enumerate()
        {
            for voxel in spans.iter().flat_map(|span| span.moved(offset).voxels()) {
                if let Some(air) = self.air_at(voxel) {
                    sides[air as usize][side] += 1;
                }
            }
        }
        // Neither for the air around the place.
        let room = |end: u32| {
            let [room, beyond] = *sides.get(end as usize)?;
            (room + beyond > 0).then_some(room > beyond)
        };
        let mut flows = [0.0; 2];
        for (link, speed) in self.network.links.iter().zip(&self.transport.speed) {
            let out = match (room(link.low), room(link.high)) {
                (Some(true), Some(false)) => speed * link.area,
                (Some(false), Some(true)) => -speed * link.area,
                _ => continue,
            };
            flows[usize::from(out < 0.0)] += out.abs();
        }
        flows
    }
}

/// Either way of playing a scene.
pub enum Player {
    Coarse(Box<Coarse>),
    Reference(Box<Reference>),
}

impl Player {
    pub fn act(&mut self, act: Act) {
        match self {
            Self::Coarse(coarse) => coarse.act(act),
            Self::Reference(reference) => reference.act(act),
        }
    }

    pub fn step(&mut self, seconds: f64) {
        match self {
            Self::Coarse(coarse) => coarse.step(seconds),
            Self::Reference(reference) => reference.advance(seconds),
        }
    }

    pub fn read(&self, voxel: [usize; 3]) -> Reading {
        match self {
            Self::Coarse(coarse) => coarse.read(voxel),
            Self::Reference(reference) => {
                let (smoke, warmth) = reference.read(voxel);
                Reading {
                    smoke,
                    warmth,
                    heat: warmth * AIR_CAPACITY,
                }
            }
        }
    }

    /// Grams of smoke and joules in the air of some of the place's voxels.
    pub fn within(&self, spans: &[Span]) -> (f64, f64) {
        let offset = self.scene().variant.offset;
        let moved: Vec<Span> = spans.iter().map(|span| span.moved(offset)).collect();
        self.within_box(&moved)
    }

    /// The same for voxels of the box, wherever the place stands in it.
    pub fn within_box(&self, spans: &[Span]) -> (f64, f64) {
        let mut sums = (0.0, 0.0);
        for voxel in spans.iter().flat_map(|span| span.voxels()) {
            let reading = self.read(voxel);
            sums.0 += reading.smoke * VOXEL.powi(3);
            sums.1 += reading.heat * VOXEL.powi(3);
        }
        sums
    }

    pub fn flow(&self, voxel: [usize; 3]) -> [f64; 3] {
        match self {
            Self::Coarse(coarse) => coarse.flow(voxel),
            Self::Reference(reference) => reference.flow(voxel),
        }
    }

    pub fn solid(&self, voxel: [usize; 3]) -> f64 {
        match self {
            Self::Coarse(coarse) => coarse.solid(voxel),
            Self::Reference(reference) => reference.solid(voxel),
        }
    }

    pub fn accounts(&self) -> Accounts {
        match self {
            Self::Coarse(coarse) => coarse.transport.accounts,
            Self::Reference(reference) => reference.accounts,
        }
    }

    /// Grams of smoke, joules in air and joules in solid.
    pub fn held(&self) -> (f64, f64, f64) {
        match self {
            Self::Coarse(coarse) => coarse.held(),
            Self::Reference(reference) => reference.held(),
        }
    }

    /// Cubic metres a second through the partition, out of the room and in.
    pub fn through_partition(&self) -> [f64; 2] {
        match self {
            Self::Coarse(coarse) => coarse.through_partition(),
            Self::Reference(reference) => reference.through_partition(),
        }
    }

    pub fn scene(&self) -> &Scene {
        match self {
            Self::Coarse(coarse) => &coarse.scene,
            Self::Reference(reference) => reference.scene(),
        }
    }

    /// Plays the scene's acts and steps, and calls `each` after every step
    /// with the time it reached.
    pub fn play(&mut self, step: f64, mut each: impl FnMut(&Self, f64)) {
        let (acts, end) = (self.scene().acts.clone(), self.scene().seconds);
        let mut acts = acts.into_iter().peekable();
        let steps = (end / step).round() as usize;
        for turn in 0..steps {
            let now = turn as f64 * step;
            while let Some((_, act)) = acts.next_if(|(when, _)| *when <= now + 1e-9) {
                self.act(act);
            }
            self.step(step);
            each(self, now + step);
        }
    }
}
