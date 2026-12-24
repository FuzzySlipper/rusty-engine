//! The field: snow, then a muddy lane, then a beach, one after another down
//! −z, and the walkers drawn with a few round limbs. Metres, Y up.

use engine_spatial::{
    MaterialVoxel, SurfaceMeshOptions, SurfaceMode, TerrainLayers, VoxelCollisionScene,
    VoxelDensityEdit, VoxelDensityEditService,
};
use glam::{Quat, Vec3};
use render_model::*;
use render_projection::{voxel_material_id, VoxelProjectionInstance, VoxelRenderProjector};

use crate::support::{box_mesh, material, payload, static_mesh, Resources};
use crate::terrain::{Layers, Terrain};
use crate::walk::{self, Horse, Man};

pub const GROUND: &str = "material/ground";
/// The soft grounds: snow, mud and sand, as they are drawn.
pub const SOFT: [SoftGroundDescriptor; 3] = [
    SoftGroundDescriptor {
        depth: 0.3,
        firm: 0.12,
        pressed_color: [0.80, 0.86, 0.96],
        pressed_roughness: 0.6,
        water: 0.0,
    },
    SoftGroundDescriptor {
        depth: 0.13,
        firm: 0.15,
        pressed_color: [0.62, 0.58, 0.55],
        pressed_roughness: 0.45,
        water: 0.062,
    },
    SoftGroundDescriptor {
        depth: 0.1,
        firm: 0.25,
        pressed_color: [0.74, 0.70, 0.65],
        pressed_roughness: 0.85,
        water: 0.0,
    },
];

