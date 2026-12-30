//! Powder smoke (`powder.rs`): it hides what is behind it by as much as the
//! smoke itself says (`flow_powder::Bank::seen`), stands in front of what is
//! behind it and behind what is in front, is lit by the sun, parts for what
//! goes through it, and is gone with its clouds. A software adapter draws
//! none. Same harness as `tests/screenshots.rs`.

mod support;

use std::sync::Arc;

use flow_powder::{Bank, Shot};
use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_presentation::{
    ParticleAnchor, ParticleBlendMode, ParticleColorKey, ParticleEmitterDescriptor, ParticleMotion,
    ParticleProjectionOp, ParticleScalarKey, ParticleShape, ParticleVisual, PresentationFrameDiff,
    PresentationOp, PresentationOpMeta,
};
use render_wgpu::RendererOptions;
use support::*;

const EYE: [f64; 3] = [0.0, 1.5, 0.0];
/// Where the smoke stands, and the white wall behind it.
const SMOKE_Z: f32 = -12.0;
const WALL_Z: f32 = -30.0;

/// A white wall that shines by itself, and no light but that.
fn scene() -> Harness {
    wall([1.0; 4])
}

fn wall(color: [f32; 4]) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut paint = material("material/wall", color, None);
    paint.unlit = true;
    harness.apply(vec![
        RenderDiff::DefineMaterial { material: paint },
        static_mesh("mesh/wall", cube(), "material/wall"),
        instance(
            20,
            None,
            "mesh/wall",
            transform([0.0, 0.0, WALL_Z], 0.0, [80.0, 60.0, 0.5]),
        ),
    ]);
    harness
}

/// Charges let off in the open and left for `seconds` in still air, at
/// `SMOKE_Z`.
fn bank(shots: usize, seconds: f32) -> Bank {
    let mut bank = Bank::default();
    for shot in 0..shots {
        bank.discharge(Shot {
            at: [shot as f32 * 0.4 - 0.2 * shots as f32, 1.45, SMOKE_Z],
            direction: [0.0; 3],
            grams: 9.0,
            height: 1.45,
        });
    }
    bank.step(seconds, [0.0, 0.0]);
    bank
}

fn smoke(bank: &Bank, albedo: f32, billows: f32) -> RenderDiff {
    let clouds = bank.clouds.iter().map(|cloud| SmokeCloud {
        at: cloud.at,
        hides: cloud.hides,
        spread: cloud.spread,
        ground: cloud.ground,
    });
    RenderDiff::Environment(EnvironmentOp::SetPowderSmoke {
        smoke: Some(PowderSmokeDescriptor {
            clouds: Arc::new(SmokeClouds(clouds.collect())),
            albedo: [albedo; 3],
            billows,
            ..PowderSmokeDescriptor::default()
        }),
    })
}

fn ahead() -> RendererCompositionCamera {
    camera(EYE, 0.0, 0.0)
}

/// The last of a second's frames, which have settled into one another.
fn settled(harness: &mut Harness) -> Vec<u8> {
    let mut last = Vec::new();
    for frame in 0..40 {
        harness.renderer.set_animation_time(f64::from(frame) / 60.0);
        last = harness.render(&ahead()).1;
    }
    last
}

/// The light in the middle of the picture.
fn middle(frame: &[u8]) -> f32 {
    let middle = mean(
        frame,
        WIDTH / 2 - 6..WIDTH / 2 + 6,
        HEIGHT / 2 - 6..HEIGHT / 2 + 6,
    );
    srgb_linear(middle[1].round() as u8)
}

fn draws(harness: &Harness) -> bool {
    !harness.gpu.is_software()
}

#[test]
fn the_picture_hides_what_the_smoke_does() {
    for (shots, seconds) in [(1, 3.0), (3, 4.0), (12, 6.0)] {
        let mut harness = scene();
        let bare = middle(&settled(&mut harness));
        let bank = bank(shots, seconds);
        // Black smoke without billows: what is left is what comes through.
        harness.apply(vec![smoke(&bank, 0.0, 0.0)]);
        let through = middle(&settled(&mut harness)) / bare;
        let seen = bank.seen(EYE.map(|side| side as f32), [0.0, 1.5, WALL_Z]);
        if !draws(&harness) {
            assert!(
                (through - 1.0).abs() < 0.01,
                "a software adapter draws none"
            );
            not_run::not_run("no smoke is drawn on this adapter");
            return;
        }
        assert!(
            (through - seen).abs() < 0.08,
            "{shots} shots after {seconds} s: {seen} is seen, {through} is drawn"
        );
    }
}

