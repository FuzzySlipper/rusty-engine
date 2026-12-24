//! Volumetric fog (`volumetric_fog.wgsl`, `fog_pass.wgsl`): off, or on
//! with nothing to light, draws exactly as without it; a medium hazes the
//! view and the sky; what blends over the world stands in it at its own
//! distance, and what is solid as a wall there does; fog in the shadow of a wall scatters less of the sun
//! than fog in the open (light shafts); a glowing fog volume brightens where
//! it stands and goes when removed; the pass is timed and reported. Same
//! harness as `tests/screenshots.rs`.

mod support;

use core_space::ChunkDims;
use core_space::WorldPos;
use core_voxel::VoxelValue;
use engine_spatial::{SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyPose};
use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_presentation::{
    BillboardAnchor, BillboardContent, BillboardDescriptor, BillboardFontRef, BillboardHandle,
    BillboardLayer, BillboardProjectionOp, ParticleAnchor, ParticleBlendMode, ParticleColorKey,
    ParticleEmitterDescriptor, ParticleProjectionOp, ParticleScalarKey, ParticleSpriteRef,
    ParticleVisual, PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_projection::{VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

fn options(quality: VolumetricFogQuality) -> RendererOptions {
    RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            volumetric_fog: quality,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    }
}

/// A grey ground under a low sun from ahead of the camera, which casts, a
/// dim fill, and a dark background.
fn scene(quality: VolumetricFogQuality) -> Harness {
    let mut harness = Harness::new(options(quality));
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.02, 0.03, 0.05, 1.0],
        }),
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.4, 0.4, 0.4, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-60.0, -1.0, -60.0], [60.0, 0.0, 60.0], |_| 0),
            "material/ground",
        ),
        instance(20, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.95, 0.85],
                intensity: 3.0,
                enabled: true,
                // Ahead of the camera and low, so the camera looks into the
                // light through the fog.
                direction: [0.0, -0.35, 1.0],
                range: Some(80.0),
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(11),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.4, 0.45, 0.55],
                intensity: 0.2,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ]);
    harness
}

/// Whether the device refuses volumetric fog: a software adapter does (a
/// GPU-only feature) and draws the scene's analytic fog alone. Each test
/// then checks the refusal and that nothing volumetric draws.
fn refused_on_software(harness: &mut Harness, fog: Vec<RenderDiff>) -> bool {
    let refusal = harness.renderer.settings_readout().volumetric_fog;
    if refusal.is_none() {
        return false;
    }
    assert_eq!(refusal, Some(render_wgpu::SettingRefusal::SoftwareAdapter));
    let bare = look(harness);
    harness.apply(fog);
    assert_eq!(look(harness), bare, "refused, the fog draws nothing");
    assert_eq!(harness.renderer.gpu_readout().volumetric_fog.grid, None);
    not_run::not_run("no volumetric fog on this adapter");
    true
}

fn medium(density: f32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetVolumetricFog {
        fog: VolumetricFogDescriptor {
            density,
            albedo: [0.9, 0.9, 0.9],
            anisotropy: 0.6,
            base_height: 0.0,
            falloff_height: 0.0,
            distance: 60.0,
            ambient: 1.0,
        },
    })
}

/// From head height looking toward the low sun (yaw 0 faces -Z, where it
/// shines from), slightly down.
fn look(harness: &mut Harness) -> Vec<u8> {
    harness.render(&camera([0.0, 1.7, 0.0], 0.0, -4.0)).1
}

#[test]
fn off_or_with_nothing_to_light_draws_exactly_as_without_it() {
    let mut plain = scene(VolumetricFogQuality::Off);
    let bare = look(&mut plain);
    plain.apply(vec![medium(0.05)]);
    assert_eq!(look(&mut plain), bare, "the setting off ignores the medium");

    let mut empty = scene(VolumetricFogQuality::Low);
    assert_eq!(
        look(&mut empty),
        bare,
        "no medium and no volumes draw no fog"
    );
    assert_eq!(
        empty.renderer.gpu_readout().volumetric_fog.grid,
        None,
        "nothing was lit"
    );
}

#[test]
fn a_medium_hazes_the_ground_and_the_sky_toward_the_sun() {
    let mut harness = scene(VolumetricFogQuality::Low);
    if refused_on_software(&mut harness, vec![medium(0.04)]) {
        return;
    }
    let bare = look(&mut harness);
    harness.apply(vec![medium(0.04)]);
    let fogged = look(&mut harness);
    let readout = harness.renderer.gpu_readout();
    assert_eq!(readout.volumetric_fog.grid, Some([96, 54, 48]));
    // The background above the horizon, looking into the sun, glows.
    let sky = (0..40, 100..220);
    assert!(
        luminance(&fogged, sky.0.clone(), sky.1.clone()) > luminance(&bare, sky.0, sky.1) + 4.0,
        "the sky behind the fog glows toward the sun"
    );
    assert!(
        readout
            .passes
            .iter()
            .any(|pass| pass.pass == "volumetric-fog"),
        "the pass reports its cost"
    );
}

#[test]
fn fog_in_a_walls_shadow_scatters_less_of_the_sun_than_fog_in_the_open() {
    // A tall wall across the view 30 m ahead, between the low sun and the
    // ground in front of it: everything between the camera and the wall is
    // in its shadow. What the fog adds to that ground, lit or shaded, is the
    // fog's own light.
    let wall = vec![
        RenderDiff::DefineMaterial {
            material: material("material/wall", [0.3, 0.3, 0.3, 1.0], None),
        },
        static_mesh(
            "mesh/wall",
            box_mesh([-60.0, 0.0, -31.0], [60.0, 40.0, -30.0], |_| 0),
            "material/wall",
        ),
        instance(30, None, "mesh/wall", transform([0.0; 3], 0.0, [1.0; 3])),
    ];
    if refused_on_software(&mut scene(VolumetricFogQuality::Low), vec![medium(0.03)]) {
        return;
    }
    let added = |walled: bool| {
        let mut harness = scene(VolumetricFogQuality::Low);
        if walled {
            harness.apply(wall.clone());
        }
        let clear = look(&mut harness);
        harness.apply(vec![medium(0.03)]);
        let fogged = look(&mut harness);
        keep(if walled { "walled" } else { "open" }, &fogged);
        // The near ground, below the horizon.
        luminance(&fogged, 120..180, 0..WIDTH) - luminance(&clear, 120..180, 0..WIDTH)
    };
    let (open, walled) = (added(false), added(true));
    assert!(
        open > walled * 2.0 && open > walled + 2.0,
        "fog in the sun adds more light than fog in the wall's shadow: open {open:.2}, walled {walled:.2}"
    );
}

