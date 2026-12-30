//! The air of a blast against what is known of it.

use voxel_pockets::{Voxels, AIR};

use crate::{
    gas::{cross, Gas, Rows, OUTSIDE},
    lanes::{Lanes, LANES},
    Blast, Broken, Felt, Front, Holds, Moment, Piece, TNT,
};

const STONE: u8 = 1;
const BOARDS: u8 = 2;
const GLASS: u8 = 3;
const EDGE: f64 = 0.125;
const SIDE: usize = 4;

/// Stone about an open box, its inside from 8 voxels in.
fn shut(size: [usize; 3]) -> Voxels {
    let mut voxels = Voxels::filled(size.map(|along| along + 16), STONE);
    voxels.fill([8; 3], size.map(|along| along + 8), AIR);
    voxels
}

/// A charge in the open with nothing about it, in shells a centimetre thick:
/// what is felt at some distances. What the coarse cells are held against.
fn ball(joules: f64, metres: &[f64], seconds: f64) -> Vec<Felt> {
    const THICK: f64 = 0.01;
    let shells = ((metres.iter().fold(0.0, |far, at| f64::max(far, *at)) + 3.0) / THICK) as usize;
    let volume = |shell: usize| {
        let cube = |at: usize| (at as f64 * THICK).powi(3);
        4.0 / 3.0 * std::f64::consts::PI * (cube(shell + 1) - cube(shell))
    };
    let area = |shell: usize| 4.0 * std::f64::consts::PI * (shell as f64 * THICK).powi(2);
    let mut amounts = vec![OUTSIDE.amounts(); shells];
    let core = 15;
    let room: f64 = (0..core).map(volume).sum();
    for shell in &mut amounts[..core] {
        shell[0] += joules / TNT / room;
        shell[4] += joules / room;
    }
    let mut gas: Vec<Gas> = amounts.iter().map(Gas::of).collect();
    let mut felt = vec![Felt::NOTHING; metres.len()];
    let mut charges = Blast::new(shut([8; 3]), 4, 0.125).charges;
    charges.known[0] = (1, joules);
    for felt in &mut felt {
        felt.await_from(1, Moment::of(&gas[shells - 1]), 0.0, 0.0);
    }
    let mut now = 0.0;
    while now < seconds {
        let fastest = (gas.iter()).fold(0.0, |most, gas| {
            f64::max(most, f64::from(gas.speed[0].abs() + gas.sound))
        });
        let dt = 0.6 * THICK / fastest;
        now += dt;
        let mut gains = vec![[0.0; 5]; shells + 1];
        for first in (1..shells).step_by(LANES) {
            let faces = first..(first + LANES).min(shells);
            let rows = [0, 1, 2, 3].map(|lane| {
                let face = (first + lane).min(shells - 1);
                [
                    face.saturating_sub(2),
                    face - 1,
                    face,
                    (face + 1).min(shells - 1),
                ]
                .map(|shell| &gas[shell])
            });
            let out = cross(&Rows::of(0, rows), (dt / THICK) as f32);
            let out = out.through(0, Lanes([1.0; LANES]));
            for face in faces {
                let crossed = out[face - first].0;
                for (k, amount) in crossed.into_iter().take(5).map(f64::from).enumerate() {
                    gains[face - 1][k] -= amount * area(face) * dt;
                    gains[face][k] += amount * area(face) * dt;
                }
            }
        }
        for shell in 0..shells {
            let over = f64::from(gas[shell].over());
            gains[shell][1] += over * (area(shell + 1) - area(shell)) * dt;
            for (amount, gain) in amounts[shell].iter_mut().zip(gains[shell]) {
                *amount += gain / volume(shell);
            }
            gas[shell] = Gas::of(&amounts[shell]);
        }
        for (felt, at) in felt.iter_mut().zip(metres) {
            let gas = &gas[(at / THICK) as usize];
            felt.feel(gas, now as f32, dt as f32, 1.0, &charges);
        }
    }
    felt
}

/// Glass, boards and stone as thin walls of them.
fn house_holds(blast: &mut Blast) {
    let holds = |pressure, weight| Holds { pressure, weight };
    blast.set_holds(BOARDS, holds(5_000.0, 25.0));
    blast.set_holds(GLASS, holds(3_000.0, 12.0));
}

fn near(found: f64, known: f64, part: f64) {
    assert!((found / known - 1.0).abs() < part, "{found} is not {known}");
}

