//! What a shock reaches in water, iron and gratings.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque},
};

use flow_water::{Conductors, Gratings, Readings, Sheet, Shock, Tank, Through, Water};
use voxel_bodies_fixture::{CellBox, Grid};
use voxel_pockets::{Pockets, Voxels, AIR};
use voxel_water_fixture::VOXEL;

const ROCK: u8 = 1;
const IRON: u8 = 2;
/// Lets water through.
const GRATE: u8 = 3;
const GRASS: u8 = 4;
const SIDE: usize = 8;
const DEPTH: f32 = 0.01;

/// A place whose water has just been let in.
struct Place {
    grid: Grid,
    pockets: Pockets,
    gratings: Gratings,
    water: Readings,
    solids: [bool; 256],
    grates: BTreeSet<u16>,
}

impl Place {
    fn new(grid: Grid, water: &[CellBox]) -> Self {
        let size = grid.dims.map(|edge| edge as usize);
        let mut voxels = Voxels::filled(size, AIR);
        let dims = size.map(|along| along / SIDE);
        let mut open: BTreeMap<u32, Vec<(u16, u16)>> = BTreeMap::new();
        for (index, &material) in grid.cells.iter().enumerate() {
            let at = grid.cell(index).map(|at| at as usize);
            if material == GRATE || material == GRASS {
                let [x, y, z] = at.map(|along| along / SIDE);
                let cell = (x + dims[0] * (y + dims[1] * z)) as u32;
                let [x, y, z] = at.map(|along| along % SIDE);
                let voxel = (x + SIDE * (y + SIDE * z)) as u16;
                open.entry(cell).or_default().push((voxel, material.into()));
            } else {
                voxels.set(at, material);
            }
        }
        let gratings = open
            .into_iter()
            .map(|(cell, all)| (cell, all.into()))
            .collect();
        let pockets = Pockets::read(&voxels, SIDE);
        let mut flow = Water::new(&pockets, f64::from(VOXEL));
        let tanks: Vec<Tank> = (water.iter())
            .map(|body| Tank {
                min: body.min.map(|at| at as usize),
                max: body.max.map(|at| at as usize),
                level: body.max[1] as f32 * VOXEL,
            })
            .collect();
        flow.fill(&pockets, &tanks);
        let (_, water) = Sheet::new(&pockets, &flow, [false; 256]).read(&pockets, &flow);
        let mut solids = [false; 256];
        solids[usize::from(IRON)] = true;
        Self {
            grid,
            pockets,
            gratings,
            water,
            solids,
            grates: BTreeSet::from([u16::from(GRATE)]),
        }
    }

    fn conductors(&self) -> Conductors<'_> {
        Conductors {
            pockets: &self.pockets,
            gratings: &self.gratings,
            water: Some(&self.water),
            solids: &self.solids,
            grates: &self.grates,
            edge: VOXEL,
            depth: DEPTH,
            touch: 0.05,
        }
    }

    /// Whether a voxel has water in it that is deep enough.
    fn wet(&self, at: [u32; 3]) -> bool {
        let [x, _, z] = middle(at);
        let sample = (self.water).sample(&self.pockets, [x, at[1] as f32 * VOXEL + DEPTH, z]);
        sample.is_some_and(|sample| sample.wet)
    }

    /// Whether a voxel carries a shock: metal, water, or what runs over an edge
    /// into water a voxel lower.
    fn carries(&self, at: [u32; 3]) -> bool {
        let material = self.grid.get(at);
        let air = material == 0 || material == GRASS;
        let falls = || {
            let under = at[1] > 0 && self.wet([at[0], at[1] - 1, at[2]]);
            under && beside(at, self.grid.dims).any(|to| to[1] == at[1] && self.wet(to))
        };
        material == IRON || material == GRATE || self.wet(at) || (air && falls())
    }
}

/// Everything that a flood of the voxels gets to from one that carries.
fn flood(live: &BTreeSet<[u32; 3]>, dims: [u32; 3], from: [u32; 3]) -> BTreeSet<[u32; 3]> {
    let mut flooded = BTreeSet::from([from]);
    let mut next = VecDeque::from([from]);
    while let Some(at) = next.pop_front() {
        for to in beside(at, dims) {
            if live.contains(&to) && flooded.insert(to) {
                next.push_back(to);
            }
        }
    }
    flooded
}

