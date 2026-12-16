//! Time a crowd of walking splat characters (`docs/splat-characters.md`)
//! as asset-pipeline's web crowd page (`tests/splats/crowd.js`) frames one:
//! N instances of one GLB on a grid 1.4 m apart, `ceil(sqrt(1.5 N))`
//! across, each playing the clip from its own phase (7 s apart, wrapped at
//! 60) and walking in place, seen from in front of the group at a pitch of
//! 13° with a 42° vertical field of view, far enough back to fit the rows.
//! A floor stands under them. The GLB and clip pack are read from local
//! paths: character bytes stay out of the repository.
//!
//! ```text
//! cargo run --release -p render-wgpu --example splat_crowd -- --glb PATH
//!     --clip-pack PATH --clip ID --fit JOINT:K,A --out DIR
//!     [--counts 1,8,16,32] [--size 1920x1080] [--warm 2] [--frames 240]
//!     [--lights] [--lit FLOOR] [--caster splats|ellipsoids]
//!     [--tint GROUP:RRGGBB --tinted N] [--distance METRES]
//!     [--occlusion] [--wall] [--cpu-skinning] [--samples N]
//!     [--pixel N] [--coverage C] [--bias METRES] [--material] [--wrap W]
//!     [--close NEAR,FAR] [--close-bias METRES] [--spacing METRES]
//!     [--transparency T] [--morph] [--color-sets N]
//! ```
//!
//! - `--fit JOINT:K,A`: the clip's translation of `JOINT` becomes
//!   (0, A + K·y, 0), so the figure walks in place as the web page's do.
//! - `--warm SECONDS`: frames drawn untimed at 60 Hz first, so the GPU
//!   reaches its clocks.
//! - `--frames N`: frames timed at 60 Hz.
//! - `--lights`: the scene's own lights instead of the default ones: a sun
//!   casting through its cascades, ambient light and a point light among
//!   the figures.
//! - `--lit FLOOR`: the figures lit by the world's lights, keeping FLOOR of
//!   their baked colour.
//! - `--caster`: the figures cast as their Gaussians or as an ellipsoid per
//!   joint (none by default).
//! - `--tint GROUP:RRGGBB`, `--tinted N`: every Nth figure, from the first,
//!   blinks its Gaussian group `GROUP` (its `_GROUP`) toward the sRGB
//!   colour `RRGGBB`, its weight set anew every frame (a blink a second).
//! - `--occlusion`: occlusion culling on: splats hidden behind the opaque
//!   depth are dropped before they are sorted.
//! - `--wall`: an opaque wall 3 m tall before the group's left half, a row
//!   in front of it.
//! - `--distance METRES`: the camera at least this far from the group's
//!   centre, for figures at crowd distance (a 1.8 m figure is about 60
//!   pixels tall 42 m away at 1080 rows).
//! - `--cpu-skinning`: a skinned mesh's vertices skinned on the CPU, as
//!   before #11006, instead of on the GPU (`RendererOptions::cpu_skinning`),
//!   for timing a mesh character against the splat bodies both ways. The
//!   GLB may be a skinned triangle mesh without splats, and its own clips
//!   may be its clip pack.
//!
//! - `--samples N`: the target's multisampling (1 by default).
//! - `--pixel N`, `--coverage C`: the figures on a pixel grid of N output
//!   pixels, a block drawn where the layer covers at least C of it.
//! - `--bias`, `--material`, `--wrap`, `--close`, `--close-bias`: a hybrid
//!   figure's lit appearance (`SplatAppearance`), as `hybrid_review` takes
//!   them.
//! - `--spacing METRES`: the distance between neighbouring figures (1.4 m
//!   by default, as the web page's).
//! - `--transparency T`: the figures see-through (`SplatAppearance`), 0 to
//!   1.
//! - `--morph`: every figure's morph target weights set anew every frame,
//!   each target's weight a sine of its own phase, for timing morph
//!   targets in the skinning pass (`docs/skeleton-poses.md#morph-targets`).
//! - `--color-sets N`: the figures draw the asset's colour sets 0 to N in
//!   turn (the base set alone by default).
//!
//! Writes `crowd.json`: per count, each timed pass's median GPU time (over
//! the last 120 frames; `world` spans the splats' passes, which run inside
//! it); the timed frames' throughput (wall
//! time per frame with CPU and GPU overlapping, the readback after the last
//! one included) and its frames a second; the median and 95th percentile
//! of a frame's CPU time (poses and recording); the splat readout and the
//! adapter. Writes `crowd-<N>.png` of each count's
//! last frame.