/// A tube with a membrane that is taken out: the pressure and the speed between
/// the front and what drives it, and where the front is, as Sod gave them.
#[test]
fn a_front_in_a_tube_runs_as_it_should() {
    const CELLS: usize = 400;
    const UNIT: f64 = 1.0e5;
    let still = |density: f64, pressure: f64| [density, 0.0, 0.0, 0.0, pressure / 0.4];
    let mut amounts: Vec<_> = (0..CELLS)
        .map(|cell| match cell < CELLS / 2 {
            true => still(1.0, UNIT),
            false => still(0.125, 0.1 * UNIT),
        })
        .collect();
    let mut gas: Vec<Gas> = amounts.iter().map(Gas::of).collect();
    let (width, steps) = (1.0 / CELLS as f64, 280);
    let until = 0.2 / UNIT.sqrt();
    let run = until / f64::from(steps) / width;
    for _ in 0..steps {
        for low in (0..CELLS - 1).step_by(LANES) {
            let lows = low..(low + LANES).min(CELLS - 1);
            let rows = [0, 1, 2, 3].map(|lane| {
                let low = (low + lane).min(CELLS - 2);
                [
                    low.saturating_sub(1),
                    low,
                    low + 1,
                    (low + 2).min(CELLS - 1),
                ]
                .map(|cell| &gas[cell])
            });
            let out = cross(&Rows::of(0, rows), run as f32);
            let out = out.through(0, Lanes([1.0; LANES]));
            for low in lows {
                let crossed = out[low % LANES].0;
                for (k, crossed) in crossed.into_iter().take(5).enumerate() {
                    let much = f64::from(crossed) * run;
                    amounts[low][k] -= much;
                    amounts[low + 1][k] += much;
                }
            }
        }
        // The ends stay as they are for as long as nothing comes to them.
        for cell in 1..CELLS - 1 {
            gas[cell] = Gas::of(&amounts[cell]);
        }
    }
    let between = &gas[(0.75 * CELLS as f64) as usize];
    near(f64::from(between.pressure), 0.30313 * UNIT, 0.01);
    near(f64::from(between.speed[0]), 0.92745 * UNIT.sqrt(), 0.01);
    let half = 0.5 * (0.30313 + 0.1) * UNIT;
    let front = gas
        .iter()
        .rposition(|gas| f64::from(gas.pressure) > half)
        .unwrap();
    near(front as f64 * width - 0.5, 1.75216 * 0.2, 0.01);
}

/// Air that runs at a wall is under what a front has behind it that brings it
/// to rest: here one of twice the pressure.
#[test]
fn a_wall_feels_what_stops_the_air() {
    let sound = f64::from(OUTSIDE.sound);
    let speed = sound / 1.4 * f64::sqrt(2.8 / 2.4 / (2.0 + 0.4 / 2.4));
    let over = f64::from(OUTSIDE.against(speed as f32));
    near(over, f64::from(OUTSIDE.pressure), 0.01);
    assert!(OUTSIDE.against(-50.0) < 0.0);
    assert!(OUTSIDE.against(-5_000.0) > -OUTSIDE.pressure);
}

/// A charge on open ground, which is half of one twice as large in the air. The
/// cells are as wide as its front is long, so that comes lower, but it comes in
/// time and pushes as hard.
#[test]
fn in_the_open_a_front_comes_in_time_and_pushes_as_hard_as_it_should() {
    let mut voxels = Voxels::filled([128, 64, 128], AIR);
    voxels.fill([0; 3], [128, 8, 128], STONE);
    // Half as wide cells are too many further off.
    for (kilos, side, far) in [(1.0, 4, 5), (1.0, 2, 3), (8.0, 4, 5)] {
        let metres = &[2.0, 3.0, 4.0, 5.0, 6.0][..far];
        let mut blast = Blast::new(voxels.clone(), side, EDGE);
        assert!(blast.charge([64.0, 9.0, 64.0], kilos * TNT, 1));
        blast.run(0.025);
        for (metres, known) in metres.iter().zip(ball(2.0 * kilos * TNT, metres, 0.025)) {
            let felt = [1.0, 0.5f64.sqrt()].map(|along| {
                let along = metres / EDGE * along;
                let sideways = (metres / EDGE).powi(2) - along * along;
                let at = [64.0 + along, 10.0, 64.0 + sideways.max(0.0).sqrt()];
                blast.at(at.map(|along| along as usize)).unwrap().felt
            });
            for felt in felt {
                let late = f64::from(felt.front.came - known.front.came);
                assert!(late.abs() < 0.0012, "{metres} m: {felt:?} {known:?}");
                near(f64::from(felt.front.push), f64::from(known.front.push), 0.4);
                assert!(
                    felt.front.peak < known.front.peak && felt.front.peak > 0.2 * known.front.peak
                );
            }
            assert!(felt[0].front.way[0] > 0.94, "{felt:?}");
            assert!(
                (felt[1].front.way[0] - felt[1].front.way[2]).abs() < 0.1,
                "{felt:?}"
            );
        }
    }
}

#[test]
fn a_shut_room_stays_under_the_pressure_its_energy_makes() {
    const JOULES: f64 = 0.5 * TNT;
    let mut blast = Blast::new(shut([40, 24, 40]), SIDE, EDGE);
    assert!(blast.charge([20.0, 14.0, 22.0], JOULES, 1));
    blast.run(0.6);
    let [joules, mass] = blast.holds();
    let account = blast.account();
    near(
        joules + account.joules_cooled + account.joules_left,
        JOULES,
        1.0e-4,
    );
    near(mass + account.mass_left, JOULES / TNT, 1.0e-3);
    let even = 0.4 * joules / (5.0 * 5.0 * 3.0);
    for corner in [[9, 9, 9], [46, 30, 46]] {
        near(f64::from(blast.at(corner).unwrap().pressure), even, 0.1);
    }
    // It goes as it cools, and then all is forgotten.
    for _ in 0..40 {
        blast.run(0.5);
    }
    assert!(blast.rests() && blast.at([9, 9, 9]).unwrap().pressure == 0.0);
}