/// How far it is from a voxel to each that a flood gets to, in voxels, by their
/// middles: to a face, an edge or a corner, where there is a way round it by
/// faces. So a tenth too far at most.
fn walk(live: &BTreeSet<[u32; 3]>, from: [u32; 3]) -> BTreeMap<[u32; 3], f32> {
    fn joined(live: &BTreeSet<[u32; 3]>, from: [u32; 3], to: [u32; 3]) -> bool {
        from == to
            || (0..3).any(|k| {
                let mut next = from;
                next[k] = to[k];
                next != from && live.contains(&next) && joined(live, next, to)
            })
    }
    let mut walked = BTreeMap::new();
    let mut next = BinaryHeap::from([(Reverse(0_u32), from)]);
    while let Some((Reverse(far), at)) = next.pop() {
        if walked.contains_key(&at) {
            continue;
        }
        walked.insert(at, far as f32 / 1000.0);
        for step in 0..27 {
            let by = [step % 3, step / 3 % 3, step / 9];
            let Some(to) = (0..3).try_fold(at, |mut to, k| {
                to[k] = (at[k] + by[k]).checked_sub(1)?;
                Some(to)
            }) else {
                continue;
            };
            let axes = by.iter().filter(|by| **by != 1).count();
            if axes > 0 && !walked.contains_key(&to) && joined(live, at, to) {
                next.push((Reverse(far + [0, 1000, 1414, 1732][axes]), to));
            }
        }
    }
    walked
}

/// The voxels beside one, by faces.
fn beside(at: [u32; 3], dims: [u32; 3]) -> impl Iterator<Item = [u32; 3]> {
    (0..6).filter_map(move |side| {
        let (axis, mut to) = (side / 2, at);
        to[axis] = if side % 2 == 0 {
            at[axis].checked_sub(1)?
        } else {
            at[axis] + 1
        };
        (to[axis] < dims[axis]).then_some(to)
    })
}

fn middle(voxel: [u32; 3]) -> [f32; 3] {
    voxel.map(|along| (along as f32 + 0.5) * VOXEL)
}

/// Two puddles two voxels deep in a floor, a bank of rock between them, and
/// what lies there.
fn puddles(between: &[(CellBox, u8)]) -> Place {
    let mut grid = Grid::filled([40, 16, 16], ROCK);
    grid.fill(CellBox::new([1, 6, 1], [39, 15, 15]), 0);
    let pools = [([3, 4, 3], [13, 6, 13]), ([21, 4, 3], [36, 6, 13])];
    let pools = pools.map(|(min, max)| CellBox::new(min, max));
    for pool in pools {
        grid.fill(pool, 0);
    }
    for (cells, material) in between {
        grid.fill(*cells, *material);
    }
    Place::new(grid, &pools)
}

#[test]
fn iron_between_two_puddles_joins_them_and_nothing_else_does() {
    let hit = [1.0, 6.0 * VOXEL - 0.01, 1.0];
    let feet = [30.5 * VOXEL, 4.0 * VOXEL, 1.0];
    let near = [1.5, 4.0 * VOXEL, 1.4];
    let bank = [17.0 * VOXEL, 6.0 * VOXEL, 1.0];
    let shock = |place: &Place| {
        let conductors = place.conductors();
        let shock = Shock::from(&conductors, hit, 50.0);
        [near, feet, bank].map(|point| shock.at(&conductors, point))
    };
    let [near, feet, bank] = shock(&puddles(&[]));
    assert!((near.unwrap() - 0.68).abs() < 0.05, "{near:?}");
    assert_eq!([feet, bank], [None; 2]);

    // A bar through the bank, under the water on both sides.
    let bar = CellBox::new([13, 4, 7], [21, 5, 8]);
    // One that lies over the bank with its ends on the water, and one whose
    // ends hang in it.
    let over = CellBox::new([12, 6, 7], [22, 7, 9]);
    let hook = [
        over,
        CellBox::new([12, 5, 7], [13, 6, 9]),
        CellBox::new([21, 5, 7], [22, 6, 9]),
    ];
    for material in [IRON, GRATE] {
        let [near, feet, _] = shock(&puddles(&[(bar, material)]));
        assert!(near.is_some());
        let feet = feet.unwrap();
        assert!((2.8..3.3).contains(&feet), "{material}: {feet}");
        let bent = shock(&puddles(&hook.map(|cells| (cells, material))));
        assert!(bent.iter().all(Option::is_some), "{material}: {bent:?}");
    }
    for material in [ROCK, GRASS] {
        let [near, feet, bank] = shock(&puddles(&hook.map(|cells| (cells, material))));
        assert!(near.is_some());
        assert_eq!([feet, bank], [None; 2], "{material}");
    }
    // Held a voxel over the water.
    let above = CellBox::new([12, 7, 7], [22, 8, 9]);
    assert_eq!(shock(&puddles(&[(above, IRON)]))[1], None);
}

