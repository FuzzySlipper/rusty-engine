//! What a set of cells weighs, by their materials.
//!
//! The count and the first and second moments of the cells of each material
//! with a density of its own, and of all the others together, are kept as whole
//! numbers. A cell that leaves takes away exactly what it brought, without
//! drift and without a look at those that stay.

use std::sync::Arc;

use core_space::LocalVoxelCoord;
use core_voxel::{VoxelMaterialId, VoxelValue};
use parry3d_f64::math::{Matrix, Vector};
use rapier3d_f64::prelude::MassProperties;

/// What a material weighs in a voxel body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsVoxelWeight {
    pub material: VoxelMaterialId,
    /// Kilograms per cubic metre of solid cell.
    pub density: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CellMass {
    /// By material, each once.
    weights: Arc<[DynamicsVoxelWeight]>,
    /// The cells of each of `weights`.
    named: Vec<CellMoments>,
    /// The cells of every other material.
    others: CellMoments,
}

impl CellMass {
    /// No cells yet. Of a material that is there twice the last counts, and a
    /// negative density is zero.
    pub(crate) fn new(weights: &[DynamicsVoxelWeight]) -> Self {
        let mut weights: Vec<_> = (weights.iter().rev())
            .map(
                |&DynamicsVoxelWeight { material, density }| DynamicsVoxelWeight {
                    material,
                    density: density.max(0.0),
                },
            )
            .collect();
        weights.sort_by_key(|weight| weight.material);
        weights.dedup_by_key(|weight| weight.material);
        Self {
            named: vec![CellMoments::default(); weights.len()],
            weights: weights.into(),
            others: CellMoments::default(),
        }
    }

    /// The same weights with no cells.
    pub(crate) fn emptied(&self) -> Self {
        Self {
            weights: Arc::clone(&self.weights),
            named: vec![CellMoments::default(); self.named.len()],
            others: CellMoments::default(),
        }
    }

    pub(crate) fn add(&mut self, cell: LocalVoxelCoord, value: VoxelValue) {
        let weight = self.weight(value);
        self.moments(weight).count(cell, 1);
    }

    pub(crate) fn remove(&mut self, cell: LocalVoxelCoord, value: VoxelValue) {
        let weight = self.weight(value);
        self.moments(weight).count(cell, -1);
    }

    /// Returns whether the cell counts as another weight now.
    pub(crate) fn repaint(
        &mut self,
        cell: LocalVoxelCoord,
        before: VoxelValue,
        after: VoxelValue,
    ) -> bool {
        let (from, to) = (self.weight(before), self.weight(after));
        if from == to {
            return false;
        }
        self.moments(from).count(cell, -1);
        self.moments(to).count(cell, 1);
        true
    }

    /// How many cells there are.
    pub(crate) fn count(&self) -> i64 {
        self.others.count + self.named.iter().map(|cells| cells.count).sum::<i64>()
    }

    /// Mass, centre and inertia of the cells as solid cubes of `cell_size`
    /// metres, those without a weight at `density`.
    pub(crate) fn properties(&self, density: f64, cell_size: f64) -> MassProperties {
        let named = self.named.iter().zip(self.weights.iter());
        let parts = named
            .map(|(cells, weight)| (cells, weight.density))
            .chain([(&self.others, density)])
            .filter(|(cells, density)| cells.count > 0 && *density > 0.0);
        let parts: Vec<_> = parts
            .map(|(cells, density)| cells.part(density, cell_size))
            .collect();
        let Some(first) = parts.first() else {
            // Nothing in it weighs anything: its middle is where its cells are.
            let mut all = self.others;
            self.named.iter().for_each(|cells| all.join(cells));
            if all.count == 0 {
                return MassProperties::default();
            }
            let all = all.part(0.0, cell_size);
            return MassProperties::with_inertia_matrix(all.centre, 0.0, all.inertia);
        };
        let mass = parts.iter().map(|part| part.mass).sum();
        let apart: Vector = (parts.iter())
            .map(|part| (part.centre - first.centre) * (part.mass / mass))
            .sum();
        let centre = first.centre + apart;
        let mut inertia = Matrix::ZERO;
        for part in &parts {
            // Each turns about the common centre, not its own.
            let away = part.centre - centre;
            let outer = Matrix::from_cols(away * away.x, away * away.y, away * away.z);
            let about = Matrix::from_diagonal(Vector::splat(away.length_squared())) - outer;
            inertia += part.inertia + about * part.mass;
        }
        MassProperties::with_inertia_matrix(centre, mass, inertia)
    }

