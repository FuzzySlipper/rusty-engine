//! Cloud regions and volumetric clouds (`clouds.wgsl`, `sky.wgsl`
//! `fs_clouds_volumetric`): a region raises the sky's cloud where it stands
//! and nowhere else, is gone when removed, and shades the ground under it;
//! volumetric clouds draw where the flat layer does, but differently, and
//! off (or a software adapter, which refuses them) draws the flat layer
//! exactly; a sun below the horizon lights the side of a cloud facing it;
//! under a motion target they move with their drift. Same harness as `tests/screenshots.rs`.

mod support;

use render_host_contracts::RendererCameraProjection;
use render_model::*;
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

const NOON: [f32; 3] = [0.3, 1.0, -0.4];

/// A plain blue panorama over a dark ground, a grey ground plane, and a
/// noon sun that casts on it.
fn scene(clouds: VolumetricCloudsQuality) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            volumetric_clouds: clouds,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let (width, height) = (64, 32);
    let rgba: Vec<u8> = (0..width * height)
        .flat_map(|texel| {
            if texel / width < height / 2 {
                [90, 140, 220, 255]
            } else {
                [40, 40, 40, 255]
            }
        })
        .collect();
    let texture =
        harness
            .resources
            .texture("texture/sky", width, height, &rgba, TextureWrap::Clamp);
    harness.apply(vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                texture: "texture/sky".to_owned(),
                blend: None,
            }),
        }),
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.5, 0.5, 0.5, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-400.0, -1.0, -400.0], [400.0, 0.0, 400.0], |_| 0),
            "material/ground",
        ),
        instance(20, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.98, 0.92],
                intensity: 1.0,
                enabled: true,
                direction: NOON.map(|value| -value),
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ]);
    harness
}

fn layer(coverage: f32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetClouds {
        clouds: Some(CloudsDescriptor {
            coverage,
            drift: [0.0, 0.0],
            altitude: 1500.0,
            scale: 600.0,
            color: [1.0; 3],
            thickness: 0.0,
            kind: CloudKind::Cumulus,
            twilight_degrees: 0.0,
            pixel_metres: 0.0,
            shade_steps: 0,
            edge_sharpness: 0.0,
            detail_erosion: 0.0,
            ..Default::default()
        }),
    })
}

/// A storm over (x, z), `radius` metres across.
fn region(id: u32, center: [f32; 2], radius: f32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetCloudRegion {
        id,
        region: CloudRegionDescriptor {
            center,
            radius,
            coverage: 1.0,
            darkness: 0.5,
            drift: [0.0, 0.0],
            thickness: 0.0,
            kind: CloudKind::Cumulus,
            ..Default::default()
        },
    })
}

/// Up into the sky toward `yaw` degrees (0 faces -Z).
fn look_up(harness: &mut Harness, yaw: f64) -> Vec<u8> {
    harness.renderer.set_animation_time(2.0);
    harness.render(&camera([0.0, 1.0, 0.0], yaw, 25.0)).1
}

/// The share of pixels that changed against `bare`.
fn changed(bare: &[u8], with: &[u8]) -> f64 {
    let (pixels, changed) = bare
        .as_chunks::<4>()
        .0
        .iter()
        .zip(with.as_chunks::<4>().0)
        .fold((0, 0), |(pixels, changed), (a, b)| {
            let difference: i32 = (0..3)
                .map(|channel| (i32::from(a[channel]) - i32::from(b[channel])).abs())
                .sum();
            (pixels + 1, changed + usize::from(difference > 6))
        });
    changed as f64 / pixels as f64
}

#[test]
fn a_region_clouds_the_sky_where_it_stands_and_goes_when_removed() {
    let mut harness = scene(VolumetricCloudsQuality::Off);
    harness.apply(vec![layer(0.0)]);
    let (ahead, behind) = (look_up(&mut harness, 0.0), look_up(&mut harness, 180.0));
    // A storm 4 km ahead (-Z), 3 km across: under no layer coverage.
    harness.apply(vec![region(1, [0.0, -4000.0], 3000.0)]);
    let (stormy, clear) = (look_up(&mut harness, 0.0), look_up(&mut harness, 180.0));
    keep("ahead", &ahead);
    keep("stormy", &stormy);
    assert!(
        changed(&ahead, &stormy) > 0.05,
        "the storm clouds the sky ahead"
    );
    assert!(changed(&behind, &clear) < 0.01, "and nowhere else");
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::RemoveCloudRegion { id: 1 },
    )]);
    assert_eq!(
        look_up(&mut harness, 0.0),
        ahead,
        "removed, the sky is clear"
    );
}

#[test]
fn a_region_with_no_layer_still_draws_and_shades_the_ground_under_it() {
    let mut harness = scene(VolumetricCloudsQuality::Off);
    // Looking down on the ground from 60 m: the region stands where the
    // sun's rays from the view's left side cross the layer, 1500 m up
    // toward the sun, so it shades that side.
    let down = camera([0.0, 60.0, 0.0], 0.0, -70.0);
    let bare = harness.render(&down).1;
    let [x, y, z] = NOON;
    let rise = 1500.0 / y;
    harness.apply(vec![region(2, [-130.0 + x * rise, z * rise], 120.0)]);
    let shaded = harness.render(&down).1;
    let left = luminance(&shaded, 40..140, 0..80) - luminance(&bare, 40..140, 0..80);
    let right = luminance(&shaded, 40..140, 240..320) - luminance(&bare, 40..140, 240..320);
    assert!(left < -5.0, "the ground under the storm darkens: {left:.2}");
    assert!(right.abs() < 1.0, "the open ground does not: {right:.2}");
}

