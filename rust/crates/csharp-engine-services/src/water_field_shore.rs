//! The part of a water field that other water meets: how high the water stands
//! there, and what is poured in and drawn out.

use svc_water::WaterGrid;

/// What is not worth moving yet, m³: depths are f32 and never take quite all.
pub(super) const DROP: f64 = 1.0e-6;
/// Heights this near each other are one, metres.
const EVEN: f64 = 1.0e-6;

/// A rectangle of a field's cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Shore {
    /// Along x and z, and one past the last.
    pub(super) first: [usize; 2],
    pub(super) past: [usize; 2],
}

impl Shore {
    /// Its cells in a field so many wide.
    pub(super) fn cells(self, width: usize) -> impl Iterator<Item = usize> + Clone {
        let Self { first, past } = self;
        (first[1]..past[1]).flat_map(move |z| (first[0]..past[0]).map(move |x| z * width + x))
    }

    fn wider(self, by: usize, size: [usize; 2]) -> Self {
        Self {
            first: self.first.map(|first| first.saturating_sub(by)),
            past: [0, 1].map(|axis| (self.past[axis] + by).min(size[axis])),
        }
    }
}

/// Water at rest over uneven ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Stand {
    pub(super) level: f64,
    /// The mean height of the cells under it, and how many those are: the
    /// lowest where there is no water.
    pub(super) bed: f64,
    pub(super) cells: usize,
}

/// How water comes to stand over cells of these heights, at least one, when
/// its depths add up to `depth`. Dry ground above it has no say in it.
pub(super) fn stand(beds: impl Iterator<Item = f64> + Clone, depth: f64) -> Stand {
    let (mut level, mut cells) = (f64::INFINITY, 0);
    loop {
        let under = beds.clone().filter(|bed| *bed <= level + EVEN);
        let (count, sum) = under.fold((0, 0.0), |(count, sum), bed| (count + 1, sum + bed));
        let bed = sum / count as f64;
        level = bed + depth / count as f64;
        // Each round leaves out ground that stands clear, and so lowers it.
        if count == cells {
            return Stand { level, bed, cells };
        }
        cells = count;
    }
}

/// Settles what a shore is owed, or owes if below 0, m³, and says what the
/// field gained.
pub(super) fn settle(grid: &mut WaterGrid, shore: Shore, owed: &mut f64) -> f64 {
    if owed.abs() < DROP {
        return 0.0;
    }
    let was = *owed;
    if was > 0.0 {
        *owed -= give(grid, shore, was);
        return was - *owed;
    }
    // What was there when it was promised may have run on since: then from as
    // near as there is any.
    let size = [grid.width(), grid.length()];
    let (mut reach, mut by) = (shore, 1);
    loop {
        *owed += take(grid, reach, -*owed);
        let wider = reach.wider(by, size);
        if *owed > -DROP || wider == reach {
            return was - *owed;
        }
        (reach, by) = (wider, 2 * by);
    }
}

/// Pours water in where it would come to stand, and says how much went in.
fn give(grid: &mut WaterGrid, shore: Shore, volume: f64) -> f64 {
    let area = f64::from(grid.cell_size()).powi(2);
    let cells = shore.cells(grid.width());
    let beds: Vec<f64> = (cells.clone())
        .map(|cell| grid.bed()[cell].into())
        .collect();
    let depths = grid.depth_mut();
    let had: f64 = cells.clone().map(|cell| f64::from(depths[cell])).sum();
    let stand = stand(beds.iter().copied(), had + volume / area);
    let share = volume / area / stand.cells as f64;
    let mut given = 0.0;
    for (cell, bed) in cells.zip(beds) {
        if bed <= stand.level + EVEN {
            let before = f64::from(depths[cell]);
            depths[cell] = (before + share) as f32;
            given += f64::from(depths[cell]) - before;
        }
    }
    given * area
}

/// Draws water out, from each cell alike as far as it has any, and says how
/// much came.
fn take(grid: &mut WaterGrid, shore: Shore, volume: f64) -> f64 {
    let area = f64::from(grid.cell_size()).powi(2);
    let cells = shore.cells(grid.width());
    let depths = grid.depth_mut();
    let mut wet: Vec<usize> = cells.filter(|cell| depths[*cell] > 0.0).collect();
    // The shallow ones first: what they lack, the deeper ones share.
    wet.sort_by(|one, other| depths[*one].total_cmp(&depths[*other]));
    let wants = volume / area;
    let mut taken = 0.0;
    for (at, &cell) in wet.iter().enumerate() {
        let before = f64::from(depths[cell]);
        let share = (wants - taken) / (wet.len() - at) as f64;
        depths[cell] = ((before - share) as f32).max(0.0);
        taken += before - f64::from(depths[cell]);
    }
    taken * area
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Four cells of a square metre in a row, by bed and depth.
    fn row(bed: [f32; 4], depth: [f32; 4]) -> WaterGrid {
        let mut grid = WaterGrid::new(4, 1, 1.0, bed.to_vec());
        grid.depth_mut().copy_from_slice(&depth);
        grid
    }

    const fn cells(first: usize, past: usize) -> Shore {
        Shore {
            first: [first, 0],
            past: [past, 1],
        }
    }

    #[test]
    fn a_bank_above_the_water_neither_raises_it_nor_gives_any() {
        let mut grid = row([0.0, 2.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]);
        let beds = [0.0, 2.0];
        let is = stand(beds.into_iter(), 1.0);
        let (level, bed) = (1.0, 0.0);
        assert_eq!(
            is,
            Stand {
                level,
                bed,
                cells: 1
            }
        );
        let mut owed = -0.2;
        let gained = settle(&mut grid, cells(0, 2), &mut owed);
        assert!((gained + 0.2).abs() < DROP && owed.abs() < DROP);
        assert!((grid.depth()[0] - 0.8).abs() < 1.0e-6);
        // What runs out goes into the water, not onto the bank.
        owed += 0.5;
        settle(&mut grid, cells(0, 2), &mut owed);
        assert!((grid.depth()[0] - 1.3).abs() < 1.0e-6);
        assert_eq!(grid.depth()[1], 0.0);
    }

    #[test]
    fn dry_ground_is_as_high_as_its_lowest_and_floods_from_there() {
        let beds = [1.0, 0.5, 0.5, 3.0];
        let (level, bed) = (0.5, 0.5);
        let dry = stand(beds.into_iter(), 0.0);
        assert_eq!(
            dry,
            Stand {
                level,
                bed,
                cells: 2
            }
        );
        let flooded = stand(beds.into_iter(), 2.5);
        assert!((flooded.level - 1.5).abs() < 1.0e-9 && flooded.cells == 3);
    }

    #[test]
    fn what_shallow_cells_lack_the_deeper_and_then_the_nearest_give() {
        let mut grid = row([0.0; 4], [0.1, 0.5, 0.2, 1.0]);
        let mut owed = -0.4;
        settle(&mut grid, cells(0, 2), &mut owed);
        assert!((grid.depth()[1] - 0.2).abs() < 1.0e-6 && grid.depth()[0] == 0.0);
        // More than is left there: the cell beside gives the rest.
        owed -= 0.3;
        settle(&mut grid, cells(0, 2), &mut owed);
        assert!((grid.depth()[2] - 0.1).abs() < 1.0e-6 && grid.depth()[3] == 1.0);
        // More than there is at all stays owed.
        owed -= 2.0;
        settle(&mut grid, cells(0, 2), &mut owed);
        assert!((owed + 0.9).abs() < 1.0e-6 && grid.total_volume() == 0.0);
    }
}
