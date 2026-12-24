//! The discharge coefficient of a hole in a tank's floor and wall: 0.61 for a
//! sharp edge, 0.8 for a way through as long as it is wide, wherever the
//! slab lies in its cells.
//!
//! ```text
//! cargo run --release -p voxel-water-fixture --example orifice
//! ```
use voxel_bodies_fixture::{CellBox, Grid};
use voxel_water_fixture::{scenes::Scene, Run, VOXEL};

/// A slab across a tank four metres wide, `thick` voxels from the voxel `at`
/// along the axis, with a hole from `corner` in the other two.
struct Slab {
    axis: usize,
    at: u32,
    thick: u32,
    corner: [u32; 2],
    round: bool,
    side: u32,
}

/// Voxels of water over a floor, and over the foot of a hole in a wall.
const DEEP: u32 = 16;

/// Voxels of rock about the tank.
const ROCK: u32 = 8;

fn coefficient(slab: &Slab) -> f64 {
    let dims = [40, 40, 32];
    let across = [[1, 2], [0, 2], [0, 1]][slab.axis];
    let end = slab.at + slab.thick;
    let mut grid = Grid::filled(dims, 0);
    let mut area = 0;
    let half = f64::from(slab.side) * 0.5;
    for a in 0..dims[across[0]] {
        for b in 0..dims[across[1]] {
            let off = [a, b].map(f64::from);
            let from = [0, 1].map(|k| off[k] + 0.5 - f64::from(slab.corner[k]) - half);
            let open = if slab.round {
                from[0].hypot(from[1]) < half
            } else {
                from.iter().all(|from| from.abs() < half)
            };
            if open {
                area += 1;
                continue;
            }
            for along in slab.at..end {
                let mut voxel = [0; 3];
                voxel[slab.axis] = along;
                voxel[across[0]] = a;
                voxel[across[1]] = b;
                grid.set(voxel, 1);
            }
        }
    }
    let floor = slab.axis == 1;
    let foot = if floor { end } else { slab.corner[0] };
    let water = if floor {
        CellBox::new([0, foot, 0], [dims[0], foot + DEEP, dims[2]])
    } else {
        CellBox::new([0, 0, 0], [slab.at, foot + DEEP, dims[2]])
    };
    // In rock, for past the edge the water would be gone.
    let mut rock = Grid::filled(dims.map(|along| along + 2 * ROCK), 1);
    for (index, &material) in grid.cells.iter().enumerate() {
        rock.set(grid.cell(index).map(|along| along + ROCK), material);
    }
    let [min, max] = [water.min, water.max].map(|at| at.map(|along| along + ROCK));
    let scene = Scene {
        name: "tank",
        grid: rock,
        water: vec![CellBox::new(min, max)],
        acts: vec![],
        rooms: vec![],
        seconds: 2.0,
    };
    let mut run = Run::new(&scene);
    let edge = (ROCK + if floor { end } else { slab.at }) as f32 * VOXEL;
    // By what the nodes hold: a full one under a head holds a little more
    // than its voxels show.
    let tank = |run: &Run| -> f64 {
        let nodes = run.water.space().nodes().iter().enumerate();
        nodes
            .filter_map(|(id, node)| {
                let centre = node.as_ref()?.centre[slab.axis];
                let inside = if floor { centre > edge } else { centre < edge };
                inside.then(|| run.water.node_volume(id as u32))
            })
            .sum()
    };
    run.advance(1.0);
    let (before, start) = (tank(&run), run.time());
    run.advance(2.0);
    let (after, stop) = (tank(&run), run.time());
    let surface = f64::from(if floor { dims[0] } else { slab.at } * dims[2]) / 64.0;
    let mut head = (before + after) * 0.5 / surface;
    if floor {
        // A way through that runs full draws with its own length too, but
        // this one is short.
    } else {
        head -= f64::from(foot) * 0.125 + half * 0.125;
    }
    let flow = (before - after) / (stop - start);
    flow / (f64::from(area) / 64.0 * (2.0 * 9.81 * head).sqrt())
}

fn main() {
    let line = |slabs: Vec<Slab>| -> String {
        std::thread::scope(|scope| {
            let runs: Vec<_> = (slabs.iter())
                .map(|slab| scope.spawn(move || coefficient(slab)))
                .collect();
            let found = runs.into_iter().map(|run| run.join().expect("a run"));
            found.map(|found| format!("{found:6.2}")).collect()
        })
    };
    println!("a round hole 0.8 m wide, by where the slab begins in its cell");
    for (name, axis) in [("floor", 1), ("wall", 0)] {
        for thick in [1, 2, 4] {
            for corner in [[13, 13], [17, 13], [17, 17], [15, 14]] {
                let slabs = (16..24).map(|at| Slab {
                    axis,
                    at,
                    thick,
                    corner: if axis == 1 {
                        corner
                    } else {
                        [corner[0] - 8, corner[1]]
                    },
                    round: true,
                    side: 6,
                });
                let row = line(slabs.collect());
                println!("{name:5} {thick} thick, corner {corner:2?} {row}");
            }
        }
    }
}
