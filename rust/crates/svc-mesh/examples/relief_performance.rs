//! How long a chunk with relief takes to mesh, beside the chunk without: a
//! hall's corner of plates, beams and rubble, 32 cubes along an edge; and
//! what loose pieces with relief take.
//!
//! `cargo run --release -p svc-mesh --example relief_performance`

use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, LocalVoxelRegion, VoxelGridSpec};
use core_voxel::VoxelValue;
use svc_mesh::{
    mesh_relief_chunk, mesh_relief_region, mesh_voxel_chunk, relief_cells, CubeRelief, Reliefs,
    SurfaceMeshOptions,
};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

const EDGE: i64 = 32;
const ROUNDS: u32 = 200;

fn stuff([x, y, z]: [i64; 3]) -> Option<u16> {
    let wall = z < 4 || x < 4;
    let beam = y.rem_euclid(24) < 4 && z < 10;
    let floor = y < 3;
    let rubble = y < 9 && (x * 7 + y * 13 + z * 5).rem_euclid(11) == 0;
    let shot = (x - 20).pow(2) + (y - 18).pow(2) < 30 && z > 1;
    ((wall || beam || floor || rubble) && !shot).then(|| {
        if floor {
            3
        } else {
            1 + (x / 16 + y / 12).rem_euclid(2) as u16
        }
    })
}

fn main() {
    let dims = ChunkDims::cubic(EDGE as u32).unwrap();
    let mut world = VoxelWorld::new(VoxelGridSpec::new(GridId::new(1), 0.0625, dims).unwrap());
    for part in 0..27 {
        let [x, y, z] = [part % 3 - 1, part / 3 % 3 - 1, part / 9 - 1];
        let mut chunk = VoxelChunk::new(GridId::new(1), dims);
        for cell in 0..EDGE.pow(3) {
            let [i, j, k] = [cell % EDGE, cell / EDGE % EDGE, cell / EDGE.pow(2)];
            if let Some(slot) = stuff([x * EDGE + i, y * EDGE + j, z * EDGE + k]) {
                let at = LocalVoxelCoord::new(i as u32, j as u32, k as u32);
                chunk.set(at, VoxelValue::solid_raw(slot)).unwrap();
            }
        }
        world.insert_shared(ChunkCoord::new(x, y, z), Arc::new(chunk));
    }
    let cut = (0..256).map(|at| {
        let (x, y) = (at % 16, at / 16);
        let inside = (2..14).contains(&x) && (2..14).contains(&y);
        inside && !([4, 11].contains(&x) && [4, 11].contains(&y))
    });
    let plate = Arc::new(CubeRelief::new(16, cut.collect(), 6, 0.2).unwrap());
    let reliefs = Reliefs::of([(1, plate.clone()), (2, plate.clone()), (3, plate)]);
    let options = SurfaceMeshOptions {
        vertex_occlusion: 0.6,
        ..SurfaceMeshOptions::default()
    };
    let coord = ChunkCoord::new(0, 0, 0);
    let time = |mesh: &dyn Fn() -> usize| {
        let faces = mesh();
        let started = Instant::now();
        for _ in 0..ROUNDS {
            black_box(mesh());
        }
        (faces, started.elapsed() / ROUNDS)
    };
    let (faces, took) = time(&|| {
        let mesh = mesh_voxel_chunk(&world, coord, &options).unwrap().unwrap();
        mesh.mesh
            .groups()
            .iter()
            .map(|group| group.count as usize / 6)
            .sum()
    });
    println!("without: {faces} faces, {took:?}");
    let (faces, took) = time(&|| {
        let made = mesh_relief_chunk(&world, coord, &reliefs, &options)
            .unwrap()
            .unwrap();
        made.mesh.map_or(0, |mesh| mesh.faces.len())
    });
    println!("with: {faces} faces, {took:?}");
    // Loose pieces, as volumes and as meshes: a lump with its corners off.
    for edge in [4_u32, 8, 16, 32, 64] {
        let dims = ChunkDims::cubic(edge).unwrap();
        let far = |at: u32| (2 * at + 1).abs_diff(edge).pow(2);
        let values = (0..dims.volume() as u32).map(|cell| {
            let [x, y, z] = [cell % edge, cell / edge % edge, cell / edge.pow(2)];
            match far(x) + far(y) + far(z) < 2 * edge.pow(2) {
                true => VoxelValue::solid_raw(1),
                false => VoxelValue::EMPTY,
            }
        });
        let values: Vec<_> = values.collect();
        let piece = VoxelChunk::from_values(GridId::new(1), dims, &values).unwrap();
        let region = LocalVoxelRegion::new(
            LocalVoxelCoord::new(0, 0, 0),
            LocalVoxelCoord::new(edge, edge, edge),
        );
        let (_, volume) = time(&|| relief_cells(&piece, region, [0; 3], &reliefs, &options).len());
        let (faces, mesh) = time(&|| {
            mesh_relief_region(&piece, region, 0.0625, [0; 3], &reliefs, &options)
                .unwrap()
                .map_or(0, |mesh| mesh.faces.len())
        });
        println!("a piece {edge} long: cells {volume:?}, mesh {mesh:?} of {faces} faces");
    }
}
