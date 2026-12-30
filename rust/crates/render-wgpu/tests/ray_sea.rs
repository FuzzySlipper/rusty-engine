//! The sea as rays meet it (`ray_sea.wgsl`): what it sends back in the
//! offline reference, where it is not met, and that a mirror turned to it and
//! a cliff beside it show it live.

mod support;

use std::sync::Arc;

use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_wgpu::{
    Gpu, OffscreenTarget, ReferenceLobes, ReferencePart, ReferenceRequest, RendererOptions,
};
use support::*;
use svc_ocean::{Coast, Sea, SeaConditions, SeaState};

const HULL: u64 = 5;
const MIRROR: u64 = 20;
const DEPTH: f64 = 200.0;
/// The pixels of a reference.
const SEEN: (u32, u32) = (64, 36);

fn environment(op: EnvironmentOp) -> RenderDiff {
    RenderDiff::Environment(op)
}

fn sea(conditions: SeaConditions) -> RenderDiff {
    environment(EnvironmentOp::SetOcean {
        ocean: Some(OceanDescriptor {
            sea: SeaState::new(
                Sea {
                    seed: 11,
                    depth: DEPTH,
                },
                conditions,
            ),
            coming: Vec::new(),
            epoch: 0.0,
            anchor: [0.0; 3],
            look: OceanLook {
                foam: 0.0,
                ..OceanLook::default()
            },
        }),
    })
}

/// Water with hardly a ripple.
fn calm() -> SeaConditions {
    SeaConditions {
        wind: [0.5, 0.0],
        fetch: 200.0,
        ..SeaConditions::default()
    }
}

/// Light of radiance 1 from everywhere.
fn even_light() -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(90),
        parent: None,
        light: LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: std::f32::consts::PI,
            enabled: true,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
            range: None,
        },
    }
}

fn tracing(gpu: &Gpu) -> Option<Harness> {
    let harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    if let Some((_, refused)) = harness.renderer.ray_reference_refusal() {
        eprintln!("no reference here: {refused}");
        return None;
    }
    Some(harness)
}

/// The mean light of the reference's middle half from `view`.
fn middle(harness: &mut Harness, view: &RendererCompositionCamera) -> [f32; 3] {
    harness
        .renderer
        .set_view_composition(&composition_of(view.clone()), 0.0);
    let light = harness
        .renderer
        .render_reference(
            ReferenceRequest {
                width: SEEN.0,
                height: SEEN.1,
                samples: 16,
                batches: 4,
                seed: 7,
                surfaces: 8,
                lobes: ReferenceLobes::Material,
            },
            0.0,
            |_| {},
        )
        .expect("the reference renders");
    assert!(light.dropped().iter().all(|share| *share == 0.0));
    let total = light.light(ReferencePart::Total);
    let mut sum = [0.0; 3];
    let mut count = 0.0;
    for y in SEEN.1 / 4..3 * SEEN.1 / 4 {
        for x in SEEN.0 / 4..3 * SEEN.0 / 4 {
            for (sum, light) in sum.iter_mut().zip(total[(y * SEEN.0 + x) as usize]) {
                *sum += light;
            }
            count += 1.0;
        }
    }
    sum.map(|sum| sum / count)
}

/// The share of light flat water mirrors toward the middle half of a view
/// that looks `pitch` degrees up, by Schlick.
fn mirrored_over_the_middle(pitch: f64) -> f32 {
    const STEPS: u32 = 32;
    // The harness's cameras see 60 degrees up and down.
    let up = 30.0f64.to_radians().tan();
    let right = up * f64::from(SEEN.0) / f64::from(SEEN.1);
    let (sin, cos) = pitch.to_radians().sin_cos();
    let mut sum = 0.0;
    for step in 0..STEPS * STEPS {
        let at = |cell: u32| (f64::from(cell) + 0.5) / f64::from(STEPS) - 0.5;
        let (x, y) = (at(step % STEPS) * right, at(step / STEPS) * up);
        let facing = -(y * cos + sin) / (x * x + y * y + 1.0).sqrt();
        sum += 0.02 + 0.98 * (1.0 - facing).powi(5);
    }
    (sum / f64::from(STEPS * STEPS)) as f32
}

