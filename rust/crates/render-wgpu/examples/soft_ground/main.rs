//! Marks in soft ground (#12376): a man, and a horse with a cart, walk
//! through snow, a muddy lane and over a beach, and the ground keeps where
//! they trod.
//!
//! ```text
//! cargo run --release -p render-wgpu --example soft_ground -- SHOT --out DIR
//!     [--size 1920x1080] [--rate HZ] [--seconds S] [--cell M] [--ground M]
//!     [--still S,S,...] [--marks yes|no] [--occlusion yes|no]
//!     [--antialiasing msaa|temporal] [--as heightfield|mesh]
//!     [--rays no|shadows|direct] [--time FRAMES] [--snowfall AMOUNT]
//!     [--texels N]
//! ```
//!
//! Shots: `follow` behind the man, `low` beside his way as he comes past,
//! `cart` beside the horse's way, `above` over both. A shot is a film of
//! `--seconds`, or a picture at each `--still`; with `--time` it is what the
//! GPU takes for the view at the first `--still`, the walkers going on. As a
//! `mesh`, the ground is a smooth voxel surface, `--ground` metres a voxel.
//! With a `--snowfall` the weather's snow is what lies on the field, 0 to 1.
//! With `--texels` the ground's pictures are crisp pixels, that many a metre,
//! and so are the marks.

#[path = "../../tests/support/mod.rs"]
mod support;
#[path = "../../tests/terrain/mod.rs"]
mod terrain;

mod scene;
mod walk;

use std::{
    io::Write as _,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Instant,
};

use glam::Vec3;
use render_host_contracts::RendererCompositionCamera;
use render_model::RendererSettingsDescriptor;
use render_model::{AmbientOcclusionMode, Antialiasing, EnvironmentOp, RenderDiff};
use render_wgpu::{encode_png, OffscreenTarget, RendererOptions};
use support::Harness;
use svc_ground_marks::{Grid, Ground, GroundMarks};
use walk::{Path, Tracks};

struct Arguments {
    shot: String,
    out: PathBuf,
    size: [u32; 2],
    rate: u32,
    seconds: f32,
    cell: f64,
    ground: f64,
    stills: Vec<f32>,
    marks: bool,
    occlusion: bool,
    antialiasing: Antialiasing,
    mesh: bool,
    rays: String,
    timed: u32,
}

fn arguments() -> Arguments {
    let mut args = std::env::args().skip(1);
    let mut parsed = Arguments {
        shot: args.next().expect("a shot: follow, low, cart, above"),
        out: PathBuf::new(),
        size: [1920, 1080],
        rate: 60,
        seconds: 12.0,
        cell: 0.02,
        ground: 0.25,
        stills: Vec::new(),
        marks: true,
        occlusion: true,
        antialiasing: Antialiasing::Msaa4,
        mesh: false,
        rays: "no".into(),
        timed: 0,
    };
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} takes a value"));
        let number = || -> f64 { value.parse().unwrap_or_else(|_| panic!("{flag} {value}")) };
        match flag.as_str() {
            "--out" => parsed.out = value.into(),
            "--size" => {
                let (width, height) = value.split_once('x').expect("--size is WxH");
                parsed.size = [width, height].map(|side| side.parse().expect("a size"));
            }
            "--rate" => parsed.rate = number() as u32,
            "--seconds" => parsed.seconds = number() as f32,
            "--cell" => parsed.cell = number(),
            "--ground" => parsed.ground = number(),
            "--marks" => parsed.marks = value == "yes",
            "--as" => parsed.mesh = value == "mesh",
            "--rays" => parsed.rays = value,
            "--snowfall" => {
                let _ = scene::SNOWFALL.set(number() as f32);
            }
            "--texels" => {
                let _ = scene::TEXELS.set(number() as f32);
            }
            "--time" => parsed.timed = number() as u32,
            "--occlusion" => parsed.occlusion = value == "yes",
            "--antialiasing" => {
                parsed.antialiasing = match value.as_str() {
                    "temporal" => Antialiasing::Temporal,
                    _ => Antialiasing::Msaa4,
                }
            }
            "--still" => {
                parsed.stills = (value.split(','))
                    .map(|part| part.parse().expect("--still is S,S,..."))
                    .collect();
            }
            _ => panic!("unknown flag {flag}"),
        }
    }
    parsed
}