#[test]
fn volumetric_clouds_draw_where_the_flat_layer_does_but_differently_and_off_is_flat() {
    let render = |quality| {
        let mut harness = scene(quality);
        let bare = look_up(&mut harness, 0.0);
        harness.apply(vec![layer(0.55)]);
        (bare, look_up(&mut harness, 0.0), harness)
    };
    let (bare, flat, _) = render(VolumetricCloudsQuality::Off);
    let (bare_volumetric, volumetric, harness) = render(VolumetricCloudsQuality::Low);
    assert_eq!(
        bare, bare_volumetric,
        "without clouds the setting changes nothing"
    );
    assert!(changed(&bare, &flat) > 0.1, "the flat layer clouds the sky");
    // A software adapter refuses the raymarch (a GPU-only feature) and
    // draws the flat layer.
    if harness.renderer.settings_readout().volumetric_clouds
        == Some(render_wgpu::SettingRefusal::SoftwareAdapter)
    {
        assert_eq!(volumetric, flat, "refused, the flat layer draws");
        not_run::not_run("no volumetric clouds on this adapter");
        return;
    }
    assert!(
        changed(&bare, &volumetric) > 0.1,
        "so do the volumetric clouds"
    );
    assert!(
        changed(&flat, &volumetric) > 0.05,
        "but they draw differently"
    );
    assert!(
        harness
            .renderer
            .gpu_readout()
            .passes
            .iter()
            .any(|pass| pass.pass == "clouds"),
        "the volumetric clouds are timed as the clouds pass"
    );
}

#[test]
fn a_tower_and_a_sheet_rise_from_one_base_to_their_own_heights() {
    // A region 15 km ahead seen level from the ground: a 200 m stratus sheet
    // and a 6 km cumulonimbus tower, both from the layer's 1500 m altitude.
    let render = |kind: CloudKind, thickness: f32| {
        let mut harness = scene(VolumetricCloudsQuality::High);
        harness.apply(vec![layer(0.0)]);
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetCloudRegion {
                id: 1,
                region: CloudRegionDescriptor {
                    center: [0.0, -15_000.0],
                    radius: 4000.0,
                    coverage: 1.0,
                    darkness: 0.0,
                    drift: [0.0, 0.0],
                    kind,
                    thickness,
                    ..Default::default()
                },
            },
        )]);
        harness.renderer.set_animation_time(2.0);
        let image = harness.render(&camera([0.0, 1.0, 0.0], 0.0, 15.0)).1;
        let refused = harness
            .renderer
            .settings_readout()
            .volumetric_clouds
            .is_some();
        (image, refused)
    };
    let mut bare = scene(VolumetricCloudsQuality::High);
    bare.renderer.set_animation_time(2.0);
    let bare = bare.render(&camera([0.0, 1.0, 0.0], 0.0, 15.0)).1;
    let (sheet, refused) = render(CloudKind::Stratus, 200.0);
    if refused {
        // A software adapter draws the flat layer, which has no height.
        not_run::not_run("no volumetric clouds on this adapter");
        return;
    }
    let (tower, _) = render(CloudKind::Cumulonimbus, 6000.0);
    keep("sheet", &sheet);
    keep("tower", &tower);
    // The rows (top 0) across the middle third where the clouds changed the
    // sky by more than a thin edge.
    let clouded_rows = |with: &[u8]| -> Vec<u32> {
        (0..HEIGHT)
            .filter(|&row| {
                let changed = (WIDTH / 3..2 * WIDTH / 3)
                    .filter(|&column| {
                        let at = ((row * WIDTH + column) * 4) as usize;
                        (0..3)
                            .map(|c| (i32::from(bare[at + c]) - i32::from(with[at + c])).abs())
                            .sum::<i32>()
                            > 30
                    })
                    .count();
                changed * 4 > (WIDTH / 3) as usize
            })
            .collect()
    };
    let (sheet_rows, tower_rows) = (clouded_rows(&sheet), clouded_rows(&tower));
    assert!(
        !sheet_rows.is_empty() && !tower_rows.is_empty(),
        "both draw"
    );
    let top = |rows: &[u32]| *rows.iter().min().unwrap();
    let bottom = |rows: &[u32]| *rows.iter().max().unwrap();
    assert!(
        top(&tower_rows) + 30 < top(&sheet_rows),
        "the tower stands far higher than the sheet: tops at rows {} and {}",
        top(&tower_rows),
        top(&sheet_rows)
    );
    assert!(
        bottom(&tower_rows).abs_diff(bottom(&sheet_rows)) <= 6,
        "from one base: bottoms at rows {} and {}",
        bottom(&tower_rows),
        bottom(&sheet_rows)
    );
}

