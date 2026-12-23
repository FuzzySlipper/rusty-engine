//! What rapid fire on a voxel body costs before physics and drawing read it.
//!
//! `cargo run --release -p svc-volume --example body_edit_cost`
//!
//! Each row fires batches of small spheres at fresh copies of one body until it
//! has taken `SHOTS` batches, and times each batch three ways over the same
//! hits: cutting alone, cutting with the connectivity search, and the search
//! made to visit the whole body every time.

use std::time::Instant;

use core_space::{ChunkDims, LocalVoxelCoord, LocalVoxelRegion};
use core_voxel::VoxelValue;
use svc_volume::{
    VoxelBodies, VoxelBody, VoxelBodyBatch, VoxelBrush, VoxelBrushShape, VoxelPieces,
};

const CELL_SIZE: f64 = 0.125;
const SHOTS: u32 = 400;
/// Batches one copy takes before the next: enough to riddle it, not to clear it.
const SHOTS_PER_BODY: u32 = 40;
const RUNS: usize = 3;

struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
        (self.0 >> 33) as f64 / (1u64 << 31) as f64
    }
}

fn block(dims: [u32; 3]) -> VoxelBody {
    let dims = ChunkDims::new(dims[0], dims[1], dims[2]).unwrap();
    let values = vec![VoxelValue::solid_raw(1); dims.volume() as usize];
    let feet = LocalVoxelRegion::new(
        LocalVoxelCoord::new(0, 0, 0),
        LocalVoxelCoord::new(dims.x(), 1, dims.z()),
    );
    VoxelBody::new(dims, CELL_SIZE, &values)
        .unwrap()
        .with_support(feet.iter())
}

#[derive(Clone, Copy, PartialEq)]
enum Search {
    None,
    Local,
    Whole,
}

/// Microseconds each batch took, and the pieces that came loose.
fn fire(body: &VoxelBody, hits: usize, radius: f64, search: Search) -> (Vec<f64>, usize) {
    let mut rng = Rng(7);
    let mut times = Vec::new();
    let mut loose = 0;
    while times.len() < SHOTS as usize {
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(body.clone());
        for shot in 0..SHOTS_PER_BODY {
            // Hits land on the +Z face, close together as one burst does.
            let dims = body.dims().to_array().map(f64::from);
            let at = [rng.unit() * dims[0], rng.unit() * dims[1], dims[2]];
            let brushes: Vec<_> = (0..hits)
                .map(|_| {
                    let spread = |rng: &mut Rng| (rng.unit() - 0.5) * radius * 4.0;
                    let center = [
                        at[0] + spread(&mut rng),
                        at[1] + spread(&mut rng),
                        at[2] - rng.unit() * dims[2],
                    ];
                    VoxelBrush {
                        center: center.map(|at| at * CELL_SIZE),
                        shape: VoxelBrushShape::Sphere {
                            radius: radius * CELL_SIZE,
                        },
                        power: Some(0.0),
                        scorch: None,
                    }
                })
                .collect();
            if search == Search::Whole {
                // A batch that keeps its pieces leaves their number unknown, so
                // the next has to count them. One cell of the far face does.
                let cell = [shot % body.dims().x(), shot / body.dims().x(), 0];
                let pick = [VoxelBrush {
                    center: cell.map(|at| (f64::from(at) + 0.5) * CELL_SIZE),
                    shape: VoxelBrushShape::Sphere {
                        radius: 0.1 * CELL_SIZE,
                    },
                    power: Some(0.0),
                    scorch: None,
                }];
                bodies.edit(
                    id,
                    &VoxelBodyBatch {
                        brushes: &pick,
                        ..Default::default()
                    },
                );
            }
            let batch = VoxelBodyBatch {
                brushes: &brushes,
                pieces: match search {
                    Search::None => VoxelPieces::Keep,
                    _ => VoxelPieces::Split { rubble_below: 8 },
                },
                ..Default::default()
            };
            let started = Instant::now();
            let edit = bodies.edit(id, &batch);
            times.push(started.elapsed().as_secs_f64() * 1e6);
            loose += edit.map_or(0, |edit| edit.children.len() + edit.rubble.len());
        }
    }
    (times, loose)
}

fn main() {
    println!("us per batch, median / p95 / worst; the best of {RUNS} runs at each batch");
    for (name, dims) in [
        ("pillar 10x24x10", [10, 24, 10]),
        ("wall 64x32x8", [64, 32, 8]),
        ("block 64x64x64", [64, 64, 64]),
        ("block 128x128x128", [128, 128, 128]),
    ] {
        let body = block(dims);
        for (hits, radius) in [(1, 2.5), (8, 2.5), (1, 8.0)] {
            print!(
                "{name}, {} cells, {hits} x r{radius}:",
                body.state().solid_count
            );
            for (label, search) in [
                ("cut", Search::None),
                ("cut+split", Search::Local),
                ("whole search", Search::Whole),
            ] {
                let (mut best, mut loose) = fire(&body, hits, radius, search);
                for _ in 1..RUNS {
                    let (times, again) = fire(&body, hits, radius, search);
                    loose = again;
                    for (best, time) in best.iter_mut().zip(times) {
                        *best = best.min(time);
                    }
                }
                best.sort_by(f64::total_cmp);
                let at = |part: f64| best[((best.len() - 1) as f64 * part) as usize];
                print!(
                    "  {label} {:.1}/{:.1}/{:.1} ({loose} loose)",
                    at(0.5),
                    at(0.95),
                    at(1.0)
                );
            }
            println!();
        }
    }
}
