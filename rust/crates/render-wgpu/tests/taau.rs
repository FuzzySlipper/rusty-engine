//! The temporal upscale stage, TAAU (`upscale.rs`): `Antialiasing::Temporal`
//! jitters the primary views and gathers their frames into a history at
//! output resolution. Its edges come close to 4× MSAA's at native scale,
//! and closer to the native picture than bilinear at half scale; a still
//! view settles; a moved part and a deformed mesh leave no trail; rising
//! bubbles keep their rims and faint rain and sparks still show; a software
//! adapter
//! refuses it and draws without it; a tool's capture
//! between output frames leaves their history alone. `Antialiasing::Dlss` draws DLSS (`dlss.rs`) on
//! an RTX GPU in a build with it, and TAAU where it is refused. Software CI
//! runs the refusal and draw smoke tests; visual sequences are ignored there
//! and run explicitly on a GPU. `WGPU_ADAPTER_NAME` selects the adapter using
//! wgpu's standard test environment variable.

mod support;

use std::path::PathBuf;

use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_presentation::{
    ParticleAnchor, ParticleBlendMode, ParticleColorKey, ParticleEmitterDescriptor,
    ParticleEmitterHandle, ParticleProjectionOp, ParticleScalarKey, ParticleSizeMode,
    ParticleSpriteRef, ParticleVisual, PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_wgpu::{
    FrameResolution, FrameStats, OffscreenTarget, OverlayShown, RendererOptions, SettingRefusal,
    UpscaleMethod,
};
use support::*;

const MATERIAL: &str = "material/taau-plaster";
const CRATE: &str = "static-mesh/taau-crate";
const FLOOR: &str = "static-mesh/taau-floor";
/// The crate the ghosting test moves.
const MOVED: u64 = 102;

fn scene() -> Harness {
    let mut harness = Harness::new(RendererOptions::default());
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material(MATERIAL, [0.8, 0.75, 0.7, 1.0], None),
        },
        static_mesh(
            FLOOR,
            box_mesh([-8.0, -0.2, -8.0], [8.0, 0.0, 8.0], |_| 0),
            MATERIAL,
        ),
        static_mesh(
            CRATE,
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            MATERIAL,
        ),
        instance(10, None, FLOOR, transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.05, 0.1, 0.3, 1.0],
        }),
    ];
    for index in 0..6_u64 {
        ops.push(instance(
            100 + index,
            None,
            CRATE,
            transform(
                [index as f32 * 1.6 - 4.0, 0.0, -2.0 - (index % 2) as f32],
                (index * 25) as f32 + 10.0,
                [1.0; 3],
            ),
        ));
    }
    harness.apply(ops);
    harness
}

fn view() -> RendererCompositionCamera {
    camera([0.0, 2.0, 5.0], 0.0, -15.0)
}

/// Draw with `antialiasing` at `render_scale` on a target sized as a host
/// sizes it, `frames` times: the last frame.
fn settle(
    harness: &mut Harness,
    antialiasing: Antialiasing,
    render_scale: f32,
    frames: usize,
) -> (FrameStats, Vec<u8>) {
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                antialiasing,
                render_scale,
                ..RendererSettingsDescriptor::DEFAULT
            },
        },
    )]);
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
    let mut last = harness.render(&view());
    for _ in 1..frames {
        last = harness.render(&view());
    }
    last
}

/// Mean absolute difference per channel over the pixels where `reference`
/// has an edge (a neighbour differs by more than 24 levels): where
/// anti-aliasing shows.
fn edge_difference(reference: &[u8], picture: &[u8]) -> f64 {
    let at =
        |rgba: &[u8], x: u32, y: u32, c: usize| f64::from(rgba[((y * WIDTH + x) * 4) as usize + c]);
    let (mut sum, mut count) = (0.0, 0usize);
    for y in 1..HEIGHT - 1 {
        for x in 1..WIDTH - 1 {
            let edge = (0..3).any(|c| {
                (at(reference, x + 1, y, c) - at(reference, x, y, c)).abs() > 24.0
                    || (at(reference, x, y + 1, c) - at(reference, x, y, c)).abs() > 24.0
            });
            if edge {
                for c in 0..3 {
                    sum += (at(reference, x, y, c) - at(picture, x, y, c)).abs();
                }
                count += 3;
            }
        }
    }
    assert!(count > 300, "the scene has edges: {count}");
    sum / count as f64
}

#[test]
#[ignore = "hardware-only visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn native_taa_smooths_edges_toward_msaa_and_settles() {
    let mut harness = scene();
    require_hardware_adapter(&harness.gpu, "native TAA edge quality and settling");
    let (_, msaa) = settle(&mut harness, Antialiasing::Msaa4, 1.0, 2);
    let (_, aliased) = settle(&mut harness, Antialiasing::Off, 1.0, 2);
    let (stats, taa) = settle(&mut harness, Antialiasing::Temporal, 1.0, 40);
    assert_eq!(stats.upscale, Some(UpscaleMethod::Taau));
    assert_eq!(harness.renderer.samples(), 1, "TAA in MSAA's place");
    let motion = stats.motion.expect("the stage draws motion");
    assert!(motion.jitter_phase.is_some() && !motion.history_reset);
    let (off, temporal) = (
        edge_difference(&msaa, &aliased),
        edge_difference(&msaa, &taa),
    );
    assert!(
        temporal < off * 0.75,
        "TAA's edges ({temporal:.2}) nearer 4x MSAA's than none ({off:.2})"
    );
    // A still view settles: the next frame barely differs.
    let (_, next) = harness.render(&view());
    let shimmer = mean_byte_difference(&taa, &next);
    assert!(shimmer < 0.75, "a still view settles: {shimmer:.3}");
}

#[test]
#[ignore = "hardware-only visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn half_scale_taau_is_nearer_the_native_picture_than_bilinear() {
    let mut harness = scene();
    require_hardware_adapter(&harness.gpu, "half-scale TAAU image quality");
    let (_, native) = settle(&mut harness, Antialiasing::Msaa4, 1.0, 2);
    let (_, bilinear) = settle(&mut harness, Antialiasing::Msaa4, 0.5, 2);
    let (stats, taau) = settle(&mut harness, Antialiasing::Temporal, 0.5, 64);
    assert_eq!(stats.upscale, Some(UpscaleMethod::Taau));
    assert_eq!(
        stats.resolution,
        FrameResolution {
            render: (WIDTH / 2, HEIGHT / 2),
            output: (WIDTH, HEIGHT),
        }
    );
    let readout = harness.renderer.gpu_readout();
    assert_eq!(readout.upscale.method, Some(UpscaleMethod::Taau));
    assert_eq!(readout.upscale.resolution, stats.resolution);
    let (spatial, temporal) = (
        edge_difference(&native, &bilinear),
        edge_difference(&native, &taau),
    );
    assert!(
        temporal < spatial * 0.85,
        "TAAU's edges ({temporal:.2}) nearer native than bilinear's ({spatial:.2})"
    );
}

