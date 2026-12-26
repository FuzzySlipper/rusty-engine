//! How many cubes fly: so many for each voxel, at most so many of an edit,
//! and at most so many at once in all.

use super::share;

/// The most cubes one voxel comes apart into: its eight half cubes.
const MOST_OF_ONE: f32 = 8.0;
/// Where more fly than there were voxels, some of these come apart into this
/// many half cubes and the others stay whole, until more than this fly of
/// each.
const BREAKS_INTO: f32 = 4.0;

/// Which of a row of things to take, so many of each on average: one out of
/// each whole one they add up to, at any place in it.
struct Picked {
    seed: u32,
    nth: u32,
    sum: f64,
    one: u32,
    next: f64,
}

impl Picked {
    fn new(seed: u32, nth: u32) -> Self {
        Self {
            seed,
            nth,
            sum: 0.0,
            one: 0,
            next: f64::from(share(seed, 0, nth)),
        }
    }

    /// How many of the next thing, which `of` are wanted of: `most` of it,
    /// and what is over goes to the one after it.
    fn take(&mut self, of: f32, most: u32) -> u32 {
        self.sum += f64::from(of);
        let before = self.one;
        while self.next < self.sum && self.one - before < most {
            self.one += 1;
            self.next = f64::from(self.one) + f64::from(share(self.seed, self.one, self.nth));
        }
        self.one - before
    }
}

/// By voxel, how many cubes it becomes: `wanted` says how many of each, which
/// is less for all of them alike where they are more than `room` together.
/// Voxels with none are left out.
pub(super) fn cubes(
    wanted: impl Iterator<Item = f32> + Clone,
    room: usize,
    seed: u32,
) -> Vec<(usize, u8)> {
    let wanted = wanted.map(|of| of.clamp(0.0, MOST_OF_ONE));
    let all: f64 = wanted.clone().map(f64::from).sum();
    let part = (room as f64 / all.max(1e-6)).min(1.0) as f32;
    let (mut flies, mut breaks) = (Picked::new(seed, 11), Picked::new(seed, 12));
    let mut left = room as u32;
    let mut cubes = Vec::with_capacity(room.min(all as usize + 1));
    for (at, of) in wanted.enumerate() {
        let of = of * part;
        let mut some = flies.take(of.min(1.0), 1);
        if some > 0 && of > 1.0 {
            some += if of <= BREAKS_INTO {
                let further = BREAKS_INTO - 1.0;
                breaks.take((of - 1.0) / further, 1) * further as u32
            } else {
                let further = MOST_OF_ONE - BREAKS_INTO;
                BREAKS_INTO as u32 - 1 + breaks.take(of - BREAKS_INTO, further as u32)
            };
        }
        let some = some.min(left);
        left -= some;
        if some > 0 {
            cubes.push((at, some as u8));
        }
    }
    cubes
}

/// What is in the air or lies there.
#[derive(Default)]
pub(super) struct Air {
    now: f64,
    /// When the first of a throw go, when the last, and how many it had.
    thrown: Vec<(f64, f64, usize)>,
}

impl Air {
    pub fn advance(&mut self, seconds: f64) {
        self.now += seconds;
        self.thrown.retain(|(_, last, _)| *last > self.now);
    }

    pub fn throw(&mut self, [first, last]: [f32; 2], cubes: usize) {
        let at = |seconds| self.now + f64::from(seconds);
        self.thrown.push((at(first), at(last), cubes));
    }

    /// About how many are left: they go one by one from when the first does.
    pub fn there(&self) -> usize {
        let there = self.thrown.iter().map(|(first, last, cubes)| {
            let left = ((last - self.now) / (last - first)).clamp(0.0, 1.0);
            (*cubes as f64 * left).ceil() as usize
        });
        there.sum()
    }

    /// How many one edit may add where there are to be `most`: half of the
    /// room that is left, so that the next one shows as well.
    pub fn room(&self, most: usize) -> usize {
        most.saturating_sub(self.there()) / 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(of: f32, voxels: usize, room: usize) -> (usize, usize, usize) {
        let cubes = cubes(std::iter::repeat_n(of, voxels), room, 7);
        let all = cubes.iter().map(|(_, some)| usize::from(*some)).sum();
        let whole = cubes.iter().filter(|(_, some)| *some == 1).count();
        (all, cubes.len(), whole)
    }

    /// As many fly as are asked for: one for every other voxel, or each voxel
    /// in more than one, and some of them whole as long as that is enough.
    #[test]
    fn so_many_fly_of_each_voxel() {
        assert_eq!(told(1.0, 1_000, 9_999), (1_000, 1_000, 1_000));
        assert_eq!(told(0.5, 1_000, 9_999), (500, 500, 500));
        assert_eq!(told(4.0, 1_000, 9_999), (4_000, 1_000, 0));
        assert_eq!(told(8.0, 1_000, 9_999), (8_000, 1_000, 0));
        assert_eq!(told(0.0, 1_000, 9_999), (0, 0, 0));
        assert_eq!(told(6.0, 1_000, 9_999), (6_000, 1_000, 0));
        let (all, voxels, whole) = told(2.5, 1_000, 9_999);
        assert!((2_498..=2_503).contains(&all), "{all}");
        assert_eq!(voxels, 1_000);
        assert!((498..=502).contains(&whole), "{whole}");
    }

    /// Where that is more than may fly, it is less of all of them alike.
    #[test]
    fn a_cap_is_met_evenly() {
        // As one to one, not a quarter of them in four.
        assert_eq!(told(4.0, 1_000, 1_000), (1_000, 1_000, 1_000));
        let some = cubes(std::iter::repeat_n(1.0, 1_000), 100, 7);
        assert_eq!(some.len(), 100);
        for (at, (voxel, cubes)) in some.into_iter().enumerate() {
            assert!((at * 10..at * 10 + 10).contains(&voxel), "{at}: {voxel}");
            assert_eq!(cubes, 1);
        }
        // What is wanted more of has more of them under it as well.
        let wanted = (0..1_000).map(|at| if at < 500 { 3.0 } else { 1.0 });
        let some = cubes(wanted, 400, 7);
        let first = some.iter().filter(|(voxel, _)| *voxel < 500).count();
        assert_eq!((some.len(), first), (400, 300));
    }

    /// The more there is in the air, the less an edit may add.
    #[test]
    fn the_air_fills_up() {
        let mut air = Air::default();
        assert_eq!(air.room(1_000), 500);
        air.throw([2.0, 4.0], 500);
        assert_eq!(air.room(1_000), 250);
        air.advance(3.0);
        assert_eq!(air.room(1_000), 375);
        air.advance(1.0);
        assert_eq!(air.room(1_000), 500);
    }
}
