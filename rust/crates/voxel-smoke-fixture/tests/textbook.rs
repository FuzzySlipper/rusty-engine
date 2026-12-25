//! The coarse transport against what building engineers write down for doors,
//! chimneys and walls, at cells of 1 m and 0.5 m and wherever the wall stands
//! in them.

use std::collections::BTreeSet;

use flow_smoke::{holds, Readings, Smoke, Thermal, AIR_CAPACITY, AMBIENT, STEP, SURFACE};
use voxel_pockets::{Node, Pockets, Voxels, AIR};
use voxel_smoke_fixture::scene::{Span, VOXEL};

const WALL: u8 = 1;
/// Walls that take next to no heat, so that only the air decides.
const COLD_BLOODED: Thermal = Thermal {
    conductivity: 1e-9,
    capacity: 1e6,
};

struct Place {
    pockets: Pockets,
    smoke: Smoke,
    readings: Readings,
}

impl Place {
    fn new(voxels: &Voxels, side: usize, solid: Thermal) -> Self {
        let pockets = Pockets::read(voxels, side);
        let mut smoke = Smoke::new(VOXEL);
        smoke.set_material(&pockets, WALL, solid);
        Self {
            readings: smoke.readings(),
            pockets,
            smoke,
        }
    }

    fn step(&mut self) {
        self.smoke.run(&self.pockets, STEP);
        self.readings = self.smoke.readings();
    }

    /// Holds the air of a box of voxels at some warmth, and says what heat
    /// that took.
    fn hold(&mut self, min: [usize; 3], max: [usize; 3], warmth: f64) -> f64 {
        let airs = self.airs(Span(min, max).voxels());
        self.hold_airs(&airs, warmth)
    }

    fn airs(&self, voxels: impl Iterator<Item = [usize; 3]>) -> BTreeSet<(Node, [usize; 3])> {
        let mut airs = std::collections::BTreeMap::new();
        for voxel in voxels {
            if let Some(pocket) = self.pockets.pocket_at(voxel) {
                airs.entry(pocket).or_insert(voxel);
            }
        }
        airs.into_iter().collect()
    }

    fn hold_airs(&mut self, airs: &BTreeSet<(Node, [usize; 3])>, warmth: f64) -> f64 {
        let gives: Vec<_> = (airs.iter())
            .map(|&(node, voxel)| {
                let pocket = &self.pockets.pockets(node.cell)[usize::from(node.index)];
                let volume = f64::from(pocket.voxels) * VOXEL.powi(3);
                let is = f64::from(self.readings.air(&self.pockets, voxel).warmth);
                (node, [(warmth - is) * AIR_CAPACITY * volume, 0.0, 0.0, 0.0])
            })
            .collect();
        let given = gives.iter().map(|(_, [joules, ..])| joules).sum();
        self.smoke.give(&self.pockets, gives, Vec::new());
        given
    }
}

/// What a cubic metre of air can hold of water, by a steam table, less the 9 g
/// that are in it outside.
#[test]
fn air_holds_the_water_that_it_does() {
    for (celsius, grams) in [(15.0, 12.8), (40.0, 51.1), (60.0, 130.0), (100.0, 598.0)] {
        let holds = holds(celsius - AMBIENT);
        println!("{celsius} degrees: {holds:.1} g and 9");
        assert!((holds - grams + 9.0).abs() < 0.02 * grams, "{holds}");
    }
}

