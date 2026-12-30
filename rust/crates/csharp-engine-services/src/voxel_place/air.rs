//! The air of a place for a fire that burns in it, and the heat and smoke it
//! gives back, and the weather outside ([`crate::fire`]).

use std::sync::Arc;

use csharp_engine_abi::NativeSpatialSessionHandle;
use flow_smoke::{Puff, Reading};
use voxel_pockets::{Label, Node, Pockets};

use super::{
    smoke::SmokeSnapshot,
    space::{Area, Solid},
    water::WaterSnapshot,
    worker::{Moment, Reading as VoxelReading},
    RuntimeVoxelPlaceBridge,
};

/// Heat, smoke and steam for what is at a voxel of the session's: the body of air, or
/// the wall.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Gift {
    pub(crate) at: [i64; 3],
    pub(crate) joules: f64,
    pub(crate) smoke: f64,
    /// Joules burnt there, which use the air up.
    pub(crate) burnt: f64,
    /// Grams.
    pub(crate) steam: f64,
}

/// A solid as it stands among the session's voxels, in those.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Standing {
    pub(crate) id: u64,
    /// No other solid of any place ever has this.
    pub(crate) number: u64,
    pub(crate) middle: [f64; 3],
    pub(crate) axes: [[f64; 3]; 3],
    pub(crate) half: [f64; 3],
    pub(crate) slot: u16,
}

/// A place as its workers last left it. What flows there may go by an earlier
/// reading of the voxels than `reading`.
#[derive(Debug, Clone)]
pub(crate) struct PlaceAir {
    pub(super) area: Area,
    pub(super) reading: Option<Arc<VoxelReading>>,
    smoke: Option<Arc<Moment<SmokeSnapshot>>>,
    pub(super) water: Option<Arc<Moment<WaterSnapshot>>>,
}

pub(super) fn same<T>(one: &Option<Arc<T>>, other: &Option<Arc<T>>) -> bool {
    one.as_ref().map(Arc::as_ptr) == other.as_ref().map(Arc::as_ptr)
}

impl PlaceAir {
    pub(crate) fn is(&self, other: &Self) -> bool {
        same(&self.reading, &other.reading)
            && same(&self.smoke, &other.smoke)
            && same(&self.water, &other.water)
    }

    /// The fine voxel in the middle of one of the session's.
    pub(crate) fn voxel(&self, address: [i64; 3]) -> Option<[usize; 3]> {
        let mut voxel = [0; 3];
        for axis in 0..3 {
            let from = address[axis] - self.area.min[axis];
            if !(0..self.area.size[axis] as i64).contains(&from) {
                return None;
            }
            voxel[axis] =
                from as usize * self.area.subdivide / self.area.coarsen + self.area.subdivide / 2;
        }
        Some(voxel)
    }

    /// The voxel of the session's that a fine one is of (its low corner when
    /// coarsened).
    pub(crate) fn address(&self, voxel: [usize; 3]) -> [i64; 3] {
        let area = &self.area;
        [0, 1, 2].map(|axis| area.min[axis] + (voxel[axis] * area.coarsen / area.subdivide) as i64)
    }

    /// Whether a point is under water: in the session's voxels, from the
    /// corner of the first.
    pub(crate) fn drowns(&self, point: [f32; 3]) -> bool {
        let water = self.water.as_ref();
        let both = water.and_then(|moment| Some((&moment.reading.pockets, moment.of.as_ref()?)));
        let Some((pockets, water)) = both else {
            return false;
        };
        let edge = self.area.voxel as f32;
        let point = [0, 1, 2].map(|axis| (point[axis] - self.area.min[axis] as f32) * edge);
        let sample = water.readings.sample(pockets, point);
        sample.is_some_and(|sample| sample.wet)
    }

    /// The cells of the place that water stands in.
    pub(crate) fn wet_cells(&self) -> Wet {
        let water = self.water.as_ref();
        let both = water.and_then(|moment| Some((&moment.reading.pockets, moment.of.as_ref()?)));
        let mut cells = Vec::new();
        if let Some((pockets, water)) = both {
            cells.resize(pockets.cell_count(), false);
            for wet in water
                .readings
                .wet()
                .iter()
                .filter(|wet| wet.surface.is_some())
            {
                cells[wet.node.cell as usize] = true;
            }
        }
        Wet(cells)
    }

