//! A heightfield's water channel (#11478) as the services draw it: water
//! heights on the ground's own tiles, a second surface on the ground's grid
//! and diagonals, cut per pixel where its bed depth meets the ground. A
//! shallow marsh pond hundreds of metres out still draws where the depth
//! copy is too coarse to see it, and a waterline across a cell follows the
//! ground inside the cell. Same harness as `tests/screenshots.rs`.

mod support;
mod terrain;

use render_host_contracts::RendererCameraProjection;
use render_model::*;
use render_wgpu::RendererOptions;
use support::*;
use terrain::Terrain;

const LEVEL: f32 = 0.0;
const MARSH_CELL: f64 = 8.0;

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A floodplain about a metre over the water, dipping under it in places,
/// cut by meandering channels 90 m wide 400 and 900 m ahead (−z).
fn marsh(x: f64, z: f64) -> f32 {
    let flood =
        0.2 + 0.45 * (x / 310.0).sin() * (z / 270.0).cos() + 0.25 * (x / 97.0 + z / 131.0).sin();
    let mut channel: f64 = 0.0;
    for c in [400.0_f64, 900.0] {
        let centre = -c + 160.0 * (x / 380.0 + c).sin();
        channel = channel.max(4.0 * (1.0 - smoothstep(27.0, 45.0, (z - centre).abs())));
    }
    (flood - channel) as f32
}

/// The level where the marsh or a neighbouring sample is under it: the
/// level runs one vertex over the bank, so the ground cuts the waterline.
fn marsh_water(x: f64, z: f64) -> f32 {
    let wet = (-1..=1).any(|dj| {
        (-1..=1).any(|di| {
            marsh(
                x + f64::from(di) * MARSH_CELL,
                z + f64::from(dj) * MARSH_CELL,
            ) < LEVEL
        })
    });
    if wet {
        LEVEL
    } else {
        f32::NAN
    }
}

/// Ground rising 0.4 m a metre east, meeting the level at x = 0.25 m: in
/// the middle of a fine ring cell.
fn bank(x: f64, _z: f64) -> f32 {
    (0.4 * (x - 0.25)) as f32
}

fn bank_water(x: f64, z: f64) -> f32 {
    if bank(x - 0.5, z) < LEVEL {
        LEVEL
    } else {
        f32::NAN
    }
}

fn scene() -> Harness {
    foaming_scene(0.01, 1.0)
}

fn foaming_scene(shoreline_width: f32, foam_threshold: f32) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut water = material("material/water", [1.0, 1.0, 1.0, 0.35], None);
    water.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    water.roughness = 0.08;
    water.water = Some(MaterialWaterDescriptor {
        shallow_color: [0.18, 0.55, 0.5],
        deep_color: [0.01, 0.08, 0.2],
        depth_scale: 1.8,
        shoreline_width,
        foam_threshold,
        foam_scroll: [0.0; 2],
        normal_scroll_a: [0.0; 2],
        normal_scroll_b: [0.0; 2],
        // Long swells: ripples metres apart alias differently on every
        // adapter hundreds of metres out.
        wave_scale: 200.0,
        foam_texture: None,
        ripple_texture: None,
        ripple_scale: 1.0,
        absorption_color: [1.0; 3],
        absorption_distance: 0.0,
        refraction: 0.0,
    });
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.55, 0.68, 0.85, 1.0],
        }),
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.45, 0.5, 0.3, 1.0], None),
        },
        RenderDiff::DefineMaterial { material: water },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(900),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.97, 0.9],
                intensity: 3.0,
                enabled: true,
                direction: [-0.4, -0.6, -0.5],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(901),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.7, 0.8, 1.0],
                intensity: 0.6,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
    harness
}

/// The marsh in one ring of 8 m cells reaching about a kilometre, as a far
/// field is laid out, with or without its water.
fn marsh_scene(water: bool) -> Harness {
    let mut harness = scene();
    let mut terrain = Terrain::rings(marsh, 16, &[(MARSH_CELL, 1000.0)]);
    if water {
        terrain = terrain.with_water(marsh_water, "material/water");
    }
    harness.apply(terrain.settle([0.0, 0.0]));
    harness
}

/// From 60 m up, looking 5° down along −z through a long lens: the channel
/// 400 m out across the middle of the frame, the 900 m one above it.
fn far_view(dx: f64) -> render_host_contracts::RendererCompositionCamera {
    let mut view = camera([dx, 60.0, 0.0], 0.0, -5.0);
    view.projection = RendererCameraProjection::Perspective {
        fov_y_degrees: 14.0,
        near: 0.05,
        far: 2353.0,
    };
    view
}

/// The pixels where `wet` differs from `dry`: where water draws.
fn water_mask(wet: &[u8], dry: &[u8]) -> Vec<bool> {
    wet.as_chunks::<4>()
        .0
        .iter()
        .zip(dry.as_chunks::<4>().0)
        .map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c]) as u32).sum::<u32>() > 24)
        .collect()
}

#[test]
fn a_distant_shallow_pond_draws_and_holds_still_as_the_eye_moves() {
    let mut wet = marsh_scene(true);
    let mut dry = marsh_scene(false);
    let (stats, frame) = wet.render(&far_view(0.0));
    assert!(stats.draws > 0);
    let mask = water_mask(&frame, &dry.render(&far_view(0.0)).1);
    let water = mask.iter().filter(|wet| **wet).count();
    let pixels = (WIDTH * HEIGHT) as usize;
    assert!(
        water > pixels / 20,
        "the channels draw over {water} of {pixels} pixels"
    );
    // A quarter metre sideways moves the view a fraction of a pixel 400 m
    // out: water and ground fighting over depth would swap many pixels.
    let moved = water_mask(
        &wet.render(&far_view(0.25)).1,
        &dry.render(&far_view(0.25)).1,
    );
    let swapped = mask.iter().zip(&moved).filter(|(a, b)| a != b).count();
    assert!(
        swapped * 20 < water,
        "{swapped} pixels of {water} changed between water and ground"
    );
    assert_screenshot("heightfield_water_far_marsh", &frame);
}