fn smoothstep(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hashed(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77)
        ^ seed.wrapping_mul(0xc2b2_ae3d);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

/// Value noise, 0 to 1; `wraps` cells round when above 0.
fn noise(x: f32, y: f32, wraps: i32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (ease(x - xi), ease(y - yi));
    let at = |dx: i32, dy: i32| {
        let wrap = |v: i32| if wraps > 0 { v.rem_euclid(wraps) } else { v };
        hashed(wrap(xi as i32 + dx), wrap(yi as i32 + dy), seed)
    };
    let row = |dy: i32| at(0, dy) + (at(1, dy) - at(0, dy)) * u;
    row(0) + (row(1) - row(0)) * v
}

/// The bare ground's height.
pub fn height(x: f32, z: f32) -> f32 {
    let far = smoothstep(20.0, 120.0, (x * x + (z + 10.0) * (z + 10.0)).sqrt());
    let low = noise(x * 0.09, z * 0.09, 0, 1) * 0.7 + noise(x * 0.31, z * 0.31, 0, 2) * 0.12;
    let hills = noise(x * 0.018 + 7.0, z * 0.018, 0, 3) * 26.0 * far;
    // The lane lies a little lower than what is on either side.
    let lane = smoothstep(7.5, 4.5, (z + 7.0).abs()) * 0.18;
    low + hills - lane
}

pub fn normal(x: f32, z: f32) -> Vec3 {
    const STEP: f32 = 0.1;
    let slope = |dx: f32, dz: f32| (height(x + dx, z + dz) - height(x - dx, z - dz)) / (2.0 * STEP);
    Vec3::new(-slope(STEP, 0.0), 1.0, -slope(0.0, STEP)).normalize()
}

/// How much snow the weather laid over the whole field, itself soft ground
/// in place of what is painted. 0 is none.
pub static SNOWFALL: std::sync::OnceLock<f32> = std::sync::OnceLock::new();

fn snowfall() -> f32 {
    SNOWFALL.get().copied().unwrap_or(0.0)
}

/// The steps a metre that marks, and what snow the weather laid, are drawn
/// in; 0 is smooth.
pub static TEXELS: std::sync::OnceLock<f32> = std::sync::OnceLock::new();

fn texels() -> f32 {
    TEXELS.get().copied().unwrap_or(0.0)
}

/// The shares of snow, mud and sand that things sink into.
pub fn softness(x: f32, z: f32) -> [f32; 3] {
    if snowfall() > 0.0 {
        [1.0, 0.0, 0.0]
    } else {
        painted(x, z)
    }
}

/// The shares of snow, mud and sand.
fn painted(x: f32, z: f32) -> [f32; 3] {
    let edge = z
        + (noise(x * 0.5, z * 0.5, 0, 9) - 0.5) * 2.4
        + (noise(x * 1.9, z * 1.9, 0, 10) - 0.5) * 0.7;
    let snow = smoothstep(-1.6, 0.2, edge);
    let sand = smoothstep(-12.2, -13.8, edge);
    [snow, (1.0 - snow - sand).max(0.0), sand]
}

fn weights(x: f64, z: f64) -> [f32; 6] {
    let [snow, mud, sand] = painted(x as f32, z as f32);
    [snow, mud, sand, 0.0, 0.0, 0.0]
}

pub fn terrain(cell: f64) -> Terrain {
    Terrain::layered_rings(
        |x, z| height(x as f32, z as f32),
        Layers { weights },
        64,
        &[(cell, 60.0), (cell * 4.0, 240.0)],
    )
}

/// How far the voxel field goes each way over the ground, metres, and its
/// middle down z.
const FIELD: f32 = 48.0;
const FIELD_Z: f32 = -8.0;
/// Its voxels go this far down and up.
const FIELD_DEEP: f32 = 8.0;
/// The voxels' materials, one a layer.
const SLOTS: [u16; 3] = [1, 2, 3];

/// The field as a smooth voxel surface, as high as its soft ground lies:
/// voxels of `cell` metres, `paint` its material.
pub fn mesh_ground(cell: f32, paint: &RenderMaterialDescriptor) -> Vec<RenderDiff> {
    let options = SurfaceMeshOptions {
        terrain_layers: Some(TerrainLayers::new(SLOTS.to_vec(), 2).expect("three layers")),
        ..SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring)
    };
    let across = (2.0 * FIELD / cell) as u32;
    let down = (2.0 * FIELD_DEEP / cell) as u32;
    let place = |at: u32, from: f32| from + (at as f32 + 0.5) * cell;
    let (mut densities, mut materials) = (Vec::new(), Vec::new());
    for z in 0..across {
        for y in 0..down {
            for x in 0..across {
                let (x, z) = (place(x, -FIELD), place(z, FIELD_Z - FIELD));
                let lies = height(x, z)
                    + (softness(x, z).iter().zip(SOFT))
                        .map(|(share, ground)| share * ground.depth)
                        .sum::<f32>();
                let density = (place(y, -FIELD_DEEP) - lies) / cell;
                let shares = painted(x, z);
                let most = (0..3).max_by(|a, b| shares[*a].total_cmp(&shares[*b]));
                densities.push(density);
                materials.push(if density < 0.0 {
                    SLOTS[most.unwrap_or(0)]
                } else {
                    0
                });
            }
        }
    }
    let mut field = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        f64::from(cell),
        32,
        [MaterialVoxel {
            state: 0,
            address: [0; 3],
            material_slot: SLOTS[0],
        }],
        options,
    )
    .expect("a voxel field");
    let region = VoxelDensityEdit::Region {
        min: [0; 3],
        size: [across, down, across],
        densities,
        materials,
    };
    VoxelDensityEditService::apply(&mut field, &[region]).expect("the field's voxels");
    let materials = SLOTS.map(|slot| {
        let mut paint = RenderMaterialDescriptor {
            id: voxel_material_id(slot),
            ..paint.clone()
        };
        // A picture's width counts voxels here.
        let layers = (paint.terrain_layers.iter_mut())
            .flat_map(|layers| &mut layers.layers)
            .map(|layer| &mut layer.voxel_surface);
        for surface in paint.voxel_surface.iter_mut().chain(layers) {
            if let VoxelSurfaceMappingDescriptor::Repeat {
                tile_scale_cells, ..
            } = &mut surface.mapping
            {
                *tile_scale_cells = tile_scale_cells.map(|wide| wide / cell);
            }
        }
        (slot, paint)
    });
    let instance = VoxelProjectionInstance {
        instance_id: "ground".to_owned(),
        asset_id: "ground".to_owned(),
        transform: Transform {
            translation: [-FIELD, -FIELD_DEEP, FIELD_Z - FIELD],
            ..Transform::IDENTITY
        },
        scene: &field,
    };
    let projected = VoxelRenderProjector::new().project(&[instance], &materials.into());
    projected.frame.ops
}

