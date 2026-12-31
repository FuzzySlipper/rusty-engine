//! A place's smoke on an even grid, for a picture of it. A pocket's air is
//! all alike; here it goes over into its neighbours' instead of stopping at
//! the side they share, and never through solid.

use std::ops::Range;

use voxel_pockets::Pockets;

use crate::{readings::dry, Reading, Readings};

/// What a picture is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    Smoke,
    /// The steam that shows.
    Mist,
}

impl Shows {
    fn of(self, air: &Reading) -> f32 {
        match self {
            Self::Smoke => air.smoke,
            Self::Mist => air.mist,
        }
    }

    /// Grams a cubic metre: ten metres of thinner smoke or steam hide less
    /// than a thirtieth of what is behind.
    fn least(self) -> f32 {
        match self {
            Self::Smoke => 3e-4,
            Self::Mist => 5e-3,
        }
    }
}
/// Turns of the spreading. Each reaches half a cell, and two of them make a
/// step from cell to cell an even slope.
const TURNS: usize = 2;

/// The smoke and draught of a place on a grid of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    pub cells: [usize; 3],
    /// Each cell's draught, metres a second, and smoke, grams in a cubic
    /// metre of the whole cell; x fastest, then y, then z. All of them
    /// together hold the smoke the place does, but for what thins out where
    /// the place is open to the outside.
    pub values: Vec<[f32; 4]>,
}

impl Drawn {
    /// A grid's cells over `voxels`, `per` of them a side; the last may reach
    /// past the place.
    pub fn cells(voxels: [usize; 3], per: usize) -> [usize; 3] {
        voxels.map(|along| along.div_ceil(per))
    }

    fn strides(&self) -> [usize; 3] {
        [1, self.cells[0], self.cells[0] * self.cells[1]]
    }

    /// Takes each stretch of open cells along an axis over into itself,
    /// within `reach` cells; its ends send back what would leave it.
    fn spread(
        &mut self,
        open: &[bool],
        span: &[Range<usize>; 3],
        axis: usize,
        reach: usize,
        work: &mut Work,
    ) {
        let strides = self.strides();
        let stride = strides[axis];
        // Neighbouring lines one after the other: they share cache lines.
        let [near, far] = [[1, 2], [0, 2], [0, 1]][axis];
        for v in span[far].clone() {
            for u in span[near].clone() {
                let line = u * strides[near] + v * strides[far];
                work.run.clear();
                let mut some = false;
                for along in span[axis].start..=span[axis].end {
                    let at = line + along * stride;
                    if along < span[axis].end && open[at] {
                        let value = self.values[at];
                        some |= value[3] > 0.0;
                        work.run.push(value);
                    } else if !work.run.is_empty() {
                        if some {
                            let start = at - work.run.len() * stride;
                            let to = self.values[start..].iter_mut().step_by(stride);
                            work.average(reach, to);
                        }
                        work.run.clear();
                        some = false;
                    }
                }
            }
        }
    }
}

/// Thins the smoke to nothing over the last `reach` cells before a side of
/// the place that is open there: the picture ends at it, and would end in a
/// flat cut.
fn thin(drawn: &mut Drawn, open: &[bool], reach: usize) {
    let (cells, strides) = (drawn.cells, drawn.strides());
    for axis in 0..3 {
        let [near, far] = [[1, 2], [0, 2], [0, 1]][axis];
        let count = cells[axis];
        for v in 0..cells[far] {
            for u in 0..cells[near] {
                let line = u * strides[near] + v * strides[far];
                for last in [false, true] {
                    for step in 0..reach.min(count) {
                        let along = if last { count - 1 - step } else { step };
                        let at = line + along * strides[axis];
                        if !open[at] {
                            break;
                        }
                        drawn.values[at][3] *= (step as f32 + 0.5) / reach as f32;
                    }
                }
            }
        }
    }
}

/// One stretch at a time.
#[derive(Default)]
struct Work {
    run: Vec<[f32; 4]>,
    sums: Vec<[f32; 4]>,
}

impl Work {
    /// The mean of the run's values within `reach` of each, its ends
    /// mirrored. All of them together are what the run held.
    fn average<'a>(&mut self, reach: usize, to: impl Iterator<Item = &'a mut [f32; 4]>) {
        let Self { run, sums } = self;
        let count = run.len();
        let reach = reach.min(count);
        let mut sum = [0.0; 4];
        sums.clear();
        sums.push(sum);
        let mirrored = (run[..reach].iter().rev())
            .chain(&*run)
            .chain(run[count - reach..].iter().rev());
        sums.extend(mirrored.map(|[a, b, c, d]| {
            sum = [sum[0] + a, sum[1] + b, sum[2] + c, sum[3] + d];
            sum
        }));
        let window = 2 * reach + 1;
        let share = 1.0 / window as f32;
        for ((to, before), after) in to.zip(&*sums).zip(&sums[window..]) {
            *to = [0, 1, 2, 3].map(|axis| (after[axis] - before[axis]) * share);
        }
    }
}

