//! The finish stage (`rusty::finish`): exposure, tone mapping and distance
//! fog over everything drawn in the world, never the background. Same
//! harness, tolerance and blessing as `tests/screenshots.rs`
//! (`RENDER_WGPU_BLESS=1` rewrites the references).

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

const BACKGROUND: [f32; 4] = [0.35, 0.4, 0.5, 1.0];
const CENTER: (u32, u32) = (WIDTH / 2, HEIGHT / 2);
const CORNER: (u32, u32) = (2, 2);
/// Channel difference allowed between two renders that should agree.
const SAME: i32 = 1;

fn distance(a: [i32; 3], b: [i32; 3]) -> i32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap()
}

/// One box straight ahead of a camera at the origin looking down -z, before
/// a plain background.
fn box_ahead(harness: &mut Harness, color: [f32; 4]) {
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor { color: BACKGROUND }),
        RenderDiff::DefineMaterial {
            material: material("material/box", color, None),
        },
        static_mesh(
            "mesh/box",
            box_mesh([-0.5, -0.5, -0.5], [0.5, 0.5, 0.5], |_| 0),
            "material/box",
        ),
        instance(
            1,
            None,
            "mesh/box",
            transform([0.0, 0.0, -5.0], 30.0, [1.0; 3]),
        ),
    ]);
}

fn move_box(harness: &mut Harness, z: f32) {
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(1),
        transform: Some(transform([0.0, 0.0, z], 30.0, [z.abs() / 5.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
}

fn fog(harness: &mut Harness, fog: Option<FogDescriptor>) {
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetFog { fog })]);
}

#[test]
fn fog_fades_world_geometry_toward_its_colour_by_distance_but_not_the_background() {
    let mut harness = Harness::new(RendererOptions::default());
    box_ahead(&mut harness, [0.9, 0.3, 0.2, 1.0]);
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    let fog_color = [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2]];
    // The box scales with its distance, so it covers the centre at each.
    let unfogged = |harness: &mut Harness, z: f32| {
        move_box(harness, z);
        let (_, rgba) = harness.render(&view);
        (rgb(&rgba, CENTER), rgb(&rgba, CORNER))
    };
    fog(&mut harness, None);
    let (near, background) = unfogged(&mut harness, -5.0);
    let (middle, _) = unfogged(&mut harness, -20.0);
    let (far, _) = unfogged(&mut harness, -40.0);

    // Linear: none before start, full beyond end.
    fog(
        &mut harness,
        Some(FogDescriptor::Linear {
            color: fog_color,
            start: 10.0,
            end: 30.0,
        }),
    );
    let fogged = |harness: &mut Harness, z: f32| {
        move_box(harness, z);
        let (_, rgba) = harness.render(&view);
        (rgb(&rgba, CENTER), rgb(&rgba, CORNER))
    };
    let (linear_near, linear_background) = fogged(&mut harness, -5.0);
    let (linear_middle, _) = fogged(&mut harness, -20.0);
    let (linear_far, _) = fogged(&mut harness, -40.0);
    assert!(
        distance(linear_near, near) <= SAME,
        "{linear_near:?} {near:?}"
    );
    assert!(distance(linear_background, background) <= SAME);
    assert!(distance(linear_far, background) <= SAME, "{linear_far:?}");
    assert!(
        distance(far, background) > 20,
        "unfogged far box shows: {far:?}"
    );
    for channel in 0..3 {
        let (low, high) = if middle[channel] < background[channel] {
            (middle[channel], background[channel])
        } else {
            (background[channel], middle[channel])
        };
        assert!(
            (low..=high).contains(&linear_middle[channel]),
            "halfway fog lies between the box and the fog: {linear_middle:?} {middle:?} {background:?}"
        );
    }
    assert!(distance(linear_middle, middle) > 10 && distance(linear_middle, background) > 10);
    // A row fanned across the view from 6 m to 36 m, each the same size on
    // screen: clear, then fading, then gone into the background.
    let distances = [6.0_f32, 12.0, 18.0, 24.0, 30.0, 36.0];
    let mut row = vec![RenderDiff::Update {
        handle: RenderHandle::new(1),
        transform: None,
        material: None,
        visible: Some(false),
        metadata: None,
    }];
    row.extend(distances.iter().enumerate().map(|(index, distance)| {
        let angle = (index as f32 * 9.0 - 22.5).to_radians();
        instance(
            10 + index as u64,
            None,
            "mesh/box",
            transform(
                [
                    distance * angle.sin(),
                    -0.1 * distance,
                    -distance * angle.cos(),
                ],
                30.0,
                [distance * 0.12; 3],
            ),
        )
    }));
    harness.apply(row);
    let (_, rgba) = harness.render(&view);
    assert_screenshot("fog-linear", &rgba);
    let mut cleanup: Vec<RenderDiff> = (0..distances.len())
        .map(|index| RenderDiff::Destroy {
            handle: RenderHandle::new(10 + index as u64),
        })
        .collect();
    cleanup.push(RenderDiff::Update {
        handle: RenderHandle::new(1),
        transform: None,
        material: None,
        visible: Some(true),
        metadata: None,
    });
    harness.apply(cleanup);

    // Exponential squared stays clearer than exponential at short range and
    // the same density.
    let at_ten = |harness: &mut Harness, fog_descriptor| {
        fog(harness, Some(fog_descriptor));
        move_box(harness, -10.0);
        let (_, rgba) = harness.render(&view);
        rgb(&rgba, CENTER)
    };
    fog(&mut harness, None);
    move_box(&mut harness, -10.0);
    let (_, rgba) = harness.render(&view);
    let clear = rgb(&rgba, CENTER);
    let exponential = at_ten(
        &mut harness,
        FogDescriptor::Exponential {
            color: fog_color,
            density: 0.05,
        },
    );
    let squared = at_ten(
        &mut harness,
        FogDescriptor::ExponentialSquared {
            color: fog_color,
            density: 0.05,
        },
    );
    assert!(
        distance(squared, clear) < distance(exponential, clear),
        "clear {clear:?}, exponential {exponential:?}, squared {squared:?}"
    );
    assert!(distance(exponential, clear) > 10);
}

