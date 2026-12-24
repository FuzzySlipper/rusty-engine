//! What gets past a wall by the nodes and by particles: a tank behind a wall
//! in the middle of a cell, for walls that seal, walls with an opening and
//! rubble; and a tunnel, held against the book. The particles cannot pass a
//! gap of one voxel as fast as water does.
//!
//! ```text
//! cargo run --release -p voxel-water-fixture --example walls
//! ```
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

use voxel_bodies_fixture::{CellBox, Grid};
use voxel_water_fixture::{
    flip,
    scenes::{Act, Scene},
    Run,
};

const SIZE: [u32; 3] = [72, 24, 24];
/// Where the wall stands: the fifth voxel of a cell.
const WALL: u32 = 28;
const FULL: u32 = 17;

type Solid = Box<dyn Fn(u32, u32, u32) -> bool + Send + Sync>;

fn walls() -> Vec<(&'static str, Solid)> {
    fn wall(open: impl Fn(u32, u32) -> bool + Send + Sync + 'static) -> Solid {
        Box::new(move |x, y, z| x == WALL && !open(y, z))
    }
    /// A stair of voxels at 45 degrees across the tank.
    fn slant(open: impl Fn(u32, u32) -> bool + Send + Sync + 'static) -> Solid {
        Box::new(move |x, y, z| {
            let at = x + 12 - WALL.min(x + 12);
            (at == z || at == z + 1) && !open(y, z)
        })
    }
    /// The same, two voxels along for each one across.
    fn steep(open: impl Fn(u32, u32) -> bool + Send + Sync + 'static) -> Solid {
        Box::new(move |x, y, z| {
            let at = x + 24 - WALL.min(x + 24);
            (at / 2 == z || at.div_ceil(2) == z) && !open(y, z)
        })
    }
    let hole = |low: u32, side: u32| {
        move |y: u32, z: u32| (low..low + side).contains(&y) && (11..11 + side).contains(&z)
    };
    let mut walls: Vec<(&'static str, Solid)> = vec![
        ("sealed", wall(|_, _| false)),
        ("sealed, slanted", slant(|_, _| false)),
        ("hole 1", wall(hole(3, 1))),
        ("hole 2", wall(hole(3, 2))),
        ("hole 4", wall(hole(3, 4))),
        ("hole 6", wall(hole(3, 6))),
        ("door 2 wide", wall(|_, z| (11..13).contains(&z))),
        ("door 4 wide", wall(|_, z| (10..14).contains(&z))),
        ("door 7 wide", wall(|_, z| (9..16).contains(&z))),
        ("open over 2", wall(|y, _| y > 2)),
        ("open over 6", wall(|y, _| y > 6)),
        ("kerb 2, full 2", wall(|y, _| y > 2)),
        ("slant, hole 2", slant(hole(3, 2))),
        ("slant, hole 4", slant(hole(3, 4))),
        ("slant, door 6", slant(|_, z| (9..15).contains(&z))),
        ("steep, hole 2", steep(hole(3, 2))),
        ("steep, hole 4", steep(hole(3, 4))),
        ("grate, 1 in 4", wall(|y, z| y % 2 == 1 && z % 2 == 1)),
    ];
    // As many voxels as the wall has in each cell, heaped in its corners.
    walls.push((
        "wall as a heap",
        Box::new(|x, y, z| (24..28).contains(&x) && (y - 1) % 8 < 4 && z % 8 < 4),
    ));
    /// Lumps of `size` voxels, `solid` in ten of them, eight layers deep.
    fn rubble(size: u32, solid: u32) -> Solid {
        Box::new(move |x, y, z| {
            let lump = [x - x.min(24), y, z].map(|at| at / size);
            let mut mixed = lump[0] + 101 * lump[1] + 10_007 * lump[2] + 1;
            for _ in 0..3 {
                mixed = (mixed ^ mixed >> 15).wrapping_mul(0x2c1b_3c6d);
            }
            (24..24 + 8 * size).contains(&x) && (mixed >> 12) % 10 < solid
        })
    }
    walls.push(("rubble, 2 in 10", rubble(1, 2)));
    walls.push(("rubble, 4 in 10", rubble(1, 4)));
    walls.push(("lumps, 2 in 10", rubble(2, 2)));
    walls.push(("lumps, 4 in 10", rubble(2, 4)));
    walls
}

fn scene(name: &'static str, solid: &Solid) -> Scene {
    let full = if name.ends_with("full 2") { 3 } else { FULL };
    let mut grid = Grid::filled(SIZE, 1);
    for z in 1..SIZE[2] - 1 {
        for y in 1..SIZE[1] {
            for x in 1..SIZE[0] - 1 {
                if !solid(x, y, z) {
                    grid.set([x, y, z], 0);
                }
            }
        }
    }
    // Only what the wall holds back: the rest of the box would stand beyond
    // a slanted one.
    let water = (1..SIZE[2] - 1)
        .map(|z| {
            let end = (1..SIZE[0] - 1)
                .find(|&x| solid(x, FULL + 1, z) || solid(x, 1, z) && solid(x, 2, z));
            CellBox::new([1, 1, z], [end.unwrap_or(24).min(WALL + 12), full, z + 1])
        })
        .collect();
    Scene {
        name,
        grid,
        water,
        acts: Vec::<(f64, Act)>::new(),
        rooms: vec![],
        seconds: 1.0,
    }
}

