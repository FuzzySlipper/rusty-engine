//! What coarse cells cost in time and memory, on one thread: the place with
//! its door open and its fire lit, one of it and many of it side by side, one
//! burning among many at rest, and each of the scene's edits.
//!
//! ```text
//! cargo run --release -p voxel-smoke-fixture --example cost -- [--places 1,4,16] [--sides 8,4] [--wind 5] [--water 1.2]
//! ```
//!
//! The last column is a sum over all of the place, by which a faster step shows
//! that it comes to the same.
//!
//! With `--wind` it blows along x at so many metres a second, and the first
//! and the next setting of it are timed. With `--water` it stands so many
//! metres high in every room, and rises and falls there by a few centimetres
//! with every step.

use std::time::Instant;

use flow_smoke::{Smoke, Source, Weather, STEP};
use voxel_pockets::{Node, Pockets, Voxels, AIR};
use voxel_smoke_fixture::run::Coarse;
use voxel_smoke_fixture::scene::{Act, Scene, Span, Variant, BOX, FIRE_SMOKE, FIRE_WATTS, VOXEL};

const TIMED: usize = 101;

fn main() {
    let mut places = "1,4,16".to_owned();
    let mut sides = vec![8, 4];
    let (mut wind, mut water) = (None, None);
    let mut arguments = std::env::args().skip(1);
    while let Some(flag) = arguments.next() {
        match (flag.as_str(), arguments.next()) {
            ("--places", Some(value)) => places = value,
            ("--sides", Some(value)) => {
                let side = |side: &str| side.parse().expect("voxels");
                sides = value.split(',').map(side).collect();
            }
            ("--wind", Some(value)) => wind = Some(value.parse().expect("a speed")),
            ("--water", Some(value)) => water = Some(value.parse().expect("a height")),
            _ => panic!("unknown {flag}"),
        }
    }
    println!("side places lit cells | read ms, first step ms | awake cells, bodies of air | ms a step, worst | ms to read out | ms a picture on cells of 1, 2 and 4 voxels | sum");
    for count in places.split(',') {
        let count: usize = count.parse().expect("places");
        for &side in &sides {
            tiled(count, count, side, wind, water);
            if count > 1 {
                tiled(count, 1, side, wind, water);
            }
        }
    }
    for side in sides {
        edits(side, wind);
    }
}

fn blowing(speed: f64) -> Weather {
    Weather {
        wind: [speed, 0.0],
        ..Weather::default()
    }
}

/// The share of each body of air that is under a height in voxels.
fn flooded(pockets: &Pockets, top: f64) -> Vec<(Node, f64)> {
    let mut wet = Vec::new();
    for cell in 0..pockets.cell_count() as u32 {
        let above = top - (pockets.cell_place(cell)[1] * pockets.side()) as f64;
        for (index, pocket) in pockets.pockets(cell).iter().enumerate() {
            let layers = pocket.by_layer.iter().enumerate();
            let under = layers
                .map(|(layer, voxels)| (above - layer as f64).clamp(0.0, 1.0) * f64::from(*voxels));
            let share = under.sum::<f64>() / f64::from(pocket.voxels);
            if share > 0.0 {
                let index = index as u16;
                wet.push((Node { cell, index }, share));
            }
        }
    }
    wet
}

