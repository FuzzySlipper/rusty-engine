//! What others can read off the same cells: how high water must stand and how
//! low smoke must hang to pass from room to room, and what is in sight of
//! what, against the same asked of the voxels.
//!
//! ```text
//! cargo run --release -p flow-water --example sight
//! ```
use std::collections::BinaryHeap;

use flow_water::{
    scenes::{cistern, Act, Scene},
    space::{open_masks, NodeId, Space, Split, CELL_METRES, CELL_VOXELS, VOXEL_METRES},
};
use voxel_bodies_fixture::{CellBox, Grid};

const SPLITS: [Split; 7] = [
    Split::Fraction,
    Split::Blocks(8),
    Split::Pockets,
    Split::Parted,
    Split::Rooms,
    Split::Blocks(4),
    Split::Blocks(2),
];

/// A line through the middles of voxels often runs along an edge, m.
const EDGE: f32 = 1.0e-3;

/// Lets light through and nothing else.
const PANE: u8 = 200;

fn read(grid: &Grid, split: Split) -> Space {
    read_open(grid, split, |cell| cell == 0)
}

fn read_open(grid: &Grid, split: Split, is_open: impl Fn(u8) -> bool) -> Space {
    let cells = grid.dims.map(|edge| edge as usize / CELL_VOXELS);
    let open = |at: [usize; 3]| is_open(grid.get(at.map(|at| at as u32)));
    Space::new(cells, open_masks(cells, open), split)
}

/// The lowest height that water must stand at to get from one voxel to
/// another, or with `smoke` the highest that a ceiling's smoke must reach
/// down to; none where nothing passes.
fn passes(space: &Space, from: [usize; 3], to: [usize; 3], smoke: bool) -> Option<f32> {
    let (from, to) = (space.node_at(from)?, space.node_at(to)?);
    let mut joins = vec![Vec::new(); space.nodes().len()];
    for link in space.links().iter().flatten() {
        let height = if smoke { -link.lintel } else { link.sill };
        for (a, b) in [(0, 1), (1, 0)] {
            joins[link.nodes[a] as usize].push((link.nodes[b], height));
        }
    }
    let mut best = vec![f32::INFINITY; joins.len()];
    let mut next = BinaryHeap::new();
    let key = |height: f32| std::cmp::Reverse((height * 1000.0).round() as i64);
    best[from as usize] = f32::NEG_INFINITY;
    next.push((key(-1.0e6), from));
    while let Some((_, node)) = next.pop() {
        if node == to {
            let height = best[to as usize];
            return Some(if smoke { -height } else { height });
        }
        for &(other, height) in &joins[node as usize] {
            let height = height.max(best[node as usize]);
            if height < best[other as usize] {
                best[other as usize] = height;
                next.push((key(height), other));
            }
        }
    }
    None
}

/// Whether the voxels between two points are open.
fn clear(grid: &Grid, from: [f32; 3], to: [f32; 3]) -> bool {
    let steps = 400;
    (0..=steps).all(|step| {
        let share = step as f32 / steps as f32;
        let at =
            std::array::from_fn(|k| ((from[k] + (to[k] - from[k]) * share) / VOXEL_METRES) as u32);
        matches!(grid.get(at), 0 | PANE)
    })
}

/// The same from the nodes and the rectangles of their openings.
fn in_sight(space: &Space, joins: &[Vec<u32>], from: [f32; 3], to: [f32; 3]) -> bool {
    let node = |point: [f32; 3]| space.node_at(space.voxel_at(point)?);
    let (Some(mut at), Some(end)) = (node(from), node(to)) else {
        return false;
    };
    let mut gone = 0.0;
    for _ in 0..512 {
        if at == end {
            return true;
        }
        let mut next: Option<(f32, NodeId)> = None;
        for &id in &joins[at as usize] {
            let link = space.link(id);
            let axis = link.axis as usize;
            let way = to[axis] - from[axis];
            // Only out of this node the way the line goes.
            if way == 0.0 || (way > 0.0) != (link.nodes[0] == at) {
                continue;
            }
            let plane = (link.min[axis] + link.max[axis]) * 0.5;
            let share = (plane - from[axis]) / way;
            let other = link.nodes[usize::from(link.nodes[0] == at)];
            if share < gone - 1.0e-4 || share > 1.0 {
                continue;
            }
            let through = (0..3).all(|k| {
                let point = from[k] + (to[k] - from[k]) * share;
                k == axis || (link.min[k] - EDGE..=link.max[k] + EDGE).contains(&point)
            });
            if through && next.is_none_or(|(best, _)| share < best) {
                next = Some((share, other));
            }
        }
        let Some((share, other)) = next else {
            return false;
        };
        gone = share;
        at = other;
    }
    false
}

