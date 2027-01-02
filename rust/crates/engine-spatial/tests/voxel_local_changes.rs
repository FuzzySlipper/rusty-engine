//! Local voxel edits and residency changes update the scene in place. These
//! tests check that the result matches a scene built in one pass, and that a
//! change touches only its neighbourhood.
use std::collections::BTreeMap;

use engine_spatial::{
    DeferredChunkRebuild, DynamicsBodyId, DynamicsBodyInput, DynamicsShape, DynamicsSolver,
    MaterialVoxel, SurfaceMeshOptions, SurfaceMode, VoxelChunkIdentity, VoxelChunkPayload,
    VoxelChunkResidencyOperation, VoxelChunkResidencyService, VoxelCollisionScene, VoxelEdit,
    VoxelEditService, WorldOriginRebaseRequest, WorldOriginRebaseService, WorldOriginState,
};

const CHUNK: i64 = 8;

/// Deterministic pseudo-random sequence for repeatable workloads.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, bound: i64) -> i64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % bound as u64) as i64
    }
}

fn terrain(chunks_x: i64, chunks_z: i64) -> VoxelCollisionScene {
    let mut voxels = Vec::new();
    for x in 0..chunks_x * CHUNK {
        for z in 0..chunks_z * CHUNK {
            let height = 2 + (x * 3 + z * 5) % 5;
            for y in 0..height {
                voxels.push(MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: 1 + ((x + z) % 3) as u16,
                });
            }
        }
    }
    VoxelCollisionScene::from_material_voxels(1.0, CHUNK as u32, voxels).unwrap()
}

/// The same resident chunks and voxels, admitted in one residency change to
/// an empty scene: every chunk is built from scratch.
fn rebuilt(scene: &VoxelCollisionScene) -> VoxelCollisionScene {
    let mut fresh =
        VoxelCollisionScene::from_solid_voxels(scene.voxel_size(), scene.chunk_size(), []).unwrap();
    fresh.set_noncollidable_materials(scene.noncollidable_materials().clone());
    let volume = (CHUNK * CHUNK * CHUNK) as usize;
    let mut payloads: BTreeMap<[i64; 3], VoxelChunkPayload> = scene
        .resident_chunk_coordinates()
        .into_iter()
        .map(|chunk| {
            let mut payload = VoxelChunkPayload::new([CHUNK as u32; 3], vec![0; volume]);
            payload.states = vec![0; volume];
            (chunk, payload)
        })
        .collect();
    for voxel in scene.material_voxels() {
        let chunk = voxel.address.map(|axis| axis.div_euclid(CHUNK));
        let [x, y, z] = voxel.address.map(|axis| axis.rem_euclid(CHUNK));
        let index = (x + CHUNK * (y + CHUNK * z)) as usize;
        let payload = payloads.get_mut(&chunk).expect("resident chunk");
        payload.material_slots[index] = voxel.material_slot;
        payload.states[index] = voxel.state;
    }
    let operations: Vec<_> = payloads
        .into_iter()
        .map(|(chunk, payload)| VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::from_array(chunk),
            payload,
        })
        .collect();
    if !operations.is_empty() {
        VoxelChunkResidencyService::apply(&mut fresh, &operations).unwrap();
    }
    fresh
}

fn assert_same_projections(scene: &VoxelCollisionScene, fresh: &VoxelCollisionScene) {
    assert_eq!(scene.solid_voxel_count(), fresh.solid_voxel_count());
    assert_eq!(scene.material_voxels(), fresh.material_voxels());
    // The hash is also what a scene built directly from the voxels reports.
    let direct = VoxelCollisionScene::from_material_voxels(
        scene.voxel_size(),
        scene.chunk_size(),
        scene.material_voxels(),
    )
    .unwrap();
    assert_eq!(scene.material_voxels(), direct.material_voxels());
    let meshes = |scene: &VoxelCollisionScene| {
        scene
            .mesh_chunks()
            .map(|chunk| (chunk.chunk, chunk.content_hash, chunk.field_hash))
            .collect::<Vec<_>>()
    };
    assert_eq!(meshes(scene), meshes(fresh));
    assert_eq!(scene.collider_chunk_count(), fresh.collider_chunk_count());
    for x in (-4..40).step_by(3) {
        for z in (-4..40).step_by(5) {
            let origin = [x as f64 + 0.5, 20.0, z as f64 + 0.5];
            assert_eq!(
                scene.raycast(origin, [0.0, -1.0, 0.0], 40.0),
                fresh.raycast(origin, [0.0, -1.0, 0.0], 40.0),
                "ray at {origin:?}"
            );
        }
    }
}