    /// Whether water stands in the cells that a box of the session's voxels,
    /// both corners in it, lies in.
    pub(crate) fn is_wet(&self, Wet(cells): &Wet, min: [i64; 3], max: [i64; 3]) -> bool {
        let size = self.area.size.map(|along| along as i64);
        let within = |axis: usize| {
            let along = |of: [i64; 3]| of[axis] - self.area.min[axis];
            (along(min).max(0), along(max).min(size[axis] - 1))
        };
        let spans = [within(0), within(1), within(2)];
        if cells.is_empty() || spans.iter().any(|(first, last)| first > last) {
            return false;
        }
        let Area {
            subdivide,
            coarsen,
            side,
            ..
        } = self.area;
        let span = side * coarsen;
        let [xs, ys, zs] = spans.map(|(first, last)| {
            first as usize * subdivide / span..=(last as usize * subdivide + subdivide - 1) / span
        });
        let [wide, high, _] = self.area.cells();
        zs.into_iter().any(|z| {
            let mut rows = ys.clone().map(|y| wide * (y + high * z));
            rows.any(|row| cells[row + xs.start()..=row + xs.end()].contains(&true))
        })
    }

    /// Whether water stands on a voxel of the session's or against it.
    #[cfg(test)]
    pub(crate) fn soaks(&self, wet: &Wet, voxel: [i64; 3]) -> bool {
        self.soaks_block(wet, voxel, 1)
    }

    /// Whether water stands on or against a `coarsen³` block of session voxels
    /// starting at `low`.
    pub(crate) fn soaks_block(&self, wet: &Wet, low: [i64; 3], coarsen: u32) -> bool {
        // Fraction of a block past its faces, which a film of water does not come to.
        const PAST: f32 = 0.08;
        let k = i64::from(coarsen.max(1));
        let min = low.map(|along| along - 1);
        let max = low.map(|along| along + k);
        if !self.is_wet(wet, min, max) {
            return false;
        }
        let kf = k as f32;
        let middle = low.map(|along| along as f32 + 0.5 * kf);
        (0..6).any(|face| {
            let mut point = middle;
            point[face / 2] += (0.5 + PAST) * kf * if face % 2 == 0 { 1.0 } else { -1.0 };
            self.drowns(point)
        })
    }

    /// The pockets that the air of the place is of.
    fn airy(&self) -> Option<&Arc<Pockets>> {
        let smoke = self.smoke.as_ref();
        smoke.map_or(self.pockets(), |moment| Some(&moment.reading.pockets))
    }

    /// Numbers the cells of a `side³` cube starting at `corner` (in session
    /// voxels) with `step` session voxels per cell along each axis, x first,
    /// then y, then z. `number` gives the number of each body of air and part
    /// of a wall that is there; what is out of the place, or has a number, is
    /// left as it is.
    pub(crate) fn number(
        &self,
        corner: [i64; 3],
        side: usize,
        step: usize,
        numbers: &mut [Option<u16>],
        mut number: impl FnMut(Part) -> u16,
    ) {
        let Some(pockets) = self.airy() else { return };
        let step = step.max(1);
        let half = (step / 2) as i64;
        let mut last = None;
        let mut known: Vec<((u32, Label), u16)> = Vec::new();
        for (index, has) in numbers.iter_mut().enumerate() {
            let within = [index % side, index / side % side, index / (side * side)];
            let at = [0, 1, 2].map(|axis| corner[axis] + (within[axis] * step) as i64 + half);
            let Some(voxel) = self.voxel(at).filter(|_| has.is_none()) else {
                continue;
            };
            let (cell, label) = pockets.label_at(voxel);
            // Most are of the same as the one before.
            let of = |known: &&((u32, Label), u16)| known.0 == (cell, label);
            let (_, is) = *last.insert(
                (last.as_ref().filter(of).copied())
                    .or_else(|| known.iter().rev().find(of).copied())
                    .unwrap_or_else(|| {
                        known.push(((cell, label), number(Part { cell, label, at })));
                        known[known.len() - 1]
                    }),
            );
            *has = Some(is);
        }
    }

