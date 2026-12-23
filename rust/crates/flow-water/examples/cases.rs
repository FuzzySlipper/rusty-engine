//! What else is asked of the water, a table each.
//!
//! ```text
//! cargo run --release -p flow-water --example cases -- field|tide|gate|wet|ticks|shifts|unload|tunnel|size
//! ```
use std::time::Instant;

use flow_water::{
    flip,
    run::Run,
    scenes::{cistern, cistern_times, Act, Scene, GULLY_BED},
    space::{Split, CELL_VOXELS},
    Params,
};
use svc_water::{FlowParams, WaterGrid};
use voxel_bodies_fixture::{CellBox, Grid};

fn main() {
    let asked: Vec<String> = std::env::args().skip(1).collect();
    for name in &asked {
        println!("## {name}");
        match name.as_str() {
            "field" => field(),
            "tide" => tide(),
            "gate" => gate(),
            "wet" => wet(),
            "ticks" => ticks(),
            "shifts" => shifts(),
            "unload" => unload(),
            "tunnel" => tunnel(),
            "size" => size(),
            _ => panic!("no {name}"),
        }
        println!();
    }
}

fn scene(name: &'static str, grid: Grid, water: Vec<CellBox>, seconds: f64) -> Scene {
    Scene {
        name,
        grid,
        water,
        acts: vec![],
        rooms: vec![],
        seconds,
    }
}

/// The water over each column of the space, m, by the metre along x.
fn along(run: &Run) -> Vec<f64> {
    let [width, _, length] = run.grid.dims;
    let mut sums = vec![0.0; width as usize / CELL_VOXELS];
    run.each_filled(|[x, _, _], share| sums[x / CELL_VOXELS] += f64::from(share));
    let across = f64::from(length * CELL_VOXELS as u32);
    (sums.iter()).map(|sum| sum / across * 0.125).collect()
}

/// A dam break over open ground that both know how to hold: columns in
/// `svc-water`, coarse cells here.
fn field() {
    const BED: [u32; 20] = [8, 8, 8, 8, 8, 8, 7, 7, 6, 6, 5, 5, 2, 2, 2, 5, 7, 6, 6, 6];
    let mut grid = Grid::filled([160, 32, 32], 1);
    for (cell, bed) in BED.into_iter().enumerate() {
        let x = cell as u32 * 8;
        grid.fill(CellBox::new([x, bed, 0], [x + 8, 32, 32]), 0);
    }
    let water = vec![CellBox::new([0, 8, 0], [32, 20, 32])];
    let scene = scene("dam", grid, water, 30.0);
    let rough = 0.02;
    let mut runs: Vec<Run> = [Split::Rooms, Split::Blocks(4)]
        .map(|split| {
            let params = Params {
                roughness: rough,
                ..Params::default()
            };
            Run::new(&scene, split, params)
        })
        .into();
    let mut fields: Vec<(usize, WaterGrid, f64)> = [1, 4]
        .map(|fine| {
            let (width, length) = (20 * fine, 4 * fine);
            let bed = |i: usize| BED[i % width / fine] as f32 * 0.125;
            let beds = (0..width * length).map(bed).collect();
            let mut field = WaterGrid::new(width, length, 1.0 / fine as f32, beds);
            field.set_params(FlowParams {
                manning_n: rough,
                ..FlowParams::default()
            });
            for i in 0..width * length {
                if i % width < 4 * fine {
                    field.depth_mut()[i] = 1.5;
                }
            }
            (fine, field, 0.0)
        })
        .into();
    println!("depth in m, by the metre from the dam's foot; volume in m3");
    println!(
        "   s {:14}{}",
        "",
        (0..20).map(|x| format!("{x:5}")).collect::<String>()
    );
    for time in [1.0, 2.0, 4.0, 8.0, 16.0, 30.0] {
        for run in &mut runs {
            run.advance(time);
            print(
                time,
                &format!("{:?}", run.space.split()),
                &along(run),
                run.water.volume(),
            );
        }
        for (fine, field, spent) in &mut fields {
            let start = Instant::now();
            while field.time() < time {
                let step = field.stable_step(0.5).min(1.0 / 60.0);
                field.step(step, 1);
            }
            *spent += start.elapsed().as_secs_f64();
            let mut depths = vec![0.0; 20];
            for (i, depth) in field.depth().iter().enumerate() {
                depths[i % field.width() / *fine] += f64::from(*depth) / (4 * *fine * *fine) as f64;
            }
            print(
                time,
                &format!("field 1/{fine} m"),
                &depths,
                field.total_volume(),
            );
        }
    }
    for run in &runs {
        let cost = run.cost;
        println!(
            "{:?}: {:.2} ms a simulated second, {} nodes at most awake",
            run.space.split(),
            cost.stepping.as_secs_f64() * 1e3 / 30.0,
            cost.nodes
        );
    }
    for (fine, field, spent) in &fields {
        let cells = field.cell_count();
        println!(
            "field 1/{fine} m: {:.2} ms a simulated second, {cells} cells",
            spent * 1e3 / 30.0
        );
    }
}

