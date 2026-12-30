use crate::{Change, Label, Node, Pockets, MAX_SIDE};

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
            closed: vec![0; x * z],
        };
        let [wide, _, deep] = pockets.dims();
        for z in 0..deep {
            for x in 0..wide {
                sky.look_down(pockets, [x, z]);
            }
        }
        sky.close([[0; 2], [x, z]]);
        sky
    }

    /// Looks again at the columns an edit changed, and gives the cells beside
    /// those edited that have a pocket which came to lie out of doors by it, or
    /// in shelter.
    pub fn edit(&mut self, pockets: &Pockets, change: &Change) -> Vec<u32> {
        let mut columns: Vec<[usize; 2]> = (change.cells.iter())
            .map(|cell| pockets.cell_place(*cell))
            .map(|[x, _, z]| [x, z])
            .collect();
        columns.sort_unstable();
        columns.dedup();
        // What is closed anew: as far about each column that is another now as
        // a square reaches.
        let (side, reach) = (pockets.side(), self.gap - 1);
        let mut boxes: Vec<[[usize; 2]; 2]> = Vec::new();
        for column in columns {
            if !self.look_down(pockets, column) {
                continue;
            }
            let low = column.map(|along| (along * side).saturating_sub(reach));
            let high = [0, 1].map(|k| ((column[k] + 1) * side + reach).min(self.size[k]));
            let mut all = [low, high];
            while let Some(at) = boxes.iter().position(|other| meet(*other, all)) {
                let other = boxes.swap_remove(at);
                all[0] = [0, 1].map(|k| all[0][k].min(other[0][k]));
                all[1] = [0, 1].map(|k| all[1][k].max(other[1][k]));
            }
            boxes.push(all);
        }
        let mut moved = Vec::new();
        for all in boxes {
            let was = self.close(all);
            self.turned(pockets, change, all, &was, &mut moved);
        }
        moved.sort_unstable();
        moved.dedup();
        moved
    }

    /// Adds the cells that lie under or over the sky in a box of columns
    /// otherwise than when they were closed as in `was`, but for those edited.
    fn turned(
        &self,
        pockets: &Pockets,
        change: &Change,
        [low, high]: [[usize; 2]; 2],
        was: &[u16],
        moved: &mut Vec<u32>,
    ) {
        let side = pockets.side();
        let across = high[0] - low[0];
        let mut columns: Vec<[usize; 2]> = Vec::new();
        for (at, was) in was.iter().enumerate() {
            let [x, z] = [low[0] + at % across, low[1] + at / across];
            let column = [x / side, z / side];
            if self.closed[x + self.size[0] * z] != *was && columns.last() != Some(&column) {
                columns.push(column);
            }
        }
        columns.sort_unstable();
        columns.dedup();
        for [x, z] in columns {
            for y in 0..pockets.dims()[1] {
                let cell = pockets.cell_at([x, y, z]);
                if change.cells.binary_search(&cell).is_ok() {
                    continue;
                }
                let turned = (0..pockets.pockets(cell).len() as u16).any(|index| {
                    let [x, y, z] = pockets.pockets(cell)[usize::from(index)].middle;
                    let [x, z] = [x as usize, z as usize];
                    let inside = (low[0]..high[0]).contains(&x) && (low[1]..high[1]).contains(&z);
                    let is = self.over(pockets, Node { cell, index });
                    let before = || y >= f32::from(was[x - low[0] + across * (z - low[1])]);
                    inside && is != before()
                });
                if turned {
                    moved.push(cell);
                }
            }
        }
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
        let count = side * side;
        let mut found = [0_u16; MAX_SIDE * MAX_SIDE];
        let found = &mut found[..count];
        let mut left = count;
        for y in (0..pockets.dims()[1]).rev() {
            if left == 0 {
                break;
            }
            let cell = pockets.cell_at([x, y, z]);
            if pockets.parts(cell).is_empty() {
                continue;
            }
            if pockets.pockets(cell).is_empty() {
                let top = ((y + 1) * side) as u16;
                for slot in found.iter_mut() {
                    if *slot == 0 {
                        *slot = top;
                        left -= 1;
                    }
                }
                continue;
            }
            let base = (y * side + 1) as u16;
            for up in (0..side).rev() {
                let height = base + up as u16;
                for lz in 0..side {
                    let row = side * (up + side * lz);
                    let dst = &mut found[lz * side..(lz + 1) * side];
                    for (lx, slot) in dst.iter_mut().enumerate().take(side) {
                        if *slot == 0 && matches!(pockets.label_in(cell, row + lx), Label::Part(_))
                        {
                            *slot = height;
                            left -= 1;
                        }
                    }
                }
                if left == 0 {
                    break;
                }
            }
        }
        let mut changed = false;
        for (row, src) in found.chunks_exact(side).enumerate() {
            let from = x * side + self.size[0] * (z * side + row);
            let was = &mut self.solid[from..from + side];
            changed |= was != src;
            was.copy_from_slice(src);
        }
        changed
    }

    /// Closes the gaps in a box of columns, and gives how they were: each gets
    /// the lowest of the squares that hold it, a square being as high as the
    /// highest column in it. A square may reach past the space's edge, where
    /// nothing stands.
    ///
    /// Uses separable van Herk / Gil-Werman sliding-window max/min in
    /// O(wide * deep), independent of `gap`.
    fn close(&mut self, [low, high]: [[usize; 2]; 2]) -> Vec<u16> {
        let window = self.gap;
        let reach = window - 1;
        let [wide, deep] = [0, 1].map(|k| high[k] - low[k]);
        let (across, along) = (wide + reach, deep + reach);
        let z_lo = low[1].saturating_sub(reach);
        let z_hi = (high[1] + reach).min(self.size[1]);
        let x_lo = low[0].saturating_sub(reach);
        let x_hi = (high[0] + reach).min(self.size[0]);
        let rows_h = along + reach;

        // Pass 1: 1D horizontal max (zero outside the space's edge).
        let x_in_len = across + reach;
        let mut line = vec![0_u16; x_in_len];
        let mut pref = vec![0_u16; x_in_len];
        let mut suff = vec![0_u16; x_in_len];
        let pad_left = x_lo + reach - low[0];
        let copy_len = x_hi - x_lo;
        let mut rows = vec![0_u16; across * rows_h];
        for z in z_lo..z_hi {
            line.fill(0);
            let src = &self.solid[self.size[0] * z + x_lo..self.size[0] * z + x_hi];
            line[pad_left..pad_left + copy_len].copy_from_slice(src);
            let dst = &mut rows[(z + reach - low[1]) * across..][..across];
            slide_1d(&line, dst, window, true, &mut pref, &mut suff);
        }

        // Passes 2-3: 1D vertical max (dilation), then 1D vertical min (erosion).
        let mut pref2d = vec![0_u16; rows_h * across];
        let mut suff2d = vec![0_u16; rows_h * across];
        let mut squares = vec![0_u16; along * across];
        slide_rows(
            &rows,
            rows_h,
            across,
            &mut squares,
            along,
            window,
            true,
            &mut pref2d,
            &mut suff2d,
        );
        let mut lowest = vec![0_u16; deep * across];
        slide_rows(
            &squares,
            along,
            across,
            &mut lowest,
            deep,
            window,
            false,
            &mut pref2d,
            &mut suff2d,
        );

        // Pass 4: 1D horizontal min back into `self.closed`, saving `was`.
        let mut was = Vec::with_capacity(wide * deep);
        for row in 0..deep {
            let src = &lowest[row * across..][..across];
            let from = low[0] + self.size[0] * (low[1] + row);
            let closed = &mut self.closed[from..from + wide];
            was.extend_from_slice(closed);
            slide_1d(src, closed, window, false, &mut pref, &mut suff);
        }
        was
    }
}

