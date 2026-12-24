//! The water of a voxel place (#12529) or a water field (#12546) seen from
//! inside it: what stands in it
//! is dimmed and tinted by the water between it and the eye, what blends as
//! much as what is solid; the surface seen from beneath mirrors the water and
//! shows what is above in a cone overhead; and with the eye at the surface the
//! water ends in a line across the picture, above which nothing has changed.

mod support;

use render_host_contracts::RendererCompositionCamera;
use render_model::{RendererSettingsDescriptor, *};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

/// How high the pool stands, and the rooms round it: 8 m each way about the
/// origin, 4 m high.
const LEVEL: f32 = 1.5;
const DEPTH_SCALE: f32 = 4.0;
const ABSORBED: [f32; 3] = [0.3, 0.8, 0.7];
const ABSORBED_WITHIN: f32 = 3.0;
const SHALLOW: [f32; 3] = [0.1, 0.3, 0.25];
const DEEP: [f32; 3] = [0.02, 0.1, 0.12];
/// The one light: an ambient one.
const LIGHT: f32 = 2.0;

fn water_material() -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        alpha_mode: MaterialAlphaModeDescriptor::Blend,
        roughness: 0.1,
        double_sided: true,
        water: Some(MaterialWaterDescriptor {
            shallow_color: SHALLOW,
            deep_color: DEEP,
            depth_scale: DEPTH_SCALE,
            shoreline_width: 0.0,
            foam_threshold: 1.0,
            foam_scroll: [0.0; 2],
            normal_scroll_a: [0.0; 2],
            normal_scroll_b: [0.0; 2],
            wave_scale: 4.0,
            foam_texture: None,
            ripple_texture: None,
            ripple_scale: 0.0,
            absorption_color: ABSORBED,
            absorption_distance: ABSORBED_WITHIN,
            refraction: 0.0,
        }),
        ..material("material/water", [1.0, 1.0, 1.0, 0.1], None)
    }
}

/// The pool: cells of a metre, eight by two by eight of them full of water up
/// to `LEVEL` over the place's corner, each drawn as one quad.
fn pool() -> RenderDiff {
    let (height, lean) = ([LEVEL; 4], [[0.0_f32; 2]; 4]);
    let cells = (0..8 * 2 * 8).map(|cell| {
        let under = (cell / 8) % 2 == 0;
        serde_json::json!({
            "cell": cell % 8 + 8 * (cell / 8 % 2) + 8 * 4 * (cell / 16),
            "patch": { "height": height, "lean": lean },
            "quads": if under { 0 } else { 1 },
            "open": null,
        })
    });
    let mut standing: Vec<_> = cells.collect();
    standing.sort_by_key(|standing| standing["cell"].as_u64());
    let body = serde_json::json!({
        "origin": [-4.0, 0.0, -4.0],
        "material": "material/water",
        "water": { "place": { "edge": 0.125, "side": 8, "dims": [8, 4, 8], "standing": standing } },
    });
    RenderDiff::Environment(EnvironmentOp::SetWaterBody {
        id: WaterBodyId::Place(7),
        body: serde_json::from_value(body).expect("a water body"),
    })
}

/// The same water in a field of cells of a metre over a level bed.
fn field() -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetWaterBody {
        id: WaterBodyId::Field(7),
        body: WaterBodyDescriptor {
            origin: [-4.0, 0.0, -4.0],
            material: "material/water".into(),
            water: StandingWater::Field(WaterFieldBody {
                width: 8,
                length: 8,
                cell_size: 1.0,
                drawn_depth: 0.01,
                heights: [0.0, LEVEL],
                depth: vec![LEVEL; 64].into(),
                bed: vec![0.0; 64].into(),
            }),
        },
    })
}