#[path = "../tests/support/mod.rs"]
mod support;

use std::time::Instant;

use asset_import::{import_animated_glb_asset, ImportContext, SourceUri};
use render_model::*;
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

/// The web page's spacing between figures, metres.
const SPACING: f64 = 1.4;
/// Seconds between neighbouring figures' clip phases, wrapped at
/// `PHASE_WRAP` (the web page's `i * 7 % 60`).
const PHASE_STEP: f64 = 7.0;
const PHASE_WRAP: f64 = 60.0;
const FRAME_RATE: f64 = 60.0;
const FOV_Y_DEGREES: f64 = 42.0;
const PITCH_DEGREES: f64 = 13.0;
/// The web page's look-at height and nearest distance, metres.
const TARGET_HEIGHT: f64 = 0.95;
const NEAREST: f64 = 3.3;

struct Arguments {
    glb: std::path::PathBuf,
    clip_pack: std::path::PathBuf,
    clip: String,
    fit: (String, f32, f32),
    out: std::path::PathBuf,
    counts: Vec<usize>,
    size: (u32, u32),
    warm: f64,
    frames: usize,
    lights: bool,
    lit: Option<f32>,
    caster: SplatShadowCaster,
    /// The group, its target, and every how many figures blink it.
    tint: Option<(u8, [f32; 3], usize)>,
    /// The camera's least distance from the group's centre.
    distance: f64,
    occlusion: bool,
    wall: bool,
    cpu_skinning: bool,
    samples: u32,
    pixel: u32,
    coverage: f32,
    bias: f32,
    material: bool,
    wrap: f32,
    close: [f32; 2],
    close_bias: f32,
    spacing: f64,
    transparency: f32,
    morph: bool,
    color_sets: u32,
}

