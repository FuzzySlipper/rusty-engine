//! Wind on a house against what is worked out by hand for two openings, and
//! what the weather must leave alone.

use flow_smoke::{Shaft, Smoke, Source, Thermal, Weather, STEP};
use voxel_pockets::{Pockets, Voxels, AIR};
use voxel_smoke_fixture::scene::VOXEL;

const WALL: u8 = 1;
/// By Swami and Chandra: a wall met head on, and the one behind.
const FRONT: f64 = 0.604;
const BACK: f64 = -0.364;

/// A house of 5 by 3 by 5 m on open ground 11 m wide, from voxel 24 + `offset`
/// along x, with a hole of half a metre square in the front and one in the
/// back.
struct House {
    pockets: Pockets,
    smoke: Smoke,
    voxels: Voxels,
    front: usize,
}

const LONG: usize = 40;
const HOLE: [[usize; 3]; 2] = [[0, 13, 42], [1, 17, 46]];

impl House {
    fn new(side: usize, offset: usize) -> Self {
        Self::with(side, offset, |_, _| {})
    }

    fn with(side: usize, offset: usize, build: impl Fn(&mut Voxels, usize)) -> Self {
        let mut voxels = Voxels::filled([88, 40, 88], AIR);
        voxels.fill([0, 0, 0], [88, 3, 88], WALL);
        let front = 24 + offset;
        voxels.fill([front, 3, 24], [front + LONG, 27, 64], WALL);
        voxels.fill([front + 1, 4, 25], [front + LONG - 1, 26, 63], AIR);
        for wall in [front, front + LONG - 1] {
            voxels.fill([wall, 13, 42], [wall + 1, 17, 46], AIR);
        }
        build(&mut voxels, front);
        let pockets = Pockets::read(&voxels, side);
        let mut smoke = Smoke::new(VOXEL);
        let cold = Thermal {
            conductivity: 1e-9,
            capacity: 1e6,
        };
        smoke.set_material(&pockets, WALL, cold);
        Self {
            pockets,
            smoke,
            voxels,
            front,
        }
    }

    fn blow(&mut self, wind: [f64; 2]) {
        let weather = Weather {
            wind,
            ..Weather::default()
        };
        self.smoke.set_weather(&self.pockets, weather);
    }

    /// A trace of smoke, which keeps the air about it awake.
    fn trace(&mut self, id: u64, min: [usize; 3], max: [usize; 3]) {
        let source = Source {
            min,
            max,
            smoke: 0.05,
            ..Source::default()
        };
        self.smoke.set_source(&self.pockets, id, Some(source));
    }

    fn trace_room(&mut self) {
        let front = self.front;
        self.trace(1, [front + 8, 6, 32], [front + 32, 22, 56]);
    }

    fn run(&mut self, seconds: f64) {
        for _ in 0..(seconds / STEP) as usize {
            self.smoke.run(&self.pockets, STEP);
        }
    }

    /// Cubic metres a second along x through a hole of a wall one voxel thick.
    fn through(&self, wall: usize) -> f64 {
        let middle = |node: Option<voxel_pockets::Node>| {
            node.map(|node| self.pockets.pockets(node.cell)[usize::from(node.index)].middle)
        };
        let flows = self.smoke.flows().filter_map(|(low, high, flow)| {
            let (low, high) = (middle(low)?, middle(high)?);
            let beside = |at: [f32; 3]| {
                (HOLE[0][1] as f32 - 9.0..HOLE[1][1] as f32 + 9.0).contains(&at[1])
                    && (HOLE[0][2] as f32 - 9.0..HOLE[1][2] as f32 + 9.0).contains(&at[2])
            };
            // A hole may be a pocket of its own, in the wall's middle, and
            // its upper half on another side than its lower.
            let plane = wall as f32 + 0.5;
            let past = [low, high].map(|at| f64::from(at[0] > plane));
            (beside(low) && beside(high)).then_some(flow * (past[1] - past[0]))
        });
        flows.sum()
    }