/// Calm water under even light mirrors it by Fresnel and sends its own colour
/// back with the rest; what lies close below adds what the water leaves of it.
#[test]
fn calm_water_sends_back_what_fresnel_and_its_colour_say() {
    let (_turn, gpu) = ray_gpu();
    let Some(mut harness) = tracing(&gpu) else {
        return;
    };
    harness.apply(vec![even_light()]);
    let water = OceanLook::default();
    let bed = [0.9f32, 0.1, 0.1];
    // Without wind or swell, and with a breath of wind.
    for conditions in [SeaConditions::default(), calm()] {
        harness.apply(vec![sea(conditions)]);
        for pitch in [-90.0, -50.0] {
            let deep = middle(&mut harness, &camera([0.0, 6.0, 0.0], 0.0, pitch));
            let mirrored = mirrored_over_the_middle(pitch);
            println!("{pitch}: {deep:?}, {mirrored} mirrored");
            for (channel, seen) in deep.into_iter().enumerate() {
                let wanted = mirrored + (1.0 - mirrored) * water.water_color[channel];
                assert!((seen - wanted).abs() < 0.01, "{pitch}: {deep:?} {wanted}");
            }
        }
    }
    harness.apply(coloured_mesh(
        "bed",
        box_mesh([-90.0, -3.0, -90.0], [90.0, -2.0, 90.0], |_| 0),
        [bed[0], bed[1], bed[2], 1.0],
    ));
    harness.apply(vec![instance(3, None, "mesh/bed", Transform::IDENTITY)]);
    // No coast says the sea is shallow here, as none does over a hull.
    let shallow = middle(&mut harness, &camera([0.0, 6.0, 0.0], 0.0, -90.0));
    println!("shallow: {shallow:?}");
    for (channel, seen) in shallow.into_iter().enumerate() {
        let a = water.absorption[channel];
        let through = water.water_color[channel] * (1.0 - (-1.6 * a * 2.0).exp())
            + bed[channel] * (-a * 4.0).exp();
        let wanted = 0.02 + 0.98 * through;
        assert!((seen - wanted).abs() < 0.03, "{shallow:?} {wanted}");
    }
}

/// Rays find no sea in a hull's dry hold, under land, or where a coast gives
/// the water to another; and do beside each.
#[test]
fn no_ray_meets_the_sea_where_there_is_none() {
    let (_turn, gpu) = ray_gpu();
    let Some(mut harness) = tracing(&gpu) else {
        return;
    };
    let mut ops = coloured_mesh(
        "red",
        box_mesh([-3.0, -2.2, -3.0], [3.0, -2.0, 3.0], |_| 0),
        [0.9, 0.1, 0.1, 1.0],
    );
    ops.push(instance(HULL, None, "mesh/red", Transform::IDENTITY));
    ops.extend([even_light(), sea(SeaConditions::sheltered_bay())]);
    ops.push(environment(EnvironmentOp::PlaceOceanDryVolume {
        id: 1,
        volume: OceanDryVolumeDescriptor {
            node: Some(RenderHandle::new(HULL)),
            center: [0.0, 0.5, 0.0],
            half_extents: [2.98, 2.48, 2.98],
            ..OceanDryVolumeDescriptor::default()
        },
    }));
    harness.apply(ops);
    let above = camera([0.0, 3.0, 0.0], 0.0, -90.0);
    let red = |[r, g, _]: [f32; 3]| r > 4.0 * g;
    let dry = middle(&mut harness, &above);
    assert!(red(dry), "the hold's floor: {dry:?}");
    harness.apply(vec![environment(EnvironmentOp::RemoveOceanDryVolume {
        id: 1,
    })]);
    let flooded = middle(&mut harness, &above);
    assert!(!red(flooded), "the sea over it: {flooded:?}");

    const SIDE: usize = 41;
    let coast = Coast {
        share: (0..SIDE * SIDE)
            .map(|at| f32::from(at % SIDE < SIDE / 2))
            .collect(),
        ..Coast::new(
            [-20.0; 2],
            1.0,
            [SIDE; 2],
            vec![-40.0; SIDE * SIDE],
            vec![0.0; SIDE * SIDE],
        )
    };
    harness.apply(coloured_mesh(
        "bed",
        box_mesh([-20.0, -5.0, -20.0], [20.0, -4.0, 20.0], |_| 0),
        [0.9, 0.1, 0.1, 1.0],
    ));
    harness.apply(vec![
        instance(3, None, "mesh/bed", Transform::IDENTITY),
        environment(EnvironmentOp::SetOceanCoast {
            coast: Some(Arc::new(coast)),
        }),
    ]);
    for (x, is_sea) in [(-12.0, true), (12.0, false)] {
        let seen = middle(&mut harness, &camera([x, 3.0, 0.0], 0.0, -90.0));
        assert_eq!(!red(seen), is_sea, "at {x}: {seen:?}");
    }
}