fn arguments() -> Result<Arguments, String> {
    let (mut glb, mut clip_pack, mut clip, mut fit, mut out) = (None, None, None, None, None);
    let mut counts = vec![1, 8, 16, 32];
    let (mut size, mut warm, mut frames) = ((1920, 1080), 2.0, 240);
    let (mut lights, mut lit, mut caster) = (false, None, SplatShadowCaster::None);
    let mut least_distance = 0.0;
    let (mut occlusion, mut wall, mut cpu_skinning, mut morph) = (false, false, false, false);
    let (mut tint, mut tinted) = (None, 1);
    let (mut samples, mut pixel, mut coverage, mut bias) = (1, 0, 0.5, 0.0);
    let (mut material, mut wrap, mut close, mut close_bias) = (false, 0.0, [0.0; 2], 0.0);
    let mut spacing = SPACING;
    let mut transparency = 0.0;
    let mut color_sets = 0;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} takes a value"));
        match flag.as_str() {
            "--glb" => glb = Some(value()?.into()),
            "--clip-pack" => clip_pack = Some(value()?.into()),
            "--clip" => clip = Some(value()?),
            "--fit" => {
                let text = value()?;
                let (joint, numbers) = text.rsplit_once(':').ok_or("--fit is JOINT:K,A")?;
                let (k, a) = numbers.split_once(',').ok_or("--fit is JOINT:K,A")?;
                fit = Some((
                    joint.to_owned(),
                    k.parse().map_err(|_| "--fit K")?,
                    a.parse().map_err(|_| "--fit A")?,
                ));
            }
            "--out" => out = Some(value()?.into()),
            "--counts" => {
                counts = value()?
                    .split(',')
                    .map(|count| count.trim().parse::<usize>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| "--counts takes whole numbers")?;
            }
            "--size" => {
                let text = value()?;
                let (w, h) = text.split_once('x').ok_or("--size is WIDTHxHEIGHT")?;
                size = (
                    w.parse().map_err(|_| "--size width")?,
                    h.parse().map_err(|_| "--size height")?,
                );
            }
            "--warm" => warm = value()?.parse().map_err(|_| "--warm")?,
            "--frames" => frames = value()?.parse().map_err(|_| "--frames")?,
            "--lights" => lights = true,
            "--lit" => lit = Some(value()?.parse().map_err(|_| "--lit")?),
            "--caster" => {
                caster = match value()?.as_str() {
                    "splats" => SplatShadowCaster::Splats,
                    "ellipsoids" => SplatShadowCaster::Ellipsoids,
                    "none" => SplatShadowCaster::None,
                    _ => return Err("--caster is splats, ellipsoids or none".to_owned()),
                };
            }
            "--tint" => {
                let text = value()?;
                let parsed = || -> Option<(u8, [f32; 3])> {
                    let (group, colour) = text.split_once(':')?;
                    let bits = u32::from_str_radix(colour.trim_start_matches('#'), 16).ok()?;
                    Some((
                        group.parse().ok().filter(|group| *group > 0)?,
                        [16, 8, 0].map(|shift| ((bits >> shift) & 255) as f32 / 255.0),
                    ))
                };
                tint = Some(parsed().ok_or("--tint is GROUP:RRGGBB, GROUP 1 to 255")?);
            }
            "--tinted" => {
                tinted = value()?
                    .parse::<usize>()
                    .ok()
                    .filter(|every| *every > 0)
                    .ok_or("--tinted takes a whole number above 0")?;
            }
            "--occlusion" => occlusion = true,
            "--wall" => wall = true,
            "--cpu-skinning" => cpu_skinning = true,
            "--morph" => morph = true,
            "--samples" => samples = value()?.parse().map_err(|_| "--samples")?,
            "--pixel" => pixel = value()?.parse().map_err(|_| "--pixel")?,
            "--coverage" => coverage = value()?.parse().map_err(|_| "--coverage")?,
            "--bias" => bias = value()?.parse().map_err(|_| "--bias")?,
            "--material" => material = true,
            "--wrap" => wrap = value()?.parse().map_err(|_| "--wrap")?,
            "--close-bias" => close_bias = value()?.parse().map_err(|_| "--close-bias")?,
            "--spacing" => spacing = value()?.parse().map_err(|_| "--spacing")?,
            "--transparency" => {
                transparency = value()?.parse().map_err(|_| "--transparency")?;
            }
            "--color-sets" => {
                color_sets = value()?.parse().map_err(|_| "--color-sets")?;
            }
            "--close" => {
                let text = value()?;
                let (near, far) = text.split_once(',').ok_or("--close is NEAR,FAR")?;
                close = [
                    near.parse().map_err(|_| "--close NEAR")?,
                    far.parse().map_err(|_| "--close FAR")?,
                ];
            }
            "--distance" => {
                least_distance = value()?.parse().map_err(|_| "--distance takes metres")?;
            }
            other => return Err(format!("unknown flag {other}")),
        }
    }
    Ok(Arguments {
        glb: glb.ok_or("--glb PATH is required")?,
        clip_pack: clip_pack.ok_or("--clip-pack PATH is required")?,
        clip: clip.ok_or("--clip ID is required")?,
        fit: fit.ok_or("--fit JOINT:K,A is required")?,
        out: out.ok_or("--out DIR is required")?,
        counts,
        size,
        warm,
        frames,
        lights,
        lit,
        caster,
        tint: tint.map(|(group, target)| (group, target, tinted)),
        distance: least_distance,
        occlusion,
        wall,
        cpu_skinning,
        samples,
        pixel,
        coverage,
        bias,
        material,
        wrap,
        close,
        close_bias,
        spacing,
        transparency,
        morph,
        color_sets,
    })
}

fn read(path: &std::path::Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|error| {
        eprintln!(
            "splat_crowd: cannot read {}: {error} (character files are local, outside the repository)",
            path.display()
        );
        std::process::exit(2);
    })
}

fn admit(path: &std::path::Path, bytes: &[u8]) -> AnimatedMeshAsset {
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath(path.file_name().map_or("asset.glb".into(), |name| {
            name.to_string_lossy().into_owned()
        })),
        bytes,
        &ImportContext::default(),
    );
    imported
        .assets
        .unwrap_or_else(|| {
            eprintln!(
                "splat_crowd: {} is not admitted: {:?}",
                path.display(),
                imported.diagnostics
            );
            std::process::exit(1);
        })
        .animated_mesh
}