#[test]
fn a_glowing_fog_volume_brightens_where_it_stands_and_goes_when_removed() {
    let mut harness = scene(VolumetricFogQuality::Low);
    if refused_on_software(&mut harness, vec![medium(0.02)]) {
        return;
    }
    let bare = look(&mut harness);
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetFogVolume {
        id: 1,
        volume: FogVolumeDescriptor {
            shape: FogVolumeShape::Ellipsoid,
            center: [0.0, 1.5, -8.0],
            half_extents: [3.0, 2.0, 3.0],
            yaw_degrees: 0.0,
            density: 0.6,
            albedo: [0.8, 0.8, 0.8],
            emission: [2.0, 0.4, 1.2],
            edge: 0.3,
            noise_scale: 0.0,
            noise_strength: 0.0,
            noise_velocity: [0.0; 3],
        },
    })]);
    let glowing = look(&mut harness);
    keep("bare", &bare);
    keep("glowing", &glowing);
    let middle = (60..120, 120..200);
    assert!(
        luminance(&glowing, middle.0.clone(), middle.1.clone())
            > luminance(&bare, middle.0.clone(), middle.1.clone()) + 6.0,
        "the volume glows in the middle of the view"
    );
    assert_eq!(harness.renderer.gpu_readout().volumetric_fog.volumes, 1);
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::RemoveFogVolume { id: 1 },
    )]);
    assert_eq!(look(&mut harness), bare, "removed, nothing remains");
}

/// More volumes than draw: the one left out glows once an earlier one goes.
#[test]
fn a_fog_volume_past_the_limit_draws_once_an_earlier_one_goes() {
    let volume = |id, center: [f32; 3]| {
        RenderDiff::Environment(EnvironmentOp::SetFogVolume {
            id,
            volume: FogVolumeDescriptor {
                shape: FogVolumeShape::Ellipsoid,
                center,
                half_extents: [3.0, 2.0, 3.0],
                yaw_degrees: 0.0,
                density: 0.6,
                albedo: [0.8, 0.8, 0.8],
                emission: [2.0, 0.4, 1.2],
                edge: 0.3,
                noise_scale: 0.0,
                noise_strength: 0.0,
                noise_velocity: [0.0; 3],
            },
        })
    };
    let limit = FogVolumeDescriptor::MAX_VOLUMES as u32;
    let mut harness = scene(VolumetricFogQuality::Low);
    // Every volume but the last stands behind the camera, out of reach.
    let far: Vec<_> = (0..limit)
        .map(|id| volume(id, [0.0, 1.5, 5000.0]))
        .collect();
    if refused_on_software(&mut harness, far.clone()) {
        return;
    }
    harness.apply(far);
    let without = look(&mut harness);
    harness.apply(vec![volume(limit, [0.0, 1.5, -8.0])]);
    assert_eq!(look(&mut harness), without, "one too many to draw");
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::RemoveFogVolume { id: 0 },
    )]);
    let with = look(&mut harness);
    let middle = (60..120, 120..200);
    assert!(
        luminance(&with, middle.0.clone(), middle.1.clone())
            > luminance(&without, middle.0, middle.1) + 6.0,
        "the last volume glows"
    );
    assert_eq!(harness.renderer.gpu_readout().volumetric_fog.volumes, limit);
}

#[test]
fn volumetric_fog_replaces_the_analytic_fog_as_far_as_it_reaches() {
    // A wall 20 m ahead on the left, inside the grid's 60 m reach, and one
    // 95 m ahead on the right, beyond it (the camera sees 100 m), under a
    // scene with both the analytic fog and a volumetric medium.
    let walls = vec![
        RenderDiff::DefineMaterial {
            material: material("material/wall", [0.6, 0.6, 0.6, 1.0], None),
        },
        static_mesh(
            "mesh/near",
            box_mesh([-60.0, 0.0, -21.0], [0.0, 30.0, -20.0], |_| 0),
            "material/wall",
        ),
        static_mesh(
            "mesh/far",
            box_mesh([0.0, 0.0, -96.0], [400.0, 200.0, -95.0], |_| 0),
            "material/wall",
        ),
        instance(30, None, "mesh/near", transform([0.0; 3], 0.0, [1.0; 3])),
        instance(31, None, "mesh/far", transform([0.0; 3], 0.0, [1.0; 3])),
    ];
    let analytic = RenderDiff::Environment(EnvironmentOp::SetFog {
        // Red, to tell it from the volumetric fog's grey.
        fog: Some(FogDescriptor::Exponential {
            color: [0.9, 0.1, 0.1],
            density: 0.03,
        }),
    });
    let render = |fog: Vec<RenderDiff>| {
        let mut harness = scene(VolumetricFogQuality::Low);
        harness.apply(walls.clone());
        harness.apply(fog);
        let image = look(&mut harness);
        let refused = harness.renderer.settings_readout().volumetric_fog.is_some();
        (image, refused)
    };
    let (both, refused) = render(vec![analytic.clone(), medium(0.02)]);
    let (analytic_only, _) = render(vec![analytic.clone()]);
    if refused {
        // A software adapter refuses the volumetric fog: the analytic fog
        // draws alone, all the way.
        assert_eq!(both, analytic_only, "refused, the analytic fog alone");
        not_run::not_run("no volumetric fog on this adapter");
        return;
    }
    let (volumetric_only, _) = render(vec![medium(0.02)]);
    keep("both", &both);
    keep("volumetric-only", &volumetric_only);
    let near = (70..110, 20..WIDTH / 2 - 20);
    let far = (70..110, WIDTH / 2 + 20..WIDTH - 20);
    // Redness: red over green, which the red analytic fog raises.
    let red = |rgba: &[u8], (rows, columns): &(std::ops::Range<u32>, std::ops::Range<u32>)| {
        let (mut sum, mut count) = (0.0, 0.0);
        for y in rows.clone() {
            for x in columns.clone() {
                let at = ((y * WIDTH + x) * 4) as usize;
                sum += f64::from(rgba[at]) - f64::from(rgba[at + 1]);
                count += 1.0;
            }
        }
        sum / count
    };
    assert!(
        (red(&both, &near) - red(&volumetric_only, &near)).abs() < 1.5,
        "within the grid the analytic fog adds nothing: both {:.2}, volumetric {:.2}, analytic {:.2}",
        red(&both, &near),
        red(&volumetric_only, &near),
        red(&analytic_only, &near)
    );
    assert!(
        red(&both, &far) > red(&volumetric_only, &far) + 5.0,
        "beyond it the analytic fog takes over: both {:.2}, volumetric {:.2}",
        red(&both, &far),
        red(&volumetric_only, &far)
    );
}