#[test]
fn it_stands_between_and_goes_with_its_clouds() {
    let mut harness = scene();
    let bare = settled(&mut harness);
    harness.apply(vec![smoke(&bank(12, 6.0), 0.0, 0.0)]);
    let hidden = middle(&settled(&mut harness));
    if !draws(&harness) {
        not_run::not_run("no smoke is drawn on this adapter");
        return;
    }
    assert!(hidden < 0.5 * middle(&bare), "{hidden}");
    // The same wall before it is not hidden.
    harness.apply(vec![instance(
        21,
        None,
        "mesh/wall",
        transform([0.0, 1.5, -4.0], 0.0, [3.0, 3.0, 0.2]),
    )]);
    let before = middle(&settled(&mut harness));
    assert!(before > 0.97 * middle(&bare), "{before}");
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(21),
        },
        RenderDiff::Environment(EnvironmentOp::SetPowderSmoke { smoke: None }),
    ]);
    assert!(mean_byte_difference(&bare, &settled(&mut harness)) < 0.02);
}

#[test]
fn the_sun_lights_it() {
    let mut harness = scene();
    harness.apply(vec![smoke(&bank(12, 6.0), 0.97, 0.6)]);
    let dark = middle(&settled(&mut harness));
    harness.apply(vec![directional([0.0, -0.4, -1.0], false)]);
    let lit = middle(&settled(&mut harness));
    if draws(&harness) {
        assert!(lit > dark + 0.1, "{dark} without the sun, {lit} with it");
    }
}

#[test]
fn it_parts_for_what_goes_through() {
    let mut harness = scene();
    harness.apply(vec![smoke(&bank(12, 6.0), 0.0, 0.0)]);
    let whole = middle(&settled(&mut harness));
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetFogStirrer {
            id: 1,
            stirrer: FogStirrerDescriptor {
                position: [0.0, 1.5, SMOKE_Z],
                velocity: [3.0, 0.0, 0.0],
                radius: 3.0,
                push: 0.8,
                clear: 1.0,
                outward: 0.0,
            },
        },
    )]);
    let parted = middle(&settled(&mut harness));
    if draws(&harness) {
        assert!(parted > 1.5 * whole, "{whole} whole, {parted} parted");
    }
}

/// A light hanging at `z` ahead, as wide in the picture wherever that is.
fn spark(harness: &mut Harness, z: f32) {
    let descriptor = ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World {
            position: [0.0, 1.5, z],
        },
        visual: ParticleVisual::Shape {
            shape: ParticleShape::Glow,
        },
        size_mode: Default::default(),
        blend: ParticleBlendMode::Additive,
        softness_metres: 0.1,
        lit: false,
        rate_per_second: 0.0,
        burst_count: 1,
        lifetime_seconds: [100.0, 100.0],
        velocity_min: [0.0; 3],
        velocity_max: [0.0; 3],
        acceleration: [0.0; 3],
        size_curve: vec![ParticleScalarKey {
            age: 0.0,
            value: 0.4 * z.abs(),
        }],
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: [0.6, 0.6, 0.6, 1.0],
        }],
        flipbook_frames_per_second: 0.0,
        seed: 3,
        max_particles: 1,
        visible: true,
        collision: None,
        motion: ParticleMotion::default(),
        backdrop: false,
    };
    let issues = harness.apply_presentation(PresentationFrameDiff::from_ops(vec![
        PresentationOp::Particle {
            meta: PresentationOpMeta::new(0),
            op: ParticleProjectionOp::Emit {
                signal_id: "spark".to_owned(),
                descriptor,
            },
        },
    ]));
    assert!(issues.is_empty(), "{issues:?}");
    harness.renderer.advance_effects(0.01, &|_| None);
}

#[test]
fn it_dims_the_sparks_behind_it() {
    // Black smoke before a black wall: what is seen is the spark.
    let seen = |z: f32, smoky: bool| {
        let mut harness = wall([0.0, 0.0, 0.0, 1.0]);
        if smoky {
            harness.apply(vec![smoke(&bank(12, 6.0), 0.0, 0.0)]);
        }
        spark(&mut harness, z);
        (middle(&settled(&mut harness)), draws(&harness))
    };
    for (z, least, most) in [(-3.0, 0.9, 1.01), (-24.0, 0.0, 0.5)] {
        let (bare, _) = seen(z, false);
        let (left, draws) = seen(z, true);
        if !draws {
            not_run::not_run("no smoke is drawn on this adapter");
            return;
        }
        assert!(bare > 0.05, "the spark shows: {bare}");
        let share = left / bare;
        assert!((least..=most).contains(&share), "at {z}: {share}");
    }
}

