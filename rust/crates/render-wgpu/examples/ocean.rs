//! A voyage over the sea (`docs/ocean.md`): a sky, a sun and an open hull
//! riding the waves `svc-ocean` says are under it, seen from fixed places
//! or from aboard, drawn frame by frame at its own times.
//!
//! ```text
//! cargo run --release -p render-wgpu --example ocean -- --out DIR
//!     --shot NAME [--sea bay|swell|rough] [--sun noon|low] [--clouds]
//!     [--from SECONDS] [--frames N] [--rate FPS] [--save 0,59] [--video]
//!     [--size 1920x1080] [--taau SCALE] [--speed M/S]
//!     [--rebase] [--foam F] [--msaa 1|2|4] [--read]
//! ```
//!
//! - `--shot`: `deck` (a look ahead from 4 m up, sailing), `aft` (astern
//!   and above the hull), `hold` (inside it, under the sea's level), `rail`
//!   (over its side), `high` (60 m up), `top` (420 m up), `low` (1 m up),
//!   `line` (the lens half under), `under` (6 m down), `up` (from below,
//!   looking up), `far` (a long lens on the horizon), and at a shore with a
//!   river's mouth `bay`, `bayhigh`, `baywash` and `bayriver`.
//! - `--video`: writes `SHOT.mp4` with ffmpeg; `--save` names the frames
//!   written as PNG (the last by default).
//! - `--rebase`: moves the world's origin under the eye every 40 frames.
//! - `--read`: a second view and a reading of every frame, which must
//!   change nothing.
//!
//! Prints the passes' median GPU times and the sea's readout.

#[path = "../tests/support/mod.rs"]
mod support;

use std::io::Write as _;
use std::sync::Arc;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::{encode_png, OffscreenTarget, RendererOptions};
use support::*;
use svc_ocean::{direct, Coast, Sea, SeaConditions, SeaState, SeaTable, BANDS};

const HULL: u64 = 10;
/// Half the hull's length and beam, its freeboard and its draught.
const LONG: f32 = 13.0;
const WIDE: f32 = 3.6;
const HIGH: f32 = 2.6;
const DEEP: f32 = 2.2;
/// The planking's thickness.
const PLANK: f32 = 0.22;
/// The share of the beam left at the stern (−z runs ahead) and the bow.
const BOW: f32 = 0.10;
const STERN: f32 = 0.62;
const FLOOR: f32 = 0.45;

struct Arguments {
    out: std::path::PathBuf,
    shot: String,
    sea: SeaConditions,
    low: bool,
    clouds: bool,
    from: f64,
    frames: u32,
    rate: f64,
    save: Vec<u32>,
    video: bool,
    size: (u32, u32),
    antialiasing: Antialiasing,
    scale: f32,
    speed: f64,
    rebase: bool,
    foam: f32,
    read: bool,
}

