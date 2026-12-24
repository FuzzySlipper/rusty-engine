//! A town in a valley that opens to the west, hills about it, a lake beside
//! it: what the weather passes over. Metres, y up, north −z.

use render_model::*;

use crate::support::{box_mesh, instance, material, payload, static_mesh, transform, Resources};

/// How far the land reaches each way.
const REACH: f32 = 26_000.0;
/// Quads a side: small ones at the town, wide ones at the hills.
const SIDE: u32 = 560;
const LAKE: [f32; 2] = [130.0, -820.0];
const LAKE_LEVEL: f32 = -7.0;

fn noise(x: f32, z: f32) -> f32 {
    let hash = |x: i32, z: i32| {
        let mut v = (x as u32).wrapping_mul(0x9E37_79B9) ^ (z as u32).wrapping_mul(0x85EB_CA6B);
        v ^= v >> 15;
        v = v.wrapping_mul(0xC2B2_AE35);
        v ^= v >> 13;
        (v >> 8) as f32 / 16_777_216.0
    };
    let (cx, cz) = (x.floor(), z.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fz) = (ease(x - cx), ease(z - cz));
    let (cx, cz) = (cx as i32, cz as i32);
    let near = hash(cx, cz) + (hash(cx + 1, cz) - hash(cx, cz)) * fx;
    let far = hash(cx, cz + 1) + (hash(cx + 1, cz + 1) - hash(cx, cz + 1)) * fx;
    near + (far - near) * fz
}

fn hills(x: f32, z: f32) -> f32 {
    let (mut sum, mut size, mut tall) = (0.0, 1.0 / 3_400.0, 1.0);
    for octave in 0..6 {
        let ridge = 1.0 - (2.0 * noise(x * size + octave as f32 * 17.3, z * size) - 1.0).abs();
        sum += tall * ridge * ridge;
        size *= 2.05;
        tall *= 0.44;
    }
    sum
}

/// The ground's height.
pub fn ground(x: f32, z: f32) -> f32 {
    let away = (x * x + z * z).sqrt();
    let step = |a: f32, b: f32, v: f32| {
        let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // The valley runs west from the town, narrowing.
    let across = (z - 260.0 * (x / 1_900.0).sin()).abs();
    let valley = step(420.0, 2_600.0, across) * 0.85 + 0.15 * step(1_800.0, 9_000.0, away);
    let rise = 330.0 * step(500.0, 12_000.0, away) + 130.0;
    let high = hills(x, z) * rise * valley.max(step(9_000.0, 15_000.0, away) * 0.8);
    let rolling = 9.0 * noise(x / 130.0, z / 130.0) * step(150.0, 900.0, away);
    let lake = ((x - LAKE[0]) / 520.0).powi(2) + ((z - LAKE[1]) / 270.0).powi(2);
    let basin = (1.0 - lake).max(-1.0) * 16.0;
    let dug = high + rolling;
    if lake < 2.0 {
        let share = step(2.0, 0.9, lake);
        dug * (1.0 - share) + (-basin).min(6.0) * share
    } else {
        dug
    }
}

fn step_down(at: f32) -> f32 {
    at.signum() * (at.abs().powf(2.6) * 0.965 + at.abs() * 0.035) * REACH
}

fn terrain() -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let place = |at: u32| step_down(2.0 * at as f32 / SIDE as f32 - 1.0);
    for j in 0..=SIDE {
        for i in 0..=SIDE {
            let (x, z) = (place(i), place(j));
            let reach = (x.abs().max(z.abs()) * 0.01).max(2.0);
            let slope = [
                (ground(x + reach, z) - ground(x - reach, z)) / (2.0 * reach),
                (ground(x, z + reach) - ground(x, z - reach)) / (2.0 * reach),
            ];
            let length = (1.0 + slope[0] * slope[0] + slope[1] * slope[1]).sqrt();
            positions.extend([x, ground(x, z), z]);
            normals.extend([-slope[0] / length, 1.0 / length, -slope[1] / length]);
            uvs.extend([warp(x), warp(z)]);
        }
    }
    let row = SIDE + 1;
    for j in 0..SIDE {
        for i in 0..SIDE {
            let at = j * row + i;
            indices.extend([at, at + row, at + 1, at + 1, at + row, at + row + 1]);
        }
    }
    let count = indices.len() as u32;
    payload(positions, normals, uvs, indices, &[(0, count)])
}