/// Bubbles rising toward an eye that sees the floor alone behind them, drawn with `antialiasing` at
/// `render_scale` for a second: the last frame.
fn bubbles(antialiasing: Antialiasing, render_scale: f32) -> (Harness, Vec<u8>) {
    const SIDE: u32 = 32;
    let mut harness = scene();
    let mut rim = Vec::new();
    for at in 0..SIDE * SIDE {
        let [x, y] = [at % SIDE, at / SIDE].map(|v| (v as f32 + 0.5) / SIDE as f32 * 2.0 - 1.0);
        let on_rim = 1.0 - ((x.hypot(y) - 0.8) / 0.15).powi(2);
        rim.extend([255, 255, 255, (on_rim.max(0.0) * 255.0) as u8]);
    }
    let (texture, identity) =
        (harness.resources).define_texture("texture/rim", SIDE, SIDE, &rim, TextureFilter::Linear);
    harness.apply(vec![texture]);
    let still = |value| vec![ParticleScalarKey { age: 0.0, value }];
    let issues = harness.apply_presentation(PresentationFrameDiff::from_ops(vec![
        PresentationOp::Particle {
            meta: PresentationOpMeta::new(0),
            op: ParticleProjectionOp::Create {
                handle: ParticleEmitterHandle::new(1),
                descriptor: ParticleEmitterDescriptor {
                    anchor: ParticleAnchor::World {
                        position: [0.0, 0.1, 4.0],
                    },
                    visual: ParticleVisual::Billboard {
                        sprite: ParticleSpriteRef {
                            asset: "texture/rim".to_owned(),
                            identity,
                            frame_count: 1,
                        },
                    },
                    size_mode: ParticleSizeMode::World,
                    blend: ParticleBlendMode::Alpha,
                    softness_metres: 0.0,
                    rate_per_second: 0.0,
                    burst_count: 24,
                    lifetime_seconds: [9.0, 9.0],
                    velocity_min: [-1.5, 0.3, -1.0],
                    velocity_max: [1.5, 0.9, 1.0],
                    acceleration: [0.0; 3],
                    size_curve: still(0.4),
                    color_curve: vec![ParticleColorKey {
                        age: 0.0,
                        color: [0.0, 0.0, 0.0, 1.0],
                    }],
                    flipbook_frames_per_second: 0.0,
                    seed: 5,
                    max_particles: 64,
                    visible: true,
                    collision: None,
                    backdrop: false,
                    motion: Default::default(),
                    lit: false,
                },
            },
        },
    ]));
    assert!(issues.is_empty(), "{issues:?}");
    let down = camera([0.0, 4.0, 6.0], 0.0, -55.0);
    let mut picture = settle(&mut harness, antialiasing, render_scale, 1).1;
    for _ in 0..60 {
        harness.renderer.advance_effects(1.0 / 60.0, NO_ENTITIES);
        picture = harness.render(&down).1;
    }
    (harness, picture)
}

#[test]
#[ignore = "hardware-only visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn rising_bubbles_keep_their_rims() {
    let (harness, native) = bubbles(Antialiasing::Msaa4, 1.0);
    require_hardware_adapter(&harness.gpu, "TAAU blended particles");
    let (_, bilinear) = bubbles(Antialiasing::Msaa4, 0.67);
    let (_, taau) = bubbles(Antialiasing::Temporal, 0.67);
    let (spatial, temporal) = (
        edge_difference(&native, &bilinear),
        edge_difference(&native, &taau),
    );
    assert!(
        temporal < spatial * 1.05,
        "TAAU's rims ({temporal:.2}) no fainter than bilinear's ({spatial:.2})"
    );
}

/// Where DLSS draws (an RTX GPU in a build with it).
#[cfg(feature = "dlss")]
#[test]
#[ignore = "RTX-only visual sequence; build with render-wgpu/dlss and select the RTX adapter with WGPU_ADAPTER_NAME"]
fn dlss_quality_is_nearer_the_native_picture_than_bilinear() {
    let mut harness = scene();
    require_hardware_adapter(&harness.gpu, "DLSS image quality");
    let (_, native) = settle(&mut harness, Antialiasing::Msaa4, 1.0, 2);
    let (_, bilinear) = settle(&mut harness, Antialiasing::Msaa4, 0.67, 2);
    let (stats, dlss) = settle(&mut harness, Antialiasing::Dlss, 0.67, 64);
    assert_eq!(
        stats.upscale,
        Some(UpscaleMethod::Dlss),
        "the RTX DLSS path drew"
    );
    let (spatial, temporal) = (
        edge_difference(&native, &bilinear),
        edge_difference(&native, &dlss),
    );
    assert!(
        temporal < spatial * 0.85,
        "DLSS's edges ({temporal:.2}) nearer native than bilinear's ({spatial:.2})"
    );
    // A still view settles: the next frame barely differs.
    let (_, next) = harness.render(&view());
    let shimmer = mean_byte_difference(&dlss, &next);
    assert!(shimmer < 0.75, "a still view settles: {shimmer:.3}");
}

#[test]
#[ignore = "hardware-only visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn a_moved_part_leaves_no_trail() {
    let mut harness = scene();
    require_hardware_adapter(&harness.gpu, "TAAU moved-part history");
    settle(&mut harness, Antialiasing::Temporal, 0.67, 32);
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(MOVED),
        transform: Some(transform([-0.8, 0.0, -2.0], 35.0, [1.0; 3])),
        material: None,
        visible: Some(false),
        metadata: None,
    }]);
    // The crate is gone: two frames later its pixels show what lies behind.
    harness.render(&view());
    let (_, after) = harness.render(&view());
    let mut fresh = scene();
    fresh.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(MOVED),
        transform: None,
        material: None,
        visible: Some(false),
        metadata: None,
    }]);
    let (_, without) = settle(&mut fresh, Antialiasing::Temporal, 0.67, 32);
    let trail = mean_byte_difference(&after, &without);
    assert!(trail < 2.0, "a hidden crate's trail: {trail:.3}");
}

