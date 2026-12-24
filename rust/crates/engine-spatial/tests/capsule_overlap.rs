//! A capsule overlaps solid cube voxels however deep it lies in them: a
//! solid chunk's collider is a few merged boxes, and a capsule well inside
//! one is still in collision (#9672). It overlaps a mesh also where its axis
//! goes through the seam of two triangles (#12566).

use core_space::WorldPos;
use engine_spatial::{
    CharacterCapsule, ContactPose, ContactShape, StaticMeshAssetId, StaticMeshColliderAsset,
    StaticMeshColliderInstance, StaticMeshInstanceId, StaticMeshTransform, VoxelChunkIdentity,
    VoxelChunkPayload, VoxelChunkResidencyOperation, VoxelChunkResidencyService,
    VoxelCollisionScene,
};

const EDGE: usize = 16;
const STONE_TOP: f64 = 8.0;
const HALF_HEIGHT: f64 = 0.575;
const RADIUS: f64 = 0.3;

/// One admitted 16³ chunk of stone below y = 8, air above.
fn stone() -> VoxelCollisionScene {
    let mut scene =
        VoxelCollisionScene::from_material_voxels(1.0, EDGE as u32, std::iter::empty()).unwrap();
    let mut slots = vec![0u16; EDGE * EDGE * EDGE];
    for z in 0..EDGE {
        for y in 0..STONE_TOP as usize {
            for x in 0..EDGE {
                slots[x + EDGE * (y + EDGE * z)] = 1;
            }
        }
    }
    VoxelChunkResidencyService::apply(
        &mut scene,
        &[VoxelChunkResidencyOperation::Admit {
            chunk: VoxelChunkIdentity::from_array([0, 0, 0]),
            payload: VoxelChunkPayload::new([EDGE as u32; 3], slots),
        }],
    )
    .unwrap();
    scene
}

fn overlaps(scene: &VoxelCollisionScene, x: f64, y: f64, z: f64) -> bool {
    scene
        .character_capsule_overlap(CharacterCapsule {
            center: WorldPos::new(x, y, z),
            half_height: HALF_HEIGHT,
            radius: RADIUS,
        })
        .unwrap()
        .is_some()
}

#[test]
fn a_capsule_buried_in_merged_stone_overlaps_it_and_one_above_does_not() {
    let scene = stone();
    assert!(overlaps(&scene, 8.5, 3.0, 8.5), "wholly inside the stone");
    assert!(overlaps(&scene, 8.5, 7.25, 8.5), "straddling its top face");
    assert!(!overlaps(&scene, 8.5, 9.0, 8.5), "just above it");
}

#[test]
fn every_capsule_reaching_into_the_stone_overlaps_it() {
    let scene = stone();
    let reach = HALF_HEIGHT + RADIUS;
    for xi in 0..32 {
        for zi in 0..32 {
            for yi in 0..30 {
                let (x, y, z) = (
                    0.25 + f64::from(xi) * 0.5,
                    0.05 + f64::from(yi) * 0.25,
                    0.25 + f64::from(zi) * 0.5,
                );
                assert_eq!(
                    overlaps(&scene, x, y, z),
                    y - reach < STONE_TOP,
                    "capsule at ({x}, {y}, {z})"
                );
            }
        }
    }
}

#[test]
fn a_capsule_beside_a_corner_or_edge_overlaps_only_within_its_radius() {
    let scene = stone();
    // Clear: the axis is 0.354 m from the stone's vertical edge, past the
    // radius, and 0.336 m from its top edge, past the rounded cap.
    assert!(
        !overlaps(&scene, -0.25, 3.0, -0.25),
        "beside the vertical edge"
    );
    assert!(!overlaps(&scene, -0.25, 8.8, 8.5), "beside the top edge");
    // Within the radius of the same edges.
    assert!(
        overlaps(&scene, -0.15, 3.0, -0.15),
        "touching the vertical edge"
    );
    assert!(overlaps(&scene, -0.15, 8.6, 8.5), "touching the top edge");
}

const SLAB_THICKNESS: f64 = 0.1;