#[test]
fn a_sun_below_the_horizon_lights_the_side_of_a_tower_facing_it() {
    // The 6 km tower 15 km ahead, seen level, with the sky's sun 3° below
    // the horizon at `azimuth` degrees right of ahead, and the clouds lit
    // through `twilight` degrees.
    let render = |azimuth: f32, twilight: f32| {
        let mut harness = scene(VolumetricCloudsQuality::High);
        let (elevation, azimuth) = ((-3.0f32).to_radians(), azimuth.to_radians());
        harness.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetClouds {
                clouds: Some(CloudsDescriptor {
                    twilight_degrees: twilight,
                    pixel_metres: 0.0,
                    shade_steps: 0,
                    edge_sharpness: 0.0,
                    detail_erosion: 0.0,
                    ..match layer(0.0) {
                        RenderDiff::Environment(EnvironmentOp::SetClouds {
                            clouds: Some(clouds),
                        }) => clouds,
                        _ => unreachable!(),
                    }
                }),
            }),
            RenderDiff::Environment(EnvironmentOp::SetCloudRegion {
                id: 1,
                region: CloudRegionDescriptor {
                    center: [0.0, -15_000.0],
                    radius: 4000.0,
                    coverage: 1.0,
                    darkness: 0.0,
                    drift: [0.0, 0.0],
                    kind: CloudKind::Cumulonimbus,
                    thickness: 6000.0,
                    ..Default::default()
                },
            }),
            RenderDiff::Environment(EnvironmentOp::SetAtmosphere {
                atmosphere: Some(AtmosphereDescriptor {
                    sky_sun_direction: [
                        azimuth.sin() * elevation.cos(),
                        elevation.sin(),
                        -azimuth.cos() * elevation.cos(),
                    ],
                    sky_sun_color: [1.0, 0.75, 0.5],
                    sky_sun_intensity: 1.0,
                    ..Default::default()
                }),
            }),
        ]);
        harness.renderer.set_animation_time(2.0);
        let view = camera([0.0, 1.0, 0.0], 0.0, 15.0);
        let mut image = Vec::new();
        for _ in 0..4 {
            image = harness.render(&view).1;
        }
        let refused = harness
            .renderer
            .settings_readout()
            .volumetric_clouds
            .is_some();
        (image, refused)
    };
    let (left_lit, refused) = render(-70.0, 8.0);
    if refused {
        // A software adapter draws the flat layer, which has no sides.
        not_run::not_run("no volumetric clouds on this adapter");
        return;
    }
    let (right_lit, _) = render(70.0, 8.0);
    let (unlit, _) = render(-70.0, 0.0);
    keep("tower-sun-left", &left_lit);
    keep("tower-sun-right", &right_lit);
    // The tower stands over rows 55 to 112 (top 0) and columns 110 to 210.
    let left = |image: &[u8]| luminance(image, 55..112, 110..160);
    let right = |image: &[u8]| luminance(image, 55..112, 160..210);
    // Each side against itself under the other sun: the sky about the tower
    // is the same in both.
    assert!(
        left(&left_lit) > left(&right_lit) + 5.0,
        "a sun down to the left lights the left side: {:.1} {:.1}",
        left(&left_lit),
        left(&right_lit)
    );
    assert!(
        right(&right_lit) > right(&left_lit) + 5.0,
        "a sun down to the right lights the right side: {:.1} {:.1}",
        right(&right_lit),
        right(&left_lit)
    );
    assert!(
        left(&left_lit) > left(&unlit) + 10.0,
        "without a twilight that sun lights nothing: {:.1} {:.1}",
        left(&left_lit),
        left(&unlit)
    );
}

/// A drifting broken layer under High volumetric clouds.
fn drifting() -> Harness {
    let mut harness = scene(VolumetricCloudsQuality::High);
    require_hardware_adapter(&harness.gpu, "volumetric-cloud history");
    assert_eq!(
        harness.renderer.settings_readout().volumetric_clouds,
        None,
        "the hardware adapter draws volumetric clouds"
    );
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetClouds {
        clouds: Some(CloudsDescriptor {
            coverage: 0.5,
            drift: [12.0, 4.0],
            altitude: 1500.0,
            scale: 600.0,
            color: [1.0; 3],
            thickness: 0.0,
            kind: CloudKind::Cumulus,
            twilight_degrees: 0.0,
            pixel_metres: 0.0,
            shade_steps: 0,
            edge_sharpness: 0.0,
            detail_erosion: 0.0,
            ..Default::default()
        }),
    })]);
    harness
}

fn up_at(harness: &mut Harness, yaw: f64, time: f64) -> Vec<u8> {
    harness.renderer.set_animation_time(time);
    harness.render(&camera([0.0, 1.0, 0.0], yaw, 25.0)).1
}

/// A tool's capture between output frames, at the output's size (the
/// volumetric clouds key their history by camera and viewport, so it finds
/// the output's) or its own, leaves the clouds' history to the output: the
/// output frames of drifting clouds under a turning camera and native TAAU
/// draw exactly as they do without captures.
#[test]
#[ignore = "hardware-only cloud history sequence; run scripts/gpu-lane-temporal-tests.sh"]
fn a_capture_leaves_the_outputs_cloud_history_alone() {
    let mut alone = drifting();
    let temporal = RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
        settings: RendererSettingsDescriptor {
            antialiasing: Antialiasing::Temporal,
            volumetric_clouds: VolumetricCloudsQuality::Low,
            ..RendererSettingsDescriptor::DEFAULT
        },
    });
    alone.apply(vec![temporal.clone()]);
    let moments: Vec<_> = (0..5)
        .map(|frame| {
            (
                2.0 + f64::from(frame) / 30.0,
                camera([0.0, 1.0, 0.0], f64::from(frame) * 0.3, 25.0),
            )
        })
        .collect();
    let expected = output_frames_around_captures(&mut alone, &moments, None);
    for size in [(WIDTH, HEIGHT), (200, 120)] {
        let mut captured = drifting();
        captured.apply(vec![temporal.clone()]);
        let frames = output_frames_around_captures(&mut captured, &moments, Some(size));
        for (frame, (expected, drawn)) in expected.iter().zip(&frames).enumerate() {
            assert!(
                expected == drawn,
                "capture {size:?}, frame {frame}: the output's clouds moved {:.4} levels",
                mean_difference(expected, drawn)
            );
        }
    }
}

#[test]
#[ignore = "hardware-only cloud temporal sequence; run scripts/gpu-lane-temporal-tests.sh"]
fn drifting_clouds_hold_steady_from_frame_to_frame() {
    let mut harness = drifting();
    // Thirty frames a second for a second and a third: the clouds drift
    // 0.4 m a frame, a fraction of a reduced pixel at their 1.5 km.
    let frames: Vec<Vec<u8>> = (0..40)
        .map(|frame| up_at(&mut harness, 0.0, 2.0 + f64::from(frame) / 30.0))
        .collect();
    let flicker = (10..39)
        .map(|frame| mean_difference(&frames[frame], &frames[frame + 1]))
        .fold(0.0f64, f64::max);
    assert!(
        flicker < 0.3,
        "drifting clouds change at most {flicker:.3} levels from frame to frame"
    );
    assert!(
        mean_difference(&frames[0], &frames[39]) > 0.0,
        "while they do drift"
    );
}

