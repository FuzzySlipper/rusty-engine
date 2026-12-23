//! The shared voxel bodies corridor (`voxel-bodies-fixture`), drawn from its
//! saved cameras through the retained path.
//!
//! ```text
//! cargo run --release -p render-wgpu --example voxel_corridor -- --out DIR
//!     [--size 1920x1080] [--ticks 0,600] [--cameras wide,crater,...]
//!     [--frames FROM..TO [--every N] [--camera NAME|walk]]
//!     [--crowd 4,32,128,384,768] [--replay FILE] [--draw chunks|volumes]
//! ```
//!
//! - `--ticks`: draws each camera after that many ticks of the hero sequence
//!   (0 is the undamaged corridor), as `<camera>-<tick>.png`.
//! - `--frames`: draws one camera's frames of the sequence instead, as
//!   `frame-<n>.png`. `walk` walks the doorway from FROM on.
//! - `--crowd`: draws the crowd of `stress` at those counts and each coverage
//!   instead, as `crowd-<count>-<coverage>.png`.
//! - `--replay`: plays a run recorded as JSON instead of the fixture's own.
//! - `--draw`: how the bodies are drawn: as meshes of their chunks (the
//!   default), or as volumes walked cell by cell.

#[path = "../tests/support/mod.rs"]
mod support;
#[path = "../tests/support/voxel_bodies.rs"]
mod voxel_bodies;

use render_wgpu::{encode_png, OffscreenTarget, RendererOptions};
use support::Harness;
use voxel_bodies::{camera_of, dress, play, settings, BodyDrawing, ChunkMeshes, Volumes};
use voxel_bodies_fixture::{
    replay::{hero_replay, Stage},
    staging::{walk, Camera, Light, CAMERAS, LIGHTS},
    stress::{crowd, COVERAGES, CROWD_LIGHTS, CROWD_VIEW},
    STEPS_PER_SECOND,
};

struct Arguments {
    out: std::path::PathBuf,
    size: (u32, u32),
    ticks: Vec<u32>,
    cameras: Vec<String>,
    frames: Option<(u32, u32)>,
    every: u32,
    camera: String,
    crowd: Vec<u32>,
    replay: Option<std::path::PathBuf>,
    draw: String,
}

fn arguments() -> Arguments {
    let mut parsed = Arguments {
        out: Default::default(),
        size: (1920, 1080),
        ticks: vec![0],
        cameras: CAMERAS.map(|camera| camera.name.to_owned()).to_vec(),
        frames: None,
        every: 1,
        camera: "wide".to_owned(),
        crowd: Vec::new(),
        replay: None,
        draw: "chunks".to_owned(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} takes a value"));
        let number = |text: &str| text.parse().unwrap_or_else(|_| panic!("{flag} {text}"));
        match flag.as_str() {
            "--out" => parsed.out = value.into(),
            "--size" => {
                let (width, height) = value.split_once('x').expect("--size is WxH");
                parsed.size = (number(width), number(height));
            }
            "--ticks" => parsed.ticks = value.split(',').map(number).collect(),
            "--cameras" => parsed.cameras = value.split(',').map(str::to_owned).collect(),
            "--frames" => {
                let (from, to) = value.split_once("..").expect("--frames is FROM..TO");
                parsed.frames = Some((number(from), number(to)));
            }
            "--every" => parsed.every = number(&value),
            "--camera" => parsed.camera = value,
            "--replay" => parsed.replay = Some(value.into()),
            "--draw" => parsed.draw = value,
            "--crowd" => parsed.crowd = value.split(',').map(number).collect(),
            _ => panic!("unknown flag {flag}"),
        }
    }
    parsed.ticks.sort_unstable();
    assert!(!parsed.out.as_os_str().is_empty(), "--out is required");
    parsed
}

fn named(name: &str) -> Camera {
    let camera = CAMERAS.into_iter().find(|camera| camera.name == name);
    camera.unwrap_or_else(|| panic!("no camera {name}"))
}

fn drawing(a: &Arguments) -> Box<dyn BodyDrawing> {
    match a.draw.as_str() {
        "chunks" => Box::new(ChunkMeshes::default()),
        "volumes" => Box::new(Volumes::default()),
        other => panic!("no way to draw {other}"),
    }
}

/// A renderer dressed for the scene under `lights`.
fn harness(a: &Arguments, lights: &[Light], props: bool) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: settings(),
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, a.size.0, a.size.1, 1);
    let ops = dress(&mut harness.resources, lights, props);
    harness.apply(ops);
    harness
}

fn save(a: &Arguments, harness: &mut Harness, camera: &Camera, name: String) {
    let (stats, rgba) = harness.render(&camera_of(camera));
    let png = encode_png(a.size.0, a.size.1, &rgba).expect("encode the frame");
    std::fs::write(a.out.join(&name), png).expect("write the frame");
    println!("{name}: {} draws, {} lights", stats.draws, stats.lights);
}

fn main() {
    let a = arguments();
    std::fs::create_dir_all(&a.out).expect("create the output directory");
    if !a.crowd.is_empty() {
        for coverage in COVERAGES {
            for &count in &a.crowd {
                let mut harness = harness(&a, &CROWD_LIGHTS, false);
                let (mut drawing, mut stage) = (drawing(&a), Stage::default());
                let events = crowd(count, coverage);
                play(&mut harness, &mut *drawing, &mut stage, &events);
                let name = format!("crowd-{count}-{}.png", coverage.name);
                save(&a, &mut harness, &CROWD_VIEW, name);
            }
        }
        return;
    }
    let mut harness = harness(&a, &LIGHTS, true);

    let replay = a.replay.as_ref().map_or_else(hero_replay, |path| {
        let recorded = std::fs::read(path).expect("read the replay");
        serde_json::from_slice(&recorded).expect("a replay")
    });
    let mut drawing = drawing(&a);
    let mut stage = Stage::default();
    let mut done = 0;
    let mut advance = |harness: &mut Harness, to: u32| {
        while done < to && (done as usize) < replay.ticks.len() {
            let events = &replay.ticks[done as usize];
            play(harness, &mut *drawing, &mut stage, events);
            done += 1;
        }
    };

    if let Some((from, to)) = a.frames {
        for (index, tick) in (from..to).step_by(a.every as usize).enumerate() {
            advance(&mut harness, tick + 1);
            let camera = if a.camera == "walk" {
                walk(f64::from(tick - from) / f64::from(STEPS_PER_SECOND))
            } else {
                named(&a.camera)
            };
            save(&a, &mut harness, &camera, format!("frame-{index:04}.png"));
        }
        return;
    }
    for &tick in &a.ticks {
        // Tick 0's events create the scene; each later tick changes it.
        advance(&mut harness, tick + 1);
        for name in &a.cameras {
            save(&a, &mut harness, &named(name), format!("{name}-{tick}.png"));
        }
    }
}