/// The room with its light, a white wall 3.5 m before the origin and the
/// surface of the pool, and with `wet` the pool as an eye in it sees it.
fn flooded(wet: bool, more: Vec<RenderDiff>) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(77),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: LIGHT,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::DefineMaterial {
            material: water_material(),
        },
        static_mesh("mesh/water", floor(8.0), "material/water"),
        instance(
            1,
            None,
            "mesh/water",
            transform([0.0, LEVEL, 0.0], 0.0, [1.0; 3]),
        ),
    ];
    let wall = box_mesh([-4.0, 0.0, -4.0], [4.0, 4.0, -3.5], |_| 0);
    ops.extend(coloured_mesh("wall", wall, [0.8, 0.8, 0.8, 1.0]));
    ops.push(instance(
        2,
        None,
        "mesh/wall",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    if wet {
        ops.push(pool());
    }
    ops.extend(more);
    harness.apply(ops);
    harness
}

fn eye(height: f64, pitch: f64) -> RendererCompositionCamera {
    named_camera("eye", [0.0, height, 0.0], 0.0, pitch)
}

fn linear(frame: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> [f32; 3] {
    mean(frame, x, y).map(|value| srgb_linear(value.round() as u8))
}

/// About the middle of the picture.
fn middle(frame: &[u8]) -> [f32; 3] {
    linear(
        frame,
        WIDTH / 2 - 6..WIDTH / 2 + 6,
        HEIGHT / 2 - 6..HEIGHT / 2 + 6,
    )
}

/// `color` behind `way` metres of the water in a light that gives white
/// things a radiance of `light`.
fn behind(color: [f32; 3], way: f32, light: f32) -> [f32; 3] {
    let clear = (-way / DEPTH_SCALE).exp();
    std::array::from_fn(|channel| {
        let own = SHALLOW[channel] + (DEEP[channel] - SHALLOW[channel]) * (1.0 - clear);
        color[channel] * clear * ABSORBED[channel].powf(way / ABSORBED_WITHIN)
            + own * light * (1.0 - clear)
    })
}

fn assert_close(found: [f32; 3], wanted: [f32; 3], by: f32, what: &str) {
    assert!(
        (0..3).all(|channel| (found[channel] - wanted[channel]).abs() <= by),
        "{what}: {found:?} is not {wanted:?}"
    );
}

/// The wall is seen through 3.5 m of the water by its own numbers, at one
/// sample a pixel and at several; a pane before it, almost whole, as a solid
/// thing there would be.
#[test]
fn what_stands_in_the_water_is_seen_through_it() {
    let light = LIGHT / std::f32::consts::PI;
    for antialiasing in [Antialiasing::Off, Antialiasing::Msaa4] {
        let look = |wet: bool, more: Vec<RenderDiff>| {
            let mut harness = flooded(wet, more);
            harness.renderer.set_options(RendererOptions {
                settings: RendererSettingsDescriptor {
                    antialiasing,
                    ..Default::default()
                },
                default_world_lights: false,
                ..RendererOptions::default()
            });
            let samples = harness.renderer.samples();
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
            harness.render(&eye(0.7, 0.0)).1
        };
        let dry = middle(&look(false, vec![]));
        let wet = middle(&look(true, vec![]));
        assert_close(
            wet,
            behind(dry, 3.5, light),
            0.012,
            &format!("{antialiasing:?}: the wall through 3.5 m"),
        );
        let pane = |alpha: f32| {
            let mut ops = coloured_mesh(
                "pane",
                box_mesh([-1.0, 0.0, -2.1], [1.0, 1.4, -2.0], |_| 0),
                [0.8, 0.2, 0.2, alpha],
            );
            if let RenderDiff::DefineMaterial { material } = &mut ops[0] {
                if alpha < 1.0 {
                    material.alpha_mode = MaterialAlphaModeDescriptor::Blend;
                }
            }
            ops.push(instance(
                3,
                None,
                "mesh/pane",
                transform([0.0; 3], 0.0, [1.0; 3]),
            ));
            ops
        };
        let solid = middle(&look(true, pane(1.0)));
        assert_close(
            solid,
            behind(middle(&look(false, pane(1.0))), 2.0, light),
            0.012,
            &format!("{antialiasing:?}: a board through 2 m"),
        );
        assert_close(
            middle(&look(true, pane(0.999))),
            solid,
            0.012,
            &format!("{antialiasing:?}: what blends there"),
        );
    }
}

/// An eye above the pool sees the picture it saw without; at the surface the
/// line runs where the near plane meets it, and above that line nothing has
/// changed.
#[test]
fn the_water_ends_in_a_line_across_the_picture_at_the_surface() {
    let above = eye(f64::from(LEVEL) + 0.5, -10.0);
    let [dry, wet] = [false, true].map(|wet| flooded(wet, vec![]).render(&above).1);
    assert_eq!(differing_pixels(&dry, &wet), 0, "seen from above");

    // The near plane, 5 cm off, is 5.77 cm high: the surface a centimetre over
    // the eye meets it 1 / 2.887 of the way up from the middle.
    let at = eye(f64::from(LEVEL) - 0.01, 0.0);
    let [dry, wet] = [false, true].map(|wet| flooded(wet, vec![]).render(&at).1);
    let half = HEIGHT as f32 / 2.0;
    let line = half - half * 0.01 / (0.05 * 30.0_f32.to_radians().tan());
    let rows = |frame: &[u8], other: &[u8], y: u32| {
        (0..WIDTH)
            .filter(|&x| pixel(frame, WIDTH, x, y) != pixel(other, WIDTH, x, y))
            .count()
    };
    for y in 0..HEIGHT {
        let changed = rows(&dry, &wet, y);
        if (y as f32) < line - 1.0 {
            assert_eq!(changed, 0, "row {y} is over the line at {line}");
        } else if (y as f32) > line + 1.0 {
            assert!(changed as u32 > WIDTH * 9 / 10, "row {y}: {changed}");
        }
    }
}

/// Overhead the surface lets through what is above it, seen through the water
/// on the way there; aslant, past the angle light comes in by, it mirrors the
/// water and what stands in it, whatever is above.
#[test]
fn the_surface_from_beneath_is_a_window_overhead_and_a_mirror_aslant() {
    let ceiling = |color: [f32; 4]| {
        let mut ops = coloured_mesh(
            "ceiling",
            box_mesh([-20.0, 3.0, -20.0], [20.0, 3.1, 20.0], |_| 0),
            color,
        );
        ops.push(instance(
            3,
            None,
            "mesh/ceiling",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ));
        ops
    };
    let look = |pitch: f64, color: [f32; 4]| {
        middle(&flooded(true, ceiling(color)).render(&eye(0.5, pitch)).1)
    };
    let (white, black) = ([0.9, 0.9, 0.9, 1.0], [0.0, 0.0, 0.0, 1.0]);
    let light = LIGHT / std::f32::consts::PI;
    let overhead = look(89.0, white);
    let through = behind([0.9 * light * 0.98; 3], 1.0, light);
    assert_close(overhead, through, 0.03, "the ceiling overhead");
    // 25 degrees up is 65 off the upright, past the 48.6 of water.
    let (lit, dark) = (look(25.0, white), look(25.0, black));
    assert_close(lit, dark, 0.004, "the mirror shows no ceiling");
    // The wall 3.5 m off, by way of the surface a metre up, is in it where the
    // screen's reflections are; else there is but water.
    let (up, along) = 25.0_f32.to_radians().sin_cos();
    let to_surface = 1.0 / up;
    let on = |quality: ScreenReflectionsQuality| {
        let mut harness = flooded(true, ceiling(black));
        let mut options = harness.renderer.options();
        options.settings.screen_reflections = quality;
        harness.renderer.set_options(options);
        let frame = harness.render(&eye(0.5, 25.0)).1;
        let effective = harness.renderer.settings_readout().effective;
        (middle(&frame), effective.screen_reflections)
    };
    let to_wall = 3.5 / along - to_surface;
    for quality in [ScreenReflectionsQuality::Off, ScreenReflectionsQuality::Low] {
        let (seen, effective) = on(quality);
        let way = match effective {
            ScreenReflectionsQuality::Off => 1.0e3,
            _ => to_wall,
        };
        let mirrored = behind([0.8 * light; 3], way, light);
        assert_close(
            seen,
            behind(mirrored, to_surface, light),
            0.02,
            &format!("the mirror with {effective:?}"),
        );
    }
}

/// Water up to a ceiling has no surface to draw: what is in it, the ceiling
/// too, is seen through it all the same.
#[test]
fn water_without_a_surface_is_seen_through_too() {
    let look = |wet: bool, height: f64, pitch: f64| {
        let mut ops = coloured_mesh(
            "ceiling",
            box_mesh([-4.0, LEVEL, -4.0], [4.0, 4.0, 4.0], |_| 0),
            [0.8, 0.8, 0.8, 1.0],
        );
        ops.push(instance(
            3,
            None,
            "mesh/ceiling",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ));
        ops.push(RenderDiff::Update {
            handle: RenderHandle::new(1),
            transform: None,
            material: None,
            visible: Some(false),
            metadata: None,
        });
        middle(&flooded(wet, ops).render(&eye(height, pitch)).1)
    };
    let light = LIGHT / std::f32::consts::PI;
    for (height, pitch, way, what) in [(0.7, 0.0, 3.5, "the wall"), (0.5, 89.0, 1.0, "the ceiling")]
    {
        let dry = look(false, height, pitch);
        assert_close(
            look(true, height, pitch),
            behind(dry, way, light),
            0.012,
            what,
        );
    }
}

/// A water field's water is seen from inside as a voxel place's is.
#[test]
fn a_field_of_water_is_seen_through_as_a_place_full_of_it() {
    for (height, pitch) in [
        (0.7, 0.0),
        (0.5, 60.0),
        (f64::from(LEVEL) - 0.01, 0.0),
        (f64::from(LEVEL) + 0.5, -10.0),
    ] {
        let view = eye(height, pitch);
        let place = flooded(true, vec![]).render(&view).1;
        let field = flooded(false, vec![field()]).render(&view).1;
        let furthest = place.iter().zip(&field).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(
            furthest <= Some(1),
            "from {height} m, {pitch}: {furthest:?}"
        );
    }
}

/// The fog of the air stays out of the water.
#[test]
fn distance_fog_stays_out_of_the_water() {
    let fog = || {
        vec![RenderDiff::Environment(EnvironmentOp::SetFog {
            fog: Some(FogDescriptor::Exponential {
                color: [1.0, 0.0, 0.0],
                density: 0.5,
            }),
        })]
    };
    let clear = middle(&flooded(true, vec![]).render(&eye(0.7, 0.0)).1);
    let foggy = middle(&flooded(true, fog()).render(&eye(0.7, 0.0)).1);
    assert_close(foggy, clear, 0.004, "the wall in the water");
    let dry = middle(&flooded(false, fog()).render(&eye(0.7, 0.0)).1);
    assert!(dry[0] > clear[0] + 0.2, "it is thick in the air: {dry:?}");
}
