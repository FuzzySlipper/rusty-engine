//! The air of a place for a fire that burns in it, and the heat and smoke it
//! gives back, and the weather outside ([`crate::fire`]).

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

    /// Whether a point is under water: in the session's voxels, from the
    /// corner of the first.
    pub(crate) fn drowns(&self, point: [f32; 3]) -> bool {
        let (Some(pockets), Some(water)) = (&self.snapshot.pockets, &self.snapshot.water) else {
            return false;
        };
        let edge = (self.area.subdivide as f64 * self.area.fine()) as f32;
        let point = [0, 1, 2].map(|axis| (point[axis] - self.area.min[axis] as f32) * edge);
        let sample = water.readings.sample(pockets, point);
        sample.is_some_and(|sample| sample.wet)
    }

    /// Whether water stands on a voxel of the session's or against it.
    pub(crate) fn soaks(&self, voxel: [i64; 3]) -> bool {
        // Voxels past its faces, which a film of water does not come to.
        const PAST: f32 = 0.08;
        let middle = voxel.map(|along| along as f32 + 0.5);
        (0..6).any(|face| {
            let mut point = middle;
            point[face / 2] += (0.5 + PAST) * if face % 2 == 0 { 1.0 } else { -1.0 };
            self.drowns(point)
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

    /// The wind in metres a second and the rain in millimetres a second that a
    /// place was told are outside it.
    pub(crate) fn outside(&self, place: u64) -> Option<([f32; 3], f32)> {
        let weather = self.places.get(&place)?.weather?;
        let [x, z] = weather.outside.wind.map(|along| along as f32);
        Some(([x, 0.0, z], (weather.rain * 1e3) as f32))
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