/// Where the ground's picture shows `at`: finer near the town.
fn warp(at: f32) -> f32 {
    0.5 + 0.5 * at.signum() * (at.abs() / REACH).powf(0.45)
}

const PICTURE: u32 = 2048;

/// Fields, woods and bare rock by height and slope.
pub fn picture() -> Vec<u8> {
    let unwarp = |t: f32| {
        let s = 2.0 * t - 1.0;
        s.signum() * s.abs().powf(1.0 / 0.45) * REACH
    };
    let mut pixels = Vec::with_capacity((PICTURE * PICTURE * 4) as usize);
    for j in 0..PICTURE {
        let z = unwarp((j as f32 + 0.5) / PICTURE as f32);
        for i in 0..PICTURE {
            let x = unwarp((i as f32 + 0.5) / PICTURE as f32);
            let away = (x * x + z * z).sqrt();
            let field = noise((x / 170.0).floor() * 3.7, (z / 120.0).floor() * 5.1);
            let grass = [
                0.115 + 0.10 * field,
                0.165 + 0.05 * field,
                0.055 + 0.01 * field,
            ];
            let wood = [0.035, 0.065, 0.028];
            let rock = [0.23, 0.215, 0.195];
            let woods = ((noise(x / 420.0 + 9.0, z / 420.0) * 0.7
                + noise(x / 90.0, z / 90.0) * 0.3
                - 0.47)
                * 9.0)
                .clamp(0.0, 1.0)
                * ((away - 260.0) / 200.0).clamp(0.0, 1.0);
            let bare =
                ((ground(x, z) - 330.0) / 160.0 + noise(x / 60.0, z / 60.0) - 0.5).clamp(0.0, 1.0);
            let grain = 0.86 + 0.28 * noise(x / 4.0, z / 4.0);
            for c in 0..3 {
                let green = grass[c] + (wood[c] - grass[c]) * woods;
                let light = (green + (rock[c] - green) * bare) * grain;
                pixels.push((light.powf(1.0 / 2.2) * 255.0) as u8);
            }
            pixels.push(255);
        }
    }
    pixels
}

/// Houses along two streets, a church and a market square.
fn houses() -> Vec<([f32; 3], f32, [f32; 3])> {
    let mut houses = Vec::new();
    for row in 0..9 {
        for side in [-1.0f32, 1.0] {
            for street in [0.0f32, 62.0, -62.0] {
                let x = -118.0 + 25.0 * row as f32 + 5.0 * noise(row as f32, street);
                let z = street + side * (13.0 + 3.0 * noise(row as f32 * 3.0, side));
                if street == 0.0 && (2..4).contains(&row) {
                    continue; // The market.
                }
                let tall = 5.0 + 4.5 * noise(row as f32 * 7.0 + side, street * 0.13);
                let turn = 8.0 * (noise(x, z) - 0.5);
                houses.push(([x, ground(x, z), z], turn, [15.0, tall, 9.5]));
            }
        }
    }
    houses
}

