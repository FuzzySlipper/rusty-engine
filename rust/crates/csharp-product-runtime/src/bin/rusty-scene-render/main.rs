//! Draws a scene snapshot (`engine.renderer.snapshot`) on a fresh renderer,
//! without the product: the same rebaseline and capture the runtime's own
//! renderer performs, on a headless device.
//!
//! ```text
//! rusty-scene-render <snapshot> <out.png> [--width W] [--height H] [--frames N]
//!                    [--walk M] [--turn D] [--advance S] [--still N] [--ambient-occlusion off|compute|raster|field] [--ambient-occlusion-strength S] [--ambient-occlusion-radius R]
//!                    [--clustered-lighting on|off] [--gpu-culling on|off] [--render-scale S]
//!                    [--rerender-shadows] [--heightfield-triangles] [--cube-triangles] [--ray-scene] [--ray-reach M] [--ray-terrain-triangles] [--gi-without-denoiser] [--choose ID=VALUE]...
//! rusty-scene-render <snapshot> --gallery DIR [--width W] [--height H] [--frames N]
//! rusty-scene-render --settings
//! ```
//!
//! `--frames N` then draws N more frames into one target with readback and
//! reports their mean and median cost. With `--walk` or `--turn` the camera
//! moves M metres forward and turns D degrees right before each of those
//! frames, from the snapshot's first camera, for the cost of a moving view
//! (culling, shadow cascades). `--advance S` moves presentation time on S
//! seconds before each of them from the snapshot's, which it otherwise
//! holds, the same in every run: clouds drift, wind sways, and particles and
//! debris fly on. What a game moves stands where it stood, and debris meets
//! only the solid ground the game had told the renderer of, about 0.25 s of
//! its flight: past that it falls through what it comes to. `--still N` keeps
//! all three back until N of the frames are drawn, so light that gathers over
//! frames has settled before the view moves. `--ambient-occlusion` overrides the
//! snapshot's path (at its strength, or 1 when it was off), so the two paths
//! compare on one scene. `--choose ID=VALUE` sets any video option of the
//! renderer settings catalogue as a player's choice (`--choose
//! antialiasing=off`), over the snapshot and the product's own settings.
//! `--ray-scene` builds the scene's acceleration structures, as the
//! ray-traced settings do, and reports their sizes and build cost;
//! `--ray-reach M` takes scatter copies within M metres into them, and
//! `--ray-terrain-triangles` has rays meet heightfield tiles as triangles
//! made on the CPU instead of in their pages.
//! `--gi-without-denoiser` draws `--choose globalIllumination=rayTraced`
//! under any temporal stage, on a GPU without Ray Reconstruction.
//! `--gallery DIR` draws the feature gallery instead: the scene as it is and
//! once per feature it leaves off (docs/performance.md, "Feature gallery").
//! `--settings` alone prints the renderer settings a snapshot must hold for
//! this renderer to open it, each at its default: what `rusty-gpu-lane` fits
//! older snapshots to.
//!
//! The view's light can be judged before exposure and tone mapping hide it
//! (docs/lighting.md, "A reference to judge by"):
//!
//! ```text
//! --reference OUT.exr [--reference-spp N] [--reference-batches N] [--reference-seed N] [--reference-direct]
//! --linear OUT.exr    [--variance-frames N] [--compare-reference REF.exr] [--lights-alone] [--region NAME=X,Y,W,H]...
//! ```
//!
//! `--reference` traces independent paths of the view and writes their light;
//! `--linear` writes the mean light of the last `--variance-frames` frames
//! drawn, and `--compare-reference` reports how far they lie from a
//! reference. Presentation time stands still for all of them but for
//! `--advance`. A `{frame}` in a reference's path is the frame's number: one
//! reference for each measured frame of a view that moves.
//!
//! Select the adapter as for any wgpu program (for example
//! `WGPU_BACKEND=vulkan`).

mod light;

use std::{path::PathBuf, time::Instant};

use csharp_product_runtime::scene_snapshot::{SceneSnapshot, SharedSnapshot};
use render_host_contracts::RendererCameraPose;
use render_model::{
    AmbientOcclusionMode, IndirectLightDescriptor, RendererSettingsDescriptor,
    RendererSettingsOverrides,
};
use render_presentation::{SceneCall, SceneState};
use render_wgpu::{
    encode_png, AmbientOcclusionPath, Gpu, OffscreenTarget, RendererOptions, SceneChange,
    SceneDriver,
};
use serde_json::json;

const USAGE: &str = "usage: rusty-scene-render <snapshot> <out.png> [--width W] [--height H] \
     [--frames N] [--walk M] [--turn D] [--advance S] [--still N] [--ambient-occlusion off|compute|raster|field] [--ambient-occlusion-strength S] [--ambient-occlusion-radius R] \
     [--clustered-lighting on|off] [--gpu-culling on|off] [--render-scale S] [--rerender-shadows] [--heightfield-triangles] [--cube-triangles] [--ray-scene] [--ray-reach M] [--ray-terrain-triangles] [--gi-without-denoiser] \
     [--indirect-light cx,cy,cz,ex,ey,ez,spacing,bounces[,floor]] [--choose ID=VALUE]... \
     [--volumetric-fog-medium DENSITY[,ANISOTROPY]] [--motion OUT.png] [--guide diffuse|specular|normal|roughness OUT.png] [--last-frame OUT.png] \
     [--reference OUT.exr] [--reference-spp N] [--reference-batches N] [--reference-seed N] [--reference-direct] \
     [--linear OUT.exr] [--variance-frames N] [--compare-reference REF.exr] [--lights-alone] [--region NAME=X,Y,W,H]...\n\
       rusty-scene-render <snapshot> --gallery DIR [--width W] [--height H] [--frames N]\n\
       rusty-scene-render --settings";

/// Frames each gallery variant draws for its timings when `--frames` is not
/// given.
const GALLERY_FRAMES: u32 = 20;

fn main() {
    if let Err(error) = run(std::env::args().skip(1).collect()) {
        eprintln!("rusty-scene-render: {error}");
        std::process::exit(1);
    }
}

/// The command line, parsed and checked.
#[derive(Debug, PartialEq)]
struct Arguments {
    snapshot: PathBuf,
    out: PathBuf,
    width: u32,
    height: u32,
    frames: u32,
    walk: f64,
    turn: f64,
    /// Seconds of presentation time each timed frame moves on.
    advance: f64,
    /// Timed frames drawn before the view and its time move.
    still: u32,
    ambient_occlusion: Option<AmbientOcclusionPath>,
    ambient_occlusion_strength: Option<f32>,
    ambient_occlusion_radius: Option<f32>,
    clustered_lighting: Option<bool>,
    gpu_culling: Option<bool>,
    render_scale: Option<f32>,
    indirect_light: Option<IndirectLightDescriptor>,
    rerender_shadows: bool,
    heightfield_triangles: bool,
    cube_triangles: bool,
    ray_terrain_triangles: bool,
    /// Video options chosen over the snapshot's settings.
    choices: Vec<(String, serde_json::Value)>,
    /// A volumetric fog medium in place of the snapshot's: density and
    /// anisotropy.
    fog_medium: Option<(f32, f32)>,
    /// Draw the timed frames with their motion target, as a temporal
    /// upscale stage has them drawn, and write the last frame's motion
    /// (`engine.inspect.overlay show motion`) here.
    motion: Option<PathBuf>,
    /// Draw the timed frames with their guide targets and write the last
    /// frame's guide of this kind here.
    guide: Option<(render_wgpu::Guide, PathBuf)>,
    /// Write the last timed frame's picture here: what a temporal stage
    /// shows once it has gathered the frames before it.
    last_frame: Option<PathBuf>,
    /// Draw the feature gallery into this directory instead.
    gallery: Option<PathBuf>,
    /// Build the ray scene and report it, taking scatter copies within
    /// this reach when given.
    ray_scene: bool,
    ray_reach: Option<f32>,
    /// Draw global illumination without its denoiser, for GPUs without one.
    gi_without_denoiser: bool,
    /// The reference and the frames' linear light.
    light: light::LightArguments,
}

