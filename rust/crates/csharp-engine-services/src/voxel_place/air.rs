//! The air of a place for a fire that burns in it, and the heat and smoke it
//! gives back ([`crate::fire`]).

use std::sync::Arc;

use csharp_engine_abi::NativeSpatialSessionHandle;
use flow_smoke::{Puff, Reading};

use super::{space::Area, RuntimeVoxelPlaceBridge, Snapshot};

/// Heat and smoke for what is at a voxel of the session's: the body of air, or
/// the wall.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Gift {
    pub(crate) at: [i64; 3],
    pub(crate) joules: f64,
    pub(crate) smoke: f64,
    /// Joules burnt there, which use the air up.
    pub(crate) burnt: f64,
}

/// A place as its worker last left it.
#[derive(Debug, Clone)]
pub(crate) struct PlaceAir {
    pub(super) area: Area,
    pub(super) snapshot: Arc<Snapshot>,
}

impl PlaceAir {
    pub(crate) fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.snapshot, &other.snapshot)
    }

    /// The fine voxel in the middle of one of the session's.
    pub(crate) fn voxel(&self, address: [i64; 3]) -> Option<[usize; 3]> {
        let mut voxel = [0; 3];
        for axis in 0..3 {
            let from = address[axis] - self.area.min[axis];
            if !(0..self.area.size[axis] as i64).contains(&from) {
                return None;
            }
            voxel[axis] = from as usize * self.area.subdivide + self.area.subdivide / 2;
        }
        Some(voxel)
    }

    /// The air at a voxel of the session's; none outside the place.
    pub(crate) fn at(&self, address: [i64; 3]) -> Option<Reading> {
        let voxel = self.voxel(address)?;
        Some(match (&self.snapshot.pockets, &self.snapshot.smoke) {
            (Some(pockets), Some(smoke)) => smoke.air(pockets, voxel),
            _ => Reading::default(),
        })
    }

    /// The body of air or the part of a wall a voxel of the session's is of, as
    /// a number no other has; none outside the place.
    pub(crate) fn part(&self, address: [i64; 3]) -> Option<(bool, u32, u16)> {
        let voxel = self.voxel(address)?;
        let pockets = self.snapshot.pockets.as_ref()?;
        let node = |node: voxel_pockets::Node| (node.cell, node.index);
        let (cell, index, air) = match pockets.pocket_at(voxel).map(node) {
            Some((cell, index)) => (cell, index, true),
            None => {
                let (cell, index) = pockets.part_at(voxel).map(node)?;
                (cell, index, false)
            }
        };
        Some((air, cell, index))
    }
}

impl RuntimeVoxelPlaceBridge {
    pub(crate) fn air(&self, place: u64) -> Option<PlaceAir> {
        self.places.get(&place).map(|place| PlaceAir {
            area: place.area,
            snapshot: place.latest.clone(),
        })
    }

    /// The session that a place is of, if it lives.
    pub(crate) fn session(&self, place: u64) -> Option<NativeSpatialSessionHandle> {
        self.places.get(&place).map(|place| place.session)
    }

    /// Puts heat and smoke into a place, if it still lives.
    pub(crate) fn give(&mut self, place: u64, gifts: &[Gift]) {
        let Some(place) = self.places.get_mut(&place) else {
            return;
        };
        let Area { min, subdivide, .. } = place.area;
        let puffs = gifts.iter().map(|gift| {
            let at = [0, 1, 2].map(|axis| (gift.at[axis] - min[axis]) as usize);
            let at = at.map(|along| along * subdivide + subdivide / 2);
            Puff {
                min: at,
                max: at.map(|along| along + 1),
                joules: gift.joules,
                smoke: gift.smoke,
                burnt: gift.burnt,
            }
        });
        place.smokes = true;
        place.change(|changes| changes.smoke.puff(puffs));
    }
}