#[test]
fn a_kerb_parts_two_puddles_that_lie_in_one_cell() {
    let puddles = |kerb: u32| {
        let mut grid = Grid::filled([16, 16, 8], ROCK);
        grid.fill(CellBox::new([1, 3, 1], [15, 15, 7]), 0);
        let pools =
            [[1, 5], [5 + kerb, 15]].map(|[from, to]| CellBox::new([from, 2, 1], [to, 3, 7]));
        for pool in pools {
            grid.fill(pool, 0);
        }
        Place::new(grid, &pools)
    };
    for (kerb, reached) in [(0, true), (1, false), (2, false)] {
        let place = puddles(kerb);
        let shock = Shock::from(&place.conductors(), middle([2, 2, 3]), 10.0);
        let far = shock.at(&place.conductors(), middle([14, 2, 3]));
        assert_eq!(far.is_some(), reached, "{kerb}");
    }
}

#[test]
fn water_carries_it_over_an_edge_a_voxel_high_and_no_higher() {
    for (drop, reached) in [(0, true), (1, true), (2, false), (5, false)] {
        let mut grid = Grid::filled([32, 24, 16], ROCK);
        let upper = CellBox::new([1, 8, 1], [12, 10, 15]);
        let lower = CellBox::new([12, 6 - drop, 1], [31, 9 - drop, 15]);
        let place = {
            for pool in [upper, lower] {
                grid.fill(CellBox::new(pool.min, [pool.max[0], 23, 15]), 0);
            }
            Place::new(grid, &[upper, lower])
        };
        let shock = Shock::from(&place.conductors(), middle([3, 8, 7]), 50.0);
        let far = shock.at(&place.conductors(), middle([28, 7 - drop, 7]));
        assert_eq!(far.is_some(), reached, "{drop}");
    }
}

#[test]
fn it_goes_round_a_corner_and_as_far_as_it_reaches() {
    // Two passages that meet at a right angle, half full.
    let mut grid = Grid::filled([64, 16, 64], ROCK);
    let legs = [([2, 2, 2], [62, 6, 6]), ([58, 2, 2], [62, 6, 62])];
    let legs = legs.map(|(min, max)| CellBox::new(min, max));
    for leg in legs {
        grid.fill(leg, 0);
        grid.fill(
            CellBox::new([leg.min[0], 6, leg.min[2]], [leg.max[0], 12, leg.max[2]]),
            0,
        );
    }
    let place = Place::new(grid, &legs);
    let conductors = place.conductors();
    let [from, to] = [[3, 4, 4], [60, 4, 60]].map(middle);
    let shock = Shock::from(&conductors, from, 50.0);
    let distance = shock.at(&conductors, to).unwrap();
    // Round the inner corner at (58, 6).
    let leg = |x: f32, z: f32| x.hypot(z) * VOXEL;
    let shortest = leg(54.5, 1.5) + leg(2.5, 54.5);
    assert!(
        (shortest - 0.01..shortest + 0.4).contains(&distance),
        "{distance} {shortest}"
    );
    assert!(shock
        .places()
        .windows(2)
        .all(|two| two[0].distance <= two[1].distance));

    let short = Shock::from(&conductors, from, 5.0);
    assert!(short.places().len() < shock.places().len() / 2);
    assert!(short.places().iter().all(|place| place.distance <= 5.0));
    assert_eq!(short.at(&conductors, to), None);
    assert!(Shock::from(&conductors, middle([20, 9, 4]), 5.0)
        .places()
        .is_empty());
}

