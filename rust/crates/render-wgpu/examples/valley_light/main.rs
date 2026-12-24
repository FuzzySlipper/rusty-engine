//! Whether light holds still while the camera moves, and how soon it answers
//! an edit: the valley (`scene`) seen from 620 m off, down its street and
//! into the hall at its end, with fixed patches of the world (`watch`)
//! measured in every picture.
//!
//! ```text
//! cargo run --release -p render-wgpu --example valley_light -- MODE --out DIR
//!     [--size 1920x1080] [--hour day|night] [--hatch shut|open]
//!     [--sun-range M] [--sun-texels N] [--sun-soft on] [--steady yes]
//!     [--shadows raster|traced]
//!     [--sky-range M] [--sky-texels N] [--probes EX,EY,EZ,SPACING[,BOUNCES]|off]
//!     [--anchor X,Y,Z] [--origin X,Y,Z] [--budget LAYERS]
//!     [--lamp-texels N] [--fill LEVEL] [--trees N]
//!     [--occlusion off|screen|traced] [--antialiasing off|msaa|temporal]
//!     [--stand M,M,...] [--seconds S] [--rate HZ] [--rounds N]
//! ```
//!
//! Modes:
//! - `stills`: a picture from each `--stand` distance along the way in, its
//!   indirect light settled.
//! - `reference`: what `stills` draws and measures, by the offline reference's
//!   independent paths (a GPU with ray queries), and `reference.csv`. The fill
//!   reaches only what leaves the scene there: compare with `--fill 0`.
//! - `sweep`: the way in as a video whose every frame is settled, so what
//!   changes is the distance's doing alone, and `sweep.csv`.
//! - `fly`: the same way in, each frame drawn once, as a camera in flight
//!   draws it, so what waits its turn shows; and `fly.csv`.
//! - `walk`: the last 90 m in and back out at a run in real time, indirect
//!   light following as it does in a product, and `walk.csv`.
//! - `breach`: from each `--stand`, the hatch opened and shut again in real
//!   time, and `breach-M.csv`.
//! - `cost`: standing still, running, and standing still while the hatch, a
//!   cart or the sun moves, as a line of JSON each.

#[path = "../../tests/support/mod.rs"]
mod support;

mod scene;
mod watch;

use std::{
    fmt::Write as _,
    io::Write as _,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{channel, sync_channel, Receiver, SyncSender},
    time::{Duration, Instant},
};

use render_host_contracts::{
    RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
};
use render_model::{AmbientOcclusionMode, Antialiasing, RendererSettingsDescriptor};
use render_wgpu::{
    encode_png, Gpu, OffscreenTarget, ReferencePart, ReferenceRequest, RendererOptions,
};
use scene::{Hour, Lighting};
use support::{composition_of, Harness};
use watch::{Eye, Solids, PATCHES};

struct Arguments {
    mode: String,
    out: PathBuf,
    size: [u32; 2],
    open: bool,
    traced: bool,
    steady: bool,
    budget: Option<u32>,
    occlusion: AmbientOcclusionMode,
    antialiasing: Antialiasing,
    stands: Vec<f64>,
    seconds: f64,
    rate: u32,
    rounds: u32,
    lighting: Lighting,
}

