//! A mesh of cubes is sent and kept as its faces (`MeshPayloadSource::CubeFaces`)
//! and draws as the streams they stand for do.

mod support;

use std::collections::BTreeMap;

use engine_spatial::{MaterialVoxel, SurfaceMeshOptions, VoxelCollisionScene};
use render_model::*;
use render_projection::{voxel_material_id, VoxelProjectionInstance, VoxelRenderProjector};
use render_wgpu::RendererOptions;
use support::*;

/// Hills of cubes over nine chunks, their tiles turned and their corners
/// shaded, 110 km from the grid's origin.
fn hills() -> VoxelCollisionScene {
    let corner = [110_248, 0, -36_920];
    let voxels = (0..32).flat_map(|x: i64| {
        (0..32).flat_map(move |z: i64| {
            let height = 3 + (x * 5 + z * 3) % 7 / 2 + (x / 9 + z / 7) % 3;
            (0..height).map(move |y| MaterialVoxel {
                address: [corner[0] + x, corner[1] + y, corner[2] + z],
                material_slot: 1 + (x / 5 + y) as u16 % 2,
                state: ((x + z) / 6 % 4) as u16,
            })
        })
    });
    let options = SurfaceMeshOptions {
        vertex_occlusion: 0.8,
        ..SurfaceMeshOptions::default()
    };
    VoxelCollisionScene::from_material_voxels_with_mesh_options(1.0, 16, voxels, options)
        .expect("voxel scene")
}

#[test]
fn a_mesh_of_cubes_draws_from_its_faces_as_from_its_streams() {
    let scene = hills();
    let picture = |streams: bool| {
        let mut harness = Harness::new(RendererOptions::default());
        let checks = (0..64 * 64).flat_map(|at| match (at % 64 / 8 + at / 64 / 16) % 2 {
            0 => [230, 220, 200, 255],
            _ => [40, 50, 70, 255],
        });
        let checks: Vec<u8> = checks.collect();
        let texture =
            (harness.resources).texture("texture/checks", 64, 64, &checks, TextureWrap::Repeat);
        let ground = |slot: u16, tint| {
            let id = voxel_material_id(slot);
            let mut ground = material(&id, tint, Some(&texture.id));
            ground.texture_transform = Some(MaterialTextureTransformDescriptor {
                scale: [0.25; 2],
                offset: [0.0; 2],
            });
            (slot, ground)
        };
        let materials = [ground(1, [1.0; 4]), ground(2, [0.9, 0.6, 0.4, 1.0])];
        let mut frame = VoxelRenderProjector::new().project(
            &[VoxelProjectionInstance {
                instance_id: "hills".to_owned(),
                asset_id: "hills".to_owned(),
                transform: transform([-110_264.0, -14.0, 36_880.0], 0.0, [1.0; 3]),
                scene: &scene,
            }],
            &BTreeMap::from(materials),
        );
        let mut meshes = 0;
        for payload in frame.frame.mesh_payloads_mut() {
            let MeshPayloadSource::CubeFaces(cubes) = &payload.source else {
                panic!("a chunk of cubes is sent as its faces");
            };
            meshes += 1;
            if streams {
                payload.source = cubes.inline();
            }
            payload.validate().expect("either form of it is whole");
        }
        assert_eq!(meshes, 9);
        harness.apply(vec![RenderDiff::DefineTexture { texture }]);
        harness.apply(frame.frame.ops);
        harness.render(&camera([0.0, 0.0, 0.0], 0.0, -30.0)).1
    };
    let (faces, streams) = (picture(false), picture(true));
    assert!(faces
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel != &faces[..4]));
    assert_eq!(faces, streams);
}