fn arguments() -> Result<Arguments, String> {
    let mut args = std::env::args().skip(1);
    let mut a = Arguments {
        out: "out-ocean".into(),
        shot: "deck".into(),
        sea: SeaConditions::open_swell(),
        low: false,
        clouds: false,
        from: 100.0,
        frames: 1,
        rate: 60.0,
        save: Vec::new(),
        video: false,
        size: (1920, 1080),
        antialiasing: Antialiasing::Msaa4,
        scale: 1.0,
        speed: 6.0,
        rebase: false,
        foam: 1.0,
        read: false,
    };
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} takes a value"));
        let number = |text: String| text.parse::<f64>().map_err(|_| "a number".to_owned());
        match flag.as_str() {
            "--out" => a.out = value()?.into(),
            "--shot" => a.shot = value()?,
            "--sea" => {
                a.sea = match value()?.as_str() {
                    "bay" => SeaConditions::sheltered_bay(),
                    "swell" => SeaConditions::open_swell(),
                    "rough" => SeaConditions::rough_sea(),
                    other => return Err(format!("no sea {other}")),
                }
            }
            "--sun" => a.low = value()? == "low",
            "--clouds" => a.clouds = true,
            "--from" => a.from = number(value()?)?,
            "--frames" => a.frames = number(value()?)? as u32,
            "--rate" => a.rate = number(value()?)?,
            "--speed" => a.speed = number(value()?)?,
            "--foam" => a.foam = number(value()?)? as f32,
            "--save" => {
                a.save = value()?
                    .split(',')
                    .map(|frame| frame.parse().map_err(|_| "--save frames".to_owned()))
                    .collect::<Result<_, _>>()?;
            }
            "--video" => a.video = true,
            "--rebase" => a.rebase = true,
            "--read" => a.read = true,
            "--size" => {
                let text = value()?;
                let (w, h) = text.split_once('x').ok_or("--size is WIDTHxHEIGHT")?;
                a.size = (
                    w.parse().map_err(|_| "--size width")?,
                    h.parse().map_err(|_| "--size height")?,
                );
            }
            "--taau" => {
                a.antialiasing = Antialiasing::Temporal;
                a.scale = number(value()?)? as f32;
            }
            "--msaa" => {
                a.antialiasing = match value()?.as_str() {
                    "1" => Antialiasing::Off,
                    "2" => Antialiasing::Msaa2,
                    _ => Antialiasing::Msaa4,
                }
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

fn toward_sun(low: bool) -> [f32; 3] {
    let [x, y, z]: [f32; 3] = if low {
        [0.25, 0.16, -1.0]
    } else {
        [0.5, 0.75, -0.6]
    };
    let length = (x * x + y * y + z * z).sqrt();
    [x / length, y / length, z / length]
}

/// A clear sky as an equirectangular panorama: Rayleigh blue over a pale
/// horizon, warm toward a low sun.
fn panorama(low: bool) -> (u32, u32, Vec<u8>) {
    let (width, height) = (1024u32, 512u32);
    let sun = toward_sun(low);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let pitch = std::f32::consts::PI * (0.5 - (y as f32 + 0.5) / height as f32);
        for x in 0..width {
            let turn = std::f32::consts::TAU * (x as f32 + 0.5) / width as f32;
            // Column 0 looks toward −x... any turn does for a sky whose sun
            // the Engine draws; the warmth is placed by direction.
            let direction = [
                -turn.cos() * pitch.cos(),
                pitch.sin(),
                -turn.sin() * pitch.cos(),
            ];
            let up = direction[1].max(0.0);
            let near: f32 = direction.iter().zip(&sun).map(|(a, b)| a * b).sum();
            let air = (-up * 5.5).exp();
            let (zenith, horizon) = if low {
                ([0.045, 0.10, 0.24], [0.62, 0.40, 0.26])
            } else {
                ([0.055, 0.16, 0.42], [0.50, 0.64, 0.78])
            };
            let warm = if low {
                [0.9f32, 0.42, 0.14]
            } else {
                [0.35, 0.33, 0.28]
            };
            let glow = (0.5 + 0.5 * near).powf(if low { 9.0 } else { 14.0 });
            for channel in 0..3 {
                let light: f32 = zenith[channel]
                    + (horizon[channel] - zenith[channel]) * air
                    + warm[channel] * glow * (0.35 + 0.65 * air);
                let srgb = light.clamp(0.0, 1.0).powf(1.0 / 2.2);
                // Dithered, so a long gradient does not band.
                let noise = ((x * 7 + y * 13 + channel as u32 * 5) % 16) as f32 / 16.0;
                pixels.push((srgb * 254.0 + noise) as u8);
            }
            pixels.push(255);
        }
    }
    (width, height, pixels)
}

/// Half the beam `z` along the hull (−1 the bow) and `y` up it (−1 the
/// floor, 1 the rail), as `OceanDryVolumeDescriptor` narrows.
fn beam(y: f32, z: f32) -> f32 {
    let end = if z > 0.0 { STERN } else { BOW };
    (1.0 - (1.0 - end) * z * z) * (FLOOR + (1.0 - FLOOR) * (0.5 * y + 0.5))
}

/// The hull's planking: an open boat with thickness, a deck half forward.
fn hull() -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let mut quad = |corners: [[f32; 3]; 4]| {
        let edge = |a: usize, b: usize| [0, 1, 2].map(|i| corners[b][i] - corners[a][i]);
        let (u, v) = (edge(0, 1), edge(0, 3));
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let length = cross.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-6);
        let base = (positions.len() / 3) as u32;
        for corner in corners {
            positions.extend(corner);
            normals.extend(cross.map(|c| c / length));
            uvs.extend([corner[2] * 0.25, corner[1]]);
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    };
    let steps = 28;
    let strakes = 8;
    let point = |side: f32, y: f32, z: f32, inset: f32| {
        let middle = (HIGH - DEEP) * 0.5;
        let half = (HIGH + DEEP) * 0.5;
        [
            side * (beam(y, z) * WIDE - inset).max(0.02),
            middle + y * half + if y <= -1.0 { inset } else { 0.0 },
            z * (LONG - inset),
        ]
    };
    for step in 0..steps {
        let z = |at: i32| -1.0 + 2.0 * at as f32 / steps as f32;
        let (z0, z1) = (z(step), z(step + 1));
        for strake in 0..strakes {
            let y = |at: i32| -1.0 + 2.0 * at as f32 / strakes as f32;
            let (y0, y1) = (y(strake), y(strake + 1));
            for side in [-1.0f32, 1.0] {
                for (inset, out) in [(0.0, true), (PLANK, false)] {
                    let at = [
                        point(side, y0, z0, inset),
                        point(side, y0, z1, inset),
                        point(side, y1, z1, inset),
                        point(side, y1, z0, inset),
                    ];
                    let flip = (side > 0.0) == out;
                    quad(if flip {
                        [at[0], at[3], at[2], at[1]]
                    } else {
                        at
                    });
                }
            }
        }
        for (inset, up) in [(0.0, false), (PLANK, true)] {
            let at = [
                point(-1.0, -1.0, z0, inset),
                point(-1.0, -1.0, z1, inset),
                point(1.0, -1.0, z1, inset),
                point(1.0, -1.0, z0, inset),
            ];
            quad(if up { at } else { [at[0], at[3], at[2], at[1]] });
        }
        // The rail.
        for side in [-1.0f32, 1.0] {
            let at = [
                point(side, 1.0, z0, 0.0),
                point(side, 1.0, z1, 0.0),
                point(side, 1.0, z1, PLANK),
                point(side, 1.0, z0, PLANK),
            ];
            quad(if side < 0.0 {
                at
            } else {
                [at[0], at[3], at[2], at[1]]
            });
        }
    }
    // The bow's and the transom's planks, both faces.
    for z in [-1.0f32, 1.0] {
        for strake in 0..strakes {
            let y = |at: i32| -1.0 + 2.0 * at as f32 / strakes as f32;
            let (y0, y1) = (y(strake), y(strake + 1));
            for (inset, out) in [(0.0, true), (PLANK, false)] {
                let at = [
                    point(-1.0, y0, z, inset),
                    point(1.0, y0, z, inset),
                    point(1.0, y1, z, inset),
                    point(-1.0, y1, z, inset),
                ];
                let flip = (z > 0.0) != out;
                quad(if flip {
                    [at[0], at[3], at[2], at[1]]
                } else {
                    at
                });
            }
        }
    }
    let count = indices.len() as u32;
    payload(positions, normals, uvs, indices, &[(0, count)])
}

