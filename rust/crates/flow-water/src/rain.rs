//! Rain, on what holds it.
//!
//! It falls straight down on the highest solid of each column of voxels, and
//! counts only where a basin keeps it: a room with a hole in its roof, a yard,
//! a crater, a roof with a parapet. What falls on open ground runs off as the
//! weather's own and is no water of the place.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};

use voxel_pockets::{Change, Pockets, Sky};

use crate::{space::NodeId, Water};

/// How deep a basin is that keeps the rain, in metres.
const BASIN: f32 = 0.5;
/// It comes in portions of so many metres, a hundredth of a millimetre, for
/// what falls to spread and rest between them.
const PORTION: f64 = 1.0e-5;

#[derive(Debug, Clone)]
pub(crate) struct Rain {
    /// Metres a second.
    rate: f64,
    sky: Sky,
    /// What it falls into, and on how many square metres.
    nodes: Vec<(NodeId, f64)>,
    /// Portions that are due, whole and parts.
    due: f64,
}

impl Rain {
    /// Finds what it falls into.
    fn look(&mut self, pockets: &Pockets, water: &Water) {
        let side = pockets.side();
        let [wide, high, deep] = pockets.dims().map(|cells| cells * side);
        let edge = water.space.edge();
        let least = (BASIN / edge).ceil() as usize;
        let spill = spill(&self.sky, [wide, deep]);
        let mut nodes: BTreeMap<NodeId, f64> = BTreeMap::new();
        for z in 0..deep {
            for x in 0..wide {
                let floor = self.sky.solid(x, z);
                if floor >= high || spill[x + wide * z] < floor + least {
                    continue;
                }
                if let Some(pocket) = pockets.pocket_at([x, floor, z]) {
                    *nodes.entry(water.space.id(pocket)).or_default() += f64::from(edge * edge);
                }
            }
        }
        self.nodes = nodes.into_iter().collect();
    }
}

/// How high water stands in each column before it runs off over the edge.
fn spill(sky: &Sky, [wide, deep]: [usize; 2]) -> Vec<usize> {
    let mut level = vec![usize::MAX; wide * deep];
    let mut next = BinaryHeap::new();
    for z in 0..deep {
        for x in 0..wide {
            if x == 0 || z == 0 || x + 1 == wide || z + 1 == deep {
                level[x + wide * z] = sky.solid(x, z);
                next.push(Reverse((sky.solid(x, z), x, z)));
            }
        }
    }
    while let Some(Reverse((over, x, z))) = next.pop() {
        let beside = [
            (x.wrapping_sub(1), z),
            (x + 1, z),
            (x, z.wrapping_sub(1)),
            (x, z + 1),
        ];
        for (x, z) in beside {
            if x < wide && z < deep && level[x + wide * z] == usize::MAX {
                let stands = over.max(sky.solid(x, z));
                level[x + wide * z] = stands;
                next.push(Reverse((stands, x, z)));
            }
        }
    }
    level
}

impl Water {
    /// Lets it rain so many metres a second; 0 stops it.
    pub fn set_rain(&mut self, pockets: &Pockets, rate: f64) {
        match &mut self.rain {
            _ if rate <= 0.0 => self.rain = None,
            Some(rain) => rain.rate = rate,
            None => {
                let mut rain = Rain {
                    rate,
                    sky: Sky::read(pockets, 1),
                    nodes: Vec::new(),
                    due: 0.0,
                };
                rain.look(pockets, self);
                self.rain = Some(rain);
            }
        }
    }

    /// Whether it rains into the place.
    pub fn rained_on(&self) -> bool {
        (self.rain.as_ref()).is_some_and(|rain| !rain.nodes.is_empty())
    }

    pub(crate) fn read_rain(&mut self, pockets: &Pockets, change: &Change) {
        if let Some(mut rain) = self.rain.take() {
            // The nodes of an edited cell are others, whatever its columns.
            rain.sky.edit(pockets, change);
            rain.look(pockets, self);
            self.rain = Some(rain);
        }
    }

    pub(crate) fn run_rain(&mut self, dt: f32) {
        let Some(mut rain) = self.rain.take() else {
            return;
        };
        let before = rain.due;
        rain.due += rain.rate * f64::from(dt) / PORTION;
        // Each at its own time, for it not to come down everywhere at once.
        let count = rain.nodes.len() as f64;
        for (index, (node, area)) in rain.nodes.iter().enumerate() {
            let own = index as f64 / count;
            let portions = (rain.due + own).floor() - (before + own).floor();
            if portions > 0.0 {
                let volume = portions * PORTION * area;
                self.add(*node, volume);
                self.account.given += volume;
            }
        }
        rain.due = rain.due.fract();
        self.rain = Some(rain);
    }
}