/// How wide a ground's picture lies, metres, and the texels it has a side:
/// as many as `--texels` says.
fn picture_size() -> (f32, u32) {
    match texels() {
        0.0 => (2.6, 512),
        texels => (2.0, (2.0 * texels).round() as u32),
    }
}

/// A ground's picture: `base` with grain and lumps.
fn picture(base: [f32; 3], grain: f32, lumps: f32, ripples: f32, seed: u32) -> Vec<u8> {
    let side = picture_size().1;
    let mut rgba = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let (u, v) = (x as f32 / side as f32, y as f32 / side as f32);
            let at = |cells: i32, seed: u32| {
                noise(u * cells as f32, v * cells as f32, cells, seed) - 0.5
            };
            let fine = hashed(x as i32, y as i32, seed) - 0.5;
            let wave = (v * 22.0 * std::f32::consts::TAU + at(6, seed + 5) * 5.0).sin() * ripples;
            let shade = 1.0
                + fine * grain
                + (at(8, seed + 1) + at(24, seed + 2) * 0.7 + at(80, seed + 3) * 0.5) * lumps
                + wave;
            for channel in base {
                rgba.push(encoded(channel * shade));
            }
            rgba.push(255);
        }
    }
    rgba
}

fn encoded(linear: f32) -> u8 {
    let v = linear.clamp(0.0, 1.0);
    let v = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}

fn ground(resources: &mut Resources) -> Vec<RenderDiff> {
    let pictures = [
        ("snow", picture([0.80, 0.83, 0.88], 0.05, 0.07, 0.0, 41)),
        ("mud", picture([0.125, 0.085, 0.052], 0.35, 0.75, 0.0, 51)),
        ("sand", picture([0.52, 0.41, 0.27], 0.22, 0.12, 0.05, 61)),
    ];
    let (wide, side) = picture_size();
    let filter = match texels() {
        0.0 => TextureFilter::Linear,
        _ => TextureFilter::NearestMipmapped,
    };
    let mut ops = Vec::new();
    let mut surfaces = pictures.map(|(name, picture)| {
        let texture = resources.filtered_texture(
            &format!("texture/{name}"),
            [side; 2],
            &picture,
            filter,
            TextureWrap::Repeat,
        );
        let surface = VoxelSurfaceDescriptor {
            schema_version: 1,
            filter,
            wrap: TextureWrap::Repeat,
            alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
            mapping: VoxelSurfaceMappingDescriptor::Repeat {
                texture: texture.id.clone(),
                texture_version: texture.version,
                texture_identity: texture.identity.clone().expect("an admitted texture"),
                tile_scale_cells: [wide; 2],
                tile_origin_cells: [0.0, 0.0],
            },
        };
        ops.push(RenderDiff::DefineTexture { texture });
        Some(surface)
    });
    let mut own = material(GROUND, [1.0; 4], Some("texture/snow"));
    own.roughness = 0.85;
    own.voxel_surface = surfaces[0].take();
    own.terrain_layers = Some(MaterialTerrainLayersDescriptor {
        layers: surfaces
            .into_iter()
            .flatten()
            .map(|voxel_surface| MaterialTerrainLayerDescriptor {
                voxel_surface,
                normal_map: None,
                color: None,
                roughness: None,
            })
            .collect(),
        contrast: 1.0,
    });
    ops.push(RenderDiff::DefineMaterial { material: own });
    ops
}