/// The same room with a hole of a square metre lets it out as air runs through
/// a sharp-edged one: 0.6 of it is as wide.
#[test]
fn a_hole_lets_the_pressure_out() {
    let mut voxels = shut([40, 24, 40]);
    voxels.fill([0, 16, 24], [8, 24, 32], AIR);
    let mut blast = Blast::new(voxels, SIDE, EDGE);
    assert!(blast.charge([30.0, 14.0, 22.0], 0.5 * TNT, 1));
    blast.run(0.05);
    let pressure = |blast: &Blast| {
        let corners = [[46, 9, 9], [46, 30, 46], [46, 9, 46], [46, 30, 9]];
        let all = corners.map(|at| f64::from(blast.at(at).unwrap().pressure));
        all.iter().sum::<f64>() / 4.0
    };
    let first = [0; 40].map(|_| {
        blast.run(0.001);
        pressure(&blast)
    });
    let first = first.iter().sum::<f64>() / 40.0;
    let mut late = 0.0;
    while pressure(&blast) > 0.05 * first && late < 1.0 {
        blast.run(0.005);
        late += 0.005;
    }
    let empties = 75.0 * (2.0 * 1.2 * first).sqrt() / (1.4 * 101_325.0 * 0.6);
    assert!(
        late > 0.4 * empties && late < 1.5 * empties,
        "{first} {late} {empties}"
    );
}

/// A room with a charge in it, a door of boards to the next, a window of glass
/// outside, and a pillar.
fn house() -> Voxels {
    let mut voxels = Voxels::filled([112, 44, 64], AIR);
    voxels.fill([0; 3], [112, 8, 64], STONE);
    voxels.fill([16, 8, 8], [102, 34, 52], STONE);
    voxels.fill([18, 8, 10], [58, 32, 50], AIR);
    voxels.fill([60, 8, 10], [100, 32, 50], AIR);
    voxels.fill([16, 15, 26], [18, 25, 34], AIR);
    voxels.fill([17, 15, 26], [18, 25, 34], GLASS);
    voxels.fill([58, 8, 26], [60, 25, 34], AIR);
    voxels.fill([59, 8, 26], [60, 25, 34], BOARDS);
    voxels.fill([44, 8, 14], [48, 32, 20], STONE);
    voxels
}

#[test]
fn a_charge_takes_door_and_window_and_spares_who_stands_behind_a_pillar() {
    let mut blast = Blast::new(house(), SIDE, EDGE);
    house_holds(&mut blast);
    assert!(blast.charge([32.0, 12.0, 17.0], TNT, 1));
    blast.run(0.1);
    let broken = blast.take_broken();
    let count = |kind: u8| broken.iter().filter(|broken| broken.kind == kind).count();
    assert_eq!([count(GLASS), count(BOARDS), count(STONE)], [80, 136, 0]);
    // Outwards, both of them.
    let out = |broken: &Broken| broken.speed[0] * if broken.kind == GLASS { -1.0 } else { 1.0 };
    assert!(broken.iter().all(|broken| out(broken) > 1.0), "{broken:?}");
    let felt = |at| blast.at(at).unwrap().felt;
    let open = felt([51, 14, 30]);
    // The same without the pillar.
    let mut bare = house();
    bare.fill([44, 8, 14], [48, 32, 20], AIR);
    let mut bare = Blast::new(bare, SIDE, EDGE);
    house_holds(&mut bare);
    assert!(bare.charge([32.0, 12.0, 17.0], TNT, 1));
    bare.run(0.1);
    let stood = [51, 14, 17];
    let (behind, bare) = (felt(stood), bare.at(stood).unwrap().felt);
    assert!(
        behind.front.peak < 0.6 * bare.front.peak,
        "{behind:?} {bare:?}"
    );
    assert!(behind.wind[0] < 0.3 * bare.wind[0], "{behind:?} {bare:?}");
    // The next room gets a gust through its door.
    let next = felt([64, 14, 30]);
    assert!(
        next.front.came > open.front.came && next.wind[0] > 5.0,
        "{next:?}"
    );
    assert!(next.front.peak < open.front.peak);
    // All is at rest within seconds.
    blast.run(2.0);
    assert_eq!(blast.cells()[0], 0);
    assert!(blast.at([51, 14, 33]).unwrap().pressure.abs() < 200.0);
}

#[test]
fn a_small_charge_leaves_the_house_as_it_was() {
    let mut blast = Blast::new(house(), SIDE, EDGE);
    house_holds(&mut blast);
    assert!(blast.charge([32.0, 12.0, 17.0], 0.005 * TNT, 1));
    blast.run(0.3);
    assert!(blast.take_broken().is_empty());
}