/// Dark things before thick dark smoke before a wall that shines: at their
/// edges it is as dark as further off, though they or the smoke move.
#[test]
fn what_stands_before_it_has_no_edge_of_what_is_behind_it() {
    const POST: f32 = -3.0;
    let (across, down) = (WIDTH / 2, HEIGHT / 2);
    // Where the post is at last, how far it goes in a frame, and the wind.
    // Metres; a pixel there is 2 cm wide.
    for (stands, walks, wind) in [
        (0.0, 0.0, 0.0),
        (0.004, 0.0, 0.0),
        (0.009, 0.0, 0.0),
        (0.014, 0.0, 0.0),
        (0.0, 0.0, 1.0),
        (0.0, 0.0, -1.0),
        (0.0, 0.01, 0.0),
        (0.0, -0.01, 0.0),
    ] {
        let mut harness = scene();
        let mut paint = material("material/post", [0.0, 0.0, 0.0, 1.0], None);
        paint.unlit = true;
        harness.apply(vec![
            smoke(&bank(40, 6.0), 0.0, 0.0),
            RenderDiff::Environment(EnvironmentOp::SetWind {
                wind: Some(WindDescriptor {
                    direction: [wind, 0.0],
                    strength: 0.3,
                    gust: 0.0,
                }),
            }),
            RenderDiff::DefineMaterial { material: paint },
            static_mesh("mesh/post", cube(), "material/post"),
        ]);
        let mut frame = Vec::new();
        for at in 0..40 {
            let post = transform(
                [stands + walks * (at - 39) as f32, 1.5, POST],
                0.0,
                [0.3, 4.0, 0.1],
            );
            harness.apply(vec![if at == 0 {
                instance(21, None, "mesh/post", post)
            } else {
                RenderDiff::Update {
                    handle: RenderHandle::new(21),
                    transform: Some(post),
                    material: None,
                    visible: None,
                    metadata: None,
                }
            }]);
            harness.renderer.set_animation_time(f64::from(at) / 60.0);
            frame = harness.render(&ahead()).1;
        }
        if !draws(&harness) {
            return;
        }
        let light = |x: u32| srgb_linear(mean(&frame, x..x + 1, down - 10..down + 10)[1] as u8);
        let row: Vec<f32> = (across - 14..across + 14).map(light).collect();
        println!("at {stands}, {walks} a frame, wind {wind}: {row:.2?}");
        assert!(row[14] < 0.005, "the post is not there");
        let further = light(across - 40).max(light(across + 40));
        let most = row.iter().copied().fold(0.0, f32::max);
        assert!(
            most < further + 0.02,
            "{most} beside it, {further} further off"
        );
    }
}

/// Through a gap between two things before the smoke, and on what is as thin
/// before it, one pixel wide, is what is there further off: dark smoke, and a
/// wire that shines. The smoke's own picture has half as many pixels and sees
/// them only at every other place.
#[test]
fn what_is_a_pixel_wide_before_it_is_as_the_rest() {
    let across = WIDTH / 2;
    for at in [0, 1] {
        let mut harness = scene();
        let unlit = |name: &str, light: f32| {
            let mut paint = material(name, [light, light, light, 1.0], None);
            paint.unlit = true;
            RenderDiff::DefineMaterial { material: paint }
        };
        // Metres a pixel is wide at the front of what stands there.
        let (deep, front) = (0.02, 3.0);
        let pixel = 2.0 * front * 30.0_f32.to_radians().tan() / HEIGHT as f32;
        let slab = |handle, mesh: &str, from: f32, to: f32, y: f32| {
            let (middle, wide) = (0.5 * (from + to) * pixel, (to - from) * pixel);
            let place = [middle, y, -front - 0.5 * deep];
            instance(handle, None, mesh, transform(place, 0.0, [wide, 0.5, deep]))
        };
        let gap = at as f32;
        harness.apply(vec![
            smoke(&bank(40, 6.0), 0.0, 0.0),
            unlit("material/dark", 0.0),
            unlit("material/wire", 1.0),
            static_mesh("mesh/dark", cube(), "material/dark"),
            static_mesh("mesh/wire", cube(), "material/wire"),
            slab(21, "mesh/dark", gap - 30.0, gap, 1.5),
            slab(22, "mesh/dark", gap + 1.0, gap + 30.0, 1.5),
            slab(23, "mesh/wire", gap, gap + 1.0, 2.1),
        ]);
        let frame = settled(&mut harness);
        if !draws(&harness) {
            return;
        }
        let light = |x: u32, y: u32| srgb_linear(mean(&frame, x..x + 1, y - 5..y + 5)[1] as u8);
        let up = HEIGHT / 2 - (0.6 / pixel) as u32;
        let row = |y| {
            (across - 3..across + 5)
                .map(|x| light(x, y))
                .collect::<Vec<_>>()
        };
        println!("gap {at}: {:.2?}, wire {:.2?}", row(HEIGHT / 2), row(up));
        let further = light(across - 40, HEIGHT / 2);
        assert!(light(across + at, HEIGHT / 2) < further + 0.02);
        assert!(light(across + at, up) > 0.9);
    }
}