/// Boxes under a strong white sun, before a plain background.
fn bright_boxes(harness: &mut Harness) {
    let colors = [
        [1.0, 1.0, 1.0, 1.0],
        [1.0, 0.45, 0.1, 1.0],
        [0.15, 0.35, 1.0, 1.0],
    ];
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor { color: BACKGROUND }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(90),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 1.0, 1.0],
                intensity: 9.0,
                enabled: true,
                direction: [-0.3, -0.5, -1.0],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(91),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0, 1.0, 1.0],
                intensity: 0.6,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ];
    for (index, color) in colors.into_iter().enumerate() {
        let id = format!("material/box-{index}");
        let mesh = format!("mesh/box-{index}");
        ops.push(RenderDiff::DefineMaterial {
            material: material(&id, color, None),
        });
        ops.push(static_mesh(
            &mesh,
            box_mesh([-0.6, -0.6, -0.6], [0.6, 0.6, 0.6], |_| 0),
            &id,
        ));
        let x = index as f32 * 1.7 - 1.7;
        ops.push(instance(
            index as u64 + 1,
            None,
            &mesh,
            transform([x, 0.0, -5.0], 25.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
}

fn tone(harness: &mut Harness, operator: ToneMappingOperator, exposure: f32) -> Vec<u8> {
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetToneMapping {
            tone_mapping: ToneMappingDescriptor { operator, exposure },
        },
    )]);
    harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0)).1
}

#[test]
fn tone_mapping_compresses_highlights_scales_by_exposure_and_leaves_the_background() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    bright_boxes(&mut harness);
    // The orange box's face toward the sun.
    let orange = CENTER;
    let none = tone(&mut harness, ToneMappingOperator::None, 1.0);
    let neutral = tone(&mut harness, ToneMappingOperator::Neutral, 1.0);
    let aces = tone(&mut harness, ToneMappingOperator::AcesFilmic, 1.0);
    let aces_dim = tone(&mut harness, ToneMappingOperator::AcesFilmic, 0.25);
    assert_screenshot("tone-mapping-neutral", &neutral);
    assert_screenshot("tone-mapping-aces", &aces);

    let clipped = rgb(&none, orange);
    assert!(
        clipped[0] == 255,
        "without tone mapping the sunlit face clips: {clipped:?}"
    );
    for (name, frame) in [("neutral", &neutral), ("aces", &aces)] {
        let [r, g, b] = rgb(frame, orange);
        assert!(
            r < 255 && r > g && g > b,
            "{name} keeps the highlight's hue: {:?}",
            [r, g, b]
        );
        assert!(
            distance(rgb(frame, CORNER), rgb(&none, CORNER)) <= SAME,
            "{name} leaves the background"
        );
    }
    let [bright, dim] = [rgb(&aces, orange), rgb(&aces_dim, orange)];
    assert!(
        (0..3).all(|channel| dim[channel] < bright[channel]),
        "exposure 0.25 is darker: {dim:?} {bright:?}"
    );

    // Back to none reproduces the untouched frame.
    let again = tone(&mut harness, ToneMappingOperator::None, 1.0);
    assert_eq!(again, none);
}

/// A harness with no light of its own.
fn unlit() -> Harness {
    Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    })
}