impl Readings {
    /// The place's smoke or steam on a grid whose cells are `per` voxels a
    /// side; none while there is none to see.
    pub fn drawn(&self, pockets: &Pockets, per: usize, shows: Shows) -> Option<Drawn> {
        if self.air_of.is_empty() {
            return None;
        }
        let (side, dims) = (pockets.side(), pockets.dims());
        let (mut low, mut high) = (dims, [0; 3]);
        for cell in 0..pockets.cell_count() as u32 {
            let slots = self.air_of.cell(cell);
            if slots
                .iter()
                .any(|slot| shows.of(&self.airs[*slot as usize]) >= shows.least())
            {
                let place = pockets.cell_place(cell);
                for axis in 0..3 {
                    // It spreads by one cell.
                    low[axis] = low[axis].min(place[axis].saturating_sub(1));
                    high[axis] = high[axis].max((place[axis] + 2).min(dims[axis]));
                }
            }
        }
        if low[0] >= high[0] {
            return None;
        }
        let voxels = dims.map(|along| along * side);
        let cells = Drawn::cells(voxels, per);
        let mut drawn = Drawn {
            cells,
            values: vec![[0.0; 4]; cells.iter().product()],
        };
        let airs = self.gather(pockets, [low, high], (per, shows), &mut drawn);
        // A cell with solid in it keeps what it has: a wall may run through
        // the middle of it.
        let strides = drawn.strides();
        let open: Vec<_> = (airs.iter().enumerate())
            .map(|(at, airs)| {
                let place = [0, 1, 2].map(|axis| at / strides[axis] % cells[axis]);
                // The last may reach past the place.
                let inside = [0, 1, 2].map(|axis| per.min(voxels[axis] - place[axis] * per));
                *airs == inside.iter().product::<usize>() as u32
            })
            .collect();
        let span = [0, 1, 2].map(|axis| low[axis] * side / per..(high[axis] * side).div_ceil(per));
        let reach = side / 2 / per;
        if reach > 0 {
            let mut work = Work::default();
            for _ in 0..TURNS {
                for axis in 0..3 {
                    drawn.spread(&open, &span, axis, reach, &mut work);
                }
            }
        }
        thin(&mut drawn, &open, (side / per).max(1));
        let whole = per.pow(3) as f32;
        for (value, airs) in drawn.values.iter_mut().zip(airs) {
            if airs > 0 {
                for flow in &mut value[..3] {
                    *flow /= airs as f32;
                }
                value[3] /= whole;
            }
        }
        Some(drawn)
    }

    /// Adds up, in each cell of the grid, the draught and smoke of the voxels
    /// of air in it that water does not cover, from the place's cells `low` up to but not with `high`,
    /// and says how many there are.
    fn gather(
        &self,
        pockets: &Pockets,
        [low, high]: [[usize; 3]; 2],
        (per, shows): (usize, Shows),
        drawn: &mut Drawn,
    ) -> Vec<u32> {
        let (side, strides) = (pockets.side(), drawn.strides());
        let mut airs = vec![0; drawn.values.len()];
        let mut values: Vec<Option<[f32; 4]>> = Vec::new();
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                for x in low[0]..high[0] {
                    let cell = pockets.cell_at([x, y, z]);
                    let own = pockets.pockets(cell);
                    // By pocket, those of one layer after those of another.
                    values.clear();
                    for layer in 0..side {
                        let airs = self.air_of.cell(cell).iter().zip(own);
                        values.extend(airs.map(|(slot, pocket)| {
                            let air = &self.airs[*slot as usize];
                            let [x, y, z] = air.flow;
                            // None is under water, nor spreads there.
                            let dry = match pocket.by_layer[layer] {
                                0 => 0.0,
                                _ => dry(pocket, air.water, layer) as f32,
                            };
                            (dry > 0.0).then_some([x, y, z, shows.of(air) * dry])
                        }));
                    }
                    let of = |cell: usize, voxel: usize| (cell * side + voxel) / per;
                    // Open all through and dry, as most are: all of it is alike.
                    let whole = own.len() == 1
                        && own[0].voxels as usize == side.pow(3)
                        && values.iter().all(|value| *value == values[0]);
                    if whole && side % per == 0 {
                        let Some(value) = values[0] else { continue };
                        let voxels = per.pow(3) as u32;
                        let value = value.map(|each| each * voxels as f32);
                        for up in (0..side).step_by(per) {
                            for along in (0..side).step_by(per) {
                                let row = of(y, along) * strides[1] + of(z, up) * strides[2];
                                let first = row + of(x, 0);
                                airs[first..][..side / per].fill(voxels);
                                drawn.values[first..][..side / per].fill(value);
                            }
                        }
                        continue;
                    }
                    let mut found = pockets.pockets_in(cell);
                    for up in 0..side {
                        for along in 0..side {
                            let row = of(y, along) * strides[1] + of(z, up) * strides[2];
                            for (across, pocket) in found.by_ref().take(side).enumerate() {
                                let Some(value) =
                                    pocket.and_then(|at| values[along * own.len() + at])
                                else {
                                    continue;
                                };
                                let at = row + of(x, across);
                                airs[at] += 1;
                                for (sum, value) in drawn.values[at].iter_mut().zip(value) {
                                    *sum += value;
                                }
                            }
                        }
                    }
                }
            }
        }
        airs
    }
}
