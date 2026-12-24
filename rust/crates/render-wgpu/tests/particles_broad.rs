//! Soft billboards that are large on the screen: they draw into a picture half
//! the view's size and go over the view whole, with the edges of what stands
//! before them kept, and past so many layers fewer of them hide as much.

mod support;

use render_host_contracts::RendererCompositionCamera;
use render_presentation::{
    ParticleAnchor, ParticleBlendMode, ParticleColorKey, ParticleEmitterDescriptor, ParticleMotion,
    ParticleProjectionOp, ParticleScalarKey, ParticleShape, ParticleSizeMode, ParticleVisual,
    PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

const NO_ENTITIES: &dyn Fn(u64) -> Option<[f32; 3]> = &|_| None;
const SIZE: [u32; 2] = [640, 360];

/// A dark place with a black post before the eye, its left edge at the middle
/// of the view, and `count` green puffs `far` off, each hiding `alpha`.
fn seen(samples: u32, count: u32, alpha: f32, far: f32, blend: ParticleBlendMode) -> Vec<u8> {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, SIZE[0], SIZE[1], samples);
    let mut ops = coloured_mesh("post", cube(), [0.0, 0.0, 0.0, 1.0]);
    ops.push(instance(
        1,
        None,
        "mesh/post",
        transform([1.0, 0.0, -3.0], 0.0, [2.0, 8.0, 0.2]),
    ));
    harness.apply(ops);
    let descriptor = ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World {
            position: [0.0, 0.0, -far],
        },
        visual: ParticleVisual::Shape {
            shape: ParticleShape::Glow,
        },
        size_mode: ParticleSizeMode::World,
        blend,
        softness_metres: 0.1,
        lit: false,
        rate_per_second: 0.0,
        burst_count: count,
        lifetime_seconds: [20.0, 20.0],
        velocity_min: [0.0; 3],
        velocity_max: [0.0; 3],
        acceleration: [0.0; 3],
        size_curve: vec![ParticleScalarKey {
            age: 0.0,
            value: 4.0 * far,
        }],
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: [0.0, 0.6, 0.0, alpha],
        }],
        flipbook_frames_per_second: 0.0,
        seed: 3,
        max_particles: count,
        visible: true,
        collision: None,
        motion: ParticleMotion::default(),
        backdrop: false,
    };
    let frame = PresentationFrameDiff::from_ops(vec![PresentationOp::Particle {
        meta: PresentationOpMeta::new(0),
        op: ParticleProjectionOp::Emit {
            signal_id: "puffs".to_owned(),
            descriptor,
        },
    }]);
    harness.render(&eye());
    let issues = (harness.renderer).apply_presentation(&frame, &harness.resources, NO_ENTITIES);
    assert!(issues.is_empty(), "{issues:?}");
    harness.at(1.0 / 60.0);
    harness.render(&eye());
    harness.at(2.0 / 60.0);
    harness.render(&eye()).1
}

fn eye() -> RendererCompositionCamera {
    named_camera("eye", [0.0, 0.0, 0.0], 0.0, 0.0)
}

fn green(picture: &[u8], x: u32, y: u32) -> i32 {
    i32::from(picture[((y * SIZE[0] + x) * 4 + 1) as usize])
}

#[test]
fn what_stands_before_a_broad_puff_keeps_its_edge() {
    let middle = SIZE[0] / 2;
    for samples in [1, 4] {
        let picture = seen(samples, 1, 0.9, 6.0, ParticleBlendMode::Alpha);
        for y in [100, 181, 262] {
            let (open, post) = (green(&picture, middle - 1, y), green(&picture, middle, y));
            assert!(open > 60, "{samples} samples, row {y}: the puff is {open}");
            assert!(post < 8, "{samples} samples, row {y}: the post is {post}");
        }
        // Before the post it covers it too.
        let picture = seen(samples, 1, 0.9, 2.0, ParticleBlendMode::Alpha);
        assert!(green(&picture, middle + 1, 180) > 60);
    }
}

#[test]
fn many_layers_look_as_they_would_all_drawn() {
    for blend in [ParticleBlendMode::Alpha, ParticleBlendMode::Additive] {
        let few = seen(1, 50, 0.016, 6.0, blend);
        let many = seen(1, 1600, 0.016 / 32.0, 6.0, blend);
        for (x, y) in [(300, 180), (200, 100), (100, 260)] {
            let (few, many) = (green(&few, x, y), green(&many, x, y));
            assert!(few > 20, "{blend:?}: {few}");
            assert!((few - many).abs() <= few / 8, "{blend:?}: {few} and {many}");
        }
    }
}