    /// Which of `weights` a cell counts as.
    fn weight(&self, value: VoxelValue) -> Option<usize> {
        let material = value.material()?;
        (self.weights)
            .binary_search_by_key(&material, |weight| weight.material)
            .ok()
    }

    fn moments(&mut self, weight: Option<usize>) -> &mut CellMoments {
        match weight {
            Some(at) => &mut self.named[at],
            None => &mut self.others,
        }
    }
}

/// Cells of one density: their mass, centre and inertia about it.
struct Part {
    mass: f64,
    centre: Vector,
    inertia: Matrix,
}

/// The count and the first and second moments of a set of cells about the
/// grid's origin, in half cells, so every centre is a whole number and the
/// sums are exact.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CellMoments {
    count: i64,
    first: [i64; 3],
    /// xx, yy, zz, xy, yz, zx.
    second: [i64; 6],
}

/// The axes of each entry of [`CellMoments::second`].
const SECOND: [[usize; 2]; 6] = [[0, 0], [1, 1], [2, 2], [0, 1], [1, 2], [2, 0]];

impl CellMoments {
    fn count(&mut self, cell: LocalVoxelCoord, sign: i64) {
        let at = cell.to_array().map(|at| 2 * i64::from(at) + 1);
        self.count += sign;
        for (first, at) in self.first.iter_mut().zip(at) {
            *first += sign * at;
        }
        for (second, [a, b]) in self.second.iter_mut().zip(SECOND) {
            *second += sign * at[a] * at[b];
        }
    }

    fn join(&mut self, others: &Self) {
        self.count += others.count;
        for (first, other) in self.first.iter_mut().zip(others.first) {
            *first += other;
        }
        for (second, other) in self.second.iter_mut().zip(others.second) {
            *second += other;
        }
    }

