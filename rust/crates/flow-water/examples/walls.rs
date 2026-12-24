//! What gets past a wall, by how its cells are read: a tank behind a wall in
//! the middle of a cell, for walls that seal and walls with an opening. The
//! openings are the same for every column; what differs is what the cells
//! know of them.
//!
//! ```text
//! cargo run --release -p flow-water --example walls -- [Rooms particles ...]
//! ```
use std::collections::BTreeMap;

use flow_water::{
    flip,
    run::Run,
    scenes::{Act, Scene},
    space::Split,
    Params,
};
use voxel_bodies_fixture::{CellBox, Grid};

const SIZE: [u32; 3] = [72, 24, 24];
/// Where the wall stands: the fifth voxel of a cell.
const WALL: u32 = 28;
const FULL: u32 = 17;

const SPLITS: [Split; 8] = [
    Split::Fraction,
    Split::Blocks(8),
    Split::Pockets,
    Split::Parted,
    Split::Rooms,
    Split::Blocks(4),
    Split::Blocks(2),
    Split::Blocks(1),
];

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
fn past(scene: &Scene, split: Option<Split>) -> f64 {
    let behind = |[x, _, z]: [usize; 3]| {
        let end = (scene.water.iter()).find(|body| body.min[2] as usize == z);
        x >= end.map_or(0, |body| body.max[0] as usize)
    };
    let (from, to) = (0.3, 1.0);
    let mut seen = Vec::new();
    match split {
        Some(split) => {
            let params = if split == Split::Blocks(1) {
                Params {
                    give: 0.012,
                    ..Params::default()
                }
            } else {
                Params::default()
            };
            let mut run = Run::new(scene, split, params);
            for time in [from, to] {
                run.advance(time);
                let mut sum = 0.0;
                run.each_filled(|at, share| {
                    if behind(at) {
                        sum += f64::from(share);
                    }
                });
                seen.push((run.water.time(), sum / 512.0));
            }
        }
        None => flip::play(scene, 0.1, |flip, _| {
            let volume = flip.volume(|at| behind(at.map(|at| at as usize)));
            seen.push((flip.time, volume));
        }),
    }
    let at = |time: f64| {
        let near = |&(seen, _): &(f64, f64)| ((seen - time).abs() * 1e6) as u64;
        *seen.iter().min_by_key(|seen| near(seen)).expect("seen")
    };
    let ((start, before), (stop, after)) = (at(from), at(to));
    (after - before) / (stop - start)
}

fn main() {
    let walls = walls();
    let name =
        |split: Option<Split>| split.map_or("particles".into(), |split| format!("{split:?}"));
    let asked: Vec<String> = std::env::args().skip(1).collect();
    let columns: Vec<Option<Split>> = (SPLITS.into_iter().map(Some).chain([None]))
        .filter(|&split| asked.is_empty() || asked.contains(&name(split)))
        .collect();
    let jobs: Vec<_> = (0..walls.len())
        .flat_map(|wall| columns.iter().map(move |&split| (wall, split)))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&(wall, split)) = jobs.get(at) else {
                    return;
                };
                let flow = past(&scene(walls[wall].0, &walls[wall].1), split);
                found.lock().unwrap().insert(at, flow);
            });
        }
    });
    let found = found.into_inner().unwrap();
    let names = columns.iter().map(|&split| name(split));
    println!(
        "{:16}{}",
        "m3/s",
        names.map(|name| format!("{name:>10}")).collect::<String>()
    );
    for (wall, (name, _)) in walls.iter().enumerate() {
        let row = (0..columns.len()).map(|at| found[&(wall * columns.len() + at)]);
        println!(
            "{name:16}{}",
            row.map(|flow| format!("{flow:10.3}")).collect::<String>()
        );
    }
}
