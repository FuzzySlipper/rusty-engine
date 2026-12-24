//! The shared voxel bodies corridor (`voxel-bodies-fixture`), drawn from its
//! saved cameras through the retained path.
//!
//! ```text
//! cargo run --release -p render-wgpu --example voxel_corridor -- --out DIR
//!     [--size 1920x1080] [--ticks 0,600] [--cameras wide,crater,...]
//!     [--frames FROM..TO [--every N] [--camera NAME|walk]]
//!     [--crowd 4,32,128,384,768] [--stress 0,500] [--replay FILE]
//!     [--draw chunks|volumes|meshes|automatic|volumes+meshes|meshes+volumes]
//!     [--budget MICROSECONDS] [--time STILL] [--maps EVERY] [--wait yes] [--region CELLS]
//!     [--shadows raster|traced] [--steady yes] [--shadowed N]
//!     [--antialiasing off|2x|4x|temporal|dlss] [--render-scale S]
//!     [--glass NAME,...|all] [--grates NAME,...|all] [--polished NAME,...|all]
//!     [--shaded NAME,...|all] [--occlusion yes] [--gpu-culling yes]
//!     [--ambient-occlusion yes]
//! ```
//!
//! - `--ticks`: draws each camera after that many ticks of the hero sequence
//!   (0 is the undamaged corridor), as `<camera>-<tick>.png`.
//! - `--frames`: draws one camera's frames of the sequence instead, as
//!   `frame-<n>.png`. `walk` walks the doorway from FROM on.
//! - `--crowd`: draws the crowd of `stress` at those counts and each coverage
//!   instead, as `crowd-<count>-<coverage>.png`.
//! - `--stress`: draws the room under sustained fire and the perforated block
//!   after each of those many batches instead, as `<sustained|perforation>-<n>.png`.
//! - `--draw`: how the bodies are drawn: as scenes of chunks (the default), as
//!   volumes walked cell by cell, as meshes of their blocks of cells, or as
//!   each one's doings choose. Of two joined by a `+`, the second draws what
//!   is loose: the pieces that break off, and a body once nothing holds it.
//! - `--budget`: how long a frame goes on changing how bodies are drawn, where
//!   that is `automatic`.
//! - `--region`: the edge of those blocks.
//! - `--shadows`: the sun's shadows from its cascades or traced as rays.
//! - `--steady yes`: the sun's shadows from squares held to the world.
//! - `--shadowed`: how many of the scene's lights that cast shadows do, the
//!   sun first; the rest light without.
//! - `--glass`, `--grates`: the materials of the bodies that light goes
//!   through: blended all over, or by holes in a pattern of bars.
//! - `--polished`: those that are smooth and reflect the scene.
//! - `--shaded`: those with a product's shader, the standard shading in steps
//!   with a bright rim and a line around each cell.
//! - `--occlusion yes`: what is hidden behind the rest is not drawn.
//! - `--ambient-occlusion yes`: corners are darkened from the view's depth.
//! - `--gpu-culling yes`: the GPU chooses what is in view.
//! - `--time`: draws no pictures but prints a line of JSON for each phase: the
//!   named camera (`--camera`) on STILL frames of the undamaged corridor, then
//!   every tick of the run as one frame, then STILL frames of the wreckage,
//!   then sustained fire on a room and the perforated block, a batch a frame; or,
//!   with `--crowd`, each count for STILL frames as it comes to rest, still, as
//!   it starts to move, moving, and as it comes to rest again.
//! - `--wait yes`: with `--time`, waits for the GPU after every frame, so
//!   `frame` is what each one took from its events to its last pixel.
//! - `--maps EVERY`: draws no pictures but every tick of the run, and after each
//!   EVERYth one compares the shadow maps, texel by texel, with those a new
//!   renderer draws of the scene.
//! - `--replay`: plays a run recorded as JSON instead of the fixture's own.
//! - `--antialiasing`: with a temporal stage, `--frames` draws every frame
//!   from FROM on and writes each `--every`th.

#[path = "../tests/support/mod.rs"]
mod support;
#[path = "../tests/support/voxel_bodies.rs"]
mod voxel_bodies;

use std::time::{Duration, Instant};

