//! What a shot into a dual-contoured wall costs, from the density edit to the
//! render frame it publishes (#12177): 32³ chunks of 0.125 m voxels, Sharp
//! placement with a crease, vertex occlusion at 0.42. A shot subtracts a
//! sphere and paints one voxel farther out in one batch, then the projector
//! refreshes once.
//!
//! `cargo run --release -p render-projection --example density_edit_cost`
//! prints one row per case. `wall` is apply plus refresh; `mesh` and
//! `collider` are summed over chunks, which may build in parallel; `bind`
//! gives a dynamics solver the changed scene, apart from `wall`. Before the
//! cases it reports what the scene costs at rest, and a chunk's mesh remade
//! in part against whole.

use std::{collections::BTreeMap, time::Instant};

use core_space::{ChunkCoord, WorldPos, WorldVec};
use engine_spatial::{
    CharacterCapsule, DynamicsSolver, VoxelCollisionScene, VoxelDensityEditService,
};
use render_model::{MeshPayloadSource, RenderDiff, RenderMaterialDescriptor, Transform};
use render_projection::{voxel_material_id, VoxelProjectionInstance, VoxelRenderProjector};
use svc_mesh::{
    mesh_chunk_in_world_with_options, reached_chunks, remesh_chunk_in_world, ChunkMesh, VoxelChange,
};

mod density_shots;
use density_shots::*;

/// Scenes held at once to read one's memory.
const SCENES: usize = 6;
const QUERIES: usize = 4000;

fn payload_bytes(frame: &render_model::RenderFrameDiff) -> (usize, usize) {
    frame
        .ops
        .iter()
        .fold((0, 0), |(bytes, meshes), op| match op {
            RenderDiff::ReplaceMeshPayload { payload, .. } => {
                let MeshPayloadSource::Inline { indices, .. } = &payload.source else {
                    return (bytes, meshes);
                };
                (
                    bytes + payload.layout.vertex_count as usize * VERTEX_BYTES + indices.len() * 4,
                    meshes + 1,
                )
            }
            _ => (bytes, meshes),
        })
}

/// This process's resident memory in MiB, where Linux reports it.
fn resident_mib() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS"))?;
    Some(line.split_whitespace().nth(1)?.parse::<f64>().ok()? / 1024.0)
}

/// What the scene costs while nothing changes: its memory, and the queries
/// asked of its collision.
fn at_rest() {
    let before = resident_mib();
    let scenes: Vec<_> = (0..SCENES).map(|_| scene()).collect();
    if let Some((before, after)) = before.zip(resident_mib()) {
        println!(
            "memory: {:.1} MiB a scene",
            (after - before) / SCENES as f64
        );
    }
    let mut random = Scatter(7);
    let probes: Vec<_> = (0..QUERIES)
        .map(|_| {
            let origin = [54.0, 4.0, 66.0].map(|low| (low + random.next() * 18.0) * VOXEL);
            let direction = [0; 3].map(|_| random.next() * 2.0 - 1.0);
            (origin, direction)
        })
        .collect();
    let mut met = 0;
    let started = Instant::now();
    for (origin, direction) in &probes {
        met += usize::from(scenes[0].raycast(*origin, *direction, 12.0).is_some());
    }
    let rays = started.elapsed();
    let started = Instant::now();
    for (origin, [x, y, z]) in &probes {
        let capsule = CharacterCapsule {
            center: WorldPos::new(origin[0], origin[1], origin[2]),
            half_height: 0.5,
            radius: 0.3,
        };
        let hit = scenes[0].cast_character_capsule(
            capsule,
            WorldVec::new(x * 0.2, y * 0.2, z * 0.2),
            0.02,
        );
        met += usize::from(hit.is_ok_and(|hit| hit.is_some()));
    }
    let sweeps = started.elapsed();
    let started = Instant::now();
    for (origin, _) in &probes {
        let hit = scenes[0].character_capsule_overlap(CharacterCapsule {
            center: WorldPos::new(origin[0], origin[1], origin[2]),
            half_height: 0.5,
            radius: 0.3,
        });
        met += usize::from(hit.is_ok_and(|hit| hit.is_some()));
    }
    let overlaps = started.elapsed();
    let each = |time: std::time::Duration| time.as_secs_f64() * 1e6 / QUERIES as f64;
    println!(
        "at rest: a ray {:.2} us, a character sweep {:.2} us, its overlap {:.2} us ({met} met)",
        each(rays),
        each(sweeps),
        each(overlaps)
    );
}