/// A wall taken away in the midst of it opens at once.
#[test]
fn a_wall_that_goes_as_a_blast_runs_lets_it_through() {
    let mut blast = Blast::new(house(), SIDE, EDGE);
    assert!(blast.charge([32.0, 12.0, 17.0], TNT, 1));
    blast.run(0.02);
    let next = [64, 14, 30];
    assert_eq!(blast.at(next).unwrap().felt.front.peak, 0.0);
    let before = blast.holds();
    let door = (8..25).flat_map(|y| (26..34).map(move |z| ([59, y, z], AIR)));
    blast.change(door);
    blast.run(0.0);
    near(blast.holds()[0], before[0], 1.0e-3);
    blast.run(0.02);
    assert!(blast.at(next).unwrap().felt.front.peak > 1_000.0);
}

/// Whether the walls about the air were found before, as a front came, or for a
/// blast before this one, it runs and breaks the same.
#[test]
fn a_place_that_was_laid_out_or_blasted_before_is_as_any() {
    let run = |blast: &mut Blast| {
        assert!(blast.rests() && blast.cells() == [0, 0]);
        assert!(blast.charge([32.0, 12.0, 17.0], 0.4 * TNT, 1));
        blast.run(0.1);
        let felt = |at: [usize; 3]| {
            let felt = blast.at(at).unwrap().felt.front;
            [f64::from(felt.peak), f64::from(felt.push)]
        };
        let felt = [[8, 14, 8], [50, 14, 30], [66, 14, 30], [90, 14, 20]].map(felt);
        (felt, blast.take_broken())
    };
    let fresh = |lays: bool| {
        let mut blast = Blast::new(house(), SIDE, EDGE);
        house_holds(&mut blast);
        if lays {
            blast.lay();
        }
        blast
    };
    let (known, broken) = run(&mut fresh(false));
    let count = broken.len();
    assert!(count > 100 && known[3][0] > 100.0, "{known:?}");
    let mut blast = fresh(true);
    let laid = run(&mut blast);
    // What broke stands again, and a door was open for a while.
    while !blast.rests() {
        blast.run(0.1);
    }
    blast.change(laid.1.iter().map(|broken| (broken.voxel, broken.kind)));
    let door = (8..25).flat_map(|y| (26..34).map(move |z| [59, y, z]));
    let door: Vec<_> = door.map(|at| (at, blast.voxels().get(at))).collect();
    blast.change(door.iter().map(|(at, _)| (*at, AIR)));
    blast.lay();
    blast.change(door);
    let again = run(&mut blast);
    for (felt, broken) in [laid, again] {
        for (felt, known) in felt.as_flattened().iter().zip(known.as_flattened()) {
            near(*felt, *known, 1.0e-4);
        }
        assert_eq!(broken.len(), count);
    }
}

/// A door that is one piece holds against what a voxel of boards would not,
/// and goes whole, whether it hangs square or stands ajar.
#[test]
fn a_door_that_is_one_piece_goes_whole_or_not_at_all() {
    const DOOR: u8 = 9;
    let door = |pressure: f32| Piece {
        normal: [1.0, 0.0, 0.0],
        area: 1.0 * 2.125,
        holds: Holds {
            pressure,
            weight: 25.0,
        },
    };
    let burst = |pressure: f32, kilos: f64| {
        let mut voxels = house();
        voxels.fill([59, 8, 26], [60, 25, 34], DOOR);
        let mut blast = Blast::new(voxels, SIDE, EDGE);
        blast.set_piece(DOOR, Some(door(pressure)));
        assert!(blast.charge([32.0, 12.0, 17.0], kilos * TNT, 1));
        blast.run(0.1);
        assert!(blast.take_broken().is_empty());
        let crossed: f64 = (blast.take_crossed().iter())
            .filter_map(|crossed| {
                let through = |at: Option<[usize; 3]>, low: usize| {
                    at.is_some_and(|at| (low..low + 4).contains(&at[0]))
                };
                let door = through(crossed.from, 56) && through(crossed.to, 60);
                door.then_some(crossed.room)
            })
            .sum();
        (blast.take_burst(), crossed)
    };
    let (gone, gust) = burst(5_000.0, 1.0);
    assert!(gone.len() == 1 && gone[0].kind == DOOR, "{gone:?}");
    assert!(
        gone[0].speed[0] > 2.0 && gone[0].speed[1] == 0.0,
        "{gone:?}"
    );
    assert!(gust > 5.0, "{gust} m3 went through");
    let (held, none) = burst(5_000.0, 0.005);
    assert!(held.is_empty() && none == 0.0);
    let (held, _) = burst(2.0e6, 1.0);
    assert!(held.is_empty());
}

/// On open ground a front is let go of where it does no more harm, without
/// coming back from there, and a tunnel leads it on.
#[test]
fn a_front_is_followed_as_far_as_it_does_harm() {
    let mut open = Voxels::filled([400, 32, 64], AIR);
    open.fill([0; 3], [400, 8, 64], STONE);
    let mut tunnel = open.clone();
    tunnel.fill([0, 8, 0], [400, 32, 64], STONE);
    tunnel.fill([0, 8, 24], [400, 28, 40], AIR);
    let kilos = 0.5;
    let run = |voxels| {
        let mut blast = Blast::new(voxels, SIDE, EDGE);
        assert!(blast.charge([40.0, 12.0, 32.0], kilos * TNT, 1));
        blast.run(0.15);
        [80, 360].map(|x| blast.at([x, 12, 32]).unwrap())
    };
    let ([near, far], [_, led]) = (run(open), run(tunnel));
    assert!(
        near.felt.front.peak > 5_000.0 && far.felt.front.peak == 0.0,
        "{near:?} {far:?}"
    );
    assert!(near.pressure.abs() < 300.0, "{near:?}");
    assert!(led.felt.front.peak > 1_000.0, "{led:?}");
}

