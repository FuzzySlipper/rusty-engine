//! Weather over a valley (`docs/skies.md`): the clouds from fixed places,
//! drawn frame by frame at its own times, so two builds, or two settings,
//! can be laid beside each other.
//!
//! ```text
//! cargo run --release -p render-wgpu --example skies -- --out DIR
//!     --shot town|ridge|up|lake|back|high|above|within [--weather NAME]
//!     [--sun noon|afternoon|low|set|dusk|dawn|moon] [--clouds off|low|high]
//!     [--from SECONDS] [--frames N] [--lapse X] [--rate FPS]
//!     [--hours HOUR] [--valley-fog SHARE] [--walk M/S] [--turn DEG/S] [--yaw DEG] [--pitch DEG] [--fov DEG]
//!     [--strikes 30,75] [--lights N]
//!     [--cover 0..1] [--taau SCALE] [--size 1920x1080] [--save 0,59] [--video] [--name NAME]
//! ```
//!
//! - `--weather`: `clear`, `fair`, `broken`, `overcast`, `snow`, `front` (a
//!   line of storms that comes in from the west and passes over the town),
//!   `storm` (one tall cell beyond the hills), `far` (the same past the
//!   horizon), `evening` (a broken deck), `hills` (a day's rain as the hills
//!   shape it, at `--hours`), `thunder` (storms a front brings, 15 km west at
//!   `--hours 15`).
//! - `--strikes`: the frames at which lightning strikes within the storm of
//!   `thunder`; each flickers for about a fifth of a second. `--lights` holds
//!   so many lights in it instead.
//! - `--cover`: the layer's coverage in place of the weather's.
//! - `--lapse`: how many seconds of weather pass in one of the film.
//! - Without `--frames` it draws 48, which settles what filters over frames.
//!
//! Prints the passes' median GPU times.

#[path = "../../tests/support/mod.rs"]
mod support;

mod hills;
mod land;
mod sky;

use std::io::Write as _;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::{encode_png, OffscreenTarget, RendererOptions};
use sky::{hour, panorama, toward};
use support::*;

struct Arguments {
    out: std::path::PathBuf,
    name: Option<String>,
    shot: String,
    weather: String,
    sun: String,
    clouds: VolumetricCloudsQuality,
    from: f64,
    hours: f64,
    valley_fog: f64,
    frames: u32,
    lapse: f64,
    rate: f64,
    walk: f64,
    turn: f64,
    yaw: Option<f64>,
    pitch: Option<f64>,
    fov: f64,
    strikes: Vec<u32>,
    lights: u32,
    cover: Option<f32>,
    taau: Option<f32>,
    size: (u32, u32),
    save: Vec<u32>,
    video: bool,
}

