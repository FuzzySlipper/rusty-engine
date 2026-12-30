//! What a voxel body with a surface collides as: its surface, meshed as it is
//! drawn.

use core_space::{LocalVoxelCoord, LocalVoxelRegion};
use svc_collision::{voxel_body_block, VoxelBodyBlock};
use svc_mesh::{mesh_surface_region, MeshError, SurfaceMeshOptions};
use svc_volume::{VoxelBody, VoxelBodyEdit, BROKEN_SURFACE_REACH};

use crate::surface_collision::in_parallel_by;

/// Handing work to a thread takes about as long as this many blocks.
const BLOCKS_PER_THREAD: usize = 6;

/// All of a body's surface, for
/// [`set_voxel_body_surface`](svc_collision::DynamicsSolver::set_voxel_body_surface)
/// once it is in a solver.
pub fn voxel_body_surface(
    body: &VoxelBody,
    options: &SurfaceMeshOptions,
) -> Result<Vec<VoxelBodyBlock>, MeshError> {
    let block = voxel_body_block(body.cell_size());
    let [x, y, z] = (body.dims().to_array()).map(|size| size.div_ceil(block));
    let blocks = (0..z).flat_map(|z| (0..y).flat_map(move |y| (0..x).map(move |x| [x, y, z])));
    blocks_of(body, options, block, blocks.collect())
}

/// As [`voxel_body_surface`], what of it `edit` changed.
pub fn edited_voxel_body_surface(
    body: &VoxelBody,
    edit: &VoxelBodyEdit,
    options: &SurfaceMeshOptions,
) -> Result<Vec<VoxelBodyBlock>, MeshError> {
    let block = voxel_body_block(body.cell_size());
    let blocks = edit.tiles_reading(block, BROKEN_SURFACE_REACH);
    blocks_of(body, options, block, blocks)
}

fn blocks_of(
    body: &VoxelBody,
    options: &SurfaceMeshOptions,
    block_edge: u32,
    blocks: Vec<[u32; 3]>,
) -> Result<Vec<VoxelBodyBlock>, MeshError> {
    // Only its triangles count.
    let options = SurfaceMeshOptions {
        terrain_layers: None,
        distance_fields: false,
        vertex_occlusion: 0.0,
        ..options.clone()
    };
    let build = |block: [u32; 3]| {
        let min = block.map(|at| at * block_edge);
        let size = body.dims().to_array();
        let max: [u32; 3] =
            std::array::from_fn(|axis| (min[axis] + block_edge).min(size[axis]));
        let cell = |[x, y, z]: [u32; 3]| LocalVoxelCoord::new(x, y, z);
        let region = LocalVoxelRegion::new(cell(min), cell(max));
        let ends = row_ends(body, region);
        if ends.is_empty() {
            return Ok(VoxelBodyBlock::new(block, &[], &[], []));
        }
        let mesh = mesh_surface_region(
            body.cells(),
            region,
            body.cell_size(),
            body.texture_origin(),
            &options,
        )?;
        let (positions, indices) = mesh.map_or_else(Default::default, |mesh| {
            let mesh = mesh.into_payload();
            (mesh.positions, mesh.indices)
        });
        Ok(VoxelBodyBlock::new(block, &positions, &indices, ends))
    };
    in_parallel_by(BLOCKS_PER_THREAD, &blocks, build)
        .into_iter()
        .collect()
}

/// The middles of the first and last solid cell of every row of a region along
/// x: what the others lie between.
fn row_ends(body: &VoxelBody, region: LocalVoxelRegion) -> Vec<[f64; 3]> {
    let middle =
        |x: u32, y: u32, z: u32| [x, y, z].map(|at| (f64::from(at) + 0.5) * body.cell_size());
    let mut ends = Vec::new();
    for z in region.min.z..region.max.z {
        for y in region.min.y..region.max.y {
            let row =
                (body.cells().row(y, z)).columns(region.min.x as usize..region.max.x as usize);
            let solid = |at: Option<usize>| at.map(|at| region.min.x + at as u32);
            let first = solid(row.iter().position(|value| value.is_solid()));
            let last = solid(row.iter().rposition(|value| value.is_solid()));
            ends.extend(first.map(|x| middle(x, y, z)));
            ends.extend(last.filter(|_| first != last).map(|x| middle(x, y, z)));
        }
    }
    ends
}