/// The soft grounds of the field, and their marks' grid at the origin.
pub fn soft_ground(cell_size: f64) -> RenderDiff {
    let mut layers = [0; SOFT_LAYERS];
    let snowed = snowfall() > 0.0;
    if !snowed {
        layers[..3].copy_from_slice(&[1, 2, 3]);
    }
    RenderDiff::Environment(EnvironmentOp::SetGroundMarks {
        marks: Some(GroundMarksDescriptor {
            cell_size,
            grounds: SOFT.to_vec(),
            // The voxels' materials are of all three layers too.
            surfaces: (std::iter::once(GROUND.to_owned()))
                .chain(SLOTS.map(voxel_material_id))
                .map(|id| (id, layers))
                .collect(),
            texels_per_metre: texels(),
            snow: u8::from(snowed),
            ..Default::default()
        }),
    })
}

/// Toward the ground from the sun, low over the field's side.
const SUN: [f32; 3] = [-0.80, -0.36, 0.42];

fn sky(resources: &mut Resources) -> Vec<RenderDiff> {
    const SIZE: [u32; 2] = [512, 256];
    let toward = -Vec3::from_array(SUN).normalize();
    let mut rgba = Vec::with_capacity((SIZE[0] * SIZE[1] * 4) as usize);
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            let up = (0.5 - (y as f32 + 0.5) / SIZE[1] as f32) * std::f32::consts::PI;
            let turn = (x as f32 + 0.5) / SIZE[0] as f32 * std::f32::consts::TAU;
            let d = Vec3::new(turn.sin() * up.cos(), up.sin(), -turn.cos() * up.cos());
            let glow = 0.35 * d.dot(toward).max(0.0).powi(6);
            let high = smoothstep(-0.02, 0.55, d.y);
            let above = smoothstep(-0.03, 0.0, d.y);
            let low = [0.62, 0.72, 0.86];
            let zenith = [0.12, 0.29, 0.70];
            let ground = [0.45, 0.46, 0.48];
            for channel in 0..3 {
                let sky = low[channel]
                    + (zenith[channel] - low[channel]) * high
                    + glow * [1.0, 0.8, 0.55][channel];
                rgba.push(encoded(ground[channel] + (sky - ground[channel]) * above));
            }
            rgba.push(255);
        }
    }
    let texture = resources.filtered_texture(
        "texture/sky",
        SIZE,
        &rgba,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    );
    let background = SkyBackgroundDescriptor {
        texture: texture.id.clone(),
        blend: None,
    };
    let environment = [
        EnvironmentOp::SetSkyBackground {
            background: Some(background),
        },
        EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 0.85 }),
        },
        EnvironmentOp::SetToneMapping {
            tone_mapping: ToneMappingDescriptor {
                operator: ToneMappingOperator::Rolloff,
                exposure: 0.95,
            },
        },
    ];
    std::iter::once(RenderDiff::DefineTexture { texture })
        .chain(environment.map(RenderDiff::Environment))
        .collect()
}

fn sun() -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(1),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0, 0.86, 0.68],
            intensity: 4.4,
            enabled: true,
            direction: SUN,
            range: Some(90.0),
            shadow_intent: LightShadowIntent::Requested,
            shadow: LightShadowSettings {
                resolution: 2048,
                priority: 0,
                ..Default::default()
            },
        },
    }
}

