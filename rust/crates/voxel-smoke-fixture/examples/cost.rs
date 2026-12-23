//! What the coarse transport costs in time and memory, on one thread: the
//! place with every door open and every fire lit, one of it and many of it
//! side by side, and each of the scene's edits.
//!
//! ```text
//! cargo run --release -p voxel-smoke-fixture --example cost -- [--places 1,4,16]
//! ```

use std::time::Instant;

use voxel_pockets::{Voxels, AIR};
use voxel_smoke_fixture::network::{Border, Facts, Network};
use voxel_smoke_fixture::run::Coarse;
use voxel_smoke_fixture::scene::{Act, Scene, Variant, BOX, FIRE_SMOKE, FIRE_WATTS};
use voxel_smoke_fixture::transport::{Source, Transport};

const STEP: f64 = 0.5;
const TIMED: u32 = 21;

fn main() {
    let mut places = "1,4,16".to_owned();
    let mut arguments = std::env::args().skip(1);
    while let Some(flag) = arguments.next() {
        match (flag.as_str(), arguments.next()) {
            ("--places", Some(value)) => places = value,
            _ => panic!("unknown {flag}"),
        }
    }
    println!("facts side places cells air solid links | read ms, build ms | ms a step, iterations | facts KiB, network KiB, amounts KiB");
    for count in places.split(',') {
        let count: usize = count.parse().expect("places");
        for (facts, side) in [(Facts::Fraction, 8), (Facts::Rooms, 8), (Facts::Rooms, 4)] {
            tiled(count, facts, side);
        }
    }
    for side in [8, 4] {
        edits(side);
    }
    for border in [None, Some(12), Some(7)] {
        asleep(border);
    }
}

/// A step with the place asleep from a cell of x on.
fn asleep(from: Option<usize>) {
    let mut coarse = Coarse::new(Scene::still(Variant::default()), Facts::Rooms, 8);
    coarse.act(Act::Door(8));
    coarse.act(Act::Fire {
        watts: FIRE_WATTS,
        smoke: FIRE_SMOKE,
    });
    if let Some(from) = from {
        coarse.sleep(from, Border::Open);
    }
    let mut told = Vec::new();
    for turn in 1..=240 {
        coarse.step(STEP);
        if [20, 60, 240].contains(&turn) {
            told.push(coarse.active());
        }
    }
    println!(
        "asleep from {from:?}: {} pockets, {told:?} with smoke or warmth in them after 10, 30 and 120 s",
        coarse.network.air.len(),
    );
}

/// The place many times over along x, all of it moving.
fn tiled(count: usize, facts: Facts, side: usize) {
    let mut one = Coarse::new(Scene::still(Variant::default()), facts, side);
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
    let pockets = facts.read(&voxels, side);
    let read = started.elapsed();
    let started = Instant::now();
    let network = Network::build(facts, &pockets, &scene.materials);
    let build = started.elapsed();
    let mut transport = Transport::still(&network);
    let fires: Vec<Source> = (0..count)
        .map(|place| {
            let share = 1.0 / scene.fire().count() as f64;
            let mut airs = std::collections::BTreeMap::new();
            for [x, y, z] in scene.fire().voxels() {
                let pocket = pockets.pocket_at([x + place * BOX[0], y, z]).expect("air");
                *airs
                    .entry(network.air_at(pocket).expect("air"))
                    .or_insert(0.0) += share;
            }
            Source {
                airs: airs.into_iter().collect(),
                watts: FIRE_WATTS,
                smoke: FIRE_SMOKE,
                shone_on: Vec::new(),
            }
        })
        .collect();
    // Half a minute in, the air moves everywhere it will.
    for _ in 0..60 {
        transport.step(&network, &fires, STEP);
    }
    let mut steps = Vec::new();
    let mut iterations = 0;
    for _ in 0..TIMED {
        let started = Instant::now();
        transport.step(&network, &fires, STEP);
        steps.push(started.elapsed());
        iterations += transport.iterations[0];
    }
    steps.sort_unstable();
    let step = steps[steps.len() / 2];
    println!(
        "{:9} {side} {count:3} {:6} {:6} {:6} {:7} | {:7.2} {:7.2} | {:7.3} {:3} | {:6} {:6} {:6}",
        facts.name(),
        pockets.cell_count(),
        network.air.len(),
        network.solid.len(),
        network.links.len(),
        read.as_secs_f64() * 1e3,
        build.as_secs_f64() * 1e3,
        step.as_secs_f64() * 1e3,
        iterations / TIMED,
        pockets.bytes() / 1024,
        network.bytes() / 1024,
        transport.bytes() / 1024,
    );
}

/// What each edit of the scene takes: only the cells it touches are read
/// again; the links are all built again here.
fn edits(side: usize) {
    let mut coarse = Coarse::new(Scene::still(Variant::default()), Facts::Rooms, side);
    for (name, act) in [
        ("a voxel's step of the door", Act::Door(4)),
        ("the hole cut", Act::Cut),
        ("the hole plugged", Act::Plug),
        ("the whole wall into heaps", Act::Heap),
    ] {
        coarse.act(act);
        let cost = coarse.edits.last().expect("an edit");
        println!(
            "cells of {side}: {name}: {} cells, {:.3} ms to read them, {:.3} ms for links and amounts",
            cost.cells,
            cost.read.as_secs_f64() * 1e3,
            cost.follow.as_secs_f64() * 1e3,
        );
    }
}