fn print(time: f64, name: &str, depths: &[f64], volume: f64) {
    let depths: String = depths.iter().map(|depth| format!("{depth:5.2}")).collect();
    println!("{time:4.0} {name:14}{depths}  {volume:7.3}");
}

/// A pool behind a rock rim beside a sea that rises and falls. The sea is a
/// head at the space's edge, however much it gives; the ledger says how much
/// that was.
fn tide() {
    const PERIOD: f64 = 20.0;
    const CUT: f64 = 42.0;
    let mut grid = Grid::filled([64, 24, 32], 1);
    // The foreshore, a rim eleven voxels high, and a pool hollowed behind it.
    grid.fill(CellBox::new([36, 4, 1], [64, 24, 31]), 0);
    grid.fill(CellBox::new([1, 11, 1], [36, 24, 31]), 0);
    grid.fill(CellBox::new([8, 3, 6], [28, 11, 26]), 0);
    let mut shore = scene("tide", grid, vec![], 70.0);
    shore.acts = vec![(CUT, Act::Fill(CellBox::new([28, 5, 14], [36, 11, 18]), 0))];
    let mut run = Run::new(&shore, Split::Rooms, Params::default());
    let [width, height, length] = run.space.cells();
    let edge: Vec<u32> = (0..height * length)
        .flat_map(|i| {
            let cell = [width - 1, i % height, i / height];
            run.space.cell_nodes(run.space.cell_index(cell)).to_vec()
        })
        .collect();
    let mut given = 0.0;
    println!("   s   sea m  pool m  pool m3  given by the sea m3   balance");
    let mut next = 0.0;
    while run.water.time() < shore.seconds {
        let time = run.water.time();
        let sea = 1.15 - 0.45 * (time / PERIOD * std::f64::consts::TAU).cos();
        for &node in &edge {
            run.water.hold(node, sea as f32);
        }
        if time >= next {
            let pool = run
                .water
                .sample(&run.space, [2.2, 0.45, 2.0])
                .expect("open");
            let mut held = 0.0;
            run.each_filled(|[x, y, _], share| {
                held += if x < 28 && y < 11 {
                    f64::from(share)
                } else {
                    0.0
                };
            });
            println!(
                "{time:4.0} {sea:7.2} {:7.2} {:8.3} {given:20.3} {:9.1e}",
                pool.surface.unwrap_or(0.375),
                held / 512.0,
                run.water.volume() - given
            );
            next += 5.0;
        }
        run.advance(time + f64::from(run.dt()) * 0.5);
        given -= edge
            .iter()
            .map(|&node| run.water.received(node))
            .sum::<f64>();
    }
}