fn hex(hash: &str) -> &str {
    hash.trim_start_matches("sha256:")
}

fn percentile(sorted: &[f64], share: f64) -> f64 {
    sorted[((sorted.len() as f64 * share) as usize).min(sorted.len() - 1)]
}

/// The figure asset with the clip pack bound by joint names and fitted to
/// walk in place, and the pack's bytes.
fn figure(arguments: &Arguments) -> (AnimatedMeshAsset, Vec<u8>, String, Vec<u8>) {
    let bytes = read(&arguments.glb);
    let mut asset = admit(&arguments.glb, &bytes);
    let hash = asset.identity.clone().expect("identity");
    let pack_bytes = read(&arguments.clip_pack);
    let pack = admit(&arguments.clip_pack, &pack_bytes);
    let pack_hash = pack.identity.clone().expect("identity");
    let (joint, k, a) = arguments.fit.clone();
    asset.clip_packs.push(AnimationClipPack {
        asset: format!("animation-clip-pack/{}", hex(&pack_hash)),
        runtime_format: pack.runtime_format,
        identity: pack_hash.clone(),
        rig: pack.rig.clone().expect("the clip pack names its rig"),
        clips: pack.clips.clone(),
        provenance: AnimationClipPackProvenance {
            producer: "splat_crowd".to_owned(),
            source_identity: pack_hash.clone(),
            target_identity: hash.clone(),
            license: "local".to_owned(),
        },
        binding: AnimationClipPackBinding::JointNames,
        translation_fits: vec![AnimationClipTranslationFit {
            clip: arguments.clip.clone(),
            joint,
            scale: [0.0, k, 0.0],
            offset: [0.0, a, 0.0],
        }],
    });
    (asset, bytes, pack_hash, pack_bytes)
}

/// A sun casting through its cascades, ambient light and a warm point
/// light among the front row (`--lights`).
fn lights() -> Vec<RenderDiff> {
    vec![
        RenderDiff::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(60),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.96, 0.88],
                intensity: 3.0,
                enabled: true,
                direction: [-0.45, -0.75, -0.5],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(61),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.75, 0.82, 1.0],
                intensity: 0.45,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(62),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.45, 0.15],
                intensity: 4.0,
                enabled: true,
                position: [0.0, 1.2, 1.0],
                range: Some(4.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ]
}

