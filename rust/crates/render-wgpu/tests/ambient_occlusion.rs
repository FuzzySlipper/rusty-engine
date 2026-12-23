//! Screen-space ambient occlusion (#9510) on a real headless device: the two
//! paths darken the ambient light where geometry meets, agree with each
//! other, leave open surfaces alone, fall back cleanly, and report their
//! GPU time through the pass timers. Same harness, tolerance and blessing as
//! `tests/screenshots.rs` (`RENDER_WGPU_BLESS=1` rewrites the references).
//! Needs a wgpu adapter: CI uses `WGPU_BACKEND=vulkan` with llvmpipe.

mod support;

use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_wgpu::{AmbientOcclusionPath, RendererOptions};
use support::*;

const FLOOR: &str = "static-mesh/ao-floor";
const CRATE: &str = "static-mesh/ao-crate";
const WALL: &str = "static-mesh/ao-wall";
const MATERIAL: &str = "material/ao-plaster";

fn options(path: AmbientOcclusionPath, strength: f32) -> RendererOptions {
    RendererOptions {
        settings: RendererSettingsDescriptor {
            ambient_occlusion: match path {
                AmbientOcclusionPath::Off => AmbientOcclusionMode::Disabled,
                AmbientOcclusionPath::Compute | AmbientOcclusionPath::Raster => {
                    AmbientOcclusionMode::ScreenSpace
                }
                AmbientOcclusionPath::DistanceField => AmbientOcclusionMode::DistanceField,
                AmbientOcclusionPath::RayTraced => AmbientOcclusionMode::RayTraced,
            },
            ambient_occlusion_strength: strength,
            ..RendererSettingsDescriptor::DEFAULT
        },
        compute_occlusion: path == AmbientOcclusionPath::Compute,
        ..RendererOptions::default()
    }
}

/// A floor, a wall along its back edge and two crates: the corners between
/// them are where occlusion shows.
fn corner_scene() -> Harness {
    let mut harness = Harness::new(options(AmbientOcclusionPath::Off, 1.0));
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material(MATERIAL, [0.45, 0.42, 0.4, 1.0], None),
        },
        static_mesh(
            FLOOR,
            box_mesh([-6.0, -0.2, -6.0], [6.0, 0.0, 6.0], |_| 0),
            MATERIAL,
        ),
        static_mesh(
            WALL,
            box_mesh([-6.0, 0.0, -2.2], [6.0, 2.5, -2.0], |_| 0),
            MATERIAL,
        ),
        static_mesh(
            CRATE,
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            MATERIAL,
        ),
        instance(10, None, FLOOR, transform([0.0; 3], 0.0, [1.0; 3])),
        instance(11, None, WALL, transform([0.0; 3], 0.0, [1.0; 3])),
        instance(
            12,
            None,
            CRATE,
            transform([-0.6, 0.0, -1.4], 20.0, [1.0; 3]),
        ),
        instance(
            13,
            None,
            CRATE,
            transform([1.4, 0.0, -0.2], -35.0, [1.0; 3]),
        ),
    ]);
    harness
}

fn view() -> RendererCompositionCamera {
    camera([0.4, 2.2, 4.0], 0.0, -22.0)
}

fn render_with(harness: &mut Harness, options: RendererOptions) -> Vec<u8> {
    harness.renderer.set_options(options);
    harness.render(&view()).1
}