/// A cube's corner is shaded by cells diagonal to it, across a chunk's edges
/// and corners too, so a change there remeshes those neighbours.
#[test]
fn occluded_cubes_match_a_scene_built_in_one_pass_after_every_edit() {
    let options = SurfaceMeshOptions {
        vertex_occlusion: 0.5,
        ..SurfaceMeshOptions::default()
    };
    let occluded = |voxels: Vec<MaterialVoxel>| {
        VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            CHUNK as u32,
            voxels,
            options.clone(),
        )
        .unwrap()
    };
    let meshes = |scene: &VoxelCollisionScene| {
        scene
            .mesh_chunks()
            .map(|chunk| (chunk.chunk, chunk.content_hash))
            .collect::<Vec<_>>()
    };
    let mut scene = occluded(terrain(3, 3).material_voxels());
    // Cells on the terrain about the middle chunk's edges and corners.
    for (x, z) in [(8, 8), (7, 16), (15, 15), (16, 9), (11, 8), (9, 12)] {
        for address in [[x, 7, z], [x, 6, z], [x, 5, z]] {
            VoxelEditService::apply(
                &mut scene,
                &[VoxelEdit::Set {
                    address,
                    material_slot: 1,
                }],
            )
            .unwrap();
            let fresh = occluded(scene.material_voxels());
            assert_eq!(meshes(&scene), meshes(&fresh), "after {address:?}");
        }
    }
    // Admitting a chunk shades all 26 around it.
    let mut payload = VoxelChunkPayload::new([CHUNK as u32; 3], vec![0; 512]);
    for voxel in scene.material_voxels() {
        if voxel.address.map(|axis| axis.div_euclid(CHUNK)) == [1, 0, 1] {
            let [x, y, z] = voxel.address.map(|axis| axis.rem_euclid(CHUNK));
            payload.material_slots[(x + CHUNK * (y + CHUNK * z)) as usize] = voxel.material_slot;
        }
    }
    let mut without = scene.material_voxels();
    without.retain(|voxel| voxel.address.map(|axis| axis.div_euclid(CHUNK)) != [1, 0, 1]);
    let mut admitted = occluded(without);
    VoxelChunkResidencyService::apply(
        &mut admitted,
        &[VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::new(1, 0, 1),
            payload,
        }],
    )
    .unwrap();
    assert_eq!(meshes(&admitted), meshes(&scene));
}

#[test]
fn many_local_changes_match_a_scene_built_in_one_pass() {
    let mut scene = terrain(4, 4);
    let mut random = Lcg(7);
    for _ in 0..150 {
        let edits: Vec<_> = (0..1 + random.next(4))
            .map(|_| {
                let address = [random.next(34) - 1, random.next(9), random.next(34) - 1];
                match random.next(3) {
                    0 => VoxelEdit::Clear { address },
                    1 => VoxelEdit::Set {
                        address,
                        material_slot: 1 + random.next(4) as u16,
                    },
                    _ => VoxelEdit::SetState {
                        address,
                        material_slot: 2,
                        state: random.next(16) as u16,
                    },
                }
            })
            .collect();
        let _ = VoxelEditService::apply(&mut scene, &edits);
    }
    // Residency: load a new chunk, replace another. An eviction keeps its
    // neighbours as they were (`an_eviction_leaves_its_neighbours_as_they_were`).
    let volume = (CHUNK * CHUNK * CHUNK) as usize;
    let mut stripes = vec![0u16; volume];
    for (index, slot) in stripes.iter_mut().enumerate() {
        if (index / (CHUNK * CHUNK) as usize).is_multiple_of(2) {
            *slot = 3;
        }
    }
    VoxelChunkResidencyService::apply(
        &mut scene,
        &[
            VoxelChunkResidencyOperation::Admit {
                chunk: VoxelChunkIdentity::new(4, 0, 0),
                payload: VoxelChunkPayload::new([CHUNK as u32; 3], stripes.clone()),
            },
            VoxelChunkResidencyOperation::Replace {
                chunk: VoxelChunkIdentity::new(2, 0, 2),
                payload: VoxelChunkPayload::new([CHUNK as u32; 3], stripes),
            },
        ],
    )
    .unwrap();
    for _ in 0..50 {
        let address = [random.next(40), random.next(9), random.next(34)];
        let _ = VoxelEditService::apply(
            &mut scene,
            &[VoxelEdit::Set {
                address,
                material_slot: 1,
            }],
        );
    }
    assert_same_projections(&scene, &rebuilt(&scene));
}

/// A batch's order counts for each cell and not between cells, over chunk
/// borders, in a chunk nothing was in and back to how a cell was.
#[test]
fn the_last_edit_of_a_cell_in_a_batch_wins() {
    let mut scene = terrain(2, 1);
    let set = |address, material_slot| VoxelEdit::Set {
        address,
        material_slot,
    };
    let clear = |address| VoxelEdit::Clear { address };
    let (left, right, above) = ([7, 0, 3], [8, 0, 3], [7, 9, 3]);
    let was = scene.material_voxel(right).expect("ground").material_slot;
    let receipt = VoxelEditService::apply(
        &mut scene,
        &[
            set(above, 4),
            clear(right),
            set(left, 5),
            clear(left),
            set(above, 6),
            set(right, was),
            clear([40, 0, 0]),
        ],
    )
    .unwrap();
    assert_eq!(receipt.fact.changed_voxels, 2);
    assert_eq!(receipt.fact.changed_min, left);
    assert_eq!(receipt.fact.changed_max_inclusive, above);
    let slot = |address| Some(scene.material_voxel(address)?.material_slot);
    assert_eq!((slot(left), slot(right)), (None, Some(was)));
    assert_eq!(slot(above), Some(6));
    assert_same_projections(&scene, &rebuilt(&scene));
}