#[test]
#[ignore = "hardware-only cloud temporal sequence; run scripts/gpu-lane-temporal-tests.sh"]
fn a_turning_camera_leaves_no_trails_and_a_cut_starts_afresh() {
    let mut turning = drifting();
    // The clouds held (time still) while the camera turns 0.3° a frame for
    // 40 frames; then the same final view held still as long.
    let mut last = Vec::new();
    for frame in 0..=40 {
        last = up_at(&mut turning, 12.0 - 0.3 * f64::from(40 - frame), 2.0);
    }
    let mut still = drifting();
    let mut settled = Vec::new();
    for _ in 0..=40 {
        settled = up_at(&mut still, 12.0, 2.0);
    }
    keep("turning", &last);
    keep("settled", &settled);
    let trailing = mean_difference(&last, &settled);
    assert!(
        trailing < 1.5,
        "turning, the clouds match the still view without trails: {trailing:.3} levels apart"
    );
    // A 100 m jump drops the history: the first frame there is a fresh
    // renderer's.
    turning.renderer.set_animation_time(2.0);
    let cut = turning.render(&camera([100.0, 1.0, 0.0], 12.0, 25.0)).1;
    let mut fresh = drifting();
    fresh.renderer.set_animation_time(2.0);
    assert_eq!(
        cut,
        fresh.render(&camera([100.0, 1.0, 0.0], 12.0, 25.0)).1,
        "no history crosses a cut"
    );
}

#[test]
#[ignore = "hardware-only cloud motion sequence; run scripts/gpu-lane-temporal-tests.sh"]
fn drifting_volumetric_clouds_move_on_a_still_camera() {
    let mut harness = drifting();
    harness
        .renderer
        .set_overlay_shown(render_wgpu::OverlayShown {
            motion: true,
            ..Default::default()
        });
    // The motion view: x right in render pixels, `0.5 + px / 32` as red.
    let rightward = |rgba: &[u8], limit: f32| {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| (f32::from(pixel[0]) / 255.0 - 0.5) * 32.0 > limit)
            .count()
    };
    up_at(&mut harness, 0.0, 2.0);
    let held = up_at(&mut harness, 0.0, 2.0);
    assert_eq!(rightward(&held, 0.2), 0, "a held time holds");
    // Ten seconds on, the clouds 1.5 km up drift 120 m east: right.
    let drifted = up_at(&mut harness, 0.0, 12.0);
    let moved = rightward(&drifted, 1.0);
    let total = drifted.len() / 4;
    assert!(
        moved > total / 20,
        "the clouds drift right: {moved} of {total}"
    );
    let leftward = drifted
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| (f32::from(pixel[0]) / 255.0 - 0.5) * 32.0 < -0.3)
        .count();
    assert_eq!(leftward, 0, "nothing drifts left");
}

/// A tall broken cumulonimbus layer, 2 km thick, with this edge sharpness
/// and detail erosion (0, 0: the defaults).
fn towering(edge_sharpness: f32, detail_erosion: f32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetClouds {
        clouds: Some(CloudsDescriptor {
            coverage: 0.6,
            drift: [0.0, 0.0],
            altitude: 1500.0,
            scale: 600.0,
            color: [1.0; 3],
            thickness: 2000.0,
            kind: CloudKind::Cumulonimbus,
            twilight_degrees: 0.0,
            pixel_metres: 0.0,
            shade_steps: 0,
            edge_sharpness,
            detail_erosion,
            ..Default::default()
        }),
    })
}

/// The root mean square luminance step between neighbouring pixels across
/// `rgba` (`width` wide): how crisp its edges and how fine its detail.
fn crispness(rgba: &[u8], width: usize) -> f64 {
    let luma: Vec<f64> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]))
        .collect();
    let height = luma.len() / width;
    let mut total = 0.0;
    for row in 0..height - 1 {
        for column in 0..width - 1 {
            let at = row * width + column;
            total += (luma[at + 1] - luma[at]).powi(2) + (luma[at + width] - luma[at]).powi(2);
        }
    }
    (total / ((width - 1) * (height - 1)) as f64).sqrt()
}

#[test]
#[ignore = "hardware-only volumetric-cloud edge visual test; run scripts/gpu-lane-temporal-tests.sh"]
fn sharper_edges_crisp_the_volumetric_rims_and_erosion_wears_them() {
    const SIZE: (u32, u32) = (1920, 1080);
    // Up into the layer at 1080p, settled over its history.
    let render = |quality, clouds: RenderDiff| {
        let mut harness = scene(quality);
        require_hardware_adapter(&harness.gpu, "volumetric-cloud edges");
        let samples = harness.renderer.samples();
        harness.target = render_wgpu::OffscreenTarget::new(&harness.gpu, SIZE.0, SIZE.1, samples);
        harness.apply(vec![clouds]);
        harness.renderer.set_animation_time(2.0);
        let view = camera([0.0, 1.0, 0.0], 30.0, 20.0);
        for _ in 0..24 {
            harness.render(&view);
        }
        harness.render(&view).1
    };
    let keep_sized = |name: &str, rgba: &[u8]| {
        if let Some(directory) = std::env::var_os("RENDER_WGPU_TEST_IMAGES") {
            let png = render_wgpu::encode_png(SIZE.0, SIZE.1, rgba).expect("png");
            std::fs::write(
                std::path::Path::new(&directory).join(format!("{name}.png")),
                png,
            )
            .expect("write");
        }
    };
    for quality in [VolumetricCloudsQuality::Low, VolumetricCloudsQuality::High] {
        let plain = render(quality, towering(0.0, 0.0));
        assert_eq!(
            plain,
            render(quality, towering(3.0, 0.55)),
            "{quality:?}: 0 takes the default sharpness, 3, and erosion, 0.55"
        );
        let soft = render(quality, towering(1.0, 0.0));
        let sharp = render(quality, towering(8.0, 0.0));
        let whole = render(quality, towering(0.0, 0.05));
        let worn = render(quality, towering(0.0, 1.0));
        let name = format!("{quality:?}").to_lowercase();
        keep_sized(&format!("edges-{name}-default"), &plain);
        keep_sized(&format!("edges-{name}-sharpness-1"), &soft);
        keep_sized(&format!("edges-{name}-sharpness-8"), &sharp);
        keep_sized(&format!("edges-{name}-erosion-1"), &worn);
        let crisp = |rgba: &[u8]| crispness(rgba, SIZE.0 as usize);
        assert!(
            crisp(&sharp) > crisp(&soft) * 1.05,
            "{quality:?}: a sharper edge crisps the rims: {:.3} against {:.3}",
            crisp(&sharp),
            crisp(&soft)
        );
        assert!(
            crisp(&worn) > crisp(&whole) && mean_difference(&worn, &whole) > 1.0,
            "{quality:?}: erosion breaks the rims into finer detail: {:.3} against {:.3}",
            crisp(&worn),
            crisp(&whole)
        );
    }
}

