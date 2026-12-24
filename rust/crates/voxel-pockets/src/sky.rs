use crate::{Change, Node, Pockets};

/// What of a space lies open to the sky, column by column of fine voxels.
///
/// Rain falls on the highest solid of a column. Wind blows over a roof with a
/// hole in it as it does over a whole one, so what it blows through is told
/// apart from that by the same columns with every gap closed that a square of
/// `gap` voxels does not fit into: the air above is out of doors, the air
/// below is sheltered, whether by a roof, a lintel or the walls of a yard too
/// narrow for the wind.
#[derive(Debug, Clone)]
pub struct Sky {
    gap: usize,
    /// Voxels along x and z.
    size: [usize; 2],
    /// By column, x fastest: one past its highest solid voxel.
    solid: Vec<u16>,
    closed: Vec<u16>,
}

impl Sky {
    pub fn read(pockets: &Pockets, gap: usize) -> Self {
        let [x, _, z] = pockets.dims().map(|cells| cells * pockets.side());
        let mut sky = Self {
            gap: gap.max(1),
            size: [x, z],
            solid: vec![0; x * z],
            closed: Vec::new(),
        };
        let [wide, _, deep] = pockets.dims();
        for z in 0..deep {
            for x in 0..wide {
                sky.look_down(pockets, [x, z]);
            }
        }
        sky.close();
        sky
    }

    /// Looks again at the columns an edit changed, and says whether any of
    /// them is another now.
    pub fn edit(&mut self, pockets: &Pockets, change: &Change) -> bool {
        let mut columns: Vec<[usize; 2]> = (change.cells.iter())
            .map(|cell| pockets.cell_place(*cell))
            .map(|[x, _, z]| [x, z])
            .collect();
        columns.sort_unstable();
        columns.dedup();
        let mut changed = false;
        for column in columns {
            changed |= self.look_down(pockets, column);
        }
        if changed {
            self.close();
        }
        changed
    }

    /// One past the highest solid voxel of a column, 0 where there is none.
    pub fn solid(&self, x: usize, z: usize) -> usize {
        usize::from(self.solid[x + self.size[0] * z])
    }

    /// Whether a pocket lies out of doors.
    pub fn over(&self, pockets: &Pockets, node: Node) -> bool {
        let [x, y, z] = pockets.pockets(node.cell)[usize::from(node.index)].middle;
        y >= f32::from(self.closed[x as usize + self.size[0] * z as usize])
    }

    /// Reads one column of cells, and says whether it changed.
    fn look_down(&mut self, pockets: &Pockets, [x, z]: [usize; 2]) -> bool {
        let side = pockets.side();
        let mut found = vec![0_u16; side * side];
        let mut left = side * side;
        for y in (0..pockets.dims()[1]).rev() {
            let cell = pockets.cell_at([x, y, z]);
            if left == 0 {
                break;
            }
            if pockets.parts(cell).is_empty() {
                continue;
            }
            let labels: Vec<bool> = (pockets.pockets_in(cell))
                .map(|pocket| pocket.is_none())
                .collect();
            for up in (0..side).rev() {
                for (column, found) in found.iter_mut().enumerate() {
                    let (x, z) = (column % side, column / side);
                    if *found == 0 && labels[x + side * (up + side * z)] {
                        *found = (y * side + up + 1) as u16;
                        left -= 1;
                    }
                }
            }
        }
        let mut changed = false;
        for (row, found) in found.chunks_exact(side).enumerate() {
            let from = x * side + self.size[0] * (z * side + row);
            let was = &mut self.solid[from..from + side];
            changed |= was != found;
            was.copy_from_slice(found);
        }
        changed
    }