use render_model::{
    AmbientOcclusionMode, Antialiasing, EnvironmentOp, IndirectAmbient, IndirectLightDescriptor,
    MaterialShaderDescriptor, RenderDiff, RenderMaterialDescriptor, RendererSettingsDescriptor,
    ShaderDescriptor, TextureFilter, TextureWrap, VoxelSurfaceAlphaModeDescriptor,
    VoxelSurfaceMappingDescriptor,
};
use render_projection::{voxel_material_id, VoxelBodyDrawing, VOXEL_BODY_REGION_EDGE};
use render_wgpu::{encode_png, Gpu, OffscreenTarget, RendererOptions};
use support::Harness;
use voxel_bodies::{camera_of, dress, play, settings, BodyDrawing, ChunkMeshes, Projected};
use voxel_bodies_fixture::{
    material::palette,
    replay::{hero_replay, Event, Stage},
    staging::{walk, Camera, Light, CAMERAS, LIGHTS},
    stress::{
        block, crowd, crowd_moves, perforation, struck, sustained, sustained_room, BLOCK,
        COVERAGES, CROWD_LIGHTS, CROWD_VIEW, SUSTAINED_ROOM,
    },
    Pose, STEPS_PER_SECOND, VOXEL_SIZE,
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
    stress: Vec<u32>,
    replay: Option<std::path::PathBuf>,
    draw: String,
    budget: Option<Duration>,
    time: Option<u32>,
    maps: Option<usize>,
    wait: bool,
    region: u32,
    traced: bool,
    steady: bool,
    shadowed: usize,
    antialiasing: Antialiasing,
    render_scale: f32,
    /// A probe volume over the corridor at this spacing, the ambient light
    /// its sky.
    probes: Option<f32>,
    occlusion: bool,
    ambient_occlusion: bool,
    gpu_culling: bool,
    glass: String,
    grates: String,
    polished: String,
    shaded: String,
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
        stress: Vec::new(),
        replay: None,
        draw: "chunks".to_owned(),
        budget: None,
        time: None,
        maps: None,
        wait: false,
        region: VOXEL_BODY_REGION_EDGE,
        traced: false,
        steady: false,
        shadowed: usize::MAX,
        antialiasing: Antialiasing::Off,
        render_scale: 1.0,
        probes: None,
        occlusion: false,
        ambient_occlusion: false,
        gpu_culling: false,
        glass: String::new(),
        grates: String::new(),
        polished: String::new(),
        shaded: String::new(),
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
            "--occlusion" => parsed.occlusion = value == "yes",
            "--ambient-occlusion" => parsed.ambient_occlusion = value == "yes",
            "--gpu-culling" => parsed.gpu_culling = value == "yes",
            "--glass" => parsed.glass = value,
            "--grates" => parsed.grates = value,
            "--polished" => parsed.polished = value,
            "--shaded" => parsed.shaded = value,
            "--budget" => parsed.budget = Some(Duration::from_micros(number(&value).into())),
            "--time" => parsed.time = Some(number(&value)),
            "--maps" => parsed.maps = Some(number(&value) as usize),
            "--wait" => parsed.wait = value == "yes",
            "--region" => parsed.region = number(&value),
            "--shadows" => parsed.traced = value == "traced",
            "--steady" => parsed.steady = value == "yes",
            "--shadowed" => parsed.shadowed = number(&value) as usize,
            "--stress" => parsed.stress = value.split(',').map(number).collect(),
            "--antialiasing" => {
                parsed.antialiasing = match value.as_str() {
                    "off" => Antialiasing::Off,
                    "2x" => Antialiasing::Msaa2,
                    "4x" => Antialiasing::Msaa4,
                    "temporal" => Antialiasing::Temporal,
                    "dlss" => Antialiasing::Dlss,
                    _ => panic!("no antialiasing {value}"),
                }
            }
            "--probes" => parsed.probes = Some(value.parse().expect("--probes is metres")),
            "--render-scale" => {
                parsed.render_scale = value.parse().expect("--render-scale is a number");
            }
            "--crowd" => parsed.crowd = value.split(',').map(number).collect(),
            _ => panic!("unknown flag {flag}"),
        }
    }
    parsed.ticks.sort_unstable();
    assert!(
        parsed.time.is_some() || parsed.maps.is_some() || !parsed.out.as_os_str().is_empty(),
        "--out is required"
    );
    parsed
}

fn named(name: &str) -> Camera {
    let camera = CAMERAS.into_iter().find(|camera| camera.name == name);
    camera.unwrap_or_else(|| panic!("no camera {name}"))
}