/// A changed wind turns the clouds from where they are: having drifted 800 m,
/// however they came to, they look the same.
#[test]
fn clouds_stand_where_they_have_drifted() {
    for quality in [VolumetricCloudsQuality::Off, VolumetricCloudsQuality::High] {
        let render = |drift, drifted, since| {
            let mut harness = scene(quality);
            harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetClouds {
                clouds: Some(CloudsDescriptor {
                    coverage: 0.5,
                    drift,
                    drifted,
                    since,
                    ..CloudsDescriptor::default()
                }),
            })]);
            harness.renderer.set_presentation_time(100.0);
            harness.render(&camera([0.0, 1.0, 0.0], 0.0, 25.0)).1
        };
        let blown = render([8.0, 0.0], [0.0; 2], 0.0);
        assert_eq!(blown, render([8.0, 0.0], [720.0, 0.0], 90.0), "{quality:?}");
        assert!(
            mean_difference(&blown, &render([8.0, 0.0], [0.0; 2], 100.0)) > 1.0,
            "{quality:?}: elsewhere they look otherwise"
        );
    }
}

/// The light in the clouds is whole from the first frame: the next ones do
/// not cross over to it from none.
#[test]
fn the_first_frames_are_lit_as_the_later_ones() {
    let mut harness = scene(VolumetricCloudsQuality::High);
    harness.apply(vec![layer(0.6)]);
    let view = camera([0.0, 1.0, 0.0], 0.0, 25.0);
    let mean = |image: &[u8]| luminance(image, 0..HEIGHT, 0..WIDTH);
    let first = mean(&harness.render(&view).1);
    for frame in 1..8 {
        let next = mean(&harness.render(&view).1);
        assert!(
            (next - first).abs() < 1.0,
            "frame {frame}: {next:.2} against {first:.2}"
        );
    }
}

/// A storm's rain hangs before the land behind it, and the land before the
/// rain covers it.
#[test]
fn rain_stands_before_the_land_behind_it_and_behind_the_land_before_it() {
    let render = |rain, wall: f32| {
        let mut harness = scene(VolumetricCloudsQuality::High);
        harness.apply(vec![
            static_mesh(
                "mesh/wall",
                box_mesh([-9000.0, 0.0, -1.0], [9000.0, 900.0, 0.0], |_| 0),
                "material/ground",
            ),
            instance(
                21,
                None,
                "mesh/wall",
                transform([0.0, 0.0, -wall], 0.0, [1.0; 3]),
            ),
            RenderDiff::Environment(EnvironmentOp::SetCloudRegion {
                id: 1,
                region: CloudRegionDescriptor {
                    center: [0.0, -9_000.0],
                    radius: 4_000.0,
                    coverage: 1.0,
                    kind: CloudKind::Cumulonimbus,
                    thickness: 8_000.0,
                    rain,
                    ..CloudRegionDescriptor::default()
                },
            }),
        ]);
        let mut view = camera([0.0, 2.0, 0.0], 0.0, 0.0);
        if let RendererCameraProjection::Perspective { far, .. } = &mut view.projection {
            *far = 30_000.0;
        }
        let mut image = Vec::new();
        for _ in 0..4 {
            image = harness.render(&view).1;
        }
        let refused = harness.renderer.settings_readout().volumetric_clouds;
        (image, refused.is_some())
    };
    // The wall about the middle of the picture, over the horizon.
    let wall = |image: &[u8]| luminance(image, HEIGHT / 2 - 6..HEIGHT / 2 - 2, 120..200);
    let (dry, refused) = render(0.0, 16_000.0);
    if refused {
        // A software adapter draws the flat layer, which rains nowhere.
        not_run::not_run("no volumetric clouds on this adapter");
        return;
    }
    let (wet, _) = render(1.0, 16_000.0);
    keep("rain-before-the-wall", &wet);
    assert!(
        (wall(&wet) - wall(&dry)).abs() > 4.0,
        "rain 9 km off dims a wall 16 km off: {:.1} {:.1}",
        wall(&wet),
        wall(&dry)
    );
    let (near_dry, _) = render(0.0, 1_500.0);
    let (near_wet, _) = render(1.0, 1_500.0);
    assert!(
        (wall(&near_wet) - wall(&near_dry)).abs() < 1.0,
        "and leaves one 1.5 km off: {:.1} {:.1}",
        wall(&near_wet),
        wall(&near_dry)
    );
}

