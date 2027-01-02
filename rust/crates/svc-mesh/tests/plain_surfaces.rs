//! Scenes of reconstructed materials, alone and with cubes among them, give
//! the meshes they gave before the two were made apart. The sums are those of
//! the commit before; a change that means to give other meshes writes its own.

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
use core_voxel::VoxelValue;
use std::collections::BTreeSet;
use svc_mesh::{
    mesh_chunk_in_world_with_options, MaterialSurface, MeshPayload, SurfaceCharacter,
    SurfaceMaterials, SurfaceMeshOptions, SurfaceMode, TerrainLayers, VertexPlacement,
};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

const EDGE: i64 = 12;
const SOIL: u16 = 1;
const ROCK: u16 = 2;
const WALL: u16 = 3;
const WATER: u16 = 4;
const TILE: u16 = 5;

/// Hilly soil with rock in it, two walls through it, and a pool.
fn cell([x, y, z]: [i64; 3]) -> Option<(u16, f32)> {
    let hills = [5, 6, 8, 9, 9, 7, 6, 4, 4, 5];
    let top = hills[(x + 2 * z).rem_euclid(10) as usize] + (z * z + x).rem_euclid(7) / 3;
    let density = -0.25 - ((x * 5 + y * 3 + z * 7).rem_euclid(8)) as f32 / 8.0;
    let wall = (x == 7 && z < 15) || (z == 13 && x > 3) || (x == 20 && z == 20);
    let slot = if wall && y < 17 {
        [WALL, TILE][((y / 3 + z / 2) & 1) as usize]
    } else if y < top {
        [SOIL, ROCK][usize::from((x / 3 + y / 2 + z / 5) % 4 == 0)]
    } else if y < 8 && x > 12 {
        WATER
    } else {
        return None;
    };
    Some((slot, density))
}

fn world() -> VoxelWorld {
    let dims = ChunkDims::cubic(EDGE as u32).unwrap();
    let spec = VoxelGridSpec::new(GridId::new(0), 0.125, dims).unwrap();
    let mut world = VoxelWorld::new(spec);
    for index in 0..8_i64 {
        let coord = ChunkCoord::new(index & 1, index >> 1 & 1, index >> 2);
        let mut chunk = VoxelChunk::from_spec(&spec);
        for at in 0..dims.volume() as u32 {
            let edge = EDGE as u32;
            let local = LocalVoxelCoord::new(at % edge, at / edge % edge, at / edge / edge);
            let voxel = spec.chunk_local_to_voxel(coord, local).to_array();
            if let Some((slot, density)) = cell(voxel) {
                chunk.set(local, VoxelValue::solid_raw(slot)).unwrap();
                chunk.set_density(local, density).unwrap();
            }
        }
        world.insert(coord, chunk);
    }
    world
}

fn surface(mode: SurfaceMode, placement: VertexPlacement) -> MaterialSurface {
    let character = SurfaceCharacter {
        placement,
        crease_angle_degrees: 40.0,
        roughness: 0.0,
    };
    MaterialSurface { mode, character }
}

fn add(sum: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *sum = (*sum ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
    }
}

fn sum_of(meshes: &[MeshPayload]) -> u64 {
    let mut sum = 0;
    for mesh in meshes {
        add(
            &mut sum,
            format!(
                "{:?}{:?}{:?}{:?}{:?}",
                mesh.groups, mesh.indices, mesh.triangle_owners, mesh.stats, mesh.layer_palette
            )
            .as_bytes(),
        );
        for stream in [
            &mesh.positions,
            &mesh.normals,
            &mesh.tile_coordinates,
            &mesh.occlusion,
        ] {
            for value in stream {
                // Sines and arctangents end in other bits on another system.
                add(&mut sum, &((value * 16.0).round() as i32).to_le_bytes());
            }
        }
    }
    sum
}

#[test]
fn surfaces_and_cubes_among_them_have_the_meshes_they_had() {
    let (dual, marched) = (SurfaceMode::DualContouring, SurfaceMode::MarchingCubes);
    let (smooth, blocky) = (VertexPlacement::Smooth, VertexPlacement::Blocky);
    let cubes = surface(SurfaceMode::GreedyCubes, smooth);
    let scene = |vertex_occlusion, materials: &[(u16, MaterialSurface)]| SurfaceMeshOptions {
        mode: dual,
        vertex_occlusion,
        non_occluding: BTreeSet::from([WATER]),
        materials: SurfaceMaterials::new(materials.iter().copied()).unwrap(),
        ..SurfaceMeshOptions::default()
    };
    let built = [(WALL, cubes), (TILE, cubes), (WATER, cubes)];
    let soil = [(SOIL, surface(dual, smooth)), (ROCK, surface(dual, blocky))];
    let march = [
        (SOIL, surface(marched, smooth)),
        (ROCK, surface(dual, smooth)),
    ];
    let layered = SurfaceMeshOptions {
        terrain_layers: Some(TerrainLayers::new(vec![SOIL, ROCK, WALL], 2).unwrap()),
        ..scene(0.0, &[soil.as_slice(), &built].concat())
    };
    let scenes = [
        scene(0.4, &[]),
        scene(0.0, &soil),
        scene(0.4, &march),
        scene(0.4, &[soil.as_slice(), &built].concat()),
        scene(0.0, &[march.as_slice(), &built].concat()),
        layered,
    ];
    let world = world();
    let sums = scenes.each_ref().map(|options| {
        let chunks = world.resident_chunks().map(|(coord, _)| coord);
        let meshes: Vec<_> = chunks
            .map(|coord| {
                mesh_chunk_in_world_with_options(&world, coord, options)
                    .unwrap()
                    .unwrap()
            })
            .collect();
        format!("{:016x}", sum_of(&meshes))
    });
    assert_eq!(
        sums,
        [
            "7bb0e469b2f908a9",
            "f39a07c923ff3a4f",
            "ea9e1f7e2735fa3f",
            "aa7bbb391105bcc4",
            "8f401e6009254334",
            "8017bf366fecf3c5"
        ]
    );
}
