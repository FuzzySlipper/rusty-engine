//! A dense grid's reconstructed regions draw what a scene draws of the same
//! voxels, and meet each other without a seam.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_space::{
    ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, LocalVoxelRegion, VoxelCoord, VoxelGridSpec,
};
use core_voxel::VoxelValue;
use svc_mesh::{
    mesh_chunk_in_world_with_options, mesh_surface_region, MaterialSurface, MeshPayload,
    SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions, SurfaceMode, VertexPlacement,
    VoxelMesh,
};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

const CELL: f64 = 0.1;
const DIMS: [u32; 3] = [30, 22, 26];

/// A lumpy rock of slot 1 with a seam of slot 2 and a beam of slot 3 through
/// it, off the grid's border on every side.
fn rock() -> VoxelChunk {
    let dims = ChunkDims::new(DIMS[0], DIMS[1], DIMS[2]).unwrap();
    let mut chunk = VoxelChunk::new(GridId::new(0), dims);
    for (index, _) in chunk.clone().iter() {
        let cell = index.to_array();
        let at: [f64; 3] =
            std::array::from_fn(|axis| f64::from(cell[axis]) + 0.5 - f64::from(DIMS[axis]) / 2.0);
        let lumps = (at[0] * 0.9).sin() + (at[1] * 0.7 + 1.0).sin() + (at[2] * 0.8).cos();
        let far = (at[0].powi(2) + at[1].powi(2) + at[2].powi(2)).sqrt() - 8.5 + 0.6 * lumps;
        let beam = at[1].abs() < 1.5 && at[2].abs() < 1.5 && at[0].abs() < 13.0;
        let slot = match (beam, far < 0.0) {
            (true, _) => 3,
            (_, true) if at[1] + 0.4 * at[0] > 3.0 => 2,
            (_, true) => 1,
            _ => 0,
        };
        if slot > 0 {
            chunk.set(index, VoxelValue::solid_raw(slot)).unwrap();
        }
        let density = if beam { -0.5 } else { far.abs().max(0.05) };
        chunk.set_density(index, density as f32).unwrap();
    }
    chunk
}

fn options(beam: SurfaceMode, vertex_occlusion: f32) -> SurfaceMeshOptions {
    let surface = |mode, placement| MaterialSurface {
        mode,
        character: SurfaceCharacter {
            placement,
            crease_angle_degrees: 40.0,
            roughness: 0.0,
        },
    };
    SurfaceMeshOptions {
        materials: SurfaceMaterials::new([
            (
                1,
                surface(SurfaceMode::DualContouring, VertexPlacement::Sharp),
            ),
            (
                2,
                surface(SurfaceMode::DualContouring, VertexPlacement::Smooth),
            ),
            (3, surface(beam, VertexPlacement::Sharp)),
        ])
        .unwrap(),
        vertex_occlusion,
        ..SurfaceMeshOptions::default()
    }
}

fn region(min: [u32; 3], max: [u32; 3]) -> LocalVoxelRegion {
    let corner = |[x, y, z]: [u32; 3]| LocalVoxelCoord::new(x, y, z);
    LocalVoxelRegion::new(corner(min), corner(max))
}

/// Every triangle's corners, normals and shade, as many times as it is drawn.
fn triangles(meshes: &[MeshPayload]) -> BTreeMap<Vec<u32>, usize> {
    let mut drawn = BTreeMap::new();
    for mesh in meshes {
        for corners in mesh.indices.chunks(3) {
            let mut triangle = Vec::new();
            for &corner in corners {
                let at = corner as usize;
                triangle.extend(mesh.positions[3 * at..][..3].iter().map(|v| v.to_bits()));
                triangle.extend(mesh.normals[3 * at..][..3].iter().map(|v| v.to_bits()));
                triangle.extend(mesh.occlusion.get(at).map(|v| v.to_bits()));
            }
            *drawn.entry(triangle).or_default() += 1;
        }
    }
    drawn
}

#[test]
fn a_grid_draws_what_a_scene_draws_of_its_voxels_whole_or_in_regions() {
    let cells = Arc::new(rock());
    let spec = VoxelGridSpec::new(GridId::new(0), CELL, cells.dims()).unwrap();
    let mut world = VoxelWorld::new(spec);
    let coord = ChunkCoord::new(0, 0, 0);
    world.insert_shared(coord, cells.clone());
    for shade in [0.0, 0.7] {
        for beam in [SurfaceMode::GreedyCubes, SurfaceMode::MarchingCubes] {
            let options = options(beam, shade);
            let scene = mesh_chunk_in_world_with_options(&world, coord, &options)
                .unwrap()
                .unwrap();
            let whole = mesh_surface_region(
                &cells,
                region([0; 3], DIMS),
                CELL,
                VoxelCoord::ORIGIN,
                &options,
            )
            .unwrap()
            .unwrap()
            .into_payload();
            assert_eq!(whole.positions, scene.positions);
            assert_eq!(whole.normals, scene.normals);
            assert_eq!(whole.indices, scene.indices);
            assert_eq!(whole.occlusion, scene.occlusion);
            if beam == SurfaceMode::GreedyCubes {
                // Cube faces merge within a region, so not to the same ones.
                continue;
            }
            let mut parts = Vec::new();
            for z in (0..DIMS[2]).step_by(8) {
                for y in (0..DIMS[1]).step_by(8) {
                    for x in (0..DIMS[0]).step_by(8) {
                        let min = [x, y, z];
                        let max = std::array::from_fn(|axis| (min[axis] + 8).min(DIMS[axis]));
                        let part = mesh_surface_region(
                            &cells,
                            region(min, max),
                            CELL,
                            VoxelCoord::ORIGIN,
                            &options,
                        );
                        parts.extend(part.unwrap().map(VoxelMesh::into_payload));
                    }
                }
            }
            assert!(parts.len() > 8);
            assert!(triangles(&parts) == triangles(&[whole]), "{beam:?} {shade}");
        }
    }
}

#[test]
fn a_region_with_nothing_to_show_has_no_mesh() {
    let cells = Arc::new(rock());
    let options = options(SurfaceMode::MarchingCubes, 0.0);
    let air = mesh_surface_region(
        &cells,
        region([0; 3], [3, 3, 3]),
        CELL,
        VoxelCoord::ORIGIN,
        &options,
    );
    assert!(air.unwrap().is_none());
    let inside = mesh_surface_region(
        &cells,
        region([14, 12, 12], [16, 14, 14]),
        CELL,
        VoxelCoord::ORIGIN,
        &options,
    );
    assert!(inside.unwrap().is_none());
}
