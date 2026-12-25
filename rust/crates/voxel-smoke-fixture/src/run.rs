//! A scene played on the pockets of coarse cells or on the reference, with
//! the readings a player would take.

use std::time::{Duration, Instant};

use flow_smoke::{Accounts, Readings, Smoke, Source, AIR_CAPACITY};
use voxel_pockets::Pockets;

use crate::reference::Reference;
use crate::scene::{Act, Scene, Span, BEND, PASSAGE, ROOM, VOXEL, WALL};

/// Air, smoke and heat at one place.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    /// Grams a cubic metre.
    pub smoke: f64,
    /// Kelvin over the outside.
    pub warmth: f64,
}

/// What an edit cost: finding the pockets again, and wiring them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EditCost {
    pub cells: usize,
    pub read: Duration,
    pub wire: Duration,
}

/// The scene on coarse cells.
pub struct Coarse {
    pub scene: Scene,
    pub pockets: Pockets,
    pub smoke: Smoke,
    /// What is there since the last step or edit.
    pub readings: Readings,
    /// All the fire gives, and grams a second.
    fire: [f64; 2],
    pub edits: Vec<EditCost>,
}

impl Coarse {
    /// `side` voxels to a cell's edge.
    pub fn new(scene: Scene, side: usize) -> Self {
        let pockets = Pockets::read(&scene.voxels, side);
        let mut smoke = Smoke::new(VOXEL);
        for (material, thermal) in scene.materials.iter().enumerate() {
            smoke.set_material(&pockets, material as u8, *thermal);
        }
        Self {
            readings: smoke.readings(),
            scene,
            pockets,
            smoke,
            fire: [0.0; 2],
            edits: Vec::new(),
        }
    }

    pub fn act(&mut self, act: Act) {
        if let Act::Fire { watts, smoke } = act {
            self.fire = [watts, smoke];
            let Span(min, max) = self.scene.fire();
            let source = Source {
                min,
                max,
                watts,
                smoke,
                radiant: self.scene.variant.radiant,
                burnt: watts,
                // Too little to lift the air.
                steam: 0.01 * smoke,
            };
            self.smoke.set_source(&self.pockets, 0, Some(source));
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
        let started = Instant::now();
        self.smoke.edit(&old, &self.pockets, &change);
        self.edits.push(EditCost {
            cells: change.cells.len(),
            read,
            wire: started.elapsed(),
        });
        self.readings = self.smoke.readings();
    }

    pub fn step(&mut self, seconds: f64) {
        self.smoke.run(&self.pockets, seconds);
        self.readings = self.smoke.readings();
    }

    pub fn read(&self, voxel: [usize; 3]) -> Reading {
        let air = self.readings.air(&self.pockets, voxel);
        Reading {
            smoke: air.smoke.into(),
            warmth: air.warmth.into(),
        }
    }

    pub fn solid(&self, voxel: [usize; 3]) -> f64 {
        let solid = self.readings.solid(&self.pockets, voxel);
        solid.unwrap_or_default().into()
    }

    /// Cubic metres a second between the room's air and that beyond the
    /// partition, out of the room and into it. A pocket that holds some of
    /// both is on the side it has more of, so the cut may lie to one side of
    /// the partition and never through a pocket.
    pub fn through_partition(&self) -> [f64; 2] {
        let mut sides = std::collections::HashMap::new();
        let offset = self.scene.variant.offset;
        for (side, spans) in [&[ROOM][..], &[WALL, PASSAGE, BEND]]
            .into_iter()
            .enumerate()
        {
            for voxel in spans.iter().flat_map(|span| span.moved(offset).voxels()) {
                if let Some(pocket) = self.pockets.pocket_at(voxel) {
                    sides.entry(pocket).or_insert([0_u32; 2])[side] += 1;
                }
            }
        }
        // Neither for the air around the place.
        let room = |end: Option<_>| {
            let [room, beyond] = *sides.get(&end?)?;
            Some(room > beyond)
        };
        let mut flows = [0.0; 2];
        for (low, high, flow) in self.smoke.flows() {
            let out = match (room(low), room(high)) {
                (Some(true), Some(false)) => flow,
                (Some(false), Some(true)) => -flow,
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
                Reading { smoke, warmth }
            }
        }
    }

    /// Grams of smoke and joules in the air of some of the place's voxels.
    pub fn within(&self, spans: &[Span]) -> (f64, f64) {
        let offset = self.scene().variant.offset;
        let mut sums = (0.0, 0.0);
        for voxel in spans.iter().flat_map(|span| span.moved(offset).voxels()) {
            let reading = self.read(voxel);
            sums.0 += reading.smoke * VOXEL.powi(3);
            sums.1 += reading.warmth * AIR_CAPACITY * VOXEL.powi(3);
        }
        sums
    }

    pub fn solid(&self, voxel: [usize; 3]) -> f64 {
        match self {
            Self::Coarse(coarse) => coarse.solid(voxel),
            Self::Reference(reference) => reference.solid(voxel),
        }
    }

    pub fn accounts(&self) -> Accounts {
        match self {
            Self::Coarse(coarse) => coarse.readings.accounts,
            Self::Reference(reference) => reference.accounts,
        }
    }

    /// Grams of smoke, and joules in air and solid.
    pub fn held(&self) -> (f64, f64) {
        match self {
            Self::Coarse(coarse) => (coarse.readings.smoke, coarse.readings.heat),
            Self::Reference(reference) => {
                let (smoke, air, solid) = reference.held();
                (smoke, air + solid)
            }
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