#[test]
fn an_eviction_leaves_its_neighbours_as_they_were() {
    let mut scene = terrain(4, 4);
    let evicted = [1, 0, 1];
    let volume = (CHUNK * CHUNK * CHUNK) as usize;
    let mut payload = VoxelChunkPayload::new([CHUNK as u32; 3], vec![0; volume]);
    payload.states = vec![0; volume];
    for voxel in scene.material_voxels() {
        if voxel.address.map(|axis| axis.div_euclid(CHUNK)) == evicted {
            let [x, y, z] = voxel.address.map(|axis| axis.rem_euclid(CHUNK));
            let index = (x + CHUNK * (y + CHUNK * z)) as usize;
            payload.material_slots[index] = voxel.material_slot;
            payload.states[index] = voxel.state;
        }
    }
    let meshes = |scene: &VoxelCollisionScene| {
        scene
            .mesh_chunks()
            .map(|chunk| (chunk.chunk, chunk.content_hash))
            .collect::<Vec<_>>()
    };
    let before = meshes(&scene);
    // Rays through the neighbours, a voxel from the evicted chunk's faces.
    let rays = [[7.5, 20.0, 12.5], [16.5, 20.0, 12.5], [12.5, 20.0, 7.5]];
    let hits = |scene: &VoxelCollisionScene| {
        rays.map(|origin| scene.raycast(origin, [0.0, -1.0, 0.0], 40.0))
    };
    let hits_before = hits(&scene);
    assert!(hits_before.iter().all(Option::is_some));

    let chunk = VoxelChunkIdentity::from_array(evicted);
    VoxelChunkResidencyService::apply(&mut scene, &[VoxelChunkResidencyOperation::Evict { chunk }])
        .unwrap();
    // The evicted chunk's mesh and collider go; every other chunk keeps its
    // mesh and collider, the border it had with the evicted one included.
    let kept: Vec<_> = before
        .iter()
        .filter(|(coordinate, _)| *coordinate != evicted)
        .copied()
        .collect();
    assert_eq!(meshes(&scene), kept);
    assert!(!scene.has_collider_chunk(evicted));
    assert_eq!(hits(&scene), hits_before);

    // Admitted again, here as air, its neighbours remesh against it: their
    // kept borders open and the scene is the one built in one pass.
    let air = VoxelChunkPayload::new([CHUNK as u32; 3], vec![0; volume]);
    VoxelChunkResidencyService::apply(
        &mut scene,
        &[VoxelChunkResidencyOperation::Admit {
            chunk,
            payload: air,
        }],
    )
    .unwrap();
    let opened = meshes(&scene);
    for neighbour in [[0, 0, 1], [2, 0, 1], [1, 0, 0], [1, 0, 2]] {
        let mesh = |list: &[([i64; 3], u64)]| {
            list.iter()
                .find(|(coordinate, _)| *coordinate == neighbour)
                .map(|(_, hash)| *hash)
        };
        assert_ne!(mesh(&opened), mesh(&kept), "{neighbour:?} kept its border");
    }
    assert_same_projections(&scene, &rebuilt(&scene));

    // Its own voxels again: the scene it was built as.
    VoxelChunkResidencyService::apply(
        &mut scene,
        &[VoxelChunkResidencyOperation::Replace { chunk, payload }],
    )
    .unwrap();
    assert_eq!(meshes(&scene), before);
    assert_same_projections(&scene, &rebuilt(&scene));
}

#[test]
fn noncollidable_materials_apply_to_edited_chunks() {
    let mut scene = terrain(2, 2);
    scene.set_noncollidable_materials([9].into());
    let top = |scene: &VoxelCollisionScene| {
        scene
            .raycast([3.5, 20.0, 3.5], [0.0, -1.0, 0.0], 40.0)
            .unwrap()
            .voxel
    };
    let floor = top(&scene);
    // A noncollidable voxel above the floor keeps its cell but not collision.
    let ghost = [3, floor[1] + 1, 3];
    VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::Set {
            address: ghost,
            material_slot: 9,
        }],
    )
    .unwrap();
    assert!(scene.material_voxels().iter().any(|v| v.address == ghost));
    assert_eq!(top(&scene), floor);
    assert_same_projections(&scene, &rebuilt(&scene));
    // Making the material collidable later updates the existing chunks.
    scene.set_noncollidable_materials(Default::default());
    assert_eq!(top(&scene), ghost);
    assert_same_projections(&scene, &rebuilt(&scene));
}

#[test]
fn one_cell_edit_in_a_large_world_touches_only_its_neighbourhood() {
    let mut scene = terrain(16, 16);
    let chunks = scene.mesh_chunks().len();
    assert_eq!(chunks, 256);
    let receipt = VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::Clear {
            address: [8 * 7 + 3, 1, 8 * 9 + 4],
        }],
    )
    .unwrap();
    // An interior cell: its own chunk only.
    assert_eq!(receipt.dirty_mesh_chunks, vec![[7, 0, 9]]);
    assert_eq!(receipt.rebuilt_mesh_chunks, 1);
    assert_eq!(receipt.reused_mesh_chunks, chunks - 1);
    // A corner cell also dirties its resident face neighbours.
    let receipt = VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::Clear {
            address: [8 * 7, 0, 8 * 9],
        }],
    )
    .unwrap();
    assert_eq!(
        receipt.dirty_mesh_chunks,
        vec![[6, 0, 9], [7, 0, 8], [7, 0, 9]]
    );
}