/// How meshing the part of a chunk a sphere reaches compares with meshing it
/// whole, as the sphere grows to reach all of it; `reach` finds what it
/// reaches of every chunk, whichever way they are meshed.
fn part_and_whole() {
    let before = scene();
    let coord = ChunkCoord::new(1, 0, 2);
    let options = before.mesh_options().clone();
    let grid = before.voxel_world().grid();
    let origin = grid.chunk_origin_voxel(coord).to_array();
    let mesh = |scene: &VoxelCollisionScene| {
        mesh_chunk_in_world_with_options(scene.voxel_world(), coord, &options)
            .expect("the chunk is resident")
            .expect("the chunk meshes")
    };
    let old = mesh(&before);
    let owners: Vec<u32> = old
        .triangle_owners
        .iter()
        .map(|owner| {
            let [x, y, z] = [0, 1, 2].map(|axis| (owner[axis] - origin[axis]) as u32);
            (z * CHUNK + y) * CHUNK + x
        })
        .collect();
    println!("a chunk's mesh in part and whole:");
    println!(
        "{:>7} {:>8} {:>8} {:>8} {:>8} {:>8}",
        "radius", "changed", "reached", "reach ms", "part ms", "whole ms"
    );
    for radius in [1.0, 2.0, 4.0, 8.0, 10.0, 12.0, 14.0, 16.0, 24.0] {
        let mut after = before.clone();
        VoxelDensityEditService::apply(&mut after, &shot([52.0, 14.0, 80.0], radius))
            .expect("the edit applies");
        let mut changes = Vec::new();
        for (chunk, now) in after.voxel_world().resident_chunks() {
            let then = before.voxel_world().get(chunk).expect("resident before");
            for (local, value) in now.iter() {
                let old = then.get(local).expect("in the chunk");
                let change = if old.is_empty() != value.is_empty() {
                    VoxelChange::Solidity
                } else if old != value {
                    VoxelChange::Material
                } else if then.density(local) != now.density(local) {
                    VoxelChange::Density
                } else {
                    continue;
                };
                changes.push((grid.chunk_local_to_voxel(chunk, local), change));
            }
        }
        let part = ChunkMesh {
            positions: &old.positions,
            normals: &old.normals,
            tile_coordinates: &old.tile_coordinates,
            layer_weights: &old.layer_weights,
            layer_palette: &old.layer_palette,
            occlusion: &old.occlusion,
            indices: &old.indices,
            groups: &old.groups,
            triangle_owners: &owners,
            triangle_sources: &old.triangle_sources,
            multi_loop_cells: &old.multi_loop_cells,
        };
        let mut reached = 0;
        let (mut reaches, mut parts, mut wholes) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..15 {
            let started = Instant::now();
            let reach = reached_chunks(&grid, &options, changes.iter().copied());
            reaches.push(started.elapsed().as_secs_f64() * 1e3);
            reached = reach[&coord].box_voxels() * 100 / (CHUNK as usize).pow(3);
            let started = Instant::now();
            let remeshed =
                remesh_chunk_in_world(after.voxel_world(), coord, &options, &part, &reach[&coord]);
            // A chunk reached from side to side is meshed whole instead.
            if remeshed.is_some() {
                parts.push(started.elapsed().as_secs_f64() * 1e3);
            }
            let started = Instant::now();
            mesh(&after);
            wholes.push(started.elapsed().as_secs_f64() * 1e3);
        }
        let median = |mut times: Vec<f64>| {
            times.sort_unstable_by(f64::total_cmp);
            times.get(times.len() / 2).copied().unwrap_or(f64::NAN)
        };
        println!(
            "{radius:>7} {:>8} {reached:>7}% {:>8.2} {:>8.2} {:>8.2}",
            changes.len(),
            median(reaches),
            median(parts),
            median(wholes)
        );
    }
}