/// A hole shot in a wall shows what lies behind it at once: those pixels had
/// the wall in the frame before, and none of its red stays, though the colour
/// box about the stripes now seen would let much of it.
#[test]
#[ignore = "hardware-only visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn a_hole_shows_nothing_of_the_wall_that_was_there() {
    const DIMS: [u32; 3] = [32, 24, 2];
    // A metre square in the middle of a wall of 4 m by 3.
    const HOLE: VolumeBox = VolumeBox {
        min: [12, 8, 0],
        max: [20, 16, 2],
    };
    let inside = |cell: [u32; 3]| (0..2).all(|a| (HOLE.min[a]..HOLE.max[a]).contains(&cell[a]));
    let drawn = |shot_at: Option<usize>| {
        let mut harness = Harness::new(RendererOptions::default());
        require_hardware_adapter(&harness.gpu, "TAAU history in a new hole");
        let mut ops = vec![
            RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
                color: [0.02, 0.03, 0.4, 1.0],
            }),
            RenderDiff::DefineMaterial {
                material: material("material/taau-stripe", [0.9, 0.9, 0.2, 1.0], None),
            },
            RenderDiff::DefineMaterial {
                material: material(VOLUME_MATERIAL, [0.9, 0.1, 0.1, 1.0], None),
            },
            static_mesh(
                "static-mesh/taau-stripe",
                box_mesh([-0.05, -4.0, -0.1], [0.05, 4.0, 0.1], |_| 0),
                "material/taau-stripe",
            ),
            volume("volume/wall", DIMS, |cell| {
                shot_at.is_some() || !inside(cell)
            }),
            volume_instance(1, "volume/wall", [-2.0, -1.5, -4.0], None),
        ];
        for stripe in 0..80_u64 {
            let x = stripe as f32 * 0.2 - 8.0;
            ops.push(instance(
                100 + stripe,
                None,
                "static-mesh/taau-stripe",
                transform([x, 0.0, -9.0], 0.0, [1.0; 3]),
            ));
        }
        ops.push(RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Temporal,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            },
        ));
        harness.apply(ops);
        harness.target =
            OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, harness.renderer.samples());
        let mut last = Vec::new();
        for frame in 0..33 {
            if shot_at == Some(frame) {
                let cells = (HOLE.max[0] - HOLE.min[0]) * (HOLE.max[1] - HOLE.min[1]) * DIMS[2];
                harness.apply(vec![RenderDiff::UpdateVoxelVolume {
                    volume: "volume/wall".to_owned(),
                    edit: VolumeEdit {
                        occupied: Some(VolumeBox {
                            min: [0; 3],
                            max: DIMS,
                        }),
                        patches: vec![VolumePatch {
                            region: HOLE,
                            cells: vec![0; cells as usize],
                        }],
                        palette: Vec::new(),
                        materials: Vec::new(),
                    },
                }]);
            }
            last = harness.render(&camera([0.0; 3], 0.0, 0.0)).1;
        }
        last
    };
    let (always, shot) = (drawn(None), drawn(Some(32)));
    keep("taau-hole-always", &always);
    keep("taau-hole-shot", &shot);
    // Clear of the hole's rim, about 39 pixels across.
    const REACH: u32 = 14;
    let red = |rgba: &[u8]| {
        let mut sum = 0;
        for y in HEIGHT / 2 - REACH..HEIGHT / 2 + REACH {
            for x in WIDTH / 2 - REACH..WIDTH / 2 + REACH {
                let [r, g, _] = rgb(rgba, (x, y));
                sum += (r - g).max(0);
            }
        }
        f64::from(sum) / f64::from(4 * REACH * REACH)
    };
    let (settled, first) = (red(&always), red(&shot));
    assert!(
        first < settled + 2.0,
        "the wall's red over what the hole shows: {first:.1}, {settled:.1} without the wall"
    );
}

#[test]
fn a_software_adapter_refuses_the_temporal_stage_and_still_draws() {
    let mut harness = scene();
    let (stats, picture) = settle(&mut harness, Antialiasing::Temporal, 0.5, 2);
    let readout = harness.renderer.settings_readout();
    assert_eq!(readout.requested.antialiasing, Antialiasing::Temporal);
    assert!(picture.chunks(4).any(|p| p[0] > 100), "the crates drew");
    if harness.gpu.is_software() {
        assert_eq!(readout.antialiasing, Some(SettingRefusal::SoftwareAdapter));
        assert_eq!(readout.effective.antialiasing, Antialiasing::Off);
        assert_eq!(stats.upscale, Some(UpscaleMethod::Bilinear));
        assert_eq!(stats.motion, None, "no jitter or motion without the stage");
    } else {
        assert_eq!(readout.antialiasing, None);
        assert_eq!(readout.effective.antialiasing, Antialiasing::Temporal);
        assert_eq!(stats.upscale, Some(UpscaleMethod::Taau));
    }
}

#[test]
fn dlss_is_refused_with_its_reason_where_it_cannot_draw() {
    let mut harness = scene();
    let (stats, picture) = settle(&mut harness, Antialiasing::Dlss, 0.67, 2);
    let readout = harness.renderer.settings_readout();
    let refused = harness.renderer.gpu_readout().dlss;
    assert_eq!(readout.requested.antialiasing, Antialiasing::Dlss);
    assert!(picture.chunks(4).any(|p| p[0] > 100), "the crates drew");
    if harness.gpu.is_software() {
        // TAAU refuses too: bilinear at the render scale.
        assert_eq!(readout.antialiasing, Some(SettingRefusal::SoftwareAdapter));
        assert_eq!(readout.effective.antialiasing, Antialiasing::Off);
        assert_eq!(stats.upscale, Some(UpscaleMethod::Bilinear));
    } else if cfg!(feature = "dlss") && stats.upscale == Some(UpscaleMethod::Dlss) {
        assert_eq!(readout.antialiasing, None);
        assert_eq!(readout.effective.antialiasing, Antialiasing::Dlss);
        assert_eq!(refused, None);
    } else {
        let refusal = readout.antialiasing.expect("DLSS refused");
        if cfg!(feature = "dlss") {
            assert!(matches!(
                refusal,
                SettingRefusal::UnsupportedAdapter | SettingRefusal::InitializationFailed
            ));
        } else {
            assert_eq!(refusal, SettingRefusal::NotBuilt);
        }
        assert_eq!(readout.effective.antialiasing, Antialiasing::Temporal);
        assert_eq!(stats.upscale, Some(UpscaleMethod::Taau));
        let refused = refused.expect("the refusal's detail");
        assert_eq!(refused.refusal, refusal);
        assert!(!refused.detail.is_empty());
    }
}