/// A round limb from y 0 to 1, of radius 1: a superellipse turned about, so
/// a short one is as round as a long one.
fn limb() -> MeshPayloadDescriptor {
    const ROUND: usize = 20;
    const RINGS: i32 = 16;
    const SQUARE: f32 = 3.2;
    let eased = |v: f32| v.signum() * v.abs().powf(2.0 / SQUARE);
    // Each ring's height, its radius, and how far up its normal points.
    let rings: Vec<(f32, f32, f32)> = (0..=RINGS)
        .map(|step| {
            let a = (step as f32 / RINGS as f32 - 0.5) * std::f32::consts::PI;
            let (y, r) = (eased(a.sin()), eased(a.cos().max(0.0)));
            let up = y.signum() * y.abs().powf(SQUARE - 1.0);
            let normal = Vec3::new(r.powf(SQUARE - 1.0), up * 2.0, 0.0).normalize();
            (0.5 + 0.5 * y, r, normal.y)
        })
        .collect();
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    for (y, r, up) in &rings {
        for turn in 0..=ROUND {
            let (s, c) = (turn as f32 / ROUND as f32 * std::f32::consts::TAU).sin_cos();
            positions.extend([c * r, *y, s * r]);
            let side = (1.0 - up * up).max(0.0).sqrt();
            normals.extend([c * side, *up, s * side]);
            uvs.extend([turn as f32 / ROUND as f32, *y]);
        }
    }
    let row = ROUND as u32 + 1;
    for ring in 0..rings.len() as u32 - 1 {
        for turn in 0..ROUND as u32 {
            let a = ring * row + turn;
            indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    let count = indices.len() as u32;
    payload(positions, normals, uvs, indices, &[(0, count)])
}

const LIMBS: [(&str, [f32; 3], f32); 6] = [
    ("coat", [0.16, 0.07, 0.05], 0.9),
    ("trousers", [0.045, 0.055, 0.075], 0.95),
    ("skin", [0.52, 0.32, 0.23], 0.7),
    ("hide", [0.16, 0.075, 0.035], 0.55),
    ("mane", [0.02, 0.015, 0.012], 0.8),
    ("wood", [0.21, 0.13, 0.07], 0.85),
];

/// One drawn limb: from where to where, how thick, and what of.
#[derive(Clone, Copy)]
struct Limb {
    from: Vec3,
    to: Vec3,
    thick: [f32; 2],
    of: usize,
}

const fn limb_of(from: Vec3, to: Vec3, thick: f32, of: usize) -> Limb {
    Limb {
        from,
        to,
        thick: [thick, thick],
        of,
    }
}

fn placed(limb: &Limb, toward: Vec3) -> Transform {
    let along = limb.to - limb.from;
    let length = along.length().max(1e-4);
    let y = along / length;
    // Its first thickness is across the walker's way.
    let x = y.cross(toward).try_normalize().unwrap_or(Vec3::X);
    let turn = Quat::from_mat3(&glam::Mat3::from_cols(x, y, x.cross(y)));
    Transform {
        translation: limb.from.to_array(),
        rotation: turn.to_array(),
        scale: [limb.thick[0], length, limb.thick[1]],
    }
}

/// Where a joint between `a` and `b` bends, `bone` long either side, toward
/// `bends`.
fn joint(a: Vec3, b: Vec3, bone: f32, bends: Vec3) -> Vec3 {
    let middle = (a + b) * 0.5;
    let half = (b - a).length() * 0.5;
    let out = (bone * bone - half * half).max(0.0).sqrt();
    let along = (b - a).normalize_or_zero();
    let aside = (bends - along * bends.dot(along)).normalize_or_zero();
    middle + aside * out
}

fn man_limbs(man: &Man) -> Vec<Limb> {
    let (up, ahead) = (Vec3::Y, man.toward);
    let right = ahead.cross(up);
    let chest = man.hips + up * 0.5 + ahead * 0.05;
    let mut limbs = vec![
        Limb {
            thick: [0.19, 0.125],
            ..limb_of(man.hips - up * 0.1, chest + up * 0.08, 0.0, 0)
        },
        limb_of(chest, chest + up * 0.17, 0.06, 2),
        limb_of(
            chest + up * 0.12 + ahead * 0.02,
            chest + up * 0.38 + ahead * 0.03,
            0.1,
            2,
        ),
        limb_of(
            chest + up * 0.27 + ahead * 0.005,
            chest + up * 0.41 + ahead * 0.02,
            0.115,
            1,
        ),
    ];
    for (side, foot) in [-1.0, 1.0].into_iter().zip(&man.feet) {
        let hip = man.hips + right * side * 0.09;
        let heel = foot.at + up * (0.09 + foot.rolls * 0.1) - foot.toward * 0.07
            + foot.toward * foot.rolls * 0.05;
        let toe = foot.at + up * 0.045 + foot.toward * 0.13;
        let knee = joint(hip, heel, 0.44, ahead);
        limbs.push(limb_of(hip, knee, 0.082, 1));
        limbs.push(limb_of(knee, heel, 0.062, 1));
        limbs.push(limb_of(heel - foot.toward * 0.05, toe, 0.05, 4));
    }
    for (side, swing) in [-1.0, 1.0].into_iter().zip(man.arms) {
        let shoulder = chest + right * side * 0.21;
        let hand = shoulder - up * 0.52 + ahead * swing * 0.22 + right * side * 0.05;
        let elbow = joint(shoulder, hand, 0.285, -ahead);
        limbs.push(limb_of(shoulder, elbow, 0.055, 0));
        limbs.push(limb_of(elbow, hand, 0.045, 0));
        limbs.push(limb_of(hand, hand + (hand - elbow) * 0.3, 0.036, 2));
    }
    limbs
}

fn horse_limbs(horse: &Horse) -> Vec<Limb> {
    let (up, ahead) = (Vec3::Y, horse.toward);
    let right = ahead.cross(up);
    let middle = horse.middle;
    let neck = middle + ahead * 0.72 + up * 0.18;
    let poll = neck + ahead * 0.52 + up * 0.62;
    let mut limbs = vec![
        Limb {
            thick: [0.29, 0.33],
            ..limb_of(middle - ahead * 0.98, middle + ahead * 0.92, 0.0, 3)
        },
        Limb {
            thick: [0.13, 0.2],
            ..limb_of(neck - ahead * 0.1, poll, 0.0, 3)
        },
        Limb {
            thick: [0.05, 0.16],
            ..limb_of(neck + up * 0.16, poll + up * 0.1, 0.0, 4)
        },
        Limb {
            thick: [0.09, 0.115],
            ..limb_of(poll + up * 0.04, poll + ahead * 0.42 - up * 0.42, 0.0, 3)
        },
        limb_of(
            middle - ahead * 0.96 + up * 0.18,
            middle - ahead * 1.12 - up * 0.62,
            0.07,
            4,
        ),
    ];
    for (index, foot) in horse.feet.iter().enumerate() {
        let (front, side) = (index % 2 == 1, if index < 2 { -1.0 } else { 1.0 });
        let place = if front { 0.6 } else { -0.7 };
        let hip = middle + ahead * place + right * side * 0.17 - up * 0.1;
        let fetlock = foot.at + up * (0.13 + foot.rolls * 0.05) - foot.toward * 0.03;
        let knee = joint(hip, fetlock, 0.5, if front { ahead } else { -ahead });
        limbs.push(limb_of(hip, knee, if front { 0.1 } else { 0.13 }, 3));
        limbs.push(limb_of(knee, fetlock, 0.055, 3));
        limbs.push(limb_of(fetlock + up * 0.02, foot.at, 0.066, 4));
    }
    // The cart: shafts, a bed, sides, an axle and its spokes.
    let along = horse.cart_toward;
    let across = along.cross(up);
    let bed = horse.axle + up * 0.22;
    let ends = [bed - along * 1.15, bed + along * 1.05];
    for side in [-1.0, 1.0] {
        let shaft = across * side * 0.42;
        limbs.push(limb_of(
            bed + shaft + along * 0.8,
            horse.middle + right * side * 0.36 + ahead * 0.45,
            0.03,
            5,
        ));
        for rise in [0.0, 0.2, 0.4] {
            let rail = across * side * 0.56 + up * rise;
            limbs.push(limb_of(ends[0] + rail, ends[1] + rail, 0.045, 5));
        }
    }
    for board in 0..7 {
        let aside = across * (board as f32 - 3.0) * 0.16;
        limbs.push(Limb {
            thick: [0.09, 0.028],
            ..limb_of(ends[0] + aside, ends[1] + aside, 0.0, 5)
        });
    }
    limbs.push(limb_of(
        horse.wheels[0] - across * 0.08,
        horse.wheels[1] + across * 0.08,
        0.04,
        4,
    ));
    for wheel in horse.wheels {
        const SPOKES: usize = 10;
        let rim = |at: usize| {
            let turn = at as f32 / SPOKES as f32 * std::f32::consts::TAU - horse.turned;
            wheel + (along * turn.cos() + up * turn.sin()) * (walk::WHEEL_RADIUS - 0.035)
        };
        for spoke in 0..SPOKES {
            limbs.push(limb_of(wheel, rim(spoke), 0.02, 5));
            let (from, to) = (rim(spoke), rim(spoke + 1));
            let middle =
                wheel + ((from + to) * 0.5 - wheel).normalize() * (walk::WHEEL_RADIUS - 0.035);
            limbs.push(limb_of(from, middle, 0.04, 5));
            limbs.push(limb_of(middle, to, 0.04, 5));
        }
    }
    limbs
}

const FIRST_LIMB: u64 = 10_000;

/// The ops that put the walkers where they are now, making what of them is
/// new.
pub fn walkers(man: Option<&Man>, horse: Option<&Horse>, made: &mut u64) -> Vec<RenderDiff> {
    let man_limbs = man.map(|man| (man_limbs(man), man.toward));
    let horse_limbs = horse.map(|horse| (horse_limbs(horse), horse.toward));
    let mut ops = Vec::new();
    let mut handle = FIRST_LIMB;
    for (limbs, toward) in man_limbs.into_iter().chain(horse_limbs) {
        for limb in limbs {
            let transform = placed(&limb, toward);
            if handle >= FIRST_LIMB + *made {
                let asset = format!("mesh/{}", LIMBS[limb.of].0);
                ops.push(crate::support::instance(handle, None, &asset, transform));
                *made += 1;
            } else {
                ops.push(RenderDiff::Update {
                    handle: RenderHandle::new(handle),
                    transform: Some(transform),
                    material: None,
                    visible: None,
                    metadata: None,
                });
            }
            handle += 1;
        }
    }
    ops
}

/// Everything but the ground's tiles and the walkers.
pub fn dress(resources: &mut Resources, cell_size: Option<f64>) -> Vec<RenderDiff> {
    let mut ops = ground(resources);
    ops.extend(cell_size.map(soft_ground));
    for (name, [r, g, b], roughness) in LIMBS {
        let mut paint = material(&format!("material/{name}"), [r, g, b, 1.0], None);
        paint.roughness = roughness;
        ops.push(RenderDiff::DefineMaterial { material: paint });
        let mesh = match name {
            "wood" => box_mesh([-1.0, 0.0, -1.0], [1.0; 3], |_| 0),
            _ => limb(),
        };
        let paint = format!("material/{name}");
        ops.push(static_mesh(&format!("mesh/{name}"), mesh, &paint));
    }
    ops.extend(sky(resources));
    ops.push(sun());
    if snowfall() > 0.0 {
        ops.push(RenderDiff::Environment(EnvironmentOp::SetSnow {
            snow: Some(SnowDescriptor {
                amount: snowfall(),
                color: [0.82, 0.86, 0.92],
                texels_per_metre: texels(),
            }),
        }));
    }
    ops
}