#[test]
fn a_consumer_several_changes_behind_reads_only_the_chunks_they_changed() {
    let mut scene = terrain(4, 4);
    let seen = scene.mesh_state();
    assert_eq!(scene.dirty_chunks_since(seen), Some(Vec::new()));
    for address in [[3, 1, 3], [8 * 2 + 3, 1, 3], [3, 1, 8 * 3 + 4]] {
        VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address }]).unwrap();
    }
    assert_eq!(
        scene.dirty_chunks_since(seen),
        Some(vec![[0, 0, 0], [0, 0, 3], [2, 0, 0]])
    );
    // A rebuilt scene starts a new history.
    assert_eq!(rebuilt(&scene).dirty_chunks_since(seen), None);

    // A consumer more changes behind than the scene has chunks compares
    // every chunk.
    let chunks = scene.mesh_chunks().len() as i64;
    for index in 0..=chunks {
        let address = [index, 1, 8 + 3];
        VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address }]).unwrap();
    }
    assert_eq!(scene.dirty_chunks_since(seen), None);

    // With the history full, a consumer that caught up after each edit
    // reads that edit's chunk alone.
    for z in [3, 8 + 3, 16 + 3] {
        let seen = scene.mesh_state();
        VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [3, 0, z] }]).unwrap();
        assert_eq!(scene.dirty_chunks_since(seen), Some(vec![[0, 0, z / 8]]));
    }
}

fn resting_ball(id: u64, at: [f64; 3]) -> DynamicsBodyInput {
    DynamicsBodyInput {
        id: DynamicsBodyId(id),
        translation: at,
        rotation: [0.0, 0.0, 0.0, 1.0],
        shape: DynamicsShape::Sphere { radius: 0.4 },
        mass: 1.0,
        mass_properties: None,
        linear_velocity: [0.0; 3],
        angular_velocity: [0.0; 3],
        locked_translation_axes: [false; 3],
        locked_rotation_axes: [false; 3],
        linear_damping: 0.0,
        angular_damping: 0.0,
        gravity_scale: 1.0,
        friction: 0.5,
        restitution: 0.0,
        collision_groups: u32::MAX,
        collision_mask: u32::MAX,
        enabled: true,
        sleeping: false,
        continuous_collision: false,
        sleep: Default::default(),
    }
}

#[test]
fn an_edit_keeps_distant_colliders_and_a_resting_body_asleep() {
    let mut scene = VoxelCollisionScene::from_solid_voxels(
        1.0,
        CHUNK as u32,
        (0..64).flat_map(|x| (0..64).map(move |z| [x, 0, z])),
    )
    .unwrap();
    let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
    assert_eq!(scene.bind_dynamics_environment(&mut solver).inserted, 64);
    solver
        .insert_body(resting_ball(1, [60.5, 1.45, 60.5]))
        .unwrap();
    for _ in 0..180 {
        solver.step(1.0 / 60.0, 1, &[]).unwrap();
    }
    assert!(solver.body(DynamicsBodyId(1)).unwrap().sleeping);

    // Dig one cell on the far side of the floor.
    VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [3, 0, 3] }]).unwrap();
    let receipt = scene.bind_dynamics_environment(&mut solver);
    assert_eq!(
        (receipt.retained, receipt.inserted, receipt.removed),
        (63, 1, 1)
    );
    for _ in 0..30 {
        solver.step(1.0 / 60.0, 1, &[]).unwrap();
    }
    let ball = solver.body(DynamicsBodyId(1)).unwrap();
    assert!(ball.sleeping);
    assert!((ball.translation[1] - 1.4).abs() < 0.05);
}

/// Every chunk mesh of `scene` matches a scene built in one pass from its
/// voxels with the same surface mode.
fn assert_reconstructed_meshes_match(scene: &VoxelCollisionScene, context: &str) {
    let fresh = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        scene.voxel_size(),
        scene.chunk_size(),
        scene.material_voxels(),
        scene.mesh_options().clone(),
    )
    .unwrap();
    let meshes = |scene: &VoxelCollisionScene| {
        scene
            .mesh_chunks()
            .map(|chunk| (chunk.chunk, chunk.content_hash, chunk.field_hash))
            .collect::<Vec<_>>()
    };
    assert_eq!(meshes(scene), meshes(&fresh), "{context}");
    assert_eq!(
        scene.multi_loop_cells(),
        fresh.multi_loop_cells(),
        "{context}"
    );
}

fn solid_slab(mode: SurfaceMode) -> VoxelCollisionScene {
    // x 0..16, y 0..6, z 0..6: two chunks along x, one along y and z.
    let voxels = (0..16).flat_map(|x| {
        (0..6).flat_map(move |y| {
            (0..6).map(move |z| MaterialVoxel {
                state: 0,
                address: [x, y, z],
                material_slot: 1,
            })
        })
    });
    VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK as u32,
        voxels,
        SurfaceMeshOptions {
            mode,
            ..SurfaceMeshOptions::default()
        },
    )
    .unwrap()
}