/// From `position`, toward the low sun (yaw 0 faces -Z), slightly down.
fn look_from(harness: &mut Harness, position: [f64; 3]) -> Vec<u8> {
    harness.render(&camera(position, 0.0, -4.0)).1
}

/// A tool's capture between output frames, at the output's size (the fog
/// keys its history by camera and viewport, so it finds the output's) or
/// its own, keeps none of the output's histories: the output frames of a
/// moving view through fog under auto exposure draw exactly as they do
/// without captures.
#[test]
fn a_capture_leaves_the_outputs_fog_and_exposure_alone() {
    let fog = vec![
        medium(0.08),
        RenderDiff::Environment(EnvironmentOp::SetAutoExposure {
            auto_exposure: Some(AutoExposureDescriptor {
                speed: 1.5,
                min_exposure: 0.25,
                max_exposure: 4.0,
                target_luminance: AutoExposureDescriptor::MIDDLE_GREY,
            }),
        }),
    ];
    let mut alone = scene(VolumetricFogQuality::Low);
    // Auto exposure draws on a software adapter too: only the fog is refused.
    if refused_on_software(&mut alone, vec![medium(0.08)]) {
        return;
    }
    alone.apply(fog.clone());
    let moments: Vec<_> = (0..5)
        .map(|frame| {
            (
                1.0 + f64::from(frame) / 30.0,
                camera(
                    [0.1 * f64::from(frame), 1.7, 0.0],
                    2.0 * f64::from(frame),
                    -4.0,
                ),
            )
        })
        .collect();
    let expected = output_frames_around_captures(&mut alone, &moments, None);
    for size in [(WIDTH, HEIGHT), (200, 120)] {
        let mut captured = scene(VolumetricFogQuality::Low);
        captured.apply(fog.clone());
        let frames = output_frames_around_captures(&mut captured, &moments, Some(size));
        for (frame, (expected, drawn)) in expected.iter().zip(&frames).enumerate() {
            assert!(
                expected == drawn,
                "capture {size:?}, frame {frame}: the output's fog or exposure moved {:.4} levels",
                mean_difference(expected, drawn)
            );
        }
    }
}

#[test]
fn a_still_view_gathers_and_holds_and_a_cut_starts_afresh() {
    let mut harness = scene(VolumetricFogQuality::High);
    if refused_on_software(&mut harness, vec![medium(0.03)]) {
        return;
    }
    harness.apply(vec![medium(0.03)]);
    let frames: Vec<Vec<u8>> = (0..40)
        .map(|_| look_from(&mut harness, [0.0, 1.7, 0.0]))
        .collect();
    // The first frame samples cell centres; the history then gathers the
    // jittered points across each cell, so the image moves off it...
    let gathered = mean_difference(&frames[0], &frames[39]);
    assert!(
        gathered > 0.01,
        "the history gathers more than the centres: {gathered:.3}"
    );
    // ...and holds steady while the view does: the jitter's flicker is
    // filtered away.
    let flicker = (10..39)
        .map(|frame| mean_difference(&frames[frame], &frames[frame + 1]))
        .fold(0.0f64, f64::max);
    assert!(
        flicker < 0.1,
        "a still view holds steady: at most {flicker:.3} levels from frame to frame"
    );
    // A cut (30 m in one frame, half the grid's reach) drops the history:
    // the first frame there is a fresh renderer's.
    let cut = look_from(&mut harness, [30.0, 1.7, 0.0]);
    let mut fresh = scene(VolumetricFogQuality::High);
    fresh.apply(vec![medium(0.03)]);
    assert_eq!(
        cut,
        look_from(&mut fresh, [30.0, 1.7, 0.0]),
        "no history crosses a cut"
    );
}

#[test]
fn shafts_through_a_slatted_wall_hold_under_camera_motion() {
    // Slats 0.5 m wide with 0.5 m gaps, 20 m ahead, between the camera and
    // the low sun: shafts of lit fog stream through the gaps.
    let mut slats = vec![
        RenderDiff::DefineMaterial {
            material: material("material/slat", [0.3, 0.25, 0.2, 1.0], None),
        },
        static_mesh(
            "mesh/slat",
            box_mesh([0.0, 0.0, -20.5], [0.5, 12.0, -20.0], |_| 0),
            "material/slat",
        ),
    ];
    for index in 0..60 {
        slats.push(instance(
            100 + index,
            None,
            "mesh/slat",
            transform([index as f32 - 30.0, 0.0, 0.0], 0.0, [1.0; 3]),
        ));
    }
    let setup = || {
        let mut harness = scene(VolumetricFogQuality::High);
        harness.apply(slats.clone());
        harness
    };
    if refused_on_software(&mut setup(), vec![medium(0.04)]) {
        return;
    }
    let mut clear = setup();
    let unfogged = look_from(&mut clear, [0.3, 1.7, 0.0]);
    // Strafing 3 cm a frame for 40 frames, from x 0.3 - 1.2 to 0.3.
    let mut moving = setup();
    moving.apply(vec![medium(0.04)]);
    let mut last = Vec::new();
    for frame in 0..=40 {
        let x = 0.3 - 0.03 * f64::from(40 - frame);
        last = look_from(&mut moving, [x, 1.7, 0.0]);
    }
    // The same pose held still for as long.
    let mut still = setup();
    still.apply(vec![medium(0.04)]);
    let mut settled = Vec::new();
    for _ in 0..=40 {
        settled = look_from(&mut still, [0.3, 1.7, 0.0]);
    }
    keep("shafts-moving", &last);
    keep("shafts-still", &settled);
    let trailing = mean_difference(&last, &settled);
    assert!(
        trailing < 2.0,
        "moving, the shafts match the still view without trails: {trailing:.3} levels apart"
    );
    // The fog's own light along a row in the air before the wall varies
    // across the shafts and the shadowed stripes between them.
    let row = HEIGHT / 2 - 10;
    let added: Vec<f64> = (40..WIDTH - 40)
        .map(|x| {
            let at = ((row * WIDTH + x) * 4) as usize;
            f64::from(last[at]) - f64::from(unfogged[at])
        })
        .collect();
    let mean = added.iter().sum::<f64>() / added.len() as f64;
    let spread =
        (added.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / added.len() as f64).sqrt();
    assert!(
        spread > 2.0,
        "the shafts stand out from the shadowed fog between them: spread {spread:.2} about {mean:.2}"
    );
}