/// The joint attachment fixture's body, admitted as the runtime admits it.
fn admit_body(harness: &mut Harness) -> AnimatedMeshAsset {
    let path = "csharp-joint-attachments/content/body.glb";
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures");
    let bytes = std::fs::read(root.join(path)).expect("the fixture body");
    let imported = open_glb(&bytes);
    let hash = imported.identity.clone().expect("hash");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    imported
}

/// The body running along x at `speed` metres a second, at Engine time
/// `time`.
fn place_runner(harness: &mut Harness, time: f64, speed: f32) {
    harness.at(time);
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(RUNNER),
        transform: Some(Transform {
            translation: [-1.5 + speed * time as f32, 0.0, 0.0],
            rotation: [
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
            ],
            scale: [1.0; 3],
        }),
        material: None,
        visible: None,
        metadata: None,
    }]);
}

const RUNNER: u64 = 500;

/// Beside the runner's path, framing the whole body.
fn runner_view() -> RendererCompositionCamera {
    camera([0.0, 1.0, 5.0], 0.0, -2.0)
}

#[test]
#[ignore = "hardware-only animated visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn a_running_skinned_character_leaves_no_trail() {
    let (_, difference) = runner_against_a_fresh_frame(Antialiasing::Temporal);
    assert!(
        difference < 3.0,
        "the runner against a fresh frame: {difference:.3}"
    );
}

/// Where DLSS draws (an RTX GPU in a build with it).
#[cfg(feature = "dlss")]
#[test]
#[ignore = "RTX-only animated visual sequence; build with render-wgpu/dlss and select the RTX adapter with WGPU_ADAPTER_NAME"]
fn a_running_skinned_character_leaves_no_trail_under_dlss() {
    let (stage, difference) = runner_against_a_fresh_frame(Antialiasing::Dlss);
    assert_eq!(stage, Some(UpscaleMethod::Dlss), "the RTX DLSS path drew");
    assert!(
        difference < 3.0,
        "the runner against a fresh frame: {difference:.3}"
    );
}

/// The body running for 48 frames at render scale 0.67 under
/// `antialiasing`: the stage that drew the last frame, and its mean
/// difference from the same moment drawn afresh with 4x MSAA. Hardware-only.
fn runner_against_a_fresh_frame(antialiasing: Antialiasing) -> (Option<UpscaleMethod>, f64) {
    let mut harness = scene();
    require_hardware_adapter(&harness.gpu, "animated TAAU/DLSS history");
    let body = admit_body(&mut harness);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: body.clone(),
        },
        RenderDiff::CreateAnimatedMeshInstance {
            handle: RenderHandle::new(RUNNER),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                splat: Default::default(),
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                inspection: AnimatedMeshInspection::default(),
                asset: body.asset.clone(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        },
    ]);
    harness.play(
        RUNNER,
        AnimatedMeshPlaybackCommand::Play {
            clip: "run".to_owned(),
            r#loop: AnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart: true,
            fade_seconds: None,
            start_offset_seconds: None,
            start_normalized_time: 0.0,
            start_paused: false,
        },
    );
    const STEP: f64 = 1.0 / 60.0;
    const SPEED: f32 = 1.5;
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                antialiasing,
                render_scale: 0.67,
                ..RendererSettingsDescriptor::DEFAULT
            },
        },
    )]);
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, harness.renderer.samples());
    let view = runner_view();
    let (mut stage, mut last) = (None, Vec::new());
    for frame in 1..=48 {
        place_runner(&mut harness, f64::from(frame) * STEP, SPEED);
        let (stats, picture) = harness.render(&view);
        (stage, last) = (stats.upscale, picture);
    }
    let reference = fresh_msaa_frame(&harness, &view);
    (stage, mean_byte_difference(&last, &reference))
}

/// The harness's world at this moment drawn afresh, with 4x MSAA and no
/// history.
fn fresh_msaa_frame(harness: &Harness, view: &RendererCompositionCamera) -> Vec<u8> {
    let mut renderer = render_wgpu::Renderer::new(&harness.gpu, RendererOptions::default());
    let issues = renderer.apply(&harness.world.snapshot().frame, &harness.resources);
    assert!(issues.is_empty(), "{issues:?}");
    let msaa = RenderFrameDiff {
        ops: vec![RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor::DEFAULT,
            },
        )],
    };
    assert!(renderer.apply(&msaa, &harness.resources).is_empty());
    let target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, 4);
    renderer.render_offscreen(view, &target);
    target.read_rgba(&harness.gpu)
}

/// A splat figure: a slab of small Gaussians 0.6 m wide and 1.6 m tall,
/// standing on the floor, striped so a trail would show.
fn splat_figure(harness: &mut Harness) -> AnimatedMeshAsset {
    use support::splat_glb::{splat_glb, Gaussian};
    let mut gaussians = Vec::new();
    for row in 0..54 {
        for column in 0..20 {
            let (x, y) = (column as f32 * 0.03 - 0.3, row as f32 * 0.03 + 0.05);
            let stripe = (row / 6) % 2 == 0;
            let color = if stripe {
                [220, 180, 40, 230]
            } else {
                [40, 60, 200, 230]
            };
            gaussians.push(Gaussian::round([x, y, 0.0], 0.022, color));
        }
    }
    let bytes = splat_glb(&gaussians, [0.0; 3]);
    let imported = open_glb(&bytes);
    let hash = imported.identity.clone().expect("hash");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    imported
}