#[test]
fn reconstructed_surface_edits_two_cells_from_a_boundary_match_a_fresh_build() {
    // Found in #8739 review: clearing [6,3,3] changed chunk [1,0,0]'s Dual
    // Contouring mesh, because each chunk's payload carried every halo vertex.
    for mode in [SurfaceMode::DualContouring, SurfaceMode::MarchingCubes] {
        for address in [[6, 3, 3], [7, 3, 3], [8, 3, 3], [9, 3, 3], [7, 5, 5]] {
            let mut scene = solid_slab(mode);
            VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address }]).unwrap();
            assert_reconstructed_meshes_match(&scene, &format!("{mode:?} clear {address:?}"));
        }
    }
}

#[test]
fn random_reconstructed_surface_edits_match_a_fresh_build() {
    for mode in [SurfaceMode::DualContouring, SurfaceMode::MarchingCubes] {
        let mut scene = solid_slab(mode);
        let mut rng = Lcg(0x8739);
        for step in 0..60 {
            let address = [rng.next(18) - 1, rng.next(8) - 1, rng.next(8) - 1];
            let edit = if rng.next(2) == 0 {
                VoxelEdit::Clear { address }
            } else {
                VoxelEdit::Set {
                    address,
                    material_slot: 1 + rng.next(2) as u16,
                }
            };
            if let Err(error) = VoxelEditService::apply(&mut scene, &[edit]) {
                // Setting a voxel to what it already holds changes nothing.
                assert!(format!("{error:?}").contains("NoChanges"), "{error:?}");
                continue;
            }
            assert_reconstructed_meshes_match(&scene, &format!("{mode:?} step {step} {edit:?}"));
        }
    }
}

/// A chunk of rock with random hollows, `seed` choosing them.
fn rock(seed: u64) -> VoxelChunkPayload {
    let volume = (CHUNK * CHUNK * CHUNK) as usize;
    let mut random = Lcg(seed);
    let slots = (0..volume)
        .map(|_| if random.next(3) == 0 { 0 } else { 1 })
        .collect();
    VoxelChunkPayload::new([CHUNK as u32; 3], slots)
}

/// Whether `deferred` shows the same voxels, meshes and collision as `sync`.
fn assert_same_scene(deferred: &VoxelCollisionScene, sync: &VoxelCollisionScene, context: &str) {
    assert_eq!(
        deferred.material_voxels(),
        sync.material_voxels(),
        "{context}"
    );
    let meshes = |scene: &VoxelCollisionScene| {
        scene
            .mesh_chunks()
            .map(|chunk| (chunk.chunk, chunk.content_hash, chunk.field_hash))
            .collect::<Vec<_>>()
    };
    assert_eq!(meshes(deferred), meshes(sync), "{context}");
    for scene in [deferred, sync] {
        let summed: u64 = scene
            .mesh_chunks()
            .map(|chunk| chunk.multi_loop_cells.len() as u64)
            .sum();
        assert_eq!(scene.multi_loop_cells(), summed, "{context}");
    }
    assert_eq!(
        deferred.collider_chunk_count(),
        sync.collider_chunk_count(),
        "{context}"
    );
    for x in (-2..34).step_by(3) {
        for z in (-2..26).step_by(5) {
            let origin = [x as f64 + 0.5, 30.0, z as f64 + 0.5];
            assert_eq!(
                deferred.raycast(origin, [0.0, -1.0, 0.0], 40.0),
                sync.raycast(origin, [0.0, -1.0, 0.0], 40.0),
                "{context}: ray at {origin:?}"
            );
        }
    }
}