    fn mean_through(&mut self, seconds: f64) -> [f64; 2] {
        let mut sums = [0.0; 2];
        let steps = (seconds / STEP) as usize;
        for _ in 0..steps {
            self.smoke.run(&self.pockets, STEP);
            sums[0] += self.through(self.front) / steps as f64;
            sums[1] += self.through(self.front + LONG - 1) / steps as f64;
        }
        sums
    }

    /// Smoke given, less what is there, what went and what settled.
    fn lost(&self) -> f64 {
        let is = self.smoke.readings();
        let smoke = is.accounts.smoke;
        (smoke.added - is.smoke - smoke.vented - smoke.removed) / smoke.added
    }
}

fn by_hand(speed: f64) -> f64 {
    0.6 * 0.25 * speed * ((FRONT - BACK) / 2.0).sqrt()
}

/// Two holes in opposite walls: what comes in at the front goes out behind,
/// as much as a wind presses through two holes one after the other.
#[test]
fn a_wind_blows_through_a_house_as_it_does_by_hand() {
    let mut worst = 1.0_f64;
    for (side, offsets) in [(8, 0..8), (4, 0..4)] {
        for offset in offsets {
            let mut house = House::new(side, offset);
            house.trace_room();
            for speed in [2.0, 5.0, 12.0] {
                house.blow([speed, 0.0]);
                house.run(20.0);
                let [front, back] = house.mean_through(5.0);
                let expected = by_hand(speed);
                println!(
                    "{speed} m/s, cells of {side}, house at {offset}: {front:.3} in, {back:.3} out for {expected:.3} m³/s"
                );
                for flow in [front, back] {
                    assert!(flow > 0.0, "{flow:.3} m³/s against the wind");
                    worst = worst.max((flow / expected).max(expected / flow));
                }
            }
            // From behind it goes the other way, from the side hardly at all.
            house.blow([-5.0, 0.0]);
            house.run(20.0);
            for flow in house.mean_through(5.0) {
                assert!((-flow / by_hand(5.0) - 1.0).abs() < 0.3, "{flow:.3}");
            }
            house.blow([0.0, 5.0]);
            house.run(20.0);
            let [front, _] = house.mean_through(5.0);
            assert!(front.abs() < 0.15 * by_hand(5.0), "{front:.3}");
            assert!(house.lost().abs() < 1e-9);
        }
    }
    println!("the worst is off by a factor of {worst:.3}");
    assert!(worst < 1.25, "one is off by a factor of {worst}");
}

/// A window draws the same whether anything happens in the air before it or
/// not.
#[test]
fn a_window_draws_the_same_whether_the_air_outside_is_awake_or_not() {
    for speed in [3.0, 8.0] {
        let mut house = House::new(8, 3);
        house.blow([speed, 0.0]);
        house.trace_room();
        house.run(20.0);
        let [before, _] = house.mean_through(5.0);
        // Smoke all along the front, and down the lee.
        let front = house.front;
        house.trace(2, [front - 16, 4, 24], [front - 2, 24, 64]);
        house.trace(3, [front + LONG + 2, 4, 24], [front + LONG + 14, 24, 64]);
        house.run(20.0);
        let [after, _] = house.mean_through(5.0);
        println!("{speed} m/s: {before:.3} and {after:.3} m³/s");
        assert!((after / before - 1.0).abs() < 0.1);
        assert!(house.lost().abs() < 1e-9);
    }
}