/// What a box emitting exactly `emission`, with no light on it, draws to.
fn emitted(harness: &mut Harness, operator: ToneMappingOperator, emission: [f32; 3]) -> [i32; 3] {
    harness.clear();
    let mut glow = material("material/glow", [0.0, 0.0, 0.0, 1.0], None);
    glow.emission_color = emission;
    glow.emission_intensity = 1.0;
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor { color: BACKGROUND }),
        RenderDiff::DefineMaterial { material: glow },
        static_mesh(
            "mesh/glow",
            box_mesh([-0.5, -0.5, -0.5], [0.5, 0.5, 0.5], |_| 0),
            "material/glow",
        ),
        instance(
            1,
            None,
            "mesh/glow",
            transform([0.0, 0.0, -5.0], 0.0, [1.0; 3]),
        ),
    ]);
    rgb(&tone(harness, operator, 1.0), CENTER)
}

/// Below the knee the operator is `None` to the pixel, down to the darkest
/// values a low-key palette holds.
#[test]
fn rolloff_leaves_a_dark_ramp_exact() {
    let mut harness = unlit();
    for shade in [[1.0, 1.0, 1.0], [1.0, 0.55, 0.2], [0.1, 0.3, 1.0]] {
        let mut brightest = 0;
        for value in [0.0015, 0.005, 0.02, 0.06, 0.15, 0.3, 0.5, 0.7, 0.85, 0.895] {
            let emission = shade.map(|channel| channel * value);
            let plain = emitted(&mut harness, ToneMappingOperator::None, emission);
            assert_eq!(
                emitted(&mut harness, ToneMappingOperator::Rolloff, emission),
                plain,
                "{emission:?}"
            );
            let peak = plain.into_iter().max().unwrap();
            assert!(peak > brightest, "each step draws brighter: {emission:?}");
            brightest = peak;
        }
    }
}

/// Above the knee a saturated emission keeps its channels' shares where
/// `None` clips the peak and lets the others catch it up, and brighter stays
/// brighter.
#[test]
fn rolloff_keeps_a_saturated_lights_hue_where_none_clips_it() {
    let mut harness = unlit();
    let decode = |channel: i32| {
        let value = channel as f32 / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let emission = [4.0, 1.0, 0.25];
    let [_, g, _] = emitted(&mut harness, ToneMappingOperator::None, emission);
    assert_eq!(g, 255, "None clips green too, turning the colour yellow");
    let [r, g, b] = emitted(&mut harness, ToneMappingOperator::Rolloff, emission);
    assert!(r < 256 && r > 245, "red rolls off toward 1: {r}");
    let (green, blue) = (decode(g) / decode(r), decode(b) / decode(r));
    assert!((green - 0.25).abs() < 0.01, "green's share: {green}");
    assert!((blue - 0.0625).abs() < 0.01, "blue's share: {blue}");

    let mut peak = |value: f32| {
        emitted(
            &mut harness,
            ToneMappingOperator::Rolloff,
            [value, 0.0, 0.0],
        )[0]
    };
    assert!(peak(1.0) < peak(1.4), "brighter stays brighter");
    assert!(peak(0.95) < peak(1.0), "and the knee has no flat step");
}

/// A box straight ahead glowing far past white.
fn glowing_box(harness: &mut Harness) {
    let mut glow = material("material/glow", [1.0, 0.8, 0.5, 1.0], None);
    glow.emission_color = [1.0, 0.8, 0.5];
    glow.emission_intensity = 6.0;
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor { color: BACKGROUND }),
        RenderDiff::DefineMaterial { material: glow },
        static_mesh(
            "mesh/glow",
            box_mesh([-0.5, -0.5, -0.5], [0.5, 0.5, 0.5], |_| 0),
            "material/glow",
        ),
        instance(
            1,
            None,
            "mesh/glow",
            transform([0.0, 0.0, -5.0], 0.0, [1.0; 3]),
        ),
    ]);
}

#[test]
fn bloom_spreads_bright_light_past_its_surface_and_off_changes_nothing() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |bloom: Option<BloomDescriptor>| {
        harness.clear();
        glowing_box(&mut harness);
        harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetBloom {
            bloom,
        })]);
        harness.render(&view).1
    };
    let plain = render(None);
    let glowing = render(Some(BloomDescriptor {
        threshold: 1.0,
        intensity: 1.0,
    }));
    // Beside the box's right edge (it spans about 57 pixels at 5 m), and far
    // off in the corner.
    let beside = (CENTER.0 + 40, CENTER.1);
    assert_eq!(
        rgb(&plain, beside),
        rgb(&plain, CORNER),
        "background beside the box"
    );
    assert!(
        distance(rgb(&glowing, beside), rgb(&plain, beside)) > 15,
        "the glow reaches past the box: {:?} {:?}",
        rgb(&glowing, beside),
        rgb(&plain, beside)
    );
    assert!(distance(rgb(&glowing, CORNER), rgb(&plain, CORNER)) <= SAME);
    // Zero intensity draws what no bloom draws.
    let zero = render(Some(BloomDescriptor {
        threshold: 1.0,
        intensity: 0.0,
    }));
    assert_eq!(zero, plain);
}