#[test]
fn a_deferred_residency_change_installs_what_a_synchronous_one_builds() {
    for mode in [SurfaceMode::GreedyCubes, SurfaceMode::DualContouring] {
        let empty = || {
            VoxelCollisionScene::from_material_voxels_with_mesh_options(
                1.0,
                CHUNK as u32,
                [],
                SurfaceMeshOptions {
                    mode,
                    ..SurfaceMeshOptions::default()
                },
            )
            .unwrap()
        };
        let (mut sync, mut deferred) = (empty(), empty());
        let admit = |x: i64, y: i64, z: i64, seed: u64| VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::new(x, y, z),
            payload: rock(seed),
        };
        let evict = |x: i64, y: i64, z: i64| VoxelChunkResidencyOperation::Evict {
            chunk: VoxelChunkIdentity::new(x, y, z),
        };
        let mut seed = 0;
        let mut block = Vec::new();
        for x in 0..3 {
            for y in 0..2 {
                for z in 0..2 {
                    seed += 1;
                    block.push(admit(x, y, z, seed));
                }
            }
        }
        // A stream: a block, then a chunk at a time beside it, a chunk
        // evicted, and the same chunk admitted again with other rock.
        let steps = [
            block,
            vec![admit(3, 0, 0, 100)],
            vec![admit(3, 1, 0, 101), evict(0, 0, 0)],
            vec![evict(3, 0, 0)],
            vec![admit(3, 0, 0, 102)],
            vec![admit(0, 0, 0, 103), admit(0, 0, 2, 104)],
        ];
        for (index, operations) in steps.iter().enumerate() {
            let context = format!("{mode:?} step {index}");
            let sync_receipt = VoxelChunkResidencyService::apply(&mut sync, operations).unwrap();
            let shown = deferred.mesh_state();
            let colliders = deferred.collider_chunk_count();
            let (receipt, rebuild) =
                VoxelChunkResidencyService::apply_deferred(&mut deferred, operations.to_vec())
                    .unwrap();
            // The voxels are written now; meshes and colliders wait for the
            // install, and the projection revisions say so.
            assert_eq!(receipt.accepted_revision, sync_receipt.accepted_revision);
            assert_eq!(receipt.dirty_chunks, sync_receipt.dirty_chunks, "{context}");
            assert_eq!(receipt.projections.collision(), receipt.revision_before);
            assert_eq!(receipt.projections.mesh(), receipt.revision_before);
            assert_eq!(receipt.rebuilt_mesh_chunks, 0);
            assert_eq!(deferred.material_voxels(), sync.material_voxels());
            assert_eq!(deferred.mesh_state(), shown, "{context}");
            assert_eq!(deferred.collider_chunk_count(), colliders, "{context}");
            assert!(rebuild.changed_chunks().count() > 0);
            rebuild.install(&mut deferred).unwrap();
            assert_ne!(deferred.mesh_state(), shown, "{context}");
            assert_eq!(
                deferred.projection_revisions().collision(),
                deferred.source_revision()
            );
            assert_same_scene(&deferred, &sync, &context);
        }

        // Changes made one after another before any installs: each installs
        // in order, the scene showing the voxels up to it, and the last
        // leaves the scene as a synchronous one does.
        let queued = [
            vec![admit(4, 0, 0, 300), evict(3, 1, 0)],
            vec![admit(4, 0, 1, 301)],
            vec![evict(4, 0, 0), admit(3, 1, 0, 302)],
        ];
        let mut rebuilds = Vec::new();
        for operations in &queued {
            VoxelChunkResidencyService::apply(&mut sync, operations).unwrap();
            let (receipt, rebuild) =
                VoxelChunkResidencyService::apply_deferred(&mut deferred, operations.to_vec())
                    .unwrap();
            rebuilds.push((receipt.accepted_revision, rebuild));
        }
        let last = rebuilds.len() - 1;
        for (index, (accepted, rebuild)) in rebuilds.into_iter().enumerate() {
            rebuild.install(&mut deferred).unwrap();
            let shown = deferred.projection_revisions().collision();
            assert_eq!(
                shown,
                if index == last {
                    deferred.source_revision()
                } else {
                    accepted
                }
            );
        }
        assert_same_scene(&deferred, &sync, &format!("{mode:?} queued"));

        // A change made before the install: the install rebuilds its chunks
        // from the voxels as they are now.
        let operations = [admit(1, 0, 2, 200)];
        VoxelChunkResidencyService::apply(&mut sync, &operations).unwrap();
        let (_, rebuild) =
            VoxelChunkResidencyService::apply_deferred(&mut deferred, operations.to_vec()).unwrap();
        let edit = [VoxelEdit::Clear {
            address: [CHUNK + 1, 1, 2 * CHUNK + 1],
        }];
        let _ = VoxelEditService::apply(&mut sync, &edit);
        let _ = VoxelEditService::apply(&mut deferred, &edit);
        rebuild.install(&mut deferred).unwrap();
        assert_same_scene(&deferred, &sync, &format!("{mode:?} edit before install"));
    }
}