/// A mirror that leans over the sea shows it with none of it in the frame,
/// and nothing of a dry sheet of the same shape once it is gone.
#[test]
fn a_mirror_shows_the_sea_the_frame_does_not() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let shown = |with_sea: bool| {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings: RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Off,
                    ray_traced_reflections: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        harness.target = OffscreenTarget::new(&gpu, WIDTH, HEIGHT, harness.renderer.samples());
        let mut ops = coloured_mesh(
            "mirror",
            box_mesh([-8.0, -8.0, -0.1], [8.0, 8.0, 0.0], |_| 0),
            [1.0, 1.0, 1.0, 1.0],
        );
        if let RenderDiff::DefineMaterial { material } = &mut ops[0] {
            material.roughness = 0.0525;
            material.metalness = 1.0;
            material.screen_reflection = 0.4;
        }
        // It stands over the water, an eye level with it, looking up at it:
        // what it mirrors lies behind the eye and below.
        ops.push(instance(
            MIRROR,
            None,
            "mesh/mirror",
            Transform {
                rotation: [
                    (20.0f32.to_radians()).sin(),
                    0.0,
                    0.0,
                    (20.0f32.to_radians()).cos(),
                ],
                ..transform([0.0, 14.0, -6.0], 0.0, [1.0; 3])
            },
        ));
        ops.push(directional([-0.3, -1.0, 0.2], false));
        if with_sea {
            ops.push(sea(SeaConditions::sheltered_bay()));
        }
        harness.apply(ops);
        let eye = camera([0.0, 10.0, 0.0], 0.0, 35.0);
        harness.render(&eye);
        let (_, picture) = harness.render(&eye);
        keep(&format!("a-mirror-over-the-sea-{with_sea}"), &picture);
        let light = harness.world_light(&eye);
        let mut sum = [0.0; 3];
        for y in HEIGHT / 3..2 * HEIGHT / 3 {
            for x in WIDTH / 3..2 * WIDTH / 3 {
                for (sum, light) in sum.iter_mut().zip(light[(y * WIDTH + x) as usize]) {
                    *sum += light;
                }
            }
        }
        sum
    };
    let (sea, none) = (shown(true), shown(false));
    println!("{sea:?} {none:?}");
    assert!(
        sea[2] > 2.0 * none[2] && sea[2] > 3.0 * sea[0],
        "{sea:?} {none:?}"
    );
}

/// The coast says whose the water is however far from the camera a ray meets
/// it: a dry cut 3 m wide 300 m off, where the map of the waves has texels of
/// 4 m, shows its floor in a mirror, and a canal as wide shows the sea.
#[test]
fn a_cut_or_a_canal_narrower_than_the_map_is_met_as_the_coast_has_it() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    const SIZE: (u32, u32) = (1280, 720);
    // Metres from the middle, and how far each side of it the strip goes.
    const ACROSS: usize = 41;
    const LONG: usize = 401;
    const HALF: f32 = 1.0;
    let middle = |strip: f32, beside: f32| {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings: RendererSettingsDescriptor {
                    antialiasing: Antialiasing::Off,
                    ray_traced_reflections: true,
                    ..RendererSettingsDescriptor::DEFAULT
                },
                ..RendererOptions::default()
            },
        );
        harness.target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1, harness.renderer.samples());
        let mut ops = coloured_mesh(
            "mirror",
            box_mesh([-40.0, 0.0, -6.1], [40.0, 60.0, -6.0], |_| 0),
            [1.0; 4],
        );
        if let RenderDiff::DefineMaterial { material } = &mut ops[0] {
            material.roughness = 0.0525;
            material.metalness = 1.0;
            material.screen_reflection = 0.4;
        }
        ops.push(instance(MIRROR, None, "mesh/mirror", Transform::IDENTITY));
        // Too deep to be seen through the sea at so flat an angle.
        ops.extend(coloured_mesh(
            "bed",
            box_mesh([-20.0, -11.0, 100.0], [20.0, -10.0, 900.0], |_| 0),
            [0.9, 0.1, 0.1, 1.0],
        ));
        ops.push(instance(3, None, "mesh/bed", Transform::IDENTITY));
        ops.push(directional([-0.3, -1.0, 0.2], false));
        ops.push(sea(calm()));
        let share = (0..ACROSS * LONG)
            .map(|at| {
                let x = (at % ACROSS) as f32 - (ACROSS / 2) as f32;
                if x.abs() <= HALF {
                    strip
                } else {
                    beside
                }
            })
            .collect();
        ops.push(environment(EnvironmentOp::SetOceanCoast {
            coast: Some(Arc::new(Coast {
                share,
                ..Coast::new(
                    [-((ACROSS / 2) as f64), 100.0],
                    1.0,
                    [ACROSS, LONG],
                    vec![-40.0; ACROSS * LONG],
                    vec![0.0; ACROSS * LONG],
                )
            })),
        }));
        harness.apply(ops);
        // The mirror's middle shows what lies 300 m behind the eye.
        let eye = camera([0.0, 30.0, 0.0], 0.0, -5.6);
        harness.render(&eye);
        let light = harness.world_light(&eye);
        let mut sum = [0.0; 3];
        for y in SIZE.1 / 2 - 4..SIZE.1 / 2 + 4 {
            for x in SIZE.0 / 2 - 1..SIZE.0 / 2 + 1 {
                for (sum, light) in sum.iter_mut().zip(light[(y * SIZE.0 + x) as usize]) {
                    *sum += light;
                }
            }
        }
        sum
    };
    let red = |[r, g, _]: [f32; 3]| r > 4.0 * g;
    let (cut, canal) = (middle(0.0, 1.0), middle(1.0, 0.0));
    let (dry, open) = (middle(0.0, 0.0), middle(1.0, 1.0));
    println!("a cut {cut:?}, a canal {canal:?}, no sea {dry:?}, no coast {open:?}");
    assert!(red(dry) && red(cut), "a cut: {cut:?}, no sea: {dry:?}");
    assert!(
        !red(open) && !red(canal),
        "a canal: {canal:?}, the sea: {open:?}"
    );
}