/// The space inside the planking.
fn dry() -> OceanDryVolumeDescriptor {
    OceanDryVolumeDescriptor {
        node: Some(RenderHandle::new(HULL)),
        center: [0.0, (HIGH - DEEP) * 0.5, 0.0],
        half_extents: [
            WIDE - PLANK * 0.5,
            (HIGH + DEEP) * 0.5 - PLANK * 0.25,
            LONG - PLANK * 0.5,
        ],
        ends: [BOW, STERN],
        floor: FLOOR,
        ..OceanDryVolumeDescriptor::default()
    }
}

/// The bay's ground above the sea's anchor: a beach rising to +z, a
/// headland, a sand bar and a river cut into it.
fn ground(x: f64, z: f64) -> f64 {
    let shore = 40.0 + 18.0 * (x * 0.021).sin() + 7.0 * (x * 0.063 + 1.0).sin();
    let slope = (z - shore) * 0.055;
    let beach = if slope < 0.0 {
        slope - 0.0011 * (z - shore).powi(2)
    } else {
        slope * 0.9 + 1.5 * (slope * 0.6).tanh()
    };
    let headland = 24.0 * (-((x + 95.0) / 26.0).powi(2) - ((z - 25.0) / 60.0).powi(2)).exp();
    let river = 1.0 / (1.0 + ((x - 60.0 - 12.0 * (z * 0.03).sin()) / 7.0).powi(4));
    let cut = beach.max(-30.0) + headland + 0.35 * (x * 0.31).sin() * (z * 0.27).cos();
    cut + (cut.min(-1.6) - cut) * river * f64::from(z > shore - 60.0)
}