/// A few pixels of the world are infinitely bright. Bloom leaves them out,
/// where it once spread them over a hard-edged square of the picture
/// (#12335): the picture is the one without bloom.
#[test]
fn a_pixel_that_is_not_finite_does_not_spread_through_bloom() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |bloom: Option<BloomDescriptor>| {
        harness.clear();
        let mut glow = material("material/glow", [1.0; 4], None);
        glow.emission_color = [1e30; 3];
        glow.emission_intensity = 1e30;
        harness.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
                color: [0.0, 0.0, 0.0, 1.0],
            }),
            RenderDiff::DefineMaterial { material: glow },
            static_mesh(
                "mesh/glow",
                box_mesh([-0.05; 3], [0.05; 3], |_| 0),
                "material/glow",
            ),
            instance(
                1,
                None,
                "mesh/glow",
                transform([0.0, 0.0, -5.0], 0.0, [1.0; 3]),
            ),
            RenderDiff::Environment(EnvironmentOp::SetBloom { bloom }),
        ]);
        harness.render(&view).1
    };
    let plain = render(None);
    assert!(
        distance(rgb(&plain, CENTER), rgb(&plain, CORNER)) > 100,
        "the box shows: {:?}",
        rgb(&plain, CENTER)
    );
    let bloomed = render(Some(BloomDescriptor {
        threshold: 1.0,
        intensity: 1.0,
    }));
    let changed = plain
        .as_chunks::<4>()
        .0
        .iter()
        .zip(bloomed.as_chunks::<4>().0)
        .filter(|(plain, bloomed)| plain != bloomed)
        .count();
    assert!(changed <= 16, "bloom changed {changed} pixels");
}

#[test]
fn auto_exposure_brings_the_world_to_its_target_luminance() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    let mut harness = Harness::new(RendererOptions::default());
    box_ahead(&mut harness, [0.2, 0.2, 0.2, 1.0]);
    move_box(&mut harness, -0.7);
    let mut seconds = 0.0;
    // The first frame under a target, and the one ten seconds later, which
    // bring the exposure from one target to the next.
    let mut exposed = |target_luminance| {
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetAutoExposure {
                auto_exposure: Some(AutoExposureDescriptor {
                    speed: 2.0,
                    min_exposure: 0.01,
                    max_exposure: 100.0,
                    target_luminance,
                }),
            },
        )]);
        let first = rgb(&harness.render(&view).1, CENTER);
        seconds += 10.0;
        harness.renderer.set_animation_time(seconds);
        (first, rgb(&harness.render(&view).1, CENTER))
    };
    let (first, settled) = exposed(0.045);
    assert!(
        distance(first, settled) <= SAME,
        "the first frame of all takes its target at once: {first:?}, then {settled:?}"
    );
    let (dim, grey, bright) = (settled[0], exposed(0.18).1[0], exposed(0.72).1[0]);
    assert!(
        dim + 30 < grey && grey + 30 < bright,
        "targets of 0.045, 0.18 and 0.72 drew {dim}, {grey} and {bright}"
    );
}

#[test]
fn auto_exposure_brings_bright_and_dim_worlds_toward_middle_grey_over_presentation_time() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    let auto = AutoExposureDescriptor {
        speed: 2.0,
        min_exposure: 0.01,
        max_exposure: 100.0,
        target_luminance: AutoExposureDescriptor::MIDDLE_GREY,
    };
    let lit = |harness: &mut Harness, color: f32| {
        // The box fills the view.
        harness.apply(vec![RenderDiff::DefineMaterial {
            material: material("material/box", [color, color, color, 1.0], None),
        }]);
    };
    let centre = |harness: &mut Harness, seconds: f64| {
        harness.renderer.set_animation_time(seconds);
        rgb(&harness.render(&view).1, CENTER)[0]
    };
    let mut harness = Harness::new(RendererOptions::default());
    box_ahead(&mut harness, [1.0; 4]);
    move_box(&mut harness, -0.7);
    let mut fixed = Harness::new(RendererOptions::default());
    box_ahead(&mut fixed, [1.0; 4]);
    move_box(&mut fixed, -0.7);
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetAutoExposure {
            auto_exposure: Some(auto),
        },
    )]);
    // Bright and dim worlds differ by 20× without it.
    lit(&mut fixed, 1.0);
    let fixed_bright = centre(&mut fixed, 0.0);
    lit(&mut fixed, 0.05);
    let fixed_dim = centre(&mut fixed, 0.0);
    assert!(fixed_bright > fixed_dim + 100, "{fixed_bright} {fixed_dim}");
    // The first frame takes its exposure at once.
    lit(&mut harness, 1.0);
    let bright = centre(&mut harness, 0.0);
    // The world dims: held time keeps the exposure, so the view goes dark.
    lit(&mut harness, 0.05);
    let held = centre(&mut harness, 0.0);
    assert!(held + 50 < bright, "{held} {bright}");
    // A second later the exposure has come most of the way, and after ten
    // the dim world reads as the bright one did.
    let later = centre(&mut harness, 1.0);
    let settled = centre(&mut harness, 10.0);
    assert!(
        held < later && later < settled + 3,
        "{held} {later} {settled}"
    );
    assert!((settled - bright).abs() <= 6, "{settled} {bright}");
}

