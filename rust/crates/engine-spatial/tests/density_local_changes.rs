//! An edit remeshes and recollides only the part of a chunk it reaches
//! (#12177). These tests check that the scene it leaves is the one a full
//! reconstruction of the same voxels, densities and crossings gives: the same
//! surface, normals, occlusion, materials and owners, and the same answers
//! from collision.
use std::collections::BTreeSet;

use core_space::{WorldPos, WorldVec};
use engine_spatial::{
    CharacterCapsule, MaterialSurface, MaterialVoxel, SurfaceCharacter, SurfaceMaterials,
    SurfaceMeshOptions, SurfaceMode, VertexPlacement, VoxelChunkIdentity, VoxelChunkPayload,
    VoxelChunkResidencyOperation, VoxelChunkResidencyService, VoxelCollisionScene,
    VoxelDensityApplyError, VoxelDensityEdit, VoxelDensityEditService, VoxelDensityOperation,
    VoxelDensityRejection, VoxelDensityShape, VoxelEdit, VoxelEditService,
};

const VOXEL: f64 = 0.125;
const CHUNK: i64 = 16;
/// Two chunks along each axis: a floor, a ceiling and a wall that crosses
/// every seam.
const SIZE: [i64; 3] = [32, 32, 32];
const FLOOR: u16 = 1;
const PANEL: u16 = 2;
const SCORCH: u16 = 3;
const GLASS: u16 = 4;

/// Deterministic pseudo-random sequence for repeatable workloads.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }

    fn within(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.below(1 << 20) as f64 / f64::from(1 << 20)
    }
}

fn options() -> SurfaceMeshOptions {
    SurfaceMeshOptions {
        mode: SurfaceMode::DualContouring,
        vertex_occlusion: 0.42,
        distance_fields: true,
        materials: SurfaceMaterials::new([(FLOOR, 0.0), (PANEL, 0.0), (SCORCH, 0.08)].map(
            |(slot, roughness)| {
                (
                    slot,
                    MaterialSurface {
                        mode: SurfaceMode::DualContouring,
                        character: SurfaceCharacter {
                            placement: VertexPlacement::Sharp,
                            crease_angle_degrees: 35.0,
                            roughness,
                        },
                    },
                )
            },
        ))
        .unwrap(),
        ..SurfaceMeshOptions::default()
    }
}

/// The wall is `WALL` voxels thick from x = 12, so it stands on both sides of
/// the seam at x = 16.
const WALL: std::ops::Range<i64> = 12..20;

fn room() -> VoxelCollisionScene {
    let [width, height, depth] = SIZE;
    let voxels = (0..depth).flat_map(move |z| {
        (0..height).flat_map(move |y| {
            (0..width).filter_map(move |x| {
                let slot = if y < 2 || y >= height - 2 {
                    FLOOR
                } else if WALL.contains(&x) {
                    if z % 8 == 7 && y > 20 {
                        GLASS
                    } else {
                        PANEL
                    }
                } else {
                    return None;
                };
                Some(MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: slot,
                })
            })
        })
    });
    VoxelCollisionScene::from_material_voxels_with_mesh_options(
        VOXEL,
        CHUNK as u32,
        voxels,
        options(),
    )
    .unwrap()
}