fn arguments() -> Arguments {
    let mut args = std::env::args().skip(1);
    let mut parsed = Arguments {
        mode: args
            .next()
            .expect("a mode: stills, sweep, fly, walk, breach, cost"),
        out: PathBuf::new(),
        size: [1920, 1080],
        open: false,
        traced: false,
        steady: false,
        budget: Some(32),
        occlusion: AmbientOcclusionMode::ScreenSpace,
        antialiasing: Antialiasing::Msaa4,
        stands: vec![620.0, 300.0, 140.0, 70.0, 30.0, 12.0, -3.0],
        seconds: 16.0,
        rate: 60,
        rounds: 0,
        // What products ask for today: the sun's shadow to 150 m, the sky's
        // over 64 m, 2 m probes about the player.
        lighting: Lighting {
            hour: Hour::Day,
            sun_range: 150.0,
            sun_texels: 2048,
            sun_soft: false,
            sky_range: 32.0,
            sky_texels: 512,
            probe_extent: [48.0, 12.0, 48.0],
            probe_spacing: 2.0,
            probe_bounces: 2,
            probe_anchor: None,
            probe_origin: [0; 3],
            fill: 0.02,
            lamp_texels: 512,
            trees: 420,
        },
    };
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} takes a value"));
        let number = || -> f32 { value.parse().unwrap_or_else(|_| panic!("{flag} {value}")) };
        let light = &mut parsed.lighting;
        match flag.as_str() {
            "--out" => parsed.out = value.into(),
            "--size" => {
                let (width, height) = value.split_once('x').expect("--size is WxH");
                parsed.size = [width, height].map(|side| side.parse().expect("a size"));
            }
            "--hour" => {
                light.hour = match value.as_str() {
                    "day" => Hour::Day,
                    "night" => Hour::Night,
                    _ => panic!("no hour {value}"),
                }
            }
            "--hatch" => parsed.open = value == "open",
            "--sun-range" => light.sun_range = number(),
            "--sun-texels" => light.sun_texels = number() as u32,
            "--sun-soft" => light.sun_soft = value == "on",
            "--steady" => parsed.steady = value == "yes",
            "--shadows" => parsed.traced = value == "traced",
            "--sky-range" => light.sky_range = number(),
            "--sky-texels" => light.sky_texels = number() as u32,
            "--probes" => {
                if value == "off" {
                    light.probe_spacing = 0.0;
                } else {
                    let parts: Vec<f32> = value
                        .split(',')
                        .map(|part| part.parse().expect("--probes is EX,EY,EZ,SPACING"))
                        .collect();
                    light.probe_extent = [parts[0], parts[1], parts[2]];
                    light.probe_spacing = parts[3];
                    light.probe_bounces = parts.get(4).map_or(2, |bounces| *bounces as u32);
                }
            }
            "--origin" => {
                let parts: Vec<i64> = (value.split(','))
                    .map(|part| part.parse().expect("--origin is X,Y,Z"))
                    .collect();
                light.probe_origin = parts.try_into().expect("--origin is X,Y,Z");
            }
            "--anchor" => {
                let parts: Vec<f32> = value
                    .split(',')
                    .map(|part| part.parse().expect("--anchor is X,Y,Z"))
                    .collect();
                light.probe_anchor = Some([parts[0], parts[1], parts[2]]);
            }
            "--budget" => parsed.budget = (value != "off").then(|| number() as u32),
            "--lamp-texels" => light.lamp_texels = number() as u32,
            "--fill" => light.fill = number(),
            "--occlusion" => {
                parsed.occlusion = match value.as_str() {
                    "off" => AmbientOcclusionMode::Disabled,
                    "screen" => AmbientOcclusionMode::ScreenSpace,
                    "traced" => AmbientOcclusionMode::RayTraced,
                    _ => panic!("no occlusion {value}"),
                }
            }
            "--antialiasing" => {
                parsed.antialiasing = match value.as_str() {
                    "off" => Antialiasing::Off,
                    "msaa" => Antialiasing::Msaa4,
                    "temporal" => Antialiasing::Temporal,
                    _ => panic!("no antialiasing {value}"),
                }
            }
            "--stand" => {
                parsed.stands = value
                    .split(',')
                    .map(|part| part.parse().expect("--stand is M,M,..."))
                    .collect();
            }
            "--seconds" => parsed.seconds = f64::from(number()),
            "--trees" => light.trees = number() as usize,
            "--rounds" => parsed.rounds = number() as u32,
            "--rate" => parsed.rate = number() as u32,
            _ => panic!("unknown flag {flag}"),
        }
    }
    parsed
}

