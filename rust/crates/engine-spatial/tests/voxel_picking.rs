use core_space::Face;
use engine_spatial::{
    MaterialVoxel, VoxelCollisionScene, VoxelPickError, VoxelPickRay, VoxelPickService,
};

#[test]
fn voxel_pick_returns_the_first_voxel_the_ray_meets() {
    let scene = scene();
    let ray = VoxelPickRay {
        origin: [1.1, 0.5, 0.5],
        direction: [1.0, 0.0, 0.0],
        max_distance: 10.0,
    };
    let hit = VoxelPickService::pick(&scene, ray).unwrap().unwrap();
    assert_eq!(hit.voxel, [2, 0, 0]);
    assert_eq!(hit.face, Face::NegX);
    assert!((hit.distance - 0.9).abs() < 1.0e-9);
    assert_eq!(
        VoxelPickService::pick(
            &scene,
            VoxelPickRay {
                direction: [0.0, 1.0, 0.0],
                ..ray
            }
        ),
        Ok(None)
    );
    // A ray outside its documented rules meets nothing and names the rule.
    let pointless = VoxelPickRay {
        direction: [0.0, 0.0, 0.0],
        ..ray
    };
    assert_eq!(VoxelPickService::pick(&scene, pointless), Ok(None));
    assert_eq!(pointless.perceived(), Some(VoxelPickError::InvalidRay));
    assert_eq!(ray.perceived(), None);
}

fn scene() -> VoxelCollisionScene {
    VoxelCollisionScene::from_material_voxels(
        1.0,
        8,
        [
            MaterialVoxel {
                state: 0,
                address: [0, 0, 0],
                material_slot: 1,
            },
            MaterialVoxel {
                state: 0,
                address: [2, 0, 0],
                material_slot: 1,
            },
        ],
    )
    .unwrap()
}