/// A wall that moves through a channel a voxel at a time, and a gate that
/// comes down in it: each move an edit.
fn gate() {
    for split in [Split::Rooms, Split::Parted, Split::Blocks(4)] {
        let mut grid = Grid::filled([96, 24, 16], 1);
        grid.fill(CellBox::new([1, 1, 1], [95, 24, 15]), 0);
        // The wall that will move stands at 16, four voxels thick.
        grid.fill(CellBox::new([16, 1, 1], [20, 24, 15]), 2);
        let water = vec![
            CellBox::new([1, 1, 1], [16, 9, 15]),
            CellBox::new([20, 1, 1], [95, 9, 15]),
        ];
        let mut channel = scene("gate", grid, water, 14.0);
        // A metre a second for three metres, then the gate at 70, lowered in
        // a second and a half.
        for step in 0..24 {
            let (time, x) = (1.0 + f64::from(step) * 0.125, 16 + step);
            let ahead = CellBox::new([x + 4, 1, 1], [x + 5, 24, 15]);
            channel.acts.push((time, Act::Fill(ahead, 2)));
            let behind = CellBox::new([x, 1, 1], [x + 1, 24, 15]);
            channel.acts.push((time, Act::Fill(behind, 0)));
        }
        for step in 0..23 {
            let y = 23 - step;
            let slab = CellBox::new([70, y, 1], [72, y + 1, 15]);
            channel
                .acts
                .push((6.0 + f64::from(step) * 0.0625, Act::Fill(slab, 3)));
        }
        let mut run = Run::new(&channel, split, Params::default());
        let count = |run: &Run, from: usize, to: usize| {
            let mut sum = 0.0;
            run.each_filled(|[x, _, _], share| {
                sum += if (from..to).contains(&x) {
                    f64::from(share)
                } else {
                    0.0
                };
            });
            sum / 512.0
        };
        println!("{split:?}: water behind the wall, ahead of it, past the gate, m3");
        for time in [0.9, 2.5, 4.1, 5.9, 8.0, 14.0] {
            run.advance(time);
            let wall = 16 + (((time - 1.0) / 0.125).ceil().clamp(0.0, 24.0) as usize);
            println!(
                "{time:5.1} {:8.3} {:8.3} {:8.3}  balance {:8.1e}",
                count(&run, 0, wall),
                count(&run, wall, 72),
                count(&run, 72, 96),
                run.balance()
            );
        }
        let displaced: f64 = run.edited.iter().map(|(_, edited)| edited.displaced).sum();
        println!(
            "      {} edits pushed {displaced:.2} m3 aside, {:.0} us a piece, slowest {:.0} us; {:.2} ms a simulated second",
            run.cost.edits,
            run.cost.editing.as_secs_f64() * 1e6 / f64::from(run.cost.edits),
            run.cost.slowest_edit.as_secs_f64() * 1e6,
            run.cost.stepping.as_secs_f64() * 1e3 / run.water.time()
        );
    }
}

/// What a swimmer, a camera and a float would meet up one column through
/// three rooms, against what a field of columns can say of it.
fn wet() {
    let mut run = Run::new(&cistern(), Split::Rooms, Params::default());
    run.advance(24.0);
    let (x, z) = (40.0 * 0.125 + 0.06, 24.0 * 0.125 + 0.06);
    // The one surface that column keeps: the highest.
    let mut highest = 0.0_f32;
    for y in 0..88 {
        let at = [x, y as f32 * 0.125 + 0.06, z];
        if let Some(sample) = run.water.sample(&run.space, at).filter(|s| s.wet) {
            highest = highest.max(sample.surface.unwrap_or(0.0));
        }
    }
    println!("height m   here      surface  deep m  speed m/s   as one column");
    for y in (2..88).step_by(4) {
        let height = y as f32 * 0.125 + 0.06;
        let Some(sample) = run.water.sample(&run.space, [x, height, z]) else {
            println!("{height:8.2}   rock");
            continue;
        };
        let speed = sample.velocity.iter().map(|v| v * v).sum::<f32>().sqrt();
        println!(
            "{height:8.2}   {:9} {:>7} {:7.2} {speed:10.2}   {}",
            if sample.wet {
                "water"
            } else if sample.falling > 0.0 {
                "falling"
            } else {
                "air"
            },
            (sample.surface).map_or("-".into(), |at| format!("{at:.2}")),
            sample.pressure,
            if height < highest { "water" } else { "air" }
        );
    }
    let start = Instant::now();
    let mut wet = 0;
    for i in 0..1_000_000_u32 {
        let at = [i % 133, i / 7 % 87, i / 611 % 31].map(|v| v as f32 * 0.125 + 0.06);
        wet += u32::from(run.water.sample(&run.space, at).is_some_and(|s| s.wet));
    }
    println!(
        "{:.0} ns a sample ({wet} of a million wet)",
        start.elapsed().as_secs_f64() * 1e3
    );
}