/// A renderer dressed for the scene under `lights`, and the drawing asked for.
fn harness(a: &Arguments, lights: &[Light], props: bool) -> (Harness, Box<dyn BodyDrawing>) {
    let gpu = if a.traced {
        Gpu::headless_with_ray_queries().expect("a device that traces rays")
    } else {
        support::gpu()
    };
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                ray_traced_shadows: a.traced,
                steady_sun_shadows: a.steady,
                occlusion_culling: a.occlusion,
                ambient_occlusion: if a.ambient_occlusion {
                    AmbientOcclusionMode::ScreenSpace
                } else {
                    AmbientOcclusionMode::Disabled
                },
                gpu_culling: a.gpu_culling,
                antialiasing: a.antialiasing,
                render_scale: a.render_scale,
                ..settings()
            },
            ..RendererOptions::default()
        },
    );
    let samples = a.antialiasing.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, a.size.0, a.size.1, samples);
    let mut lights = lights.to_vec();
    for light in (lights.iter_mut().filter(|light| light.shadow)).skip(a.shadowed) {
        light.shadow = false;
    }
    let mut ops = dress(&mut harness.resources, &lights, props);
    clear(&mut harness, &mut ops, a);
    polish(&mut ops, a);
    shade(&mut ops, a);
    let drawing: Box<dyn BodyDrawing> = match a.draw.as_str() {
        "chunks" => Box::new(ChunkMeshes::default()),
        names => {
            let named = |name| match name {
                "volumes" => VoxelBodyDrawing::Volume,
                "meshes" => VoxelBodyDrawing::Meshes,
                "automatic" => VoxelBodyDrawing::Automatic,
                other => panic!("no way to draw {other}"),
            };
            let (whole, pieces) = names.split_once('+').unwrap_or((names, names));
            let mut drawn = Projected::new(named(whole), named(pieces), a.region, &ops);
            drawn.choice_time = a.budget.unwrap_or(drawn.choice_time);
            Box::new(drawn)
        }
    };
    harness.apply(ops);
    if let Some(spacing) = a.probes {
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetIndirectLight {
                indirect_light: Some(IndirectLightDescriptor {
                    center: [3.0, 1.75, 5.0],
                    extent: [4.0, 2.5, 6.0],
                    spacing,
                    bounces: 2,
                    ambient: IndirectAmbient::Sky,
                    origin: [0; 3],
                }),
            },
        )]);
    }
    (harness, drawing)
}

/// Whether `names`, as an option lists them, has the body material `material`.
fn is_named(names: &str, material: &RenderMaterialDescriptor) -> bool {
    (palette()).any(|(id, entry)| {
        voxel_material_id(id.into()) == material.id
            && (names == "all" || names.split(',').any(|name| name == entry.name))
    })
}

/// The materials that `--polished` names, smooth and reflecting the scene.
fn polish(ops: &mut [RenderDiff], a: &Arguments) {
    const ROUGHNESS: f32 = 0.08;
    const REFLECTS_TO: f32 = 0.5;
    for op in ops {
        if let RenderDiff::DefineMaterial { material } = op {
            if is_named(&a.polished, material) {
                material.roughness = ROUGHNESS;
                material.screen_reflection = REFLECTS_TO;
            }
        }
    }
}

/// The materials that `--shaded` names, with a product's shader.
fn shade(ops: &mut Vec<RenderDiff>, a: &Arguments) {
    const DRAWN: &str = "#import rusty::types::Surface
#import rusty::view::frame
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    let lit = standard_shade(surface);
    let brightest = max(max(lit.r, lit.g), max(lit.b, 0.001));
    let steps = max(floor(brightest * 6.0 + 0.5) / 6.0, 0.03) / brightest;
    let toward = normalize(frame.camera.xyz - surface.world_position);
    let rim = pow(1.0 - saturate(dot(surface.normal, toward)), 5.0) * 0.4;
    let beside = 0.5 - abs(fract(surface.uv) - 0.5);
    let line = smoothstep(vec2<f32>(0.0), 1.5 * fwidth(surface.uv), beside);
    return vec4<f32>((lit.rgb * steps + rim * brightest) * mix(0.4, 1.0, min(line.x, line.y)), lit.a);
}
";
    let id = "shader/drawn".to_owned();
    for op in ops.iter_mut() {
        if let RenderDiff::DefineMaterial { material } = op {
            if is_named(&a.shaded, material) {
                material.shader = Some(MaterialShaderDescriptor {
                    shader: id.clone(),
                    parameters: Default::default(),
                    textures: [None, None],
                    displacement_bound: 0.0,
                    skinned: false,
                });
            }
        }
    }
    let shader = ShaderDescriptor {
        id,
        path: "shaders/drawn.wgsl".to_owned(),
        source: DRAWN.to_owned(),
        keywords: Vec::new(),
    };
    ops.insert(0, RenderDiff::DefineShader { shader });
}