/// How much a metre of the fog that things blend in takes.
const DENSE: f32 = 0.4;
/// What each kind of thing sends out.
const GLOW: [f32; 4] = [0.6, 0.5, 0.4, 1.0];

/// What blends over the world.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Blends {
    /// A particle's billboard, and the same fading where it meets the world.
    Particle {
        additive: bool,
        soft: bool,
    },
    ParticleCube,
    Sprite,
    Pane,
    /// A pane of a voxel volume, in the standard's look or a product's.
    Cell {
        product: bool,
    },
    Label(BillboardLayer),
    /// A solid parts rig one of whose pieces blends, so that it draws with
    /// what does.
    LateRig,
    /// What does not blend, to compare.
    Solid(Solid),
}

/// What draws with the solid surfaces.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Solid {
    Mesh,
    /// A sprite cut out by its alpha.
    Sprite,
    Rig,
    /// A rig in blocks of the screen's pixels.
    BlockRig,
}

/// A parts rig 0.6 m wide with its middle `far` ahead, its page all white.
fn white_rig(texture: &str, far: f32, kind: Blends) -> [RenderDiff; 3] {
    let piece = |drawable, blend| PartsRigPiece {
        drawable,
        clipped: None,
        blend,
        color: [1.0; 4],
        dark: [0.0; 3],
    };
    let mut pieces = vec![piece(0, PartsRigBlend::Normal)];
    if kind == Blends::LateRig {
        // Out of the middle of the view, which the test looks at.
        pieces.push(piece(1, PartsRigBlend::Additive));
    }
    let drawable = PartsRigDrawable {
        page: 0,
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        triangles: vec![0, 1, 2, 2, 3, 0],
    };
    let square = |x: f32, half: f32| {
        [
            [x - half, -half],
            [x + half, -half],
            [x + half, half],
            [x - half, half],
        ]
    };
    let vertices: Vec<[f32; 2]> = [square(0.0, 0.3), square(0.25, 0.02)]
        .into_iter()
        .take(pieces.len())
        .flatten()
        .collect();
    let handle = RenderHandle::new(42);
    [
        RenderDiff::DefinePartsRig {
            asset: PartsRigAsset {
                id: "parts-rig/white".to_owned(),
                pages: vec![PartsRigPage {
                    texture: texture.to_owned(),
                    premultiplied: false,
                    detail: None,
                }],
                drawables: vec![drawable.clone(), drawable].into(),
                figure: [-0.3, -0.3, 0.3, 0.3],
            },
        },
        RenderDiff::CreatePartsRig {
            handle,
            parent: None,
            rig: PartsRigInstanceDescriptor {
                views: vec![PartsRigView {
                    asset: "parts-rig/white".to_owned(),
                    heading: 0.0,
                    mirror: false,
                }],
                scale: 1.0,
                size_mode: SpriteSizeMode::World,
                billboard: BillboardMode::None,
                tint: GLOW,
                render_order: 0,
                depth: SpriteDepthPolicy::Default,
                layer: RenderLayer::Scene,
                material: cut_out(),
                texel_snap: 0.0,
                figure_dome: false,
                pixel_grid: 4 * u32::from(kind == Blends::Solid(Solid::BlockRig)),
                pixel_coverage: 0.5,
                palette: Vec::new(),
                pose_rate: 0.0,
                viewport_placement: None,
                visible: true,
                transform: transform([0.0, 0.0, -far], 0.0, [1.0; 3]),
                metadata: RenderMetadata::default(),
            },
        },
        RenderDiff::SetPartsRigPose {
            handle,
            view: 0,
            pose: PartsRigPose {
                seconds: 0.0,
                vertices: vertices.into(),
                pieces: pieces.into(),
                uvs: Default::default(),
                triangles: Default::default(),
            },
        },
    ]
}

/// An unlit material whose sprite or rig is solid where its alpha says.
fn cut_out() -> SpriteMaterialDescriptor {
    SpriteMaterialDescriptor {
        alpha: SpriteAlphaMode::Mask { cutoff: 0.5 },
        ..SpriteMaterialDescriptor::default()
    }
}

/// A shader of a product's that shows its material's colour.
const FLAT: &str = "#import rusty::types::Surface

fn shade(surface: Surface) -> vec4<f32> {
    return surface.base;
}
";