/// A splat figure walking across the view at 1.5 m/s for 48 frames at
/// render scale 0.67 under TAAU leaves no trail: where it covers a pixel
/// its Gaussians' motion carries the history with it, and at its soft edge
/// the reactive mask keeps none. Measured against the same figure standing
/// still where it ends, settled under TAAU, so the stage's own edges (at
/// 0.67 against 4x MSAA) count alike: pixels more than 32 levels from a
/// fresh 4x MSAA frame, and the mean difference.
#[test]
#[ignore = "hardware-only animated visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn a_walking_splat_figure_leaves_no_trail() {
    let (walking_mean, walking) = splat_figure_against_a_fresh_frame(1.5);
    let (still_mean, still) = splat_figure_against_a_fresh_frame(0.0);
    eprintln!(
        "splat figure under TAAU: walking mean {walking_mean:.3}, {walking} pixels; \
         still mean {still_mean:.3}, {still} pixels"
    );
    assert!(
        walking_mean < still_mean + 0.2,
        "the walking figure against a fresh frame: {walking_mean:.3} (still {still_mean:.3})"
    );
    assert!(
        walking < still + 100,
        "the walking figure's trail: {walking} pixels (still {still})"
    );
}

/// The splat figure under TAAU at render scale 0.67 for 48 frames at
/// 60 Hz, walking at `speed` to stand at x = −0.3 on the last: its mean
/// difference from the same moment drawn afresh with 4x MSAA and the
/// pixels more than 32 levels off. Hardware-only.
fn splat_figure_against_a_fresh_frame(speed: f32) -> (f64, usize) {
    const FIGURE: u64 = 600;
    const STEP: f64 = 1.0 / 60.0;
    const FRAMES: u32 = 48;
    let mut harness = scene();
    require_hardware_adapter(&harness.gpu, "splat TAAU history");
    let figure = splat_figure(&mut harness);
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: figure.clone(),
        },
        RenderDiff::CreateAnimatedMeshInstance {
            handle: RenderHandle::new(FIGURE),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                splat: Default::default(),
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                inspection: AnimatedMeshInspection::default(),
                asset: figure.asset.clone(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        },
        RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                antialiasing: Antialiasing::Temporal,
                render_scale: 0.67,
                ..RendererSettingsDescriptor::DEFAULT
            },
        }),
    ]);
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, harness.renderer.samples());
    let view = runner_view();
    let end = (f64::from(FRAMES) * STEP) as f32;
    let mut last = Vec::new();
    for frame in 1..=FRAMES {
        let time = f64::from(frame) * STEP;
        harness.at(time);
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(FIGURE),
            transform: Some(transform(
                [-0.3 + speed * (time as f32 - end), 0.0, 0.0],
                0.0,
                [1.0; 3],
            )),
            material: None,
            visible: None,
            metadata: None,
        }]);
        last = harness.render(&view).1;
    }
    let reference = fresh_msaa_frame(&harness, &view);
    let off = last
        .as_chunks::<4>()
        .0
        .iter()
        .zip(reference.as_chunks::<4>().0.iter())
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 32))
        .count();
    (mean_byte_difference(&last, &reference), off)
}

#[test]
#[ignore = "hardware-only animated visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn a_flapping_deformed_mesh_leaves_no_trail() {
    let (_, trail) = flag_trail(Antialiasing::Temporal);
    assert!(
        trail < FLAG_TRAIL,
        "the flapping flag's trail: {trail} pixels"
    );
}

/// Where DLSS draws (an RTX GPU in a build with it).
#[cfg(feature = "dlss")]
#[test]
#[ignore = "RTX-only animated visual sequence; build with render-wgpu/dlss and select the RTX adapter with WGPU_ADAPTER_NAME"]
fn a_flapping_deformed_mesh_leaves_no_trail_under_dlss() {
    let (stage, trail) = flag_trail(Antialiasing::Dlss);
    assert_eq!(stage, Some(UpscaleMethod::Dlss), "the RTX DLSS path drew");
    assert!(
        trail < FLAG_TRAIL,
        "the flapping flag's trail: {trail} pixels"
    );
}

const FLAG: u64 = 300;
const FLAG_MESH: &str = "static-mesh/taau-flag";
const FLAG_MATERIAL: &str = "material/taau-flag";
/// Pixels the flapping flag may get wrong beyond the still flag's. Without
/// the deformed mesh's motion TAAU on RADV gets 222 more wrong (the flag's
/// shape a frame or more behind), with it 44.
const FLAG_TRAIL: usize = 100;

/// A 3 m × 1.2 m sheet of 24 × 12 quads before the crates, its hoist at the
/// left still and its fly rippling up and down and toward the camera (by
/// `flapping`), as a soft body's surface is drawn: its payload at `seconds`.
fn flag_at(seconds: f64, flapping: f32) -> MeshPayloadDescriptor {
    const COLUMNS: u32 = 24;
    const ROWS: u32 = 12;
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    for row in 0..=ROWS {
        for column in 0..=COLUMNS {
            let (u, v) = (column as f32 / COLUMNS as f32, row as f32 / ROWS as f32);
            let phase = std::f32::consts::TAU * (u * 1.5 - flapping * seconds as f32);
            positions.extend_from_slice(&[
                -1.5 + 3.0 * u,
                0.6 + 1.2 * v + 0.3 * u * phase.sin(),
                -1.0 + 0.2 * u * phase.cos(),
            ]);
            normals.extend_from_slice(&[0.0, 0.0, 1.0]);
            uvs.extend_from_slice(&[u, v]);
        }
    }
    let at = |column: u32, row: u32| row * (COLUMNS + 1) + column;
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            let (a, b, c, d) = (
                at(column, row),
                at(column + 1, row),
                at(column + 1, row + 1),
                at(column, row + 1),
            );
            indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    let count = indices.len() as u32;
    payload(positions, normals, uvs, indices, &[(0, count)])
}

/// How many more pixels the flag flapping at 1.2 Hz gets wrong than the
/// flag held still, each drawn for 48 frames at render scale 0.67 under
/// `antialiasing` with its payload replaced every frame and compared with
/// the same moment drawn afresh with 4x MSAA; and the stage that drew.
/// Hardware-only.
fn flag_trail(antialiasing: Antialiasing) -> (Option<UpscaleMethod>, usize) {
    let (stage, flapping) = flag_against_a_fresh_frame(antialiasing, 1.2);
    let (_, still) = flag_against_a_fresh_frame(antialiasing, 0.0);
    eprintln!(
        "{antialiasing:?} flag pixels off by more than 48: {flapping} flapping, {still} still"
    );
    (stage, flapping.saturating_sub(still))
}