/// Air that a front has gone through rests while the rooms are still under
/// pressure, and stirs again as another comes.
#[test]
fn calm_air_rests_while_the_rest_stirs() {
    let mut blast = Blast::new(house(), SIDE, EDGE);
    house_holds(&mut blast);
    assert!(blast.charge([32.0, 12.0, 17.0], TNT, 1));
    let (outside, inside) = ([10, 14, 58], [32, 14, 30]);
    blast.run(0.05);
    let all = blast.cells()[0];
    assert!(blast.at(outside).unwrap().felt.front.gust > 1.0);
    blast.run(0.15);
    let some = blast.cells()[0];
    assert!(some > 0 && some < all * 5 / 6, "{some} of {all}");
    assert!(blast.at(inside).unwrap().pressure > 1_000.0);
    let calm = blast.at(outside).unwrap();
    assert!(
        calm.pressure.abs() < 50.0 && calm.speed == [0.0; 3],
        "{calm:?}"
    );
    assert!(blast.charge([10.0, 12.0, 40.0], 0.1 * TNT, 1));
    blast.run(0.02);
    let again = blast.at(outside).unwrap();
    assert!(
        again.felt.front.gust > 2.0 * calm.felt.front.gust,
        "{calm:?} {again:?}"
    );
}

/// What a fire goes on taking from a house keeps no blast up that is over: calm
/// air is not woken by it, and all is forgotten as soon as without.
#[test]
fn a_blast_that_is_over_rests_whatever_else_is_edited() {
    let mut blast = Blast::new(house(), SIDE, EDGE);
    house_holds(&mut blast);
    assert!(blast.charge([32.0, 12.0, 17.0], 0.1 * TNT, 1));
    let mut rests = |edits: bool| {
        let mut late = 0;
        while !blast.rests() {
            late += 1;
            assert!(late < 200, "{:?}", blast.cells());
            if edits {
                let at = [59, 8 + late % 16, 10 + late / 16];
                blast.change([(at, if late % 2 == 0 { AIR } else { STONE })]);
            }
            blast.run(0.1);
        }
        assert!(blast.charge([32.0, 12.0, 17.0], 0.1 * TNT, 1));
        late
    };
    let (without, with) = (rests(false), rests(true));
    assert!(with <= without + 5, "{with} {without}");
}

/// Air that has come to rest in a shut room under pressure runs out through a
/// hole that is made later, through walls of more than a cell.
#[test]
fn a_hole_made_later_lets_the_pressure_out() {
    let mut blast = Blast::new(shut([40, 24, 40]), SIDE, EDGE);
    assert!(blast.charge([20.0, 14.0, 22.0], 0.5 * TNT, 1));
    while blast.cells()[0] > 0 {
        blast.run(0.05);
    }
    let pressure = |blast: &Blast| blast.at([46, 9, 9]).unwrap().pressure;
    let shut_in = pressure(&blast);
    assert!(shut_in > 1_000.0, "{shut_in}");
    let hole = (0..8)
        .flat_map(|x| (16..24).flat_map(move |y| (24..32).map(move |z| [x, y, z])))
        .map(|at| (at, AIR));
    blast.change(hole);
    blast.run(0.3);
    assert!(pressure(&blast) < 0.1 * shut_in, "{}", pressure(&blast));
}

/// A tenth of a second after it went off, what is hot in the open is a ball
/// about the charge, ten to thirteen cubic metres to the kilogram as gas at
/// that pressure should be, and behind a wall nothing is.
#[test]
fn the_fireball_stays_where_its_front_left_it() {
    let radius = |kilograms: f64, wall: bool| {
        let mut voxels = Voxels::filled([96; 3], AIR);
        if wall {
            voxels.fill([52, 0, 0], [54, 96, 96], STONE);
        }
        let mut blast = Blast::new(voxels, SIDE, EDGE);
        assert!(blast.charge([48.0; 3], kilograms * TNT, 1));
        blast.run(0.1);
        let hot = blast.hot([48; 3], 100.0);
        let room = hot.len() as f64 * blast.cell().powi(3);
        let far = |at: &[usize; 3]| {
            let off = at.map(|along| (along as f64 + 0.5 * SIDE as f64 - 48.0) * EDGE);
            off.iter().map(|along| along * along).sum::<f64>().sqrt()
        };
        let farthest = hot.iter().map(|(at, _)| far(at)).fold(0.0, f64::max);
        let joules: f64 = hot.iter().map(|(_, joules)| joules).sum();
        println!(
            "{kilograms} kg, wall {wall}: {room:.1} m3, {farthest:.2} m, {:.2} of it",
            joules / (kilograms * TNT)
        );
        if wall {
            assert!(hot.iter().all(|(at, _)| at[0] < 52));
        }
        (room, farthest)
    };
    for kilograms in [0.1, 0.3, 1.0, 5.0] {
        let (room, farthest) = radius(kilograms, false);
        assert!((8.0..16.0).contains(&(room / kilograms)), "{room} m3");
        assert!(farthest < 2.0 * kilograms.cbrt() + 0.5, "{farthest} m");
    }
    radius(1.0, true);
}