/// Parses the command line; `None` when it asked for help. A render scale is
/// held to the setting's range, as the manifest and `RendererSettings.Set`
/// hold it.
fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Option<Arguments>, String> {
    let mut arguments = arguments.into_iter();
    let mut positional = Vec::new();
    let (mut width, mut height, mut frames) = (1920_u32, 1080_u32, 0_u32);
    let (mut walk, mut turn, mut advance) = (0.0_f64, 0.0_f64, 0.0_f64);
    let mut still = 0_u32;
    let mut ambient_occlusion: Option<AmbientOcclusionPath> = None;
    let mut ambient_occlusion_strength: Option<f32> = None;
    let mut ambient_occlusion_radius: Option<f32> = None;
    let mut clustered_lighting: Option<bool> = None;
    let mut gpu_culling: Option<bool> = None;
    // Render every shadow layer in each timed frame, as a still snapshot
    // would otherwise reuse them all: the uncached shadow cost.
    let mut rerender_shadows = false;
    let mut heightfield_triangles = false;
    let mut cube_triangles = false;
    let mut ray_terrain_triangles = false;
    let mut render_scale: Option<f32> = None;
    let mut indirect_light: Option<IndirectLightDescriptor> = None;
    let mut choices = Vec::new();
    let mut gallery = None;
    let mut motion = None;
    let mut guide = None;
    let mut last_frame = None;
    let mut fog_medium = None;
    let mut ray_scene = false;
    let mut ray_reach = None;
    let mut gi_without_denoiser = false;
    let mut light = light::LightArguments::default();
    while let Some(argument) = arguments.next() {
        if light
            .take(&argument, &mut arguments)
            .map_err(|error| format!("{error}\n{USAGE}"))?
        {
            continue;
        }
        let mut number = |name: &str| -> Result<f64, String> {
            arguments
                .next()
                .and_then(|value| value.parse().ok())
                .ok_or_else(|| format!("{name} needs a number\n{USAGE}"))
        };
        match argument.as_str() {
            "--width" => width = number("--width")? as u32,
            "--height" => height = number("--height")? as u32,
            "--frames" => frames = number("--frames")? as u32,
            "--walk" => walk = number("--walk")?,
            "--turn" => turn = number("--turn")?,
            "--advance" => advance = number("--advance")?,
            "--still" => still = number("--still")? as u32,
            "--render-scale" => {
                let scale = number("--render-scale")? as f32;
                let min = RendererSettingsDescriptor::MIN_RENDER_SCALE;
                if !(scale.is_finite() && (min..=1.0).contains(&scale)) {
                    return Err(format!(
                        "--render-scale needs a value from {min} to 1\n{USAGE}"
                    ));
                }
                render_scale = Some(scale);
            }
            "--indirect-light" => {
                // cx,cy,cz,ex,ey,ez,spacing,bounces[,floor]
                let value = arguments.next().unwrap_or_default();
                let fields: Vec<&str> = value.split(',').collect();
                let numbers: Option<Vec<f32>> = fields
                    .iter()
                    .take(8)
                    .map(|field| field.trim().parse::<f32>().ok())
                    .collect();
                let descriptor = match numbers.as_deref() {
                    Some([cx, cy, cz, ex, ey, ez, spacing, bounces]) => IndirectLightDescriptor {
                        center: [*cx, *cy, *cz],
                        extent: [*ex, *ey, *ez],
                        spacing: *spacing,
                        bounces: *bounces as u32,
                        ambient: if fields.get(8) == Some(&"floor") {
                            render_model::IndirectAmbient::Floor
                        } else {
                            render_model::IndirectAmbient::Sky
                        },
                        origin: [0; 3],
                    },
                    _ => {
                        return Err(format!(
                        "--indirect-light needs cx,cy,cz,ex,ey,ez,spacing,bounces[,floor]\n{USAGE}"
                    ))
                    }
                };
                if descriptor.check() != Ok(None) {
                    return Err(format!(
                        "--indirect-light: the box, spacing (0.5 to 8) or bounces (at most 4) are out of range, or more than 262,144 probes\n{USAGE}"
                    ));
                }
                indirect_light = Some(descriptor);
            }
            "--rerender-shadows" => rerender_shadows = true,
            "--heightfield-triangles" => heightfield_triangles = true,
            "--cube-triangles" => cube_triangles = true,
            "--ray-scene" => ray_scene = true,
            "--ray-terrain-triangles" => ray_terrain_triangles = true,
            "--ray-reach" => {
                let reach = number("--ray-reach")? as f32;
                if !(reach.is_finite() && reach >= 0.0) {
                    return Err(format!("--ray-reach needs metres of at least 0\n{USAGE}"));
                }
                ray_scene = true;
                ray_reach = Some(reach);
            }
            "--gi-without-denoiser" => gi_without_denoiser = true,
            "--choose" => {
                let choice = arguments.next().unwrap_or_default();
                let (id, value) = choice
                    .split_once('=')
                    .ok_or_else(|| format!("--choose needs ID=VALUE\n{USAGE}"))?;
                // Numbers and booleans as themselves, quoted strings as a
                // name (including numeric choices such as shadowBudget=\"32\"),
                // anything else as an unquoted name.
                let value = serde_json::from_str::<serde_json::Value>(value)
                    .ok()
                    .filter(|value| value.is_number() || value.is_boolean() || value.is_string())
                    .unwrap_or_else(|| serde_json::Value::from(value));
                RendererSettingsOverrides::default()
                    .choose(id, &value)
                    .map_err(|error| format!("--choose {choice}: {error}\n{USAGE}"))?;
                choices.push((id.to_owned(), value));
            }
            "--volumetric-fog-medium" => {
                let value = arguments.next().unwrap_or_default();
                let numbers: Option<Vec<f32>> = value
                    .split(',')
                    .map(|field| field.trim().parse::<f32>().ok())
                    .collect();
                fog_medium = match numbers.as_deref() {
                    Some([density]) => Some((*density, 0.4)),
                    Some([density, anisotropy]) => Some((*density, *anisotropy)),
                    _ => None,
                }
                .filter(|(density, anisotropy)| {
                    (0.0..=1.0).contains(density) && (-0.9..=0.9).contains(anisotropy)
                });
                if fog_medium.is_none() {
                    return Err(format!(
                        "--volumetric-fog-medium needs a density (0 to 1) and optionally an anisotropy (-0.9 to 0.9)\n{USAGE}"
                    ));
                }
            }
            "--guide" => {
                let wanted = || {
                    format!(
                        "--guide needs diffuse, specular, normal or roughness and a path\n{USAGE}"
                    )
                };
                let kind = match arguments.next().as_deref() {
                    Some("diffuse") => render_wgpu::Guide::DiffuseAlbedo,
                    Some("specular") => render_wgpu::Guide::SpecularAlbedo,
                    Some("normal") => render_wgpu::Guide::Normal,
                    Some("roughness") => render_wgpu::Guide::Roughness,
                    _ => return Err(wanted()),
                };
                let path = arguments.next().ok_or_else(wanted)?;
                guide = Some((kind, PathBuf::from(path)));
            }
            "--motion" => {
                motion = Some(PathBuf::from(
                    arguments
                        .next()
                        .ok_or_else(|| format!("--motion needs a path\n{USAGE}"))?,
                ));
            }
            "--last-frame" => {
                last_frame =
                    Some(PathBuf::from(arguments.next().ok_or_else(|| {
                        format!("--last-frame needs a path\n{USAGE}")
                    })?));
            }
            "--gallery" => {
                gallery =
                    Some(PathBuf::from(arguments.next().ok_or_else(|| {
                        format!("--gallery needs a directory\n{USAGE}")
                    })?));
            }
            "--gpu-culling" => {
                gpu_culling = Some(match arguments.next().as_deref() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err(format!("--gpu-culling needs on or off\n{USAGE}")),
                });
            }
            "--clustered-lighting" => {
                clustered_lighting = Some(match arguments.next().as_deref() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err(format!("--clustered-lighting needs on or off\n{USAGE}")),
                });
            }
            "--ambient-occlusion" => {
                ambient_occlusion = Some(match arguments.next().as_deref() {
                    Some("off") => AmbientOcclusionPath::Off,
                    Some("compute") => AmbientOcclusionPath::Compute,
                    Some("raster") => AmbientOcclusionPath::Raster,
                    Some("field") => AmbientOcclusionPath::DistanceField,
                    Some("ray") => AmbientOcclusionPath::RayTraced,
                    _ => {
                        return Err(format!(
                            "--ambient-occlusion needs off, compute, raster, field or ray\n{USAGE}"
                        ))
                    }
                });
            }
            "--ambient-occlusion-strength" | "--ambient-occlusion-radius" => {
                // A radius divides: it needs more than 0.
                let strength = argument == "--ambient-occlusion-strength";
                let value = arguments
                    .next()
                    .and_then(|value| value.parse::<f32>().ok())
                    .filter(|value| {
                        value.is_finite() && (*value > 0.0 || strength && *value == 0.0)
                    })
                    .ok_or_else(|| {
                        let least = if strength { "of at least 0" } else { "above 0" };
                        format!("{argument} needs a number {least}\n{USAGE}")
                    })?;
                if strength {
                    ambient_occlusion_strength = Some(value);
                } else {
                    ambient_occlusion_radius = Some(value);
                }
            }
            "-h" | "--help" => return Ok(None),
            _ if argument.starts_with("--") => {
                return Err(format!("unknown flag {argument}\n{USAGE}"))
            }
            _ => positional.push(PathBuf::from(argument)),
        }
    }
    let (snapshot, out) = match (positional.as_slice(), &gallery) {
        ([snapshot, out], None) => (snapshot, out.clone()),
        ([snapshot], Some(directory)) => (snapshot, directory.join("baseline.png")),
        _ => return Err(USAGE.to_owned()),
    };
    Ok(Some(Arguments {
        snapshot: snapshot.clone(),
        out,
        width,
        height,
        frames,
        walk,
        turn,
        advance,
        still,
        ambient_occlusion,
        ambient_occlusion_strength,
        ambient_occlusion_radius,
        clustered_lighting,
        gpu_culling,
        render_scale,
        indirect_light,
        rerender_shadows,
        heightfield_triangles,
        cube_triangles,
        ray_terrain_triangles,
        choices,
        motion,
        guide,
        last_frame,
        gallery,
        fog_medium,
        ray_scene,
        ray_reach,
        gi_without_denoiser,
        light,
    }))
}