/// The flag drawn for 48 frames, its payload replaced every frame: the
/// stage that drew the last frame, and how many of its pixels are off by
/// more than 48 levels from the same moment drawn afresh with 4x MSAA.
fn flag_against_a_fresh_frame(
    antialiasing: Antialiasing,
    flapping: f32,
) -> (Option<UpscaleMethod>, usize) {
    const STEP: f64 = 1.0 / 60.0;
    let mut harness = scene();
    require_hardware_adapter(&harness.gpu, "deformed mesh TAAU/DLSS history");
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material(FLAG_MATERIAL, [0.85, 0.15, 0.1, 1.0], None),
        },
        static_mesh(FLAG_MESH, flag_at(0.0, flapping), FLAG_MATERIAL),
        instance(FLAG, None, FLAG_MESH, Transform::IDENTITY),
        RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                antialiasing,
                render_scale: 0.67,
                ..RendererSettingsDescriptor::DEFAULT
            },
        }),
    ]);
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, harness.renderer.samples());
    let (mut stage, mut last) = (None, Vec::new());
    for frame in 1..=48 {
        harness.apply(vec![RenderDiff::ReplaceMeshPayload {
            handle: RenderHandle::new(FLAG),
            payload: flag_at(f64::from(frame) * STEP, flapping),
        }]);
        let (stats, picture) = harness.render(&view());
        (stage, last) = (stats.upscale, picture);
    }
    let reference = fresh_msaa_frame(&harness, &view());
    let wrong = last
        .as_chunks::<4>()
        .0
        .iter()
        .zip(reference.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|channel| a[channel].abs_diff(b[channel]) > 48))
        .count();
    (stage, wrong)
}

/// The viewmodel cube in the lower right corner.
const VIEWMODEL_CUBE: u64 = 601;

/// A still crate before a striped wall sliding across the view, and a
/// viewmodel cube in the lower right corner, `shown` or not and sliding the
/// other way if `moving`, drawn under `antialiasing` at render scale 0.67 for
/// `frames` frames: the harness, the stage that drew the last frame, and the
/// last frame.
fn crate_before_a_sliding_wall(
    antialiasing: Antialiasing,
    shown: bool,
    moving: bool,
    frames: u32,
) -> (Harness, Option<UpscaleMethod>, Vec<u8>) {
    const WALL: u64 = 700;
    let viewmodel_at = |frame: u32| {
        let x = if moving {
            0.35 - frame as f32 * 0.01
        } else {
            0.35
        };
        transform([x, -0.3, -1.0], 30.0, [0.15; 3])
    };
    let mut harness = scene();
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/taau-stripe", [0.95, 0.9, 0.2, 1.0], None),
        },
        static_mesh(
            "static-mesh/taau-stripe",
            box_mesh([-0.1, 0.0, -0.1], [0.1, 4.0, 0.1], |_| 0),
            "material/taau-stripe",
        ),
        group(WALL, None, transform([0.0, 0.0, -6.0], 0.0, [1.0; 3])),
        instance(
            600,
            None,
            CRATE,
            transform([-0.6, 1.0, 1.5], 20.0, [1.0; 3]),
        ),
        RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(VIEWMODEL_CUBE),
            parent: None,
            instance: StaticMeshInstanceDescriptor {
                asset: CRATE.to_owned(),
                transform: viewmodel_at(0),
                visible: shown,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Viewmodel,
                shadow_casting: Default::default(),
            },
        },
        RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                antialiasing,
                render_scale: 0.67,
                ..RendererSettingsDescriptor::DEFAULT
            },
        }),
    ];
    for stripe in 0..24_u64 {
        ops.push(instance(
            610 + stripe,
            Some(WALL),
            "static-mesh/taau-stripe",
            transform([stripe as f32 * 0.5 - 6.0, 0.0, 0.0], 0.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, harness.renderer.samples());
    let view = wall_view();
    let (mut stage, mut last) = (None, Vec::new());
    for frame in 0..frames {
        let mut ops = vec![RenderDiff::Update {
            handle: RenderHandle::new(WALL),
            transform: Some(transform([frame as f32 * 0.4, 0.0, -6.0], 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }];
        if moving {
            ops.push(RenderDiff::Update {
                handle: RenderHandle::new(VIEWMODEL_CUBE),
                transform: Some(viewmodel_at(frame)),
                material: None,
                visible: None,
                metadata: None,
            });
        }
        harness.apply(ops);
        let (stats, picture) = harness.render(&view);
        (stage, last) = (stats.upscale, picture);
    }
    (harness, stage, last)
}

/// The view of the crate and the sliding wall.
fn wall_view() -> RendererCompositionCamera {
    camera([0.0, 1.5, 5.0], 0.0, 0.0)
}

/// The viewmodel draws against a depth of its own, so the world's depth
/// still dilates the world's motion: a still crate's edges keep their own
/// (no) motion over the wall sliding behind them whether a viewmodel draws
/// or not, and the picture away from the viewmodel is the same. Under TAAU,
/// and under DLSS where it draws.
#[test]
#[ignore = "hardware-only viewmodel sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn a_viewmodel_leaves_the_worlds_depth_aware_dilation_alone() {
    let gpu = scene().gpu;
    require_hardware_adapter(&gpu, "viewmodel depth-aware TAAU/DLSS dilation");
    for antialiasing in [Antialiasing::Temporal, Antialiasing::Dlss] {
        let (_, stage, without) = crate_before_a_sliding_wall(antialiasing, false, false, 24);
        let (_, _, with) = crate_before_a_sliding_wall(antialiasing, true, false, 24);
        if antialiasing == Antialiasing::Dlss && stage != Some(UpscaleMethod::Dlss) {
            continue;
        }
        // Away from the viewmodel, in the lower right quarter.
        let mut differing = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if x >= WIDTH / 2 && y >= HEIGHT / 2 {
                    continue;
                }
                let at = ((y * WIDTH + x) * 4) as usize;
                if (0..3).any(|c| without[at + c].abs_diff(with[at + c]) > 6) {
                    differing += 1;
                }
            }
        }
        // DLSS's network reads the whole picture: since the open
        // background has motion of its own (it once read as come from off
        // screen, which took the current frame), a viewmodel anywhere moves
        // a few edges of the sliding stripes over it by a few levels (6
        // pixels on an RTX 3080).
        let allowed = if antialiasing == Antialiasing::Dlss {
            16
        } else {
            4
        };
        assert!(
            differing <= allowed,
            "{antialiasing:?}: {differing} pixels away from the viewmodel differ with it drawn"
        );
    }
}

/// A viewmodel cube sliding one way before a world sliding the other keeps
/// its own motion at its edges: the lower right quarter, where it draws,
/// differs from the same moment drawn afresh with 4x MSAA by little more
/// than with the cube still (the sliding stripes behind it differ either
/// way). Under TAAU, and under DLSS where it draws, which takes the
/// viewmodel's depth over the world's.
#[test]
#[ignore = "hardware-only viewmodel sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn a_moving_viewmodel_before_a_sliding_world_leaves_no_trail() {
    /// How much more the corner may differ with the cube moving.
    const MARGIN: f64 = 1.5;
    let gpu = scene().gpu;
    require_hardware_adapter(&gpu, "moving viewmodel TAAU/DLSS history");
    for antialiasing in [Antialiasing::Temporal, Antialiasing::Dlss] {
        let corner = |moving: bool| {
            let (harness, stage, last) =
                crate_before_a_sliding_wall(antialiasing, true, moving, 24);
            let reference = fresh_msaa_frame(&harness, &wall_view());
            let (mut sum, mut count) = (0.0, 0usize);
            for y in HEIGHT / 2..HEIGHT {
                for x in WIDTH / 2..WIDTH {
                    let at = ((y * WIDTH + x) * 4) as usize;
                    for c in 0..3 {
                        sum += f64::from(last[at + c].abs_diff(reference[at + c]));
                    }
                    count += 3;
                }
            }
            (stage, sum / count as f64)
        };
        let (stage, still) = corner(false);
        if antialiasing == Antialiasing::Dlss && stage != Some(UpscaleMethod::Dlss) {
            continue;
        }
        let (_, moving) = corner(true);
        assert!(
            moving < still + MARGIN,
            "{antialiasing:?}: the viewmodel's corner against a fresh frame: {moving:.3} moving, {still:.3} still"
        );
    }
}

