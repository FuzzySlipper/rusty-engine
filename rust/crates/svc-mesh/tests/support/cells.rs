//! Voxels meshed through the world's own mesher, as one chunk.

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
use core_voxel::VoxelValue;
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

use super::{mesh_chunk_in_world_with_options, MeshError, MeshPayload, SurfaceMeshOptions};

/// One voxel of a test arrangement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshVoxelCell {
    pub coordinate: [i64; 3],
    pub material_slot: u16,
}

/// Meshes `cells` as one chunk of a world, cut to hold them. It starts at the
/// world's origin or below it, so cells keep the coordinates they are named by.
pub fn mesh_cells(
    cell_size: f64,
    cells: &[MeshVoxelCell],
    options: SurfaceMeshOptions,
) -> Result<MeshPayload, MeshError> {
    let bound = |axis: usize, pick: fn(i64, i64) -> i64| {
        cells
            .iter()
            .map(|cell| cell.coordinate[axis])
            .reduce(pick)
            .unwrap_or(0)
    };
    let low: [i64; 3] = std::array::from_fn(|axis| bound(axis, i64::min).min(0));
    let size: [u32; 3] = std::array::from_fn(|axis| (bound(axis, i64::max) - low[axis] + 1) as u32);
    let dims = ChunkDims::new(size[0], size[1], size[2]).unwrap();
    let spec = VoxelGridSpec::new(GridId::new(0), cell_size, dims).unwrap();
    let mut chunk = VoxelChunk::from_spec(&spec);
    for cell in cells {
        let local: [u32; 3] =
            std::array::from_fn(|axis| (cell.coordinate[axis] - low[axis]) as u32);
        chunk
            .set(
                LocalVoxelCoord::new(local[0], local[1], local[2]),
                VoxelValue::solid_raw(cell.material_slot),
            )
            .unwrap();
    }
    let mut mesh = mesh_chunk(&spec, ChunkCoord::ORIGIN, &chunk, &options)?;
    let offset = low.map(|cell| (cell as f64 * cell_size) as f32);
    let points = mesh.positions.as_chunks_mut::<3>().0.iter_mut();
    for point in points.chain([&mut mesh.bounds.min, &mut mesh.bounds.max]) {
        for axis in 0..3 {
            point[axis] += offset[axis];
        }
    }
    Ok(mesh)
}

/// Meshes one chunk that has no neighbours.
pub fn mesh_chunk(
    spec: &VoxelGridSpec,
    coord: ChunkCoord,
    chunk: &VoxelChunk,
    options: &SurfaceMeshOptions,
) -> Result<MeshPayload, MeshError> {
    let mut world = VoxelWorld::new(*spec);
    world.insert(coord, chunk.clone());
    mesh_chunk_in_world_with_options(&world, coord, options).unwrap()
}
