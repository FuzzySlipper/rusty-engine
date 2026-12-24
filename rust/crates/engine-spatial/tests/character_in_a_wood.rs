//! A character among the static colliders of a wide scene (#12448).

use core_math::{Vec2, Vec3};
use engine_spatial::{
    CharacterControllerCommand, CharacterControllerConfig, CharacterControllerService,
    CharacterMotion, CharacterStepSubject, CharacterSurroundings, StaticMeshAssetId,
    StaticMeshColliderAsset, StaticMeshColliderInstance, StaticMeshInstanceId, StaticMeshTransform,
    VoxelCollisionScene,
};

const TICK: f32 = 1.0 / 60.0;
const GROUND: StaticMeshAssetId = StaticMeshAssetId(1);
const TRUNK: StaticMeshAssetId = StaticMeshAssetId(2);
/// Metres from one tree to the next.
const APART: f64 = 4.0;

/// A box around `[x, y, z]`.
fn block(id: StaticMeshAssetId, half: [f64; 3]) -> StaticMeshColliderAsset {
    let corner = |at: usize| {
        std::array::from_fn(|axis| {
            if at >> axis & 1 == 1 {
                half[axis]
            } else {
                -half[axis]
            }
        })
    };
    let quads = [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ];
    let triangles = quads
        .into_iter()
        .flat_map(|[a, b, c, d]| [[a, b, c], [a, c, d]]);
    StaticMeshColliderAsset::new(id, (0..8).map(corner).collect(), triangles.collect()).unwrap()
}

/// `across` by `across` trees around the middle, on level ground.
fn wood(across: u64) -> VoxelCollisionScene {
    let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
    let place = |id, asset, translation| StaticMeshColliderInstance {
        id: StaticMeshInstanceId(id),
        asset,
        transform: StaticMeshTransform {
            translation,
            ..StaticMeshTransform::IDENTITY
        },
    };
    let from = (across as f64 - 1.0) * -0.5 * APART;
    let trees = (0..across * across).map(|tree| {
        let at = |place: u64| from + place as f64 * APART;
        place(tree + 2, TRUNK, [at(tree / across), 3.0, at(tree % across)])
    });
    let reach = APART * across as f64;
    scene
        .replace_static_mesh_colliders(
            [
                block(GROUND, [reach, 0.5, reach]),
                block(TRUNK, [0.2, 3.0, 0.2]),
            ],
            std::iter::once(place(1, GROUND, [0.0, -0.5, 0.0])).chain(trees),
        )
        .unwrap();
    scene
}

/// What a step costs among trees: run it in release with
/// `--ignored --nocapture`.
#[test]
#[ignore = "timing measurement"]
fn measure_a_step_among_trees() {
    for across in [2, 10, 38, 100] {
        let scene = wood(across);
        let config = CharacterControllerConfig::responsive_fps();
        let mut service = CharacterControllerService::default();
        let y = config.shape.standing_height * 0.5 + config.shape.contact_skin;
        let mut subject = CharacterStepSubject {
            position: Vec3::new(1.0, y, 1.0),
            motion: CharacterMotion::at_rest(y),
        };
        let mut taken = Vec::new();
        for step in 0..3_000_u64 {
            // To and fro between the trees.
            let ahead = if step / 60 % 2 == 0 { 0.5 } else { -0.5 };
            let command = CharacterControllerCommand {
                planar_intent: Vec2::new(0.0, ahead),
                ..CharacterControllerCommand::idle(TICK, step + 1)
            };
            let surroundings = CharacterSurroundings::default();
            let started = std::time::Instant::now();
            let receipt = service
                .step(&scene, &config, subject, command, surroundings)
                .unwrap();
            taken.push(started.elapsed().as_secs_f64() * 1.0e6);
            subject = CharacterStepSubject {
                position: receipt.position_after,
                motion: receipt.motion_after,
            };
        }
        taken.sort_by(f64::total_cmp);
        println!(
            "{} trees: median {:.1} us, p99 {:.1}",
            across * across,
            taken[1_500],
            taken[2_970]
        );
    }
}