/// Output frames of a turning camera and a moving crate under
/// `antialiasing` at `render_scale`, with the motion inspection `shown` or
/// not, and with a tool's capture of `captured` size between each two
/// frames if given (after the crate moved): each output frame's stats and
/// picture, and each capture's stats.
fn crate_frames_around_captures(
    antialiasing: Antialiasing,
    render_scale: f32,
    shown: bool,
    captured: Option<(u32, u32)>,
) -> (Vec<(FrameStats, Vec<u8>)>, Vec<FrameStats>) {
    let mut harness = scene();
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                antialiasing,
                render_scale,
                ..RendererSettingsDescriptor::DEFAULT
            },
        },
    )]);
    harness.renderer.set_overlay_shown(OverlayShown {
        motion: shown,
        ..OverlayShown::default()
    });
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
    let capture =
        captured.map(|(width, height)| OffscreenTarget::new(&harness.gpu, width, height, samples));
    let (mut frames, mut captures) = (Vec::new(), Vec::new());
    for frame in 0..6 {
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(MOVED),
            transform: Some(transform(
                [-0.8 + frame as f32 * 0.1, 0.0, -2.0],
                35.0,
                [1.0; 3],
            )),
            material: None,
            visible: None,
            metadata: None,
        }]);
        let composition = composition_of(camera([0.0, 2.0, 5.0], frame as f64, -15.0));
        harness.renderer.set_view_composition(&composition, 0.0);
        if let (Some(capture), true) = (&capture, frame > 0) {
            captures.push(
                harness
                    .renderer
                    .capture_view_composition(capture, 0.0, false),
            );
            assert!(
                capture
                    .read_rgba(&harness.gpu)
                    .chunks(4)
                    .any(|p| p[0] > 100),
                "the capture drew the crates"
            );
        }
        let stats = harness
            .renderer
            .render_view_composition(&harness.target, 0.0);
        frames.push((stats, harness.target.read_rgba(&harness.gpu)));
    }
    (frames, captures)
}

/// A tool's capture between output frames (`SceneDriver::capture`), at its
/// own size or the output's, leaves the output's temporal history alone: the output frames
/// around it draw exactly what they draw without it, with the same jitter
/// phases and no reset, so they measure their motion against each other.
/// The capture draws without the temporal stage: no jitter or motion, and
/// bilinear below render scale 1. With the motion inspection alone, and
/// under TAAU and DLSS (TAAU where it is refused) on a GPU.
fn captures_between_output_frames_leave_history_alone(cases: &[(Antialiasing, f32, bool)]) {
    for ((antialiasing, scale, shown), size) in cases
        .iter()
        .copied()
        .flat_map(|case| [(case, (200, 120)), (case, (WIDTH, HEIGHT))])
    {
        let case = format!("{antialiasing:?} at {scale}, motion shown {shown}, capture {size:?}");
        let (alone, _) = crate_frames_around_captures(antialiasing, scale, shown, None);
        let (around, captures) =
            crate_frames_around_captures(antialiasing, scale, shown, Some(size));
        let motion: Vec<_> = around.iter().map(|(stats, _)| stats.motion).collect();
        assert_eq!(
            motion,
            alone
                .iter()
                .map(|(stats, _)| stats.motion)
                .collect::<Vec<_>>(),
            "{case}: the output's jitter and resets"
        );
        for (index, frame) in motion.iter().enumerate() {
            let frame = frame.expect("the output draws motion");
            assert_eq!(frame.history_reset, index == 0, "{case}: frame {index}");
            let temporal = antialiasing != Antialiasing::Off;
            assert_eq!(
                frame.jitter_phase,
                temporal.then_some(index as u32),
                "{case}: frame {index}"
            );
        }
        for (index, ((stats, picture), (_, expected))) in around.iter().zip(&alone).enumerate() {
            assert_eq!(
                stats.upscale, alone[index].0.upscale,
                "{case}: frame {index}"
            );
            assert!(
                picture == expected,
                "{case}: output frame {index} differs with captures between frames"
            );
        }
        for stats in &captures {
            assert_eq!(stats.motion, None, "{case}: the capture draws no motion");
            assert_eq!(
                stats.upscale,
                (scale < 1.0).then_some(UpscaleMethod::Bilinear),
                "{case}: the capture's stage"
            );
        }
    }
}

/// The software smoke keeps one simple claim: a capture in the off mode does
/// not change the output frames, even when the inspection overlay is shown.
#[test]
fn a_capture_between_output_frames_preserves_off_mode() {
    captures_between_output_frames_leave_history_alone(&[(Antialiasing::Off, 1.0, true)]);
}

