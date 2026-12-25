//! A warehouse full of crates burns down: what a step costs by how much burns,
//! and a sum over all of the fire, by which a faster step shows that it comes
//! to the same. With `apart`, crates that burn one to a chunk, for what a step
//! costs by how wide the fire is.
//!
//! `cargo run --release -p flow-fire --example warehouse [SECONDS [apart]]`

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use flow_fire::{cell_of, Air, Airs, Cell, Fire, Ground, Matter, Remains, Torch, CELLS, STEP};

const EDGE: f64 = 0.25;
const STONE: u8 = 1;
const TIMBER: u8 = 2;
const CHAR: u8 = 3;
const PANE: u8 = 4;

const LONG: i32 = 128;
const HIGH: i32 = 28;
const DEEP: i32 = 72;
/// Cells that its air is the same in, as in a place's.
const ROOM: i32 = 8;

fn timber() -> Matter {
    Matter {
        ignites: 330.0,
        skin: 2_500.0,
        sheds: 10.0,
        power: 200_000.0,
        seconds: 240.0,
        grows: 8.0,
        sustains: 0.6,
        creeps: 0.004,
        smoke: 1.5e-6,
        holds: 1.0,
        chars: Some(CHAR),
        remains: Remains::Air,
        breaks: false,
    }
}

/// Walls of boards on a stone floor, two lofts with a gangway, posts, and rows
/// of crates on each floor with aisles between them.
fn kind([x, y, z]: Cell) -> u8 {
    let inside = (0..LONG).contains(&x) && (0..DEEP).contains(&z);
    if y < 0 {
        return STONE;
    }
    if !inside || y >= HIGH {
        return 0;
    }
    if x == 0 || z == 0 || x == LONG - 1 || z == DEEP - 1 {
        let window = (4..8).contains(&(y % 9)) && (4..9).contains(&((x + z) % 16));
        return if window { PANE } else { TIMBER };
    }
    let gangway = (30..42).contains(&z);
    if y % 9 == 8 {
        return if gangway { 0 } else { TIMBER };
    }
    if x % 16 == 8 && z % 12 == 6 {
        return TIMBER;
    }
    let crate_at = x % 8 < 5 && z % 7 < 4 && y % 9 < 5;
    if crate_at && !gangway {
        TIMBER
    } else {
        0
    }
}

/// Crates that stand alone on the floor, one to a chunk.
fn apart([x, y, z]: Cell) -> u8 {
    let [across, deep] = [22, 20];
    let on = (0..across * 16).contains(&x) && (0..deep * 16).contains(&z);
    match y {
        ..0 => STONE,
        0..6 if on && (5..11).contains(&(x % 16)) && (5..11).contains(&(z % 16)) => TIMBER,
        _ => 0,
    }
}

fn mix(sum: u64, bits: u64) -> u64 {
    (sum ^ bits).wrapping_mul(0x100_0000_01B3).rotate_left(23)
}