/// Half a kilogram of steam in a corner of a room 4 by 3 by 4 m: a cloud, which
/// is gone within half a minute, and sooner in a warm room.
#[test]
fn steam_clears_and_sooner_in_warm_air() {
    let mut voxels = Voxels::filled([48, 32, 48], AIR);
    voxels.fill([0; 3], [48, 32, 48], WALL);
    voxels.fill([8, 4, 8], [40, 28, 40], AIR);
    let shows = |warmth: f64, seconds: f64| {
        let mut place = Place::new(&voxels, 4, COLD_BLOODED);
        let (min, max) = ([8, 4, 8], [40, 28, 40]);
        place.hold(min, max, warmth);
        let corner = place.airs(Span([8; 3], [12; 3]).voxels());
        let (node, _) = corner.into_iter().next().expect("air");
        let steam = vec![(node, [0.0, 0.0, 0.0, 500.0])];
        place.smoke.give(&place.pockets, steam, Vec::new());
        for _ in 0..(seconds / STEP) as u32 {
            place.step();
        }
        place.readings.room(&place.pockets, min, max).mist
    };
    let grams = [0.0, 25.0].map(|warm| [1.0, 2.0, 4.0, 8.0, 16.0, 30.0].map(|s| shows(warm, s)));
    println!("{grams:.0?}");
    let [cold, warm] = grams;
    assert!(cold[2] > 100.0 && cold[5] < 2.0);
    assert!(warm[0] > 250.0 && warm[3] < 0.7 * cold[3] && warm[4] < 1.0);
}

/// Two rooms 6 by 3 by 6 m, one 10 K warmer, and a doorway 1 by 2 m between.
#[test]
fn a_doorway_exchanges_what_a_doorway_does() {
    let lift = 9.81 * 10.0 / (AMBIENT + 273.15 + 5.0);
    // Each way: a third of the doorway at a discharge of 0.6.
    let expected = 0.6 / 3.0 * 1.0 * (lift * 2.0_f64.powi(3)).sqrt();
    let mut worst = 1.0_f64;
    for (side, offsets) in [(8, 0..8), (4, 0..4)] {
        for offset in offsets {
            let mut voxels = Voxels::filled([112, 32, 56], WALL);
            let wall = 50 + offset;
            voxels.fill([2, 2, 2], [wall, 26, 50], AIR);
            voxels.fill([wall + 1, 2, 2], [106, 26, 50], AIR);
            voxels.fill([wall, 2, 22], [wall + 1, 18, 30], AIR);
            let mut place = Place::new(&voxels, side, COLD_BLOODED);
            let mut taken = 0.0;
            for turn in 0..200 {
                // Not up to the wall: a cell in the doorway belongs to both.
                place.hold([2, 2, 2], [wall - 7, 26, 50], 10.0);
                let gained = place.hold([wall + 8, 2, 2], [106, 26, 50], 0.0);
                place.step();
                if turn >= 100 {
                    taken -= gained;
                }
            }
            // The heat the cool room was rid of came with the air that
            // crossed.
            let flow = taken / (10.0 * AIR_CAPACITY * 10.0);
            println!(
                "doorway, cells of {side}, wall at {offset}: {flow:.3} m³/s for {expected:.3}"
            );
            worst = worst.max((flow / expected).max(expected / flow));
        }
    }
    assert!(worst < 1.45, "one is off by a factor of {worst}");
}

/// A warm room with a hole low and a hole high in its outer wall.
#[test]
fn a_chimney_draws_as_one_does() {
    // Two holes of 0.5 by 0.5 m, their middles 2 m apart, 10 K.
    let lift = 9.81 * 10.0 / (AMBIENT + 273.15);
    let hole: f64 = 0.25;
    let expected = 0.6 * hole / 2.0_f64.sqrt() * (2.0 * lift * 2.0).sqrt();
    let mut worst = 1.0_f64;
    for (side, offsets) in [(8, 0..8), (4, 0..4)] {
        for offset in offsets {
            let mut voxels = Voxels::filled([64, 40, 48], AIR);
            let (x, y) = (12 + offset, 2 + offset / 2);
            voxels.fill([x, 0, 4], [x + 32, y, 44], WALL);
            voxels.fill([x, y, 4], [x + 32, y + 26, 44], WALL);
            voxels.fill([x + 2, y + 2, 6], [x + 30, y + 24, 42], AIR);
            voxels.fill([x, y + 3, 20], [x + 2, y + 7, 24], AIR);
            voxels.fill([x, y + 19, 20], [x + 2, y + 23, 24], AIR);
            let mut place = Place::new(&voxels, side, COLD_BLOODED);
            for _ in 0..200 {
                place.hold([x + 10, y + 2, 6], [x + 30, y + 24, 42], 10.0);
                place.step();
            }
            // The heat it takes to keep the room warm is what leaves it.
            let mut given = 0.0;
            for _ in 0..100 {
                given += place.hold([x + 10, y + 2, 6], [x + 30, y + 24, 42], 10.0);
                place.step();
            }
            let flow = given / (10.0 * AIR_CAPACITY * 10.0);
            println!(
                "chimney, cells of {side}, place at {offset}: {flow:.3} m³/s for {expected:.3}"
            );
            worst = worst.max((flow / expected).max(expected / flow));
        }
    }
    assert!(worst < 1.45, "one is off by a factor of {worst}");
}