/// Rays read the outer coast (and `ClampEdge`) past the fine coast's edge, so
/// inland ground outside the local coast window is not met as sea.
#[test]
fn rays_respect_outer_coast_beyond_the_fine_coast_window() {
    let (_turn, gpu) = ray_gpu();
    let Some(mut harness) = tracing(&gpu) else {
        return;
    };
    harness.apply(vec![even_light(), sea(calm())]);
    harness.apply(coloured_mesh(
        "bed",
        box_mesh([-80.0, -5.0, -40.0], [80.0, -4.0, 40.0], |_| 0),
        [0.9, 0.1, 0.1, 1.0],
    ));
    let fine = Coast {
        share: (0..25).map(|at| f32::from(at % 5 < 2)).collect(),
        ..Coast::new([-10.0; 2], 5.0, [5; 2], vec![-40.0; 25], vec![0.0; 25])
    };
    const OUTER: usize = 9;
    let outer = Coast {
        share: (0..OUTER * OUTER)
            .map(|at| f32::from(at % OUTER < OUTER / 2))
            .collect(),
        beyond: svc_ocean::CoastBeyond::ClampEdge,
        ..Coast::new(
            [-100.0; 2],
            25.0,
            [OUTER; 2],
            vec![-40.0; OUTER * OUTER],
            vec![0.0; OUTER * OUTER],
        )
    };
    harness.apply(vec![
        instance(3, None, "mesh/bed", Transform::IDENTITY),
        environment(EnvironmentOp::SetOceanCoast {
            coast: Some(Arc::new(fine.clone())),
        }),
        environment(EnvironmentOp::SetOceanOuterCoast {
            coast: Some(Arc::new(outer)),
        }),
    ]);
    let red = |[r, g, _]: [f32; 3]| r > 4.0 * g;
    // Both x = -40 and x = 40 lie outside the fine [-10, 10] window: outer governs.
    for (x, is_sea) in [(-40.0, true), (40.0, false)] {
        let seen = middle(&mut harness, &camera([x, 3.0, 0.0], 0.0, -90.0));
        assert_eq!(!red(seen), is_sea, "outer at {x}: {seen:?}");
    }
    // Clear outer and clamp fine's edges instead.
    harness.apply(vec![
        environment(EnvironmentOp::SetOceanOuterCoast { coast: None }),
        environment(EnvironmentOp::SetOceanCoast {
            coast: Some(Arc::new(Coast {
                beyond: svc_ocean::CoastBeyond::ClampEdge,
                ..fine
            })),
        }),
    ]);
    for (x, is_sea) in [(-40.0, true), (40.0, false)] {
        let seen = middle(&mut harness, &camera([x, 3.0, 0.0], 0.0, -90.0));
        assert_eq!(!red(seen), is_sea, "clamped at {x}: {seen:?}");
    }
}