    /// Closes the gaps: each column gets the lowest of the squares that hold
    /// it, a square being as high as the highest column in it. A square may
    /// reach past the space's edge, where nothing stands.
    fn close(&mut self) {
        let [wide, deep] = self.size;
        let reach = self.gap - 1;
        // Squares by their low corner, from `reach` before the edge on.
        let (across, along) = (wide + reach, deep + reach);
        let mut rows = vec![0_u16; across * deep];
        for z in 0..deep {
            let columns = &self.solid[z * wide..][..wide];
            let row = &mut rows[z * across..][..across];
            for (x, height) in columns.iter().enumerate() {
                for most in &mut row[x..=x + reach] {
                    *most = (*most).max(*height);
                }
            }
        }
        let mut squares = vec![0_u16; across * along];
        for z in 0..deep {
            let row = &rows[z * across..][..across];
            for square in squares[z * across..]
                .chunks_exact_mut(across)
                .take(self.gap)
            {
                for (most, height) in square.iter_mut().zip(row) {
                    *most = (*most).max(*height);
                }
            }
        }
        let mut lowest = vec![u16::MAX; across * deep];
        for z in 0..deep {
            let row = &mut lowest[z * across..][..across];
            for square in squares[z * across..].chunks_exact(across).take(self.gap) {
                for (least, height) in row.iter_mut().zip(square) {
                    *least = (*least).min(*height);
                }
            }
        }
        self.closed.clear();
        for row in lowest.chunks_exact(across) {
            let least = |x: usize| row[x..=x + reach].iter().copied().min();
            (self.closed).extend((0..wide).map(|x| least(x).expect("a square")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Voxels, AIR};

    const GAP: usize = 20;

    /// A house of 4 by 4 m, 3 m high, in the middle of a lawn, with a doorway
    /// of 1 by 2 m.
    fn house() -> Voxels {
        let mut voxels = Voxels::filled([80, 48, 80], AIR);
        voxels.fill([0, 0, 0], [80, 3, 80], 1);
        voxels.fill([20, 3, 20], [54, 29, 54], 2);
        voxels.fill([22, 5, 22], [52, 27, 52], AIR);
        voxels.fill([20, 5, 34], [22, 21, 42], AIR);
        voxels
    }

    fn outside(sky: &Sky, pockets: &Pockets, at: [usize; 3]) -> bool {
        sky.over(pockets, pockets.pocket_at(at).expect("air"))
    }

    #[test]
    fn a_house_is_sheltered_up_to_its_door_and_the_lawn_is_not() {
        let mut voxels = house();
        let mut pockets = Pockets::read(&voxels, 8);
        let mut sky = Sky::read(&pockets, GAP);
        for (at, open) in [
            ([10, 6, 38], true),
            ([18, 6, 38], true),
            ([24, 6, 38], false),
            ([36, 10, 36], false),
            ([36, 40, 36], true),
            ([78, 4, 78], true),
        ] {
            assert_eq!(outside(&sky, &pockets, at), open, "{at:?}");
        }
        // A metre shot out of the roof lets rain in and leaves the room one.
        voxels.fill([32, 27, 32], [40, 29, 40], AIR);
        let cells = pockets.cells_of([32, 27, 32], [40, 29, 40]);
        let change = pockets.edit(&voxels, cells);
        assert!(sky.edit(&pockets, &change));
        assert_eq!(sky.solid(36, 36), 5);
        assert_eq!(sky.solid(28, 28), 29);
        assert!(!outside(&sky, &pockets, [36, 10, 36]));
        // With all of its roof gone it is a yard.
        voxels.fill([22, 27, 22], [52, 29, 52], AIR);
        let cells = pockets.cells_of([22, 27, 22], [52, 29, 52]);
        let change = pockets.edit(&voxels, cells);
        assert!(sky.edit(&pockets, &change));
        assert!(outside(&sky, &pockets, [36, 10, 36]));

        // What is edited is what would be read.
        let again = Sky::read(&pockets, GAP);
        assert_eq!((sky.solid, sky.closed), (again.solid, again.closed));
    }

    /// The closing against its own words: the lowest square that holds a
    /// column, by the highest column in it.
    #[test]
    fn a_gap_is_closed_by_the_lowest_square_that_fits_over_it() {
        let mut voxels = Voxels::filled([24, 16, 16], AIR);
        let mut roll = 7_u32;
        for z in 0..16 {
            for x in 0..24 {
                roll = roll.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                voxels.fill([x, 0, z], [x + 1, (roll >> 28) as usize, z + 1], 1);
            }
        }
        let gap = 5;
        let sky = Sky::read(&Pockets::read(&voxels, 8), gap);
        for z in 0..16_usize {
            for x in 0..24_usize {
                let mut lowest = usize::MAX;
                for low_z in z as i32 - 4..=z as i32 {
                    for low_x in x as i32 - 4..=x as i32 {
                        let mut most = 0;
                        for at_z in (low_z..low_z + 5).filter(|z| (0..16).contains(z)) {
                            for at_x in (low_x..low_x + 5).filter(|x| (0..24).contains(x)) {
                                most = most.max(sky.solid(at_x as usize, at_z as usize));
                            }
                        }
                        lowest = lowest.min(most);
                    }
                }
                assert_eq!(usize::from(sky.closed[x + 24 * z]), lowest, "{x} {z}");
            }
        }
    }
}
