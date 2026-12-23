//! The ground's shadow past the sun's cascades
//! (`RendererSettingsDescriptor::heightfield_shadows`, #12193): a ridge a
//! kilometre and a half off shades the plain under a low sun just where its
//! height and the sun say, within the cascades, over their end and past them.

mod support;
mod terrain;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::RendererOptions;
use support::*;
use terrain::Terrain;

/// How far the sun's rays rise over a unit's way.
const RISE: f64 = 0.1;
/// Where the ridge's crest runs, and how high.
const CREST: f64 = 1500.0;
const TALL: f64 = 160.0;

/// A plain, and across x a ridge that ends at |z| = 700.
fn ridge(x: f64, z: f64) -> f32 {
    let across = ((x - CREST) / 90.0).powi(2);
    let along = ((z.abs() - 500.0).max(0.0) / 80.0).powi(2);
    (TALL * (-across - along).exp()) as f32
}

/// How high the shadow stands over (x, z) for a sun over +x.
fn shadow(x: f64, z: f64) -> f64 {
    (1..1200)
        .map(|step| {
            let far = f64::from(step) * 2.0;
            f64::from(ridge(x + far, z)) - far * RISE
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

fn harness(heightfield_shadows: bool) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            heightfield_shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [1.0, 0.0, 1.0, 1.0],
        }),
        directional([-1.0, -RISE as f32, 0.0], true),
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.8, 0.8, 0.8, 1.0], None),
        },
    ]);
    harness
}

fn plain() -> Terrain {
    Terrain::rings(ridge, 32, &[(2.0, 200.0), (8.0, 1000.0), (32.0, 4000.0)])
}

fn above(x: f64, y: f64, z: f64) -> RendererCompositionCamera {
    let mut camera = camera([x, y, z], 0.0, -89.9);
    camera.projection = RendererCameraProjection::Perspective {
        fov_y_degrees: 60.0,
        near: 1.0,
        far: 20_000.0,
    };
    camera
}

/// Of the plain's pixels under a camera `height` over (`x`, `z`) looking
/// down: how many lie clear of the shadow's edge, and how many of those are
/// drawn otherwise than the ridge says, with the light and dark among them.
fn judge(frame: &[u8], [x, height, z]: [f64; 3], clear: f64) -> [usize; 4] {
    let mut counts = [0; 4];
    let half = height * 30f64.to_radians().tan();
    for row in 0..support::HEIGHT {
        for column in 0..WIDTH {
            let to = |at: u32, size: u32| (f64::from(at) + 0.5) / f64::from(size) * 2.0 - 1.0;
            let aspect = f64::from(WIDTH) / f64::from(support::HEIGHT);
            let at = [
                x + to(column, WIDTH) * half * aspect,
                z + to(row, support::HEIGHT) * half,
            ];
            // The plain alone: its height and light are the same everywhere.
            if ridge(at[0], at[1]) > 0.02 {
                continue;
            }
            let over = |dx: f64, dz: f64| shadow(at[0] + dx, at[1] + dz);
            let near = [
                over(0.0, 0.0),
                over(clear, 0.0),
                over(-clear, 0.0),
                over(0.0, clear),
                over(0.0, -clear),
            ];
            let dark = near.iter().all(|height| *height > clear * RISE);
            let light = near.iter().all(|height| *height < 0.0);
            if !(dark || light) {
                continue;
            }
            let lit = pixel(frame, WIDTH, column, row)[1] > 40;
            counts[0] += 1;
            counts[1] += usize::from(lit == dark);
            counts[2 + usize::from(dark)] += 1;
        }
    }
    counts
}

#[test]
fn a_ridge_shades_the_plain_as_far_as_the_sun_is_low() {
    let mut harness = harness(true);
    harness.apply(plain().settle([0.0, 0.0]));
    // Within the cascades' 100 m, over their end, and kilometres off.
    for (name, eye, clear) in [
        ("near", [0.0, 60.0, 0.0], 6.0),
        ("edge", [-40.0, 104.0, 560.0], 12.0),
        ("far", [300.0, 1500.0, 0.0], 40.0),
    ] {
        let frame = harness.render(&above(eye[0], eye[1], eye[2])).1;
        keep(&format!("ridge-{name}"), &frame);
        let [judged, wrong, light, dark] = judge(&frame, eye, clear);
        eprintln!("{name}: {wrong} of {judged} wrong, {light} light, {dark} dark");
        assert!(judged > 4000, "{name}: {judged}");
        assert!(wrong * 200 < judged, "{name}: {wrong} of {judged}");
        assert!(name == "near" || (light > 500 && dark > 500), "{name}");
    }
    let readout = harness.renderer.gpu_readout().terrain_shadows;
    eprintln!("{readout:?}");
    assert_eq!(readout.refusal, None);
    assert!(readout.reach > 3000.0 && readout.ground > 3000.0);
}

#[test]
fn without_the_setting_the_plain_is_lit() {
    let mut harness = harness(false);
    harness.apply(plain().settle([0.0, 0.0]));
    let eye = [300.0, 1500.0, 0.0];
    let frame = harness.render(&above(eye[0], eye[1], eye[2])).1;
    let [_, wrong, _, dark] = judge(&frame, eye, 40.0);
    assert_eq!(wrong, dark);
    let readout = harness.renderer.gpu_readout().terrain_shadows;
    assert_eq!((readout.levels, readout.drawn), (0, 0));
}

/// The maps follow the camera a map a frame, and end as they would drawn at
/// once. The camera looks down on the shadow's side.
#[test]
fn the_maps_follow_the_camera_to_what_a_fresh_renderer_draws() {
    let place = |x: f64| ([x, 540.0], above(x, 300.0, 540.0));
    let mut walked = harness(true);
    let mut terrain = plain();
    for step in 0..40 {
        let (focus, camera) = place(f64::from(step) * 8.0);
        walked.apply(terrain.settle(focus));
        walked.render(&camera);
    }
    let drawn = walked.renderer.gpu_readout().terrain_shadows.drawn;
    let (focus, camera) = place(312.0);
    for _ in 0..12 {
        walked.render(&camera);
    }
    let settled = walked.renderer.gpu_readout().terrain_shadows;
    let frame = walked.render(&camera).1;
    keep("ridge-walked", &frame);
    // Standing still draws nothing more, and walking a map a frame at most.
    let after = walked.renderer.gpu_readout().terrain_shadows.drawn;
    assert_eq!(after, settled.drawn);
    assert!(drawn <= u64::from(settled.levels) + 40, "{drawn}");
    let mut fresh = harness(true);
    fresh.apply(plain().settle(focus));
    let expected = fresh.render(&camera).1;
    let dark = |frame: &[u8]| {
        frame
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1] < 40)
            .count()
    };
    assert!(
        (5_000..50_000).contains(&dark(&expected)),
        "{}",
        dark(&expected)
    );
    let differing = differing_pixels(&frame, &expected);
    assert!(differing < 40, "{differing}");
}