/// The camera whose eye is `z` metres before the hall's front (inside it
/// below 0): down the hillside, along the street, up the hall's middle.
fn camera(z: f64) -> RendererCompositionCamera {
    // Past the divider's end the walk takes the left bay.
    let inside = ((8.0 - z) / 8.0).clamp(0.0, 1.0);
    let inside = inside * inside * (3.0 - 2.0 * inside);
    let x = -5.6 * inside;
    let above = 1.7 + 6.0 * ((z - 300.0) / 320.0).clamp(0.0, 1.0);
    let eye = [
        x,
        f64::from(scene::ground(x as f32, z as f32)).max(0.05) + above,
        z,
    ];
    // At the hall's floor from afar; at the left bay's as it is entered.
    let target = [-3.8 * inside, 2.4 - 1.3 * inside, -7.5 - 3.0 * inside];
    let along: [f64; 3] = std::array::from_fn(|axis| target[axis] - eye[axis]);
    RendererCompositionCamera {
        id: "valley".to_owned(),
        pose: RendererCameraPose {
            position: eye,
            pitch_degrees: along[1].atan2(along[0].hypot(along[2])).to_degrees(),
            yaw_degrees: along[0].atan2(-along[2]).to_degrees(),
        },
        basis: None,
        projection: RendererCameraProjection::Perspective {
            fov_y_degrees: 50.0,
            near: 0.1,
            far: 1500.0,
        },
        motion: None,
        viewmodel_fov_y_degrees: 0.0,
    }
}

struct Stage {
    harness: Harness,
    lighting: Lighting,
    /// Bakes of the whole volume after the first, for its bounces to settle.
    rounds: u32,
    open: bool,
    /// Where the product last put what follows the camera.
    step: Option<[i32; 3]>,
    rgba: Vec<u8>,
}

