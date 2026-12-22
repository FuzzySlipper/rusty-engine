//! Voxel scenes projected as the services project them, for the tests that
//! draw them (render-export, which shares the harness, does not).

use std::collections::BTreeMap;

use engine_spatial::VoxelCollisionScene;
use render_model::{RenderDiff, RenderMaterialDescriptor, Transform};
use render_projection::{VoxelProjectionInstance, VoxelRenderProjector};

/// `scene`'s changes since `projector` last saw it, as the instance `room`.
pub fn project(
    projector: &mut VoxelRenderProjector,
    scene: &VoxelCollisionScene,
    materials: &BTreeMap<u16, RenderMaterialDescriptor>,
) -> Vec<RenderDiff> {
    projector
        .project(
            &[VoxelProjectionInstance {
                instance_id: "room".to_owned(),
                asset_id: "room".to_owned(),
                transform: Transform::IDENTITY,
                scene,
            }],
            materials,
        )
        .frame
        .ops
}
