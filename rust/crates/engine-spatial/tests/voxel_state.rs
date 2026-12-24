use core_space::Direction6;
use engine_spatial::*;

#[test]
fn state_only_edit_changes_voxels_and_mesh_and_inverse_edits_restore_them() {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, [[0, 0, 0]]).unwrap();
    let old_voxels = scene.material_voxels();
    let old_mesh = scene.mesh_chunks().cloned().collect::<Vec<_>>()[0].content_hash;
    let state = (17 << 2) | 1;
    VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::SetState {
            address: [0, 0, 0],
            material_slot: 1,
            state,
        }],
    )
    .unwrap();
    assert_eq!(scene.material_voxels()[0].state, state);
    assert_ne!(scene.material_voxels(), old_voxels);
    assert_ne!(
        scene.mesh_chunks().cloned().collect::<Vec<_>>()[0].content_hash,
        old_mesh
    );
    assert!(scene.mesh_chunks().cloned().collect::<Vec<_>>()[0]
        .groups
        .iter()
        .all(|g| g.state == state));
    let stated_voxels = scene.material_voxels();
    // The product owns undo: it applies the inverse edits itself.
    VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::SetState {
            address: [0, 0, 0],
            material_slot: 1,
            state: 0,
        }],
    )
    .unwrap();
    assert_eq!(scene.material_voxels(), old_voxels);
    VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [0, 0, 0] }]).unwrap();
    VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::SetState {
            address: [0, 0, 0],
            material_slot: 1,
            state,
        }],
    )
    .unwrap();
    assert_eq!(scene.material_voxels()[0].state, state);
    assert_eq!(scene.material_voxels(), stated_voxels);
}

#[test]
fn differing_states_do_not_greedily_merge_and_rotation_selects_local_face() {
    let scene = VoxelCollisionScene::from_material_voxels(
        1.0,
        8,
        [
            MaterialVoxel {
                address: [0, 0, 0],
                material_slot: 1,
                state: 0,
            },
            MaterialVoxel {
                address: [1, 0, 0],
                material_slot: 1,
                state: 5,
            },
        ],
    )
    .unwrap();
    let chunk = &scene.mesh_chunks().cloned().collect::<Vec<_>>()[0];
    assert_eq!(
        chunk.index_count(),
        60,
        "ten exposed faces separated by state"
    );
    let rotated_right = chunk
        .groups
        .iter()
        .find(|g| g.state == 5 && g.direction == Some(Direction6::PosZ))
        .unwrap();
    let triangles = chunk.triangles();
    let index = triangles.indices[rotated_right.start as usize] as usize;
    assert_eq!(
        &triangles.normals[index * 3..index * 3 + 3],
        &[1.0, 0.0, 0.0],
        "world +X uses authored +Z after a quarter turn"
    );
    let standard = VoxelCollisionScene::from_solid_voxels(1.0, 8, [[0, 0, 0], [1, 0, 0]]).unwrap();
    assert_eq!(
        standard.mesh_chunks().cloned().collect::<Vec<_>>()[0].index_count(),
        36
    );
}

#[test]
fn residency_preserves_states_and_ignores_a_state_on_an_empty_cell() {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 2, []).unwrap();
    let mut payload = VoxelChunkPayload::new([2; 3], vec![1; 8]);
    payload.states = (0..8).collect();
    VoxelChunkResidencyService::apply(
        &mut scene,
        &[VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::ORIGIN,
            payload,
        }],
    )
    .unwrap();
    assert_eq!(
        scene
            .material_voxels()
            .iter()
            .map(|v| v.state)
            .collect::<std::collections::BTreeSet<_>>(),
        (0..8).collect()
    );
    let mut stated_empty = VoxelChunkPayload::new([2; 3], vec![0; 8]);
    stated_empty.states = vec![1; 8];
    let before = scene.material_voxels();
    VoxelChunkResidencyService::apply(
        &mut scene,
        &[VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::new(1, 0, 0),
            payload: stated_empty,
        }],
    )
    .unwrap();
    assert_eq!(scene.material_voxels(), before);
    assert_eq!(scene.resident_chunk_count(), 2);
}

#[test]
fn invalid_state_is_rejected_without_publication() {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, [[0, 0, 0]]).unwrap();
    let voxels = scene.material_voxels();
    assert!(VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::SetState {
            address: [0, 0, 0],
            material_slot: 1,
            state: 0x8000
        }]
    )
    .is_err());
    assert_eq!(scene.material_voxels(), voxels);
}
