//! What a blast is like and has done, for others to read while it runs on.

use std::sync::Arc;

use rayon::prelude::*;
use voxel_pockets::{Node, Pockets};

use crate::{gas::OUTSIDE, Blast, Felt, TOGETHER};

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
    cells: Arc<Vec<(Node, [usize; 3], Reading)>>,
    /// The nodes alone, to look one up in: hundreds of bodies do each step.
    nodes: Arc<[Node]>,
    /// Seconds of the blast's own time.
    pub now: f64,
}

impl Readings {
    /// The air in a fine voxel; none in solid.
    pub fn at(&self, voxel: [usize; 3]) -> Option<Reading> {
        let node = self.pockets.pocket_at(voxel)?;
        Some(self.of(node).copied().unwrap_or(Reading::STILL))
    }

    /// The air of a pocket it has come to.
    fn of(&self, node: Node) -> Option<&Reading> {
        let at = self.nodes.binary_search(&node).ok()?;
        Some(&self.cells[at].2)
    }

    /// What was felt in a fine voxel by now, and by the time of `was`; none in
    /// solid.
    pub fn felt_since<'a>(
        &'a self,
        was: Option<&'a Self>,
        voxel: [usize; 3],
    ) -> Option<(&'a Felt, &'a Felt)> {
        let node = self.pockets.pocket_at(voxel)?;
        let was = was.and_then(|was| {
            let same = Arc::ptr_eq(&self.pockets, &was.pockets);
            was.of(if same {
                node
            } else {
                was.pockets.pocket_at(voxel)?
            })
        });
        let [now, was] = [self.of(node), was].map(|reading| match reading {
            Some(reading) => &reading.felt,
            None => &Felt::NOTHING,
        });
        Some((now, was))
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

    /// The same, each with how it was in earlier readings, if it was in them.
    pub fn since<'a>(
        &'a self,
        was: Option<&'a Self>,
    ) -> impl Iterator<Item = ([usize; 3], &'a Reading, Option<Reading>)> {
        // Of the same pockets both are in the same order.
        let like = was.filter(|was| Arc::ptr_eq(&was.pockets, &self.pockets));
        let mut before = like.map_or(&[][..], |was| &was.cells).iter().peekable();
        self.cells.iter().map(move |(node, voxel, reading)| {
            let was = match like {
                Some(_) => {
                    while before.next_if(|(before, ..)| before < node).is_some() {}
                    before
                        .next_if(|(before, ..)| before == node)
                        .map(|(.., was)| *was)
                }
                None => was.and_then(|was| was.at(*voxel)),
            };
            (*voxel, reading, was)
        })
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
        self.net.put_in_order();
        let net = &self.net;
        let cells = (net.order.par_iter().with_min_len(TOGETHER))
            .map(|(node, slot)| {
                let gas = &net.gas[*slot as usize];
                let felt = net.felt(*slot);
                let reading = Reading {
                    felt,
                    pressure: gas.over(),
                    speed: gas.speed,
                    fastest: felt.fastest,
                };
                (*node, net.airs[*slot as usize].first, reading)
            })
            .collect::<Vec<_>>();
        let nodes = net.order.iter().map(|(node, _)| *node).collect();
        for slot in &self.net.reached {
            self.net.felt[*slot as usize].fastest = 0.0;
        }
        Readings {
            pockets: self.pockets.clone(),
            cells: Arc::new(cells),
            nodes,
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
                felt: self.net.felt(slot as u32),
                pressure: gas.pressure - OUTSIDE.pressure,
                speed: gas.speed,
                fastest: self.net.felt[slot].fastest,
            }
        }))
    }
}