/// A camera at `eye` that looks at `at`.
fn looking(eye: Vec3, at: Vec3, fov: f64) -> RendererCompositionCamera {
    let d = (at - eye).normalize();
    let yaw = d.x.atan2(-d.z).to_degrees();
    let mut camera = support::camera(
        eye.as_dvec3().to_array(),
        f64::from(yaw),
        f64::from(d.y.asin().to_degrees()),
    );
    camera.projection = render_host_contracts::RendererCameraProjection::Perspective {
        fov_y_degrees: fov,
        near: 0.05,
        far: 600.0,
    };
    camera
}

const MAN_WAY: Path = Path {
    aside: 0.0,
    from: 16.0,
    winds: 0.7,
};
const HORSE_WAY: Path = Path {
    aside: 2.6,
    from: 22.0,
    winds: 0.9,
};
const MAN_SPEED: f32 = 1.4;
const HORSE_SPEED: f32 = 1.5;

struct Shot {
    /// How far along its way each walker is as it begins.
    man: f32,
    horse: f32,
    camera: Box<dyn Fn(f32) -> RendererCompositionCamera>,
}

fn over(x: f32, z: f32, up: f32) -> Vec3 {
    Vec3::new(x, scene::height(x, z) + up, z)
}

fn shot(name: &str) -> Shot {
    match name {
        "follow" => Shot {
            man: 4.0,
            horse: 2.0,
            camera: Box::new(|t| {
                let man = MAN_WAY.at(4.0 + MAN_SPEED * t);
                let eye = over(man.x + 1.5, man.z + 3.6, 1.75);
                looking(eye, man + Vec3::new(-0.2, 0.55, -0.6), 52.0)
            }),
        },
        "low" => Shot {
            man: 5.0,
            horse: 0.0,
            camera: Box::new(|t| {
                let at = MAN_WAY.at(9.5);
                let eye = over(at.x - 1.9, at.z - 1.7 + t * 0.06, 0.75);
                looking(eye, at + Vec3::new(0.0, 0.32, 0.4), 50.0)
            }),
        },
        "cart" => Shot {
            man: 26.0,
            horse: 17.0,
            camera: Box::new(|t| {
                let horse = HORSE_WAY.at(16.0 + HORSE_SPEED * t);
                let eye = over(horse.x + 3.4, horse.z + 1.5, 1.5);
                looking(eye, horse + Vec3::new(-0.4, 0.7, 2.4), 55.0)
            }),
        },
        "above" => Shot {
            man: 14.0,
            horse: 16.0,
            camera: Box::new(|t| {
                let z = 9.0 - t * 1.5;
                looking(over(-6.0, z, 5.5), over(1.4, z - 6.0, 0.0), 55.0)
            }),
        },
        _ => panic!("no shot {name}"),
    }
}

struct Video(Child);

impl Video {
    fn new(path: PathBuf, size: [u32; 2], rate: u32) -> Self {
        let child = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "rawvideo"])
            .args(["-pix_fmt", "rgba"])
            .args(["-s", &format!("{}x{}", size[0], size[1])])
            .args(["-r", &rate.to_string(), "-i", "-"])
            .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "17"])
            .args(["-pix_fmt", "yuv420p"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .expect("ffmpeg starts");
        Self(child)
    }

    fn frame(&mut self, rgba: &[u8]) {
        let input = self.0.stdin.as_mut().expect("ffmpeg's input");
        input.write_all(rgba).expect("ffmpeg takes a frame");
    }

    fn finish(mut self) {
        drop(self.0.stdin.take());
        assert!(self.0.wait().expect("ffmpeg ends").success());
    }
}

