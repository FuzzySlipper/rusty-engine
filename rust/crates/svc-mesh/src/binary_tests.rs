use std::collections::BTreeSet;

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
use core_voxel::{VoxelMaterialId, VoxelState, VoxelValue};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

use crate::{
    mesh_chunk_in_world_with_options, mesh_greedy_chunk_by_cell, MeshPayload, Neighbourhood,
    SurfaceMeshOptions,
};

const WATER: u16 = 7;
const GLASS: u16 = 8;

fn solid(slot: u16, state: u16) -> VoxelValue {
    VoxelValue::solid(VoxelMaterialId::new(slot)).with_state(VoxelState::from_raw(state).unwrap())
}

/// The chunks within one of the origin chunk, from absolute voxels.
fn world(dims: [u32; 3], cell: impl Fn([i64; 3]) -> VoxelValue) -> VoxelWorld {
    let dims = ChunkDims::new(dims[0], dims[1], dims[2]).unwrap();
    let spec = VoxelGridSpec::new(GridId::new(0), 0.125, dims).unwrap();
    let mut world = VoxelWorld::new(spec);
    for index in 0..27_i64 {
        let coord = ChunkCoord::new(index % 3 - 1, index / 3 % 3 - 1, index / 9 - 1);
        let mut chunk = VoxelChunk::from_spec(&spec);
        let [width, height, depth] = dims.to_array();
        for z in 0..depth {
            for y in 0..height {
                for x in 0..width {
                    let local = LocalVoxelCoord::new(x, y, z);
                    let at = spec.chunk_local_to_voxel(coord, local).to_array();
                    chunk.set(local, cell(at)).unwrap();
                }
            }
        }
        if !chunk.is_empty() {
            world.insert(coord, chunk);
        }
    }
    world
}

fn by_cell(world: &VoxelWorld, options: &SurfaceMeshOptions) -> MeshPayload {
    let (spec, coord) = (world.grid(), ChunkCoord::ORIGIN);
    let around = Neighbourhood::around(world, &spec, coord);
    let chunk = world.get(coord).unwrap();
    mesh_greedy_chunk_by_cell(world, &spec, coord, chunk, &around, options).unwrap()
}

/// The origin chunk's payload is the one made cell by cell, with vertex
/// occlusion and without, and with water and glass see-through and not.
fn matches_reference(name: &str, world: &VoxelWorld) {
    for vertex_occlusion in [0.0, 0.42] {
        for non_occluding in [BTreeSet::new(), BTreeSet::from([WATER, GLASS])] {
            let options = SurfaceMeshOptions {
                vertex_occlusion,
                non_occluding,
                ..SurfaceMeshOptions::default()
            };
            let reference = by_cell(world, &options);
            let mesh = mesh_chunk_in_world_with_options(world, ChunkCoord::ORIGIN, &options)
                .unwrap()
                .unwrap();
            // Field by field, for a failure that can be read.
            let case = format!("{name}, occlusion {vertex_occlusion}, {options:?}");
            assert_eq!(mesh.stats, reference.stats, "{case}");
            assert_eq!(mesh.groups, reference.groups, "{case}");
            assert!(mesh == reference, "{case}: the streams differ");
        }
    }
}

/// A repeatable value for a voxel.
fn noise(at: [i64; 3], seed: u64) -> u64 {
    let mut hash = seed ^ 0x9e37_79b9_7f4a_7c15;
    for value in at {
        hash = (hash ^ value as u64).wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^= hash >> 32;
    }
    hash
}

/// The chunk sizes in use, and the longest rows along each axis.
const SIZES: [[u32; 3]; 5] = [[16; 3], [32; 3], [62, 3, 9], [7, 62, 4], [5, 8, 62]];

#[test]
fn a_solid_block_and_a_checkerboard_match() {
    for dims in SIZES {
        matches_reference("solid world", &world(dims, |_| solid(1, 0)));
        matches_reference(
            "lone solid chunk",
            &world(dims, |at| {
                let within = (0..3).all(|axis| (0..i64::from(dims[axis])).contains(&at[axis]));
                if within {
                    solid(1, 0)
                } else {
                    VoxelValue::EMPTY
                }
            }),
        );
        matches_reference(
            "checkerboard",
            &world(dims, |at| {
                if at.iter().sum::<i64>() % 2 == 0 {
                    solid(3, 0)
                } else {
                    VoxelValue::EMPTY
                }
            }),
        );
    }
}

#[test]
fn mixed_orientations_and_variants_match() {
    for dims in SIZES {
        matches_reference(
            "states in bands",
            &world(dims, |[x, y, z]| {
                if y > 9 + (x + z) % 3 {
                    VoxelValue::EMPTY
                } else {
                    solid(
                        2 + (z.rem_euclid(9) / 5) as u16,
                        x.rem_euclid(13) as u16 / 2,
                    )
                }
            }),
        );
    }
}

#[test]
fn a_carved_room_matches() {
    for dims in SIZES {
        matches_reference(
            "carved room",
            &world(dims, |[x, y, z]| {
                let within = |point: [f64; 3], radius: f64| {
                    let offset = [x as f64 + 0.5, y as f64 + 0.5, z as f64 + 0.5];
                    (0..3)
                        .map(|axis| (offset[axis] - point[axis]).powi(2))
                        .sum::<f64>()
                        <= radius * radius
                };
                let carved = (3..13).contains(&x) && (2..11).contains(&y) && z > 1
                    || within([14.0, 9.0, 6.0], 6.5)
                    || within([-1.0, 15.0, 15.0], 5.0);
                if carved {
                    VoxelValue::EMPTY
                } else if y < 2 {
                    solid(4, 0)
                } else {
                    solid(5, 0)
                }
            }),
        );
    }
}

/// Unlike materials meeting inside a chunk and across its edges, see-through
/// ones among them in several states.
#[test]
fn a_boundary_between_unlike_materials_matches() {
    for dims in SIZES {
        matches_reference(
            "lake bed",
            &world(dims, |[x, y, z]| {
                let bed = 4 + (x / 5 + z / 7).rem_euclid(3);
                match y {
                    _ if y < bed => solid(1 + (x < 6) as u16, 0),
                    _ if y > 12 => VoxelValue::EMPTY,
                    _ if x.rem_euclid(11) == 3 => solid(GLASS, 0),
                    _ => solid(WATER, (z.rem_euclid(6) / 3 + y % 2) as u16),
                }
            }),
        );
    }
}

/// Every kind of neighbour at every place, from a few kinds to one a cell.
#[test]
fn noise_matches() {
    for (seed, dims) in SIZES.into_iter().enumerate() {
        for (fill, kinds) in [(8, 1), (50, 3), (50, 12), (92, 9), (70, 40_000)] {
            matches_reference(
                &format!("noise {fill}% of {kinds} kinds"),
                &world(dims, |at| {
                    let value = noise(at, seed as u64);
                    if value % 100 >= fill {
                        return VoxelValue::EMPTY;
                    }
                    let kind = (value >> 32) % kinds;
                    solid(
                        (kind / 3 + 1) as u16 % 11,
                        (kind % 3 + kind / 33 * 4) as u16,
                    )
                }),
            );
        }
    }
}

/// A chunk whose rows do not fit a word is meshed cell by cell.
#[test]
fn a_chunk_wider_than_a_word_still_meshes() {
    let world = world([64, 4, 4], |_| solid(1, 0));
    matches_reference("wide", &world);
}