fn main() {
    at_rest();
    part_and_whole();
    let materials: BTreeMap<u16, RenderMaterialDescriptor> = MATERIALS
        .into_iter()
        .map(|slot| {
            (
                slot,
                RenderMaterialDescriptor::plain(voxel_material_id(slot)),
            )
        })
        .collect();
    let project = |projector: &mut VoxelRenderProjector, scene: &VoxelCollisionScene| {
        projector.project(
            &[VoxelProjectionInstance {
                instance_id: "world".to_owned(),
                asset_id: "voxel-object/world".to_owned(),
                transform: Transform::IDENTITY,
                scene,
            }],
            &materials,
        )
    };
    let base = scene();
    let triangles: usize = base
        .mesh_chunks()
        .map(|chunk| chunk.indices.len() / 3)
        .sum();
    println!(
        "scene: {} chunks, {triangles} triangles, {} voxels",
        base.mesh_chunks().len(),
        base.solid_voxel_count()
    );
    println!(
        "{:<20} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>6} {:>6} {:>8}",
        "case",
        "wall50",
        "wall95",
        "apply50",
        "apply95",
        "mesh50",
        "coll50",
        "proj50",
        "bind50",
        "chunks",
        "changed",
        "KiB"
    );
    for case in cases() {
        let mut start = base.clone();
        for batch in &case.before {
            VoxelDensityEditService::apply(&mut start, batch).expect("setup");
        }
        let mut samples = Samples::default();
        let mut current = start.clone();
        let mut projector = VoxelRenderProjector::new();
        project(&mut projector, &current);
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        current.bind_dynamics_environment(&mut solver);
        for batch in &case.batches {
            if case.fresh {
                current = start.clone();
                projector = VoxelRenderProjector::new();
                project(&mut projector, &current);
                current.bind_dynamics_environment(&mut solver);
            }
            let started = Instant::now();
            let Ok(receipt) = VoxelDensityEditService::apply(&mut current, batch) else {
                continue;
            };
            let applied = started.elapsed().as_secs_f64() * 1e3;
            let refresh = Instant::now();
            let result = project(&mut projector, &current);
            let refreshed = refresh.elapsed().as_secs_f64() * 1e3;
            let bind = Instant::now();
            current.bind_dynamics_environment(&mut solver);
            samples.add("bind", bind.elapsed().as_secs_f64() * 1e3);
            let update = current.mesh_update();
            let (bytes, _) = payload_bytes(&result.frame);
            samples.add("wall", applied + refreshed);
            samples.add("apply", applied);
            samples.add("mesh", update.mesh_microseconds as f64 / 1e3);
            samples.add("collider", update.collider_microseconds as f64 / 1e3);
            samples.add("project", refreshed);
            samples.add("chunks", receipt.rebuilt_mesh_chunks as f64);
            samples.add("changed", receipt.changed_voxels as f64);
            samples.add("bytes", bytes as f64 / 1024.0);
        }
        println!(
            "{:<20} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>7.2} {:>6} {:>6} {:>8.0}",
            case.name,
            samples.at("wall", 0.5),
            samples.at("wall", 0.95),
            samples.at("apply", 0.5),
            samples.at("apply", 0.95),
            samples.at("mesh", 0.5),
            samples.at("collider", 0.5),
            samples.at("project", 0.5),
            samples.at("bind", 0.5),
            samples.at("chunks", 0.5),
            samples.at("changed", 0.5),
            samples.at("bytes", 0.5),
        );
    }
}