struct Stage {
    harness: Harness,
    tracks: Tracks,
    draws_marks: bool,
    man: f32,
    horse: f32,
    limbs: u64,
}

impl Stage {
    /// Walk on by `seconds`: what is trodden, and the ops that draw it.
    fn walk(&mut self, seconds: f32) -> Vec<RenderDiff> {
        self.man += MAN_SPEED * seconds;
        self.horse += HORSE_SPEED * seconds;
        let man = walk::man(&MAN_WAY, self.man, MAN_SPEED);
        let horse = walk::horse(&HORSE_WAY, self.horse, HORSE_SPEED);
        self.tracks.man(&man);
        self.tracks.horse(&horse);
        let mut ops = scene::walkers(Some(&man), Some(&horse), &mut self.limbs);
        for (id, tile) in self.tracks.marks.changes() {
            if self.draws_marks {
                ops.push(RenderDiff::Environment(match tile {
                    Some(tile) => EnvironmentOp::SetMarkTile { id, tile },
                    None => EnvironmentOp::RemoveMarkTile { id },
                }));
            }
        }
        ops
    }
}

/// The passes' medians over frames of the shot from `from` on, the walkers
/// going on and pressing.
fn time(stage: &mut Stage, a: &Arguments, shot: &Shot, from: f32) {
    let step = 1.0 / a.rate as f32;
    let mut walked = Vec::new();
    for frame in 0..a.timed {
        let t = from + frame as f32 * step;
        let began = Instant::now();
        let ops = stage.walk(step);
        stage.harness.apply(ops);
        walked.push(began.elapsed().as_secs_f64() * 1000.0);
        stage.harness.renderer.set_presentation_time(f64::from(t));
        let camera = (shot.camera)(from);
        let harness = &mut stage.harness;
        harness.renderer.render_offscreen(&camera, &harness.target);
    }
    // Reading back waits for the GPU, and one more frame takes in the times
    // that came back meanwhile, so that every pass has one.
    let harness = &mut stage.harness;
    harness.target.read_rgba(&harness.gpu);
    let camera = (shot.camera)(from);
    harness.renderer.render_offscreen(&camera, &harness.target);
    walked.sort_by(f64::total_cmp);
    let readout = stage.harness.renderer.gpu_readout();
    let passes: Vec<String> = (readout.passes.iter())
        .filter(|timing| timing.timed_frames > 0 && timing.within.is_none())
        .map(|timing| format!("{} {:.4}", timing.pass, timing.median_gpu_ms))
        .collect();
    let whole: f64 = (readout.passes.iter())
        .filter(|timing| timing.timed_frames > 0 && timing.within.is_none())
        .map(|timing| timing.median_gpu_ms)
        .sum();
    println!(
        "TIMED {} marks {} mesh {} rays {}: {whole:.4} ms; {}; walking {:.3} ms; {:?}",
        a.shot,
        a.marks,
        a.mesh,
        a.rays,
        passes.join(", "),
        walked[walked.len() / 2],
        readout.ground_marks,
    );
}