/// `kind` stood `far` metres ahead of the eye in the dark, in fog lit from
/// all round, before a wall 20 m off or before nothing: the linear light in
/// the middle of the view.
fn blended_in_fog(
    harness: &mut Harness,
    kind: Option<Blends>,
    far: f32,
    (walled, fog): (bool, Option<RenderDiff>),
    antialiasing: Antialiasing,
) -> [f32; 3] {
    harness.clear();
    // Past the last one's life.
    harness.renderer.advance_effects(20.0, NO_ENTITIES);
    let mut options = harness.renderer.options();
    options.settings.antialiasing = antialiasing;
    harness.renderer.set_options(options);
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(11),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.4, 0.45, 0.55],
                intensity: 0.3,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ];
    if walled {
        ops.extend(coloured_mesh(
            "wall",
            box_mesh([-60.0, -60.0, -21.0], [60.0, 60.0, -20.0], |_| 0),
            [0.05, 0.05, 0.05, 1.0],
        ));
        let place = transform([0.0; 3], 0.0, [1.0; 3]);
        ops.push(instance(30, None, "mesh/wall", place));
    }
    let foggy = fog.is_some();
    ops.extend(fog);
    let (white, identity) =
        harness
            .resources
            .define_texture("texture/white", 1, 1, &[255; 4], TextureFilter::Nearest);
    ops.push(white);
    let mut particle = None;
    let mut label = None;
    match kind {
        None => {}
        Some(Blends::Particle { additive, soft }) => {
            let sprite = ParticleSpriteRef {
                asset: "texture/white".to_owned(),
                identity,
                frame_count: 1,
            };
            particle = Some((
                ParticleVisual::Billboard { sprite },
                additive,
                f32::from(u8::from(soft)) * 0.1,
            ));
        }
        Some(Blends::ParticleCube) => particle = Some((ParticleVisual::Cube, false, 0.0)),
        Some(Blends::LateRig | Blends::Solid(Solid::Rig | Solid::BlockRig)) => {
            ops.extend(white_rig("texture/white", far, kind.expect("a rig")));
        }
        Some(Blends::Sprite | Blends::Solid(Solid::Sprite)) => {
            ops.push(RenderDiff::DefineSpriteAtlas {
                atlas: SpriteAtlasDescriptor {
                    id: "sprite/white".to_owned(),
                    texture: "texture/white".to_owned(),
                    frames: vec![SpriteFrameRect {
                        frame: 0,
                        uv_min: [0.0; 2],
                        uv_max: [1.0; 2],
                        size: None,
                    }],
                },
            });
            ops.push(RenderDiff::CreateSprite {
                handle: RenderHandle::new(40),
                parent: None,
                sprite: SpriteInstanceDescriptor {
                    asset: "sprite/white".to_owned(),
                    frame: 0,
                    pivot: [0.5; 2],
                    size: [0.6; 2],
                    size_mode: SpriteSizeMode::World,
                    billboard: BillboardMode::Spherical,
                    tint: GLOW,
                    render_order: 0,
                    depth: SpriteDepthPolicy::Default,
                    layer: RenderLayer::Scene,
                    viewport_placement: None,
                    shading: SpriteShading::Unlit,
                    material: if kind == Some(Blends::Sprite) {
                        SpriteMaterialDescriptor::default()
                    } else {
                        cut_out()
                    },
                    visible: true,
                    transform: transform([0.0, 0.0, -far], 0.0, [1.0; 3]),
                    attachment: SpriteAttachment::default(),
                    metadata: RenderMetadata::default(),
                },
            });
        }
        Some(Blends::Pane | Blends::Solid(Solid::Mesh)) => {
            let cover = if kind == Some(Blends::Pane) {
                0.99
            } else {
                1.0
            };
            ops.push(RenderDiff::DefineMaterial {
                material: RenderMaterialDescriptor {
                    unlit: true,
                    ..material("material/pane", [GLOW[0], GLOW[1], GLOW[2], cover], None)
                },
            });
            ops.push(static_mesh(
                "mesh/pane",
                box_mesh([-0.3, -0.3, -0.01], [0.3, 0.3, 0.0], |_| 0),
                "material/pane",
            ));
            let place = transform([0.0, 0.0, -far], 0.0, [1.0; 3]);
            ops.push(instance(41, None, "mesh/pane", place));
        }
        Some(Blends::Cell { product }) => {
            const CELL: f32 = 0.5;
            let mut glass = RenderMaterialDescriptor {
                unlit: true,
                ..material("glass", [GLOW[0], GLOW[1], GLOW[2], 0.99], None)
            };
            glass.shader = product.then(|| MaterialShaderDescriptor {
                shader: "shader/flat".to_owned(),
                parameters: Default::default(),
                textures: [None, None],
                displacement_bound: 0.0,
                skinned: false,
            });
            ops.push(RenderDiff::DefineShader {
                shader: ShaderDescriptor {
                    id: "shader/flat".to_owned(),
                    path: "flat.wgsl".to_owned(),
                    source: FLAT.to_owned(),
                    keywords: Vec::new(),
                },
            });
            ops.push(RenderDiff::DefineMaterial { material: glass });
            let mut bodies = VoxelBodies::default();
            let dims = ChunkDims::cubic(1).expect("a grid");
            let cells = [VoxelValue::solid_raw(1)];
            // Its middle in the middle of the view, its front `far` off.
            let half = f64::from(CELL / 2.0);
            let pose = VoxelBodyPose::at(WorldPos::new(-half, -half, f64::from(-far - CELL)));
            let body = VoxelBody::new(dims, CELL.into(), &cells).expect("a body");
            let id = bodies.insert(body.with_pose(pose));
            let body = bodies.get(id).expect("inserted");
            let look = VoxelBodyLook {
                materials: [(1, "glass".to_owned())].into(),
                ..VoxelBodyLook::default()
            };
            let mut drawings = VoxelBodyDrawings::new("pane", 50, SurfaceMeshOptions::default());
            let drawing = VoxelBodyDrawing::Volume;
            ops.extend(drawings.show(id, body, look, drawing, None, |_| true));
        }
        Some(Blends::Label(layer)) => {
            label = Some(BillboardDescriptor {
                // Its box stands on its anchor, a little under the middle.
                anchor: BillboardAnchor::World {
                    position: [0.0, -0.05 * far, -far],
                },
                content: BillboardContent::Text {
                    localization_key: "label".to_owned(),
                    fallback_text: "    ".to_owned(),
                    arguments: Vec::new(),
                },
                font: BillboardFontRef::System {
                    family: "sans-serif".to_owned(),
                },
                height_pixels: 40.0,
                color: GLOW,
                background: GLOW,
                max_distance: 50.0,
                layer,
                visible: true,
                layout: None,
            });
        }
    }
    harness.apply(ops);
    if let Some((visual, additive, softness_metres)) = particle {
        // A billboard a metre off is large enough on the screen to draw into
        // the picture of broad ones (`effects/broad.rs`).
        let size = if visual == ParticleVisual::Cube {
            0.08
        } else {
            1.0
        };
        let descriptor = ParticleEmitterDescriptor {
            anchor: ParticleAnchor::World {
                position: [0.0, 0.0, -far],
            },
            visual,
            size_mode: Default::default(),
            blend: if additive {
                ParticleBlendMode::Additive
            } else {
                ParticleBlendMode::Alpha
            },
            softness_metres,
            lit: false,
            rate_per_second: 0.0,
            burst_count: 1,
            lifetime_seconds: [10.0; 2],
            velocity_min: [0.0; 3],
            velocity_max: [0.0; 3],
            acceleration: [0.0; 3],
            size_curve: vec![ParticleScalarKey {
                age: 0.0,
                value: size,
            }],
            color_curve: vec![ParticleColorKey {
                age: 0.0,
                color: GLOW,
            }],
            flipbook_frames_per_second: 0.0,
            seed: 1,
            max_particles: 1,
            visible: true,
            collision: None,
            motion: Default::default(),
            backdrop: false,
        };
        let frame = PresentationFrameDiff::from_ops(vec![PresentationOp::Particle {
            meta: PresentationOpMeta::new(0),
            op: ParticleProjectionOp::Emit {
                signal_id: "flame".to_owned(),
                descriptor,
            },
        }]);
        let issues = (harness.renderer).apply_presentation(&frame, &harness.resources, NO_ENTITIES);
        assert!(issues.is_empty(), "{issues:?}");
        harness.renderer.advance_effects(1.0 / 60.0, NO_ENTITIES);
    }
    let billboard = PresentationOp::Billboard {
        meta: PresentationOpMeta::new(1),
        op: match label {
            Some(descriptor) => BillboardProjectionOp::Create {
                handle: BillboardHandle::new(1),
                descriptor,
            },
            None => BillboardProjectionOp::Destroy {
                handle: BillboardHandle::new(1),
            },
        },
    };
    let frame = PresentationFrameDiff::from_ops(vec![billboard]);
    let issues = (harness.renderer).apply_presentation(&frame, &harness.resources, NO_ENTITIES);
    assert!(issues.is_empty(), "{issues:?}");
    let mut seen = harness.render(&camera([0.0; 3], 0.0, 0.0)).1;
    let drawn = harness.renderer.settings_readout().effective.antialiasing;
    if drawn == Antialiasing::Temporal {
        // Till nothing of the last scene is left in what it keeps.
        for _ in 0..12 {
            seen = harness.render(&camera([0.0; 3], 0.0, 0.0)).1;
        }
    }
    keep(
        &format!("{kind:?}-{far}-{walled}-{foggy}-{antialiasing:?}"),
        &seen,
    );
    let middle = pixel(&seen, WIDTH, WIDTH / 2, HEIGHT / 2);
    [0, 1, 2].map(|channel| srgb_linear(middle[channel]))
}