#[test]
fn a_deferred_change_still_building_installs_into_the_frame_a_rebase_moved_to() {
    for mode in [SurfaceMode::GreedyCubes, SurfaceMode::DualContouring] {
        let admit = |x: i64, y: i64, z: i64, seed: u64| VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::new(x, y, z),
            payload: rock(seed),
        };
        let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            CHUNK as u32,
            [],
            SurfaceMeshOptions::with_mode(mode),
        )
        .unwrap();
        let block: Vec<_> = (0..2)
            .flat_map(|x| (0..2).map(move |z| admit(x, 0, z, (x * 2 + z) as u64)))
            .collect();
        VoxelChunkResidencyService::apply(&mut scene, &block).unwrap();
        scene.set_coarse_meshes(true);
        let arrival = [admit(2, 0, 0, 20), admit(2, 0, 1, 21), admit(3, 1, 1, 22)];
        let target = core_space::WorldOrigin::new([3 * CHUNK + 5, -2, 11]);
        let rebase = |scene: &VoxelCollisionScene| {
            let mut origin = WorldOriginState::default();
            let prepared = WorldOriginRebaseService
                .prepare(
                    &origin,
                    WorldOriginRebaseRequest {
                        target_origin: target,
                        entities: Vec::new(),
                        exclude_outside_envelope: false,
                    },
                )
                .unwrap();
            WorldOriginRebaseService
                .commit(&mut origin, scene, &prepared)
                .unwrap()
                .0
        };

        // Installed before the rebase, as a commit that waited would.
        let mut settled = scene.clone();
        let (_, rebuild) =
            VoxelChunkResidencyService::apply_deferred(&mut settled, arrival.to_vec()).unwrap();
        rebuild.install(&mut settled).unwrap();
        let settled = rebase(&settled);

        // Still building when the rebase commits, installed after it.
        let (_, rebuild) =
            VoxelChunkResidencyService::apply_deferred(&mut scene, arrival.to_vec()).unwrap();
        let mut straddled = rebase(&scene);
        rebuild.install(&mut straddled).unwrap();

        let context = format!("{mode:?}");
        assert_same_scene(&straddled, &settled, &context);
        let placed = |scene: &VoxelCollisionScene| {
            scene
                .mesh_chunks()
                .map(|chunk| (chunk.chunk, chunk.translation))
                .collect::<Vec<_>>()
        };
        assert_eq!(placed(&straddled), placed(&settled), "{context}");
        // The worker's build installed, coarse meshes and all, rather than
        // one made again on the caller's thread, which leaves them stale.
        assert!(!straddled.has_stale_coarse_meshes(), "{context}");
        for chunk in settled.mesh_chunks() {
            let coarse = |scene: &VoxelCollisionScene| {
                scene
                    .coarse_mesh(chunk.chunk)
                    .map(|mesh| (mesh.content_hash, mesh.translation))
            };
            assert_eq!(
                coarse(&straddled),
                coarse(&settled),
                "{context} {:?}",
                chunk.chunk
            );
        }
        // A ray in the new frame meets the arrival where it stands.
        let local = |x: i64, z: i64| {
            [
                (x - target.cell()[0]) as f64 + 0.5,
                40.0 - target.cell()[1] as f64,
                (z - target.cell()[2]) as f64 + 0.5,
            ]
        };
        let hit = straddled
            .raycast(local(2 * CHUNK + 3, CHUNK + 3), [0.0, -1.0, 0.0], 80.0)
            .unwrap();
        assert_eq!(hit.voxel[0].div_euclid(CHUNK), 2, "{context}");
    }
}

/// Whether every meshed chunk of `scene` keeps the coarse mesh built from
/// its voxels now, and its count and hash match a scene built in one pass.
fn assert_coarse_meshes_current(scene: &VoxelCollisionScene, context: &str) {
    assert!(!scene.has_stale_coarse_meshes(), "{context}");
    for chunk in scene.mesh_chunks() {
        let kept = scene
            .coarse_mesh(chunk.chunk)
            .unwrap_or_else(|| panic!("{context}: {:?} has no coarse mesh", chunk.chunk));
        let built = scene.coarse_mesh_chunk(chunk.chunk).unwrap().unwrap();
        assert_eq!(**kept, built, "{context}: {:?}", chunk.chunk);
    }
    let fresh =
        VoxelCollisionScene::from_material_voxels(1.0, CHUNK as u32, scene.material_voxels())
            .unwrap();
    assert_eq!(
        scene.solid_voxel_count(),
        fresh.solid_voxel_count(),
        "{context}"
    );
}

#[test]
fn kept_coarse_meshes_follow_deferred_and_synchronous_changes() {
    let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK as u32,
        [],
        SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring),
    )
    .unwrap();
    let admit = |x: i64, y: i64, z: i64, seed: u64| VoxelChunkResidencyOperation::Admit {
        chunk: VoxelChunkIdentity::new(x, y, z),
        payload: rock(seed),
    };
    let evict = |x: i64, y: i64, z: i64| VoxelChunkResidencyOperation::Evict {
        chunk: VoxelChunkIdentity::new(x, y, z),
    };
    let block: Vec<_> = (0..3)
        .flat_map(|x| (0..2).map(move |z| (x, z)))
        .map(|(x, z)| admit(x, 0, z, (x * 2 + z) as u64))
        .collect();
    VoxelChunkResidencyService::apply(&mut scene, &block).unwrap();
    assert!(scene.coarse_mesh([0, 0, 0]).is_none());
    scene.set_coarse_meshes(true);
    assert_coarse_meshes_current(&scene, "kept");

    // A deferred change builds the coarse meshes it reaches with its
    // meshes: until it installs the scene shows the old ones.
    let operations = [admit(3, 0, 0, 10), evict(0, 0, 1)];
    let before = scene.coarse_mesh([2, 0, 0]).cloned();
    let (_, rebuild) =
        VoxelChunkResidencyService::apply_deferred(&mut scene, operations.to_vec()).unwrap();
    assert_eq!(scene.coarse_mesh([2, 0, 0]).cloned(), before);
    assert!(scene.coarse_mesh([3, 0, 0]).is_none());
    rebuild.install(&mut scene).unwrap();
    assert_coarse_meshes_current(&scene, "deferred");

    // A synchronous change drops the coarse meshes it reaches; a follow-up
    // builds them off the caller's thread.
    let state = scene.mesh_state();
    VoxelChunkResidencyService::apply(&mut scene, &[admit(1, 0, 2, 11)]).unwrap();
    assert!(scene.has_stale_coarse_meshes());
    assert!(scene.coarse_mesh([1, 0, 1]).is_none());
    assert!(scene.coarse_mesh([3, 0, 0]).is_some());
    // A consumer is told which chunks lost theirs.
    assert!(scene
        .dirty_chunks_since(state)
        .unwrap()
        .contains(&[2, 0, 1]));
    VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::Clear {
            address: [CHUNK + 2, 2, 2],
        }],
    )
    .unwrap();
    let follow_up = DeferredChunkRebuild::coarse(&mut scene).unwrap();
    assert!(DeferredChunkRebuild::coarse(&mut scene).is_none());
    let state = scene.mesh_state();
    follow_up.install(&mut scene).unwrap();
    assert!(scene
        .dirty_chunks_since(state)
        .unwrap()
        .contains(&[1, 0, 1]));
    assert_coarse_meshes_current(&scene, "synchronous");

    // A deferred change takes over the coarse meshes a synchronous one left.
    VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [2, 2, 2] }]).unwrap();
    assert!(scene.has_stale_coarse_meshes());
    let (_, rebuild) =
        VoxelChunkResidencyService::apply_deferred(&mut scene, vec![evict(2, 0, 1)]).unwrap();
    assert!(!scene.has_stale_coarse_meshes());
    rebuild.install(&mut scene).unwrap();
    assert_coarse_meshes_current(&scene, "taken over");

    // Dropping them keeps none.
    scene.set_coarse_meshes(false);
    assert!(scene.coarse_mesh([0, 0, 0]).is_none());
    VoxelEditService::apply(&mut scene, &[VoxelEdit::Clear { address: [3, 2, 3] }]).unwrap();
    assert!(!scene.has_stale_coarse_meshes());
}