    /// The air of a part of the place; still and clean in a wall.
    pub(crate) fn air_of(&self, part: &Part) -> Reading {
        let smoke = self.smoke.as_ref().and_then(|moment| moment.of.as_ref());
        match (smoke, part.label) {
            (Some(smoke), Label::Pocket(index)) => smoke.air_in(Node {
                cell: part.cell,
                index,
            }),
            _ => Reading::default(),
        }
    }

    /// Whether the parts of the place are those they were; if they may be
    /// others, the corners of the session's voxels in which.
    pub(crate) fn parted_since(&self, was: &Self) -> Option<Vec<[[i64; 3]; 2]>> {
        let (Some(is), Some(before)) = (self.airy(), was.airy()) else {
            return (self.airy().is_none() && was.airy().is_none()).then(Vec::new);
        };
        if self.area != was.area {
            return None;
        }
        if Arc::ptr_eq(is, before) {
            return Some(Vec::new());
        }
        let side = self.area.side;
        let extra = self.area.coarsen.saturating_sub(1) as i64;
        let cells = is.read_since(before).map(|cell| {
            let low = is.cell_place(cell).map(|along| along * side);
            [
                self.address(low),
                self.address(low.map(|along| along + side - 1))
                    .map(|along| along + extra),
            ]
        });
        Some(cells.collect())
    }
}

/// The cells of a place that water stands in, by number; none in one without
/// any.
#[derive(Debug, Default)]
pub(crate) struct Wet(Vec<bool>);

/// A body of air of a place or a part of its walls, with a voxel of the
/// session's in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Part {
    cell: u32,
    label: Label,
    pub(crate) at: [i64; 3],
}

impl RuntimeVoxelPlaceBridge {
    pub(crate) fn air(&self, place: u64) -> Option<PlaceAir> {
        self.places.get(&place).map(|place| PlaceAir {
            area: place.area,
            reading: place.reading.clone(),
            smoke: place.smoke.latest.clone(),
            water: place.water.latest.clone(),
        })
    }

    /// The wind in metres a second and the rain in millimetres a second that a
    /// place was told are outside it.
    pub(crate) fn outside(&self, place: u64) -> Option<([f32; 3], f32)> {
        let weather = self.places.get(&place)?.weather?;
        let [x, z] = weather.outside.wind.map(|along| along as f32);
        Some(([x, 0.0, z], (weather.rain * 1e3) as f32))
    }

    /// How often the solids of a place changed, if it lives.
    pub(crate) fn solids_revision(&self, place: u64) -> Option<u64> {
        self.places.get(&place).map(|place| place.solids_revision)
    }

    /// The solids set in a place.
    pub(crate) fn solids(&self, place: u64) -> impl Iterator<Item = Standing> + '_ {
        let place = self.places.get(&place).into_iter();
        place.flat_map(|place| {
            let Area {
                min,
                subdivide,
                coarsen,
                ..
            } = place.area;
            let voxels = coarsen as f64 / subdivide as f64;
            let solids = place.solids.iter();
            solids.map(move |(id, (number, solid))| {
                let Solid { centre, half, .. } = *solid;
                Standing {
                    id: *id,
                    number: *number,
                    middle: [0, 1, 2].map(|axis| min[axis] as f64 + centre[axis] * voxels),
                    axes: solid.axes,
                    half: half.map(|half| half * voxels),
                    slot: solid.material,
                }
            })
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
        let Area {
            min,
            subdivide,
            coarsen,
            ..
        } = place.area;
        let puffs = gifts.iter().map(|gift| {
            let at = [0, 1, 2].map(|axis| (gift.at[axis] - min[axis]) as usize);
            let at = at.map(|along| along * subdivide / coarsen + subdivide / 2);
            Puff {
                min: at,
                max: at.map(|along| along + 1),
                joules: gift.joules,
                smoke: gift.smoke,
                burnt: gift.burnt,
                steam: gift.steam,
            }
        });
        place.smokes = true;
        place.smoke.change(|changes| changes.of.puff(puffs));
    }
}