impl Stage {
    fn new(a: &Arguments) -> Self {
        let rays =
            a.traced || a.mode == "reference" || a.occlusion == AmbientOcclusionMode::RayTraced;
        let gpu = if rays {
            Gpu::headless_with_ray_queries().expect("a device that traces rays")
        } else {
            support::gpu()
        };
        let mut harness = Harness::on(
            gpu,
            RendererOptions {
                default_world_lights: false,
                settings: RendererSettingsDescriptor {
                    shadows: true,
                    shadow_budget: a.budget,
                    ray_traced_shadows: a.traced,
                    steady_sun_shadows: a.steady,
                    ambient_occlusion: a.occlusion,
                    ambient_occlusion_radius: 1.0,
                    antialiasing: a.antialiasing,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        let samples = harness.renderer.samples();
        harness.target = OffscreenTarget::new(&harness.gpu, a.size[0], a.size[1], samples);
        let ops = scene::dress(&mut harness.resources, &a.lighting);
        harness.apply(ops);
        let mut stage = Self {
            harness,
            lighting: a.lighting,
            rounds: a.rounds,
            open: false,
            step: None,
            rgba: Vec::new(),
        };
        if a.open {
            stage.hatch(true);
        }
        stage
    }

    fn hatch(&mut self, open: bool) {
        self.open = open;
        self.harness.apply(vec![scene::set_hatch(open)]);
    }

    /// Moves what a product keeps about the camera. Whether it moved.
    fn follow(&mut self, camera: &RendererCompositionCamera) -> bool {
        let (ops, step) = self.lighting.follow(camera.pose.position);
        let moved = self.step != Some(step);
        if moved {
            self.step = Some(step);
            self.harness.apply(ops);
        }
        moved
    }

    fn draw(&mut self, camera: &RendererCompositionCamera) {
        let Harness {
            renderer, target, ..
        } = &mut self.harness;
        renderer.render_offscreen(camera, target);
    }

    fn read(&mut self) {
        let Self { harness, rgba, .. } = self;
        harness.target.read_rgba_into(&harness.gpu, rgba);
    }

    /// Bakes until nothing is left to, and draws what the frame then shows.
    fn settled(&mut self, camera: &RendererCompositionCamera) {
        self.follow(camera);
        self.draw(camera);
        if self.lighting.probe_spacing > 0.0 {
            self.harness.renderer.bake_indirect_light_now();
            // A bake that had begun on its own is not in that one.
            while (self.harness.renderer.indirect_light_readout()).pending {
                std::thread::sleep(Duration::from_millis(2));
                self.draw(camera);
            }
            for turn in 0..self.rounds {
                self.harness.apply(vec![scene::sky_light(turn + 1)]);
                self.draw(camera);
                self.harness.renderer.bake_indirect_light_now();
            }
            if self.rounds > 0 {
                let readout = self.harness.renderer.indirect_light_readout();
                println!(
                    "{} bakes, the last of {} of {} bricks in {:.0} ms",
                    readout.bakes, readout.last_batch_bricks, readout.bricks, readout.bake_ms
                );
            }
        }
        // A temporal stage gathers its frames.
        let frames = if self.harness.renderer.samples() == 1 {
            24
        } else {
            1
        };
        for _ in 0..frames {
            self.draw(camera);
        }
        self.read();
    }

    /// The picture last read, to be measured and kept.
    fn frame(&mut self, seconds: f64, z: f64, camera: &RendererCompositionCamera) -> Frame {
        Frame {
            seconds,
            z,
            camera: camera.clone(),
            open: self.open,
            rgba: std::mem::take(&mut self.rgba),
        }
    }
}

struct Frame {
    seconds: f64,
    z: f64,
    camera: RendererCompositionCamera,
    open: bool,
    rgba: Vec<u8>,
}

/// Measures frames into CSV rows, and films them if it has a `video`.
struct Recorder {
    size: [u32; 2],
    solids: [Solids; 2],
    rows: String,
    video: Option<Video>,
}

impl Recorder {
    fn new(size: [u32; 2], video: Option<Video>) -> Self {
        Self {
            size,
            solids: [false, true].map(Solids::new),
            rows: header(),
            video,
        }
    }

    /// One row: when, how far off, then each patch.
    fn take(&mut self, frame: &Frame) {
        let eye = Eye::new(&frame.camera, self.size);
        let open = usize::from(frame.open);
        write!(self.rows, "\n{:.4},{:.3},{open}", frame.seconds, frame.z)
            .expect("write to a string");
        for patch in &PATCHES {
            let pixels = eye.pixels(patch, &self.solids[open]);
            let seen = watch::mean(&pixels, self.size[0], &frame.rgba);
            let [r, g, b] = seen.color;
            write!(
                self.rows,
                ",{},{:.5},{r:.5},{g:.5},{b:.5}",
                seen.pixels,
                seen.luminance()
            )
            .expect("write to a string");
        }
        if let Some(video) = &mut self.video {
            video.frame(&frame.rgba);
        }
    }

    fn finish(self) -> String {
        if let Some(video) = self.video {
            video.finish();
        }
        self.rows
    }
}

/// Runs `render` with a recorder on a thread of its own, so that measuring
/// and filming hold no frame up. What it recorded.
fn recorded(
    recorder: Recorder,
    render: impl FnOnce(&SyncSender<Frame>, &Receiver<Vec<u8>>),
) -> String {
    let (send, frames) = sync_channel::<Frame>(16);
    let (give_back, spare) = channel();
    std::thread::scope(|scope| {
        let thread = scope.spawn(move || {
            let mut recorder = recorder;
            for frame in frames {
                recorder.take(&frame);
                // A run that has ended wants no buffer back.
                let _ = give_back.send(frame.rgba);
            }
            recorder.finish()
        });
        render(&send, &spare);
        drop(send);
        thread.join().expect("the recorder ends")
    })
}

fn header() -> String {
    let mut line = "seconds,z,open".to_owned();
    for patch in &PATCHES {
        let name = patch.name.replace(' ', "_");
        write!(line, ",{name}_n,{name},{name}_r,{name}_g,{name}_b").expect("write to a string");
    }
    line
}

/// Raw frames into an H.264 file.
struct Video(Child);

impl Video {
    fn new(path: PathBuf, size: [u32; 2], rate: u32) -> Self {
        let child = Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
            ])
            .args(["-s", &format!("{}x{}", size[0], size[1])])
            .args(["-r", &rate.to_string(), "-i", "-"])
            .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "16"])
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

fn stills(a: &Arguments) {
    let mut stage = Stage::new(a);
    let mut recorder = Recorder::new(a.size, None);
    for &z in &a.stands {
        let camera = camera(z);
        stage.settled(&camera);
        let frame = stage.frame(0.0, z, &camera);
        recorder.take(&frame);
        let png = encode_png(a.size[0], a.size[1], &frame.rgba).expect("encode the frame");
        std::fs::write(a.out.join(format!("at-{z:.0}.png")), png).expect("write the frame");
    }
    std::fs::write(a.out.join("stills.csv"), recorder.finish()).expect("write the measurements");
}

fn reference(a: &Arguments) {
    let mut stage = Stage::new(a);
    let mut recorder = Recorder::new(a.size, None);
    for &z in &a.stands {
        let camera = camera(z);
        stage.follow(&camera);
        let renderer = &mut stage.harness.renderer;
        renderer.set_view_composition(&composition_of(camera.clone()), 0.0);
        let request = ReferenceRequest {
            width: a.size[0],
            height: a.size[1],
            ..ReferenceRequest::default()
        };
        let light = renderer
            .render_reference(request, 0.0, |_| {})
            .expect("the reference renders");
        println!(
            "at {z} m: a pixel's error {:.4}",
            light.progress.last().expect("batches").halves_rms
        );
        stage.rgba = (light.light(ReferencePart::Total).iter())
            .flat_map(|[r, g, b]| [encoded(*r), encoded(*g), encoded(*b), u8::MAX])
            .collect();
        let frame = stage.frame(0.0, z, &camera);
        recorder.take(&frame);
        let png = encode_png(a.size[0], a.size[1], &frame.rgba).expect("encode the frame");
        std::fs::write(a.out.join(format!("at-{z:.0}.png")), png).expect("write the frame");
    }
    std::fs::write(a.out.join("reference.csv"), recorder.finish()).expect("write the measurements");
}

/// Linear light as a frame of the renderer's holds it.
fn encoded(linear: f32) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let curved = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (curved * 255.0).round() as u8
}