/// What gets past between 0.3 and 1 s, m³/s.
fn past(scene: &Scene, particles: bool) -> f64 {
    let behind = |[x, _, z]: [usize; 3]| {
        let end = (scene.water.iter()).find(|body| body.min[2] as usize == z);
        x >= end.map_or(0, |body| body.max[0] as usize)
    };
    let seen = watch(scene, particles, &[0.3, 1.0], behind);
    let [(start, before), (stop, after)] = [seen[0], seen[1]];
    (after - before) / (stop - start)
}

/// The water in some of the voxels at each time, m³.
fn watch(
    scene: &Scene,
    particles: bool,
    times: &[f64],
    inside: impl Fn([usize; 3]) -> bool,
) -> Vec<(f64, f64)> {
    if !particles {
        let mut run = Run::new(scene);
        return (times.iter())
            .map(|&time| {
                run.advance(time);
                (run.time(), run.volume(&inside))
            })
            .collect();
    }
    let mut seen = Vec::new();
    flip::play(scene, 0.1, |flip, _| {
        let volume = flip.volume(|at| inside(at.map(|at| at as usize)));
        seen.push((flip.time, volume));
    });
    let near = |time: f64| {
        let far = |&(seen, _): &(f64, f64)| ((seen - time).abs() * 1e6) as u64;
        *seen.iter().min_by_key(|seen| far(seen)).expect("seen")
    };
    times.iter().map(|&time| near(time)).collect()
}

/// A way of `SIDE` by `SIDE` voxels through 2 m of rock: what flows, and the
/// share that is of a pipe's by the book.
fn tunnel(deep: u32, foot: u32, particles: bool) -> (f64, f64) {
    const SIDE: u32 = 5;
    const LONG: u32 = 16;
    let mut grid = Grid::filled([72, 32, 32], 1);
    let end = 32 + LONG;
    grid.fill(CellBox::new([1, foot, 1], [32, 31, 31]), 0);
    let way = CellBox::new([32, foot, 14], [end, foot + SIDE, 14 + SIDE]);
    grid.fill(way, 0);
    grid.fill(CellBox::new([end, 1, 1], [71, 31, 31]), 0);
    let scene = Scene {
        name: "tunnel",
        grid,
        water: vec![CellBox::new([1, foot, 1], [32, foot + deep, 31])],
        acts: vec![],
        rooms: vec![],
        seconds: 2.0,
    };
    let seen = watch(&scene, particles, &[1.0, 2.0], |[x, _, _]| x < 32);
    let flow = seen[0].1 - seen[1].1;
    let held = (seen[0].1 + seen[1].1) * 0.5;
    let side = f64::from(SIDE) * 0.125;
    // Entry, exit and Manning's friction along it.
    let rough = 8.0 * 9.81 * 0.02_f64.powi(2) / (side / 4.0).cbrt();
    let lost = 1.5 + rough * f64::from(LONG) * 0.125 / side;
    let depth = held / (31.0 * 30.0 * 0.125 * 0.125);
    let head = (depth - side * 0.5).max(0.0);
    (
        flow,
        flow / (side * side * (2.0 * 9.81 * head / lost).sqrt()),
    )
}

fn main() {
    let walls = walls();
    let next = AtomicUsize::new(0);
    let found = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some((name, solid)) = walls.get(at / 2) else {
                    return;
                };
                let flow = past(&scene(name, solid), at % 2 == 1);
                found.lock().unwrap().insert(at, flow);
            });
        }
    });
    let found = found.into_inner().unwrap();
    println!("{:16}{:>10}{:>10}", "m3/s", "nodes", "particles");
    for (wall, (name, _)) in walls.iter().enumerate() {
        let [nodes, particles] = [0, 1].map(|at| found[&(wall * 2 + at)]);
        println!("{name:16}{nodes:10.3}{particles:10.3}");
    }
    println!("\nthrough a tunnel, m3/s and the share of the book's");
    for (deep, foot) in [(8, 4), (8, 6), (16, 4), (16, 6)] {
        let [nodes, particles] = [false, true].map(|particles| tunnel(deep, foot, particles));
        println!(
            "{:.0} m deep, foot at {foot}: nodes {:.3} {:.2}, particles {:.3} {:.2}",
            f64::from(deep) * 0.125,
            nodes.0,
            nodes.1,
            particles.0,
            particles.1
        );
    }
}