fn run(arguments: Vec<String>) -> Result<(), String> {
    if arguments == ["--settings"] {
        let settings = serde_json::to_string(&RendererSettingsDescriptor::DEFAULT);
        println!("{}", settings.map_err(|error| error.to_string())?);
        return Ok(());
    }
    let Some(Arguments {
        snapshot: snapshot_path,
        out,
        width,
        height,
        frames,
        walk,
        turn,
        advance,
        still,
        ambient_occlusion,
        ambient_occlusion_strength,
        ambient_occlusion_radius,
        clustered_lighting,
        gpu_culling,
        render_scale,
        indirect_light,
        rerender_shadows,
        heightfield_triangles,
        cube_triangles,
        ray_terrain_triangles,
        choices,
        motion,
        guide,
        last_frame,
        gallery,
        fog_medium,
        ray_scene,
        ray_reach,
        gi_without_denoiser,
        light,
    }) = parse(arguments)?
    else {
        println!("{USAGE}");
        return Ok(());
    };
    if let Some(directory) = gallery {
        let renderer = std::env::current_exe().map_err(|error| error.to_string())?;
        let report = render_verify::gallery::run(&render_verify::gallery::GalleryRequest {
            renderer: &renderer,
            snapshot: &snapshot_path,
            out: &directory,
            width,
            height,
            frames: if frames == 0 { GALLERY_FRAMES } else { frames },
        })?;
        println!("{}", render_verify::gallery::markdown(&report));
        return Ok(());
    }

    let moving = walk != 0.0 || turn != 0.0;
    light.check(frames, moving || advance != 0.0)?;

    let opened = Instant::now();
    let snapshot = std::sync::Arc::new(SceneSnapshot::open(&snapshot_path)?);
    let open_ms = ms(opened);

    let options = RendererOptions {
        compute_occlusion: ambient_occlusion == Some(AmbientOcclusionPath::Compute),
        heightfield_triangles,
        cube_triangles,
        ..snapshot.metadata.options.into()
    };
    // The snapshot's player choices, and the flags as choices over them, so
    // the flags hold over a product's own settings in the scene.
    let mut player = snapshot
        .metadata
        .player_settings
        .with(&RendererSettingsOverrides {
            ambient_occlusion: ambient_occlusion.map(|path| match path {
                AmbientOcclusionPath::Off => AmbientOcclusionMode::Disabled,
                AmbientOcclusionPath::Compute | AmbientOcclusionPath::Raster => {
                    AmbientOcclusionMode::ScreenSpace
                }
                AmbientOcclusionPath::DistanceField => AmbientOcclusionMode::DistanceField,
                AmbientOcclusionPath::RayTraced => AmbientOcclusionMode::RayTraced,
            }),
            ambient_occlusion_strength,
            ambient_occlusion_radius,
            clustered_lighting,
            gpu_culling,
            render_scale,
            ..RendererSettingsOverrides::default()
        });
    for (id, value) in &choices {
        player.choose(id, value)?;
    }
    // A device for ray tracing when asked for, or when these trace rays.
    let traced = player.apply(options.settings).ray_traced();
    let gpu = Gpu::headless_for(ray_scene || traced || light.reference.is_some())
        .map_err(|error| format!("{error:?}"))?;
    let adapter = gpu.adapter_summary();
    let software_adapter = gpu.is_software();
    if software_adapter {
        eprintln!(
            "rusty-scene-render: {} is a software adapter; its timings and any feature it refuses are not evidence for a GPU",
            adapter.name
        );
    }
    let driver = SceneDriver::new(gpu, options);
    if !player.is_empty() {
        driver.set_player_settings(player);
    }
    let applied = Instant::now();
    driver.rebaseline(snapshot.scene.clone(), SharedSnapshot(snapshot.clone()));
    // The fog regions start from the cells the live renderer had evolved.
    driver.seed_fog_field(snapshot.fog_field()?);
    driver.adopt_living_particles(snapshot.living_particles()?, &*snapshot);
    // A snapshot's deferred textures and meshes were drawn when it was
    // written: the frames wait for them.
    driver.settle_prepared();
    let apply_ms = ms(applied);
    // The indirect light volume, the snapshot's or the flag's, bakes before
    // the frames so they draw with it.
    let baked = Instant::now();
    let indirect = driver
        .draw(|renderer, _| {
            if indirect_light.is_some() {
                renderer.set_indirect_light(indirect_light);
            }
            if let Some((density, anisotropy)) = fog_medium {
                renderer.set_volumetric_fog(render_model::VolumetricFogDescriptor {
                    density,
                    anisotropy,
                    ..render_model::VolumetricFogDescriptor::DEFAULT
                });
            }
            renderer.set_ray_scene(ray_scene);
            renderer.set_ray_reach(ray_reach);
            renderer.set_ray_terrain_triangles(ray_terrain_triangles);
            renderer.set_ray_gi_without_denoiser(gi_without_denoiser);
            renderer.set_ray_gi_withheld(light.lights_alone);
            renderer.set_linear_tap(light.measures());
            renderer.bake_indirect_light_now()
        })
        .0;
    let bake_ms = indirect.map(|_| ms(baked));
    // What was set just now may draw with pipelines of its own.
    driver.settle_prepared();
    // The first frame on a new target also compiles its pipelines.
    let captured = Instant::now();
    let capture = driver.capture(Some((width, height)), false)?;
    let capture_ms = ms(captured);
    std::fs::write(&out, encode_png(width, height, &capture.rgba)?)
        .map_err(|error| format!("{}: {error}", out.display()))?;

    // The snapshot's first camera: where the frames start, and what the
    // report says the scene was seen from.
    let start = snapshot
        .scene
        .changes
        .iter()
        .rev()
        .find_map(|change| match change {
            SceneChange::ViewComposition(composition) => {
                composition.cameras.first().map(|camera| camera.pose)
            }
            _ => None,
        });
    let mut timing = serde_json::Value::Null;
    if motion.is_some() && frames == 0 {
        return Err("--motion needs --frames: motion is drawn between frames".to_owned());
    }
    if guide.is_some() && (frames == 0 || motion.is_some() || last_frame.is_some()) {
        return Err(
            "--guide needs --frames and draws the guide in place of the last frame or the motion"
                .to_owned(),
        );
    }
    if motion.is_some() && last_frame.is_some() {
        return Err("--motion draws the motion in place of the last frame".to_owned());
    }
    if last_frame.is_some() && frames == 0 {
        return Err("--last-frame needs --frames".to_owned());
    }
    if motion.is_some() || guide.is_some() {
        driver.set_overlay_shown(render_wgpu::OverlayShown {
            motion: motion.is_some(),
            guide: guide.as_ref().map(|(kind, _)| *kind),
            ..render_wgpu::OverlayShown::default()
        });
    }
    // A device that cannot draw the guides draws the picture alone: say so
    // rather than writing it as the guide.
    if let Some(refused) = driver.gpu_readout().guides_refused {
        return Err(format!("--guide: {refused}"));
    }
    if moving && start.is_none() {
        return Err("--walk and --turn need a camera in the snapshot".to_owned());
    }
    // How many steps the view and its time have made by frame `frame`.
    let steps_by = |frame: u32| f64::from(frame.saturating_sub(still));
    // Where frame `frame` is seen from, of a camera that moves.
    let pose_at = |frame: u32| {
        start.filter(|_| moving).map(|start| {
            // Engine yaw zero faces -Z; positive yaw turns toward +X.
            let distance = walk * steps_by(frame);
            let [x, y, z] = start.position;
            let radians = start.yaw_degrees.to_radians();
            RendererCameraPose {
                position: [
                    x + radians.sin() * distance,
                    y,
                    z - radians.cos() * distance,
                ],
                pitch_degrees: start.pitch_degrees,
                yaw_degrees: start.yaw_degrees + turn * steps_by(frame),
            }
        })
    };
    // With `--advance` the frames' presentation time runs on from the
    // snapshot's held time, not the wall clock, so every run (and every
    // machine) draws the same moments; light that is measured or traced
    // stands still but for that.
    let held = (advance != 0.0 || light.measures() || light.reference.is_some())
        .then_some(snapshot.scene.state.elapsed_seconds);
    let time_at = |frame: u32| held.map(|held| held + advance * steps_by(frame));
    // Brings the scene to frame `frame`'s time as a game's update does, with
    // a call that changes nothing else: effects move on by it.
    let bring_to = |frame: u32| {
        if let Some(elapsed_seconds) = time_at(frame) {
            let call = SceneCall {
                changes: Vec::new(),
                entities: snapshot.scene.entities.clone(),
                state: SceneState {
                    elapsed_seconds,
                    ..snapshot.scene.state
                },
            };
            driver.apply(call, SharedSnapshot(snapshot.clone()));
        }
    };
    let mut references = Vec::new();
    if let Some(path) = &light.reference {
        let measured = match frames {
            0 => 0..=0,
            _ if moving || advance != 0.0 => light.first_measured(frames)..=frames,
            _ => frames..=frames,
        };
        for frame in measured {
            driver.set_observer(pose_at(frame));
            bring_to(frame);
            references.push(light::write_reference(
                &driver,
                &light,
                path,
                frame,
                (width, height),
                time_at(frame).expect("held for a reference"),
            )?);
        }
    }
    let mut measured_light = serde_json::Value::Null;
    if frames > 0 && light.reference.is_none() {
        let first_measured = light.first_measured(frames);
        let mut measured = light::Measured::new(&light, first_measured, moving || advance != 0.0);
        let target = OffscreenTarget::new(&driver.gpu(), width, height, driver.primary_samples());
        let mut pixels = Vec::new();
        let mut costs = Vec::with_capacity(frames as usize);
        let mut draw_costs = Vec::with_capacity(frames as usize);
        let (mut draws, mut instances, mut batch_us) = (Vec::new(), Vec::new(), Vec::new());
        let mut draw_calls = Vec::new();
        let mut history_resets = 0u32;
        let mut last_stats = render_wgpu::FrameStats::default();
        for frame in 1..=frames {
            if moving {
                driver.set_observer(pose_at(frame));
            }
            if rerender_shadows {
                driver.draw(|renderer, _| renderer.rerender_shadows());
            }
            bring_to(frame);
            let started = Instant::now();
            let (stats, _) = driver.draw(|renderer, now| {
                renderer.render_view_composition(&target, time_at(frame).unwrap_or(now))
            });
            draw_costs.push(ms(started));
            target.read_rgba_into(&driver.gpu(), &mut pixels);
            driver.gpu().refuse_lost()?;
            costs.push(ms(started));
            draws.push(stats.draws);
            draw_calls.push(stats.draw_calls);
            instances.push(stats.instances);
            batch_us.push(stats.cpu_batch_us);
            history_resets += u32::from(stats.motion.is_some_and(|motion| motion.history_reset));
            last_stats = stats;
            if let Some(path) = last_frame
                .as_ref()
                .filter(|path| frame == frames || path.to_string_lossy().contains("{frame}"))
            {
                let path = path
                    .to_string_lossy()
                    .replace("{frame}", &format!("{frame:04}"));
                std::fs::write(&path, encode_png(width, height, &pixels)?)
                    .map_err(|error| format!("{path}: {error}"))?;
            }
            if light.measures() && frame >= first_measured {
                measured.frame(&driver, frame)?;
            }
        }
        if light.measures() {
            measured_light = measured.finish()?;
        }
        costs.sort_by(f64::total_cmp);
        draw_costs.sort_by(f64::total_cmp);
        timing = json!({
            "frames": frames,
            "meanMs": costs.iter().sum::<f64>() / costs.len() as f64,
            "medianMs": costs[costs.len() / 2],
            "withReadback": true,
            // The draw call alone, before the readback waits for the GPU:
            // the renderer's CPU work a frame (the GPU idle when it starts).
            "drawMedianMs": draw_costs[draw_costs.len() / 2],
            // Per frame, the median: draws (instanced batches and blended
            // parts), the calls that drew the part batches (a multi-draw is
            // one), the parts they covered, and the CPU microseconds building
            // draw lists (`FrameStats`).
            "draws": median(&mut draws),
            "drawCalls": median(&mut draw_calls),
            "instances": median(&mut instances),
            "cpuBatchUs": median(&mut batch_us),
            "walkMetres": walk,
            "turnDegrees": turn,
            "advanceSeconds": advance,
            "stillFrames": still,
            "rerenderShadows": rerender_shadows,
            "motion": motion.is_some(),
            "guide": guide.as_ref().map(|(kind, _)| format!("{kind:?}")),
            // The render resolution the views drew at and the stage that
            // brought it to the output, in the last frame; and how often a
            // temporal stage's history started again.
            "resolution": {
                "render": last_stats.resolution.render,
                "output": last_stats.resolution.output,
            },
            "upscale": last_stats.upscale.map(render_wgpu::UpscaleMethod::name),
            "rayReconstructionRefused": driver
                .gpu_readout()
                .ray_reconstruction
                .map(|refused| refused.detail),
            "rayGi": driver.gpu_readout().ray_gi.map(|gi| {
                serde_json::json!({
                    "worldCacheCells": gi.world_cache_cells,
                    "lightTiles": gi.light_tiles,
                    "lightSources": gi.light_sources,
                })
            }),
            "historyResets": history_resets,
        });
        if let Some(path) = motion.as_ref().or(guide.as_ref().map(|(_, path)| path)) {
            std::fs::write(path, encode_png(width, height, &pixels)?)
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
    }
    let (tables, memory, has_fog) = driver
        .draw(|renderer, _| {
            (
                renderer.table_counts(),
                renderer.mesh_memory(),
                renderer.has_volumetric_fog(),
            )
        })
        .0;
    let (skipped, last_skip) = driver.skipped_ops();
    let gpu_readout = driver.gpu_readout();
    let shadows = driver.shadow_report();
    let settings = driver.settings_readout();
    let refused = [
        ("ambientOcclusion", settings.ambient_occlusion),
        ("antialiasing", settings.antialiasing),
        ("clusteredLighting", settings.clustered_lighting),
        ("gpuCulling", settings.gpu_culling),
        ("occlusionCulling", settings.occlusion_culling),
        ("volumetricFog", settings.volumetric_fog),
        ("volumetricClouds", settings.volumetric_clouds),
        ("screenReflections", settings.screen_reflections),
        ("rayTracedShadows", settings.ray_traced_shadows),
        ("globalIllumination", settings.global_illumination),
        ("anisotropicFiltering", settings.anisotropic_filtering),
        ("voxelVolumes", settings.voxel_volumes),
        ("voxelVolumeShaders", settings.voxel_volume_shaders),
        ("ocean", settings.ocean),
    ];
    // Built apart: the report is past `json!`'s recursion limit.
    let scatter_selection = json!({
        "enabled": gpu_readout.scatter_selection.enabled,
        "runs": gpu_readout.scatter_selection.runs,
        "parts": gpu_readout.scatter_selection.parts,
        "draws": gpu_readout.scatter_selection.draws,
        "commands": gpu_readout.scatter_selection.commands,
        "copies": gpu_readout.scatter_selection.copies,
        "tested": gpu_readout.scatter_selection.tested,
        "drawn": gpu_readout.scatter_selection.drawn,
        "shadow": gpu_readout.scatter_selection.shadow,
        "shadowMaps": gpu_readout.scatter_selection.shadow_maps.iter().map(|map| json!({
            "cascade": map.cascade,
            "at": map.at,
            "maps": map.maps,
            "copies": map.copies,
        })).collect::<Vec<_>>(),
        "thinned": gpu_readout.scatter_selection.thinned,
        "outside": gpu_readout.scatter_selection.outside,
        "occluded": gpu_readout.scatter_selection.occluded,
        "levels": gpu_readout.scatter_selection.levels,
        "overLimit": gpu_readout.scatter_selection.over_limit,
    });
    let volumes = &gpu_readout.volumes;
    let voxel_volumes = json!({
        "volumes": volumes.volumes,
        "tilesUsed": volumes.slots_used,
        "tiles": volumes.slots,
        "atlasBytes": volumes.atlas_bytes,
        "rowBytes": volumes.row_bytes,
        "mapBytes": volumes.map_bytes,
        "defined": volumes.defined,
        "definedBytes": volumes.defined_bytes,
        "edits": volumes.edits,
        "editedBytes": volumes.edited_bytes,
        "grown": volumes.grown,
        "grownBytes": volumes.grown_bytes,
        "tilesRefused": volumes.tiles_refused,
        "refused": volumes.refused,
    });
    let ray_scene_report = gpu_readout.ray_scene.as_ref().map(|ray_scene| {
        json!({
            "refused": ray_scene.refused.as_ref().map(|(refusal, detail)| {
                json!({ "refusal": format!("{refusal:?}"), "detail": detail })
            }),
            "blases": ray_scene.blases,
            "triangles": ray_scene.triangles,
            "terrainBlases": ray_scene.terrain_blases,
            "terrainBoxes": ray_scene.terrain_boxes,
            "blasBytes": ray_scene.blas_bytes,
            "compacted": ray_scene.compacted,
            "waiting": ray_scene.waiting,
            "reach": ray_scene.reach,
            "partInstances": ray_scene.part_instances,
            "copiesInReach": ray_scene.copies_in_reach,
            "copyInstances": ray_scene.copy_instances,
            "droppedInstances": ray_scene.dropped_instances,
            "capacity": ray_scene.capacity,
            "builtRows": ray_scene.built_rows,
            "blasBuilds": ray_scene.blas_builds,
            "tlasBuilds": ray_scene.tlas_builds,
            "partsListed": ray_scene.parts_listed,
            "fullLayouts": ray_scene.full_layouts,
            "pooledBytes": ray_scene.pooled_bytes,
            "bareParts": ray_scene.bare_parts,
            "runTables": ray_scene.run_tables,
            "blasCpuMs": ray_scene.blas_cpu_ms,
            "tlasCpuMs": ray_scene.tlas_cpu_ms,
            "buildCpuMsTotal": ray_scene.build_cpu_ms_total,
        })
    });
    let occlusion = json!({
        "enabled": gpu_readout.occlusion.enabled,
        "parts": gpu_readout.occlusion.parts,
        "refused": gpu_readout.occlusion.refused,
        "size": gpu_readout.occlusion.size,
        "levels": gpu_readout.occlusion.levels,
        "samples": gpu_readout.occlusion.samples,
    });
    let terrain = json!({
        "pages": {
            "refusal": gpu_readout.terrain_pages.refusal,
            "pages": gpu_readout.terrain_pages.pages,
            "pageBytes": gpu_readout.terrain_pages.page_bytes,
            "textureBytes": gpu_readout.terrain_pages.texture_bytes,
            "takenBytes": gpu_readout.terrain_pages.taken_bytes,
            "grown": gpu_readout.terrain_pages.grown,
            "shrunk": gpu_readout.terrain_pages.shrunk,
            "movedBytes": gpu_readout.terrain_pages.moved_bytes,
            "derived": gpu_readout.terrain_pages.derived,
            "stagedBytes": gpu_readout.terrain_pages.staged_bytes,
            "overflowed": gpu_readout.terrain_pages.overflowed,
            "expanded": gpu_readout.terrain_pages.expanded,
        },
        "shadows": {
            "refusal": gpu_readout.terrain_shadows.refusal,
            "maps": gpu_readout.terrain_shadows.levels,
            "reach": gpu_readout.terrain_shadows.reach,
            "tiles": gpu_readout.terrain_shadows.tiles,
            "ground": gpu_readout.terrain_shadows.ground,
            "drawn": gpu_readout.terrain_shadows.drawn,
            "bytes": gpu_readout.terrain_shadows.bytes,
        },
    });
    let indirect = indirect.map(|readout| {
        json!({
            "probes": readout.probes,
            "invalid": readout.invalid,
            "triangles": readout.triangles,
            "bakeMs": readout.bake_ms,
            "wallMs": bake_ms,
            "bytes": readout.bytes,
            "keptBytes": readout.kept_bytes,
            "bricks": readout.bricks,
            "bricksSheltered": readout.bricks_sheltered,
            "bricksRefused": readout.bricks_refused,
            "surveyMs": readout.survey_ms,
            "brickMs": readout.brick_ms,
            "brickMsMax": readout.brick_ms_max,
            "bakedBricks": readout.last_batch_bricks,
        })
    });
    let mut report = json!({
        "snapshot": snapshot_path.display().to_string(),
        "product": snapshot.metadata.product,
        "writtenOnAdapter": snapshot.metadata.adapter,
        "adapter": adapter.line(),
        "softwareAdapter": software_adapter,
        "state": snapshot.scene.state,
        "resources": snapshot.resource_count(),
        "openMs": open_ms,
        "applyMs": apply_ms,
        "captureMs": capture_ms,
        "tables": format!("{tables:?}"),
        "meshMemory": format!("{memory:?}"),
        "skippedOps": skipped,
        "lastSkip": last_skip,
        "image": { "path": out.display().to_string(), "width": width, "height": height },
        "camera": start.map(|pose| json!({
            "position": pose.position,
            "yawDegrees": pose.yaw_degrees,
            "pitchDegrees": pose.pitch_degrees,
        })),
        "timing": timing,
        // The shadow atlas and the layers the last frame rendered.
        "shadows": {
            "layers": shadows.layers,
            "pages": shadows.pages,
            "atlasBytes": shadows.atlas_bytes,
            "staticCacheBytes": shadows.static_cache_bytes,
            "castingLights": shadows.casting,
            "smallShadowLights": shadows.casting_small,
            "renderedLayers": shadows.rendered_layers,
            "renderedCasters": shadows.rendered_casters,
            "unreadLayers": shadows.unread_layers,
            "readers": shadows.reads.iter().map(|reads| json!({
                "reader": reads.reader.name(),
                "layers": reads.layers,
                "alone": reads.alone,
            })).collect::<Vec<_>>(),
        },
        // The renderer settings drawn: the snapshot's, changed by the flags
        // above, and what the adapter refused.
        "settings": {
            "requested": settings.requested,
            "effective": settings.effective,
            "refused": refused.iter().filter_map(|(name, refusal)| {
                refusal.map(|refusal| json!({ "setting": name, "refusal": format!("{refusal:?}") }))
            }).collect::<Vec<_>>(),
            // Why DLSS does not draw while asked for, in NGX's words.
            "dlssRefused": gpu_readout.dlss.as_ref().map(|refused| refused.detail.clone()),
        },
        // The GPU passes over the frames drawn: each timed pass's median
        // cost and the ambient occlusion path, as `engine.renderer` reports
        // them.
        "gpu": {
            "timestamps": gpu_readout.timestamps,
            "limits": format!("{:?}", gpu_readout.limits),
            "passes": gpu_readout.passes.iter().map(|pass| {
                let mut entry = json!({
                    "pass": pass.pass,
                    "timedFrames": pass.timed_frames,
                    "medianGpuMs": pass.median_gpu_ms,
                });
                if let Some(within) = pass.within {
                    entry["within"] = json!(within);
                }
                entry
            }).collect::<Vec<_>>(),
            "ambientOcclusion": {
                "path": format!("{:?}", gpu_readout.ambient_occlusion.path),
                "computeRefused": gpu_readout.ambient_occlusion.compute_refused,
                "workgroups": gpu_readout.ambient_occlusion.workgroups,
                "texture": gpu_readout.ambient_occlusion.texture,
            },
            "distanceFields": {
                "refused": gpu_readout.distance_fields.refused,
                "residentFields": gpu_readout.distance_fields.resident_fields,
                "atlasBricks": gpu_readout.distance_fields.atlas_bricks,
                "atlasBytes": gpu_readout.distance_fields.atlas_bytes,
                "lookupEntries": gpu_readout.distance_fields.lookup_entries,
            },
            "terrain": terrain,
            "volumetricFog": {
                "sceneHasFog": has_fog,
                "refused": gpu_readout.volumetric_fog.refused,
                "grid": gpu_readout.volumetric_fog.grid,
                "volumes": gpu_readout.volumetric_fog.volumes,
                "regions": gpu_readout.volumetric_fog.regions,
                "regionCells": gpu_readout.volumetric_fog.region_cells,
                "stirrers": gpu_readout.volumetric_fog.stirrers,
                "fields": gpu_readout.volumetric_fog.fields,
            },
            "lightClusters": {
                "enabled": gpu_readout.light_clusters.enabled,
                "refused": gpu_readout.light_clusters.refused,
                "grid": gpu_readout.light_clusters.grid,
                "binnedLights": gpu_readout.light_clusters.binned_lights,
                "globalLights": gpu_readout.light_clusters.global_lights,
                "overflowedClusters": gpu_readout.light_clusters.overflowed_clusters,
            },
            "indirectLight": indirect,
            "gpuCulling": {
                "enabled": gpu_readout.gpu_culling.enabled,
                "refused": gpu_readout.gpu_culling.refused,
                "candidates": gpu_readout.gpu_culling.candidates,
                "batches": gpu_readout.gpu_culling.batches,
                "visible": gpu_readout.gpu_culling.visible,
                "occlusion": gpu_readout.gpu_culling.occlusion,
                "occluded": gpu_readout.gpu_culling.occluded,
                "occluders": gpu_readout.gpu_culling.occluders,
                "multiDraws": gpu_readout.gpu_culling.multi_draws,
            },
            "scatterSelection": scatter_selection,
            "voxelVolumes": voxel_volumes,
            "occlusion": occlusion,
            "rayScene": ray_scene_report,
        },
    });
    // The references written, and the frames' own light against one; apart
    // for the same limit.
    report["references"] = json!(references);
    report["linearLight"] = measured_light;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).expect("report encodes")
    );
    Ok(())
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