/// The materials that `--glass` and `--grates` name, as light goes through
/// them.
fn clear(harness: &mut Harness, ops: &mut Vec<RenderDiff>, a: &Arguments) {
    const GLASS: f32 = 0.25;
    const EDGE: u32 = 64;
    let bars: Vec<u8> = (0..EDGE * EDGE)
        .flat_map(|texel| {
            let (x, y) = (texel % EDGE, texel / EDGE);
            let bar = x % 16 < 5 || y % 16 < 5;
            [150, 140, 130, if bar { 255 } else { 0 }]
        })
        .collect();
    let bars = harness.resources.filtered_texture(
        "texture/voxel-bodies/bars",
        [EDGE, EDGE],
        &bars,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    );
    for op in ops.iter_mut() {
        let RenderDiff::DefineMaterial { material } = op else {
            continue;
        };
        let (glass, grate) = (is_named(&a.glass, material), is_named(&a.grates, material));
        let Some(surface) = material.voxel_surface.as_mut().filter(|_| glass || grate) else {
            continue;
        };
        if glass {
            surface.alpha_mode = VoxelSurfaceAlphaModeDescriptor::Blend;
            material.color[3] = GLASS;
            continue;
        }
        surface.alpha_mode = VoxelSurfaceAlphaModeDescriptor::Mask { cutoff: 0.5 };
        surface.mapping = VoxelSurfaceMappingDescriptor::Repeat {
            texture: bars.id.clone(),
            texture_version: bars.version,
            texture_identity: bars.identity.clone().expect("admitted"),
            tile_scale_cells: [8.0; 2],
            tile_origin_cells: [0.0; 2],
        };
        material.texture = Some(bars.id.clone());
    }
    ops.insert(0, RenderDiff::DefineTexture { texture: bars });
}

fn save(a: &Arguments, harness: &mut Harness, camera: &Camera, name: String) {
    harness.render(&camera_of(camera));
    harness.renderer.bake_indirect_light_now();
    let (stats, rgba) = harness.render(&camera_of(camera));
    let readout = harness.renderer.indirect_light_readout();
    let mean = |channel: usize| {
        let sum: u64 = rgba.chunks(4).map(|pixel| u64::from(pixel[channel])).sum();
        sum as f64 / (rgba.len() / 4) as f64
    };
    println!(
        "mean {:.1} {:.1} {:.1}; {} probes, {} inside geometry, {} triangles, \
         {} bricks in {:.1} ms",
        mean(0),
        mean(1),
        mean(2),
        readout.probes,
        readout.invalid,
        readout.triangles,
        readout.last_batch_bricks,
        readout.bake_ms
    );
    let png = encode_png(a.size.0, a.size.1, &rgba).expect("encode the frame");
    std::fs::write(a.out.join(&name), png).expect("write the frame");
    println!("{name}: {} draws, {} lights", stats.draws, stats.lights);
}

/// Seconds of frames drawn untimed before a phase, so the GPU reaches its
/// clocks.
const WARM_SECONDS: f64 = 2.0;

