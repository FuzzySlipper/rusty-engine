//! Black-powder smoke in the open air (`docs/powder-smoke.md`): muskets, a
//! line and a battery firing over a field, stepped as a game steps them.
//!
//! ```text
//! cargo run --release -p render-wgpu --example powder -- --out DIR
//!     --play musket|volley|battery|run --shot side|front|behind|within|far
//!     [--sun afternoon|low|dusk|moon|...] [--wind M/S] [--toward DEG]
//!     [--before SECONDS] [--seconds N] [--rate FPS] [--taau SCALE]
//!     [--billows 0..1] [--hides M2] [--size 1920x1080] [--save 0,59]
//!     [--video] [--name NAME]
//! ```
//!
//! `--before` runs the play that long before the first picture. Prints the
//! passes' median GPU times.

#[path = "../../tests/support/mod.rs"]
mod support;

#[path = "../skies/sky.rs"]
mod sky;

use std::io::Write as _;
use std::sync::Arc;

use flow_powder::{Bank, Policy, Shot};
use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::{encode_png, OffscreenTarget, RendererOptions};
use sky::{hour, panorama, toward};
use support::*;

struct Arguments {
    out: std::path::PathBuf,
    name: Option<String>,
    play: String,
    shot: String,
    sun: String,
    wind: f32,
    toward: f32,
    before: f64,
    seconds: f64,
    rate: f64,
    taau: Option<f32>,
    billows: f32,
    hides: f32,
    size: (u32, u32),
    save: Vec<u32>,
    video: bool,
}

