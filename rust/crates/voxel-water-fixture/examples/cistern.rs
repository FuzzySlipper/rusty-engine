//! Plays the cistern and prints where the water is, what it cost, and how much
//! of the story hangs on where the walls meet the cells.
//!
//! ```text
//! cargo run --release -p voxel-water-fixture --example cistern -- [SECONDS between lines]
//! ```

use std::time::Instant;

use svc_water::WaterGrid;
use voxel_water_fixture::{
    scenes::{cistern, cistern_times, Scene, GULLY_BED},
    Run, SIDE, VOXEL,
};

fn main() {
    let every = std::env::args()
        .nth(1)
        .map_or(3.0, |every| every.parse().expect("seconds"));
    println!("{}", play(&cistern(), SIDE, every));
    shifts();
    println!("{}", play(&cistern(), 4, every));
}

fn play(scene: &Scene, side: usize, every: f64) -> String {
    let start = Instant::now();
    let mut run = Run::with(scene, side);
    let read = start.elapsed();
    let (width, length) = (24, scene.grid.dims[2] as usize / SIDE);
    let bed = (0..width * length)
        .map(|i| {
            let falls = 0.03 * (i % width) as f32 + if i % width > 12 { 0.6 } else { 0.0 };
            GULLY_BED as f32 * VOXEL - falls
        })
        .collect();
    run.join(WaterGrid::new(width, length, 1.0, bed));
    let nodes = run.water.space().nodes().iter().flatten().count();
    let links = run.water.space().links().iter().flatten().count();
    let mut out = format!(
        "cells of {side} voxels: {nodes} nodes, {links} links, a step of {:.2} ms, {} KB, all read in {:.1} ms\n   s",
        run.water.step_seconds() * 1e3,
        run.water.bytes() / 1024,
        read.as_secs_f64() * 1e3,
    );
    for (name, _) in &scene.rooms {
        out += &format!("{name:>11}");
    }
    out += "     beyond    balance\n";
    let mut time = 0.0;
    let mut drawing = Vec::new();
    while time <= scene.seconds {
        run.advance(time);
        out += &format!("{time:4.0}");
        for volume in run.rooms() {
            out += &format!("{volume:11.3}");
        }
        let crossed = run.beyond().map_or(0.0, |(_, crossed)| crossed);
        out += &format!("{crossed:11.3} {:10.2e}\n", run.balance());
        let took = (0..9).map(|_| {
            let start = Instant::now();
            let (mesh, _) = run.read();
            (start.elapsed().as_secs_f64() * 1e3, mesh.indices.len() / 3)
        });
        drawing.extend(took.min_by(|a, b| a.0.total_cmp(&b.0)));
        time += every;
    }
    run.advance(scene.seconds);
    let cost = run.cost;
    let ms = |spent: std::time::Duration, by: f64| spent.as_secs_f64() * 1e3 / by;
    let slowest = drawing
        .into_iter()
        .fold((0.0, 0), |a, b| if b.0 > a.0 { b } else { a });
    out + &format!(
        "{:.2} ms a second in {} steps, at most {} nodes and {} links awake; {} edits, {:.2} ms to read and {:.2} ms to take over; the slowest surface {:.2} ms for {} triangles\n",
        ms(cost.stepping, scene.seconds),
        cost.steps,
        cost.nodes,
        cost.links,
        cost.edits,
        ms(cost.reading, f64::from(cost.edits)),
        ms(cost.editing, f64::from(cost.edits)),
        slowest.0,
        slowest.1,
    )
}

/// The same story with the walls elsewhere in the cells.
fn shifts() {
    println!("moved by  m3 in the reservoir before the shot, at 20 s, and in the cave at 28 s");
    let moved = (0..8).map(|by| [by, by * 3 % 8, by * 5 % 8]).chain([
        [4, 0, 0],
        [0, 4, 0],
        [0, 1, 0],
        [0, 6, 0],
    ]);
    std::thread::scope(|scope| {
        let runs: Vec<_> = moved
            .map(|by| {
                scope.spawn(move || {
                    let mut run = Run::new(&cistern().shifted(by));
                    let mut at = |time, room: usize| {
                        run.advance(time);
                        run.rooms()[room]
                    };
                    let before = at(cistern_times::BREACH - 0.05, 0);
                    let left = at(cistern_times::PLUG, 0);
                    (by, before, left, at(28.0, 4))
                })
            })
            .collect();
        for run in runs {
            let (by, before, left, cave) = run.join().expect("a run");
            println!("{by:?} {before:10.2}{left:7.2}{cave:7.2}");
        }
    });
}
