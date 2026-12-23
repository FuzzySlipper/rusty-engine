//! The coarse transport against what building engineers write down for doors,
//! chimneys and walls, at cells of 1 m and 0.5 m and wherever the wall stands
//! in them.

use std::collections::BTreeSet;

use voxel_pockets::{Pockets, Voxels, AIR};
use voxel_smoke_fixture::network::{Facts, Network};
use voxel_smoke_fixture::scene::{Span, Thermal, AMBIENT, VOXEL};
use voxel_smoke_fixture::transport::{Transport, AIR_CAPACITY, SURFACE};

const WALL: u8 = 1;
/// Walls that take next to no heat, so that only the air decides.
const COLD_BLOODED: Thermal = Thermal {
    conductivity: 1e-9,
    capacity: 1e6,
};
const STEP: f64 = 0.1;
const FACTS: Facts = Facts::Rooms;

struct Place {
    pockets: Pockets,
    network: Network,
    transport: Transport,
}

impl Place {
    fn new(voxels: &Voxels, side: usize, facts: Facts, solid: Thermal) -> Self {
        let pockets = facts.read(voxels, side);
        let network = Network::build(facts, &pockets, &[solid; 2]);
        let transport = Transport::still(&network);
        Self {
            pockets,
            network,
            transport,
        }
    }

    /// Holds the air of a box of voxels at some warmth, and says what heat
    /// that took.
    fn hold(&mut self, min: [usize; 3], max: [usize; 3], warmth: f64) -> f64 {
        let airs = self.airs(Span(min, max).voxels());
        self.hold_airs(&airs, warmth)
    }

    fn airs(&self, voxels: impl Iterator<Item = [usize; 3]>) -> BTreeSet<usize> {
        voxels
            .filter_map(|voxel| self.pockets.pocket_at(voxel))
            .map(|pocket| self.network.air_at(pocket).expect("air") as usize)
            .collect()
    }

    fn hold_airs(&mut self, airs: &BTreeSet<usize>, warmth: f64) -> f64 {
        let mut given = 0.0;
        for &air in airs {
            let heat = warmth * AIR_CAPACITY * self.transport.air[air];
            given += heat - self.transport.heat[air];
            self.transport.heat[air] = heat;
        }
        given
    }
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
            let mut place = Place::new(&voxels, side, FACTS, COLD_BLOODED);
            let mut taken = 0.0;
            for turn in 0..200 {
                // Not up to the wall: a cell in the doorway belongs to both.
                place.hold([2, 2, 2], [wall - 7, 26, 50], 10.0);
                let gained = place.hold([wall + 8, 2, 2], [106, 26, 50], 0.0);
                place.transport.step(&place.network, &[], STEP);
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
            let mut place = Place::new(&voxels, side, FACTS, COLD_BLOODED);
            for _ in 0..200 {
                place.hold([x + 10, y + 2, 6], [x + 30, y + 24, 42], 10.0);
                place.transport.step(&place.network, &[], STEP);
            }
            // What the room loses goes past the box's edge as heat.
            let before = place.transport.accounts.heat.vented;
            for _ in 0..100 {
                place.hold([x + 10, y + 2, 6], [x + 30, y + 24, 42], 10.0);
                place.transport.step(&place.network, &[], STEP);
            }
            let vented = place.transport.accounts.heat.vented - before;
            let flow = vented / (10.0 * AIR_CAPACITY * 10.0);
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
            let mut place = Place::new(&voxels, side, FACTS, COLD_BLOODED);
            let warm = place.airs(room.voxels().filter(|[x, up, z]| {
                x + 18 < z + offset && (y + 2..y + 24).contains(up) && *x >= 6 && *z < 58
            }));
            for _ in 0..200 {
                place.hold_airs(&warm, 10.0);
                place.transport.step(&place.network, &[], STEP);
            }
            let before = place.transport.accounts.heat.vented;
            for _ in 0..100 {
                place.hold_airs(&warm, 10.0);
                place.transport.step(&place.network, &[], STEP);
            }
            let vented = place.transport.accounts.heat.vented - before;
            let flow = vented / (10.0 * AIR_CAPACITY * 10.0);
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
            let mut place = Place::new(&voxels, side, Facts::Pockets, solid);
            // Air held warm on one side and cold on the other, right up to
            // the wall: the heat the cold side was rid of came through it.
            let mut passed = 0.0;
            for turn in 0..600 {
                place.hold([0, 0, 0], [wall, 16, 16], 20.0);
                let gained = place.hold([wall + 1, 0, 0], [64, 16, 16], 0.0);
                if turn >= 500 {
                    passed -= gained / (100.0 * STEP);
                }
                place.transport.step(&place.network, &[], STEP);
            }
            let expected = 20.0 * 4.0 / (2.0 / SURFACE + VOXEL / conductivity);
            assert!(
                (passed / expected - 1.0).abs() < 0.1,
                "{conductivity} W/mK, cells of {side} at {offset}: {passed:.1} W for {expected:.1}"
            );
        }
    }
}