#[test]
fn the_world_its_bloom_and_exposure_and_its_finish_are_timed() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    let mut harness = Harness::new(RendererOptions::default());
    glowing_box(&mut harness);
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBloom {
            bloom: Some(BloomDescriptor {
                threshold: 1.0,
                intensity: 1.0,
            }),
        }),
        RenderDiff::Environment(EnvironmentOp::SetAutoExposure {
            auto_exposure: Some(AutoExposureDescriptor {
                speed: 1.0,
                min_exposure: 0.1,
                max_exposure: 10.0,
                target_luminance: AutoExposureDescriptor::MIDDLE_GREY,
            }),
        }),
    ]);
    // Stamps read back a frame or more after they are written.
    for frame in 0..30 {
        harness.renderer.set_animation_time(f64::from(frame) / 60.0);
        harness.render(&view);
    }
    let readout = harness.renderer.gpu_readout();
    eprintln!("timestamps {}, {:?}", readout.timestamps, readout.passes);
    for name in ["world", "bloom-exposure", "finish"] {
        let pass = readout
            .passes
            .iter()
            .find(|pass| pass.pass == name)
            .unwrap_or_else(|| panic!("{name} is reported"));
        if readout.timestamps {
            assert!(pass.timed_frames > 0, "{name}: no timed frame");
            assert!(pass.median_gpu_ms.is_finite() && pass.median_gpu_ms >= 0.0);
        } else {
            assert_eq!(pass.timed_frames, 0, "{name}: untimed without queries");
        }
    }
}

#[test]
fn colour_grading_warms_cools_desaturates_and_steepens_the_world_but_not_the_background() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |color: [f32; 4], grading: Option<ColorGradingDescriptor>| {
        harness.clear();
        box_ahead(&mut harness, color);
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetColorGrading {
                color_grading: grading,
            },
        )]);
        harness.render(&view).1
    };
    let grade = |temperature, tint, contrast, saturation| {
        Some(ColorGradingDescriptor {
            temperature,
            tint,
            contrast,
            saturation,
        })
    };
    let grey = [0.5, 0.5, 0.5, 1.0];
    let plain = render(grey, None);
    // Neutral grading draws what no grading draws.
    let neutral = render(grey, grade(0.0, 0.0, 0.0, 0.0));
    assert!(distance(rgb(&neutral, CENTER), rgb(&plain, CENTER)) <= SAME);
    let [r, g, b] = rgb(&plain, CENTER);
    let [warm_r, _, warm_b] = rgb(&render(grey, grade(0.8, 0.0, 0.0, 0.0)), CENTER);
    assert!(
        warm_r > r + 5 && warm_b + 5 < b,
        "warm {warm_r} {warm_b} from {r} {b}"
    );
    let [cool_r, _, cool_b] = rgb(&render(grey, grade(-0.8, 0.0, 0.0, 0.0)), CENTER);
    assert!(
        cool_r + 5 < r && cool_b > b + 5,
        "cool {cool_r} {cool_b} from {r} {b}"
    );
    let [_, magenta_g, _] = rgb(&render(grey, grade(0.0, 0.8, 0.0, 0.0)), CENTER);
    assert!(magenta_g + 5 < g, "tint {magenta_g} from {g}");
    // No saturation turns a red box grey.
    let red = [0.8, 0.1, 0.1, 1.0];
    let [gr, gg, gb] = rgb(&render(red, grade(0.0, 0.0, 0.0, -1.0)), CENTER);
    assert!(
        gr.abs_diff(gg) <= 1 && gg.abs_diff(gb) <= 1,
        "{gr} {gg} {gb}"
    );
    // More contrast takes a dark box darker and a bright one brighter.
    let dark = [0.05, 0.05, 0.05, 1.0];
    let bright = [1.0; 4];
    let steeper = grade(0.0, 0.0, 0.5, 0.0);
    assert!(rgb(&render(dark, steeper), CENTER)[0] < rgb(&render(dark, None), CENTER)[0]);
    assert!(rgb(&render(bright, steeper), CENTER)[0] > rgb(&render(bright, None), CENTER)[0]);
    // The background is never graded.
    let warm = render(grey, grade(0.8, 0.0, 0.5, 0.5));
    assert_eq!(rgb(&warm, CORNER), rgb(&plain, CORNER));
}