    /// At least one cell, as solid cubes of `cell_size` metres and `density`.
    fn part(&self, density: f64, cell_size: f64) -> Part {
        let count = self.count as f64;
        let half = 0.5 * cell_size;
        let cell_mass = density * cell_size.powi(3);
        // Moments about the centre, over the count: the whole numbers cancel
        // before anything is rounded.
        let spread = |entry: usize| {
            let [a, b] = SECOND[entry];
            let about = i128::from(self.count) * i128::from(self.second[entry])
                - i128::from(self.first[a]) * i128::from(self.first[b]);
            cell_mass * half * half * (about as f64 / count)
        };
        let [xx, yy, zz, xy, yz, zx] = std::array::from_fn(spread);
        // A cube's own inertia about its centre.
        let own = count * cell_mass * cell_size * cell_size / 6.0;
        Part {
            mass: count * cell_mass,
            centre: Vector::from_array(self.first.map(|first| first as f64 / count * half)),
            inertia: Matrix::from_cols(
                Vector::new(yy + zz + own, -xy, -zx),
                Vector::new(-xy, zz + xx + own, -yz),
                Vector::new(-zx, -yz, xx + yy + own),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voxel_body::key;
    use parry3d_f64::shape::Voxels;

    const CELL: f64 = 0.125;
    const STONE: VoxelValue = VoxelValue::solid_raw(4);
    const WOOD: VoxelValue = VoxelValue::solid_raw(9);
    const CHAR: VoxelValue = VoxelValue::solid_raw(2);

    fn weigh(value: VoxelValue, density: f64) -> DynamicsVoxelWeight {
        DynamicsVoxelWeight {
            material: value.material().unwrap(),
            density,
        }
    }

    /// Parry's own answer for the cells of one density.
    fn solved(density: f64, cells: &[LocalVoxelCoord]) -> MassProperties {
        let keys: Vec<_> = cells.iter().map(|&cell| key(cell)).collect();
        MassProperties::from_voxels(density, &Voxels::new(Vector::splat(CELL), &keys))
    }

    fn assert_same(actual: MassProperties, expected: MassProperties) {
        assert!((actual.mass() / expected.mass() - 1.0).abs() < 1e-12);
        assert!((actual.local_com - expected.local_com).length() < 1e-9);
        let (actual, expected) = (
            actual.reconstruct_inertia_matrix(),
            expected.reconstruct_inertia_matrix(),
        );
        for column in 0..3 {
            let apart = (actual.col(column) - expected.col(column)).length();
            assert!(apart < 1e-9 * expected.col(column).length(), "{apart}");
        }
    }

    /// Mass kept through additions, repaints and removals is Parry's own for
    /// the cells that are left, wherever they are in the grid.
    #[test]
    fn mass_follows_the_cells_that_are_left_exactly() {
        let was = |cell: LocalVoxelCoord| if cell.y < 6 { STONE } else { WOOD };
        let is = |cell: LocalVoxelCoord| if cell.y > 10 { CHAR } else { was(cell) };
        let stays = |cell: LocalVoxelCoord| {
            !(cell.x * 7 + cell.y * 3 + cell.z * 5).is_multiple_of(4) && cell.x + cell.y > 95
        };
        let block = || {
            (40..49).flat_map(|z| {
                (0..13).flat_map(move |y| (90..101).map(move |x| LocalVoxelCoord::new(x, y, z)))
            })
        };
        // Wood has no weight of its own and is as heavy as the body says.
        let weights = [weigh(STONE, 2300.0), weigh(CHAR, 250.0)];
        let mut mass = CellMass::new(&weights);
        block().for_each(|cell| mass.add(cell, was(cell)));
        for cell in block() {
            assert_eq!(mass.repaint(cell, was(cell), is(cell)), cell.y > 10);
        }
        for cell in block().filter(|&cell| !stays(cell)) {
            mass.remove(cell, is(cell));
        }
        let mut fresh = mass.emptied();
        block()
            .filter(|&cell| stays(cell))
            .for_each(|cell| fresh.add(cell, is(cell)));
        assert_eq!(mass, fresh);

        let left = |value| -> Vec<_> {
            block()
                .filter(|&cell| stays(cell) && is(cell) == value)
                .collect()
        };
        let expected =
            solved(2300.0, &left(STONE)) + solved(500.0, &left(WOOD)) + solved(250.0, &left(CHAR));
        assert_same(mass.properties(500.0, CELL), expected);
    }

    /// Materials of one weight are as one, and one that weighs nothing is there
    /// and counts for nothing.
    #[test]
    fn weights_say_all_there_is_to_a_cell() {
        let cells: Vec<_> = (0..12).map(|x| LocalVoxelCoord::new(x, 3, 1)).collect();
        let value = |cell: &LocalVoxelCoord| if cell.x < 5 { STONE } else { WOOD };
        let filled = |weights: &[DynamicsVoxelWeight]| {
            let mut mass = CellMass::new(weights);
            cells.iter().for_each(|cell| mass.add(*cell, value(cell)));
            mass
        };
        let same = filled(&[weigh(STONE, 700.0), weigh(WOOD, 700.0)]);
        assert_same(same.properties(1.0, CELL), solved(700.0, &cells));
        assert_same(filled(&[]).properties(700.0, CELL), solved(700.0, &cells));

        let light = filled(&[weigh(WOOD, 0.0)]);
        assert_eq!(light.count(), 12);
        assert_same(light.properties(700.0, CELL), solved(700.0, &cells[..5]));

        // The last word on a material is the one that holds.
        let nothing = filled(&[weigh(WOOD, 90.0), weigh(WOOD, 0.0)]).properties(0.0, CELL);
        assert_eq!(nothing.mass(), 0.0);
        let middle = solved(1.0, &cells).local_com;
        assert!((nothing.local_com - middle).length() < 1e-12);
    }
}