/// Each draws into other targets: one sample, four, and one beside motion.
const ANTIALIASING: [Antialiasing; 3] = [
    Antialiasing::Off,
    Antialiasing::Msaa4,
    Antialiasing::Temporal,
];

#[test]
fn what_blends_over_the_world_stands_in_the_fog_at_its_own_distance() {
    if refused_on_software(&mut scene(VolumetricFogQuality::Low), vec![medium(DENSE)]) {
        return;
    }
    let mut harness = Harness::new(options(VolumetricFogQuality::High));
    let mut drawn_by = None;
    let kinds = [(true, false), (true, true), (false, false), (false, true)]
        .map(|(additive, soft)| Blends::Particle { additive, soft })
        .into_iter()
        .chain([Blends::ParticleCube, Blends::Sprite, Blends::Pane])
        .chain([Blends::LateRig])
        .chain([false, true].map(|product| Blends::Cell { product }))
        .chain([BillboardLayer::DepthTested, BillboardLayer::Occluded].map(Blends::Label));
    for (antialiasing, kind) in ANTIALIASING
        .into_iter()
        .flat_map(|by| kinds.clone().map(move |kind| (by, kind)))
    {
        if drawn_by != Some(antialiasing) {
            // One that holds nothing made for another.
            drawn_by = Some(antialiasing);
            harness = Harness::new(options(VolumetricFogQuality::High));
        }
        for far in [1.0, 3.0] {
            let mut look = |kind, [walled, foggy]: [bool; 2]| {
                let place = (walled, foggy.then(|| medium(DENSE)));
                blended_in_fog(&mut harness, kind, far, place, antialiasing)
            };
            let bare = look(Some(kind), [false, false]);
            let over_wall = look(Some(kind), [true, true]);
            let over_nothing = look(Some(kind), [false, true]);
            let fog = look(None, [false, true]);
            // An added light leaves the fog behind it as it is; the rest
            // stand in place of it, before the fog between.
            let through = (-DENSE * far).exp();
            let before = match kind {
                Blends::Particle { additive: true, .. } => 1.0,
                _ => 1.0 - through,
            };
            for channel in 0..3 {
                let (wall, nothing) = (over_wall[channel], over_nothing[channel]);
                assert!(
                    (wall - nothing).abs() < 0.012,
                    "{kind:?} {far} m off, {antialiasing:?}: {over_wall:?} over a wall, {over_nothing:?} over nothing"
                );
                let expected = bare[channel] * through + fog[channel] * before;
                assert!(
                    (nothing - expected).abs() < 0.03,
                    "{kind:?} {far} m off, {antialiasing:?}: {over_nothing:?} and not {expected} in channel {channel}; bare {bare:?}, the fog {fog:?}"
                );
            }
        }
    }
}