/// A directional light travelling along `direction`.
fn sun(harness: &mut Harness, direction: [f32; 3]) {
    harness.apply(vec![RenderDiff::CreateLight {
        handle: RenderHandle::new(50),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0, 0.9, 0.7],
            intensity: 2.0,
            enabled: true,
            direction,
            range: None,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }]);
}

#[test]
fn atmospheric_fog_thins_with_height_and_turns_toward_the_haze_near_the_sun() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    let thick = FogDescriptor::Exponential {
        color: [0.2, 0.3, 0.6],
        density: 0.2,
    };
    // The box straight ahead, fogged, with the sun travelling along
    // `sun_direction` (if any) and the atmosphere set.
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |fogged: bool,
                      sun_direction: Option<[f32; 3]>,
                      atmosphere: Option<AtmosphereDescriptor>| {
        harness.clear();
        box_ahead(&mut harness, [0.8, 0.8, 0.8, 1.0]);
        fog(&mut harness, fogged.then_some(thick));
        if let Some(direction) = sun_direction {
            sun(&mut harness, direction);
        }
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetAtmosphere { atmosphere },
        )]);
        rgb(&harness.render(&view).1, CENTER)
    };
    let atmosphere = |base: f32, falloff: f32, exponent: f32| AtmosphereDescriptor {
        fog_base_height: base,
        fog_falloff_height: falloff,
        haze_color: [1.0, 0.5, 0.1],
        haze_exponent: exponent,
        ..Default::default()
    };
    let clear = render(false, None, None);
    let fogged = render(true, None, None);
    // Zero values draw today's fog exactly.
    assert_eq!(
        render(true, None, Some(AtmosphereDescriptor::default())),
        fogged
    );
    // Fog based far below the camera is thin air at its height; based above
    // it, thicker.
    let thin = render(true, None, Some(atmosphere(-10.0, 2.0, 0.0)));
    let thicker = render(true, None, Some(atmosphere(4.0, 2.0, 0.0)));
    assert!(
        distance(thin, clear) * 4 < distance(fogged, clear),
        "{thin:?} {fogged:?} {clear:?}"
    );
    assert!(
        distance(thicker, clear) > distance(fogged, clear),
        "{thicker:?} {fogged:?}"
    );
    // Looking into the sun (it travels toward the camera), the fog turns
    // toward the haze colour; with the sun behind, it does not.
    let toward = Some([0.0, 0.0, 1.0]);
    let behind = Some([0.0, 0.0, -1.0]);
    let [r, _, b] = render(true, toward, None);
    let [hazy_r, _, hazy_b] = render(true, toward, Some(atmosphere(0.0, 0.0, 4.0)));
    assert!(
        hazy_r > r + 10 && hazy_b + 10 < b,
        "{hazy_r} {hazy_b} from {r} {b}"
    );
    assert_eq!(
        render(true, behind, Some(atmosphere(0.0, 0.0, 4.0))),
        render(true, behind, None)
    );
}

#[test]
fn the_sun_draws_its_disc_and_halo_over_the_clear_colour_only_when_set() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    // Nothing in the world: only the background.
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |atmosphere: Option<AtmosphereDescriptor>| {
        harness.clear();
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetBackgroundColor { color: BACKGROUND },
        )]);
        // Straight ahead of the camera.
        sun(&mut harness, [0.0, 0.0, 1.0]);
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetAtmosphere { atmosphere },
        )]);
        harness.render(&view).1
    };
    let plain = render(None);
    let disc = render(Some(AtmosphereDescriptor {
        sun_radius_degrees: 3.0,
        ..Default::default()
    }));
    let halo = render(Some(AtmosphereDescriptor {
        sun_halo: 0.5,
        ..Default::default()
    }));
    let off = render(Some(AtmosphereDescriptor::default()));
    assert_eq!(off, plain);
    // The disc is the sun's colour at the centre and leaves the corner.
    assert!(rgb(&disc, CENTER)[0] > 240, "{:?}", rgb(&disc, CENTER));
    assert_eq!(rgb(&disc, CORNER), rgb(&plain, CORNER));
    // The halo brightens around the centre, fading outward.
    let near = (CENTER.0 + 12, CENTER.1);
    let far = (CENTER.0 + 60, CENTER.1);
    let gain = |at| distance(rgb(&halo, at), rgb(&plain, at));
    assert!(
        gain(near) > gain(far) && gain(near) > 10,
        "{} {}",
        gain(near),
        gain(far)
    );
}

