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

/// Cubes make way for new ones when they have flown so long, in seconds.
const MAKES_WAY: f32 = 0.25;
/// About how long one that makes way is there yet.
const GOES: f64 = 0.6;

struct Throw {
    born: f64,
    /// When the first of them go, and when the last.
    first: f64,
    last: f64,
    cubes: f64,
    /// They make way.
    goes: bool,
}

impl Throw {
    /// About how many are left: they go one by one from when the first does.
    fn left(&self, now: f64) -> f64 {
        self.cubes * ((self.last - now) / (self.last - self.first)).clamp(0.0, 1.0)
    }
}

/// What is in the air or lies there.
#[derive(Default)]
pub(super) struct Air {
    now: f64,
    thrown: Vec<Throw>,
}

impl Air {
    pub fn advance(&mut self, seconds: f64) {
        self.now += seconds;
        self.thrown.retain(|throw| throw.last > self.now);
    }

    pub fn throw(&mut self, [first, last]: [f32; 2], cubes: usize) {
        let at = |seconds| self.now + f64::from(seconds);
        self.thrown.push(Throw {
            born: self.now,
            first: at(first),
            last: at(last),
            cubes: cubes as f64,
            goes: false,
        });
    }

    /// About how many there are.
    pub fn there(&self) -> usize {
        self.left(|_| true).ceil() as usize
    }

    fn left(&self, of: impl Fn(&Throw) -> bool) -> f64 {
        let thrown = self.thrown.iter().filter(|throw| of(throw));
        thrown.map(|throw| throw.left(self.now)).sum()
    }

    /// Whether they give their room to new ones.
    fn makes_way(&self, throw: &Throw) -> bool {
        self.now - throw.born > f64::from(MAKES_WAY)
    }

    /// How many one edit may add where there are to be `most`: half of what
    /// those have left that have only just flown off, so that the next one
    /// shows as well. The others make way.
    pub fn room(&self, most: usize) -> usize {
        let young = self.left(|throw| !throw.goes && !self.makes_way(throw));
        most.saturating_sub(young.ceil() as usize) / 2
    }

    /// Where more than `most` are to stay: those that have flown how long
    /// make way, and what share of them.
    pub fn make_way(&mut self, most: usize) -> Option<(f32, f32)> {
        let over = self.left(|throw| !throw.goes) - most as f64;
        let old = self.left(|throw| !throw.goes && self.makes_way(throw));
        if over < 1.0 || old < 1.0 {
            return None;
        }
        let share = (over / old).min(1.0);
        let now = self.now;
        for throw in &mut self.thrown {
            if !throw.goes && now - throw.born > f64::from(MAKES_WAY) {
                throw.cubes *= 1.0 - share;
            }
        }
        self.thrown.push(Throw {
            born: now,
            first: now,
            last: now + GOES,
            cubes: old * share,
            goes: true,
        });
        Some((MAKES_WAY, share as f32))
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

    /// Of what flies off at once each edit may add half of what is left, and a
    /// moment later as much as ever: what flew before makes way.
    #[test]
    fn the_air_fills_up() {
        let mut air = Air::default();
        assert_eq!(air.room(1_000), 500);
        air.throw([2.0, 4.0], 500);
        assert_eq!((air.room(1_000), air.make_way(1_000)), (250, None));
        air.throw([2.0, 4.0], 500);
        assert_eq!((air.room(1_000), air.make_way(1_000)), (0, None));
        air.advance(1.0);
        assert_eq!((air.room(1_000), air.make_way(1_000)), (500, None));

        // A fourth of those there make way for 250, and are gone soon.
        air.throw([2.0, 4.0], 250);
        assert_eq!(air.make_way(1_000), Some((MAKES_WAY, 0.25)));
        assert_eq!((air.there(), air.make_way(1_000)), (1_250, None));
        air.advance(GOES);
        assert_eq!(air.there(), 1_000);
        // They do too when the game wants fewer.
        assert_eq!(air.make_way(500), Some((MAKES_WAY, 0.5)));
        air.advance(4.0);
        assert_eq!((air.there(), air.room(1_000)), (0, 500));
    }
}