/// The same from the share of each cell that is open.
fn by_share(space: &Space, from: [f32; 3], to: [f32; 3]) -> bool {
    let steps = 100;
    let length = (0..3)
        .map(|k| (to[k] - from[k]).powi(2))
        .sum::<f32>()
        .sqrt();
    let passes: f32 = (0..steps)
        .map(|step| {
            let share = (step as f32 + 0.5) / steps as f32;
            let cell = std::array::from_fn(|k| {
                ((from[k] + (to[k] - from[k]) * share) / CELL_METRES) as usize
            });
            let open: u32 = (space.open()[space.cell_index(cell)].iter())
                .map(|word| word.count_ones())
                .sum();
            (open as f32 / 512.0).powf(length / steps as f32 / CELL_METRES)
        })
        .product();
    passes > 0.5
}

/// Which nodes each link joins, by the node.
fn joins_of(space: &Space) -> Vec<Vec<u32>> {
    let mut joins = vec![Vec::new(); space.nodes().len()];
    for (id, link) in space.links().iter().enumerate() {
        for node in link.iter().flat_map(|link| link.nodes) {
            joins[node as usize].push(id as u32);
        }
    }
    joins
}

/// Two rooms with one partition between them, asked by water, by smoke and
/// by light. Each asker says which materials are open to it.
fn partitions() {
    const ROOM: [u32; 3] = [56, 24, 24];
    type Cut = (&'static str, fn(&mut Grid));
    let cuts: [Cut; 6] = [
        ("sealed", |_| ()),
        ("a vent near the ceiling", |grid| {
            grid.fill(CellBox::new([27, 17, 9], [28, 21, 15]), 0);
        }),
        ("a breach at the floor", |grid| {
            grid.fill(CellBox::new([27, 1, 9], [28, 5, 15]), 0);
        }),
        ("both", |grid| {
            grid.fill(CellBox::new([27, 17, 9], [28, 21, 15]), 0);
            grid.fill(CellBox::new([27, 1, 9], [28, 5, 15]), 0);
        }),
        ("a bend", |grid| {
            grid.fill(CellBox::new([33, 1, 1], [34, 23, 23]), 1);
            grid.fill(CellBox::new([27, 1, 2], [28, 9, 5]), 0);
            grid.fill(CellBox::new([33, 1, 19], [34, 9, 22]), 0);
        }),
        ("a pane of glass", |grid| {
            grid.fill(CellBox::new([27, 5, 5], [28, 19, 19]), PANE);
        }),
    ];
    println!("## one partition, three questions: by the voxels, then by the rooms");
    println!(
        "{:26}{:>22}{:>22}{:>30}",
        "", "water stands at, m", "smoke hangs to, m", "in sight across, %"
    );
    let mut seed = 11_u32;
    let mut roll = |low: u32, high: u32| {
        seed = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        low + (seed >> 12) % (high - low)
    };
    for (name, cut) in cuts {
        let mut grid = Grid::filled(ROOM, 1);
        grid.fill(CellBox::new([1, 1, 1], [27, 23, 23]), 0);
        grid.fill(CellBox::new([28, 1, 1], [55, 23, 23]), 0);
        cut(&mut grid);
        let mut heights = [Vec::new(), Vec::new()];
        for split in [Split::Blocks(1), Split::Rooms] {
            let space = read(&grid, split);
            for (smoke, heights) in [false, true].into_iter().zip(&mut heights) {
                let y = if smoke { 22 } else { 1 };
                let height = passes(&space, [4, y, 12], [50, y, 12], smoke);
                heights.push(height.map_or("shut".into(), |at| format!("{at:.2}")));
            }
        }
        let space = read_open(&grid, Split::Rooms, |cell| matches!(cell, 0 | PANE));
        let joins = joins_of(&space);
        let pairs = 20_000;
        let (mut true_sight, mut says, mut wrong) = (0, 0, 0);
        for _ in 0..pairs {
            let mut point = |low, high| {
                [roll(low, high), roll(1, 23), roll(1, 23)]
                    .map(|at| (at as f32 + 0.5) * VOXEL_METRES)
            };
            let (a, b) = (point(14, 27), point(35, 48));
            let (is, said) = (clear(&grid, a, b), in_sight(&space, &joins, a, b));
            true_sight += u32::from(is);
            says += u32::from(said);
            wrong += u32::from(is != said);
        }
        let share = |count: u32| 100.0 * f64::from(count) / f64::from(pairs);
        let [water, smoke] = heights.map(|heights| heights.join("  "));
        println!(
            "{name:26}{water:>22}{smoke:>22}{:>30}",
            format!(
                "{:.1}  {:.1}  ({:.1} wrong)",
                share(true_sight),
                share(says),
                share(wrong)
            )
        );
    }
    println!();
}

fn main() {
    partitions();
    let scene = cistern();
    let mut grid = scene.grid.clone();
    // A voxel at the foot of each and one under its ceiling.
    let places: [(&str, [[usize; 3]; 2]); 6] = [
        ("reservoir", [[44, 63, 16], [44, 82, 16]]),
        ("passage", [[60, 41, 24], [60, 58, 24]]),
        ("west end", [[8, 41, 16], [8, 58, 16]]),
        ("store", [[100, 41, 16], [100, 58, 16]]),
        ("cave", [[44, 10, 16], [44, 28, 16]]),
        ("lower cave", [[84, 8, 16], [84, 20, 16]]),
    ];
    for (name, ends) in &places {
        for at in ends {
            assert_eq!(grid.get(at.map(|at| at as u32)), 0, "{name} {at:?}");
        }
    }
    let mut seed = 5_u32;
    let mut roll = |limit: u32| {
        seed = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        (seed >> 12) % limit
    };
    for (when, acts) in [("before the shots", 0), ("after three", 3)] {
        for (_, act) in &scene.acts[..acts] {
            let _: &Act = act;
            Scene::perform(&mut grid, act);
        }
        let voxels = read(&grid, Split::Blocks(1));
        println!("## {when}: the height, m, water must stand at to pass, and smoke reach down to");
        print!("{:24}{:>14}", "", "voxels");
        for split in SPLITS {
            print!("{:>14}", format!("{split:?}"));
        }
        println!();
        let spaces = SPLITS.map(|split| read(&grid, split));
        for (from, to) in [(1, 2), (1, 3), (0, 1), (1, 4), (4, 5)] {
            print!("{:24}", format!("{} to {}", places[from].0, places[to].0));
            for space in std::iter::once(&voxels).chain(&spaces) {
                let [water, smoke] = [false, true].map(|smoke| {
                    let end = |room: usize| places[room].1[usize::from(smoke)];
                    passes(space, end(from), end(to), smoke)
                });
                let text = |height: Option<f32>| {
                    height.map_or("shut".into(), |height| format!("{height:.2}"))
                };
                print!("{:>14}", format!("{} {}", text(water), text(smoke)));
            }
            println!();
        }
        // Points in the open, up to six metres apart.
        let open: Vec<[u32; 3]> = (0..grid.cells.len())
            .filter(|&index| grid.cells[index] == 0)
            .map(|index| grid.cell(index))
            .collect();
        let mut pairs = Vec::new();
        while pairs.len() < 20_000 {
            let [a, b] = [(); 2].map(|()| {
                open[roll(open.len() as u32) as usize].map(|at| (at as f32 + 0.5) * VOXEL_METRES)
            });
            let apart = (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>();
            if (1.0..36.0).contains(&apart) {
                pairs.push((a, b, clear(&grid, a, b)));
            }
        }
        let seen = pairs.iter().filter(|(.., clear)| *clear).count();
        println!(
            "in sight: {seen} of {} pairs. Called clear though shut, and shut though clear, in %:",
            pairs.len()
        );
        for (split, space) in SPLITS.iter().zip(&spaces) {
            let joins = joins_of(space);
            let (mut open, mut shut) = (0, 0);
            let start = std::time::Instant::now();
            for &(a, b, clear) in &pairs {
                let says = if *split == Split::Fraction {
                    by_share(space, a, b)
                } else {
                    in_sight(space, &joins, a, b)
                };
                open += usize::from(says && !clear);
                shut += usize::from(!says && clear);
            }
            println!(
                "  {:10} {:6.1} {:6.1}   {:5.2} us a pair",
                format!("{split:?}"),
                100.0 * open as f64 / (pairs.len() - seen) as f64,
                100.0 * shut as f64 / seen as f64,
                start.elapsed().as_secs_f64() * 1e6 / pairs.len() as f64
            );
        }
        println!();
    }
}