/// Where the sweep's camera is at `share` of the way in: its distance falls
/// by a like share a second until 16 m, then evenly.
fn sweep_at(share: f64) -> f64 {
    const TURN: f64 = 0.66;
    if share < TURN {
        620.0 * (16.0f64 / 620.0).powf(share / TURN)
    } else {
        16.0 - 21.0 * (share - TURN) / (1.0 - TURN)
    }
}

/// The way in, every frame settled or, in flight, drawn once.
fn sweep(a: &Arguments, settled: bool) {
    let mut stage = Stage::new(a);
    let name = if settled { "sweep" } else { "fly" };
    let video = Video::new(a.out.join(format!("{name}.mp4")), a.size, a.rate);
    let frames = (a.seconds * f64::from(a.rate)) as u32;
    let rows = recorded(Recorder::new(a.size, Some(video)), |send, spare| {
        for frame in 0..frames {
            let z = sweep_at(f64::from(frame) / f64::from(frames - 1));
            let camera = camera(z);
            stage.rgba = spare.try_recv().unwrap_or_default();
            if settled || frame == 0 {
                stage.settled(&camera);
            } else {
                stage.follow(&camera);
                stage.draw(&camera);
                stage.read();
            }
            let seconds = f64::from(frame) / f64::from(a.rate);
            send.send(stage.frame(seconds, z, &camera))
                .expect("the recorder listens");
        }
    });
    std::fs::write(a.out.join(format!("{name}.csv")), rows).expect("write the measurements");
}

/// Frames at `rate` from when it was made: each waits for its own moment, so
/// what the renderer does in real time takes as long as it does in a product.
struct Clock {
    begun: Instant,
    rate: u32,
    late: u32,
}

impl Clock {
    fn new(rate: u32) -> Self {
        Self {
            begun: Instant::now(),
            rate,
            late: 0,
        }
    }

