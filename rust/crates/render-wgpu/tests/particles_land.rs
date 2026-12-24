//! Particles that meet what the scene draws (`particles.wgsl` "What the scene
//! draws"): in view by the view's own depth, out of it by the sun's shadow
//! maps, and through the floor where neither sees it.

mod support;

use render_model::*;
use render_presentation::{
    ParticleAnchor, ParticleCollisionDescriptor, ParticleCollisionLimitBehavior, ParticleColorKey,
    ParticleEmitterDescriptor, ParticleMotion, ParticleProjectionOp, ParticleScalarKey,
    ParticleVisual, PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

const NO_ENTITIES: &dyn Fn(u64) -> Option<[f32; 3]> = &|_| None;

/// A floor at y = 0, a crate a metre high on it at z = -6, and a sun.
fn yard(shadows: bool, samples: u32) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, 640, 360, samples);
    let mut ops = coloured_mesh("floor", floor(60.0), [0.5, 0.5, 0.5, 1.0]);
    ops.push(instance(
        1,
        None,
        "mesh/floor",
        transform([0.0; 3], 0.0, [1.0; 3]),
    ));
    ops.extend(coloured_mesh("crate", cube(), [0.5, 0.4, 0.3, 1.0]));
    ops.push(instance(
        2,
        None,
        "mesh/crate",
        transform([0.0, 0.5, -6.0], 0.0, [2.0, 1.0, 2.0]),
    ));
    ops.push(directional([-0.4, -1.0, -0.3], true));
    harness.apply(ops);
    harness
}

/// Leaves let go over `at`, a second and a half later: where each is.
fn dropped(harness: &mut Harness, at: [f32; 3]) -> Vec<[f32; 3]> {
    let descriptor = ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World { position: at },
        visual: ParticleVisual::Cube,
        size_mode: Default::default(),
        blend: Default::default(),
        softness_metres: 0.0,
        lit: false,
        rate_per_second: 0.0,
        burst_count: 100,
        lifetime_seconds: [20.0, 20.0],
        velocity_min: [-0.2, -1.0, -0.2],
        velocity_max: [0.2, 0.0, 0.2],
        acceleration: [0.0, -9.8, 0.0],
        size_curve: vec![ParticleScalarKey {
            age: 0.0,
            value: 0.02,
        }],
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: [1.0; 4],
        }],
        flipbook_frames_per_second: 0.0,
        seed: 3,
        max_particles: 100,
        visible: true,
        collision: Some(ParticleCollisionDescriptor {
            radius: 0.01,
            restitution: 0.2,
            friction: 0.5,
            maximum_impacts: 8,
            sleep_speed: 0.3,
            limit_behavior: ParticleCollisionLimitBehavior::Sleep,
            volumes: Vec::new(),
            world: true,
        }),
        motion: ParticleMotion {
            spawn_half_extents: [0.4, 0.2, 0.4],
            drag: 1.0,
            ..Default::default()
        },
        backdrop: false,
    };
    let eye = named_camera("eye", [0.0, 1.6, 0.0], 0.0, -10.0);
    harness.render(&eye);
    let frame = PresentationFrameDiff::from_ops(vec![PresentationOp::Particle {
        meta: PresentationOpMeta::new(0),
        op: ParticleProjectionOp::Emit {
            signal_id: "leaves".to_owned(),
            descriptor,
        },
    }]);
    let issues = (harness.renderer).apply_presentation(&frame, &harness.resources, NO_ENTITIES);
    assert!(issues.is_empty(), "{issues:?}");
    for _ in 0..90 {
        harness.renderer.advance_effects(1.0 / 60.0, NO_ENTITIES);
        harness.render(&eye);
    }
    // As `Particle` in `particles.wgsl`: 20 words, the place first.
    let living = harness.renderer.read_living_particles();
    (living.particles.as_chunks::<20>().0.iter())
        .map(|words| [words[0], words[1], words[2]].map(f32::from_bits))
        .collect()
}

fn lie_at(places: &[[f32; 3]], height: f32) {
    assert_eq!(places.len(), 100);
    let off = (places.iter()).filter(|at| (at[1] - height).abs() > 0.05);
    let off: Vec<_> = off.collect();
    // A few slip by where the view sees a surface edge-on.
    assert!(off.len() <= 5, "{} are not at {height}: {off:?}", off.len());
}

#[test]
fn particles_land_on_what_the_view_shows() {
    for samples in [1, 4] {
        let mut harness = yard(false, samples);
        lie_at(&dropped(&mut harness, [2.5, 2.0, -5.0]), 0.0);
        let mut harness = yard(false, samples);
        lie_at(&dropped(&mut harness, [0.0, 2.0, -6.0]), 1.0);
    }
}

#[test]
fn particles_land_behind_the_eye_where_the_sun_sees() {
    let mut harness = yard(true, 1);
    lie_at(&dropped(&mut harness, [0.5, 2.0, 3.0]), 0.0);
    // Nothing sees that floor without the maps.
    let mut harness = yard(false, 1);
    assert!(dropped(&mut harness, [0.5, 2.0, 3.0])
        .iter()
        .all(|at| at[1] < -1.0));
}