#[test]
fn a_queued_field_refresh_keeps_the_mesh_an_earlier_queued_change_installed() {
    // Found in #10327 review: with distance fields, a cube chunk's field
    // reaches its diagonal neighbour, whose mesh it does not touch. A later
    // queued change refreshed that neighbour's field on the mesh it was
    // prepared from and, installed after the earlier change, put the old
    // geometry back.
    let one_voxel = |chunk: [i64; 3], x: usize| {
        let mut cells = vec![0; (CHUNK * CHUNK * CHUNK) as usize];
        cells[x + CHUNK as usize * (1 + CHUNK as usize)] = 1;
        VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::from_array(chunk),
            payload: VoxelChunkPayload::new([CHUNK as u32; 3], cells),
        }
    };
    let mut deferred = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK as u32,
        [],
        SurfaceMeshOptions {
            mode: SurfaceMode::GreedyCubes,
            distance_fields: true,
            ..SurfaceMeshOptions::default()
        },
    )
    .unwrap();
    VoxelChunkResidencyService::apply(
        &mut deferred,
        &[one_voxel([0, 0, 0], 1), one_voxel([1, 0, 1], 1)],
    )
    .unwrap();
    let mut sync = deferred.clone();
    let first = [one_voxel([0, 0, 0], 2)];
    let second = [one_voxel([1, 0, 1], 2)];
    VoxelChunkResidencyService::apply(&mut sync, &first).unwrap();
    VoxelChunkResidencyService::apply(&mut sync, &second).unwrap();
    let (_, first) =
        VoxelChunkResidencyService::apply_deferred(&mut deferred, first.to_vec()).unwrap();
    let (_, second) =
        VoxelChunkResidencyService::apply_deferred(&mut deferred, second.to_vec()).unwrap();
    first.install(&mut deferred).unwrap();
    second.install(&mut deferred).unwrap();
    assert_same_scene(&deferred, &sync, "queued field refresh");
}

#[test]
fn a_queued_field_refresh_reaches_a_mesh_an_earlier_queued_change_admitted() {
    // Found in #10327 review: a later queued change read no mesh for a chunk
    // an earlier queued change admits, so it carried no field for it, and
    // the admitted chunk kept a field that missed the later change's rock.
    let one_voxel = |chunk: [i64; 3], [x, y, z]: [usize; 3]| {
        let mut cells = vec![0; (CHUNK * CHUNK * CHUNK) as usize];
        cells[x + CHUNK as usize * (y + CHUNK as usize * z)] = 1;
        VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::from_array(chunk),
            payload: VoxelChunkPayload::new([CHUNK as u32; 3], cells),
        }
    };
    let mut deferred = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK as u32,
        [],
        SurfaceMeshOptions {
            mode: SurfaceMode::GreedyCubes,
            distance_fields: true,
            ..SurfaceMeshOptions::default()
        },
    )
    .unwrap();
    VoxelChunkResidencyService::apply(&mut deferred, &[one_voxel([1, 0, 1], [1, 1, 1])]).unwrap();
    let mut sync = deferred.clone();
    let first = [one_voxel([0, 0, 0], [1, 1, 1])];
    let second = [one_voxel([1, 0, 1], [0, 1, 0])];
    VoxelChunkResidencyService::apply(&mut sync, &first).unwrap();
    VoxelChunkResidencyService::apply(&mut sync, &second).unwrap();
    let (_, first) =
        VoxelChunkResidencyService::apply_deferred(&mut deferred, first.to_vec()).unwrap();
    let (_, second) =
        VoxelChunkResidencyService::apply_deferred(&mut deferred, second.to_vec()).unwrap();
    first.install(&mut deferred).unwrap();
    second.install(&mut deferred).unwrap();
    assert_same_scene(&deferred, &sync, "queued field refresh on an admitted mesh");
}