    fn wait(&mut self, frame: u32) {
        let due = Duration::from_secs_f64(f64::from(frame) / f64::from(self.rate));
        match due.checked_sub(self.begun.elapsed()) {
            Some(early) => std::thread::sleep(early),
            None => self.late += u32::from(frame > 0),
        }
    }
}

/// Metres a second the walk takes: a run.
const RUN: f64 = 6.0;
const WALK_FROM: f64 = 90.0;
const WALK_TO: f64 = -5.0;

fn walk(a: &Arguments) {
    let mut stage = Stage::new(a);
    let video = Video::new(a.out.join("walk.mp4"), a.size, a.rate);
    stage.settled(&camera(WALK_FROM));
    let way = WALK_FROM - WALK_TO;
    let frames = (2.0 * way / RUN * f64::from(a.rate)) as u32;
    let mut late = 0;
    let rows = recorded(Recorder::new(a.size, Some(video)), |send, spare| {
        let mut clock = Clock::new(a.rate);
        for frame in 0..frames {
            clock.wait(frame);
            let seconds = f64::from(frame) / f64::from(a.rate);
            let gone = seconds * RUN;
            let z = if gone < way {
                WALK_FROM - gone
            } else {
                WALK_TO + gone - way
            };
            let camera = camera(z);
            stage.follow(&camera);
            stage.draw(&camera);
            stage.rgba = spare.try_recv().unwrap_or_default();
            stage.read();
            send.send(stage.frame(seconds, z, &camera))
                .expect("the recorder listens");
        }
        late = clock.late;
    });
    println!("walk: {frames} frames, {late} late");
    std::fs::write(a.out.join("walk.csv"), rows).expect("write the measurements");
}

/// Seconds the hatch is watched shut, open and shut again.
const BREACH: [f64; 3] = [0.5, 3.0, 3.0];

fn breach(a: &Arguments) {
    let mut stage = Stage::new(a);
    for &z in &a.stands {
        let camera = camera(z);
        stage.hatch(false);
        stage.settled(&camera);
        let video = Video::new(a.out.join(format!("breach-{z:.0}.mp4")), a.size, a.rate);
        let frames = BREACH.map(|seconds| (seconds * f64::from(a.rate)) as u32);
        let mut late = 0;
        let rows = recorded(Recorder::new(a.size, Some(video)), |send, spare| {
            let mut clock = Clock::new(a.rate);
            for frame in 0..frames.iter().sum() {
                clock.wait(frame);
                if frame == frames[0] || frame == frames[0] + frames[1] {
                    stage.hatch(frame == frames[0]);
                }
                stage.draw(&camera);
                stage.rgba = spare.try_recv().unwrap_or_default();
                stage.read();
                let seconds = (f64::from(frame) - f64::from(frames[0])) / f64::from(a.rate);
                send.send(stage.frame(seconds, z, &camera))
                    .expect("the recorder listens");
            }
            late = clock.late;
        });
        println!("breach from {z} m: {late} late frames");
        std::fs::write(a.out.join(format!("breach-{z:.0}.csv")), rows)
            .expect("write the measurements");
    }
}

/// Seconds of frames drawn untimed first, so the GPU reaches its clocks.
const WARM_SECONDS: f64 = 2.0;
const COST_FRAMES: u32 = 300;