/// How long a step may be when full nodes give more.
fn ticks() {
    println!("   give  step ms  reservoir at 20 s  cave at 28 s  over-full m3  ms a second");
    for give in [0.001, 0.004, 0.016, 0.064, 0.2] {
        let params = Params {
            give,
            ..Params::default()
        };
        let mut run = Run::new(&cistern(), Split::Rooms, params);
        run.advance(8.0);
        let over: f64 = (0..run.space.nodes().len() as u32)
            .filter_map(|id| {
                let room = f64::from(run.space.nodes()[id as usize].as_ref()?.volume);
                Some((run.water.node_volume(id) - room).max(0.0))
            })
            .sum();
        run.advance(20.0);
        let reservoir = run.rooms()[0];
        run.advance(28.0);
        println!(
            "{give:7.3} {:8.2} {reservoir:18.2} {:13.2} {over:13.3} {:12.2}",
            run.dt() * 1e3,
            run.rooms()[4],
            run.cost.stepping.as_secs_f64() * 1e3 / run.water.time()
        );
    }
}

/// The same place moved a voxel at a time against the cells.
fn shifts() {
    let shifts: Vec<[u32; 3]> = (0..8)
        .map(|by| [by, by * 3 % 8, by * 5 % 8])
        .chain([[4, 0, 0], [0, 4, 0], [0, 1, 0], [0, 6, 0]])
        .collect();
    println!("water, m3, left in the reservoir before the shot (43.34) and at 20 s, and in the cave at 28 s");
    let mut lines = vec![String::new(); shifts.len() + 1];
    lines[0] = "shift    ".into();
    for (line, shift) in lines[1..].iter_mut().zip(&shifts) {
        *line = format!("{},{},{}    ", shift[0], shift[1], shift[2]);
    }
    for split in [
        Split::Fraction,
        Split::Blocks(8),
        Split::Pockets,
        Split::Parted,
        Split::Rooms,
        Split::Blocks(4),
    ] {
        lines[0] += &format!("{:>24}", format!("{split:?}"));
        let found: Vec<[f64; 3]> = std::thread::scope(|scope| {
            let runs: Vec<_> = (shifts.iter())
                .map(|&shift| {
                    scope.spawn(move || {
                        let place = cistern().shifted(shift);
                        let mut run = Run::new(&place, split, Params::default());
                        run.advance(cistern_times::BREACH - 0.05);
                        let before = run.rooms()[0];
                        run.advance(cistern_times::PLUG);
                        let left = run.rooms()[0];
                        run.advance(28.0);
                        [before, left, run.rooms()[4]]
                    })
                })
                .collect();
            runs.into_iter().map(|run| run.join().unwrap()).collect()
        });
        for (line, [before, left, cave]) in lines[1..].iter_mut().zip(found) {
            *line += &format!("{before:10.2}{left:7.2}{cave:7.2}");
        }
    }
    println!("{}", lines.join("\n"));
}

/// The cistern unloaded in the middle of its story and brought back, against
/// one that stays.
fn unload() {
    let beyond = |run: &mut Run| {
        let (width, length) = (24, run.space.cells()[2]);
        let slope = |i: usize| GULLY_BED as f32 * 0.125 - 0.03 * (i % width) as f32;
        let bed = (0..width * length).map(slope).collect();
        run.join(WaterGrid::new(width, length, 1.0, bed));
    };
    let mut stays = Run::new(&cistern(), Split::Rooms, Params::default());
    let mut goes = stays.clone();
    beyond(&mut stays);
    beyond(&mut goes);
    println!("   s  room by room: the one that stays, the one that went at 24 and 34 s; balance");
    for time in [24.0, 26.0, 34.0, 36.0, 46.0] {
        stays.advance(time);
        goes.advance(time);
        if time == 24.0 || time == 34.0 {
            let start = Instant::now();
            let bytes = goes.unload_and_return();
            println!(
                "     kept {bytes} bytes, back in {:.1} ms",
                start.elapsed().as_secs_f64() * 1e3
            );
        }
        for run in [&stays, &goes] {
            let rooms: String = (run.rooms().iter()).map(|v| format!("{v:8.2}")).collect();
            println!("{time:4.0} {rooms} {:9.1e}", run.balance());
        }
    }
}