/// Rooms nothing happens in pass the wind on all the same: a wall with a
/// doorway across the house, and smoke in its lee half only.
#[test]
fn the_wind_goes_through_rooms_that_sleep() {
    let mut flows = [0.0; 2];
    for (flow, all) in flows.iter_mut().zip([false, true]) {
        let mut house = House::with(8, 0, |voxels, front| {
            voxels.fill([front + 19, 4, 25], [front + 20, 26, 63], WALL);
            voxels.fill([front + 19, 4, 40], [front + 20, 20, 48], AIR);
        });
        house.blow([5.0, 0.0]);
        let front = house.front;
        house.trace(1, [front + 28, 6, 32], [front + 36, 22, 56]);
        if all {
            house.trace(2, [front + 4, 6, 32], [front + 16, 22, 56]);
        }
        house.run(30.0);
        *flow = house.mean_through(5.0)[1];
    }
    println!("{:.3} m³/s, and {:.3} with all awake", flows[0], flows[1]);
    assert!((flows[0] / by_hand(5.0) - 1.0).abs() < 0.3);
    assert!((flows[0] / flows[1] - 1.0).abs() < 0.15);
}

/// A chimney with no fire under it draws in the wind, and in still air not.
#[test]
fn the_wind_over_a_chimney_draws() {
    let mut house = House::new(8, 0);
    let front = house.front as f64;
    let chimney = Shaft {
        from: [front + 20.0, 8.0, 44.0],
        to: [front + 20.0, 34.0, 44.0],
        area: 0.1,
        fan: None,
    };
    house.smoke.set_shaft(1, Some(chimney));
    house.trace_room();
    house.run(10.0);
    let up = |house: &House| {
        let flows = house.smoke.flows().filter_map(|(low, high, flow)| {
            let height = |node: voxel_pockets::Node| house.pockets.cell_place(node.cell)[1];
            (height(high?) >= height(low?) + 2).then_some(flow)
        });
        flows.sum::<f64>()
    };
    let still = up(&house);
    house.blow([5.0, 0.0]);
    house.run(20.0);
    let windy = up(&house);
    println!("{still:.4} m³/s in still air, {windy:.3} in wind");
    assert!(still.abs() < 0.005);
    // The room stands between the pressure before and behind, and the
    // chimney's top under both.
    assert!((0.1..0.5).contains(&windy));
}

/// Nothing is spent on weather where nothing happens, and what a wind blew
/// clean comes to rest.
#[test]
fn a_house_rests_in_any_weather() {
    let mut house = House::new(8, 0);
    house.blow([6.0, 2.0]);
    assert!(house.smoke.rests(&house.pockets));
    assert_eq!(house.smoke.run(&house.pockets, 10.0), 0);
    house.trace_room();
    house.run(30.0);
    assert!(!house.smoke.rests(&house.pockets));
    house.smoke.set_source(&house.pockets, 1, None);
    house.smoke.set_half_life(Some(120.0));
    let mut seconds = 0;
    while !house.smoke.rests(&house.pockets) {
        house.run(10.0);
        seconds += 10;
        assert!(seconds < 1200, "it never comes to rest");
    }
    println!("clean after {seconds} s");
    assert!(house.lost().abs() < 1e-9);
}

/// Smoke out of doors goes with the wind, and is gone over the lee edge.
#[test]
fn smoke_out_of_doors_drifts_off() {
    let mut house = House::new(8, 0);
    house.blow([0.0, 4.0]);
    house.trace(7, [8, 8, 40], [16, 16, 48]);
    house.run(30.0);
    let is = house.smoke.readings();
    let smoke = |at| is.air(&house.pockets, at).smoke;
    let flow = is.air(&house.pockets, [12, 12, 70]).flow;
    println!(
        "{:.4} upwind, {:.4} downwind, going at {flow:?}",
        smoke([12, 12, 20]),
        smoke([12, 12, 70])
    );
    assert!(smoke([12, 12, 70]) > 50.0 * smoke([12, 12, 20]).max(1e-9));
    assert!((3.0..6.0).contains(&flow[2]));
    // What it holds is what a few seconds gave.
    assert!(is.smoke < 0.05 * 6.0, "{} g", is.smoke);
    assert!(house.lost().abs() < 1e-9);
}