/// Van Herk / Gil-Werman 1D sliding-window max (`is_max`) or min over `window`.
fn slide_1d(
    input: &[u16],
    out: &mut [u16],
    window: usize,
    is_max: bool,
    pref: &mut [u16],
    suff: &mut [u16],
) {
    let n = input.len();
    let merge = if is_max { u16::max } else { u16::min };
    let mut start = 0;
    while start < n {
        let end = (start + window).min(n);
        let mut acc = input[start];
        pref[start] = acc;
        for i in start + 1..end {
            acc = merge(acc, input[i]);
            pref[i] = acc;
        }
        let mut acc = input[end - 1];
        suff[end - 1] = acc;
        for i in (start..end - 1).rev() {
            acc = merge(acc, input[i]);
            suff[i] = acc;
        }
        start = end;
    }
    let reach = window - 1;
    for (i, dst) in out.iter_mut().enumerate() {
        *dst = merge(suff[i], pref[i + reach]);
    }
}

/// Van Herk / Gil-Werman sliding-window max/min across contiguous rows of width
/// `across`, keeping row sweeps auto-vectorizable with no transpose.
#[allow(clippy::too_many_arguments)]
fn slide_rows(
    src: &[u16],
    src_h: usize,
    across: usize,
    out: &mut [u16],
    out_h: usize,
    window: usize,
    is_max: bool,
    pref: &mut [u16],
    suff: &mut [u16],
) {
    let mut start = 0;
    while start < src_h {
        let end = (start + window).min(src_h);
        pref[start * across..(start + 1) * across]
            .copy_from_slice(&src[start * across..(start + 1) * across]);
        for r in start + 1..end {
            let (prev, curr) = pref.split_at_mut(r * across);
            let p = &prev[(r - 1) * across..];
            let s = &src[r * across..(r + 1) * across];
            if is_max {
                for ((d, &pv), &sv) in curr[..across].iter_mut().zip(p).zip(s) {
                    *d = pv.max(sv);
                }
            } else {
                for ((d, &pv), &sv) in curr[..across].iter_mut().zip(p).zip(s) {
                    *d = pv.min(sv);
                }
            }
        }
        suff[(end - 1) * across..end * across]
            .copy_from_slice(&src[(end - 1) * across..end * across]);
        for r in (start..end - 1).rev() {
            let (curr, next) = suff.split_at_mut((r + 1) * across);
            let n = &next[..across];
            let s = &src[r * across..(r + 1) * across];
            if is_max {
                for ((d, &nv), &sv) in curr[r * across..].iter_mut().zip(n).zip(s) {
                    *d = nv.max(sv);
                }
            } else {
                for ((d, &nv), &sv) in curr[r * across..].iter_mut().zip(n).zip(s) {
                    *d = nv.min(sv);
                }
            }
        }
        start = end;
    }
    let reach = window - 1;
    for r in 0..out_h {
        let s = &suff[r * across..(r + 1) * across];
        let p = &pref[(r + reach) * across..(r + window) * across];
        let d = &mut out[r * across..(r + 1) * across];
        if is_max {
            for ((dv, &sv), &pv) in d.iter_mut().zip(s).zip(p) {
                *dv = sv.max(pv);
            }
        } else {
            for ((dv, &sv), &pv) in d.iter_mut().zip(s).zip(p) {
                *dv = sv.min(pv);
            }
        }
    }
}

fn meet(one: [[usize; 2]; 2], other: [[usize; 2]; 2]) -> bool {
    (0..2).all(|k| one[0][k] < other[1][k] && other[0][k] < one[1][k])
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
        assert!(sky.edit(&pockets, &change).is_empty());
        assert_eq!(sky.solid(36, 36), 5);
        assert_eq!(sky.solid(28, 28), 29);
        assert!(!outside(&sky, &pockets, [36, 10, 36]));
        // With all of its roof gone it is a yard.
        voxels.fill([22, 27, 22], [52, 29, 52], AIR);
        let cells = pockets.cells_of([22, 27, 22], [52, 29, 52]);
        let change = pockets.edit(&voxels, cells);
        let moved = sky.edit(&pockets, &change);
        assert!(moved.contains(&pockets.cell_at([4, 1, 4])));
        assert!(!moved.contains(&pockets.cell_at([1, 1, 1])));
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