#[test]
fn both_paths_darken_the_corners_and_agree_with_each_other() {
    let mut harness = corner_scene();
    let off = render_with(&mut harness, options(AmbientOcclusionPath::Off, 1.0));
    let compute = render_with(&mut harness, options(AmbientOcclusionPath::Compute, 1.0));
    let compute_readout = harness.renderer.gpu_readout();
    let raster = render_with(&mut harness, options(AmbientOcclusionPath::Raster, 1.0));
    let raster_readout = harness.renderer.gpu_readout();
    let (compute_readout, raster_readout) = (
        compute_readout.ambient_occlusion,
        raster_readout.ambient_occlusion,
    );
    assert_eq!(raster_readout.path, AmbientOcclusionPath::Raster);
    assert_eq!(
        raster_readout.workgroups, 0,
        "the raster path dispatches nothing"
    );
    match &compute_readout.compute_refused {
        None => {
            assert_eq!(compute_readout.path, AmbientOcclusionPath::Compute);
            assert_eq!(
                compute_readout.workgroups,
                (WIDTH / 2).div_ceil(16) * (HEIGHT / 2).div_ceil(16),
                "one 16×16 workgroup per half-resolution tile"
            );
        }
        Some(reason) => {
            eprintln!("compute path refused on this adapter: {reason}");
            assert_eq!(
                compute_readout.path,
                AmbientOcclusionPath::Raster,
                "a refused compute path falls back to the raster path"
            );
        }
    }
    assert_eq!(
        compute_readout.texture,
        (WIDTH / 2, HEIGHT / 2),
        "half the target"
    );

    for (name, with) in [("compute", &compute), ("raster", &raster)] {
        let deltas = differences(&off, with);
        let pixels = deltas.len() as f64;
        let darkened = deltas.iter().filter(|delta| **delta < -8).count() as f64 / pixels;
        let brightened = deltas.iter().filter(|delta| **delta > 4).count() as f64 / pixels;
        let mean = deltas.iter().map(|delta| f64::from(*delta)).sum::<f64>() / pixels;
        assert!(
            darkened > 0.01,
            "{name}: {:.2}% of pixels darkened; corners should show",
            darkened * 100.0
        );
        assert!(
            brightened < 0.001,
            "{name}: {:.3}% of pixels brightened; occlusion only darkens",
            brightened * 100.0
        );
        assert!(
            mean > -30.0,
            "{name}: mean change {mean:.1}; open surfaces should keep their light"
        );
        eprintln!(
            "{name}: {:.1}% of pixels darkened by more than 8, mean change {mean:.2}",
            darkened * 100.0
        );
    }

    // The same occlusion from either path, within the screenshot tolerance.
    let disagreeing = compute
        .as_chunks::<4>()
        .0
        .iter()
        .zip(raster.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 12))
        .count() as f64
        / f64::from(WIDTH * HEIGHT);
    assert!(
        disagreeing < 0.002,
        "{:.2}% of pixels differ between the compute and raster paths",
        disagreeing * 100.0
    );
    assert_screenshot("ambient-occlusion-off", &off);
    assert_screenshot("ambient-occlusion", &compute);
}

/// Open ground takes no more occlusion in the picture's outer rows and
/// columns than beside them, on either path: the neighbour a texel lacks
/// there says nothing of its surface's normal.
#[test]
fn open_ground_is_as_light_at_the_pictures_edges() {
    let mut harness = Harness::new(options(AmbientOcclusionPath::Off, 1.0));
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material(MATERIAL, [0.45, 0.42, 0.4, 1.0], None),
        },
        static_mesh(
            FLOOR,
            box_mesh([-60.0, -0.2, -60.0], [60.0, 0.0, 60.0], |_| 0),
            MATERIAL,
        ),
        instance(10, None, FLOOR, transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    for (height, pitch) in [(0.2, -34.0), (4.0, -50.0)] {
        let view = camera([0.0, height, 0.0], 25.0, pitch);
        harness
            .renderer
            .set_options(options(AmbientOcclusionPath::Off, 1.0));
        let open = harness.render(&view).1;
        for path in [AmbientOcclusionPath::Compute, AmbientOcclusionPath::Raster] {
            harness.renderer.set_options(options(path, 1.0));
            let shaded = harness.render(&view).1;
            let most = open
                .iter()
                .zip(&shaded)
                .map(|(open, shaded)| open.abs_diff(*shaded))
                .max();
            assert!(
                most <= Some(1),
                "{path:?}: open ground {height} m below darkens by up to {most:?}"
            );
        }
    }
}

#[test]
fn strength_scales_the_occlusion_and_zero_is_off() {
    let mut harness = corner_scene();
    let off = render_with(&mut harness, options(AmbientOcclusionPath::Off, 1.0));
    let zero = render_with(&mut harness, options(AmbientOcclusionPath::Raster, 0.0));
    assert_eq!(off, zero, "strength 0 draws exactly without occlusion");
    assert_eq!(
        harness.renderer.gpu_readout().ambient_occlusion.path,
        AmbientOcclusionPath::Off,
        "strength 0 runs no occlusion passes"
    );
    let half = render_with(&mut harness, options(AmbientOcclusionPath::Raster, 0.5));
    let full = render_with(&mut harness, options(AmbientOcclusionPath::Raster, 1.0));
    let sum = |with: &[u8]| -> i64 {
        differences(&off, with)
            .iter()
            .map(|delta| i64::from(*delta))
            .sum()
    };
    let (half_sum, full_sum) = (sum(&half), sum(&full));
    assert!(
        full_sum < half_sum && half_sum < 0,
        "{half_sum} vs {full_sum}"
    );
    let ratio = half_sum as f64 / full_sum as f64;
    assert!(
        (0.35..0.65).contains(&ratio),
        "half strength darkens about half as much: {half_sum} vs {full_sum}"
    );
    render_with(&mut harness, options(AmbientOcclusionPath::Off, 1.0));
    assert_eq!(
        harness.renderer.gpu_readout().ambient_occlusion.path,
        AmbientOcclusionPath::Off,
        "turned off, the readout says so"
    );
}