#[test]
fn sun_shafts_stream_past_what_covers_the_sun_and_draw_nothing_with_the_sun_out_of_view() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    // The sun about 14° above the view's centre (about 39 pixels up), the
    // box at the centre below it.
    let ahead = [0.0, -0.25, 1.0];
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |with_box: bool, travel: [f32; 3], shafts: Option<SunShaftsDescriptor>| {
        harness.clear();
        if with_box {
            box_ahead(&mut harness, [0.3, 0.3, 0.3, 1.0]);
        } else {
            harness.apply(vec![RenderDiff::Environment(
                EnvironmentOp::SetBackgroundColor { color: BACKGROUND },
            )]);
        }
        sun(&mut harness, travel);
        harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetSunShafts {
            sun_shafts: shafts,
        })]);
        harness.render(&view).1
    };
    let on = Some(SunShaftsDescriptor {
        intensity: 4.0,
        length: 0.0,
    });
    let plain = render(true, ahead, None);
    let streaming = render(true, ahead, on);
    // The sky between the sun and the box brightens.
    let above = (CENTER.0, CENTER.1 - 25);
    assert!(
        distance(rgb(&streaming, above), rgb(&plain, above)) > 20,
        "{:?} {:?}",
        rgb(&streaming, above),
        rgb(&plain, above)
    );
    // Below the box its rays are covered: the sky there gains less than
    // with no box in the way (weak enough that neither saturates).
    let weak = Some(SunShaftsDescriptor {
        intensity: 1.0,
        length: 0.0,
    });
    let below = (CENTER.0, CENTER.1 + 22);
    let open_plain = render(false, ahead, None);
    let open = render(false, ahead, weak);
    let streaming = render(true, ahead, weak);
    let gain = |image: &[u8], base: &[u8]| distance(rgb(image, below), rgb(base, below));
    assert!(
        gain(&open, &open_plain) > gain(&streaming, &plain) + 5,
        "open {} covered {}",
        gain(&open, &open_plain),
        gain(&streaming, &plain)
    );
    // Off at zero intensity, with the sun behind the camera and with it
    // below the horizon.
    let zero = Some(SunShaftsDescriptor {
        intensity: 0.0,
        length: 0.5,
    });
    assert_eq!(render(true, ahead, zero), plain);
    let behind = [0.0, -0.25, -1.0];
    assert_eq!(render(true, behind, on), render(true, behind, None));
    let below_horizon = [0.0, 0.25, 1.0];
    assert_eq!(
        render(true, below_horizon, on),
        render(true, below_horizon, None)
    );
}

/// Toward a low sun 25° right of the view and 4° up, and where its disc
/// falls in the image.
const LOW_SUN: [f32; 3] = [0.4216, 0.0698, -0.9041];
const LOW_SUN_PIXEL: (u32, u32) = (233, 78);

#[test]
fn the_sun_blooms_at_its_radiance_where_it_shows_and_not_through_what_stands_before_it() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    // The box ahead lit by a low sun dimmed toward the horizon, its disc
    // drawn at `radiance`, with bloom or not, and a tree's crown standing
    // before the disc or not.
    let mut harness = unlit();
    let mut render = |radiance: f32, bloom: bool, tree: bool| {
        harness.clear();
        box_ahead(&mut harness, [0.8, 0.8, 0.8, 1.0]);
        harness.apply(vec![
            RenderDiff::CreateLight {
                handle: RenderHandle::new(50),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0, 0.7, 0.4],
                    intensity: 0.2,
                    enabled: true,
                    direction: LOW_SUN.map(|value| -value),
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            },
            RenderDiff::Environment(EnvironmentOp::SetAtmosphere {
                atmosphere: Some(AtmosphereDescriptor {
                    sun_radius_degrees: 1.5,
                    sun_radiance: radiance,
                    ..Default::default()
                }),
            }),
            RenderDiff::Environment(EnvironmentOp::SetBloom {
                bloom: bloom.then_some(BloomDescriptor {
                    threshold: 1.0,
                    intensity: 1.0,
                }),
            }),
        ]);
        if tree {
            // 1.2 m across, 10 m off along the sun: about 7° wide.
            harness.apply(vec![
                static_mesh(
                    "mesh/crown",
                    box_mesh([-0.6, -0.6, -0.6], [0.6, 0.6, 0.6], |_| 0),
                    "material/box",
                ),
                instance(
                    2,
                    None,
                    "mesh/crown",
                    transform(LOW_SUN.map(|value| value * 10.0), 0.0, [1.0; 3]),
                ),
            ]);
        }
        harness.render(&view).1
    };
    // In view the disc blooms past its rim at a radiance, and not without.
    let beside = (LOW_SUN_PIXEL.0 + 12, LOW_SUN_PIXEL.1);
    let blooming = render(40.0, true, false);
    let plain = render(0.0, true, false);
    assert!(
        distance(rgb(&blooming, beside), rgb(&plain, beside)) > 15,
        "{:?} {:?}",
        rgb(&blooming, beside),
        rgb(&plain, beside)
    );
    assert_eq!(rgb(&plain, beside), rgb(&plain, CORNER));
    // Behind the crown neither the disc nor its bloom shows.
    assert_eq!(render(40.0, true, true), render(0.0, true, true));
    // The disc shows at full brightness at a radiance whatever the light's
    // intensity, while the light on the box is unchanged.
    let dimmed = render(0.0, false, false);
    let full = render(1.0, false, false);
    assert!(
        rgb(&full, LOW_SUN_PIXEL)[1] > rgb(&dimmed, LOW_SUN_PIXEL)[1] + 40,
        "{:?} {:?}",
        rgb(&full, LOW_SUN_PIXEL),
        rgb(&dimmed, LOW_SUN_PIXEL)
    );
    assert_ne!(rgb(&dimmed, CENTER), rgb(&dimmed, CORNER), "the box is lit");
    assert_eq!(rgb(&full, CENTER), rgb(&dimmed, CENTER));
    assert_eq!(
        rgb(&render(40.0, false, false), CENTER),
        rgb(&dimmed, CENTER)
    );
}