/// Draws `frames`, each after the events `change` gives it, and prints what
/// they cost. `frame_ms` is the loop's time a frame with the GPU kept busy,
/// or, waiting for it, `frame` each one's; `apply` and `draw` are the CPU's
/// share, `changed` theirs in the frames that cut or made a body, and
/// `switched` in those that changed how one is drawn. `sent`
/// is what the bodies' cells and meshes sent the GPU, `gpu_bytes` all it holds
/// at the end, and the passes are the medians of the last 120 frames each ran
/// in.
#[allow(clippy::too_many_arguments)]
fn time(
    wait: bool,
    phase: &str,
    harness: &mut Harness,
    drawing: &mut dyn BodyDrawing,
    stage: &mut Stage,
    camera: &Camera,
    frames: u32,
    change: impl Fn(u32) -> Vec<Event>,
) {
    let view = camera_of(camera);
    drawing.watch(camera);
    let warm = Instant::now();
    while warm.elapsed().as_secs_f64() < WARM_SECONDS {
        for _ in 0..30 {
            harness.renderer.render_offscreen(&view, &harness.target);
        }
        // Reading back waits for the GPU, so no queue builds up.
        let _ = harness.target.read_rgba(&harness.gpu);
    }
    let ray_scene = |harness: &Harness| harness.renderer.gpu_readout().ray_scene;
    let built_before = ray_scene(harness).map_or(0, |rays| rays.blas_builds);
    let volumes_before = harness.renderer.gpu_readout().volumes;
    let (mut frame_times, mut apply, mut draw) = (Vec::new(), Vec::new(), Vec::new());
    let (mut changed, mut switched) = (Vec::new(), Vec::new());
    let mut draws = 0;
    let mut mesh_bytes = 0;
    let (mut to_meshes, mut to_volumes) = (Vec::new(), Vec::new());
    let mut most_waiting = 0;
    let started = Instant::now();
    for frame in 0..frames {
        let events = change(frame);
        let cuts = |event: &Event| matches!(event, Event::Edit { .. } | Event::Create { .. });
        changed.push(events.iter().any(cuts));
        let begun = Instant::now();
        mesh_bytes += play(harness, drawing, stage, &events);
        let choice = drawing.choice();
        to_meshes.extend((choice.to_meshes > 0).then_some((frame, choice.to_meshes)));
        to_volumes.extend((choice.to_volumes > 0).then_some((frame, choice.to_volumes)));
        most_waiting = most_waiting.max(choice.waiting);
        switched.push(choice.to_meshes + choice.to_volumes > 0);
        apply.push(begun.elapsed().as_secs_f64() * 1e3);
        let drawn = Instant::now();
        draws = harness
            .renderer
            .render_offscreen(&view, &harness.target)
            .draws;
        draw.push(drawn.elapsed().as_secs_f64() * 1e3);
        if wait {
            harness.gpu.wait();
            frame_times.push(begun.elapsed().as_secs_f64() * 1e3);
        }
    }
    harness.gpu.wait();
    let frame_ms = started.elapsed().as_secs_f64() * 1e3 / f64::from(frames);
    let slowest =
        |values: &[f64]| (0..values.len()).max_by(|a, b| values[*a].total_cmp(&values[*b]));
    let slowest = [&apply, &draw].map(|values| slowest(values));
    let spread = |values: &[f64]| {
        let mut values = values.to_vec();
        values.sort_by(f64::total_cmp);
        if values.is_empty() {
            return serde_json::Value::Null;
        }
        let at = |part: f64| values[((values.len() - 1) as f64 * part) as usize];
        serde_json::json!({ "p50": at(0.5), "p95": at(0.95), "worst": at(1.0) })
    };
    let readout = harness.renderer.gpu_readout();
    let passes: serde_json::Map<_, _> = readout
        .passes
        .iter()
        .filter(|timing| timing.timed_frames > 0)
        .map(|timing| {
            let name = match timing.within {
                Some(within) => format!("{within}/{}", timing.pass),
                None => timing.pass.to_owned(),
            };
            (name, timing.median_gpu_ms.into())
        })
        .collect();
    let rays = readout.ray_scene.map(|rays| {
        serde_json::json!({
            "blases": rays.blases, "triangles": rays.triangles, "bytes": rays.blas_bytes,
            "built": rays.blas_builds - built_before, "waiting": rays.waiting,
        })
    });
    let of = |frames: &[bool], values: &[f64]| {
        let kept = values.iter().zip(frames).filter(|(_, &kept)| kept);
        spread(&kept.map(|(&value, _)| value).collect::<Vec<_>>())
    };
    let part = |frames: &[bool]| {
        serde_json::json!({
            "frames": frames.iter().filter(|&&kept| kept).count(),
            "frame": of(frames, &frame_times), "apply": of(frames, &apply),
            "draw": of(frames, &draw),
        })
    };
    // Bodies whose drawing changed, and from which frame to which.
    let switches = |frames: &[(u32, u32)]| {
        serde_json::json!({
            "bodies": frames.iter().map(|(_, bodies)| bodies).sum::<u32>(),
            "from": frames.first().map(|(frame, _)| frame),
            "to": frames.last().map(|(frame, _)| frame),
        })
    };
    let (before, volumes) = (volumes_before, readout.volumes);
    let defined_bytes = volumes.defined_bytes - before.defined_bytes;
    let edited_bytes = volumes.edited_bytes - before.edited_bytes;
    let volumes = serde_json::json!({
        "volumes": volumes.volumes, "slots": [volumes.slots_used, volumes.slots],
        "bytes": [volumes.atlas_bytes, volumes.row_bytes, volumes.map_bytes],
        "defined": volumes.defined - before.defined, "defined_bytes": defined_bytes,
        "edits": volumes.edits - before.edits, "edited_bytes": edited_bytes,
        "grown_bytes": volumes.grown_bytes - before.grown_bytes,
        "refused": volumes.refused,
    });
    let line = serde_json::json!({
        "phase": phase, "frames": frames, "frame_ms": frame_ms, "draws": draws,
        "hidden": readout.gpu_culling.occluded,
        "frame": spread(&frame_times), "apply": spread(&apply), "draw": spread(&draw),
        "changed": part(&changed), "switched": part(&switched),
        "to_meshes": switches(&to_meshes), "to_volumes": switches(&to_volumes),
        "most_waiting": most_waiting,
        "sent": mesh_bytes + defined_bytes + edited_bytes,
        "gpu_bytes": harness.gpu.allocated_bytes(),
        "slowest_frames": slowest, "passes": passes, "rays": rays, "volumes": volumes,
    });
    println!("{line}");
}