/// A storm past everything a view can meet changes nothing in it: neither
/// its sky, whose march would take longer steps over a taller storm, nor the
/// ground's shade.
/// Inside a white cloud, black land that ends against the sky is not seen, nor
/// is its edge: the cloud before it is as thick there as about it.
#[test]
fn a_skyline_behind_a_cloud_draws_no_line_through_it() {
    for (antialiasing, turn) in [
        (Antialiasing::Off, 0.0),
        (Antialiasing::Msaa4, 0.0),
        (Antialiasing::Msaa4, 0.2),
        (Antialiasing::Temporal, 0.0),
    ] {
        let mut harness = scene(VolumetricCloudsQuality::High);
        let mut options = harness.renderer.options();
        options.settings.antialiasing = antialiasing;
        harness.renderer.set_options(options);
        let samples = harness.renderer.samples();
        harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
        harness.apply(coloured_mesh(
            "land",
            box_mesh([-60e3, -1.0, -60e3], [60e3, 0.0, 60e3], |_| 0),
            [0.0, 0.0, 0.0, 1.0],
        ));
        let place = transform([0.0, 1.0, 0.0], 0.0, [1.0; 3]);
        harness.apply(vec![
            instance(21, None, "mesh/land", place),
            RenderDiff::Environment(EnvironmentOp::SetClouds {
                clouds: Some(CloudsDescriptor {
                    coverage: 1.0,
                    altitude: 1_100.0,
                    scale: 1_200.0,
                    thickness: 1_500.0,
                    kind: CloudKind::Stratus,
                    ..Default::default()
                }),
            }),
        ]);
        let mut image = Vec::new();
        for frame in 0..24 {
            let mut view = camera([0.0, 1_750.0, 0.0], turn * f64::from(frame), 0.0);
            if let RendererCameraProjection::Perspective { far, .. } = &mut view.projection {
                *far = 200_000.0;
            }
            image = harness.render(&view).1;
        }
        if harness
            .renderer
            .settings_readout()
            .volumetric_clouds
            .is_some()
        {
            // A software adapter draws the flat layer, behind the land.
            return;
        }
        keep(&format!("skyline-{antialiasing:?}-{turn}"), &image);
        let row = |row| luminance(&image, row..row + 1, 0..WIDTH);
        let skyline = HEIGHT / 2..HEIGHT / 2 + 12;
        assert!(row(HEIGHT / 2) > 120.0, "the cloud hides the land");
        for at in skyline {
            let about = row(at - 5).min(row(at + 5));
            assert!(
                row(at) > about - 1.0,
                "{antialiasing:?}, turning {turn}: row {at} is {:.1} between {:.1} and {:.1}",
                row(at),
                row(at - 5),
                row(at + 5)
            );
        }
    }
}

#[test]
fn a_storm_beyond_the_horizon_leaves_the_sky_here_as_it_was() {
    for quality in [
        VolumetricCloudsQuality::Off,
        VolumetricCloudsQuality::Low,
        VolumetricCloudsQuality::High,
    ] {
        // Each from its first frame: the march filters over frames.
        let sky = |storm: Option<RenderDiff>| {
            let mut harness = scene(quality);
            harness.apply(std::iter::once(layer(0.5)).chain(storm).collect());
            look_up(&mut harness, 0.0)
        };
        let mut storm = region(1, [0.0, -400_000.0], 35_000.0);
        if let RenderDiff::Environment(EnvironmentOp::SetCloudRegion { region, .. }) = &mut storm {
            region.thickness = 9000.0;
        }
        assert_eq!(
            differing_pixels(&sky(None), &sky(Some(storm))),
            0,
            "{quality:?}"
        );
    }
}

/// A storm 20 km ahead over `radius` metres and so tall, seen level.
fn grown(harness: &mut Harness, height: f32, radius: f32) -> Vec<u8> {
    let mut storm = region(3, [0.0, -20_000.0], radius);
    if let RenderDiff::Environment(EnvironmentOp::SetCloudRegion { region, .. }) = &mut storm {
        region.kind = CloudKind::Cumulonimbus;
        region.thickness = height;
    }
    harness.apply(vec![storm]);
    // The light and the march settle.
    let mut image = Vec::new();
    for _ in 0..60 {
        image = harness.render(&camera([0.0, 1.0, 0.0], 0.0, 20.0)).1;
    }
    image
}

#[test]
fn a_storm_that_grew_tall_has_the_anvil_of_one_placed_tall() {
    let start = || {
        let mut harness = scene(VolumetricCloudsQuality::High);
        harness.apply(vec![layer(0.0)]);
        harness.renderer.set_animation_time(2.0);
        harness
    };
    let placed = grown(&mut start(), 10_000.0, 7500.0);
    let mut growing = start();
    let small = grown(&mut growing, 4000.0, 3000.0);
    if (growing.renderer.settings_readout().volumetric_clouds).is_some() {
        // A software adapter draws the flat layer, which has no anvils.
        not_run::not_run("no volumetric clouds on this adapter");
        return;
    }
    let grew = grown(&mut growing, 10_000.0, 7500.0);
    keep("storm-placed", &placed);
    keep("storm-grew", &grew);
    // Against how much growing changed; two runs of one storm differ by the
    // march's settling noise, some 1/30 of that.
    let apart = |a: &[u8], b: &[u8]| -> f64 {
        let sum: u64 = (a.iter().zip(b))
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / a.len() as f64
    };
    let grown_by = apart(&small, &grew);
    assert!(grown_by > 1.0, "it grew: {grown_by}");
    let from_placed = apart(&placed, &grew);
    assert!(from_placed < grown_by / 12.0, "{from_placed} of {grown_by}");
    // And back: as it was before it grew.
    let shrunk = grown(&mut growing, 4000.0, 3000.0);
    let from_small = apart(&small, &shrunk);
    assert!(from_small < grown_by / 12.0, "{from_small} of {grown_by}");
}