/// Straight down from 10 m over the origin, x across the frame.
fn from_above(harness: &mut Harness) -> Vec<u8> {
    harness.render(&camera([0.0, 10.0, 0.0], 0.0, -89.9)).1
}

fn at_x(frame: &[u8], metres: f64) -> [u8; 3] {
    let span = 10.0 * 30f64.to_radians().tan() * 2.0 / f64::from(HEIGHT);
    let column = (f64::from(WIDTH) * 0.5 + metres / span) as u32;
    let at = ((HEIGHT / 2 * WIDTH + column) * 4) as usize;
    [frame[at], frame[at + 1], frame[at + 2]]
}

fn differs(a: [u8; 3], b: [u8; 3]) -> bool {
    (0..3).map(|c| a[c].abs_diff(b[c]) as u32).sum::<u32>() > 24
}

#[test]
fn the_waterline_crosses_a_cell_where_the_ground_meets_the_level() {
    let render = |water: bool| {
        let mut harness = scene();
        let mut terrain = Terrain::new(bank);
        if water {
            terrain = terrain.with_water(bank_water, "material/water");
        }
        harness.apply(terrain.settle([0.0, 0.0]));
        from_above(&mut harness)
    };
    let (wet, dry) = (render(true), render(false));
    // The fine ring's cell from x = 0 to 0.5 m has water at all four
    // corners: it draws water west of x = 0.25 m and ground east of it.
    for (x, water) in [(-1.0, true), (0.08, true), (0.42, false), (1.0, false)] {
        assert_eq!(
            differs(at_x(&wet, x), at_x(&dry, x)),
            water,
            "at x = {x} m: {:?} over {:?}",
            at_x(&wet, x),
            at_x(&dry, x)
        );
    }
}

/// A round pond 1.5 m deep at its middle, its shore 22 m out: past the fine
/// ring's reach of 20 m, so part of it morphs.
fn pond(x: f64, z: f64) -> f32 {
    (0.003 * (x * x + z * z) - 1.5) as f32
}

/// The level over the pond and a coarse cell beyond its shore.
fn pond_water(x: f64, z: f64) -> f32 {
    if pond(x, z) < 1.0 {
        LEVEL
    } else {
        f32::NAN
    }
}

/// The same pond sampled at half size, for a heightfield drawn at twice
/// the scale.
fn half_pond(x: f64, z: f64) -> f32 {
    pond(2.0 * x, 2.0 * z) / 2.0
}

fn half_pond_water(x: f64, z: f64) -> f32 {
    pond_water(2.0 * x, 2.0 * z) / 2.0
}

#[test]
fn the_water_reads_its_depth_in_the_worlds_units_at_any_scale() {
    let render = |terrain: Terrain| {
        let mut harness = scene();
        let mut terrain = terrain;
        harness.apply(terrain.settle([0.0, 0.0]));
        harness.render(&camera([0.0, 45.0, 0.0], 0.0, -89.9)).1
    };
    // The same ground in metre cells drawn at 1:1, and in half-metre cells
    // drawn at 2:1: the same triangles in the world.
    let metres = || Terrain::rings(pond, 8, &[(1.0, 20.0), (4.0, 200.0)]);
    let halves = || Terrain::new(half_pond).scaled(2.0);
    let unscaled = render(metres().with_water(pond_water, "material/water"));
    let scaled = render(halves().with_water(half_pond_water, "material/water"));
    let dry = render(metres());
    let pixels = (WIDTH * HEIGHT) as usize;
    let water = water_mask(&unscaled, &dry)
        .iter()
        .filter(|wet| **wet)
        .count();
    assert!(
        water > pixels / 4,
        "the pond covers {water} of {pixels} pixels"
    );
    let differing = unscaled
        .as_chunks::<4>()
        .0
        .iter()
        .zip(scaled.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 12))
        .count();
    assert!(
        differing * 200 < pixels,
        "{differing} of {pixels} pixels differ between the pond at 1:1 and at 2:1"
    );
}

/// A bank's foam narrower than a pixel is a faint line, not a row of dots
/// (#12719): along the waterline each row of the frame has its share.
#[test]
fn foam_thinner_than_a_pixel_is_an_even_line() {
    // A pixel is 0.26 m of ground, and 0.1 m of depth: the strip is a fifth
    // of one.
    let from_high = |foam_threshold: f32| {
        let mut harness = foaming_scene(0.02, foam_threshold);
        let mut terrain = Terrain::new(bank).with_water(bank_water, "material/water");
        harness.apply(terrain.settle([0.0, 0.0]));
        harness.render(&camera([0.0, 40.0, 0.0], 7.0, -89.9)).1
    };
    let (foamed, clear) = (from_high(-1.0), from_high(2.0));
    let rows: Vec<f64> = (10..HEIGHT - 10)
        .map(|y| {
            (0..WIDTH)
                .map(|x| f64::from(rgb(&foamed, (x, y))[0] - rgb(&clear, (x, y))[0]))
                .sum()
        })
        .collect();
    let mean = rows.iter().sum::<f64>() / rows.len() as f64;
    let spread = rows.iter().map(|sum| (sum - mean).powi(2)).sum::<f64>() / rows.len() as f64;
    assert!(mean > 2.0, "the bank foams: {mean}");
    assert!(
        spread.sqrt() < mean,
        "evenly along it: {} about {mean}",
        spread.sqrt()
    );
}
