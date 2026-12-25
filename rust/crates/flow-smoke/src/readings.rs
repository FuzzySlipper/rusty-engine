//! What a place holds after a run, to be read on another thread.

use std::{collections::BTreeMap, sync::Arc};

use voxel_pockets::{Node, Pocket, Pockets};

use crate::{network::Index, transport::Accounts, Thermal};

/// Air at one place.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    /// Grams a cubic metre.
    pub smoke: f32,
    /// Kelvin over the outside.
    pub warmth: f32,
    /// Joules burnt in a cubic metre of it, of the [`crate::BREATH`] that
    /// fresh air has in it.
    pub burnt: f32,
    /// Grams of steam a cubic metre that show: droplets, over what air as warm
    /// takes in.
    pub mist: f32,
    /// Metres a second.
    pub flow: [f32; 3],
    /// The share of the air's room that is under water. What there is of the
    /// rest is over it.
    pub water: f32,
}

/// Less than this of a layer over the water is none.
const FILM: f64 = 1e-4;

/// How much of a pocket's layer of voxels is over the water in it, which fills
/// so much of the pocket from its floor up.
pub(crate) fn dry(pocket: &Pocket, water: f32, layer: usize) -> f64 {
    if water == 0.0 {
        return 1.0;
    }
    let own = f64::from(pocket.by_layer[layer]);
    let below: f64 = (pocket.by_layer[..layer].iter())
        .copied()
        .map(f64::from)
        .sum();
    let under = f64::from(water) * f64::from(pocket.voxels) - below;
    let dry = 1.0 - (under / own).clamp(0.0, 1.0);
    if dry < FILM {
        0.0
    } else {
        dry
    }
}

/// The air of a box of voxels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Room {
    /// Voxels of air in it that are not under water.
    pub voxels: f64,
    /// Grams of smoke, and of the steam that shows.
    pub smoke: f64,
    pub mist: f64,
    /// Kelvin over the outside, over all its air.
    pub warmth: f64,
    /// The most of any of its air.
    pub densest: f32,
    pub warmest: f32,
    /// Metres a second, of all its air taken together and the most of any.
    pub flow: [f64; 3],
    pub fastest: f32,
}

/// The state of a place's air and solids, shared with whoever reads it.
#[derive(Debug, Clone, Default)]
pub struct Readings {
    pub(crate) airs: Vec<Reading>,
    pub(crate) solids: Vec<f32>,
    pub(crate) air_of: Arc<Index>,
    pub(crate) solid_of: Arc<Index>,
    pub(crate) resting: Arc<BTreeMap<u32, Arc<[f64]>>>,
    pub(crate) materials: Arc<Vec<Thermal>>,
    /// Metres along a voxel's side.
    pub(crate) edge: f64,
    pub accounts: Accounts,
    /// Grams of smoke in the air, joules over the outside in air and solid,
    /// joules burnt in the air that is still there, and grams of steam in it,
    /// what does not show too.
    pub smoke: f64,
    pub heat: f64,
    pub burnt: f64,
    pub steam: f64,
    /// Cells something happens in, and the bodies of air among them.
    pub cells: u32,
    pub nodes: u32,
}

impl Readings {
    /// The air a voxel is part of, be the voxel itself over the water in it or
    /// under; still and clean where it is solid.
    pub fn air(&self, pockets: &Pockets, voxel: [usize; 3]) -> Reading {
        (pockets.pocket_at(voxel)).map_or(Reading::default(), |pocket| self.air_in(pocket))
    }

    /// The air of a pocket of the space that this is a reading of.
    pub fn air_in(&self, pocket: Node) -> Reading {
        if self.air_of.is_empty() {
            return Reading::default();
        }
        let slot = self.air_of.slot(pocket);
        slot.map_or(Reading::default(), |slot| self.airs[slot])
    }

    /// The air a voxel is part of and how much of the voxel is over the water
    /// there; none where it is solid.
    fn over(&self, pockets: &Pockets, voxel: [usize; 3]) -> Option<(Reading, f64)> {
        let node = pockets.pocket_at(voxel)?;
        let reading = self.air(pockets, voxel);
        let pocket = &pockets.pockets(node.cell)[usize::from(node.index)];
        let dry = dry(pocket, reading.water, voxel[1] % pockets.side());
        Some((reading, dry))
    }

