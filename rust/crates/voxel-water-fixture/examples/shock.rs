//! How long a shock takes to find its way through a puddle, a flooded floor
//! and a deep pool.
//!
//! ```text
//! cargo run --release -p voxel-water-fixture --example shock
//! ```
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

use flow_water::{Conductors, Shock};
use voxel_bodies_fixture::{CellBox, Grid};
use voxel_water_fixture::{scenes::Scene, Run, VOXEL};

const TURNS: u32 = 20;

fn main() {
    // How large, how much of it a cell high at most, and whether it stands
    // among pillars.
    let scenes = [
        ("puddle, 2 by 2 m", [24, 16, 24], 2, false),
        ("floor, 20 by 20 m", [160, 16, 160], 2, false),
        ("floor, 64 by 64 m", [512, 16, 512], 2, false),
        ("the same among pillars", [512, 16, 512], 2, true),
        ("pool, 20 by 20 by 4 m", [160, 48, 160], 32, false),
        ("pool, 32 by 32 by 8 m", [256, 80, 256], 64, false),
    ];
    println!("| | lumps | farthest, m | ms |\n|---|---|---|---|");
    for (name, dims, deep, pillars) in scenes {
        let mut grid = Grid::filled(dims, 1);
        let [x, y, z] = dims;
        grid.fill(CellBox::new([1, 4, 1], [x - 1, y, z - 1]), 0);
        if pillars {
            for x in (12..x - 4).step_by(24) {
                for z in (12..z - 4).step_by(24) {
                    grid.fill(CellBox::new([x, 0, z], [x + 5, y, z + 5]), 1);
                }
            }
        }
        let scene = Scene {
            name: "shock",
            grid,
            water: vec![CellBox::new([1, 4, 1], [x - 1, 4 + deep, z - 1])],
            acts: vec![],
            rooms: vec![],
            seconds: 0.0,
        };
        let mut run = Run::new(&scene);
        let readings = run.read().1;
        let conductors = Conductors {
            pockets: &run.pockets,
            gratings: &BTreeMap::new(),
            water: Some(&readings),
            solids: &[false; 256],
            grates: &BTreeSet::new(),
            edge: VOXEL,
            depth: 0.01,
            touch: 0.1,
        };
        let from = [0.5, (4 + deep) as f32 * VOXEL, 0.5];
        let start = Instant::now();
        let mut shock = Shock::default();
        for _ in 0..TURNS {
            shock = Shock::from(&conductors, from, 200.0);
        }
        let time = start.elapsed().as_secs_f64() * 1.0e3 / f64::from(TURNS);
        let far = shock.places().last().map_or(0.0, |place| place.distance);
        println!(
            "| {name} | {} | {far:.1} | {time:.2} |",
            shock.places().len()
        );
    }
}