#[test]
fn it_reaches_what_a_flood_of_the_voxels_does() {
    let mut seed = 1_u64;
    let mut draw = |below: u32| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as u32) % below
    };
    let dims = [48, 24, 32];
    let (mut met, mut missed, mut detours) = (0, 0, Vec::new());
    for scene in 0..24 {
        // Pools at one height among rocks, bars and gratings.
        let mut grid = Grid::filled(dims, ROCK);
        grid.fill(CellBox::new([1, 1, 1], [47, 23, 31]), 0);
        let mut fill = |grid: &mut Grid, material, longest: [u32; 3]| {
            let min = dims.map(&mut draw);
            let max = [0, 1, 2].map(|k| (min[k] + 1 + draw(longest[k])).min(dims[k]));
            grid.fill(CellBox::new(min, max), material);
        };
        for _ in 0..14 {
            fill(&mut grid, ROCK, [6, 24, 32]);
            fill(&mut grid, ROCK, [48, 24, 5]);
        }
        for _ in 0..6 {
            fill(&mut grid, IRON, [20, 2, 2]);
            fill(&mut grid, GRATE, [2, 2, 20]);
            fill(&mut grid, GRASS, [6, 3, 6]);
        }
        // Of two heights, the higher one up to three voxels above.
        let high = 9 + scene % 4;
        let pools = [
            CellBox::new([0, 0, 0], [20, high, 32]),
            CellBox::new([20, 0, 0], [48, 9, 32]),
        ];
        let place = Place::new(grid, &pools);
        let conductors = place.conductors();
        let all = (0..place.grid.cells.len()).map(|index| place.grid.cell(index));
        let live: BTreeSet<[u32; 3]> = all.filter(|at| place.carries(*at)).collect();
        for (turn, from) in live.iter().step_by(live.len() / 4 + 1).enumerate() {
            let shock = Shock::from(&conductors, middle(*from), 1000.0);
            let flooded = flood(&live, dims, *from);
            // The slower one from one of them.
            let walked = (turn == scene as usize % 4).then(|| walk(&live, *from));
            for (at, far) in walked.unwrap_or_default() {
                let far = far * VOXEL;
                // On its floor, as the water may be shallow.
                let [x, _, z] = middle(at);
                let floor = [x, at[1] as f32 * VOXEL + 0.005, z];
                let gone = shock.at(&conductors, floor).unwrap();
                // Never through what does not conduct, and round corners by no
                // great detour.
                assert!(
                    (0.88 * far - 0.13..1.25 * far + 2.0).contains(&gone),
                    "scene {scene}: {gone} m to {at:?} from {from:?}, not {far}"
                );
                detours.push(gone - far);
            }
            for at in &live {
                // Nearer than any voxel beside it.
                let conductors = Conductors {
                    touch: 0.001,
                    ..conductors
                };
                let [x, _, z] = middle(*at);
                let floor = [x, at[1] as f32 * VOXEL + 0.005, z];
                let reached = shock.at(&conductors, floor).is_some();
                let flooded = flooded.contains(at);
                assert_eq!(reached, flooded, "scene {scene}: {at:?} from {from:?}");
                met += usize::from(reached);
                missed += usize::from(!reached);
            }
        }
    }
    detours.sort_by(f32::total_cmp);
    assert!(detours[detours.len() * 99 / 100] < 0.7);
    assert!(met > 50_000 && missed > 20_000, "{met} {missed}");
}