const COAST_SPACING: f64 = 2.0;
const COAST_ORIGIN: [f64; 2] = [-256.0, -256.0];
const COAST_SIDE: usize = 257;

fn coast() -> Coast {
    let place = |at: usize| {
        [
            COAST_ORIGIN[0] + COAST_SPACING * (at % COAST_SIDE) as f64,
            COAST_ORIGIN[1] + COAST_SPACING * (at / COAST_SIDE) as f64,
        ]
    };
    let all = || (0..COAST_SIDE * COAST_SIDE).map(place);
    let bed = all().map(|[x, z]| ground(x, z) as f32).collect();
    // The headland shelters what lies behind it, toward +x.
    let shelter = all()
        .map(|[x, z]| {
            let behind =
                ((x + 80.0) / 60.0).clamp(0.0, 1.0) * (1.0 - ((x - 20.0) / 90.0).clamp(0.0, 1.0));
            (0.8 * behind * ((z + 40.0) / 60.0).clamp(0.0, 1.0)) as f32
        })
        .collect();
    Coast {
        share: all()
            .map(|[_, z]| (1.0 - ((z - 95.0) / 14.0).clamp(0.0, 1.0)) as f32)
            .collect(),
        ..Coast::new(COAST_ORIGIN, COAST_SPACING, [COAST_SIDE; 2], bed, shelter)
    }
}

fn terrain() -> MeshPayloadDescriptor {
    let side = 400u32;
    let step = 1.28;
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    for j in 0..=side {
        for i in 0..=side {
            let [x, z] = [i, j].map(|v| -256.0 + step * f64::from(v));
            let height = ground(x, z);
            let slope = [ground(x + 0.5, z) - height, ground(x, z + 0.5) - height];
            let length = (1.0 + 4.0 * (slope[0].powi(2) + slope[1].powi(2))).sqrt();
            positions.extend([x as f32, height as f32, z as f32]);
            normals.extend([
                (-2.0 * slope[0] / length) as f32,
                (1.0 / length) as f32,
                (-2.0 * slope[1] / length) as f32,
            ]);
            uvs.extend([x as f32 * 0.1, z as f32 * 0.1]);
        }
    }
    for j in 0..side {
        for i in 0..side {
            let at = j * (side + 1) + i;
            indices.extend([
                at,
                at + side + 1,
                at + 1,
                at + 1,
                at + side + 1,
                at + side + 2,
            ]);
        }
    }
    let count = indices.len() as u32;
    payload(positions, normals, uvs, indices, &[(0, count)])
}

/// The hull's place on the waves: as high as the water under it on average,
/// tilted as it lies under its ends and sides.
fn ride(table: &SeaTable, state: &SeaState, at: [f64; 2], time: f64) -> Transform {
    let level = state.level(time);
    let height = |x: f64, z: f64| {
        let q = [at[0] + x, at[1] + z];
        // The hull is long: only waves of its size lift it.
        level
            + direct::motion(table, 0..2, state.sea.depth, state.chop(time), 42, q, time)
                .displacement[1]
    };
    let [ahead, astern] = [height(0.0, -9.0), height(0.0, 9.0)];
    let [left, right] = [height(-3.0, 0.0), height(3.0, 0.0)];
    let pitch = ((ahead - astern) / 18.0).atan() * 0.8;
    let roll = ((right - left) / 6.0).atan() * 0.8;
    let mean = (ahead + astern + left + right) / 4.0;
    let (sp, cp) = (pitch * 0.5).sin_cos();
    let (sr, cr) = (roll * 0.5).sin_cos();
    Transform {
        translation: [at[0] as f32, mean as f32, at[1] as f32],
        // Roll about z, then pitch about x.
        rotation: [
            (sp * cr) as f32,
            (-sp * sr) as f32,
            (cp * sr) as f32,
            (cp * cr) as f32,
        ],
        scale: [1.0; 3],
    }
}