#[test]
fn a_translucent_surface_over_the_sun_dims_its_bloom_and_takes_none_of_its_light() {
    let view = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    // The low sun's disc at radiance 40 under bloom of `intensity` (None:
    // off), seen through an unlit black card 10 m off along the sun of
    // `opacity` (None: no card; 1 opaque).
    let mut harness = unlit();
    let mut render = |intensity: Option<f32>, opacity: Option<f32>| {
        harness.clear();
        harness.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetBackgroundColor { color: BACKGROUND }),
            RenderDiff::CreateLight {
                handle: RenderHandle::new(50),
                parent: None,
                light: LightDescriptor::Directional {
                    color: [1.0, 0.7, 0.4],
                    intensity: 0.2,
                    enabled: true,
                    direction: LOW_SUN.map(|value| -value),
                    range: None,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                },
            },
            RenderDiff::Environment(EnvironmentOp::SetAtmosphere {
                atmosphere: Some(AtmosphereDescriptor {
                    sun_radius_degrees: 1.5,
                    sun_radiance: 40.0,
                    ..Default::default()
                }),
            }),
            RenderDiff::Environment(EnvironmentOp::SetBloom {
                bloom: intensity.map(|intensity| BloomDescriptor {
                    threshold: 1.0,
                    intensity,
                }),
            }),
        ]);
        if let Some(opacity) = opacity {
            let mut card = material("material/card", [0.0, 0.0, 0.0, opacity], None);
            card.unlit = true;
            if opacity < 1.0 {
                card.alpha_mode = MaterialAlphaModeDescriptor::Blend;
            }
            harness.apply(vec![
                RenderDiff::DefineMaterial { material: card },
                static_mesh(
                    "mesh/card",
                    box_mesh([-0.6, -0.6, -0.05], [0.6, 0.6, 0.05], |_| 0),
                    "material/card",
                ),
                instance(
                    2,
                    None,
                    "mesh/card",
                    transform(LOW_SUN.map(|value| value * 10.0), 0.0, [1.0; 3]),
                ),
            ]);
        }
        harness.render(&view).1
    };
    let most = |a: &[u8], b: &[u8]| {
        a.iter()
            .zip(b)
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .max()
            .unwrap()
    };
    // A faint bloom adds only faint light, through a card or not: the
    // sun's light reaches nothing but bloom.
    for opacity in [None, Some(0.5), Some(1.0)] {
        let faint = render(Some(1e-4), opacity);
        let off = render(None, opacity);
        assert!(
            most(&faint, &off) <= SAME,
            "{opacity:?}: {}",
            most(&faint, &off)
        );
    }
    // The card dims the bloom around the disc by its opacity.
    let beside = (LOW_SUN_PIXEL.0 + 12, LOW_SUN_PIXEL.1);
    let mut gain = |opacity| {
        distance(
            rgb(&render(Some(0.05), opacity), beside),
            rgb(&render(None, opacity), beside),
        )
    };
    let (open, veiled, opaque) = (gain(None), gain(Some(0.5)), gain(Some(1.0)));
    assert!(
        open > veiled + 5 && veiled > opaque + 5 && opaque <= SAME,
        "open {open}, veiled {veiled}, opaque {opaque}"
    );
}