fn arguments() -> Result<Arguments, String> {
    let mut args = std::env::args().skip(1);
    let mut a = Arguments {
        out: "out-skies".into(),
        name: None,
        shot: "town".into(),
        weather: "fair".into(),
        sun: "afternoon".into(),
        clouds: VolumetricCloudsQuality::High,
        from: 100.0,
        hours: 14.5,
        valley_fog: 1.0,
        frames: 48,
        lapse: 1.0,
        rate: 60.0,
        walk: 0.0,
        turn: 0.0,
        yaw: None,
        pitch: None,
        fov: 65.0,
        strikes: Vec::new(),
        lights: 0,
        cover: None,
        taau: None,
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
            "--shot" => a.shot = value()?,
            "--weather" => a.weather = value()?,
            "--sun" => a.sun = value()?,
            "--clouds" => {
                a.clouds = match value()?.as_str() {
                    "off" => VolumetricCloudsQuality::Off,
                    "low" => VolumetricCloudsQuality::Low,
                    _ => VolumetricCloudsQuality::High,
                }
            }
            "--from" => a.from = number(value()?)?,
            "--hours" => a.hours = number(value()?)?,
            "--valley-fog" => a.valley_fog = number(value()?)?,
            "--frames" => a.frames = number(value()?)? as u32,
            "--lapse" => a.lapse = number(value()?)?,
            "--rate" => a.rate = number(value()?)?,
            "--walk" => a.walk = number(value()?)?,
            "--turn" => a.turn = number(value()?)?,
            "--yaw" => a.yaw = Some(number(value()?)?),
            "--pitch" => a.pitch = Some(number(value()?)?),
            "--fov" => a.fov = number(value()?)?,
            "--taau" => a.taau = Some(number(value()?)? as f32),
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
            "--strikes" => {
                a.strikes = value()?
                    .split(',')
                    .map(|frame| frame.parse().map_err(|_| "--strikes frames".to_owned()))
                    .collect::<Result<_, _>>()?;
            }
            "--lights" => a.lights = number(value()?)? as u32,
            "--cover" => a.cover = Some(number(value()?)? as f32),
            "--video" => a.video = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

fn layer(
    coverage: f32,
    altitude: f32,
    scale: f32,
    thickness: f32,
    kind: CloudKind,
) -> CloudsDescriptor {
    CloudsDescriptor {
        coverage,
        drift: [14.0, 3.0],
        altitude,
        scale,
        color: [1.0; 3],
        thickness,
        kind,
        twilight_degrees: 6.0,
        pixel_metres: 0.0,
        shade_steps: 0,
        edge_sharpness: 0.0,
        detail_erosion: 0.0,
        ..Default::default()
    }
}

fn cell(center: [f32; 2], radius: f32, thickness: f32, darkness: f32) -> CloudRegionDescriptor {
    CloudRegionDescriptor {
        center,
        radius,
        coverage: 0.95,
        darkness,
        drift: [14.0, 3.0],
        kind: CloudKind::Cumulonimbus,
        thickness,
        rain: 0.8,
        ..Default::default()
    }
}

/// The layer and the regions of a weather.
fn weather(name: &str) -> (CloudsDescriptor, Vec<CloudRegionDescriptor>) {
    use CloudKind::*;
    match name {
        "clear" => (layer(0.0, 1400.0, 800.0, 900.0, Cumulus), vec![]),
        // A game's usual settings: smaller clouds, and tall ones by the layer.
        "small" => (layer(0.5, 1500.0, 600.0, 900.0, Cumulus), vec![]),
        "towers" => (layer(0.6, 1500.0, 600.0, 2000.0, Cumulonimbus), vec![]),
        "broken" => (layer(0.6, 1500.0, 1000.0, 1100.0, Cumulus), vec![]),
        "evening" => (layer(0.5, 1800.0, 900.0, 800.0, Cumulus), vec![]),
        // High ice over a lower deck, which keeps the light longest.
        "wisps" => (
            CloudsDescriptor {
                wisps: 0.65,
                ..layer(0.3, 1600.0, 900.0, 700.0, Cumulus)
            },
            vec![],
        ),
        // The hills stand in it.
        "low" => (layer(0.75, 260.0, 900.0, 350.0, Stratus), vec![]),
        // A tall storm lit from within.
        "glass" => (
            layer(0.3, 1400.0, 800.0, 800.0, Cumulus),
            vec![CloudRegionDescriptor {
                rain: 0.0,
                glow: [0.35, 0.9, 0.8],
                ..cell([-24_000.0, -2_000.0], 7_500.0, 12_500.0, 0.6)
            }],
        ),
        "overcast" => (layer(0.95, 1100.0, 1200.0, 700.0, Stratus), vec![]),
        "snow" => (layer(0.8, 900.0, 1500.0, 500.0, Stratus), vec![]),
        "storm" => (
            layer(0.3, 1400.0, 800.0, 800.0, Cumulus),
            vec![cell([-21_000.0, -3_000.0], 7_000.0, 10_500.0, 0.5)],
        ),
        "far" => (
            layer(0.3, 1400.0, 800.0, 800.0, Cumulus),
            vec![cell([-90_000.0, 0.0], 12_000.0, 10_500.0, 0.5)],
        ),
        "front" => (
            layer(0.35, 1400.0, 800.0, 900.0, Cumulus),
            (0..12)
                .map(|at| {
                    let along = at as f32 - 5.5;
                    let odd = (at * 7 % 5) as f32 / 4.0;
                    cell(
                        [
                            -30_000.0 - 2_500.0 * odd - 260.0 * along * along,
                            along * 7_000.0,
                        ],
                        5_200.0 + 2_600.0 * odd,
                        6_000.0 + 3_500.0 * odd,
                        0.6,
                    )
                })
                .collect(),
        ),
        _ => (layer(0.35, 1400.0, 800.0, 900.0, Cumulus), vec![]),
    }
}

/// An eye and where it looks: position, yaw and pitch.
fn shot(name: &str) -> ([f64; 3], f64, f64) {
    let standing = |x: f32, z: f32, up: f64| {
        [
            f64::from(x),
            f64::from(land::ground(x, z)) + up,
            f64::from(z),
        ]
    };
    match name {
        "ridge" => (standing(620.0, 900.0, 3.0), 280.0, 4.0),
        "up" => (standing(-36.0, 1.0, 1.7), 270.0, 42.0),
        "lake" => (standing(690.0, -620.0, 2.0), 262.0, 5.0),
        "back" => (standing(-60.0, 1.0, 1.7), 90.0, 12.0),
        "high" => ([0.0, 900.0, 3_000.0], 280.0, -9.0),
        "above" => ([0.0, 4_200.0, 0.0], 270.0, -8.0),
        "within" => ([0.0, 1_750.0, 0.0], 270.0, 2.0),
        _ => (standing(-36.0, 1.0, 1.7), 270.0, 14.0),
    }
}

/// The lights within the storm at a frame: a stroke of each strike that goes
/// on, flickering, somewhere in the cloud.
fn lightning(arguments: &Arguments, frame: u32) -> Vec<CloudLightDescriptor> {
    let light = |at: u32, strength: f32| {
        let part = |by: u32| (at.wrapping_mul(by) % 97) as f32 / 96.0 - 0.5;
        CloudLightDescriptor {
            center: [
                -hills::STORM_OFF as f32 + 3_000.0 + 3_000.0 * part(41),
                14_000.0 * part(59),
            ],
            height: 0.0,
            reach: 4_000.0,
            color: [1.3, 1.5, 2.0].map(|part| part * strength),
            ground: 0.0,
        }
    };
    if arguments.lights > 0 {
        return (0..arguments.lights).map(|at| light(at, 1.5)).collect();
    }
    // The strokes of a strike, by the sixtieth of a second.
    const STROKES: [f32; 13] = [
        0.6, 2.2, 1.2, 0.4, 0.0, 0.0, 1.6, 2.4, 1.0, 0.5, 0.9, 0.3, 0.1,
    ];
    (arguments.strikes.iter())
        .filter_map(|strike| {
            let since = f64::from(frame.checked_sub(*strike)?) / arguments.rate * 60.0;
            Some(light(*strike, *STROKES.get(since as usize)?))
        })
        .filter(|light| light.is_lit())
        .collect()
}

fn main() {
    let arguments = arguments().unwrap_or_else(|error| {
        eprintln!("skies: {error}");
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
        volumetric_clouds: arguments.clouds,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings,
        ..RendererOptions::default()
    });
    eprintln!("adapter: {:?}", harness.gpu.adapter_summary());
    let hour = hour(&arguments.sun);
    let sun = toward(hour.azimuth, hour.height);
    let (width, height, pixels) = panorama(&hour);
    let sky = harness.resources.filtered_texture(
        "texture/sky",
        [width, height],
        &pixels,
        TextureFilter::Linear,
        TextureWrap::Clamp,
    );
    // Under a sun near the horizon the ground's light comes from a little
    // higher, as a game keeps it.
    let ground_sun = toward(hour.azimuth, hour.height.max(3.0));
    let up = (hour.height / 6.0 + 0.6).clamp(0.0, 1.0);
    let (mut clouds, regions) = weather(&arguments.weather);
    clouds.coverage = arguments.cover.unwrap_or(clouds.coverage);
    let environment = |op| RenderDiff::Environment(op);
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
                sky_sun_direction: sun,
                sky_sun_color: hour.color,
                sky_sun_intensity: hour.intensity,
                ..Default::default()
            }),
        }),
        environment(EnvironmentOp::SetFog {
            fog: Some(FogDescriptor::Exponential {
                color: [0.42, 0.5, 0.6].map(|c: f32| c * up.max(0.05)),
                density: 0.000_05,
            }),
        }),
        environment(EnvironmentOp::SetToneMapping {
            tone_mapping: ToneMappingDescriptor {
                operator: ToneMappingOperator::AcesFilmic,
                exposure: 1.2,
            },
        }),
        environment(EnvironmentOp::SetRendererSettings { settings }),
        environment(EnvironmentOp::SetClouds {
            clouds: Some(clouds),
        }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(77),
            parent: None,
            light: LightDescriptor::Directional {
                color: hour.color,
                intensity: hour.intensity * up,
                enabled: true,
                direction: ground_sun.map(|v| -v),
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ];
    if arguments.sun == "moon" {
        ops.push(environment(EnvironmentOp::SetMoon {
            slot: 0,
            moon: Some(MoonDescriptor {
                direction: toward(235.0, 34.0),
                radius_degrees: 0.9,
                color: [0.75, 0.82, 1.0],
                radiance: 4.0,
                phase: 0.9,
                earthshine: 0.02,
                halo: 0.15,
                light_intensity: 0.12,
                ..Default::default()
            }),
        }));
    }
    for (id, region) in regions.into_iter().enumerate() {
        ops.push(environment(EnvironmentOp::SetCloudRegion {
            id: id as u32,
            region,
        }));
    }
    ops.extend(land::scene(&mut harness.resources));
    harness.apply(ops);

    let (width, height) = arguments.size;
    harness.target = OffscreenTarget::new(&harness.gpu, width, height, harness.renderer.samples());
    let name = arguments
        .name
        .clone()
        .unwrap_or_else(|| format!("{}-{}-{}", arguments.weather, arguments.sun, arguments.shot));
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
    let (eye, yaw, pitch) = shot(&arguments.shot);
    let yaw = arguments.yaw.unwrap_or(yaw);
    let pitch = arguments.pitch.unwrap_or(pitch);
    let save = if arguments.save.is_empty() {
        vec![arguments.frames.saturating_sub(1)]
    } else {
        arguments.save.clone()
    };
    // A map lasts so many seconds of the film.
    const MAP_SECONDS: f64 = 4.0;
    let thunder = arguments.weather == "thunder";
    let hills = (thunder || arguments.weather == "hills")
        .then(|| hills::Hills::new(arguments.valley_fog, thunder));
    let mut struck = 0;
    let mut mapped = 0.0;
    for frame in 0..arguments.frames {
        let seconds = f64::from(frame) / arguments.rate;
        harness.at(arguments.from + seconds * arguments.lapse);
        if let Some(hills) = hills.as_ref().filter(|_| frame == 0 || seconds >= mapped) {
            let length = MAP_SECONDS * arguments.lapse;
            let map = hills.map(
                [eye[0], eye[2]],
                arguments.hours + mapped * arguments.lapse / 3600.0,
                length / 3600.0,
                arguments.from + mapped * arguments.lapse,
                length,
            );
            mapped += MAP_SECONDS;
            harness.apply(vec![
                environment(EnvironmentOp::SetWeatherMap { map: Some(map) }),
                environment(EnvironmentOp::SetWetness {
                    wetness: Some(WetnessDescriptor {
                        wetness: 0.0,
                        puddles: 0.4,
                        frozen: 0.0,
                    }),
                }),
            ]);
        }
        let lights = lightning(&arguments, frame);
        let lit = lights.len() as u32;
        harness.apply(
            (lights.into_iter().zip(0..))
                .map(|(light, id)| environment(EnvironmentOp::SetCloudLight { id, light }))
                .chain((lit..struck).map(|id| environment(EnvironmentOp::RemoveCloudLight { id })))
                .collect(),
        );
        struck = lit;
        let heading = yaw.to_radians();
        let walked = arguments.walk * seconds;
        let camera = RendererCompositionCamera {
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: arguments.fov,
                near: 0.1,
                far: 40_000.0,
            },
            ..camera(
                [
                    eye[0] + heading.sin() * walked,
                    eye[1],
                    eye[2] - heading.cos() * walked,
                ],
                yaw + arguments.turn * seconds,
                pitch,
            )
        };
        let pictured = encoder.is_some() || save.contains(&frame);
        if pictured {
            let (_, rgba) = harness.render(&camera);
            if let Some(encoder) = &mut encoder {
                (encoder.stdin.as_mut().expect("ffmpeg's input"))
                    .write_all(&rgba)
                    .expect("write a frame to ffmpeg");
            }
            if save.contains(&frame) {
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
    println!("{name} {:?}: {}", arguments.clouds, passes.join(", "));
}