/// A closed box of six by six metres, thin along `thin`, its corner there at
/// 1 and the others at -10. Each face is two triangles, cut along the one
/// diagonal or the other.
fn slab(thin: usize, other_diagonal: bool) -> VoxelCollisionScene {
    let (mut min, mut max) = ([-10.0; 3], [-4.0; 3]);
    (min[thin], max[thin]) = (1.0, 1.0 + SLAB_THICKNESS);
    let corners = (0..8)
        .map(|corner| {
            std::array::from_fn(|axis| {
                let side = if corner >> axis & 1 == 0 { min } else { max };
                side[axis]
            })
        })
        .collect();
    let faces: [[u32; 4]; 6] = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let triangles = faces
        .iter()
        .flat_map(|&[a, b, c, d]| {
            if other_diagonal {
                [[a, b, d], [b, c, d]]
            } else {
                [[a, b, c], [a, c, d]]
            }
        })
        .collect();
    let mut scene =
        VoxelCollisionScene::from_material_voxels(1.0, EDGE as u32, std::iter::empty()).unwrap();
    let asset = StaticMeshAssetId(1);
    scene
        .apply_static_mesh_residency(
            vec![StaticMeshColliderAsset::new(asset, corners, triangles).unwrap()],
            vec![StaticMeshColliderInstance {
                id: StaticMeshInstanceId(1),
                asset,
                transform: StaticMeshTransform::default(),
            }],
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
    scene
}

/// Whether the scene's contacts name what a line from `half` below to `half`
/// above `at` along `axis`, with a radius, is in, and by how much.
fn line_contact(
    scene: &VoxelCollisionScene,
    at: [f64; 3],
    axis: usize,
    half: f64,
    radius: Option<f64>,
) -> Option<f64> {
    let (mut a, mut b) = ([0.0; 3], [0.0; 3]);
    (a[axis], b[axis]) = (-half, half);
    let shape = match radius {
        Some(radius) => ContactShape::Capsule { a, b, radius },
        None => ContactShape::Segment { a, b },
    };
    let found = scene
        .overlap_contacts(shape, ContactPose::at(at), &[], true)
        .unwrap();
    found.first().map(|contact| contact.penetration_depth)
}

#[test]
fn a_line_through_the_seam_of_two_triangles_is_found_as_one_beside_it_is() {
    /// On both diagonals, on one of them, and on neither.
    const PLACES: [[f64; 2]; 4] = [[-7.0, -7.0], [-5.3, -5.3], [-5.3, -8.7], [-5.0, -8.0]];
    const HALF: f64 = 0.45;
    const RADIUS: f64 = 0.3;
    /// How far it moves along the slab's thin side at a time. Nothing here
    /// just touches a face.
    const STEP: f64 = 0.047;
    for thin in 0..3 {
        for other_diagonal in [false, true] {
            let scene = slab(thin, other_diagonal);
            for [u, v] in PLACES {
                for step in 0..50 {
                    // Rounded as a game's numbers are.
                    let along = f64::from((STEP * f64::from(step)) as f32);
                    let mut at = [0.0; 3];
                    (at[thin], at[(thin + 1) % 3], at[(thin + 2) % 3]) = (along, u, v);
                    let reaches =
                        |reach: f64| along + reach > 1.0 && along - reach < 1.0 + SLAB_THICKNESS;
                    let name = format!("{at:?}, thin along {thin}, diagonal {other_diagonal}");

                    let upright = reaches(RADIUS + if thin == 1 { HALF } else { 0.0 });
                    let capsule = CharacterCapsule {
                        center: WorldPos::new(at[0], at[1], at[2]),
                        half_height: HALF,
                        radius: RADIUS,
                    };
                    let overlap = scene.character_capsule_overlap(capsule).unwrap();
                    let contact = line_contact(&scene, at, 1, HALF, Some(RADIUS));
                    assert_eq!(overlap.is_some(), upright, "overlap at {name}");
                    assert_eq!(
                        scene.character_capsule_intersects(capsule).unwrap(),
                        upright,
                        "intersection at {name}"
                    );
                    assert_eq!(
                        contact,
                        overlap.map(|overlap| overlap.penetration_depth),
                        "contact at {name}"
                    );

                    // A capsule and a bare segment across the slab.
                    let across = line_contact(&scene, at, thin, HALF, Some(RADIUS));
                    assert_eq!(across.is_some(), reaches(HALF + RADIUS), "across at {name}");
                    let segment = line_contact(&scene, at, thin, HALF, None);
                    assert_eq!(segment.is_some(), reaches(HALF), "segment at {name}");
                }
            }
        }
    }
}