/// The place many times over along x, a fire in the first few of them.
fn tiled(count: usize, lit: usize, side: usize, wind: Option<f64>, water: Option<f64>) {
    let mut one = Coarse::new(Scene::still(Variant::default()), side);
    one.act(Act::Door(8));
    let scene = &one.scene;
    let mut voxels = Voxels::filled([BOX[0] * count, BOX[1], BOX[2]], AIR);
    for z in 0..BOX[2] {
        for y in 0..BOX[1] {
            for x in 0..BOX[0] {
                let material = scene.voxels.get([x, y, z]);
                for place in 0..count {
                    voxels.set([x + place * BOX[0], y, z], material);
                }
            }
        }
    }
    let started = Instant::now();
    let pockets = Pockets::read(&voxels, side);
    let read = started.elapsed();
    let mut smoke = Smoke::new(VOXEL);
    for (material, thermal) in scene.materials.iter().enumerate() {
        smoke.set_material(&pockets, material as u8, *thermal);
    }
    for place in 0..lit {
        let Span(min, max) = scene.fire().moved([place * BOX[0], 0, 0]);
        let source = Source {
            min,
            max,
            watts: FIRE_WATTS,
            smoke: FIRE_SMOKE,
            radiant: 0.0,
            burnt: FIRE_WATTS,
            steam: 0.0,
        };
        smoke.set_source(&pockets, place as u64, Some(source));
    }
    let started = Instant::now();
    smoke.run(&pockets, STEP);
    let first = started.elapsed();
    if let Some(speed) = wind {
        smoke.run(&pockets, 125.0);
        let started = Instant::now();
        smoke.set_weather(&pockets, blowing(speed));
        let set = started.elapsed();
        let started = Instant::now();
        smoke.run(&pockets, STEP);
        let next = started.elapsed();
        smoke.run(&pockets, STEP * 4.0);
        let started = Instant::now();
        smoke.set_weather(&pockets, blowing(speed * 1.1));
        smoke.run(&pockets, STEP);
        println!(
            "wind set in {:.2} ms, the step after {:.2} ms, a gust and its step {:.2} ms",
            set.as_secs_f64() * 1e3,
            next.as_secs_f64() * 1e3,
            started.elapsed().as_secs_f64() * 1e3,
        );
    }
    // Two minutes in, the smoke is everywhere it will soon get to.
    smoke.run(&pockets, 125.0);
    let mut steps = Vec::new();
    for turn in 0..TIMED {
        let wet = water.map(|metres| {
            let wave = 0.4 * (turn % 2) as f64;
            flooded(&pockets, metres / VOXEL + wave)
        });
        let started = Instant::now();
        if let Some(wet) = wet {
            smoke.set_water(&pockets, wet.into_iter(), &[]);
        }
        smoke.run(&pockets, STEP);
        steps.push(started.elapsed());
    }
    steps.sort_unstable();
    let started = Instant::now();
    let readings = smoke.readings();
    let told = started.elapsed();
    let ms = |time: std::time::Duration| time.as_secs_f64() * 1e3;
    let pictures = [1, 2, 4].map(|per| {
        let mut taken = [0; 5].map(|_| {
            let started = Instant::now();
            readings
                .drawn(&pockets, per, flow_smoke::Shows::Smoke)
                .expect("smoke to draw");
            started.elapsed()
        });
        taken.sort_unstable();
        ms(taken[2])
    });
    println!(
        "{side:4} {count:6} {lit:3} {:5} | {:7.2} {:7.2} | {:6} {:6} | {:7.3} {:7.3} | {:6.3} | {pictures:7.3?}",
        pockets.cell_count(),
        ms(read),
        ms(first),
        readings.cells,
        readings.nodes,
        ms(steps[TIMED / 2]),
        ms(steps[TIMED - 1]),
        ms(told),
    );
    let drawn = readings.drawn(&pockets, 2, flow_smoke::Shows::Smoke);
    let drawn: f64 = (drawn.iter().flat_map(|drawn| &drawn.values))
        .map(|[x, y, z, smoke]| f64::from(x + 2.0 * y + 3.0 * z + 4.0 * smoke))
        .sum();
    let leaves: f64 = (smoke.leaving(&pockets).iter())
        .map(|leaving| leaving.smoke + leaving.at[0] * leaving.velocity[1])
        .sum();
    println!(
        "sum {:.12e} {:.12e} {drawn:.9e} {leaves:.12e}",
        readings.smoke, readings.heat
    );
}

/// What each edit of the scene takes while its fire burns: only the cells it
/// touches are read and wired again.
fn edits(side: usize, wind: Option<f64>) {
    let mut coarse = Coarse::new(Scene::still(Variant::default()), side);
    coarse.act(Act::Fire {
        watts: FIRE_WATTS,
        smoke: FIRE_SMOKE,
    });
    if let Some(speed) = wind {
        coarse.smoke.set_weather(&coarse.pockets, blowing(speed));
    }
    coarse.step(60.0);
    for (name, act) in [
        ("a voxel's step of the door", Act::Door(4)),
        ("the hole cut", Act::Cut),
        ("the hole plugged", Act::Plug),
        ("the whole wall into heaps", Act::Heap),
    ] {
        coarse.act(act);
        let cost = coarse.edits.last().expect("an edit");
        println!(
            "cells of {side}: {name}: {} cells, {:.3} ms to read them, {:.3} ms to wire them",
            cost.cells,
            cost.read.as_secs_f64() * 1e3,
            cost.wire.as_secs_f64() * 1e3,
        );
        coarse.step(STEP);
    }
}
