//! What a blast is like and has done, for others to read while it runs on.

use std::sync::Arc;

use voxel_pockets::{Node, Pockets};

use crate::{gas::OUTSIDE, Blast, Felt};

/// The air in one spot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub felt: Felt,
    /// Pa over the outside's, now.
    pub pressure: f32,
    /// m/s, now, and the fastest since the readings before.
    pub speed: [f32; 3],
    pub fastest: f32,
}

impl Reading {
    const STILL: Self = Self {
        felt: Felt::NOTHING,
        pressure: 0.0,
        speed: [0.0; 3],
        fastest: 0.0,
    };
}

/// Air that went from one cell to another since it was last asked: a fine voxel
/// of each, none past the place's edge, and cubic metres, less than nothing for
/// what went the other way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crossed {
    pub from: Option<[usize; 3]>,
    pub to: Option<[usize; 3]>,
    pub room: f64,
}

/// All the air that a blast has come to, as it was at one time.
#[derive(Debug, Clone)]
pub struct Readings {
    pockets: Arc<Pockets>,
    /// In order, each with its first voxel.
    cells: Vec<(Node, [usize; 3], Reading)>,
    /// Seconds of the blast's own time.
    pub now: f64,
}

impl Readings {
    /// The air in a fine voxel; none in solid.
    pub fn at(&self, voxel: [usize; 3]) -> Option<Reading> {
        let node = self.pockets.pocket_at(voxel)?;
        let at = self.cells.binary_search_by_key(&node, |(node, ..)| *node);
        Some(at.map_or(Reading::STILL, |at| self.cells[at].2))
    }

    pub fn pockets(&self) -> &Pockets {
        &self.pockets
    }

    /// The cells it has come to, by a voxel of each.
    pub fn cells(&self) -> impl Iterator<Item = ([usize; 3], &Reading)> {
        self.cells
            .iter()
            .map(|(_, voxel, reading)| (*voxel, reading))
    }

    /// The box of voxels round them all.
    pub fn reach(&self) -> [[usize; 3]; 2] {
        let side = self.pockets.side();
        let mut cells = self
            .cells
            .iter()
            .map(|(_, voxel, _)| voxel.map(|at| at / side));
        let first = cells
            .next()
            .map_or([[0; 3]; 2], |at| [at, at.map(|at| at + 1)]);
        let all = cells.fold(first, |[low, high], at| {
            [
                [0, 1, 2].map(|k| low[k].min(at[k])),
                [0, 1, 2].map(|k| high[k].max(at[k] + 1)),
            ]
        });
        all.map(|corner| corner.map(|along| along * side))
    }
}

impl Blast {
    pub fn readings(&mut self) -> Readings {
        let slots: Vec<u32> = self.net.slots().collect();
        let mut cells: Vec<_> = (slots.into_iter())
            .map(|slot| {
                let slot = slot as usize;
                let (air, gas) = (&mut self.net.airs[slot], &self.net.gas[slot]);
                let reading = Reading {
                    felt: self.net.felt[slot],
                    pressure: gas.over(),
                    speed: gas.speed,
                    fastest: std::mem::take(&mut air.fastest),
                };
                (air.node.expect("air in the place"), air.first, reading)
            })
            .collect();
        cells.sort_unstable_by_key(|(node, ..)| *node);
        Readings {
            pockets: self.pockets.clone(),
            cells,
            now: self.now,
        }
    }

    /// The air that crossed each opening since this was last asked.
    pub fn take_crossed(&mut self) -> Vec<Crossed> {
        self.net.take_crossed()
    }

    /// The air in one fine voxel; none in solid.
    pub fn at(&self, voxel: [usize; 3]) -> Option<Reading> {
        let slot = self.net.slot(self.pockets.pocket_at(voxel)?);
        Some(slot.map_or(Reading::STILL, |slot| {
            let slot = slot as usize;
            let gas = &self.net.gas[slot];
            Reading {
                felt: self.net.felt[slot],
                pressure: gas.pressure - OUTSIDE.pressure,
                speed: gas.speed,
                fastest: self.net.airs[slot].fastest,
            }
        }))
    }
}