/// The same sky from an origin a kilometre up, then from one above the clouds'
/// base: their thickness, their detail, the ice over them, the twilight on
/// them and their shade are where they were in the world.
#[test]
fn clouds_stand_at_their_heights_in_the_world_wherever_the_origin_is() {
    let views = |quality, own_layer: bool, twilight: bool, up: f32| {
        let mut harness = scene(quality);
        let mut storm = region(1, [0.0, -9000.0], 4000.0);
        if let RenderDiff::Environment(EnvironmentOp::SetCloudRegion { region, .. }) = &mut storm {
            region.ground = -up;
            region.rain = 0.8;
        }
        harness.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetClouds {
                clouds: own_layer.then(|| CloudsDescriptor {
                    coverage: 0.4,
                    altitude: 1500.0 - up,
                    ground: -up,
                    wisps: 0.7,
                    twilight_degrees: 12.0,
                    ..Default::default()
                }),
            }),
            storm,
            RenderDiff::Destroy {
                handle: RenderHandle::new(20),
            },
            instance(
                21,
                None,
                "mesh/ground",
                transform([0.0, -up, 0.0], 0.0, [1.0; 3]),
            ),
        ]);
        if twilight {
            harness.apply(vec![RenderDiff::Environment(
                EnvironmentOp::SetAtmosphere {
                    atmosphere: Some(AtmosphereDescriptor {
                        sky_sun_direction: [0.2, -0.05, -0.97],
                        sky_sun_color: [1.0, 0.75, 0.5],
                        sky_sun_intensity: 1.0,
                        ..Default::default()
                    }),
                },
            )]);
        }
        harness.renderer.set_animation_time(2.0);
        [25.0, -30.0].map(|pitch| {
            let eye = [0.0, 1.0 - f64::from(up), 0.0];
            harness.render(&camera(eye, 0.0, pitch)).1
        })
    };
    for quality in [VolumetricCloudsQuality::Off, VolumetricCloudsQuality::High] {
        for (own_layer, twilight) in [(true, false), (true, true), (false, false)] {
            let there = views(quality, own_layer, twilight, 0.0);
            for up in [1024.0, 2048.0] {
                let here = views(quality, own_layer, twilight, up);
                for (view, (there, here)) in there.iter().zip(&here).enumerate() {
                    let apart = changed(there, here);
                    assert!(
                        apart < 0.005,
                        "{quality:?}, layer {own_layer}, twilight {twilight}, origin {up} m up, view {view}: {apart} of it differs"
                    );
                }
            }
        }
    }
}

/// The world's origin moves 512 m up between two frames of a running game:
/// the next frame draws the sky and the shade the last one did.
#[test]
fn an_origin_that_moves_up_leaves_no_trace_in_the_next_frame() {
    let mut harness = scene(VolumetricCloudsQuality::High);
    let mut settled = Vec::new();
    for (up, frames) in [(0.0, 60), (512.0, 1)] {
        let mut storm = region(1, [0.0, -9000.0], 4000.0);
        if let RenderDiff::Environment(EnvironmentOp::SetCloudRegion { region, .. }) = &mut storm {
            region.ground = -up;
        }
        harness.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetClouds {
                clouds: Some(CloudsDescriptor {
                    coverage: 0.5,
                    altitude: 1500.0 - up,
                    ground: -up,
                    ..Default::default()
                }),
            }),
            storm,
            RenderDiff::Destroy {
                handle: RenderHandle::new(20),
            },
            instance(
                20,
                None,
                "mesh/ground",
                transform([0.0, -up, 0.0], 0.0, [1.0; 3]),
            ),
        ]);
        harness.renderer.set_animation_time(2.0);
        let view = camera([0.0, 40.0 - f64::from(up), 0.0], 0.0, 0.0);
        for _ in 0..frames {
            settled.push(harness.render(&view).1);
        }
    }
    let [.., before, last, moved] = settled.as_slice() else {
        unreachable!()
    };
    keep("origin-before", last);
    keep("origin-after", moved);
    let (still, moved) = (changed(before, last), changed(last, moved));
    assert!(
        moved < still + 0.005,
        "{moved} of the picture changed as the origin moved, {still} the frame before"
    );
}

/// How far ahead `thunder`'s storm stands, and how tall it is.
const STORM: f32 = -15_000.0;
const TALL: f32 = 9_000.0;
const QUALITIES: [VolumetricCloudsQuality; 3] = [
    VolumetricCloudsQuality::Off,
    VolumetricCloudsQuality::Low,
    VolumetricCloudsQuality::High,
];

/// A storm 15 km ahead under a thin layer, whose own lightning is `glow`.
fn storm(glow: [f32; 3]) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetCloudRegion {
        id: 1,
        region: CloudRegionDescriptor {
            center: [0.0, STORM],
            radius: 6_000.0,
            coverage: 1.0,
            darkness: 0.5,
            kind: CloudKind::Cumulonimbus,
            thickness: TALL,
            glow,
            ..CloudRegionDescriptor::default()
        },
    })
}

fn thunder(clouds: VolumetricCloudsQuality) -> Harness {
    let mut harness = scene(clouds);
    harness.apply(vec![layer(0.2), storm([0.0; 3])]);
    harness
}

/// A light within the clouds, `place` metres ahead of the storm's middle.
fn light(id: u32, place: f32, height: f32, color: [f32; 3]) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetCloudLight {
        id,
        light: CloudLightDescriptor {
            center: [0.0, STORM + place],
            height,
            reach: 6_000.0,
            color,
            ground: 0.0,
        },
    })
}

fn no_light(id: u32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::RemoveCloudLight { id })
}

const FLASH: [f32; 3] = [6.0, 7.0, 9.0];

/// `count` frames of the storm, 30 a second, with `changes` made before the
/// frames they name.
fn storm_frames(
    harness: &mut Harness,
    count: usize,
    mut changes: Vec<(usize, Vec<RenderDiff>)>,
) -> Vec<Vec<u8>> {
    let view = camera([0.0, 1.0, 0.0], 0.0, 18.0);
    (0..count)
        .map(|frame| {
            for (_, diffs) in changes.extract_if(.., |(at, _)| *at == frame) {
                harness.apply(diffs);
            }
            harness
                .renderer
                .set_animation_time(2.0 + frame as f64 / 30.0);
            harness.render(&view).1
        })
        .collect()
}

