//! Where open voxels part into rooms: by how wide it is around each voxel,
//! looked at together with the cells about its own, so that it matters
//! neither how a wall lies in the cell nor which way it runs.

/// A throat is narrower than this many voxels to each side of its middle one,
/// so up to twice as many wide: a doorway a metre wide in 12.5 cm voxels. One
/// voxel less and the air before and behind that doorway is one room wherever
/// its cell reaches both, which lets twice too much air pass each way.
const WIDEST: usize = 4;

/// A cell of `side` voxels an edge and one more to each side of it: bit `x`
/// of word `z + wide * y`.
#[derive(Clone)]
pub(crate) struct Open {
    wide: usize,
    rows: Vec<u64>,
}

/// The room of each voxel of the cell in the middle of `whole`, x fastest, or
/// none where it is solid.
///
/// A box of three voxels a side fits everywhere in a way that wide, one of
/// five, of seven and of nine in wider ones. Where a wider box fits on both
/// sides of a place and not in it, the place is a throat and the sides are
/// rooms; every other voxel goes to the room that reaches it first.
pub(crate) fn rooms(whole: Open) -> Vec<Option<u16>> {
    let wide = whole.wide;
    let side = wide / 3;
    let mut widths = vec![whole];
    for _ in 0..WIDEST.min(side) {
        widths.push(widths.last().expect("one").shrunk());
    }
    let mut rooms: Vec<Open> = Vec::new();
    let mut taken = Open::none(wide);
    while let Some(within) = widths.pop() {
        // Those that are there grow through what is a step narrower, all at
        // one pace, and what none of them reaches is a room of that width.
        loop {
            let mut grew = false;
            for room in &mut rooms {
                grew |= room.grow(&within, &mut taken);
            }
            if !grew {
                break;
            }
        }
        while let Some(mut room) = within.first(&taken) {
            room.fill(&within, &taken);
            for (taken, own) in taken.rows.iter_mut().zip(&room.rows) {
                *taken |= own;
            }
            rooms.push(room);
        }
    }
    (0..side.pow(3))
        .map(|voxel| {
            let [x, y, z] = [voxel % side, voxel / side % side, voxel / (side * side)];
            let row = side + z + wide * (side + y);
            rooms
                .iter()
                .position(|room| room.rows[row] >> (side + x) & 1 == 1)
                .map(|room| room as u16)
        })
        .collect()
}

impl Open {
    /// `row` tells which of the voxels along x are open, from `-side` up to
    /// `2 * side`, at some y and z in the same range.
    pub fn read(side: usize, row: impl Fn(i64, i64) -> u64) -> Self {
        let wide = 3 * side;
        let mut whole = Self::none(wide);
        for y in 0..wide {
            for z in 0..wide {
                whole.rows[z + wide * y] = row(y as i64 - side as i64, z as i64 - side as i64);
            }
        }
        whole
    }

    /// Whether there is solid on two opposite sides of the cell, as there is
    /// where a way as wide as the cell narrows in it.
    pub fn between(&self) -> bool {
        let side = self.wide / 3;
        let bits = |third: usize| ((1_u64 << side) - 1) << (third * side);
        let solid = |x: usize, y: usize, z: usize| {
            (y * side..(y + 1) * side).any(|y| {
                (z * side..(z + 1) * side).any(|z| !self.rows[z + self.wide * y] & bits(x) != 0)
            })
        };
        solid(0, 1, 1) && solid(2, 1, 1)
            || solid(1, 0, 1) && solid(1, 2, 1)
            || solid(1, 1, 0) && solid(1, 1, 2)
    }

    fn none(wide: usize) -> Self {
        Self {
            wide,
            rows: vec![0; wide * wide],
        }
    }

    /// One voxel that is open here and not taken.
    fn first(&self, taken: &Self) -> Option<Self> {
        let row =
            (self.rows.iter().zip(&taken.rows)).position(|(open, taken)| open & !taken != 0)?;
        let mut one = Self::none(self.wide);
        one.rows[row] = (self.rows[row] & !taken.rows[row]).isolate_lowest_one();
        Some(one)
    }

    /// Takes all it reaches of what is open in `within` and not taken.
    fn fill(&mut self, within: &Self, taken: &Self) {
        let (wide, count) = (self.wide, self.rows.len());
        let mut forward = true;
        loop {
            let mut grew = false;
            for turn in 0..count {
                let row = if forward { turn } else { count - 1 - turn };
                let free = within.rows[row] & !taken.rows[row];
                let own = self.rows[row];
                if own == free {
                    continue;
                }
                let (y, z) = (row / wide, row % wide);
                let mut next = own;
                next |= if z > 0 { self.rows[row - 1] } else { 0 };
                next |= if z + 1 < wide { self.rows[row + 1] } else { 0 };
                next |= if y > 0 { self.rows[row - wide] } else { 0 };
                next |= if y + 1 < wide {
                    self.rows[row + wide]
                } else {
                    0
                };
                next &= free;
                loop {
                    let along = (next | next << 1 | next >> 1) & free;
                    if along == next {
                        break;
                    }
                    next = along;
                }
                grew |= next != own;
                self.rows[row] = next;
            }
            if !grew {
                return;
            }
            forward = !forward;
        }
    }

    /// Takes the voxels beside its own by their faces that are open in
    /// `within` and not taken; whether there were any.
    fn grow(&mut self, within: &Self, taken: &mut Self) -> bool {
        let wide = self.wide;
        let before = self.rows.clone();
        let mut grew = false;
        for y in 0..wide {
            for z in 0..wide {
                let row = z + wide * y;
                if within.rows[row] & !taken.rows[row] == 0 {
                    continue;
                }
                let mut next = before[row] << 1 | before[row] >> 1;
                for (there, beside) in [
                    (z > 0, row.wrapping_sub(1)),
                    (z + 1 < wide, row + 1),
                    (y > 0, row.wrapping_sub(wide)),
                    (y + 1 < wide, row + wide),
                ] {
                    if there {
                        next |= before[beside];
                    }
                }
                let new = next & within.rows[row] & !taken.rows[row];
                self.rows[row] |= new;
                taken.rows[row] |= new;
                grew |= new != 0;
            }
        }
        grew
    }

    /// The voxels whose 26 neighbours are all open too; what lies beyond
    /// counts as open.
    fn shrunk(&self) -> Self {
        let wide = self.wide;
        let whole = (1_u64 << wide) - 1;
        let along = |rows: &[u64], stride: usize| -> Vec<u64> {
            (0..rows.len())
                .map(|row| {
                    let at = row / stride % wide;
                    let low = if at > 0 { rows[row - stride] } else { whole };
                    let high = if at + 1 < wide {
                        rows[row + stride]
                    } else {
                        whole
                    };
                    low & rows[row] & high
                })
                .collect()
        };
        let mut rows = along(&along(&self.rows, 1), wide);
        for row in &mut rows {
            *row &= (*row << 1 | 1) & (*row >> 1 | 1 << (wide - 1));
        }
        Self { wide, rows }
    }
}