/// The same chimney, its holes in a wall that runs at 45 degrees to the
/// cells.
#[test]
fn a_chimney_in_an_askew_wall_draws_as_one_does() {
    let lift = 9.81 * 10.0 / (AMBIENT + 273.15);
    // Three columns out of a staircase of voxels, four high.
    let hole = 3.0 * 2.0_f64.sqrt() * 4.0 * VOXEL * VOXEL;
    let expected = 0.6 * hole / 2.0_f64.sqrt() * (2.0 * lift * 2.0).sqrt();
    let mut worst = 1.0_f64;
    for (side, offsets) in [(8, 0..8), (4, 0..4)] {
        for offset in offsets {
            let mut voxels = Voxels::filled([64, 40, 64], AIR);
            let y = 2 + offset / 2;
            // Inside is where x falls short of z by more than the wall.
            let room = Span([4, y, 2], [62, y + 26, 60]);
            for voxel in room.voxels() {
                let [x, up, z] = voxel;
                let (inside, wall) = (x + 4 < z + offset, x + 4 == z + offset);
                let edge = x < 6 || z >= 58 || up < y + 2 || up >= y + 24;
                let holed = (30..33).contains(&z)
                    && [y + 3, y + 19]
                        .iter()
                        .any(|low| (*low..low + 4).contains(&up));
                if (inside && edge) || (wall && !holed) {
                    voxels.set(voxel, WALL);
                }
            }
            let mut place = Place::new(&voxels, side, COLD_BLOODED);
            let warm = place.airs(room.voxels().filter(|[x, up, z]| {
                x + 18 < z + offset && (y + 2..y + 24).contains(up) && *x >= 6 && *z < 58
            }));
            for _ in 0..200 {
                place.hold_airs(&warm, 10.0);
                place.step();
            }
            let mut given = 0.0;
            for _ in 0..100 {
                given += place.hold_airs(&warm, 10.0);
                place.step();
            }
            let flow = given / (10.0 * AIR_CAPACITY * 10.0);
            println!("askew, cells of {side}, wall at {offset}: {flow:.3} m³/s for {expected:.3}");
            worst = worst.max((flow / expected).max(expected / flow));
        }
    }
    assert!(worst < 1.7, "one is off by a factor of {worst}");
}

/// Two rooms with a wall between and no opening: the wall passes what its
/// surfaces and its thickness let through.
#[test]
fn a_wall_passes_the_heat_its_thickness_lets_through() {
    for (conductivity, side) in [(45.0, 8), (45.0, 4), (0.04, 8), (0.04, 4)] {
        for offset in 0..side {
            let mut voxels = Voxels::filled([64, 16, 16], AIR);
            let wall = 24 + offset;
            voxels.fill([wall, 0, 0], [wall + 1, 16, 16], WALL);
            let solid = Thermal {
                conductivity,
                capacity: 1e2,
            };
            let mut place = Place::new(&voxels, side, solid);
            // Air held warm on one side and cold on the other, right up to
            // the wall: the heat the cold side was rid of came through it.
            let mut passed = 0.0;
            for turn in 0..600 {
                place.hold([0, 0, 0], [wall, 16, 16], 20.0);
                let gained = place.hold([wall + 1, 0, 0], [64, 16, 16], 0.0);
                if turn >= 500 {
                    passed -= gained / (100.0 * STEP);
                }
                place.step();
            }
            let expected = 20.0 * 4.0 / (2.0 / SURFACE + VOXEL / conductivity);
            assert!(
                (passed / expected - 1.0).abs() < 0.1,
                "{conductivity} W/mK, cells of {side} at {offset}: {passed:.1} W for {expected:.1}"
            );
        }
    }
}