/// A solid sprite or rig has the fog before it that a mesh there has, once, and
/// so from the first picture a renderer draws, which has no fog of an earlier
/// one to read.
#[test]
fn a_solid_sprite_or_rig_stands_in_the_fog_as_a_mesh_there_does() {
    if refused_on_software(&mut scene(VolumetricFogQuality::Low), vec![medium(DENSE)]) {
        return;
    }
    for antialiasing in ANTIALIASING {
        for far in [1.0, 3.0] {
            let look = |kind| {
                let mut fresh = Harness::new(options(VolumetricFogQuality::High));
                let place = (true, Some(medium(DENSE)));
                let kind = Some(Blends::Solid(kind));
                blended_in_fog(&mut fresh, kind, far, place, antialiasing)
            };
            let mesh = look(Solid::Mesh);
            for kind in [Solid::Sprite, Solid::Rig, Solid::BlockRig] {
                let seen = look(kind);
                assert!(
                    (0..3).all(|channel| (seen[channel] - mesh[channel]).abs() < 0.01),
                    "{kind:?} {far} m off, {antialiasing:?}: {seen:?}, and a mesh there {mesh:?}"
                );
            }
        }
    }
}

/// The same of the distance fog, which the finish lays over the picture: what
/// blends is behind the fog before it, over a wall that the fog hides and over
/// a background that the fog leaves alone.
#[test]
fn what_blends_over_the_world_stands_in_the_distance_fog_at_its_own_distance() {
    // Not the colour of anything in it.
    const AIR: [f32; 3] = [0.1, 0.3, 0.5];
    const THICK: f32 = 0.25;
    let mut harness = Harness::new(options(VolumetricFogQuality::Off));
    let mut drawn_by = None;
    let kinds = [(true, false), (true, true), (false, false), (false, true)]
        .map(|(additive, soft)| Blends::Particle { additive, soft })
        .into_iter()
        .chain([Blends::ParticleCube, Blends::Sprite, Blends::Pane])
        .chain([Blends::LateRig])
        .chain([false, true].map(|product| Blends::Cell { product }))
        .chain([BillboardLayer::DepthTested, BillboardLayer::Occluded].map(Blends::Label));
    for (antialiasing, kind) in ANTIALIASING
        .into_iter()
        .flat_map(|by| kinds.clone().map(move |kind| (by, kind)))
    {
        if drawn_by != Some(antialiasing) {
            // One that holds nothing made for another.
            drawn_by = Some(antialiasing);
            harness = Harness::new(options(VolumetricFogQuality::Off));
        }
        for far in [1.0, 3.0] {
            let mut look = |kind, [walled, foggy]: [bool; 2]| {
                let fog = foggy.then_some(RenderDiff::Environment(EnvironmentOp::SetFog {
                    fog: Some(FogDescriptor::Exponential {
                        color: AIR,
                        density: THICK,
                    }),
                }));
                blended_in_fog(&mut harness, kind, far, (walled, fog), antialiasing)
            };
            let bare = look(Some(kind), [false, false]);
            let over_wall = look(Some(kind), [true, true]);
            let over_nothing = look(Some(kind), [false, true]);
            let wall = look(None, [true, true]);
            let through = (-THICK * far).exp();
            // An added light has no fog of its own: the wall's stays, and over
            // the background there is none.
            let additive = matches!(kind, Blends::Particle { additive: true, .. });
            for channel in 0..3 {
                let own = bare[channel] * through;
                let before = AIR[channel] * (1.0 - through);
                let expected = if additive {
                    [own + wall[channel], own]
                } else {
                    [own + before; 2]
                };
                for (seen, expected, place) in [
                    (over_wall, expected[0], "a wall"),
                    (over_nothing, expected[1], "nothing"),
                ] {
                    assert!(
                        (seen[channel] - expected.min(1.0)).abs() < 0.015,
                        "{kind:?} {far} m off over {place}, {antialiasing:?}: {seen:?} and not {expected} in channel {channel}; bare {bare:?}, the wall {wall:?}"
                    );
                }
            }
        }
    }
}

/// Unlit panes of half cover, each a colour, how far off it is and how it is
/// turned, before an unlit wall of its own colour and distance, in linear
/// distance fog between 2 m and 6 m.
fn panes_in_fog(
    antialiasing: Antialiasing,
    (operator, exposure): (ToneMappingOperator, f32),
    air: [f32; 3],
    ([red, green, blue], wall): ([f32; 3], f32),
    panes: &[([f32; 3], f32, f32)],
) -> Vec<u8> {
    let mut options = options(VolumetricFogQuality::Off);
    options.settings.antialiasing = antialiasing;
    let mut harness = Harness::new(options);
    let samples = harness.renderer.samples();
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetFog {
            fog: Some(FogDescriptor::Linear {
                color: air,
                start: 2.0,
                end: 6.0,
            }),
        }),
        RenderDiff::Environment(EnvironmentOp::SetToneMapping {
            tone_mapping: ToneMappingDescriptor { operator, exposure },
        }),
    ];
    ops.push(RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            unlit: true,
            ..material("material/wall", [red, green, blue, 1.0], None)
        },
    });
    ops.push(static_mesh(
        "mesh/wall",
        box_mesh([-60.0, -60.0, -wall - 1.0], [60.0, 60.0, -wall], |_| 0),
        "material/wall",
    ));
    let place = transform([0.0; 3], 0.0, [1.0; 3]);
    ops.push(instance(30, None, "mesh/wall", place));
    for (handle, &([red, green, blue], far, yaw)) in (40..).zip(panes) {
        let (mesh, look) = (format!("mesh/{handle}"), format!("material/{handle}"));
        ops.push(RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                unlit: true,
                ..material(&look, [red, green, blue, 0.5], None)
            },
        });
        let half = 0.25 * far;
        let sheet = box_mesh([-half, -half, -0.01], [half, half, 0.0], |_| 0);
        ops.push(static_mesh(&mesh, sheet, &look));
        let place = transform([0.0, 0.0, -far], yaw, [1.0; 3]);
        ops.push(instance(handle, None, &mesh, place));
    }
    harness.apply(ops);
    let mut seen = Vec::new();
    for _ in 0..12 {
        seen = harness.render(&camera([0.0; 3], 0.0, 0.0)).1;
    }
    keep(
        &format!("panes-{}-{operator:?}-{antialiasing:?}", panes.len()),
        &seen,
    );
    seen
}

/// A black one that the fog hides.
const FAR_WALL: ([f32; 3], f32) = ([0.0; 3], 20.0);