/// Temporal state is only exercised where the temporal stage can draw. The
/// software suite runs the off-mode ownership test above; this explicit GPU
/// suite checks that captures leave TAAU/DLSS history, jitter and pixels alone.
#[test]
#[ignore = "hardware-only temporal sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn a_capture_between_output_frames_preserves_temporal_history() {
    let gpu = scene().gpu;
    require_hardware_adapter(&gpu, "capture during TAAU/DLSS history");
    captures_between_output_frames_leave_history_alone(&[
        (Antialiasing::Temporal, 1.0, false),
        (Antialiasing::Temporal, 0.67, false),
        (Antialiasing::Temporal, 0.67, true),
        (Antialiasing::Dlss, 0.67, false),
    ]);
}

/// How much light faint, thin rain falling at 9 m/s before the floor adds to
/// the picture, against the same view when it is dry, 30 frames in. At half
/// the exposure: the floor is near white, and hardly takes any more.
fn light_of_rain(antialiasing: Antialiasing, render_scale: f32) -> f64 {
    let picture = |drops: u32| {
        let mut harness = scene();
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetToneMapping {
                tone_mapping: ToneMappingDescriptor {
                    operator: ToneMappingOperator::None,
                    exposure: 0.5,
                },
            },
        )]);
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetPrecipitation {
                precipitation: Some(PrecipitationDescriptor {
                    drops,
                    shape: PrecipitationShape::Streak,
                    velocity: [0.5, -9.0, 0.0],
                    size: 0.012,
                    streak_seconds: 0.03,
                    color: [2.0, 2.0, 2.2, 0.4],
                    additive: false,
                    radius: 6.0,
                    height: 6.0,
                    pixel_size: 0.0,
                }),
            },
        )]);
        harness.renderer.set_animation_time(3.0);
        let down = camera([0.0, 5.0, 3.0], 0.0, -60.0);
        settle(&mut harness, antialiasing, render_scale, 1);
        let mut last = Vec::new();
        for frame in 1..30 {
            harness
                .renderer
                .set_animation_time(3.0 + f64::from(frame) / 60.0);
            last = harness.render(&down).1;
        }
        last
    };
    let (dry, wet) = (picture(1), picture(8_000));
    light_added(&dry, &wet)
}

/// What `with` has over `without`, a channel's mean.
fn light_added(without: &[u8], with: &[u8]) -> f64 {
    let sum: f64 = without
        .iter()
        .zip(with)
        .map(|(without, with)| f64::from(*with) - f64::from(*without))
        .sum();
    sum / without.len() as f64
}

#[test]
#[ignore = "hardware-only visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn faint_rain_falls_as_thick_as_under_msaa() {
    require_hardware_adapter(&scene().gpu, "rain through the temporal stage");
    let msaa = light_of_rain(Antialiasing::Msaa4, 1.0);
    assert!(msaa > 0.2, "the rain shows: {msaa:.3}");
    for scale in [1.0, 0.5] {
        let temporal = light_of_rain(Antialiasing::Temporal, scale);
        assert!(
            temporal > msaa * 0.7 && temporal < msaa * 2.0,
            "at scale {scale} the rain adds {temporal:.3}, {msaa:.3} under 4x MSAA"
        );
    }
}

/// How much light faint sparks a centimetre across, bursting at up to
/// `speed` metres a second, add to the picture, 24 frames in.
fn light_of_sparks(antialiasing: Antialiasing, render_scale: f32, speed: f32) -> f64 {
    let picture = |sparks: u32| {
        let mut harness = scene();
        settle(&mut harness, antialiasing, render_scale, 8);
        let issues = harness.apply_presentation(PresentationFrameDiff::from_ops(vec![
            PresentationOp::Particle {
                meta: PresentationOpMeta::new(0),
                op: ParticleProjectionOp::Create {
                    handle: ParticleEmitterHandle::new(1),
                    descriptor: ParticleEmitterDescriptor {
                        anchor: ParticleAnchor::World {
                            position: [0.0, 1.0, 0.0],
                        },
                        visual: ParticleVisual::Cube,
                        size_mode: ParticleSizeMode::World,
                        blend: ParticleBlendMode::Alpha,
                        softness_metres: 0.0,
                        rate_per_second: 0.0,
                        burst_count: sparks,
                        lifetime_seconds: [9.0, 9.0],
                        velocity_min: [-speed, -0.2, -speed * 0.5],
                        velocity_max: [speed, speed, speed * 0.2],
                        acceleration: [0.0; 3],
                        size_curve: vec![ParticleScalarKey {
                            age: 0.0,
                            value: 0.01,
                        }],
                        color_curve: vec![ParticleColorKey {
                            age: 0.0,
                            color: [2.0, 1.8, 1.0, 0.4],
                        }],
                        flipbook_frames_per_second: 0.0,
                        seed: 4,
                        max_particles: 4096,
                        visible: true,
                        collision: None,
                        backdrop: false,
                        motion: Default::default(),
                        lit: false,
                    },
                },
            },
        ]));
        assert!(issues.is_empty(), "{issues:?}");
        let mut last = Vec::new();
        for _ in 0..24 {
            harness.renderer.advance_effects(1.0 / 60.0, NO_ENTITIES);
            last = harness.render(&view()).1;
        }
        last
    };
    light_added(&picture(1), &picture(3_000))
}

#[test]
#[ignore = "hardware-only visual sequence; run with WGPU_ADAPTER_NAME=<adapter> cargo test -p render-wgpu --test taau -- --ignored"]
fn faint_sparks_shine_near_as_much_as_under_msaa() {
    require_hardware_adapter(&scene().gpu, "sparks through the temporal stage");
    // A spark that crosses several pixels a frame is caught by fewer jittered
    // samples than MSAA's four.
    for (speed, least) in [(2.0, 0.7), (6.0, 0.3)] {
        let msaa = light_of_sparks(Antialiasing::Msaa4, 1.0, speed);
        for scale in [1.0, 0.5] {
            let temporal = light_of_sparks(Antialiasing::Temporal, scale, speed);
            assert!(
                temporal > msaa * least && temporal < msaa * 2.0,
                "at {speed} m/s and scale {scale} the sparks add {temporal:.3}, {msaa:.3} under 4x MSAA"
            );
        }
    }
}
