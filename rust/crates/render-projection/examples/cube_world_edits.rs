//! What an ordinary cube world's edits and residency cost, from the voxels
//! written to the frame operations a renderer reads: the same world in 16³
//! and 32³ chunks, with vertex occlusion off and on.
//!
//! Run with:
//! `cargo run --release -p render-projection --example cube_world_edits`
//!
//! The world is 128 × 64 × 128 cells of layered rock with rooms and
//! corridors carved through it, blocks in several states and a see-through
//! pool. Edits are a cell or a 2.5-cell ball cleared well inside a chunk,
//! and a ball where eight chunks meet; each is one transaction and one
//! projection. Residency admits the world in slices, then drops and admits
//! single chunks again. Timings are observations, not gates.

use std::collections::BTreeMap;
use std::time::Instant;

use engine_spatial::{
    SurfaceMeshOptions, VoxelChunkIdentity, VoxelChunkPayload, VoxelChunkResidencyOperation,
    VoxelChunkResidencyService, VoxelCollisionScene, VoxelEdit, VoxelEditService,
};
use render_model::{MeshPayloadSource, RenderDiff, RenderMaterialDescriptor, Transform};
use render_projection::{VoxelProjectionInstance, VoxelRenderProjector};

const WORLD: [i64; 3] = [128, 64, 128];
const WATER: u16 = 5;
const SAMPLES: usize = 60;
/// Chunks a residency transaction admits.
const SLICE: usize = 8;

fn main() {
    println!(
        "{:<34} {:>9} {:>9} {:>9} {:>9} {:>9} {:>7} {:>9}",
        "", "wall p50", "wall p95", "mesh", "collider", "project", "chunks", "KB"
    );
    for chunk in [16, 32] {
        for occlusion in [0.0, 0.42] {
            let case = format!("{chunk}³{}", if occlusion > 0.0 { " occluded" } else { "" });
            let mut bench = Bench::new(chunk, occlusion);
            let slices = bench.admit_world();
            report(&format!("{case} admit {SLICE}"), slices);
            let edits: [(&str, Vec<Vec<VoxelEdit>>); 3] = [
                ("cell inside", bench.places(0.0, false)),
                ("ball inside", bench.places(2.5, false)),
                ("ball at a corner", bench.places(2.5, true)),
            ];
            for (name, edits) in edits {
                let samples = edits.iter().filter_map(|edits| bench.edit(edits)).collect();
                report(&format!("{case} {name}"), samples);
            }
            let samples = bench.readmit();
            report(&format!("{case} readmit 1"), samples);
        }
    }
}

/// Microseconds and counts of one transaction and its projection.
struct Sample {
    wall: u64,
    mesh: u64,
    collider: u64,
    project: u64,
    chunks: usize,
    bytes: usize,
}

struct Bench {
    chunk: i64,
    scene: VoxelCollisionScene,
    projector: VoxelRenderProjector,
    materials: BTreeMap<u16, RenderMaterialDescriptor>,
}

impl Bench {
    fn new(chunk: i64, occlusion: f32) -> Self {
        let options = SurfaceMeshOptions {
            vertex_occlusion: occlusion,
            non_occluding: [WATER].into(),
            ..SurfaceMeshOptions::default()
        };
        Self {
            chunk,
            scene: VoxelCollisionScene::from_solid_voxels_with_mesh_options(
                1.0,
                chunk as u32,
                std::iter::empty(),
                options,
            )
            .unwrap(),
            projector: VoxelRenderProjector::new(),
            materials: (1..=WATER)
                .map(|slot| {
                    let id = format!("voxel-material/{slot}");
                    (slot, RenderMaterialDescriptor::plain(&id))
                })
                .collect(),
        }
    }

    fn sample(&mut self, change: impl FnOnce(&mut VoxelCollisionScene)) -> Sample {
        let started = Instant::now();
        change(&mut self.scene);
        let changed = started.elapsed();
        let frame = self
            .projector
            .project(
                &[VoxelProjectionInstance {
                    instance_id: "world".to_owned(),
                    asset_id: "world".to_owned(),
                    transform: Transform::IDENTITY,
                    scene: &self.scene,
                }],
                &self.materials,
            )
            .frame;
        let wall = started.elapsed();
        let update = self.scene.mesh_update();
        Sample {
            wall: wall.as_micros() as u64,
            mesh: update.mesh_microseconds,
            collider: update.collider_microseconds,
            project: (wall - changed).as_micros() as u64,
            chunks: update.rebuilt_chunks,
            bytes: frame.ops.iter().map(payload_bytes).sum(),
        }
    }