/// A clear pane looks the same before a white wall that the fog hides as before
/// a black one, and with a wall just behind it the fog lies over both as over
/// one thing, whatever the tone mapping.
#[test]
fn what_the_fog_hides_takes_nothing_from_the_pane_before_it() {
    let white = [1.0; 3];
    for (antialiasing, toned) in ANTIALIASING.into_iter().flat_map(|by| {
        [
            (ToneMappingOperator::None, 1.0),
            (ToneMappingOperator::None, 2.0),
            (ToneMappingOperator::AcesFilmic, 1.0),
            (ToneMappingOperator::Neutral, 2.0),
        ]
        .map(move |toned| (by, toned))
    }) {
        let look = |wall, pane: f32| {
            let seen = panes_in_fog(antialiasing, toned, [0.0; 3], wall, &[(white, pane, 0.0)]);
            srgb_linear(pixel(&seen, WIDTH, WIDTH / 2, HEIGHT / 2)[1])
        };
        let [black, bright] = [[0.0; 3], white].map(|colour| look((colour, 20.0), 1.0));
        assert!(black > 0.3);
        assert!(
            (black - bright).abs() < 0.01,
            "{toned:?}, {antialiasing:?}: {black} before black and {bright} before white"
        );
        // Out of the fog, and where it leaves a half.
        let [bare, half] = [1.5, 4.0].map(|far| look(([0.3; 3], far + 0.01), far));
        assert!(
            (half - bare * 0.5).abs() < 0.02,
            "{toned:?}, {antialiasing:?}: {half} is not half of {bare}"
        );
    }
}

/// Of a clear red pane before a blue one that the fog hides, the red is left.
#[test]
fn fog_hides_the_colour_of_the_layer_behind_it_and_not_of_the_one_before() {
    let (red, blue) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let toned = [
        ToneMappingOperator::None,
        ToneMappingOperator::AcesFilmic,
        ToneMappingOperator::Neutral,
    ];
    for (antialiasing, operator) in ANTIALIASING
        .into_iter()
        .flat_map(|by| toned.map(move |operator| (by, operator)))
    {
        let look = |panes: &[_]| {
            let seen = panes_in_fog(antialiasing, (operator, 1.0), [0.0; 3], FAR_WALL, panes);
            let [r, g, b, _] = pixel(&seen, WIDTH, WIDTH / 2, HEIGHT / 2);
            [r, g, b].map(srgb_linear)
        };
        let clear = (red, 1.0, 0.0);
        let hidden = (blue, 8.0, 0.0);
        assert!(look(&[clear])[0] > 0.2);
        for (shown, alone, what) in [
            (look(&[clear, hidden]), look(&[clear]), "both"),
            (look(&[hidden]), [0.0; 3], "the hidden one"),
        ] {
            for channel in 0..3 {
                assert!(
                    (shown[channel] - alone[channel]).abs() < 0.02,
                    "{what}, {operator:?}, {antialiasing:?}: {shown:?} and not {alone:?}"
                );
            }
        }
    }
}

/// Black glass before a black wall that white fog hides has its edge in the
/// fog alone, and that is antialiased as any other.
#[test]
fn an_edge_that_only_the_fog_shows_is_antialiased() {
    let glass = ([0.0; 3], 1.0, 50.0);
    let none = (ToneMappingOperator::None, 1.0);
    let seen = panes_in_fog(Antialiasing::Msaa4, none, [1.0; 3], FAR_WALL, &[glass]);
    let light = |x, y| srgb_linear(pixel(&seen, WIDTH, x, y)[1]);
    assert!((light(WIDTH / 2, HEIGHT / 2) - 0.5).abs() < 0.02);
    assert!((light(2, 2) - 1.0).abs() < 0.02);
    let between = (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .filter(|&(x, y)| (0.55..0.95).contains(&light(x, y)))
        .count();
    assert!(between > 20, "{between} pixels of its edge lie between");
}

/// A label in the world goes into the fog that the picture shows, whatever its
/// tone mapping and exposure, and one over everything does not.
#[test]
fn a_label_deep_in_fog_shows_the_fog_and_one_on_top_shows_itself() {
    if refused_on_software(&mut scene(VolumetricFogQuality::Low), vec![medium(DENSE)]) {
        return;
    }
    const DEEP: f32 = 12.0;
    for (operator, exposure, adapts) in [
        (ToneMappingOperator::None, 1.0, false),
        (ToneMappingOperator::AcesFilmic, 4.0, false),
        (ToneMappingOperator::Neutral, 2.0, true),
    ] {
        let toned = vec![
            RenderDiff::Environment(EnvironmentOp::SetToneMapping {
                tone_mapping: ToneMappingDescriptor { operator, exposure },
            }),
            RenderDiff::Environment(EnvironmentOp::SetAutoExposure {
                auto_exposure: adapts.then_some(AutoExposureDescriptor {
                    speed: 2.0,
                    min_exposure: 0.01,
                    max_exposure: 100.0,
                    target_luminance: 0.05,
                }),
            }),
        ];
        let look = |layer: Option<BillboardLayer>, foggy: bool| {
            let mut harness = Harness::new(options(VolumetricFogQuality::High));
            let kind = layer.map(Blends::Label);
            blended_in_fog(
                &mut harness,
                kind,
                DEEP,
                (false, foggy.then(|| medium(DENSE))),
                Antialiasing::Off,
            );
            harness.apply(toned.clone());
            let seen = harness.render(&camera([0.0; 3], 0.0, 0.0)).1;
            keep(&format!("{operator:?}-{layer:?}-{foggy}"), &seen);
            let middle = pixel(&seen, WIDTH, WIDTH / 2, HEIGHT / 2);
            [0, 1, 2].map(|channel| srgb_linear(middle[channel]))
        };
        let fog = look(None, true);
        let deep = look(Some(BillboardLayer::DepthTested), true);
        let [on_top, own] =
            [true, false].map(|foggy| look(Some(BillboardLayer::AlwaysOnTop), foggy));
        for channel in 0..3 {
            assert!(
                (deep[channel] - fog[channel]).abs() < 0.03,
                "{operator:?}: the label is {deep:?} in the fog's {fog:?}"
            );
            assert!(
                (on_top[channel] - own[channel]).abs() < 0.01,
                "{operator:?}: over everything it is {on_top:?}, and {own:?} without fog"
            );
        }
    }
}