fn main() {
    let arguments = arguments().unwrap_or_else(|error| {
        eprintln!("splat_crowd: {error}");
        std::process::exit(2);
    });
    std::fs::create_dir_all(&arguments.out).expect("create the output directory");
    let (asset, bytes, pack_hash, pack_bytes) = figure(&arguments);
    let targets = if arguments.morph {
        let glb = gltf::Gltf::from_slice(&bytes).expect("the figure is a GLB");
        animation_pose::morph_targets(&glb.document).0.len()
    } else {
        0
    };
    let (width, height) = arguments.size;
    let mut rows = Vec::new();
    for &count in &arguments.counts {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: !arguments.lights,
            shadows: arguments.lights,
            occlusion_culling: arguments.occlusion,
            cpu_skinning: arguments.cpu_skinning,
            ..RendererOptions::default()
        });
        harness.target = OffscreenTarget::new(&harness.gpu, width, height, arguments.samples);
        harness.resources.insert(
            &format!(
                "animated-mesh-resource/{}",
                hex(asset.identity.as_deref().expect("identity"))
            ),
            bytes.clone(),
        );
        harness.resources.insert(
            &format!("clip-pack-resource/{}", hex(&pack_hash)),
            pack_bytes.clone(),
        );
        let columns = (count as f64 * 1.5).sqrt().ceil() as usize;
        let rows_deep = count.div_ceil(columns);
        let mut ops = vec![
            RenderDiff::DefineMaterial {
                material: material("material/floor", [0.32, 0.33, 0.35, 1.0], None),
            },
            static_mesh(
                "mesh/floor",
                box_mesh([-30.0, -0.2, -40.0], [30.0, 0.0, 10.0], |_| 0),
                "material/floor",
            ),
            instance(1, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
            static_mesh(
                "mesh/wall",
                box_mesh([-30.0, 0.0, -0.1], [0.0, 3.0, 0.1], |_| 0),
                "material/floor",
            ),
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
        ];
        for index in 0..count {
            let (row, column) = (index / columns, index % columns);
            let x = (column as f64 - (columns - 1) as f64 / 2.0) * arguments.spacing;
            let z = -(row as f64) * arguments.spacing;
            let phase = (index as f64 * PHASE_STEP) % PHASE_WRAP;
            ops.push(RenderDiff::CreateAnimatedMeshInstance {
                handle: RenderHandle::new(100 + index as u64),
                parent: None,
                instance: AnimatedMeshInstanceDescriptor {
                    playback_fade: None,
                    inspection: AnimatedMeshInspection::default(),
                    splat: SplatAppearance {
                        lighting: if arguments.lit.is_some() {
                            SplatLighting::Lit
                        } else {
                            SplatLighting::Unlit
                        },
                        light_floor: arguments.lit.unwrap_or(0.0),
                        shadow_caster: arguments.caster,
                        pixel_grid: arguments.pixel,
                        pixel_coverage: arguments.coverage,
                        surface_bias: arguments.bias,
                        material: arguments.material,
                        diffuse_wrap: arguments.wrap,
                        close_near: arguments.close[0],
                        close_far: arguments.close[1],
                        close_bias: arguments.close_bias,
                        transparency: arguments.transparency,
                        ..SplatAppearance::default()
                    },
                    splat_groups: Vec::new(),
                    splat_color_set: index as u32 % (arguments.color_sets + 1),
                    instance_parameter: [0.0; 4],
                    asset: asset.asset.clone(),
                    transform: Transform {
                        translation: [x as f32, 0.0, z as f32],
                        ..Transform::IDENTITY
                    },
                    visible: true,
                    material_overrides: Vec::new(),
                    playback: Some(AnimatedMeshPlaybackCommand::Play {
                        clip: arguments.clip.clone(),
                        r#loop: AnimationLoopMode::Repeat,
                        speed: 1.0,
                        weight: 1.0,
                        restart: true,
                        fade_seconds: None,
                        start_offset_seconds: Some(phase),
                        start_normalized_time: 0.0,
                        start_paused: false,
                    }),
                    metadata: RenderMetadata {
                        source_entity: Some(100 + index as u64),
                        ..RenderMetadata::default()
                    },
                    layer: RenderLayer::Scene,
                    shadow_casting: Default::default(),
                },
            });
        }
        if arguments.wall {
            ops.push(instance(
                2,
                None,
                "mesh/wall",
                transform([0.0, 0.0, arguments.spacing as f32], 0.0, [1.0; 3]),
            ));
        }
        if arguments.lights {
            ops.extend(lights());
        }
        harness.apply(ops);
        // In front of the group (the figures face +z), far enough back to
        // fit its columns across and its rows behind.
        let aspect = f64::from(width) / f64::from(height);
        let distance = NEAREST.max(arguments.distance).max(
            columns as f64 * arguments.spacing
                / (2.0 * (FOV_Y_DEGREES / 2.0).to_radians().tan() * aspect)
                + rows_deep as f64 * arguments.spacing / 2.0,
        );
        let target = [
            0.0,
            TARGET_HEIGHT,
            -((rows_deep - 1) as f64) * arguments.spacing / 2.0,
        ];
        let pitch = PITCH_DEGREES.to_radians();
        let mut view = camera(
            [
                target[0],
                target[1] + distance * pitch.sin(),
                target[2] + distance * pitch.cos(),
            ],
            0.0,
            -PITCH_DEGREES,
        );
        view.projection = render_host_contracts::RendererCameraProjection::Perspective {
            fov_y_degrees: FOV_Y_DEGREES,
            near: 0.05,
            far: 200.0,
        };
        // The blinking figures' tints at `frame`: closed for a fifth of each
        // second, opening and closing over the next fifths.
        let blink = |frame: usize| -> Vec<RenderDiff> {
            let Some((group, target, every)) = arguments.tint else {
                return Vec::new();
            };
            let phase = (frame % FRAME_RATE as usize) as f32 / FRAME_RATE as f32;
            let weight = (1.0 - (phase * 5.0 - 1.0).abs()).clamp(0.0, 1.0);
            (0..count)
                .step_by(every)
                .map(|index| RenderDiff::SetSplatGroupTints {
                    handle: RenderHandle::new(100 + index as u64),
                    tints: if weight > 0.0 {
                        vec![SplatGroupTint {
                            group,
                            target,
                            weight,
                        }]
                    } else {
                        Vec::new()
                    },
                })
                .collect()
        };
        // Every figure's morph weights at `frame`: each target a sine of
        // its own phase.
        let morph = |frame: usize| -> Vec<RenderDiff> {
            if targets == 0 {
                return Vec::new();
            }
            let seconds = frame as f32 / FRAME_RATE as f32;
            (0..count)
                .map(|index| RenderDiff::SetAnimatedMeshPose {
                    handle: RenderHandle::new(100 + index as u64),
                    pose: AnimatedMeshPose {
                        morph_weights: (0..targets)
                            .map(|target| {
                                0.5 + 0.5 * (seconds * 3.0 + (target + index) as f32).sin()
                            })
                            .collect(),
                        ..AnimatedMeshPose::default()
                    },
                })
                .collect()
        };
        let warm = (arguments.warm * FRAME_RATE).round() as usize;
        let mut frame = 0usize;
        let mut cpu = Vec::with_capacity(arguments.frames);
        for _ in 0..warm {
            frame += 1;
            if arguments.tint.is_some() {
                harness.apply(blink(frame));
            }
            if targets > 0 {
                harness.apply(morph(frame));
            }
            harness.at(frame as f64 / FRAME_RATE);
            harness.renderer.render_offscreen(&view, &harness.target);
        }
        // Wait for the warm-up's frames before timing.
        let _ = harness.target.read_rgba(&harness.gpu);
        let timed_from = Instant::now();
        for _ in 0..arguments.frames {
            let started = Instant::now();
            frame += 1;
            if arguments.tint.is_some() {
                harness.apply(blink(frame));
            }
            if targets > 0 {
                harness.apply(morph(frame));
            }
            harness.at(frame as f64 / FRAME_RATE);
            harness.renderer.render_offscreen(&view, &harness.target);
            cpu.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        // The last frame's readback waits for the GPU: the loop's wall time
        // is the frames' throughput, CPU and GPU work overlapping as they do
        // in a running game.
        let rgba = harness.target.read_rgba(&harness.gpu);
        let throughput = timed_from.elapsed().as_secs_f64() * 1000.0 / arguments.frames as f64;
        let png = render_wgpu::encode_png(width, height, &rgba).expect("encode the capture");
        std::fs::write(arguments.out.join(format!("crowd-{count}.png")), png)
            .expect("write the capture");
        let readout = harness.renderer.gpu_readout();
        cpu.sort_by(f64::total_cmp);
        let timed: Vec<(String, f64)> = readout
            .passes
            .iter()
            .filter(|timing| timing.timed_frames > 0)
            .map(|timing| (timing.pass.to_string(), timing.median_gpu_ms))
            .collect();
        let passes: Vec<String> = timed
            .iter()
            .map(|(pass, ms)| format!("\"{pass}\": {ms:.4}"))
            .collect();
        let row = format!(
            "{{\"count\": {count}, \"gaussians\": {}, \"cards\": {}, \"surviving_gaussians\": {}, \"surviving_cards\": {}, \"runs\": {}, \"layer_bytes\": {}, \"size\": [{width}, {height}], \"passes\": {{{}}}, \"frame_ms\": {throughput:.4}, \"fps\": {:.1}, \"cpu_ms_p50\": {:.4}, \"cpu_ms_p95\": {:.4}, \"frames\": {}, \"distance\": {distance:.3}}}",
            readout.splats.gaussians,
            readout.splats.cards,
            readout.splats.surviving_gaussians,
            readout.splats.surviving_cards,
            readout.splats.runs,
            readout.splats.layer_bytes,
            passes.join(", "),
            1000.0 / throughput,
            percentile(&cpu, 0.5),
            percentile(&cpu, 0.95),
            cpu.len(),
        );
        println!("{row}");
        rows.push(row);
    }
    let gpu = Harness::new(RendererOptions::default())
        .gpu
        .adapter_summary();
    std::fs::write(
        arguments.out.join("crowd.json"),
        format!(
            "{{\"adapter\": {:?}, \"rows\": [\n{}\n]}}\n",
            format!("{gpu:?}"),
            rows.join(",\n")
        ),
    )
    .expect("write the readout");
}