#[test]
fn it_goes_round_a_gap_within_a_cell() {
    let mut grid = Grid::filled([8; 3], ROCK);
    // Two rails that a crossbar joins at one end.
    for (min, max) in [
        ([1, 3, 0], [2, 4, 8]),
        ([3, 3, 0], [4, 4, 8]),
        ([1, 3, 7], [4, 4, 8]),
    ] {
        grid.fill(CellBox::new(min, max), IRON);
    }
    let place = Place::new(grid, &[]);
    let conductors = place.conductors();
    let [strike, far, bar] = [[1, 3, 0], [3, 3, 0], [2, 3, 7]].map(middle);
    let short = Shock::from(&conductors, strike, 1.2);
    assert_eq!(short.at(&conductors, far), None);
    assert!(short.at(&conductors, bar).is_some());
    let long = Shock::from(&conductors, strike, 3.0);
    let round = long.at(&conductors, far).unwrap();
    // Along the inner sides of the rails, or along their middles.
    assert!((1.75..2.01).contains(&round), "{round}");

    // Rails that only an edge of a voxel is common to are two.
    let mut grid = Grid::filled([8; 3], ROCK);
    grid.fill(CellBox::new([0, 3, 0], [4, 4, 1]), IRON);
    grid.fill(CellBox::new([4, 3, 1], [8, 4, 2]), IRON);
    let place = Place::new(grid.clone(), &[]);
    let [strike, far] = [[1, 3, 0], [6, 3, 1]].map(middle);
    let shock = |place: &Place| {
        let shock = Shock::from(&place.conductors(), strike, 3.0);
        shock.at(&place.conductors(), far)
    };
    assert_eq!(shock(&place), None);
    // Joined a long way round, they are one, and no nearer.
    for (min, max) in [
        ([0, 3, 0], [1, 4, 8]),
        ([0, 3, 7], [8, 4, 8]),
        ([7, 3, 1], [8, 4, 8]),
    ] {
        grid.fill(CellBox::new(min, max), IRON);
    }
    let round = shock(&Place::new(grid, &[])).unwrap();
    assert!((2.3..2.8).contains(&round), "{round}");
}

#[test]
fn what_it_reached_is_in_order_and_no_farther_than_its_reach() {
    // A cell of iron, and a voxel more beside it.
    let mut grid = Grid::filled([16, 8, 8], ROCK);
    grid.fill(CellBox::new([0; 3], [8; 3]), IRON);
    grid.fill(CellBox::new([8, 3, 3], [9, 4, 4]), IRON);
    let place = Place::new(grid, &[]);
    let conductors = place.conductors();
    let shocked = |reach: f32| -> Vec<f32> {
        let shock = Shock::from(&conductors, middle([7, 3, 3]), reach);
        let near = shock.at(&conductors, middle([8, 3, 3]));
        assert_eq!(near, Some(VOXEL));
        shock.places().iter().map(|place| place.distance).collect()
    };
    assert_eq!(shocked(0.2), [VOXEL]);
    assert_eq!(shocked(3.0), [VOXEL, 4.0 * VOXEL]);
}

#[test]
fn it_says_what_there_is_to_see() {
    let post = CellBox::new([8, 4, 7], [9, 12, 8]);
    let place = puddles(&[(post, IRON)]);
    let shock = Shock::from(&place.conductors(), [1.4, 0.7, 1.4], 50.0);
    let count = |through| {
        let all = shock.places().iter();
        all.filter(|place| place.through == through).count()
    };
    // The post stands in two cells, and what is in the water sees neither part.
    assert_eq!([count(Through::Depths), count(Through::Solid)], [0, 2]);
    assert_eq!(count(Through::Surface), 4);
    let high = 6.0 * VOXEL;
    let mut open = (shock.places().iter()).filter(|place| place.through == Through::Surface);
    assert!(open.all(|place| (place.at[1] - high).abs() < 0.02));

    // Two metres of water: half its cells have none of the surface.
    let mut grid = Grid::filled([32, 24, 32], ROCK);
    let pool = CellBox::new([0, 0, 0], [32, 14, 32]);
    grid.fill(CellBox::new([0, 0, 0], [32, 24, 32]), 0);
    let place = Place::new(grid, &[pool]);
    let shock = Shock::from(&place.conductors(), middle([3, 3, 3]), 50.0);
    let depths = (shock.places().iter()).filter(|place| place.through == Through::Depths);
    assert_eq!([depths.count(), shock.places().len()], [16, 32]);
}