/// A flash is seen for the frames it is set, brighter only where the cloud
/// is, and the frames after it are those of a sky that never had one.
#[test]
fn a_light_within_a_cloud_is_seen_while_it_is_set_and_leaves_nothing() {
    for quality in QUALITIES {
        let calm = storm_frames(&mut thunder(quality), 9, Vec::new());
        let flash = storm_frames(
            &mut thunder(quality),
            9,
            vec![
                (2, vec![light(7, 0.0, 0.0, FLASH)]),
                (4, vec![light(7, 0.0, 0.0, [0.0; 3])]),
                (
                    5,
                    vec![light(7, 0.0, 0.0, FLASH), light(8, 900.0, 0.0, FLASH)],
                ),
                (6, vec![no_light(7)]),
                (7, vec![no_light(8)]),
            ],
        );
        for (frame, (calm, flash)) in calm.iter().zip(&flash).enumerate() {
            if ![2, 3, 5, 6].contains(&frame) {
                assert!(
                    calm == flash,
                    "{quality:?}, frame {frame}: {:.4} levels apart",
                    mean_difference(calm, flash)
                );
                continue;
            }
            let lit = changed(calm, flash);
            assert!(
                lit > 0.01 && lit < 0.7,
                "{quality:?}, frame {frame}: {lit:.3} of the picture is lit"
            );
            // A software adapter rounds a pixel here and there by one.
            let taken = (calm.iter().zip(flash))
                .map(|(calm, flash)| calm.saturating_sub(*flash))
                .max();
            assert!(
                taken < Some(2),
                "{quality:?}, frame {frame}: {taken:?} levels darker"
            );
        }
    }
}

/// A storm's own `glow` is such a light: it goes as it came, and nothing that
/// is made over frames holds it.
#[test]
fn a_storms_glow_leaves_nothing_either() {
    for quality in QUALITIES {
        let calm = storm_frames(&mut thunder(quality), 7, Vec::new());
        let glowed = storm_frames(
            &mut thunder(quality),
            7,
            vec![(2, vec![storm(FLASH)]), (4, vec![storm([0.0; 3])])],
        );
        assert!(changed(&calm[3], &glowed[3]) > 0.01, "{quality:?}");
        for frame in [0, 1, 4, 5, 6] {
            assert!(calm[frame] == glowed[frame], "{quality:?}, frame {frame}");
        }
    }
}

#[test]
fn a_light_without_a_height_stands_in_the_middle_of_the_cloud() {
    let drawn = |quality, height| {
        let lit = vec![(0, vec![light(7, 0.0, height, FLASH)])];
        storm_frames(&mut thunder(quality), 1, lit).remove(0)
    };
    // `layer`'s altitude, and the middle of the storm above it.
    for (quality, middle) in [
        (VolumetricCloudsQuality::Off, 1500.0),
        (VolumetricCloudsQuality::Low, 1500.0 + 0.38 * TALL),
    ] {
        let harness = scene(quality);
        if harness
            .renderer
            .settings_readout()
            .volumetric_clouds
            .is_some()
        {
            not_run::not_run("no volumetric clouds on this adapter");
            return;
        }
        let own = drawn(quality, 0.0);
        assert!(own == drawn(quality, middle), "{quality:?}");
        assert!(own != drawn(quality, middle + 3_000.0), "{quality:?}");
    }
}

/// Eight are drawn, the first by id; one that is black counts for none.
#[test]
fn a_ninth_light_waits_for_one_of_the_eight() {
    let away = |id| light(id, -4e6, 2_000.0, FLASH);
    let drawn = |lights: Vec<RenderDiff>| {
        let mut harness = thunder(VolumetricCloudsQuality::Low);
        storm_frames(&mut harness, 1, vec![(0, lights)]).remove(0)
    };
    let calm = drawn(Vec::new());
    let ninth = || light(20, 0.0, 0.0, FLASH);
    assert!(calm == drawn((1..=8).map(away).chain([ninth()]).collect()));
    let black = light(8, 0.0, 0.0, [0.0; 3]);
    let lit = drawn((1..=7).map(away).chain([black, ninth()]).collect());
    assert!(changed(&calm, &lit) > 0.01);
}

/// A temporal stage starts the lit cloud anew in the frame after a flash, so
/// it does not fade out of its history.
#[test]
#[ignore = "hardware-only cloud temporal sequence; run scripts/gpu-lane-temporal-tests.sh"]
fn a_flash_fades_out_of_no_temporal_stage() {
    let frames = |quality, flash: std::ops::Range<usize>| {
        let mut harness = thunder(quality);
        require_hardware_adapter(&harness.gpu, "volumetric-cloud history");
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetRendererSettings {
                settings: RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Temporal,
                    volumetric_clouds: quality,
                    ..RendererSettingsDescriptor::DEFAULT
                },
            },
        )]);
        let view = camera([0.0, 1.0, 0.0], 0.0, 18.0);
        let mut drawn = Vec::new();
        for frame in 0..24 {
            if frame == flash.start {
                harness.apply(vec![light(7, 0.0, 0.0, FLASH)]);
            } else if frame == flash.end {
                harness.apply(vec![no_light(7)]);
            }
            let moment = (2.0 + frame as f64 / 30.0, view.clone());
            harness.renderer.set_animation_time(moment.0);
            (harness.renderer).set_view_composition(&composition_of(moment.1), moment.0);
            (harness.renderer).render_view_composition(&harness.target, moment.0);
            drawn.push(harness.target.read_rgba(&harness.gpu));
        }
        drawn
    };
    for quality in QUALITIES {
        let calm = frames(quality, 99..99);
        let flash = frames(quality, 16..20);
        assert!(calm[15] == flash[15], "{quality:?}: alike before it");
        // Cloud drawn anew has its own grain, as much darker as brighter: the
        // light left is what the picture is brighter by over all.
        let light = |rgba: &[u8]| rgba.iter().map(|&byte| f64::from(byte)).sum::<f64>();
        let more =
            |frame: usize| (light(&flash[frame]) - light(&calm[frame])) / calm[frame].len() as f64;
        let [lit, left, later] = [19, 20, 22].map(more);
        println!("{quality:?}: {lit:.3} levels brighter, then {left:.4}, {later:.4}");
        assert!(lit > 0.3, "{quality:?}: {lit:.3} levels of light");
        // Far off, the flat layer is a band on the horizon, whose edge with
        // the ground the stage smooths over frames as any other.
        let most = if quality == VolumetricCloudsQuality::Off {
            0.08
        } else {
            0.02
        };
        for left in [left, later] {
            assert!(left < most * lit, "{quality:?}: {left:.4} of {lit:.3} left");
        }
    }
}