/// A tank that empties through a tunnel two metres long, against what a pipe
/// of that size passes by the book.
fn tunnel() {
    const SIDE: u32 = 5;
    const LONG: u32 = 16;
    println!(
        "m3/s through a tunnel of {SIDE} by {SIDE} voxels, {LONG} long, by the depth\n\
         of water over its foot, and what share that is of a pipe's by the book"
    );
    for deep in [8_u32, 16] {
        for foot in [4_u32, 6] {
            let mut grid = Grid::filled([72, 32, 32], 1);
            grid.fill(CellBox::new([1, foot, 1], [32, 31, 31]), 0);
            grid.fill(
                CellBox::new([32, foot, 14], [32 + LONG, foot + SIDE, 14 + SIDE]),
                0,
            );
            grid.fill(CellBox::new([32 + LONG, 1, 1], [71, 31, 31]), 0);
            let scene = Scene {
                name: "tunnel",
                grid,
                water: vec![CellBox::new([1, foot, 1], [32, foot + deep, 31])],
                acts: vec![],
                rooms: vec![],
                seconds: 2.0,
            };
            let side = SIDE as f64 * 0.125;
            // Entry, exit and Manning's friction along it.
            let rough = 8.0 * 9.81 * 0.02_f64.powi(2) / (side / 4.0).cbrt();
            let lost = 1.5 + rough * f64::from(LONG) * 0.125 / side;
            let book = |held: f64| {
                let depth = held / (31.0 * 30.0 * 0.125 * 0.125);
                let head = (depth - side * 0.5).max(0.0);
                side * side * (2.0 * 9.81 * head / lost).sqrt()
            };
            let show = |name: &str, seen: &[f64]| {
                let flow = (seen[0] - seen[1]) / 1.0;
                let middle = (seen[0] + seen[1]) * 0.5;
                println!(
                    "{:4.2} m, foot at {foot}: {name:9} {flow:6.3}  {:5.2}",
                    f64::from(deep) * 0.125,
                    flow / book(middle)
                );
            };
            for split in [
                Split::Rooms,
                Split::Parted,
                Split::Blocks(4),
                Split::Blocks(2),
                Split::Blocks(1),
            ] {
                let mut run = Run::new(&scene, split, Params::default());
                let seen = [1.0, 2.0].map(|time| {
                    run.advance(time);
                    let mut held = 0.0;
                    run.each_filled(|[x, _, _], share| {
                        held += if x < 32 { f64::from(share) } else { 0.0 };
                    });
                    held / 512.0
                });
                show(&format!("{split:?}"), &seen);
            }
            let mut seen = Vec::new();
            flip::play(&scene, 1.0, |flip, _| {
                seen.push(flip.volume(|[x, _, _]| x < 32))
            });
            show("particles", &seen[1..]);
        }
    }
}

/// What a wider region costs: a pillared hall four metres high, half of it
/// two metres deep in water that is let go.
fn size() {
    println!("metres   give  step ms   nodes   awake      KB  read ms  ms a second  ns a node and step  asleep after s");
    for metres in [8, 16, 32, 64] {
        for give in [0.004, 0.064] {
            let edge = metres * CELL_VOXELS as u32;
            let mut grid = Grid::filled([edge, 32, edge], 0);
            for z in (0..edge).step_by(32) {
                for x in (0..edge).step_by(32) {
                    grid.fill(CellBox::new([x + 14, 0, z + 14], [x + 18, 32, z + 18]), 1);
                }
            }
            let water = vec![CellBox::new([0; 3], [edge / 2, 16, edge])];
            let scene = scene("hall", grid, water, 60.0);
            let params = Params {
                give,
                ..Params::default()
            };
            let start = Instant::now();
            let mut run = Run::new(&scene, Split::Rooms, params);
            let read = start.elapsed().as_secs_f64() * 1e3;
            run.advance(5.0);
            let spent = run.cost.stepping.as_secs_f64() * 1e3;
            let awake = run.water.awake().0;
            let steps = 5.0 / f64::from(run.dt());
            let mut time = 5.0;
            while run.water.awake().0 > 0 && time < 900.0 {
                time += 5.0;
                run.advance(time);
            }
            let asleep = if time < 900.0 {
                format!("{time:.0}")
            } else {
                "-".into()
            };
            println!(
                "{metres:6} {give:6.3} {:8.2} {:7} {awake:7} {:7} {read:8.1} {:12.2} {:19.1} {asleep:>15}",
                run.dt() * 1e3,
                run.space.node_count(),
                (run.space.bytes() + run.water.bytes()) / 1024,
                spent / 5.0,
                spent * 1e6 / steps / awake as f64,
            );
        }
    }
}
