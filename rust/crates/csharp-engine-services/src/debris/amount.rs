//! How many cubes fly: so many for each voxel, at most so many of an edit,
//! and at most so many at once in all.

use std::collections::BTreeMap;

use render_presentation::DebrisThrow;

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
const MAKES_WAY: f64 = 0.25;

/// One that flies or lies there.
struct Cube {
    /// Which it is: its throw, and its number in that.
    throw: u64,
    piece: u32,
    /// How long it is there in all, if nothing has it go early.
    seconds: f32,
    ends: f64,
    /// It makes way.
    goes: bool,
}

impl Cube {
    fn old(&self, now: f64) -> bool {
        now - (self.ends - f64::from(self.seconds)) > MAKES_WAY
    }
}

/// What is in the air or lies there, cube by cube as the renderer has them.
#[derive(Default)]
pub(super) struct Air {
    now: f64,
    cubes: Vec<Cube>,
}

impl Air {
    pub fn advance(&mut self, seconds: f64) {
        self.now += seconds;
        self.cubes.retain(|cube| cube.ends > self.now);
    }

    pub fn throw(&mut self, throw: &DebrisThrow) {
        let now = self.now;
        let pieces = 0..throw.pieces.len() as u32;
        self.cubes.extend(pieces.map(|piece| {
            let seconds = throw.seconds_of(piece);
            Cube {
                throw: throw.throw,
                piece,
                seconds,
                ends: now + f64::from(seconds),
                goes: false,
            }
        }));
    }

    /// How many there are.
    pub fn there(&self) -> usize {
        self.cubes.len()
    }

    /// How many one edit may add where there are to be `most`: half of what is
    /// free, so that the next one shows as well.
    pub fn room(&self, most: usize) -> usize {
        most.saturating_sub(self.there()).div_ceil(2)
    }

    /// Have the oldest go where more than half of `most` would stay, so that
    /// there is room for what comes next: those with the least time left,
    /// which are here and there among those of a throw. By throw, which of its
    /// pieces go.
    pub fn make_way(&mut self, most: usize) -> BTreeMap<u64, Vec<u32>> {
        let stay = self.cubes.iter().filter(|cube| !cube.goes).count();
        let over = stay.saturating_sub(most.div_ceil(2));
        let mut going = BTreeMap::<u64, Vec<u32>>::new();
        if over == 0 {
            return going;
        }
        let now = self.now;
        let mut old: Vec<_> = (self.cubes.iter_mut())
            .filter(|cube| !cube.goes && cube.old(now))
            .collect();
        if over < old.len() {
            old.select_nth_unstable_by(over, |a, b| a.ends.total_cmp(&b.ends));
        }
        for cube in old.into_iter().take(over) {
            let goes_in = DebrisThrow::goes_in(cube.seconds);
            cube.ends = cube.ends.min(now + f64::from(goes_in));
            cube.goes = true;
            going.entry(cube.throw).or_default().push(cube.piece);
        }
        going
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

    /// Each edit may add half of what is free, and what flew before makes way
    /// for the next: never more than there are to be.
    #[test]
    fn the_air_fills_up() {
        let mut air = Air::default();
        let mut thrown = 0;
        let mut throw = |air: &mut Air, count| {
            thrown += 1;
            air.throw(&DebrisThrow {
                throw: thrown,
                pose: render_presentation::DebrisPose {
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
                cell_size: 0.1,
                seed: 7 + thrown as u32,
                spin: [0.0; 3],
                tumble: 0.0,
                gravity: [0.0; 3],
                seconds: [2.0, 4.0],
                looks: Vec::new(),
                pieces: vec![[0; 4]; count],
            });
        };
        let went = |going: BTreeMap<u64, Vec<u32>>| -> Vec<_> {
            going
                .into_iter()
                .map(|(at, some)| (at, some.len()))
                .collect()
        };
        assert_eq!(air.room(1_000), 500);
        throw(&mut air, 500);
        throw(&mut air, 250);
        assert_eq!((air.there(), air.room(1_000)), (750, 125));
        // What has only just flown off stays.
        assert!(air.make_way(1_000).is_empty());
        air.advance(1.0);
        let going = air.make_way(1_000);
        let first: f64 = (going[&1].iter()).map(|piece| f64::from(*piece)).sum();
        // From all over the throw.
        assert!((200.0..300.0).contains(&(first / going[&1].len() as f64)));
        assert_eq!(going.values().map(Vec::len).sum::<usize>(), 250);
        assert!(air.make_way(1_000).is_empty());
        air.advance(0.61);
        assert_eq!((air.there(), air.room(1_000)), (500, 250));
        // The older ones first.
        throw(&mut air, 250);
        air.advance(0.3);
        let left = 750 - air.there();
        let going = went(air.make_way(1_000));
        assert_eq!(
            going.iter().map(|(_, some)| some).sum::<usize>(),
            250 - left
        );
        assert!(going.iter().all(|(at, _)| *at < 3), "{going:?}");
        // They do too when the game wants fewer.
        air.advance(0.61);
        assert!(air.there() <= 500);
        air.make_way(100);
        air.advance(0.61);
        assert_eq!(air.there(), 50);
        air.advance(4.0);
        assert_eq!(air.there(), 0);
        // One is enough to see something.
        assert_eq!((air.room(1), air.room(0)), (1, 0));
    }
}