#[test]
fn blended_parts_take_no_occlusion_from_what_they_cover() {
    const PANE: &str = "static-mesh/ao-pane";
    const GLASS: &str = "material/ao-glass";
    let mut harness = corner_scene();
    // A blended pane, fully covering, in front of the crates' corners: the
    // pre-pass has no depth for it, so the occlusion under it is theirs.
    let mut glass = material(GLASS, [0.1, 0.2, 0.9, 1.0], None);
    glass.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    harness.apply(vec![
        RenderDiff::DefineMaterial { material: glass },
        static_mesh(
            PANE,
            box_mesh([-2.5, 0.0, 0.8], [0.5, 2.0, 0.85], |_| 0),
            GLASS,
        ),
        instance(14, None, PANE, transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    let off = render_with(&mut harness, options(AmbientOcclusionPath::Off, 1.0));
    let with = render_with(&mut harness, options(AmbientOcclusionPath::Raster, 1.0));
    let blue: Vec<bool> = off
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u16::from(p[2]) > u16::from(p[0]) + 40)
        .collect();
    // The pane's inside: its antialiased edge mixes in what it covers.
    let (width, height) = (WIDTH as usize, HEIGHT as usize);
    let pane: Vec<bool> = (0..width * height)
        .map(|at| {
            let (x, y) = (at % width, at / width);
            x > 0
                && y > 0
                && x + 1 < width
                && y + 1 < height
                && [at, at - 1, at + 1, at - width, at + width]
                    .iter()
                    .all(|&near| blue[near])
        })
        .collect();
    let covered = pane.iter().filter(|covered| **covered).count();
    assert!(covered > 2000, "the pane covers {covered} pixels");
    let deltas = differences(&off, &with);
    let pane_changed = deltas
        .iter()
        .zip(&pane)
        .filter(|(delta, covered)| **covered && delta.abs() > 1)
        .count();
    assert_eq!(pane_changed, 0, "pane pixels changed by occlusion");
    assert!(
        deltas.iter().any(|delta| *delta < -8),
        "the corners outside the pane still darken"
    );
}

#[test]
fn the_passes_are_timed_where_the_device_has_timestamp_queries() {
    let mut harness = corner_scene();
    for path in [AmbientOcclusionPath::Compute, AmbientOcclusionPath::Raster] {
        harness.renderer.set_options(options(path, 1.0));
        // Stamps read back a frame or more after they are written.
        for _ in 0..30 {
            harness.render(&view());
        }
        let readout = harness.renderer.gpu_readout();
        let adapter = harness.gpu.adapter_summary();
        // Evidence for the candidate's Den note.
        eprintln!(
            "{} ({}): {:?} path, timestamps {}, {:?}, limits {:?}",
            adapter.name,
            adapter.backend,
            readout.ambient_occlusion.path,
            readout.timestamps,
            readout.passes,
            readout.limits
        );
        let occlusion: Vec<_> = readout
            .passes
            .iter()
            .filter(|pass| pass.pass.starts_with("ao-"))
            .collect();
        assert_eq!(occlusion.len(), 3, "pre-pass, occlusion, blur");
        for pass in occlusion {
            if readout.timestamps {
                assert!(pass.timed_frames > 0, "{}: no timed frame", pass.pass);
                assert!(
                    pass.median_gpu_ms.is_finite() && pass.median_gpu_ms >= 0.0,
                    "{}: {}",
                    pass.pass,
                    pass.median_gpu_ms
                );
            } else {
                assert_eq!(
                    pass.timed_frames, 0,
                    "{}: untimed without queries",
                    pass.pass
                );
            }
        }
    }
}
