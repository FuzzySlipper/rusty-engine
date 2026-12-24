//! A place's smoke on an even grid, for a picture of it. A pocket's air is
//! all alike; here it goes over into its neighbours' instead of stopping at
//! the side they share, and never through solid.

use voxel_pockets::Pockets;

use crate::Readings;

/// Grams a cubic metre: ten metres of thinner smoke hide less than a
/// thirtieth of what is behind.
const SHOWS: f32 = 3e-4;
/// Turns of the spreading. Each reaches half a cell, and two of them make a
/// step from cell to cell an even slope.
const TURNS: usize = 2;

/// The smoke and draught of a place on a grid of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    pub cells: [usize; 3],
    /// Each cell's draught, metres a second, and smoke, grams in a cubic
    /// metre of the whole cell; x fastest, then y, then z. All of them
    /// together hold the smoke the place does.
    pub values: Vec<[f32; 4]>,
}

impl Drawn {
    /// A grid's cells over `voxels`, `per` of them a side; the last may reach
    /// past the place.
    pub fn cells(voxels: [usize; 3], per: usize) -> [usize; 3] {
        voxels.map(|along| along.div_ceil(per))
    }
}

/// Some of a place's voxels.
struct Part {
    low: [usize; 3],
    size: [usize; 3],
    air: Vec<bool>,
    values: Vec<[f32; 4]>,
}

impl Part {
    fn stride(&self, axis: usize) -> usize {
        self.size[..axis].iter().product()
    }

    /// Takes each stretch of air along an axis over into itself, within
    /// `reach` voxels; its ends send back what would leave it.
    fn spread(&mut self, axis: usize, reach: usize) {
        let (count, stride) = (self.size[axis], self.stride(axis));
        let mut line = vec![[0.0; 4]; count];
        let mut sums = Vec::with_capacity(3 * count + 1);
        for first in 0..self.values.len() {
            if first / stride % count != 0 {
                continue;
            }
            let at = |along: usize| first + along * stride;
            let mut from = 0;
            while from < count {
                if !self.air[at(from)] {
                    from += 1;
                    continue;
                }
                let to = (from..count)
                    .find(|along| !self.air[at(*along)])
                    .unwrap_or(count);
                let run = &mut line[..to - from];
                for (along, value) in run.iter_mut().enumerate() {
                    *value = self.values[at(from + along)];
                }
                if run.iter().any(|value| *value != [0.0; 4]) {
                    average(run, reach, &mut sums);
                    for (along, value) in run.iter().enumerate() {
                        self.values[at(from + along)] = *value;
                    }
                }
                from = to;
            }
        }
    }
}

/// Makes each value the mean of those within `reach`, a run's ends mirrored.
/// The sum stays as it was.
fn average(run: &mut [[f32; 4]], reach: usize, sums: &mut Vec<[f64; 4]>) {
    let count = run.len();
    let reach = reach.min(count);
    let mut sum = [0.0; 4];
    sums.clear();
    sums.push(sum);
    let mirrored = (0..reach)
        .rev()
        .chain(0..count)
        .chain((count - reach..count).rev());
    for along in mirrored {
        for (sum, value) in sum.iter_mut().zip(run[along]) {
            *sum += f64::from(value);
        }
        sums.push(sum);
    }
    let window = 2 * reach + 1;
    for (along, value) in run.iter_mut().enumerate() {
        for (axis, value) in value.iter_mut().enumerate() {
            *value = ((sums[along + window][axis] - sums[along][axis]) / window as f64) as f32;
        }
    }
}

impl Readings {
    /// The place's smoke on a grid whose cells are `per` voxels a side; none
    /// while there is none to see.
    pub fn drawn(&self, pockets: &Pockets, per: usize) -> Option<Drawn> {
        if self.air_of.is_empty() {
            return None;
        }
        let (side, dims) = (pockets.side(), pockets.dims());
        let (mut low, mut high) = (dims, [0; 3]);
        for cell in 0..pockets.cell_count() as u32 {
            let slots = self.air_of.cell(cell);
            if slots
                .iter()
                .any(|slot| self.airs[*slot as usize].smoke >= SHOWS)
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
        let mut part = self.part(pockets, low, high);
        for _ in 0..TURNS {
            for axis in 0..3 {
                part.spread(axis, side / 2);
            }
        }
        let cells = Drawn::cells(dims.map(|along| along * side), per);
        let mut values = vec![[0.0f32; 4]; cells.iter().product()];
        let mut airs = vec![0u32; values.len()];
        for (index, (value, air)) in part.values.iter().zip(&part.air).enumerate() {
            if !air {
                continue;
            }
            let [x, y, z] = [0, 1, 2]
                .map(|axis| (part.low[axis] + index / part.stride(axis) % part.size[axis]) / per);
            let to = x + cells[0] * (y + cells[1] * z);
            for (sum, value) in values[to].iter_mut().zip(value) {
                *sum += value;
            }
            airs[to] += 1;
        }
        let whole = per.pow(3) as f32;
        for (value, airs) in values.iter_mut().zip(airs) {
            if airs > 0 {
                for flow in &mut value[..3] {
                    *flow /= airs as f32;
                }
                value[3] /= whole;
            }
        }
        Some(Drawn { cells, values })
    }

    /// The voxels of the cells from `low` up to but not with `high`.
    fn part(&self, pockets: &Pockets, low: [usize; 3], high: [usize; 3]) -> Part {
        let side = pockets.side();
        let size = [0, 1, 2].map(|axis| (high[axis] - low[axis]) * side);
        let mut part = Part {
            low: low.map(|along| along * side),
            size,
            air: vec![false; size.iter().product()],
            values: vec![[0.0; 4]; size.iter().product()],
        };
        for z in low[2]..high[2] {
            for y in low[1]..high[1] {
                for x in low[0]..high[0] {
                    let cell = pockets.cell_at([x, y, z]);
                    let values: Vec<_> = (self.air_of.cell(cell).iter())
                        .map(|slot| {
                            let air = &self.airs[*slot as usize];
                            let [x, y, z] = air.flow;
                            [x, y, z, air.smoke]
                        })
                        .collect();
                    let corner = [x - low[0], y - low[1], z - low[2]].map(|along| along * side);
                    for (voxel, pocket) in pockets.pockets_in(cell).enumerate() {
                        let Some(pocket) = pocket else { continue };
                        let at = [
                            corner[0] + voxel % side,
                            corner[1] + voxel / side % side,
                            corner[2] + voxel / (side * side),
                        ];
                        let at = at[0] + size[0] * (at[1] + size[1] * at[2]);
                        part.air[at] = true;
                        part.values[at] = values[pocket];
                    }
                }
            }
        }
        part
    }
}