/// Two charges at once on either side of a wall leave a fireball each, and
/// each knows its own, wherever about it the other goes off.
#[test]
fn each_charge_knows_its_own_fireball() {
    for (other, kilograms) in [(60.0, 0.3), (68.0, 0.3), (60.0, 3.0)] {
        let mut voxels = Voxels::filled([96; 3], AIR);
        voxels.fill([46, 0, 0], [50, 96, 96], STONE);
        let mut blast = Blast::new(voxels, SIDE, EDGE);
        assert!(blast.charge([36.0, 48.0, 48.0], 0.3 * TNT, 1));
        assert!(blast.charge([other, 48.0, 48.0], kilograms * TNT, 1));
        blast.run(0.1);
        let ours = blast.hot([36, 48, 48], 100.0);
        let theirs = blast.hot([other as usize, 48, 48], 100.0);
        println!("{} and {} cells", ours.len(), theirs.len());
        assert!(!ours.is_empty() && !theirs.is_empty());
        assert!(ours.iter().all(|(at, _)| at[0] < 46));
        assert!(theirs.iter().all(|(at, _)| at[0] >= 50));
    }
}

/// A pane over the water in the first room breaks as it does without any, of
/// whatever kind it is, and nothing comes through the doorway under it.
#[test]
fn water_is_no_kind_of_solid() {
    let under: Vec<_> = (10..50)
        .flat_map(|z| (8..25).flat_map(move |y| (18..100).map(move |x| [x, y, z])))
        .collect();
    for kind in [GLASS, 129, u8::MAX] {
        let mut voxels = house();
        voxels.fill([16, 15, 26], [18, 25, 34], STONE);
        voxels.fill([16, 26, 26], [17, 31, 34], AIR);
        voxels.fill([17, 26, 26], [18, 31, 34], kind);
        voxels.fill([58, 8, 26], [60, 25, 34], AIR);
        let mut blast = Blast::new(voxels.clone(), SIDE, EDGE);
        house_holds(&mut blast);
        blast.set_holds(
            kind,
            Holds {
                pressure: 2_000.0,
                weight: 12.0,
            },
        );
        for floods in [true, false] {
            blast.set_water(if floods { &under } else { &[] });
            assert_eq!(blast.is_water([30, 10, 20]), floods);
            assert!(!blast.is_water([17, 28, 30]));
            assert!(blast.charge([32.0, 28.5, 30.0], TNT, 1));
            blast.run(0.1);
            let broken = blast.take_broken();
            let panes = broken.iter().filter(|broken| broken.kind == kind).count();
            assert_eq!(panes, 40, "{kind}, water: {floods}");
            let peak = blast.at([80, 28, 30]).unwrap().felt.front.peak;
            assert_eq!(peak > 0.0, !floods, "{kind}: {peak} Pa");
            while !blast.rests() {
                blast.run(0.1);
            }
            blast.change(broken.iter().map(|broken| (broken.voxel, broken.kind)));
        }
    }
}

/// What came to a place: whose fronts, in turn, each with its highest pressure
/// and the way it ran.
fn fronts_at(
    blast: &mut Blast,
    ears: [usize; 3],
    charges: &[(f64, [f64; 3], f64)],
    seconds: f64,
) -> Vec<Front> {
    const STEP: f64 = 0.005;
    let (mut came, mut fronts): (Vec<Front>, _) = (Vec::new(), 0);
    let mut charges = charges.iter().enumerate().peekable();
    for step in 0..(seconds / STEP) as usize {
        while let Some((number, (_, at, joules))) =
            charges.next_if(|(_, (when, ..))| *when <= step as f64 * STEP)
        {
            assert!(blast.charge(*at, *joules, number as u64 + 1));
        }
        blast.run(STEP);
        let felt = blast.at(ears).unwrap().felt;
        assert!(felt.fronts - fronts <= 1, "{felt:?}");
        if felt.fronts > fronts && fronts > 0 {
            *came.last_mut().unwrap() = felt.before;
        }
        if felt.fronts > fronts {
            came.push(felt.front);
        } else if let Some(last) = came.last_mut() {
            *last = felt.front;
        }
        fronts = felt.fronts;
    }
    came
}