fn median(values: &mut [u32]) -> u32 {
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use csharp_product_runtime::scene_snapshot::{
        write_scene_snapshot, SceneSnapshotHost, SceneSnapshotMetadata,
    };
    use render_host_contracts::{
        RendererCameraProjection, RendererCompositionCamera, RendererCompositionView,
        RendererViewComposition, RendererViewTarget, RendererViewport,
    };
    use render_model::{RenderDiff, RenderFrameDiff, RenderMaterialDescriptor};
    use render_presentation::{
        DebrisLook, DebrisPiece, DebrisPose, DebrisProjectionOp, DebrisThrow, ParticleAnchor,
        ParticleColorKey, ParticleEmitterDescriptor, ParticleEmitterHandle, ParticleProjectionOp,
        ParticleScalarKey, ParticleVisual, PresentationFrameDiff, PresentationOp,
        PresentationOpMeta,
    };

    use super::*;

    fn parsed(flags: &[&str]) -> Result<Option<Arguments>, String> {
        parse(
            ["scene.rscene", "out.png"]
                .iter()
                .chain(flags)
                .map(|argument| (*argument).to_owned()),
        )
    }

    #[test]
    fn a_render_scale_is_held_to_the_setting_range() {
        for accepted in ["0.33", "0.5", "0.75", "1"] {
            let arguments = parsed(&["--render-scale", accepted]).unwrap().unwrap();
            assert_eq!(arguments.render_scale, Some(accepted.parse().unwrap()));
        }
        for refused in ["0.25", "0.3", "1.5", "0", "-0.5", "nan", "inf"] {
            let error = parsed(&["--render-scale", refused]).unwrap_err();
            assert!(
                error.starts_with("--render-scale needs a value from 0.33 to 1"),
                "{refused}: {error}"
            );
        }
    }

    #[test]
    fn an_occlusion_radius_is_above_0_and_a_strength_at_least_0() {
        let arguments = parsed(&[
            "--ambient-occlusion-strength",
            "0",
            "--ambient-occlusion-radius",
            "0.5",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(arguments.ambient_occlusion_strength, Some(0.0));
        assert_eq!(arguments.ambient_occlusion_radius, Some(0.5));
        for refused in ["0", "-1", "nan", "inf"] {
            let error = parsed(&["--ambient-occlusion-radius", refused]).unwrap_err();
            assert!(error.starts_with("--ambient-occlusion-radius needs a number above 0"));
        }
        let error = parsed(&["--ambient-occlusion-strength", "-1"]).unwrap_err();
        assert!(error.starts_with("--ambient-occlusion-strength needs a number of at least 0"));
    }

    #[test]
    fn an_indirect_light_volume_is_a_box_a_spacing_and_bounces_within_their_ranges() {
        let arguments = parsed(&["--indirect-light", "1,2,3,8,4,8,0.5,2"])
            .unwrap()
            .unwrap();
        assert_eq!(
            arguments.indirect_light,
            Some(IndirectLightDescriptor {
                center: [1.0, 2.0, 3.0],
                extent: [8.0, 4.0, 8.0],
                spacing: 0.5,
                bounces: 2,
                ambient: render_model::IndirectAmbient::Sky,
                origin: [0; 3],
            })
        );
        let floor = parsed(&["--indirect-light", "0,0,0,4,4,4,1,1,floor"])
            .unwrap()
            .unwrap();
        assert_eq!(
            floor.indirect_light.unwrap().ambient,
            render_model::IndirectAmbient::Floor
        );
        for refused in [
            "1,2,3",
            "0,0,0,4,4,4,0.1,1",
            "0,0,0,4,4,4,1,9",
            "0,0,0,200,200,200,0.5,1",
        ] {
            let error = parsed(&["--indirect-light", refused]).unwrap_err();
            assert!(error.starts_with("--indirect-light"), "{refused}: {error}");
        }
    }

    #[test]
    fn choices_take_catalogue_ids_with_numbers_switches_or_names() {
        let arguments = parsed(&[
            "--choose",
            "antialiasing=off",
            "--choose",
            "shadows=true",
            "--choose",
            r#"shadowBudget="32""#,
            "--choose",
            "renderScale=0.75",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(
            arguments.choices,
            [
                ("antialiasing".to_owned(), serde_json::json!("off")),
                ("shadows".to_owned(), serde_json::json!(true)),
                ("shadowBudget".to_owned(), serde_json::json!("32")),
                ("renderScale".to_owned(), serde_json::json!(0.75)),
            ]
        );
        for refused in [
            "bloom=on",
            "antialiasing=8x",
            "renderScale",
            "shadows=maybe",
        ] {
            let error = parsed(&["--choose", refused]).unwrap_err();
            assert!(error.starts_with("--choose"), "{refused}: {error}");
        }
    }

    #[test]
    fn a_gallery_needs_only_the_snapshot_and_a_directory() {
        let arguments = parse(
            ["scene.rscene", "--gallery", "out"]
                .iter()
                .map(|argument| (*argument).to_owned()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(arguments.gallery, Some(PathBuf::from("out")));
        assert_eq!(arguments.out, PathBuf::from("out/baseline.png"));
        assert!(parse(["scene.rscene".to_owned(), "--gallery".to_owned()]).is_err());
    }

    #[test]
    fn the_snapshot_and_image_are_required() {
        assert!(parse(["scene.rscene".to_owned()]).is_err());
        assert_eq!(parse(["--help".to_owned()]), Ok(None));
        assert_eq!(
            parsed(&[]).unwrap().unwrap().snapshot,
            PathBuf::from("scene.rscene")
        );
    }

    /// A snapshot of red sparks that come from entity 4 and a green cube that
    /// is thrown to the right.
    fn write_effects(path: &std::path::Path) {
        let green = RenderMaterialDescriptor {
            emission_color: [0.0, 1.0, 0.0],
            emission_intensity: 1.0,
            ..RenderMaterialDescriptor::plain("material/green")
        };
        let sparks = ParticleEmitterDescriptor {
            anchor: ParticleAnchor::EntityAttached {
                entity: 4,
                offset: [0.0; 3],
            },
            visual: ParticleVisual::Cube,
            size_mode: Default::default(),
            blend: Default::default(),
            softness_metres: 0.0,
            lit: false,
            rate_per_second: 200.0,
            burst_count: 0,
            lifetime_seconds: [5.0; 2],
            velocity_min: [-1.0, -1.0, 0.0],
            velocity_max: [0.0, 1.0, 0.0],
            acceleration: [0.0; 3],
            size_curve: vec![ParticleScalarKey {
                age: 0.0,
                value: 0.1,
            }],
            color_curve: vec![ParticleColorKey {
                age: 0.0,
                color: [1.0, 0.0, 0.0, 1.0],
            }],
            flipbook_frames_per_second: 0.0,
            seed: 3,
            max_particles: 200,
            visible: true,
            collision: None,
            motion: Default::default(),
            backdrop: false,
        };
        let cube = DebrisThrow {
            throw: 1,
            pose: DebrisPose {
                position: [0.0, -0.25, -4.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            cell_size: 0.5,
            seed: 1,
            spin: [0.0; 3],
            tumble: 0.0,
            gravity: [0.0; 3],
            seconds: [9.0; 2],
            looks: vec![DebrisLook {
                materials: [0; 6].map(|_| "material/green".into()),
                turns: 0,
                tile_origin: [0.0; 3],
                restitution: 0.3,
                friction: 0.6,
            }],
            pieces: vec![DebrisPiece {
                cell: [0; 3],
                look: 0,
                velocity: [3.0, 0.0, 0.0],
                half: None,
            }
            .pack()],
        };
        let meta = PresentationOpMeta::new(0);
        let effects = PresentationFrameDiff::from_ops(vec![
            PresentationOp::Particle {
                meta,
                op: ParticleProjectionOp::Create {
                    handle: ParticleEmitterHandle::new(1),
                    descriptor: sparks,
                },
            },
            PresentationOp::Debris {
                meta,
                op: DebrisProjectionOp::Throw(cube),
            },
        ]);
        let camera = RendererCompositionCamera {
            id: "eye".to_owned(),
            pose: RendererCameraPose {
                position: [0.0; 3],
                pitch_degrees: 0.0,
                yaw_degrees: 0.0,
            },
            basis: None,
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: 60.0,
                near: 0.1,
                far: 100.0,
            },
            motion: None,
            viewmodel_fov_y_degrees: 0.0,
        };
        let view = RendererCompositionView {
            id: "main".to_owned(),
            camera_id: camera.id.clone(),
            target: RendererViewTarget::Primary,
            viewport: RendererViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            order: 0,
            viewport_anchor: None,
        };
        let materials = RenderFrameDiff {
            ops: vec![RenderDiff::DefineMaterial { material: green }],
        };
        let call = SceneCall {
            changes: vec![
                SceneChange::Frame(materials),
                SceneChange::Presentation(effects),
                SceneChange::ViewComposition(RendererViewComposition {
                    cameras: vec![camera],
                    targets: Vec::new(),
                    views: vec![view],
                    presentations: Vec::new(),
                }),
            ],
            entities: [(4, [-1.0, 0.0, -4.0])].into(),
            state: SceneState {
                elapsed_seconds: 2.5,
                world_revision: 1,
                step: 150,
                held: true,
                lead: None,
                preparation_batch: 0,
            },
        };
        let metadata = SceneSnapshotMetadata {
            product: None,
            host: SceneSnapshotHost {
                version: String::new(),
                abi_fingerprint: String::new(),
            },
            adapter: None,
            written_at_unix_ms: 0,
            options: RendererOptions {
                default_world_lights: false,
                ..RendererOptions::default()
            }
            .into(),
            player_settings: Default::default(),
        };
        write_scene_snapshot(path, &metadata, call, [], &Default::default()).unwrap();
    }

    /// The pixels of a colour's own, and the middle of their columns.
    fn seen(rgba: &[u8], width: usize, channel: usize) -> (usize, f64) {
        let columns: Vec<usize> = (rgba.as_chunks::<4>().0.iter().enumerate())
            .filter(|(_, pixel)| {
                (0..3).all(|other| match other == channel {
                    true => pixel[other] > 100,
                    false => pixel[other] < pixel[channel] / 2,
                })
            })
            .map(|(at, _)| at % width)
            .collect();
        let sum: usize = columns.iter().sum();
        (columns.len(), sum as f64 / columns.len().max(1) as f64)
    }

    #[test]
    fn time_that_moves_on_takes_particles_and_debris_along_alike_in_every_run() {
        let directory = tempfile::tempdir().unwrap();
        let file = |name: &str| directory.path().join(name).to_string_lossy().into_owned();
        write_effects(std::path::Path::new(&file("effects.rscene")));
        let last_frame = |name: &str, flags: &[&str]| {
            let (snapshot, first, last) = (file("effects.rscene"), file("first.png"), file(name));
            let drawn = [&*snapshot, &first, "--width", "320", "--height", "180"];
            let frames = ["--frames", "6", "--last-frame", &last];
            let arguments = drawn.iter().chain(&frames).chain(flags);
            run(arguments.map(|argument| (*argument).to_owned()).collect()).unwrap();
            std::fs::read(last).unwrap()
        };
        let shown = |png: &[u8]| {
            let (width, _, rgba) = render_wgpu::decode_png_rgba(png).unwrap();
            [0, 1].map(|channel| seen(&rgba, width as usize, channel))
        };
        let [sparks, (cube, before)] = shown(&last_frame("still.png", &[]));
        assert_eq!(sparks.0, 0, "none is born where no time passes");
        assert!(cube > 100, "the cube is there: {cube}");
        // 4 of the 6 frames move on, 0.2 s in all.
        let advance = ["--advance", "0.05", "--still", "2"];
        let moved = last_frame("moved.png", &advance);
        let [(sparks, _), (cube, after)] = shown(&moved);
        assert!(sparks > 100, "sparks come of the entity: {sparks}");
        // 0.6 m at 4 m, where the view is 4.62 m high.
        let by = after - before;
        assert!((by - 0.6 / 4.62 * 180.0).abs() < 3.0, "{by} pixels");
        assert!(cube > 100, "the cube is there yet: {cube}");
        assert!(moved == last_frame("again.png", &advance), "another run");
    }
}