fn main() {
    let seconds = std::env::args().nth(1).map_or(120.0, |seconds| {
        seconds.parse::<f64>().expect("seconds of fire")
    });
    let mut fire = Fire::new(EDGE, 7);
    fire.set_matter(TIMBER, Some(timber()));
    fire.set_matter(
        CHAR,
        Some(Matter {
            chars: None,
            ..timber()
        }),
    );
    fire.set_matter(
        PANE,
        Some(Matter {
            ignites: 120.0,
            skin: 9_000.0,
            power: 0.0,
            breaks: true,
            ..timber()
        }),
    );
    let alone = std::env::args()
        .nth(2)
        .is_some_and(|scene| scene == "apart");
    let kind = if alone { apart } else { kind };
    let torches: Vec<[f32; 3]> = if alone {
        let each = |x| (0..20).map(move |z| [x, z].map(|along| along as f32 * 16.0));
        let all = (0..22).flat_map(each);
        all.map(|[x, z]| [x + 4.5, 2.5, z + 8.5]).collect()
    } else {
        vec![[30.5, 5.5, 20.5], [70.5, 5.5, 20.5], [100.5, 5.5, 20.5]]
    };
    for (id, at) in torches.into_iter().enumerate() {
        let torch = Torch {
            at,
            watts: if alone { 15_000.0 } else { 400_000.0 },
        };
        fire.set_torch(id as u64, Some(torch));
    }

    // Warmer to the roof, and with less air to burn in.
    let rooms = [LONG, HIGH, DEEP].map(|cells| cells / ROOM + 1);
    let mut airs: Vec<Air> = (0..rooms.iter().product::<i32>())
        .map(|room| {
            let up = (room / rooms[0] % rooms[1]) as f32 / rooms[1] as f32;
            Air {
                warmth: 300.0 * up,
                smoke: up,
                fresh: 1.0 - 0.3 * up,
                wind: [0.3, 0.0, 0.1 * up],
            }
        })
        .collect();
    airs.push(Air::OUTSIDE);
    let room = |cell: Cell| {
        let within = (0..3).all(|axis| (0..[LONG, HIGH, DEEP][axis]).contains(&cell[axis]));
        if within {
            let [x, y, z] = cell.map(|along| along / ROOM);
            (x + rooms[0] * (y + rooms[1] * z)) as usize
        } else {
            airs.len() - 1
        }
    };
    let mut asked: BTreeMap<Cell, Airs> = BTreeMap::new();
    let mut airs_of = |chunk: Cell| {
        let ask = || {
            let mut in_it: Vec<usize> = Vec::new();
            let of = std::array::from_fn(|index| {
                let room = room(cell_of(chunk, index));
                let known = in_it.iter().position(|known| *known == room);
                known.unwrap_or_else(|| {
                    in_it.push(room);
                    in_it.len() - 1
                }) as u16
            });
            Airs {
                of: Arc::new(of),
                airs: in_it.iter().map(|room| airs[*room]).collect(),
            }
        };
        asked.entry(chunk).or_insert_with(ask).clone()
    };

    let (mut sum, mut given) = (0, [0.0; 4]);
    let (mut spent, mut steps) = (Duration::ZERO, 0);
    println!("seconds, cells on fire, chunks, ms a step, sum");
    for step in 1..=(seconds / STEP).round() as u32 {
        for chunk in fire.wants().collect::<Vec<_>>() {
            let mut ground = Ground::air();
            for index in 0..CELLS {
                ground.kinds[index] = kind(cell_of(chunk, index));
            }
            fire.ground(chunk, ground);
        }
        let started = Instant::now();
        steps += fire.run(STEP, &mut airs_of);
        spent += started.elapsed();
        for gift in fire.take_given().0.values().flatten() {
            for (all, more) in given.iter_mut().zip(gift) {
                *all += more;
            }
        }
        for change in fire.take_changes() {
            sum = mix(sum, change.what as u64 + (u64::from(change.kind) << 8));
            sum = change.cell.iter().fold(sum, |sum, at| mix(sum, *at as u64));
        }
        if step % 100 == 0 {
            for look in fire.looks() {
                for of in 0..3 {
                    let all = (0..CELLS).map(|index| look.at(index)[of]);
                    sum = all.fold(sum, |sum, value| mix(sum, value.to_bits().into()));
                }
            }
            println!(
                "{:4.0} {:6} {:4} {:7.2} {sum:016x}",
                f64::from(step) * STEP,
                fire.all_burning().count(),
                fire.awake(),
                spent.as_secs_f64() * 1e3 / f64::from(steps),
            );
            if step % if alone { 250 } else { 500 } == 0 {
                // The same step over and over: what it takes undisturbed.
                let mut best = Duration::MAX;
                for _ in 0..40 {
                    let mut again = fire.clone();
                    let started = Instant::now();
                    again.run(STEP, &mut airs_of);
                    best = best.min(started.elapsed());
                }
                println!(
                    "     fastest of 40 such steps {:.2}",
                    best.as_secs_f64() * 1e3
                );
            }
            (spent, steps) = (Duration::ZERO, 0);
        }
    }
    println!("given {given:?}, {:?}", fire.account());
}
