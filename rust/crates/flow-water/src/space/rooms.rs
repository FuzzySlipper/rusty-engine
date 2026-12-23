//! Where a cell's open voxels part into rooms: by how wide it is around each
//! voxel, looked at together with the cells about it, so that it matters
//! neither how a wall lies in the cell nor which way it runs.
//!
//! These are the rooms `voxel_pockets` reads for smoke and heat, here for one
//! cell at a time from its bits, as the other splits it is compared with are
//! made. A test in `split` holds the two together.

use super::{Mask, CELL_VOXELS};

const N: usize = CELL_VOXELS;
/// Voxels along the box looked at: the cell and one to each side.
const WIDE: usize = 3 * N;
const ROW: u32 = (1 << WIDE) - 1;

/// The voxels of that box: bit `x` of word `[y][z]`.
type Box3 = [[u32; WIDE]; WIDE];
const EMPTY: Box3 = [[0; WIDE]; WIDE];

/// The rooms of the cell in the middle of its 27, `near(dx, dy, dz)` naming
/// each from 0 to 2 along x, y and z.
///
/// A box of three voxels a side fits everywhere in a way that wide, one of
/// five and of seven in wider ones. Where a wider box fits on both sides of a
/// place and not in it, the place is a throat and the sides are rooms; every
/// other voxel goes to the room that reaches it first.
pub(super) fn rooms(near: impl Fn(usize, usize, usize) -> Mask) -> Vec<Mask> {
    let mut open = EMPTY;
    for dz in 0..3 {
        for dy in 0..3 {
            for dx in 0..3 {
                for (y, word) in near(dx, dy, dz).into_iter().enumerate() {
                    for z in 0..N {
                        let row = (word >> (N * z) & 0xff) as u32;
                        open[dy * N + y][dz * N + z] |= row << (dx * N);
                    }
                }
            }
        }
    }
    let mut widths = vec![open];
    for _ in 0..3 {
        let shrunk = shrink(widths.last().expect("one"));
        widths.push(shrunk);
    }
    let mut rooms: Vec<Box3> = Vec::new();
    let mut taken = EMPTY;
    while let Some(within) = widths.pop() {
        // Those that are there grow through what is a step narrower, and what
        // none of them reaches is a room of that width.
        loop {
            let mut grew = false;
            for room in &mut rooms {
                let grown = grow(room);
                for y in 0..WIDE {
                    for z in 0..WIDE {
                        let new = grown[y][z] & within[y][z] & !taken[y][z];
                        grew |= new != 0;
                        room[y][z] |= new;
                        taken[y][z] |= new;
                    }
                }
            }
            if !grew {
                break;
            }
        }
        while let Some(first) = first(&within, &taken) {
            let mut room = first;
            loop {
                let grown = grow(&room);
                let mut grew = false;
                for y in 0..WIDE {
                    for z in 0..WIDE {
                        let next = room[y][z] | grown[y][z] & within[y][z] & !taken[y][z];
                        grew |= next != room[y][z];
                        room[y][z] = next;
                    }
                }
                if !grew {
                    break;
                }
            }
            for y in 0..WIDE {
                for z in 0..WIDE {
                    taken[y][z] |= room[y][z];
                }
            }
            rooms.push(room);
        }
    }
    (rooms.iter())
        .map(|room| {
            std::array::from_fn(|y| {
                (0..N).fold(0, |word, z| {
                    let row = u64::from(room[N + y][N + z] >> N & 0xff);
                    word | row << (N * z)
                })
            })
        })
        .filter(|mask: &Mask| *mask != [0; N])
        .collect()
}

fn first(within: &Box3, taken: &Box3) -> Option<Box3> {
    for y in 0..WIDE {
        for z in 0..WIDE {
            let left = within[y][z] & !taken[y][z];
            if left != 0 {
                let mut one = EMPTY;
                one[y][z] = left.isolate_lowest_one();
                return Some(one);
            }
        }
    }
    None
}

/// The voxels beside a room's, by their faces.
fn grow(room: &Box3) -> Box3 {
    let mut grown = EMPTY;
    for y in 0..WIDE {
        for z in 0..WIDE {
            let row = room[y][z];
            let mut next = row << 1 | row >> 1;
            next |= if y > 0 { room[y - 1][z] } else { 0 };
            next |= if y + 1 < WIDE { room[y + 1][z] } else { 0 };
            next |= if z > 0 { room[y][z - 1] } else { 0 };
            next |= if z + 1 < WIDE { room[y][z + 1] } else { 0 };
            grown[y][z] = next & ROW;
        }
    }
    grown
}

/// The voxels whose 26 neighbours are all there too; what lies beyond the box
/// counts as there.
fn shrink(from: &Box3) -> Box3 {
    let across = |row: u32| row & (row << 1 | 1) & (row >> 1 | 1 << (WIDE - 1));
    let mut rows = EMPTY;
    for y in 0..WIDE {
        for z in 0..WIDE {
            let low = if z > 0 { from[y][z - 1] } else { ROW };
            let high = if z + 1 < WIDE { from[y][z + 1] } else { ROW };
            rows[y][z] = across(low & from[y][z] & high);
        }
    }
    let mut all = EMPTY;
    for y in 0..WIDE {
        for z in 0..WIDE {
            let low = if y > 0 { rows[y - 1][z] } else { ROW };
            let high = if y + 1 < WIDE { rows[y + 1][z] } else { ROW };
            all[y][z] = low & rows[y][z] & high;
        }
    }
    all
}