/// Whoever two charges can reach hears of both, however soon one is after the
/// other and whichever is the farther; and of the echoes of neither.
#[test]
fn each_charge_has_a_front_of_its_own() {
    let cellar = shut([64, 24, 64]);
    let mut open = Voxels::filled([136, 56, 136], AIR);
    open.fill([0; 3], [136, 8, 136], STONE);
    for (place, corner) in [(cellar, 8.0), (open, 40.0)] {
        let at = |x: f64, z: f64| [corner + x, 16.0, corner + z];
        let ears = at(32.0, 32.0).map(|along| along as usize);
        let (weak, strong) = ((at(4.0, 32.0), 0.05 * TNT), (at(32.0, 60.0), 0.15 * TNT));
        let alone = |(from, joules)| {
            let mut blast = Blast::new(place.clone(), 4, 0.125);
            let came = fronts_at(&mut blast, ears, &[(0.0, from, joules)], 0.5);
            assert_eq!(came.len(), 1, "echoes: {came:?}");
            came[0]
        };
        let known = [alone(weak), alone(strong)];
        for (first, second) in [(0, 1), (1, 0)] {
            for apart in [0.05, 0.3] {
                let charge = |which: usize| [weak, strong][which];
                let charges = [
                    (0.0, charge(first).0, charge(first).1),
                    (apart, charge(second).0, charge(second).1),
                ];
                let mut blast = Blast::new(place.clone(), 4, 0.125);
                let came = fronts_at(&mut blast, ears, &charges, 0.5);
                let numbers: Vec<_> = came.iter().map(|front| front.charge).collect();
                assert_eq!(numbers, [1, 2]);
                for (front, (which, late)) in came.iter().zip([(first, 0.0), (second, apart)]) {
                    let alone = known[which];
                    assert!((f64::from(front.came - alone.came) - late).abs() < 0.004);
                    // An echo of the first may come right behind the second.
                    let echo = if late > 0.0 && corner < 10.0 {
                        known[first].peak
                    } else {
                        0.35 * alone.peak
                    };
                    let peaks = 0.65 * alone.peak..alone.peak + echo;
                    assert!(peaks.contains(&front.peak), "{front:?} {alone:?}");
                    let along: f32 = (0..3).map(|k| front.way[k] * alone.way[k]).sum();
                    assert!(along > 0.8, "{front:?} {alone:?}");
                }
            }
        }
    }
}

/// Of a charge behind a wall that stands nothing comes, whatever goes off on
/// this side of it; and one that goes off with another is of the stronger.
#[test]
fn a_front_is_of_a_charge_that_reaches_there() {
    let mut voxels = shut([80, 24, 40]);
    voxels.fill([46, 8, 8], [50, 32, 48], STONE);
    let (here, there) = ([20.0, 16.0, 28.0], [70.0, 16.0, 28.0]);
    let ears = [36, 16, 28];
    let mut blast = Blast::new(voxels, 4, 0.125);
    let charges = [
        (0.0, there, TNT),
        (0.1, here, 0.02 * TNT),
        (0.3, there, TNT),
        (0.4, here, 0.02 * TNT),
        (0.4, [here[0] + 6.0, here[1], here[2]], 0.05 * TNT),
    ];
    let came = fronts_at(&mut blast, ears, &charges, 1.0);
    let numbers: Vec<_> = came.iter().map(|front| front.charge).collect();
    assert_eq!(numbers, [2, 5], "{came:?}");
}

/// A charge that came too weakly to be told of, or to come at all, has no part
/// in the front of one that comes later, however strong it was where it went
/// off. With one that comes as it does it has.
#[test]
fn a_weak_charge_has_no_part_in_a_later_front() {
    const STEP: f32 = 0.001;
    const FOLLOWS: f32 = 0.01;
    let mut charges = Blast::new(shut([8; 3]), 4, 0.125).charges;
    (charges.known[0], charges.known[1]) = ((1, 100.0 * TNT), (2, TNT));
    // When the second is awaited, and the pressure after so many milliseconds.
    let told = |second: usize, over: &dyn Fn(usize) -> f32| {
        let mut felt = Felt::NOTHING;
        let mut came = [None; 2];
        for step in 0..200 {
            let gas = Gas {
                pressure: OUTSIDE.pressure + over(step),
                ..OUTSIDE
            };
            let now = step as f32 * STEP;
            for (charge, when) in [(1, 0), (2, second)] {
                if step == when {
                    felt.await_from(charge, Moment::of(&gas), now, FOLLOWS);
                }
            }
            let new = felt.feel(&gas, now, STEP, FOLLOWS, &charges);
            for (which, came) in came.iter_mut().enumerate() {
                if new >> which & 1 != 0 {
                    *came = Some(step);
                }
            }
        }
        (felt.fronts, felt.front.charge, came)
    };
    let weak = |step| if (2..12).contains(&step) { 200.0 } else { 0.0 };
    let later = |step| if step >= 102 { 1_000.0 } else { weak(step) };
    assert_eq!(told(100, &later), (1, 2, [Some(2), Some(102)]));
    // In a room that keeps the pressure of the first, too.
    let shut = |step| {
        if step >= 102 {
            1_000.0
        } else if step >= 2 {
            200.0
        } else {
            0.0
        }
    };
    assert_eq!(told(100, &shut), (1, 2, [Some(2), Some(102)]));
    // One that is too weak to come, as past the end of its way.
    let faint = |step| {
        if step >= 102 {
            1_000.0
        } else {
            0.4 * weak(step)
        }
    };
    assert_eq!(told(100, &faint), (1, 2, [None, Some(102)]));
    let faint_shut = |step| {
        if step >= 102 {
            1_000.0
        } else {
            0.4 * shut(step)
        }
    };
    assert_eq!(told(100, &faint_shut), (1, 2, [None, Some(102)]));
    // A rise that takes its time, over what the first left.
    let slow = |step| match step {
        0..2 => 0.0,
        2..102 => 250.0,
        _ => 250.0 + 30.0 * (step - 101) as f32,
    };
    assert_eq!(told(100, &slow), (1, 2, [Some(2), Some(105)]));
    // Alone, one may take as long as it likes.
    let late = |step| if step >= 150 { 1_000.0 } else { 0.0 };
    assert_eq!(told(1_000, &late), (1, 1, [Some(150), None]));
    let both = |step| if step >= 2 { 1_000.0 } else { 0.0 };
    assert_eq!(told(0, &both), (1, 1, [Some(2), Some(2)]));
}