    fn admit(&self, at: [i64; 3]) -> VoxelChunkResidencyOperation {
        let edge = self.chunk;
        let cells = move || {
            (0..edge * edge * edge).map(move |index| {
                let local = [index % edge, index / edge % edge, index / (edge * edge)];
                std::array::from_fn(|axis| at[axis] * edge + local[axis])
            })
        };
        let (slots, states): (Vec<u16>, Vec<u16>) = cells().map(cell).unzip();
        let mut payload = VoxelChunkPayload::new([edge as u32; 3], slots);
        payload.states = states;
        VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::new(at[0], at[1], at[2]),
            payload,
        }
    }

    fn admit_world(&mut self) -> Vec<Sample> {
        let count = WORLD.map(|edge| edge / self.chunk);
        let chunks: Vec<_> = (0..count.iter().product::<i64>())
            .map(|index| {
                [
                    index % count[0],
                    index / count[0] % count[1],
                    index / (count[0] * count[1]),
                ]
            })
            .collect();
        chunks
            .chunks(SLICE)
            .map(|slice| {
                let operations: Vec<_> = slice.iter().map(|at| self.admit(*at)).collect();
                self.sample(|scene| {
                    VoxelChunkResidencyService::apply(scene, &operations).unwrap();
                })
            })
            .collect()
    }

    /// Single chunks dropped and admitted again, their admissions timed.
    fn readmit(&mut self) -> Vec<Sample> {
        let mut random = Random(11);
        (0..SAMPLES)
            .map(|_| {
                let at = WORLD.map(|edge| random.below(edge / self.chunk));
                let evict = VoxelChunkResidencyOperation::Evict {
                    chunk: VoxelChunkIdentity::new(at[0], at[1], at[2]),
                };
                self.sample(|scene| {
                    VoxelChunkResidencyService::apply(scene, &[evict]).unwrap();
                });
                let admit = self.admit(at);
                self.sample(|scene| {
                    VoxelChunkResidencyService::apply(scene, &[admit]).unwrap();
                })
            })
            .collect()
    }

    /// Where the edits fall: on a surface well inside a chunk, or where
    /// eight chunks meet. The same places for every build.
    fn places(&self, radius: f64, at_corner: bool) -> Vec<Vec<VoxelEdit>> {
        let mut random = Random(if at_corner { 5 } else { 3 });
        let mut places = Vec::new();
        while places.len() < SAMPLES {
            let center: [i64; 3] = if at_corner {
                WORLD.map(|edge| self.chunk * (1 + random.below(edge / self.chunk - 1)))
            } else {
                WORLD.map(|edge| random.below(edge))
            };
            let inside = center
                .iter()
                .all(|value| (5..self.chunk - 5).contains(&(value % self.chunk)));
            let surface = cell(center).0 != 0 && cell([center[0], center[1] + 1, center[2]]).0 == 0;
            if !at_corner && !(inside && surface) {
                continue;
            }
            let reach = radius.ceil() as i64;
            let ball = (-reach..=reach).flat_map(|z| {
                (-reach..=reach).flat_map(move |y| (-reach..=reach).map(move |x| [x, y, z]))
            });
            places.push(
                ball.filter(|offset| {
                    offset.iter().map(|value| value * value).sum::<i64>() as f64 <= radius * radius
                })
                .map(|offset| VoxelEdit::Clear {
                    address: std::array::from_fn(|axis| center[axis] + offset[axis]),
                })
                .collect(),
            );
        }
        places
    }

    /// `None` for an edit that changes nothing.
    fn edit(&mut self, edits: &[VoxelEdit]) -> Option<Sample> {
        let mut applied = false;
        let sample = self.sample(|scene| applied = VoxelEditService::apply(scene, edits).is_ok());
        applied.then_some(sample)
    }
}

/// The world's material slot and state at a voxel.
fn cell([x, y, z]: [i64; 3]) -> (u16, u16) {
    let [fx, fy, fz] = [x as f64, y as f64, z as f64];
    let ground = 52.0 + (fx * 0.11).sin() * 5.0 + (fz * 0.07).cos() * 4.0;
    let corridor = (fz - 40.0 - (fx * 0.05).sin() * 12.0).abs() < 4.0 && (fy - 30.0).abs() < 4.0
        || (fx - 80.0).abs() < 3.0 && (fy - 31.0).abs() < 5.0;
    let room = [[30.0, 32.0, 90.0], [96.0, 28.0, 40.0], [64.0, 34.0, 64.0]]
        .iter()
        .any(|room| {
            (fx - room[0]).abs() < 13.0 && (fy - room[1]).abs() < 9.0 && (fz - room[2]).abs() < 11.0
        });
    if fy >= ground {
        return (0, 0);
    }
    if corridor || room {
        // The rooms' floors are flooded two cells deep.
        return if room && y < 26 { (WATER, 0) } else { (0, 0) };
    }
    if x % 9 == 0 && z % 7 == 0 {
        return (4, ((x / 9 + y) % 4) as u16);
    }
    (1 + ((y + (fx * 0.2).sin() as i64) / 5 % 3) as u16, 0)
}

fn payload_bytes(op: &RenderDiff) -> usize {
    let RenderDiff::ReplaceMeshPayload { payload, .. } = op else {
        return 0;
    };
    let MeshPayloadSource::Inline { indices, .. } = &payload.source else {
        return 0;
    };
    // As the renderer uploads it: 12 floats a vertex, and the indices.
    payload.layout.vertex_count as usize * 48 + indices.len() * 4
}

fn report(name: &str, mut samples: Vec<Sample>) {
    let at = |values: &mut Vec<u64>, share: usize| {
        values.sort_unstable();
        values[(values.len() * share / 100).min(values.len() - 1)]
    };
    let mut column = |pick: fn(&Sample) -> u64, share| {
        at(
            &mut samples.iter_mut().map(|sample| pick(sample)).collect(),
            share,
        )
    };
    println!(
        "{name:<34} {:>9} {:>9} {:>9} {:>9} {:>9} {:>7} {:>9.1}",
        column(|sample| sample.wall, 50),
        column(|sample| sample.wall, 95),
        column(|sample| sample.mesh, 50),
        column(|sample| sample.collider, 50),
        column(|sample| sample.project, 50),
        column(|sample| sample.chunks as u64, 50),
        column(|sample| sample.bytes as u64, 50) as f64 / 1024.0,
    );
}

/// A repeatable sequence of numbers.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: i64) -> i64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as i64 % limit
    }
}