fn arguments() -> Result<Arguments, String> {
    let mut args = std::env::args().skip(1);
    let mut a = Arguments {
        out: "out-powder".into(),
        name: None,
        play: "musket".into(),
        shot: "side".into(),
        sun: "afternoon".into(),
        wind: 1.2,
        toward: 60.0,
        before: 0.0,
        seconds: 4.0,
        rate: 30.0,
        taau: None,
        billows: 0.6,
        hides: Policy::default().hides,
        size: (1920, 1080),
        save: Vec::new(),
        video: false,
    };
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} takes a value"));
        let number = |text: String| text.parse::<f64>().map_err(|_| "a number".to_owned());
        match flag.as_str() {
            "--out" => a.out = value()?.into(),
            "--name" => a.name = Some(value()?),
            "--play" => a.play = value()?,
            "--shot" => a.shot = value()?,
            "--sun" => a.sun = value()?,
            "--wind" => a.wind = number(value()?)? as f32,
            "--toward" => a.toward = number(value()?)? as f32,
            "--before" => a.before = number(value()?)?,
            "--seconds" => a.seconds = number(value()?)?,
            "--rate" => a.rate = number(value()?)?,
            "--taau" => a.taau = Some(number(value()?)? as f32),
            "--billows" => a.billows = number(value()?)? as f32,
            "--hides" => a.hides = number(value()?)? as f32,
            "--save" => {
                a.save = value()?
                    .split(',')
                    .map(|frame| frame.parse().map_err(|_| "--save frames".to_owned()))
                    .collect::<Result<_, _>>()?;
            }
            "--size" => {
                let text = value()?;
                let (w, h) = text.split_once('x').ok_or("--size is WIDTHxHEIGHT")?;
                a.size = (
                    w.parse().map_err(|_| "--size width")?,
                    h.parse().map_err(|_| "--size height")?,
                );
            }
            "--video" => a.video = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

/// Puts a box of a colour, so wide, at a place.
type Put<'a> = &'a mut dyn FnMut(&mut Vec<RenderDiff>, &str, [f32; 3], [f32; 3]);

/// A share told by `at`, the same each time.
fn chance(at: u32) -> f32 {
    let mut v = at.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    v ^= v >> 15;
    v = v.wrapping_mul(0x85EB_CA6B);
    v ^= v >> 13;
    (v >> 8) as f32 / 16_777_216.0
}

/// When and what is fired, in seconds from the play's start. The line stands
/// along x at z = 0 and fires toward −z.
fn shots(play: &str, until: f64) -> Vec<(f64, Shot)> {
    let mut shots = Vec::new();
    let mut fire = |time: f64, x: f32, height: f32, grams: f32, turn: f32, lift: f32| {
        shots.push((
            time,
            Shot {
                at: [x, height, -0.9],
                direction: [turn, lift, -1.0],
                grams,
                height,
            },
        ));
    };
    match play {
        "volley" | "run" => {
            let mut round = 0;
            loop {
                let start = 0.5 + 18.0 * f64::from(round);
                if start > until {
                    break;
                }
                for man in 0..120u32 {
                    let seed = man + 997 * round;
                    // Together, but for a few.
                    let late = f64::from(chance(seed)).powi(3) * 0.9;
                    fire(
                        start + late,
                        (man as f32 - 59.5) * 0.6,
                        1.45,
                        9.0,
                        0.08 * (chance(seed + 7) - 0.5),
                        0.04 * (chance(seed + 11) - 0.3),
                    );
                }
                round += 1;
            }
        }
        "battery" => {
            for gun in 0..6u32 {
                let mut time = 0.5 + 0.7 * f64::from(gun);
                let mut round = 0;
                while time <= until {
                    fire(time, (gun as f32 - 2.5) * 12.0, 1.05, 1_100.0, 0.0, 0.03);
                    round += 1;
                    time += 24.0 + 8.0 * f64::from(chance(gun + 31 * round));
                }
            }
        }
        // One man, and again every twenty seconds.
        _ => {
            let mut time = 0.5;
            while time <= until {
                fire(time, 0.0, 1.45, 9.0, 0.0, 0.02);
                time += 20.0;
            }
        }
    }
    shots.sort_by(|a, b| a.0.total_cmp(&b.0));
    shots
}

/// An eye and where it looks: position, yaw and pitch. Yaw 0 looks down −z.
fn shot(play: &str, name: &str) -> ([f64; 3], f64, f64, f64) {
    match (play, name) {
        ("musket", "front") => ([2.5, 1.7, -9.0], 196.0, 0.0, 50.0),
        ("musket", "behind") => ([0.9, 1.75, 2.6], -8.0, -2.0, 60.0),
        ("musket", _) => ([-7.0, 1.6, -3.2], 90.0, 2.0, 50.0),
        ("battery", "behind") => ([-46.0, 5.0, 24.0], 50.0, -3.0, 55.0),
        ("run", _) => ([0.0, 7.0, -15.0], 180.0, -28.0, 60.0),
        (_, "front") => ([-30.0, 2.2, -42.0], 145.0, 1.0, 55.0),
        (_, "behind") => ([-6.0, 2.6, 7.0], 12.0, -3.0, 60.0),
        (_, "within") => ([4.0, 1.65, 0.8], 20.0, 0.0, 70.0),
        (_, "far") => ([-560.0, 24.0, -780.0], 144.0, -1.4, 26.0),
        (_, "above") => ([-60.0, 45.0, 50.0], 45.0, -26.0, 60.0),
        _ => ([-52.0, 2.4, -10.0], 82.0, 1.0, 55.0),
    }
}

fn paint(name: &str, color: [f32; 3]) -> RenderDiff {
    RenderDiff::DefineMaterial {
        material: material(name, [color[0], color[1], color[2], 1.0], None),
    }
}

fn scene(play: &str) -> Vec<RenderDiff> {
    let mut ops = vec![
        paint("material/grass", [0.09, 0.13, 0.04]),
        paint("material/coat", [0.42, 0.05, 0.04]),
        paint("material/skin", [0.5, 0.32, 0.22]),
        paint("material/dark", [0.05, 0.045, 0.04]),
        paint("material/wood", [0.16, 0.1, 0.055]),
        paint("material/leaf", [0.045, 0.085, 0.025]),
        static_mesh("mesh/field", floor(6_000.0), "material/grass"),
    ];
    for (mesh, material) in [
        ("coat", "coat"),
        ("skin", "skin"),
        ("dark", "dark"),
        ("wood", "wood"),
        ("leaf", "leaf"),
    ] {
        ops.push(static_mesh(
            &format!("mesh/{mesh}"),
            cube(),
            &format!("material/{material}"),
        ));
    }
    let mut next = 1_000u64;
    let mut put = |ops: &mut Vec<RenderDiff>, mesh: &str, at: [f32; 3], size: [f32; 3]| {
        next += 1;
        ops.push(instance(
            next,
            None,
            &format!("mesh/{mesh}"),
            transform(at, 0.0, size),
        ));
    };
    ops.push(instance(
        999,
        None,
        "mesh/field",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    let man = |ops: &mut Vec<RenderDiff>, put: Put<'_>, x: f32, z: f32| {
        put(ops, "dark", [x, 0.42, z], [0.3, 0.84, 0.22]);
        put(ops, "coat", [x, 1.14, z], [0.42, 0.62, 0.26]);
        put(ops, "skin", [x, 1.58, z], [0.19, 0.24, 0.2]);
        put(ops, "dark", [x, 1.78, z], [0.24, 0.2, 0.26]);
        put(ops, "wood", [x + 0.1, 1.42, z - 0.45], [0.05, 0.05, 1.3]);
    };
    match play {
        "battery" => {
            for gun in 0..6 {
                let x = (gun as f32 - 2.5) * 12.0;
                put(&mut ops, "dark", [x, 1.0, -0.1], [0.3, 0.3, 1.7]);
                put(&mut ops, "wood", [x, 0.6, 0.9], [0.3, 0.3, 2.2]);
                for side in [-0.75, 0.75] {
                    put(&mut ops, "wood", [x + side, 0.65, 0.1], [0.1, 1.3, 1.3]);
                }
                for (dx, dz) in [(-1.6, 1.2), (1.6, 1.0), (1.3, -0.6), (-0.9, 2.6)] {
                    man(&mut ops, &mut put, x + dx, dz);
                }
            }
        }
        "volley" | "run" => {
            if play == "run" {
                ops.push(instance(
                    RUNNER,
                    None,
                    "mesh/skin",
                    transform([0.0, 0.95, -4.0], 0.0, [0.45, 1.9, 0.4]),
                ));
            }
            for file in 0..120u32 {
                let x = (file as f32 - 59.5) * 0.6;
                man(&mut ops, &mut put, x, 0.05 * chance(file));
                man(&mut ops, &mut put, x + 0.1, 0.9 + 0.05 * chance(file + 900));
            }
        }
        _ => man(&mut ops, &mut put, 0.0, 0.0),
    }
    // Trees and a wood beyond, to be hidden.
    for tree in 0..160u32 {
        let (x, z) = if tree < 24 {
            (
                180.0 * (chance(tree) - 0.5),
                -40.0 - 110.0 * chance(tree + 50),
            )
        } else {
            (
                700.0 * (chance(tree) - 0.5),
                170.0 + 60.0 * chance(tree + 50),
            )
        };
        let tall = 6.0 + 7.0 * chance(tree + 90);
        put(
            &mut ops,
            "wood",
            [x, 0.2 * tall, z],
            [0.35, 0.4 * tall, 0.35],
        );
        for bough in 0..4 {
            let seed = tree * 13 + bough;
            let wide = tall * (0.32 + 0.12 * chance(seed));
            put(
                &mut ops,
                "leaf",
                [
                    x + tall * 0.14 * (chance(seed + 1) - 0.5),
                    tall * (0.45 + 0.13 * bough as f32),
                    z + tall * 0.14 * (chance(seed + 2) - 0.5),
                ],
                [wide, tall * 0.18, wide],
            );
        }
    }
    ops
}

fn clouds(bank: &Bank) -> SmokeClouds {
    SmokeClouds(
        bank.clouds
            .iter()
            .map(|cloud| SmokeCloud {
                at: cloud.at,
                hides: cloud.hides,
                spread: cloud.spread,
                ground: cloud.ground,
            })
            .collect(),
    )
}

/// How long a muzzle's flash lights, seconds.
const FLASH: f64 = 0.07;
/// The first handle of the flashes' lights, and how many there are.
const LIGHTS: (u64, usize) = (50_000, 48);
/// Who runs through the smoke.
const RUNNER: u64 = 40_000;
const STEP: f64 = 1.0 / 60.0;

fn main() {
    let arguments = arguments().unwrap_or_else(|error| {
        eprintln!("powder: {error}");
        std::process::exit(2);
    });
    std::fs::create_dir_all(&arguments.out).expect("create the output directory");
    let settings = RendererSettingsDescriptor {
        antialiasing: match arguments.taau {
            Some(_) => Antialiasing::Temporal,
            None => Antialiasing::Msaa4,
        },
        render_scale: arguments.taau.unwrap_or(1.0),
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings,
        ..RendererOptions::default()
    });
    eprintln!("adapter: {:?}", harness.gpu.adapter_summary());
    let hour = hour(&arguments.sun);
    let (width, height, pixels) = panorama(&hour);
    let sky = harness.resources.filtered_texture(
        "texture/sky",
        [width, height],
        &pixels,
        TextureFilter::Linear,
        TextureWrap::Clamp,
    );
    let up = (hour.height / 6.0 + 0.6).clamp(0.0, 1.0);
    let environment = |op| RenderDiff::Environment(op);
    let blown = toward(arguments.toward, 0.0);
    let mut ops = vec![
        RenderDiff::DefineTexture { texture: sky },
        environment(EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                texture: "texture/sky".to_owned(),
                blend: None,
            }),
        }),
        environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
        environment(EnvironmentOp::SetAtmosphere {
            atmosphere: Some(AtmosphereDescriptor {
                sun_radius_degrees: 0.5,
                sun_halo: 0.4,
                sun_radiance: 40.0,
                sky_sun_direction: toward(hour.azimuth, hour.height),
                sky_sun_color: hour.color,
                sky_sun_intensity: hour.intensity,
                ..Default::default()
            }),
        }),
        environment(EnvironmentOp::SetFog {
            fog: Some(FogDescriptor::Exponential {
                color: [0.42, 0.5, 0.6].map(|c: f32| c * up.max(0.05)),
                density: 0.000_25,
            }),
        }),
        environment(EnvironmentOp::SetToneMapping {
            tone_mapping: ToneMappingDescriptor {
                operator: ToneMappingOperator::AcesFilmic,
                exposure: 1.2,
            },
        }),
        environment(EnvironmentOp::SetWind {
            wind: (arguments.wind > 0.0).then_some(WindDescriptor {
                direction: [blown[0], blown[2]],
                strength: arguments.wind / WIND_METRES_PER_SECOND,
                gust: 0.3,
            }),
        }),
        environment(EnvironmentOp::SetRendererSettings { settings }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(77),
            parent: None,
            light: LightDescriptor::Directional {
                color: hour.color,
                intensity: hour.intensity * up,
                enabled: true,
                direction: toward(hour.azimuth, hour.height.max(3.0)).map(|v| -v),
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ];
    ops.extend(scene(&arguments.play));
    harness.apply(ops);

    let (width, height) = arguments.size;
    harness.target = OffscreenTarget::new(&harness.gpu, width, height, harness.renderer.samples());
    let name = arguments
        .name
        .clone()
        .unwrap_or_else(|| format!("{}-{}-{}", arguments.play, arguments.sun, arguments.shot));
    let mut encoder = arguments.video.then(|| {
        std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "rawvideo"])
            .args(["-pix_fmt", "rgba", "-s", &format!("{width}x{height}")])
            .args(["-r", &arguments.rate.to_string(), "-i", "-"])
            .args(["-c:v", "libx264", "-preset", "fast", "-crf", "17"])
            .args(["-pix_fmt", "yuv420p"])
            .arg(arguments.out.join(format!("{name}.mp4")))
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("start ffmpeg")
    });
    let mut bank = Bank::default();
    bank.policy.hides = arguments.hides;
    let shots = shots(&arguments.play, arguments.before + arguments.seconds);
    let wind = [blown[0] * arguments.wind, blown[2] * arguments.wind];
    let (mut fired, mut stepped) = (0, 0.0);
    let (eye, yaw, pitch, fov) = shot(&arguments.play, &arguments.shot);
    let frames = (arguments.seconds * arguments.rate).round() as u32;
    let save = if arguments.save.is_empty() {
        vec![frames.saturating_sub(1)]
    } else {
        arguments.save.clone()
    };
    let mut lit: Vec<bool> = vec![false; LIGHTS.1];
    let mut moved = std::time::Duration::ZERO;
    for frame in 0..frames {
        let time = arguments.before + f64::from(frame) / arguments.rate;
        let begun = std::time::Instant::now();
        while stepped <= time {
            while fired < shots.len() && shots[fired].0 <= stepped {
                bank.discharge(shots[fired].1);
                fired += 1;
            }
            bank.step(STEP as f32, wind);
            stepped += STEP;
        }
        moved += begun.elapsed();
        let mut ops = vec![environment(EnvironmentOp::SetPowderSmoke {
            smoke: Some(PowderSmokeDescriptor {
                clouds: Arc::new(clouds(&bank)),
                billows: arguments.billows,
                drifted: bank.drifted,
                ..PowderSmokeDescriptor::default()
            }),
        })];
        let flashing: Vec<&Shot> = shots[..fired]
            .iter()
            .rev()
            .take_while(|(at, _)| time - at < FLASH + 1.0)
            .filter(|(at, _)| time - at < FLASH)
            .map(|(_, shot)| shot)
            .collect();
        for (index, lit) in lit.iter_mut().enumerate() {
            let handle = RenderHandle::new(LIGHTS.0 + index as u64);
            if std::mem::take(lit) {
                ops.push(RenderDiff::Destroy { handle });
            }
            if let Some(shot) = flashing.get(index) {
                let strong = (shot.grams / 9.0).sqrt();
                ops.push(RenderDiff::CreateLight {
                    handle,
                    parent: None,
                    light: LightDescriptor::Point {
                        color: [1.0, 0.62, 0.28],
                        intensity: 26.0 * strong,
                        enabled: true,
                        position: [shot.at[0], shot.at[1], shot.at[2] - 0.5 * strong],
                        range: Some(9.0 * strong.sqrt()),
                        decay: 2.0,
                        shadow_intent: LightShadowIntent::Disabled,
                        shadow: Default::default(),
                    },
                });
                *lit = true;
            }
        }
        if arguments.play == "run" {
            // Through the smoke before the line and back, at five metres a
            // second.
            let way = (5.0 * (time - arguments.before)) as f32;
            let lap = way.rem_euclid(48.0);
            let (x, speed) = if lap < 24.0 {
                (lap - 12.0, 5.0)
            } else {
                (36.0 - lap, -5.0)
            };
            ops.push(environment(EnvironmentOp::SetFogStirrer {
                id: 1,
                stirrer: FogStirrerDescriptor {
                    position: [x, 1.0, -4.0],
                    radius: 0.75,
                    velocity: [speed, 0.0, 0.0],
                    push: 1.0,
                    clear: 0.9,
                    outward: 0.0,
                },
            }));
            ops.push(RenderDiff::Update {
                handle: RenderHandle::new(RUNNER),
                transform: Some(transform([x, 0.95, -4.0], 0.0, [0.45, 1.9, 0.4])),
                material: None,
                visible: None,
                metadata: None,
            });
        }
        harness.apply(ops);
        harness.at(100.0 + time);
        let camera = RendererCompositionCamera {
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: fov,
                near: 0.05,
                far: 8_000.0,
            },
            ..camera(eye, yaw, pitch)
        };
        let saved = save.contains(&frame);
        if encoder.is_some() || saved {
            let (_, rgba) = harness.render(&camera);
            if let Some(encoder) = &mut encoder {
                (encoder.stdin.as_mut().expect("ffmpeg's input"))
                    .write_all(&rgba)
                    .expect("write a frame to ffmpeg");
            }
            if saved {
                let file = if save.len() == 1 {
                    format!("{name}.png")
                } else {
                    format!("{name}-{frame:04}.png")
                };
                std::fs::write(
                    arguments.out.join(file),
                    encode_png(width, height, &rgba).expect("encode"),
                )
                .expect("write a picture");
            }
        } else {
            harness.renderer.render_offscreen(&camera, &harness.target);
            harness.gpu.wait();
        }
    }
    if let Some(mut encoder) = encoder {
        drop(encoder.stdin.take());
        encoder.wait().expect("finish the film");
    }
    let passes: Vec<String> = (harness.renderer.gpu_readout().passes.iter())
        .filter(|pass| pass.timed_frames > 0)
        .map(|pass| format!("{} {:.3}", pass.pass, pass.median_gpu_ms))
        .collect();
    println!(
        "{name}: {} clouds, {:.3} ms a frame to move them; {}",
        bank.clouds.len(),
        moved.as_secs_f64() * 1e3 / f64::from(frames.max(1)),
        passes.join(", ")
    );
}
