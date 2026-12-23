//! Plays the cistern on several ways of splitting its cells and prints where
//! the water is.
//!
//! ```text
//! cargo run --release -p flow-water --example cistern -- [--shift x,y,z] [--closed yes] [--every SECONDS] [--only "Rooms Blocks(2)"]
//! ```

use flow_water::space::Split;
use flow_water::{
    run::Run,
    scenes::{cistern, GULLY_BED},
    Params,
};
use svc_water::WaterGrid;

fn main() {
    let mut shift = [0; 3];
    let mut closed = false;
    let mut every = 1.0;
    let mut splits = vec![
        Split::Fraction,
        Split::Blocks(8),
        Split::Pockets,
        Split::Parted,
        Split::Rooms,
        Split::Blocks(4),
        Split::Blocks(2),
        Split::Blocks(1),
    ];
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args.next().expect("a value");
        match flag.as_str() {
            "--shift" => {
                for (at, part) in value.split(',').enumerate() {
                    shift[at] = part.parse().unwrap();
                }
            }
            "--closed" => closed = value == "yes",
            "--every" => every = value.parse().unwrap(),
            "--only" => splits.retain(|split| {
                let name = format!("{split:?}");
                value.split(' ').any(|only| only == name)
            }),
            _ => panic!("unknown {flag}"),
        }
    }
    let scene = cistern().shifted(shift);
    let lines: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = splits
            .iter()
            .map(|&split| {
                let scene = &scene;
                scope.spawn(move || play(scene, split, closed, every))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    });
    for text in lines {
        println!("{text}");
    }
}

fn play(scene: &flow_water::scenes::Scene, split: Split, closed: bool, every: f64) -> String {
    use std::fmt::Write;
    let params = if split == Split::Blocks(1) {
        Params {
            give: 0.012,
            ..Params::default()
        }
    } else {
        Params::default()
    };
    let mut run = Run::new(scene, split, params);
    if !closed {
        let (width, length) = (24, run.space.cells()[2]);
        let bed = (0..width * length)
            .map(|i| {
                GULLY_BED as f32 * 0.125
                    - 0.03 * (i % width) as f32
                    - if i % width > 12 { 0.6 } else { 0.0 }
            })
            .collect();
        run.join(WaterGrid::new(width, length, 1.0, bed));
    }
    let mut out = String::new();
    let nodes = run.space.node_count();
    writeln!(
        out,
        "## {split:?}: {} nodes, {} links, step {:.2} ms, geometry {} KB, water {} KB",
        nodes,
        run.space.link_count(),
        run.dt() * 1e3,
        run.space.bytes() / 1024,
        run.water.bytes() / 1024
    )
    .unwrap();
    write!(out, "   s").unwrap();
    for (name, _) in &scene.rooms {
        write!(out, "{name:>11}").unwrap();
    }
    writeln!(out, "     beyond    balance").unwrap();
    let mut time = 0.0;
    while time <= scene.seconds {
        run.advance(time);
        write!(out, "{time:4.0}").unwrap();
        for volume in run.rooms() {
            write!(out, "{volume:11.3}").unwrap();
        }
        let crossed = run.beyond.as_ref().map_or(0.0, |b| b.crossed);
        writeln!(out, "{crossed:11.3} {:10.2e}", run.balance()).unwrap();
        time += every;
    }
    let cost = run.cost;
    let simulated = run.water.time();
    writeln!(out, "   {:.3} ms a simulated second ({:.2} us a step), at most {} nodes and {} links awake; {} edits, {:.0} us a piece, slowest {:.0} us; {:?}",
        cost.stepping.as_secs_f64() * 1e3 / simulated, cost.stepping.as_secs_f64() * 1e6 / f64::from(cost.steps), cost.nodes, cost.links, cost.edits,
        cost.editing.as_secs_f64() * 1e6 / f64::from(cost.edits.max(1)), cost.slowest_edit.as_secs_f64() * 1e6,
        run.edited.iter().map(|(t, e)| (t.round(), e.displaced, e.lost)).collect::<Vec<_>>()).unwrap();
    out
}