/// The edits that never stop: the room seen from inside it, about the crowd's
/// lamp, and the block turned to show two sides behind that lamp.
fn stresses() -> [(&'static str, Vec<Vec<Event>>, Camera); 2] {
    let half = |cells: [u32; 3]| cells.map(|edge| f64::from(edge) * VOXEL_SIZE / 2.0);
    let turned =
        |cells, centre, radians| Pose::about_centre(centre, half(cells), [0.0, 1.0, 0.0], radians);
    let room = turned(SUSTAINED_ROOM, [0.0, 0.5, -9.0], 0.0);
    let inside = Camera {
        name: "inside",
        eye: [2.4, 1.2, -11.8],
        target: [-4.0, 0.2, -8.0],
        fov_y_degrees: 75.0,
    };
    let holes = perforation().into_iter().map(|hit| vec![hit]);
    let turned_block = turned(BLOCK, [0.0, -0.5, -16.0], 0.6);
    [
        (
            "sustained",
            struck(sustained_room(), room, sustained()),
            inside,
        ),
        (
            "perforation",
            struck(block(), turned_block, holes),
            CROWD_VIEW,
        ),
    ]
}

fn main() {
    let a = arguments();
    if let Some(still) = a.time {
        if a.crowd.is_empty() {
            let (mut harness, mut drawing) = harness(&a, &LIGHTS, true);
            let (camera, replay) = (named(&a.camera), hero_replay());
            let mut stage = Stage::default();
            play(&mut harness, drawing.as_mut(), &mut stage, &replay.ticks[0]);
            let mut time = |phase, frames, change: &dyn Fn(u32) -> Vec<Event>| {
                let drawing = drawing.as_mut();
                time(
                    a.wait,
                    phase,
                    &mut harness,
                    drawing,
                    &mut stage,
                    &camera,
                    frames,
                    change,
                );
            };
            time("intact", still, &|_| Vec::new());
            time("firefight", replay.ticks.len() as u32 - 1, &|frame| {
                replay.ticks[frame as usize + 1].clone()
            });
            time("settling", still, &|_| Vec::new());
            time("wreckage", still, &|_| Vec::new());
            for (phase, ticks, camera) in stresses() {
                let (mut harness, mut drawing) = self::harness(&a, &CROWD_LIGHTS, false);
                let mut stage = Stage::default();
                play(&mut harness, drawing.as_mut(), &mut stage, &ticks[0]);
                let frames = ticks.len() as u32 - 1;
                let drawing = drawing.as_mut();
                self::time(
                    a.wait,
                    phase,
                    &mut harness,
                    drawing,
                    &mut stage,
                    &camera,
                    frames,
                    |tick| ticks[tick as usize + 1].clone(),
                );
            }
        }
        for &count in &a.crowd {
            for coverage in COVERAGES {
                let (mut harness, mut drawing) = harness(&a, &CROWD_LIGHTS, false);
                let mut stage = Stage::default();
                play(
                    &mut harness,
                    drawing.as_mut(),
                    &mut stage,
                    &crowd(count, coverage),
                );
                let phases = [
                    ("arriving", None),
                    ("still", None),
                    ("waking", Some(0)),
                    ("moving", Some(still)),
                    ("settling", None),
                    ("settled", None),
                ];
                for (phase, moved) in phases {
                    let name = format!("{count} {} {phase}", coverage.name);
                    let change = |tick: u32| match moved {
                        Some(moved) => crowd_moves(count, moved + tick + 1, coverage),
                        None => Vec::new(),
                    };
                    let drawing = drawing.as_mut();
                    time(
                        a.wait,
                        &name,
                        &mut harness,
                        drawing,
                        &mut stage,
                        &CROWD_VIEW,
                        still,
                        change,
                    );
                }
            }
        }
        return;
    }
    if let Some(every) = a.maps {
        let (mut harness, mut drawing) = harness(&a, &LIGHTS, true);
        let (camera, mut stage) = (named(&a.camera), Stage::default());
        drawing.watch(&camera);
        let view = camera_of(&camera);
        let ticks = hero_replay().ticks;
        for (tick, events) in ticks.iter().enumerate() {
            play(&mut harness, drawing.as_mut(), &mut stage, events);
            (harness.renderer).render_offscreen(&view, &harness.target);
            if tick % every == 0 {
                harness.assert_shadow_maps(&harness.fresh(&view).0, &format!("tick {tick}"));
            }
        }
        println!(
            "{} ticks, compared every {every}: the same maps",
            ticks.len()
        );
        return;
    }
    std::fs::create_dir_all(&a.out).expect("create the output directory");
    if !a.crowd.is_empty() {
        for coverage in COVERAGES {
            for &count in &a.crowd {
                let (mut harness, mut drawing) = harness(&a, &CROWD_LIGHTS, false);
                let mut stage = Stage::default();
                let events = crowd(count, coverage);
                play(&mut harness, drawing.as_mut(), &mut stage, &events);
                let name = format!("crowd-{count}-{}.png", coverage.name);
                save(&a, &mut harness, &CROWD_VIEW, name);
            }
        }
        return;
    }
    if !a.stress.is_empty() {
        for (name, ticks, camera) in stresses() {
            for &batches in &a.stress {
                let (mut harness, mut drawing) = harness(&a, &CROWD_LIGHTS, false);
                let mut stage = Stage::default();
                for events in ticks.iter().take(batches as usize + 1) {
                    play(&mut harness, drawing.as_mut(), &mut stage, events);
                }
                let name = format!("{name}-{batches}.png");
                save(&a, &mut harness, &camera, name);
            }
        }
        return;
    }
    let (mut harness, mut drawing) = harness(&a, &LIGHTS, true);

    let replay = a.replay.as_ref().map_or_else(hero_replay, |path| {
        let recorded = std::fs::read(path).expect("read the replay");
        serde_json::from_slice(&recorded).expect("a replay")
    });
    let mut stage = Stage::default();
    let mut done = 0;
    let mut advance = |harness: &mut Harness, camera: &Camera, to: u32| {
        drawing.watch(camera);
        while done < to && (done as usize) < replay.ticks.len() {
            let events = &replay.ticks[done as usize];
            play(harness, drawing.as_mut(), &mut stage, events);
            done += 1;
        }
    };

    if let Some((from, to)) = a.frames {
        let skips = !matches!(a.antialiasing, Antialiasing::Temporal | Antialiasing::Dlss);
        for tick in from..to {
            let saved = (tick - from).is_multiple_of(a.every);
            if !saved && skips {
                continue;
            }
            let camera = if a.camera == "walk" {
                walk(f64::from(tick - from) / f64::from(STEPS_PER_SECOND))
            } else {
                named(&a.camera)
            };
            advance(&mut harness, &camera, tick + 1);
            if saved {
                let index = (tick - from) / a.every;
                save(&a, &mut harness, &camera, format!("frame-{index:04}.png"));
            } else {
                harness.render(&camera_of(&camera));
            }
        }
        return;
    }
    for &tick in &a.ticks {
        // Tick 0's events create the scene; each later tick changes it.
        let first = a.cameras.first().map_or("wide", |name| name);
        advance(&mut harness, &named(first), tick + 1);
        for name in &a.cameras {
            save(&a, &mut harness, &named(name), format!("{name}-{tick}.png"));
        }
    }
}