/// The land, defined and placed.
pub fn scene(resources: &mut Resources) -> Vec<RenderDiff> {
    let picture = resources.filtered_texture(
        "texture/land",
        [PICTURE, PICTURE],
        &picture(),
        TextureFilter::Linear,
        TextureWrap::Clamp,
    );
    let plain = |id: &str, color: [f32; 3], roughness: f32| RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            roughness,
            ..material(id, [color[0], color[1], color[2], 1.0], None)
        },
    };
    let mut ops = vec![
        RenderDiff::DefineTexture { texture: picture },
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                roughness: 0.95,
                ..material("material/land", [1.0; 4], Some("texture/land"))
            },
        },
        plain("material/plaster", [0.62, 0.57, 0.47], 0.9),
        plain("material/roof", [0.27, 0.12, 0.08], 0.85),
        plain("material/water", [0.012, 0.026, 0.030], 0.04),
        static_mesh("mesh/land", terrain(), "material/land"),
        static_mesh(
            "mesh/wall",
            box_mesh([-0.5, -0.4, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/plaster",
        ),
        static_mesh("mesh/roof", gable(), "material/roof"),
        static_mesh(
            "mesh/lake",
            box_mesh([-1.0, -0.1, -1.0], [1.0, 0.0, 1.0], |_| 0),
            "material/water",
        ),
        instance(100, None, "mesh/land", Transform::IDENTITY),
        instance(
            101,
            None,
            "mesh/lake",
            transform([LAKE[0], LAKE_LEVEL, LAKE[1]], 0.0, [640.0, 1.0, 400.0]),
        ),
    ];
    let mut handle = 200;
    let mut put =
        |ops: &mut Vec<RenderDiff>, mesh: &str, at: [f32; 3], turn: f32, size: [f32; 3]| {
            ops.push(instance(handle, None, mesh, transform(at, turn, size)));
            handle += 1;
        };
    for (at, turn, size) in houses() {
        put(&mut ops, "mesh/wall", at, turn, size);
        let eaves = [at[0], at[1] + size[1], at[2]];
        put(
            &mut ops,
            "mesh/roof",
            eaves,
            turn,
            [size[0] + 1.0, 4.6, size[2] + 1.4],
        );
    }
    let church = [-152.0, ground(-152.0, -14.0), -14.0];
    put(&mut ops, "mesh/wall", church, 0.0, [24.0, 11.0, 12.0]);
    put(
        &mut ops,
        "mesh/roof",
        [church[0], church[1] + 11.0, church[2]],
        0.0,
        [25.0, 8.0, 13.5],
    );
    let tower = [church[0] + 14.0, church[1], church[2]];
    put(&mut ops, "mesh/wall", tower, 0.0, [7.0, 25.0, 7.0]);
    put(
        &mut ops,
        "mesh/roof",
        [tower[0], tower[1] + 25.0, tower[2]],
        0.0,
        [7.8, 9.0, 7.8],
    );
    ops
}

/// A gable roof one metre each way, its ridge along x.
fn gable() -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let mut face = |corners: &[[f32; 3]]| {
        let edge = |a: usize, b: usize| [0, 1, 2].map(|i| corners[b][i] - corners[a][i]);
        let (u, v) = (edge(0, 1), edge(0, 2));
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let length = cross.iter().map(|c| c * c).sum::<f32>().sqrt();
        let base = (positions.len() / 3) as u32;
        for corner in corners {
            positions.extend(corner);
            normals.extend(cross.map(|c| c / length));
            uvs.extend([corner[0], corner[2]]);
        }
        for at in 2..corners.len() as u32 {
            indices.extend([base, base + at - 1, base + at]);
        }
    };
    let (w, e) = (-0.5, 0.5);
    face(&[[w, 0.0, 0.5], [e, 0.0, 0.5], [e, 1.0, 0.0], [w, 1.0, 0.0]]);
    face(&[[e, 0.0, -0.5], [w, 0.0, -0.5], [w, 1.0, 0.0], [e, 1.0, 0.0]]);
    face(&[[w, 0.0, -0.5], [w, 0.0, 0.5], [w, 1.0, 0.0]]);
    face(&[[e, 0.0, 0.5], [e, 0.0, -0.5], [e, 1.0, 0.0]]);
    let count = indices.len() as u32;
    payload(positions, normals, uvs, indices, &[(0, count)])
}
