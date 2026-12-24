//! What a character step costs among broken voxels: stuck in rubble, in a
//! blasted wall, and walking over what fell. Timings are observations, not
//! gates.
use core_math::{Vec2, Vec3};
use engine_spatial::{
    CharacterControllerCommand, CharacterControllerConfig, CharacterControllerService,
    CharacterMotion, CharacterStepSubject, CharacterSurroundings, SurfaceMeshOptions, SurfaceMode,
    VoxelCollisionScene,
};
use std::time::Instant;

const CELL: f64 = 0.0625;
const FLOOR: i64 = 4;

/// The same for a cell every time, evenly in 0 to 1.
fn chance([x, y, z]: [i64; 3]) -> f64 {
    let mixed =
        x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663) ^ z.wrapping_mul(83_492_791);
    let mut hash = mixed as u64;
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((hash ^ (hash >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// Whether ragged balls every metre along a wall took a cell out of it.
fn blasted([x, y, z]: [i64; 3]) -> bool {
    (-2..=2).any(|ball| {
        let [dx, dy, dz] = [x as f64, y as f64 - 16.0, (z - ball * 16) as f64];
        (dx * dx + dy * dy + dz * dz).sqrt() / 11.0 + 0.35 * chance([x, y, z]) < 1.0
    })
}

type Solid = fn([i64; 3]) -> bool;

fn main() {
    let config = CharacterControllerConfig::responsive_fps();
    let (radius, height) = (config.shape.radius, config.shape.standing_height);
    println!("a character {height} m tall, {radius} m in radius; cells of {CELL} m");
    let places: [(&str, Solid, [f32; 3], bool); 6] = [
        ("whole stone", |_| true, [0.01, 0.0, 0.013], false),
        (
            "rubble, 8 in 10 solid",
            |at| chance(at) < 0.8,
            [0.01, 0.0, 0.013],
            false,
        ),
        (
            "rubble, half solid",
            |at| chance(at) < 0.5,
            [0.01, 0.0, 0.013],
            false,
        ),
        (
            "rubble, 1 in 10 solid",
            |at| chance(at) < 0.1,
            [0.01, 0.0, 0.013],
            false,
        ),
        (
            "a blasted wall",
            |at| at[0] >= -4 && !blasted(at),
            [0.12, 0.0, 0.5],
            false,
        ),
        (
            "over a rough heap",
            |at| (at[1] - FLOOR) as f64 <= 3.0 * chance(at),
            [0.01, 0.4, 0.013],
            true,
        ),
    ];
    println!("surface; place; answer; least ms; middle ms");
    for mode in [SurfaceMode::GreedyCubes, SurfaceMode::DualContouring] {
        for (name, solid, at, walks) in places {
            let cells = (-32..32)
                .flat_map(|x| (0..48).flat_map(move |y| (-32..32).map(move |z| [x, y, z])));
            let scene = VoxelCollisionScene::from_solid_voxels_with_mesh_options(
                CELL,
                32,
                cells.filter(|&at| at[1] < FLOOR || solid(at)),
                SurfaceMeshOptions::with_mode(mode),
            )
            .unwrap();
            let stands = (FLOOR as f64 * CELL) as f32 + height / 2.0 + 0.02;
            let mut service = CharacterControllerService::default();
            let position = Vec3::new(at[0], stands + at[1], at[2]);
            let mut subject = CharacterStepSubject {
                position,
                motion: CharacterMotion::at_rest(position.y),
            };
            let mut took = Vec::new();
            let mut answer = String::new();
            for step in 0..if walks { 24 } else { 15 } {
                let mut command = CharacterControllerCommand::idle(1.0 / 60.0, step + 1);
                if walks {
                    command.planar_intent = Vec2::new(0.0, 1.0);
                }
                let started = Instant::now();
                let result = service.step(
                    &scene,
                    &config,
                    subject,
                    command,
                    CharacterSurroundings::default(),
                );
                took.push(started.elapsed().as_secs_f64() * 1.0e3);
                answer = match result {
                    Ok(receipt) => {
                        if walks {
                            subject.position = receipt.position_after;
                            subject.motion = receipt.motion_after;
                        }
                        format!(
                            "at {:?}, {} passes",
                            receipt.position_after, receipt.recovery_passes
                        )
                    }
                    Err(error) => error.to_string(),
                };
            }
            took.sort_by(f64::total_cmp);
            println!(
                "{mode:?}; {name}; {answer}; {:.3}; {:.3}",
                took[0],
                took[took.len() / 2],
            );
        }
    }
}