fn eye(position: [f64; 3], yaw: f64, pitch: f64, fov: f64) -> RendererCompositionCamera {
    RendererCompositionCamera {
        projection: RendererCameraProjection::Perspective {
            fov_y_degrees: fov,
            near: 0.1,
            far: 4000.0,
        },
        ..camera(position, yaw, pitch)
    }
}

fn main() {
    let arguments = arguments().unwrap_or_else(|error| {
        eprintln!("ocean: {error}");
        std::process::exit(2);
    });
    std::fs::create_dir_all(&arguments.out).expect("create the output directory");
    let settings = RendererSettingsDescriptor {
        antialiasing: arguments.antialiasing,
        render_scale: arguments.scale,
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings,
        ..RendererOptions::default()
    });
    eprintln!("adapter: {:?}", harness.gpu.adapter_summary());
    let bay = arguments.shot.starts_with("bay");
    let sea = Sea {
        seed: 7,
        depth: if bay { 30.0 } else { 400.0 },
    };
    let state = SeaState::new(sea, arguments.sea);
    let table = SeaTable::new(sea, &arguments.sea, 128);
    let sun = toward_sun(arguments.low);
    let (width, height, pixels) = panorama(arguments.low);
    let sky = harness.resources.filtered_texture(
        "texture/sky",
        [width, height],
        &pixels,
        TextureFilter::Linear,
        TextureWrap::Clamp,
    );
    let color = if arguments.low {
        [1.0, 0.62, 0.34]
    } else {
        [1.0, 0.95, 0.86]
    };
    let mut planks = material("material/hull", [0.30, 0.17, 0.09, 1.0], None);
    planks.roughness = 0.7;
    let mut sand = material("material/sand", [0.62, 0.52, 0.37, 1.0], None);
    sand.roughness = 0.95;
    let mut cargo = material("material/cargo", [0.45, 0.30, 0.13, 1.0], None);
    cargo.roughness = 0.8;
    let look = OceanLook {
        foam: arguments.foam,
        ..OceanLook::default()
    };
    let descriptor = |anchor: [f64; 3]| {
        RenderDiff::Environment(EnvironmentOp::SetOcean {
            ocean: Some(OceanDescriptor {
                sea: state.clone(),
                epoch: 0.0,
                anchor,
                look,
            }),
        })
    };
    let mut ops = vec![
        RenderDiff::DefineTexture { texture: sky },
        RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                texture: "texture/sky".to_owned(),
                blend: None,
            }),
        }),
        RenderDiff::Environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
        RenderDiff::Environment(EnvironmentOp::SetAtmosphere {
            atmosphere: Some(AtmosphereDescriptor {
                sun_radius_degrees: 0.6,
                sun_halo: 0.5,
                sun_radiance: 60.0,
                ..Default::default()
            }),
        }),
        RenderDiff::Environment(EnvironmentOp::SetToneMapping {
            tone_mapping: ToneMappingDescriptor {
                operator: ToneMappingOperator::AcesFilmic,
                exposure: 1.25,
            },
        }),
        RenderDiff::Environment(EnvironmentOp::SetRendererSettings { settings }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(77),
            parent: None,
            light: LightDescriptor::Directional {
                color,
                intensity: if arguments.low { 2.2 } else { 3.2 },
                enabled: true,
                direction: sun.map(|v| -v),
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::DefineMaterial { material: planks },
        RenderDiff::DefineMaterial { material: sand },
        RenderDiff::DefineMaterial { material: cargo },
        descriptor([0.0; 3]),
    ];
    if arguments.clouds {
        ops.push(RenderDiff::Environment(EnvironmentOp::SetClouds {
            clouds: Some(CloudsDescriptor {
                coverage: 0.45,
                drift: [8.0, 3.0],
                altitude: 1500.0,
                scale: 900.0,
                color: [1.0; 3],
                thickness: 0.0,
                kind: CloudKind::Cumulus,
                twilight_degrees: 0.0,
                pixel_metres: 0.0,
                shade_steps: 0,
                edge_sharpness: 0.0,
                detail_erosion: 0.0,
            }),
        }));
    }
    let aboard = matches!(
        arguments.shot.as_str(),
        "aft" | "hold" | "rail" | "line" | "up" | "high"
    );
    if aboard {
        ops.extend([
            static_mesh("mesh/hull", hull(), "material/hull"),
            static_mesh(
                "mesh/crate",
                box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
                "material/cargo",
            ),
            instance(HULL, None, "mesh/hull", Transform::IDENTITY),
        ]);
        for (at, [x, z]) in [[-0.4, 1.0], [0.8, 2.2], [-0.7, 5.0], [0.5, -3.5]]
            .into_iter()
            .enumerate()
        {
            ops.push(instance(
                20 + at as u64,
                Some(HULL),
                "mesh/crate",
                transform([x, -DEEP + PLANK, z], at as f32 * 31.0, [1.0; 3]),
            ));
        }
        ops.push(RenderDiff::Environment(
            EnvironmentOp::PlaceOceanDryVolume {
                id: 1,
                volume: dry(),
            },
        ));
    }
    if bay {
        ops.extend([
            // The river: an ordinary water surface, on under the sea a little.
            RenderDiff::DefineMaterial {
                material: RenderMaterialDescriptor {
                    alpha_mode: MaterialAlphaModeDescriptor::Blend,
                    roughness: 0.1,
                    water: Some(MaterialWaterDescriptor {
                        shallow_color: [0.10, 0.22, 0.17],
                        deep_color: [0.02, 0.08, 0.07],
                        depth_scale: 2.0,
                        shoreline_width: 0.1,
                        foam_threshold: 0.6,
                        foam_scroll: [0.0, -0.1],
                        normal_scroll_a: [0.02, -0.12],
                        normal_scroll_b: [-0.03, -0.08],
                        wave_scale: 1.5,
                        foam_texture: None,
                        ripple_texture: None,
                        ripple_scale: 1.0,
                        absorption_color: [0.25, 0.6, 0.5],
                        absorption_distance: 1.5,
                        refraction: 0.03,
                    }),
                    ..material("material/river", [1.0, 1.0, 1.0, 0.6], None)
                },
            },
            static_mesh(
                "mesh/river",
                box_mesh([30.0, -0.12, 95.0], [95.0, -0.02, 250.0], |_| 0),
                "material/river",
            ),
            instance(31, None, "mesh/river", Transform::IDENTITY),
            static_mesh("mesh/ground", terrain(), "material/sand"),
            instance(30, None, "mesh/ground", Transform::IDENTITY),
            RenderDiff::Environment(EnvironmentOp::SetOceanCoast {
                coast: Some(Arc::new(coast())),
            }),
        ]);
    }
    harness.apply(ops);
    let (width, height) = arguments.size;
    harness.target = OffscreenTarget::new(&harness.gpu, width, height, harness.renderer.samples());

    let mut encoder = arguments.video.then(|| {
        std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
            ])
            .args([
                "-s",
                &format!("{width}x{height}"),
                "-r",
                &arguments.rate.to_string(),
            ])
            .args([
                "-i", "-", "-c:v", "libx264", "-crf", "17", "-pix_fmt", "yuv420p",
            ])
            .arg(arguments.out.join(format!("{}.mp4", arguments.shot)))
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("start ffmpeg")
    });
    let save = if arguments.save.is_empty() {
        vec![arguments.frames - 1]
    } else {
        arguments.save.clone()
    };
    // The scene's origin in the sea: moves with `--rebase`.
    let mut origin = [0.0f64; 3];
    for frame in 0..arguments.frames {
        let time = arguments.from + f64::from(frame) / arguments.rate;
        harness.at(time);
        let run = arguments.speed * f64::from(frame) / arguments.rate;
        // The ship sails toward −z.
        let ship = [3.0, 40.0 - run];
        if arguments.rebase && frame % 40 == 39 {
            origin = [ship[0].round(), 0.0, ship[1].round()];
            harness.apply(vec![descriptor(origin.map(|v| -v))]);
        }
        let riding = ride(&table, &state, ship, time);
        let [px, py, pz] = riding.translation.map(f64::from);
        let mut change = Vec::new();
        if aboard {
            let mut moved = riding;
            for axis in [0, 2] {
                moved.translation[axis] -= origin[axis] as f32;
            }
            change.push(RenderDiff::Update {
                handle: RenderHandle::new(HULL),
                transform: Some(moved),
                material: None,
                visible: None,
                metadata: None,
            });
        }
        harness.apply(change);
        let level = state.level(time);
        let mut view = match arguments.shot.as_str() {
            "deck" => eye([px, py + 4.5, pz], 0.0, -4.0, 60.0),
            "aft" => eye([px + 14.0, py * 0.3 + 7.0, pz + 24.0], -28.0, -14.0, 55.0),
            "hold" => eye([px, py - 0.55, pz + 7.5], 0.0, 6.0, 70.0),
            "rail" => eye([px + 1.2, py + 4.2, pz + 7.0], 38.0, -34.0, 70.0),
            "high" => eye([px + 40.0, 60.0, pz + 90.0], -20.0, -22.0, 55.0),
            "top" => eye([px, 420.0, pz], 0.0, -38.0, 60.0),
            "low" => eye([px, level + 1.6, pz], 0.0, -2.0, 60.0),
            "far" => eye([px, py + 9.0, pz], 0.0, -0.6, 14.0),
            "line" => {
                let here = ride(&table, &state, [px + 15.0, pz + 4.0], time);
                let y = f64::from(here.translation[1]);
                eye([px + 15.0, y - 0.05, pz + 4.0], -60.0, -4.0, 70.0)
            }
            "under" => eye([px, level - 6.0, pz], 0.0, 8.0, 70.0),
            "up" => eye([px + 8.0, level - 9.0, pz + 14.0], -25.0, 38.0, 75.0),
            "bay" => eye([-20.0 + run, 9.0, -28.0], 155.0, -13.0, 60.0),
            "bayhigh" => eye([20.0 + run, 75.0, -90.0], 180.0, -30.0, 60.0),
            "baywash" => eye([10.0 + run * 0.1, 2.2, 32.0], 130.0, -14.0, 60.0),
            "bayriver" => eye([44.0, 9.0, 76.0 + run * 0.3], 155.0, -24.0, 60.0),
            other => panic!("no shot {other}"),
        };
        for axis in 0..3 {
            view.pose.position[axis] -= origin[axis];
        }
        harness.renderer.render_offscreen(&view, &harness.target);
        if arguments.read {
            harness.renderer.render_offscreen(&view, &harness.target);
        }
        if save.contains(&frame) || encoder.is_some() {
            let pixels = harness.target.read_rgba(&harness.gpu);
            if let Some(encoder) = &mut encoder {
                encoder
                    .stdin
                    .as_mut()
                    .expect("ffmpeg's input")
                    .write_all(&pixels)
                    .expect("ffmpeg takes the frame");
            }
            if save.contains(&frame) {
                let name = format!("{}-{frame:04}.png", arguments.shot);
                let png = encode_png(width, height, &pixels).expect("encode the frame");
                std::fs::write(arguments.out.join(name), png).expect("write the frame");
            }
        }
    }
    if let Some(mut encoder) = encoder {
        drop(encoder.stdin.take());
        assert!(encoder.wait().expect("ffmpeg ends").success());
    }
    let readout = harness.renderer.gpu_readout();
    println!("sea: {:?} ({BANDS} bands)", readout.ocean);
    for pass in &readout.passes {
        if pass.timed_frames > 0 {
            println!("{:>28} {:7.3} ms", pass.pass, pass.median_gpu_ms);
        }
    }
}