fn main() {
    let a = arguments();
    std::fs::create_dir_all(&a.out).expect("the directory for what is drawn");
    let ray_turn = (a.rays != "no").then(support::ray_gpu);
    let mut harness = Harness::on(
        (ray_turn.as_ref()).map_or_else(support::gpu, |(_, gpu)| gpu.clone()),
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ambient_occlusion: if a.occlusion {
                    AmbientOcclusionMode::ScreenSpace
                } else {
                    AmbientOcclusionMode::Disabled
                },
                ambient_occlusion_radius: 0.6,
                antialiasing: a.antialiasing,
                ray_traced_shadows: a.rays == "shadows",
                ray_traced_direct_light: a.rays == "direct",
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, a.size[0], a.size[1], samples);
    let mut ops = scene::dress(&mut harness.resources, a.marks.then_some(a.cell));
    if a.mesh {
        let paint = ops.iter().find_map(|op| match op {
            RenderDiff::DefineMaterial { material } if material.id == scene::GROUND => {
                Some(material.clone())
            }
            _ => None,
        });
        let paint = paint.expect("the ground's material");
        ops.extend(scene::mesh_ground(a.ground as f32, &paint));
    } else {
        ops.extend(scene::terrain(a.ground).settle([0.0, -4.0]));
    }
    harness.apply(ops);

    let mut marks = GroundMarks::new(Grid {
        cell_size: a.cell,
        ..Grid::default()
    });
    for (id, ground) in [
        Ground {
            rim: 0.10,
            slope: 3.0,
        },
        Ground {
            rim: 0.5,
            slope: 1.4,
        },
        Ground {
            rim: 0.35,
            slope: 0.7,
        },
    ]
    .into_iter()
    .enumerate()
    {
        marks.set_ground(id as u8 + 1, ground);
    }
    let shot = shot(&a.shot);
    let mut stage = Stage {
        harness,
        tracks: Tracks::new(marks),
        draws_marks: a.marks,
        man: 0.0,
        horse: 0.0,
        limbs: 0,
    };
    // How each came this far.
    let step = 1.0 / a.rate as f32;
    let lead = (shot.man / MAN_SPEED).max(shot.horse / HORSE_SPEED);
    stage.man = shot.man - lead * MAN_SPEED;
    stage.horse = shot.horse - lead * HORSE_SPEED;
    let began = Instant::now();
    let steps = (lead / step).round() as u32;
    let mut ops = Vec::new();
    for _ in 0..steps {
        ops = stage.walk(step);
        ops.retain(|op| !matches!(op, RenderDiff::Update { .. }));
        stage.harness.apply(std::mem::take(&mut ops));
    }
    println!(
        "{steps} steps walked in {:.1} ms, {} tiles, {} KiB",
        began.elapsed().as_secs_f64() * 1000.0,
        stage.tracks.marks.tiles(),
        stage.tracks.marks.bytes() / 1024,
    );

    let mut stills = a.stills.clone();
    let mut video = (stills.is_empty())
        .then(|| Video::new(a.out.join(format!("{}.mp4", a.shot)), a.size, a.rate));
    let frames = (a.seconds / step).round() as u32;
    let mut slowest = 0.0f64;
    for frame in 0..=frames {
        let t = frame as f32 * step;
        let began = Instant::now();
        ops.extend(stage.walk(if frame == 0 { 0.0 } else { step }));
        slowest = slowest.max(began.elapsed().as_secs_f64() * 1000.0);
        stage.harness.apply(std::mem::take(&mut ops));
        stage.harness.renderer.set_presentation_time(f64::from(t));
        let camera = (shot.camera)(t);
        let still = stills.first().is_some_and(|still| *still <= t);
        if still && a.timed > 0 {
            time(&mut stage, &a, &shot, t);
            break;
        }
        if let Some(video) = &mut video {
            video.frame(&stage.harness.render(&camera).1);
        } else if still {
            // A temporal stage gathers its frames.
            for _ in 0..if samples == 1 { 24 } else { 1 } {
                stage.harness.render(&camera);
            }
            let (_, rgba) = stage.harness.render(&camera);
            let png = encode_png(a.size[0], a.size[1], &rgba).expect("encode the frame");
            std::fs::write(a.out.join(format!("{}-{t:.1}.png", a.shot)), png)
                .expect("write the frame");
            stills.remove(0);
        } else if stills.is_empty() {
            break;
        }
    }
    if let Some(video) = video {
        video.finish();
    }
    let gpu = stage.harness.renderer.gpu_readout();
    println!("{:?}", gpu.ground_marks);
    println!("the slowest step walked in {slowest:.2} ms");
}