/// A roof that goes makes a yard of a room, whatever sleeps then.
#[test]
fn a_room_that_loses_its_roof_loses_nothing_else() {
    for smoky in [false, true] {
        let mut house = House::new(8, 0);
        house.blow([5.0, 0.0]);
        house.trace_room();
        house.run(10.0);
        if !smoky {
            house.smoke.set_source(&house.pockets, 1, None);
            house.smoke.set_half_life(Some(60.0));
            while !house.smoke.rests(&house.pockets) {
                house.run(10.0);
            }
        }
        let [min, max] = [[house.front + 1, 26, 25], [house.front + LONG - 1, 27, 63]];
        house.voxels.fill(min, max, AIR);
        let was = house.pockets.clone();
        let change = house.pockets.edit(&house.voxels, was.cells_of(min, max));
        house.smoke.edit(&was, &house.pockets, &change);
        house.run(20.0);
        assert!(house.lost().abs() < 1e-9);
        house.trace(9, [40, 8, 40], [48, 16, 48]);
        house.run(20.0);
        assert!(house.lost().abs() < 1e-9);
    }
}

/// A heated house on a cold day draws in below and out above, as much as is
/// worked out by hand for two holes one over the other, and it rests when
/// nothing happens in it.
#[test]
fn a_warm_house_draws_in_the_cold() {
    let mut house = House::with(8, 0, |voxels, front| {
        // Both holes shut, and two of the same size 2 m apart in the front.
        for wall in [front, front + LONG - 1] {
            voxels.fill([wall, 13, 42], [wall + 1, 17, 46], WALL);
        }
        voxels.fill([front, 4, 42], [front + 1, 8, 46], AIR);
        voxels.fill([front, 20, 42], [front + 1, 24, 46], AIR);
    });
    let cold = Weather {
        warmth: 20.0,
        ..Weather::default()
    };
    house.smoke.set_weather(&house.pockets, cold);
    assert!(house.smoke.rests(&house.pockets));
    house.trace_room();
    house.run(40.0);
    let plane = house.front as f32 + 0.5;
    let middle = |node: voxel_pockets::Node| {
        house.pockets.pockets(node.cell)[usize::from(node.index)].middle
    };
    let [mut low, mut high] = [0.0; 2];
    for (from, to, flow) in house.smoke.flows() {
        let (Some(from), Some(to)) = (from.map(middle), to.map(middle)) else {
            continue;
        };
        if from[0] <= plane && to[0] > plane && (30.0..58.0).contains(&from[2]) {
            match from[1] {
                y if y < 12.0 => low += flow,
                y if y < 26.0 => high += flow,
                _ => {}
            }
        }
    }
    let expected = 0.6 * 0.25 * (flow_smoke::lift(20.0) * 2.0).sqrt();
    println!("{low:.3} in below, {high:.3} above, for {expected:.3} m³/s");
    for flow in [low, -high] {
        assert!((flow / expected - 1.0).abs() < 0.25);
    }
}

/// What is reported to leave is what the account says went.
#[test]
fn what_leaves_is_told_where_it_does() {
    let mut house = House::new(8, 0);
    let front = house.front as f64;
    let top = [front + 20.0, 60.0, 44.0];
    let chimney = Shaft {
        from: [front + 20.0, 8.0, 44.0],
        to: top,
        area: 0.1,
        fan: None,
    };
    house.smoke.set_shaft(1, Some(chimney));
    house.blow([4.0, 0.0]);
    house.trace_room();
    house.run(60.0);
    let before = house.smoke.readings().accounts.smoke.vented;
    let (mut told, mut up) = (0.0, 0.0);
    for _ in 0..100 {
        house.run(STEP);
        for out in house.smoke.leaving(&house.pockets) {
            told += out.smoke * STEP;
            if out.at == top {
                up += out.smoke * STEP;
                assert!(out.velocity[1] > 0.5 && out.velocity[0] == 0.0);
            } else {
                assert!(out.at[0] > front + LONG as f64, "{:?}", out.at);
            }
        }
    }
    let gone = house.smoke.readings().accounts.smoke.vented - before;
    println!("{told:.4} g told, {up:.4} by the chimney, {gone:.4} gone");
    assert!((told / gone - 1.0).abs() < 0.05 && up > 0.0);
}