/// A full reconstruction of the same source: every chunk's mesh and collider
/// from the scene's voxels, densities and crossings.
fn reconstructed(scene: &VoxelCollisionScene) -> VoxelCollisionScene {
    let mut fresh = scene.clone();
    fresh
        .set_mesh_options(scene.mesh_options().clone())
        .unwrap();
    fresh
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

fn assert_matches_reconstruction(scene: &VoxelCollisionScene, context: &str) {
    let fresh = reconstructed(scene);
    assert_eq!(scene.solid_voxel_count(), fresh.solid_voxel_count());
    assert_eq!(scene.multi_loop_cells(), fresh.multi_loop_cells());
    assert_eq!(
        scene
            .mesh_chunks()
            .map(|mesh| mesh.chunk)
            .collect::<Vec<_>>(),
        fresh
            .mesh_chunks()
            .map(|mesh| mesh.chunk)
            .collect::<Vec<_>>(),
        "{context}"
    );
    for (mesh, whole) in scene.mesh_chunks().zip(fresh.mesh_chunks()) {
        let context = format!("{context}: chunk {:?}", mesh.chunk);
        let [of, all] = [mesh, whole].map(|chunk| chunk.triangles());
        assert_eq!(bits(&of.positions), bits(&all.positions), "{context}");
        assert_eq!(bits(&of.normals), bits(&all.normals), "{context}");
        assert_eq!(bits(&of.occlusion), bits(&all.occlusion), "{context}");
        assert_eq!(of.indices, all.indices, "{context}");
        assert_eq!(mesh.groups, whole.groups, "{context}");
        assert_eq!(of.triangle_owners, all.triangle_owners, "{context}");
        assert_eq!(mesh.multi_loop_cells, whole.multi_loop_cells, "{context}");
        assert_eq!(mesh.distance_field, whole.distance_field, "{context}");
        // The rest: texture coordinates, bounds and hashes.
        assert!(mesh == whole, "{context}");
    }

    let everywhere = [[-1.0; 3], [5.0; 3]];
    let parts = |scene: &VoxelCollisionScene| {
        scene.collision_parts(everywhere[0], everywhere[1], usize::MAX)
    };
    assert!(parts(scene) == parts(&fresh), "{context}: collision parts");
    let extent = SIZE.map(|cells| cells as f64 * VOXEL);
    let mut random = Lcg(7);
    for probe in 0..200 {
        let origin: [f64; 3] = std::array::from_fn(|axis| random.within(0.3, extent[axis] - 0.3));
        let direction: [f64; 3] = std::array::from_fn(|_| random.within(-1.0, 1.0));
        assert_eq!(
            scene.raycast(origin, direction, 8.0),
            fresh.raycast(origin, direction, 8.0),
            "{context}: ray {probe} from {origin:?}"
        );
        assert_eq!(
            scene.contains_point(origin),
            fresh.contains_point(origin),
            "{context}: point {origin:?}"
        );
        let capsule = CharacterCapsule {
            center: WorldPos::new(origin[0], origin[1], origin[2]),
            half_height: 0.3,
            radius: 0.2,
        };
        assert_eq!(
            scene.character_capsule_intersects(capsule).unwrap(),
            fresh.character_capsule_intersects(capsule).unwrap(),
            "{context}: capsule at {origin:?}"
        );
        let sweep = WorldVec::new(direction[0], direction[1], direction[2]);
        let cast = |scene: &VoxelCollisionScene| {
            scene
                .cast_character_capsule(capsule, sweep, 0.01)
                .unwrap()
                .map(|hit| (hit.start_solid, hit.time_of_impact))
        };
        match (cast(scene), cast(&fresh)) {
            (None, None) => {}
            (Some((solid, at)), Some((whole_solid, whole_at))) => {
                assert_eq!(solid, whole_solid, "{context}: sweep from {origin:?}");
                assert!(
                    (at - whole_at).abs() < 1.0e-6,
                    "{context}: sweep from {origin:?} stops at {at}, not {whole_at}"
                );
            }
            (local, whole) => panic!("{context}: sweep from {origin:?}: {local:?} != {whole:?}"),
        }
    }
}

fn sphere(
    center: [f64; 3],
    radius: f64,
    operation: VoxelDensityOperation,
    material_slot: u16,
) -> VoxelDensityEdit {
    VoxelDensityEdit::Brush {
        shape: VoxelDensityShape::Sphere {
            center: center.map(|at| at * VOXEL),
            radius: radius * VOXEL,
        },
        operation,
        material_slot,
    }
}

/// A crater with its scorch one voxel farther out, in one batch.
fn shot(center: [f64; 3], radius: f64) -> [VoxelDensityEdit; 2] {
    [
        sphere(center, radius, VoxelDensityOperation::Subtract, SCORCH),
        sphere(center, radius + 1.0, VoxelDensityOperation::Paint, SCORCH),
    ]
}

/// Applies a batch; one that changes nothing is no change.
fn apply(scene: &mut VoxelCollisionScene, batch: &[VoxelDensityEdit]) {
    match VoxelDensityEditService::apply(scene, batch) {
        Ok(_) => {}
        Err(VoxelDensityApplyError::Rejected(VoxelDensityRejection::NoChanges)) => {}
        Err(error) => panic!("{error:?}"),
    }
}

#[test]
fn shots_paint_and_fills_match_a_full_reconstruction() {
    let near = WALL.start as f64;
    let mut scene = room();
    let steps: Vec<(&str, Vec<VoxelDensityEdit>)> = vec![
        ("a hit inside one chunk", shot([near, 8.3, 7.6], 2.0).into()),
        (
            "a second cut across the first",
            shot([near + 0.4, 9.9, 9.1], 2.5).into(),
        ),
        (
            "the same place again",
            shot([near + 1.5, 8.6, 8.0], 2.0).into(),
        ),
        ("a hit on a seam", shot([near, 16.0, 8.0], 2.0).into()),
        (
            "a hit where eight chunks meet",
            shot([16.0, 16.0, 16.0], 3.0).into(),
        ),
        (
            "a cut through the wall across chunks",
            shot([16.0, 14.0, 17.0], 6.5).into(),
        ),
        (
            "paint alone",
            vec![sphere(
                [near, 6.0, 20.0],
                3.0,
                VoxelDensityOperation::Paint,
                SCORCH,
            )],
        ),
        (
            "paint of the same solidity across a seam",
            vec![sphere(
                [near, 16.0, 26.0],
                3.0,
                VoxelDensityOperation::Paint,
                FLOOR,
            )],
        ),
        (
            "a fill of the first hit",
            vec![sphere(
                [near + 1.0, 8.3, 7.6],
                3.0,
                VoxelDensityOperation::Add,
                PANEL,
            )],
        ),
        (
            "smoothing over a cut's edge",
            vec![sphere(
                [near, 14.0, 11.0],
                3.0,
                VoxelDensityOperation::Smooth { strength: 0.6 },
                PANEL,
            )],
        ),
        (
            "a box cut across the crater",
            vec![VoxelDensityEdit::Brush {
                shape: VoxelDensityShape::Box {
                    min: [1.4, 1.1, 1.6],
                    max: [2.6, 2.2, 2.3],
                },
                operation: VoxelDensityOperation::Subtract,
                material_slot: SCORCH,
            }],
        ),
    ];
    for (context, batch) in &steps {
        apply(&mut scene, batch);
        assert_matches_reconstruction(&scene, context);
    }
}

#[test]
fn random_batches_and_voxel_edits_match_a_full_reconstruction() {
    let mut random = Lcg(12177);
    let mut scene = room();
    scene.set_noncollidable_materials(BTreeSet::from([GLASS]));
    for step in 0..16 {
        let batch: Vec<_> = (0..1 + random.below(3))
            .flat_map(|_| {
                let center = [
                    random.within(10.0, 22.0),
                    random.within(0.0, 32.0),
                    random.within(0.0, 32.0),
                ];
                let radius = random.within(0.6, 4.5);
                match random.below(6) {
                    0 => vec![sphere(center, radius, VoxelDensityOperation::Add, PANEL)],
                    1 => vec![sphere(center, radius, VoxelDensityOperation::Paint, FLOOR)],
                    2 => vec![sphere(
                        center,
                        radius,
                        VoxelDensityOperation::Smooth { strength: 0.5 },
                        PANEL,
                    )],
                    _ => shot(center, radius).into(),
                }
            })
            .collect();
        apply(&mut scene, &batch);
        if step % 4 == 3 {
            // Discrete edits remesh the part they reach as well.
            let address = [
                random.below(32) as i64,
                random.below(32) as i64,
                random.below(32) as i64,
            ];
            let edit = match scene.material_voxel(address) {
                Some(voxel) if step % 8 == 3 => VoxelEdit::Set {
                    address,
                    material_slot: match voxel.material_slot {
                        SCORCH => FLOOR,
                        _ => SCORCH,
                    },
                },
                Some(_) => VoxelEdit::Clear { address },
                None => VoxelEdit::Set {
                    address,
                    material_slot: [PANEL, GLASS][random.below(2) as usize],
                },
            };
            VoxelEditService::apply(&mut scene, &[edit]).unwrap();
        }
        assert_matches_reconstruction(&scene, &format!("step {step}"));
    }
}

#[test]
fn a_hit_beside_a_chunk_still_streaming_in_matches_a_full_reconstruction() {
    let mut scene = room();
    let chunk = VoxelChunkIdentity::new(0, 1, 0);
    let volume = (CHUNK * CHUNK * CHUNK) as usize;
    let mut payload = VoxelChunkPayload::new([CHUNK as u32; 3], vec![PANEL; volume]);
    payload.states = vec![0; volume];
    let (_, rebuild) = VoxelChunkResidencyService::apply_deferred(
        &mut scene,
        vec![VoxelChunkResidencyOperation::Replace { chunk, payload }],
    )
    .unwrap();
    // The chunk's mesh, and its neighbours', are still of the voxels before
    // it changed: the hit cannot build on them.
    apply(&mut scene, &shot([13.0, 15.0, 8.0], 3.0));
    rebuild.install(&mut scene).unwrap();
    assert_matches_reconstruction(&scene, "hit while streaming");
    apply(&mut scene, &shot([14.0, 17.0, 9.0], 3.0));
    assert_matches_reconstruction(&scene, "hit after streaming");
}

#[test]
fn a_character_passes_a_visible_opening_and_no_other_wall() {
    let capsule = |z: f64| CharacterCapsule {
        center: WorldPos::new(0.7, 1.2, z * VOXEL),
        half_height: 0.3,
        radius: 0.3,
    };
    let through = WorldVec::new(3.0, 0.0, 0.0);
    let mut scene = room();
    let stops = |scene: &VoxelCollisionScene, z: f64| {
        scene
            .cast_character_capsule(capsule(z), through, 0.0)
            .unwrap()
            .is_some()
    };
    assert!(stops(&scene, 16.0) && stops(&scene, 4.0));
    // Shots dig the opening a little at a time, across the seams at 16.
    for depth in [12.0, 14.0, 16.0, 18.0, 20.0] {
        for y in [5.5, 9.6, 13.7] {
            apply(&mut scene, &shot([depth, y, 16.0], 5.0));
        }
    }
    assert!(!stops(&scene, 16.0), "the opening is passable");
    assert!(stops(&scene, 4.0), "the wall beside it still stands");
    // What is drawn is open too: a ray down the capsule's axis meets nothing.
    assert_eq!(
        scene.raycast([0.7, 1.2, 16.0 * VOXEL], [1.0, 0.0, 0.0], 3.0),
        None
    );
    assert_matches_reconstruction(&scene, "opening");

    // Filled again, it stops the character.
    apply(
        &mut scene,
        &[VoxelDensityEdit::Brush {
            shape: VoxelDensityShape::Box {
                min: [1.5, 0.25, 0.5],
                max: [2.5, 3.75, 3.5],
            },
            operation: VoxelDensityOperation::Add,
            material_slot: PANEL,
        }],
    );
    assert!(stops(&scene, 16.0));
    assert_matches_reconstruction(&scene, "filled opening");
}

/// A hit keeps every chunk mesh it does not reach, by identity, and rebuilds
/// one chunk when it lands well inside it.
#[test]
fn a_hit_leaves_the_chunks_it_does_not_reach() {
    let mut scene = room();
    let before = scene.clone();
    apply(&mut scene, &shot([12.0, 8.0, 8.0], 1.5));
    for (mesh, old) in scene.mesh_chunks().zip(before.mesh_chunks()) {
        assert_eq!(
            std::ptr::eq(mesh, old),
            mesh.chunk != [0, 0, 0],
            "chunk {:?}",
            mesh.chunk
        );
    }
}

/// A flat face at x = 2.3 in chunks of two voxels, with an empty third chunk
/// along x whose near voxels its occlusion still reads.
fn face_two_chunks_from_empty() -> VoxelCollisionScene {
    let options = SurfaceMeshOptions {
        mode: SurfaceMode::DualContouring,
        vertex_occlusion: 0.42,
        materials: SurfaceMaterials::new([(
            PANEL,
            MaterialSurface {
                mode: SurfaceMode::DualContouring,
                character: SurfaceCharacter {
                    placement: VertexPlacement::Sharp,
                    crease_angle_degrees: 180.0,
                    roughness: 0.0,
                },
            },
        )])
        .unwrap(),
        ..SurfaceMeshOptions::default()
    };
    let mut scene =
        VoxelCollisionScene::from_material_voxels_with_mesh_options(VOXEL, 2, [], options).unwrap();
    let mut wall = VoxelChunkPayload::new([2; 3], [0, PANEL].repeat(4));
    wall.densities = [0.5, -2.0].repeat(4);
    let empty = VoxelChunkPayload::new([2; 3], vec![0; 8]);
    let admit = |x, payload| VoxelChunkResidencyOperation::Admit {
        chunk: VoxelChunkIdentity::new(x, 0, 0),
        payload,
    };
    VoxelChunkResidencyService::apply(
        &mut scene,
        &[admit(0, wall), admit(1, empty.clone()), admit(2, empty)],
    )
    .unwrap();
    scene
}

fn shade_of_first_chunk(scene: &VoxelCollisionScene) -> Vec<u32> {
    let mesh = scene.mesh_chunks().next().unwrap();
    assert_eq!(mesh.chunk, [0; 3]);
    bits(&mesh.triangles().occlusion)
}

#[test]
fn a_voxel_shades_a_face_two_small_chunks_away() {
    let mut scene = face_two_chunks_from_empty();
    let open = shade_of_first_chunk(&scene);
    let edit = VoxelEdit::Set {
        address: [4, 1, 1],
        material_slot: PANEL,
    };
    VoxelEditService::apply(&mut scene, &[edit]).unwrap();
    assert_ne!(open, shade_of_first_chunk(&reconstructed(&scene)));
    assert_matches_reconstruction(&scene, "voxel two chunks away");
}

#[test]
fn an_admitted_chunk_shades_a_face_two_small_chunks_away() {
    let mut scene = face_two_chunks_from_empty();
    let open = shade_of_first_chunk(&scene);
    let replace = VoxelChunkResidencyOperation::Replace {
        chunk: VoxelChunkIdentity::new(2, 0, 0),
        payload: VoxelChunkPayload::new([2; 3], vec![PANEL; 8]),
    };
    VoxelChunkResidencyService::apply(&mut scene, &[replace]).unwrap();
    assert_ne!(open, shade_of_first_chunk(&reconstructed(&scene)));
    assert_matches_reconstruction(&scene, "chunk two chunks away");
}

/// Chunks smaller than an edit's reach: it passes over whole chunks.
#[test]
fn random_batches_in_small_chunks_match_a_full_reconstruction() {
    for chunk in 1..=3 {
        let voxels = (0..10).flat_map(|z| {
            (0..10).flat_map(move |y| {
                (0..12)
                    .filter(move |x| y < 2 || (4..7).contains(x))
                    .map(move |x| MaterialVoxel {
                        state: 0,
                        address: [x, y, z],
                        material_slot: if y < 2 { FLOOR } else { PANEL },
                    })
            })
        });
        let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            VOXEL,
            chunk,
            voxels,
            options(),
        )
        .unwrap();
        let mut random = Lcg(12177);
        for step in 0..8 {
            let center = [
                random.within(3.0, 8.0),
                random.within(1.0, 9.0),
                random.within(1.0, 9.0),
            ];
            let radius = random.within(0.6, 2.0);
            let batch = match step % 4 {
                3 => vec![sphere(center, radius, VoxelDensityOperation::Add, PANEL)],
                _ => shot(center, radius).into(),
            };
            apply(&mut scene, &batch);
            assert_matches_reconstruction(&scene, &format!("chunks of {chunk}, step {step}"));
        }
    }
}
