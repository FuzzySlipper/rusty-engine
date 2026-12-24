//! Deterministic retained projections over explicit object and spatial views.

#![forbid(unsafe_code)]

mod appearance;
mod cube_levels;
mod cube_mesh;
mod heightfield;
mod material;
mod resource_list;
mod retained;
mod runtime_appearance;
mod vegetation;
mod voxel;
mod voxel_body;
mod voxel_body_drawing;
mod voxel_body_mesh;
mod voxel_scatter;
mod voxel_volume;
mod water_surface;

pub use appearance::*;
pub use cube_mesh::{cube_mesh, cube_mesh_slots, CubeMesh, CubeMeshCells};
pub use heightfield::*;
pub use material::*;
pub use resource_list::*;
pub use retained::*;
pub use runtime_appearance::*;
pub use vegetation::*;
pub use voxel::*;
pub use voxel_body::VoxelBodyLook;
pub use voxel_body_drawing::*;
pub use voxel_body_mesh::{VoxelBodyMeshReadout, VOXEL_BODY_REGION_EDGE};
pub use voxel_scatter::{
    VoxelScatter, VoxelScatterError, VoxelScatterExclusion, VoxelScatterField, VoxelScatterReadout,
    MAX_SCATTER_DENSITY, SCATTER_HYSTERESIS,
};
pub use water_surface::*;
