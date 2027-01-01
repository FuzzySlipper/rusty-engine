//! Whole cubes give the faces they gave before some cells could be cut, byte
//! for byte. The sums are those of the commit before; a change that means to
//! give cubes other faces writes its own here.

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, LocalVoxelRegion, VoxelGridSpec};
use core_voxel::{VoxelState, VoxelValue};
use std::{collections::BTreeSet, sync::Arc};
use svc_mesh::{
    mesh_chunk_in_world_with_options, mesh_cube_region, mesh_relief_region, CubeFaces, CubeRelief,
    Reliefs, SurfaceMeshOptions,
};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

const EDGE: u32 = 24;

fn noise(at: [i64; 3], seed: u64) -> u64 {
    let mut hash = seed ^ 0x9e37_79b9_7f4a_7c15;
    for value in at {
        hash = (hash ^ value as u64).wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^= hash >> 32;
    }
    hash
}

/// A floor and walls with numbered murals and turned tiles, and loose cubes
/// over them. The variants are all that a game and its pictures have.
fn cell([x, y, z]: [i64; 3], seed: u64) -> VoxelValue {
    let random = noise([x, y, z], seed);
    let (slot, variant, turns) = match y {
        _ if y < 5 => (1 + (x / 5 + z / 3).rem_euclid(3), 0, (x / 2 + z) & 3),
        _ if x.rem_euclid(9) < 2 => (4, 1 + (z * 131 + y / 3 * 17).rem_euclid(2047), 0),
        _ if z.rem_euclid(11) == 0 => (5, 4096 + (x * 97 + y).rem_euclid(4096), y & 3),
        _ if random % 10 < 3 => (
            1 + (random >> 8) as i64 % 7,
            (random >> 16) as i64 % 2048,
            (random >> 40) as i64 & 3,
        ),
        _ => return VoxelValue::EMPTY,
    };
    let state = VoxelState::from_raw((variant << 2 | turns) as u16).expect("fifteen bits");
    VoxelValue::solid_raw(slot as u16).with_state(state)
}

fn add(sum: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *sum = (*sum ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
    }
}

fn add_faces(sum: &mut u64, mesh: &CubeFaces) {
    add(sum, format!("{:?}{:?}", mesh.shape, mesh.bounds).as_bytes());
    for group in &mesh.groups {
        add(sum, format!("{group:?}").as_bytes());
    }
    for word in mesh.faces.iter().flatten() {
        add(sum, &word.to_le_bytes());
    }
}

#[test]
fn whole_cubes_have_the_faces_they_had() {
    let dims = ChunkDims::new(EDGE, EDGE, EDGE).unwrap();
    let whole = LocalVoxelRegion::new(
        LocalVoxelCoord::new(0, 0, 0),
        LocalVoxelCoord::new(EDGE, EDGE, EDGE),
    );
    let slats = Arc::new(CubeRelief::new(3, vec![true, true, false], 0, 0.1).unwrap());
    let reliefs = Reliefs::of([(1, slats.clone()), (4, slats)]);
    let (mut cubes, mut relief, mut chunks) = (0, 0, 0);
    for seed in 0..6 {
        let options = SurfaceMeshOptions {
            vertex_occlusion: if seed % 2 == 0 { 0.0 } else { 0.5 },
            non_occluding: if seed % 3 == 0 {
                BTreeSet::from([3, 6])
            } else {
                BTreeSet::new()
            },
            ..SurfaceMeshOptions::default()
        };
        let spec = VoxelGridSpec::new(GridId::new(0), 0.125, dims).unwrap();
        let mut world = VoxelWorld::new(spec);
        for index in 0..8_i64 {
            let coord = ChunkCoord::new(index & 1, index >> 1 & 1, index >> 2);
            let values = (0..dims.volume() as u32).map(|at| {
                let local = [at % EDGE, at / EDGE % EDGE, at / EDGE / EDGE];
                let [x, y, z] = local;
                let at = spec.chunk_local_to_voxel(coord, LocalVoxelCoord::new(x, y, z));
                cell(at.to_array(), seed)
            });
            let chunk = VoxelChunk::from_cells(GridId::new(0), dims, values).unwrap();
            world.insert(coord, chunk);
        }
        let cells = world.get(ChunkCoord::ORIGIN).unwrap();
        let mesh = mesh_cube_region(cells, whole, 0.125, &options);
        add_faces(&mut cubes, &mesh.unwrap().unwrap());
        let mesh = mesh_relief_region(cells, whole, 0.125, [0; 3], &reliefs, &options);
        add_faces(&mut relief, &mesh.unwrap().unwrap());
        let mesh = mesh_chunk_in_world_with_options(&world, ChunkCoord::ORIGIN, &options)
            .unwrap()
            .unwrap();
        add(
            &mut chunks,
            format!("{:?}{:?}", mesh.groups, mesh.indices).as_bytes(),
        );
        for stream in [
            &mesh.positions,
            &mesh.normals,
            &mesh.tile_coordinates,
            &mesh.occlusion,
        ] {
            for value in stream {
                add(&mut chunks, &value.to_bits().to_le_bytes());
            }
        }
    }
    let sums = format!("{cubes:016x} {relief:016x} {chunks:016x}");
    assert_eq!(sums, "9409673d0fd123b3 16f6ca31e426fd0f 06ebc2d556b23ad4");
}