fn cost(a: &Arguments) {
    let mut stage = Stage::new(a);
    // What a frame does: the camera's distance and what else changes.
    type Phase = (&'static str, fn(u32) -> f64, fn(&mut Stage, u32));
    let phases: [Phase; 8] = [
        ("still at 60 m", |_| 60.0, |_, _| ()),
        (
            "running from 60 m",
            |frame| 60.0 - f64::from(frame) * RUN / 60.0,
            |_, _| (),
        ),
        (
            "still, hatch turned",
            |_| 60.0,
            |stage, frame| {
                if frame.is_multiple_of(30) {
                    stage.hatch(frame % 60 == 0);
                }
            },
        ),
        (
            "still, cart moving",
            |_| 60.0,
            |stage, frame| {
                let z = 35.0 + 8.0 * (frame as f32 / 40.0).sin();
                stage.harness.apply(vec![scene::set_cart(z)]);
            },
        ),
        (
            "still, sun turning",
            |_| 60.0,
            |stage, frame| {
                let turned = frame as f32 / 400.0;
                let turn = stage.lighting.turn_sun(turned);
                stage.harness.apply(vec![turn]);
            },
        ),
        (
            "still, sun stepping",
            |_| 60.0,
            |stage, frame| {
                // As a day of 24 minutes turns it, once a second.
                if frame.is_multiple_of(60) {
                    let turn = stage.lighting.turn_sun((frame / 60) as f32 / 4.0);
                    stage.harness.apply(vec![turn]);
                }
            },
        ),
        ("still at 400 m", |_| 400.0, |_, _| ()),
        (
            "coming down from 500 m",
            |frame| 500.0 - f64::from(frame) * RUN / 60.0,
            |_, _| (),
        ),
    ];
    for (phase, stand, change) in phases {
        stage.hatch(false);
        stage.settled(&camera(stand(0)));
        let warm = Instant::now();
        while warm.elapsed().as_secs_f64() < WARM_SECONDS {
            for _ in 0..20 {
                stage.draw(&camera(stand(0)));
            }
            stage.read();
        }
        let mut draws = Vec::with_capacity(COST_FRAMES as usize);
        let mut shadows = [0u32; 2];
        let begun = Instant::now();
        for frame in 0..COST_FRAMES {
            let camera = camera(stand(frame));
            let started = Instant::now();
            change(&mut stage, frame);
            stage.follow(&camera);
            stage.draw(&camera);
            draws.push(started.elapsed().as_secs_f64() * 1e3);
            let report = stage.harness.renderer.shadow_report();
            shadows[0] += report.rendered_layers;
            shadows[1] += report.rendered_casters;
            // Reading back waits for the GPU, so no queue builds up.
            if frame % 4 == 3 {
                stage.read();
            }
        }
        stage.read();
        let frame_ms = begun.elapsed().as_secs_f64() * 1e3 / f64::from(COST_FRAMES);
        draws.sort_by(f64::total_cmp);
        let readout = stage.harness.renderer.gpu_readout();
        let passes: serde_json::Map<_, _> = readout
            .passes
            .iter()
            .filter(|timing| timing.timed_frames > 0)
            .map(|timing| (timing.pass.to_owned(), timing.median_gpu_ms.into()))
            .collect();
        let report = stage.harness.renderer.shadow_report();
        let probes = readout.indirect_light;
        let line = serde_json::json!({
            "phase": phase,
            "frame_ms": frame_ms,
            "draw_cpu_ms": {
                "p50": draws[draws.len() / 2],
                "p95": draws[draws.len() * 95 / 100],
                "worst": draws[draws.len() - 1],
            },
            "gpu_ms": passes,
            "shadow_layers": report.layers,
            "layers_a_frame": f64::from(shadows[0]) / f64::from(COST_FRAMES),
            "casters_a_frame": f64::from(shadows[1]) / f64::from(COST_FRAMES),
            "atlas_mib": report.atlas_bytes as f64 / 1048576.0,
            "static_cache_mib": report.static_cache_bytes as f64 / 1048576.0,
            "probes": probes.probes,
            "probes_mib": probes.bytes as f64 / 1048576.0,
            "bricks": probes.bricks,
            "bricks_sheltered": probes.bricks_sheltered,
            "survey_ms": probes.survey_ms,
            "last_bake_ms": probes.bake_ms,
            "last_bake_bricks": probes.last_batch_bricks,
        });
        println!("{line}");
    }
}

fn main() {
    let a = arguments();
    if a.mode != "cost" {
        std::fs::create_dir_all(&a.out).expect("create the output directory");
    }
    match a.mode.as_str() {
        "stills" => stills(&a),
        "reference" => reference(&a),
        "sweep" => sweep(&a, true),
        "fly" => sweep(&a, false),
        "walk" => walk(&a),
        "breach" => breach(&a),
        "cost" => cost(&a),
        mode => panic!("no mode {mode}"),
    }
}