/// Through a wall that has gone comes the charge from behind it, for whoever
/// has had another before.
#[test]
fn a_charge_comes_through_what_another_opened() {
    // One that shares its cells with air, and one that fills them.
    for (from, to) in [(46, 48), (44, 48)] {
        let mut voxels = shut([80, 24, 40]);
        voxels.fill([from, 8, 8], [to, 32, 48], GLASS);
        let mut blast = Blast::new(voxels, 4, 0.125);
        house_holds(&mut blast);
        let charges = [
            (0.0, [20.0, 16.0, 28.0], 0.01 * TNT),
            (0.1, [70.0, 16.0, 28.0], 3.0 * TNT),
        ];
        let came = fronts_at(&mut blast, [36, 16, 28], &charges, 0.5);
        let numbers: Vec<_> = came.iter().map(|front| front.charge).collect();
        assert_eq!(numbers, [1, 2], "{came:?}");
        assert!(came[1].way[0] < -0.9, "{came:?}");
    }
}

/// At 6.25 cm voxels (`side = 8`, 0.5 m cells), `Blast::new` passes a
/// metre-scaled doorway width to `voxel-pockets` so a 1 m doorway parts the
/// two rooms instead of collapsing them into a single open pocket.
#[test]
fn doorway_parts_rooms_at_fine_edge() {
    let side = 8;
    let edge = 0.0625;
    let mut voxels = Voxels::filled([64, 32, 48], AIR);
    // Outer shell (1 voxel thick).
    voxels.fill([0, 0, 0], [64, 1, 48], STONE);
    voxels.fill([0, 31, 0], [64, 32, 48], STONE);
    voxels.fill([0, 0, 0], [1, 32, 48], STONE);
    voxels.fill([63, 0, 0], [64, 32, 48], STONE);
    voxels.fill([0, 0, 0], [64, 32, 1], STONE);
    voxels.fill([0, 0, 47], [64, 32, 48], STONE);
    // Dividing wall at x = 31..33 (12.5 cm thick) with a 1 m (16-voxel) doorway.
    voxels.fill([31, 1, 1], [33, 31, 47], STONE);
    voxels.fill([31, 1, 16], [33, 25, 32], AIR);
    let blast = Blast::new(voxels, side, edge);
    let west = blast.pockets().pocket_at([16, 12, 24]).expect("west room");
    let east = blast.pockets().pocket_at([48, 12, 24]).expect("east room");
    assert_ne!(
        west, east,
        "1 m doorway at 6.25 cm edge should part the two rooms into distinct pockets"
    );
}

/// A 0.3125 m wall (5 layers at 6.25 cm edge) exceeds the old hardcoded
/// `THROUGH = 4`, but stays within the metre-scaled `through(edge)` and still
/// breaks as a free wall rather than jumping to 20x backed cliff strength.
#[test]
fn thirty_cm_wall_in_fine_voxels_breaks_as_free_wall() {
    let side = 8;
    let edge = 0.0625;
    let mut voxels = Voxels::filled([64, 32, 48], AIR);
    // Outer shell.
    voxels.fill([0, 0, 0], [64, 1, 48], STONE);
    voxels.fill([0, 31, 0], [64, 32, 48], STONE);
    voxels.fill([0, 0, 0], [1, 32, 48], STONE);
    voxels.fill([63, 0, 0], [64, 32, 48], STONE);
    voxels.fill([0, 0, 0], [64, 32, 1], STONE);
    voxels.fill([0, 0, 47], [64, 32, 48], STONE);
    // 5-layer (0.3125 m) brick wall dividing the two rooms.
    voxels.fill([30, 1, 1], [35, 31, 47], BOARDS);
    let mut blast = Blast::new(voxels, side, edge);
    // Scaled per-layer holds for 0.0625 m relative to 0.25 m reference (1/16).
    let factor = (edge / 0.25_f64).powi(2) as f32;
    blast.set_holds(
        BOARDS,
        Holds {
            pressure: 35_000.0 * factor,
            weight: (1_800.0 * edge) as f32,
        },
    );
    assert!(blast.charge([18.0, 16.0, 24.0], 0.5 * TNT, 1));
    let mut broke = 0usize;
    for _ in 0..80 {
        blast.run(0.005);
        broke += blast.take_broken().len();
    }
    assert!(
        broke > 0,
        "5-layer (31.25 cm) wall at 6.25 cm edge should break as a free wall, not 20x backed"
    );
}