    /// How far the solid a voxel is part of is over the outside, in kelvin.
    pub fn solid(&self, pockets: &Pockets, voxel: [usize; 3]) -> Option<f32> {
        let part = pockets.part_at(voxel)?;
        if self.solid_of.is_empty() {
            return Some(0.0);
        }
        if let Some(slot) = self.solid_of.slot(part) {
            return Some(self.solids[slot]);
        }
        let held = self.resting.get(&part.cell);
        let heat = held.map_or(0.0, |heats| heats[usize::from(part.index)]);
        let facts = &pockets.parts(part.cell)[usize::from(part.index)];
        let volume = f64::from(facts.voxels) * self.edge.powi(3);
        Some((heat / (volume * self.materials[usize::from(facts.material)].capacity)) as f32)
    }

    /// The air of the voxels from `min` up to but not with `max`. A cell that
    /// is in it whole counts by its pockets, another voxel by voxel; what is
    /// under water does not count.
    pub fn room(&self, pockets: &Pockets, min: [usize; 3], max: [usize; 3]) -> Room {
        let mut room = Room::default();
        let voxel = self.edge.powi(3);
        let mut heat = 0.0;
        let mut carried = [0.0; 3];
        let mut add = |reading: Reading, voxels: f64| {
            if voxels == 0.0 {
                return;
            }
            let volume = voxels * voxel;
            // Air may be colder than the outside, all of it too.
            room.warmest = match room.voxels > 0.0 {
                true => room.warmest.max(reading.warmth),
                false => reading.warmth,
            };
            room.voxels += voxels;
            room.smoke += f64::from(reading.smoke) * volume;
            room.mist += f64::from(reading.mist) * volume;
            heat += f64::from(reading.warmth) * volume;
            room.densest = room.densest.max(reading.smoke);
            let flow = reading.flow.map(f64::from);
            for (carried, along) in carried.iter_mut().zip(flow) {
                *carried += along * volume;
            }
            let speed = flow.iter().map(|part| part * part).sum::<f64>().sqrt();
            room.fastest = room.fastest.max(speed as f32);
        };
        let side = pockets.side();
        for cell in pockets.cells_of(min, max) {
            let low = pockets.cell_place(cell).map(|along| along * side);
            let from = [0, 1, 2].map(|axis| low[axis].max(min[axis]));
            let to = [0, 1, 2].map(|axis| (low[axis] + side).min(max[axis]));
            if (0..3).all(|axis| to[axis] - from[axis] == side) {
                for (index, pocket) in pockets.pockets(cell).iter().enumerate() {
                    let slot = (!self.air_of.is_empty()).then(|| self.air_of.cell(cell)[index]);
                    let reading = slot.map_or(Reading::default(), |at| self.airs[at as usize]);
                    let dry = 1.0 - f64::from(reading.water);
                    add(reading, f64::from(pocket.voxels) * dry);
                }
                continue;
            }
            for z in from[2]..to[2] {
                for y in from[1]..to[1] {
                    for x in from[0]..to[0] {
                        if let Some((reading, dry)) = self.over(pockets, [x, y, z]) {
                            add(reading, dry);
                        }
                    }
                }
            }
        }
        if room.voxels > 0.0 && voxel > 0.0 {
            room.warmth = heat / (room.voxels * voxel);
            room.flow = carried.map(|along| along / (room.voxels * voxel));
        }
        room
    }

    /// The air of one whole cell.
    pub fn cell(&self, pockets: &Pockets, cell: u32) -> Room {
        let side = pockets.side();
        let low = pockets.cell_place(cell).map(|along| along * side);
        self.room(pockets, low, low.map(|along| along + side))
    }

    /// Grams of smoke, and of steam that shows, in a square metre of the way
    /// from one point to another, both in voxels from the place's corner. Solid
    /// and water on the way hold none.
    pub fn along(&self, pockets: &Pockets, from: [f64; 3], to: [f64; 3]) -> [f64; 2] {
        let size = pockets.dims().map(|cells| cells * pockets.side());
        let way = [0, 1, 2].map(|axis| to[axis] - from[axis]);
        let length = way.iter().map(|along| along * along).sum::<f64>().sqrt();
        // Twice in a voxel of the longest way: smoke has no finer edges.
        let steps = (length * 2.0).ceil().max(1.0);
        let mut sum = [0.0; 2];
        for step in 0..steps as usize {
            let share = (step as f64 + 0.5) / steps;
            let at = [0, 1, 2].map(|axis| from[axis] + way[axis] * share);
            if (0..3).all(|axis| at[axis] >= 0.0 && at[axis] < size[axis] as f64) {
                let over = self.over(pockets, at.map(|along| along as usize));
                // A point of the line is over the water in its voxel or under.
                if let Some((air, _)) = over.filter(|(_, dry)| at[1].fract() >= 1.0 - dry) {
                    for (sum, grams) in sum.iter_mut().zip([air.smoke, air.mist]) {
                        *sum += f64::from(grams);
                    }
                }
            }
        }
        sum.map(|sum| sum * length * self.edge / steps)
    }
}
