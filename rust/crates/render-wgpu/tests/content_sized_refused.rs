//! A particle sprite decoded from its own PNG and a star catalogue the
//! device has no room for are refused, the op alone, on a device that is
//! still alive (#11841): the issue names what could not be uploaded, and the
//! rest draws. Before, each was made past the device's limits and the
//! uncaptured-error handler panicked. A device whose buffers hold 1 MiB
//! stands in for one at its limit; a sprite wider than any device's
//! textures stands in for one past it.

mod support;

use render_model::*;
use render_presentation::{
    ParticleAnchor, ParticleColorKey, ParticleEmitterDescriptor, ParticleProjectionOp,
    ParticleScalarKey, ParticleSpriteRef, ParticleVisual, PresentationFrameDiff, PresentationOp,
    PresentationOpMeta,
};
use render_wgpu::{encode_png, Gpu, RendererOptions};
use support::*;

const BUFFER_LIMIT: u64 = 1 << 20;
/// 28 bytes each: 1.4 MiB of them.
const TOO_MANY_STARS: usize = 50_000;
/// Wider than any device's 2D textures.
const WIDER_THAN_ANY: u32 = 65_536;

fn burst(visual: ParticleVisual) -> ParticleProjectionOp {
    ParticleProjectionOp::Emit {
        signal_id: "burst".to_owned(),
        descriptor: ParticleEmitterDescriptor {
            anchor: ParticleAnchor::World {
                position: [0.0, 0.0, -3.0],
            },
            visual,
            size_mode: Default::default(),
            blend: Default::default(),
            softness_metres: 0.0,
            rate_per_second: 0.0,
            burst_count: 8,
            lifetime_seconds: [5.0, 5.0],
            velocity_min: [0.0; 3],
            velocity_max: [0.0; 3],
            acceleration: [0.0; 3],
            size_curve: vec![ParticleScalarKey {
                age: 0.0,
                value: 0.5,
            }],
            color_curve: vec![ParticleColorKey {
                age: 0.0,
                color: [1.0; 4],
            }],
            flipbook_frames_per_second: 0.0,
            seed: 1,
            max_particles: 8,
            visible: true,
            collision: None,
            backdrop: false,
        },
    }
}

fn sprite(harness: &mut Harness, name: &str, width: u32) -> ParticleVisual {
    let rgba = vec![255; width as usize * 4];
    let png = encode_png(width, 1, &rgba).expect("encode the sprite");
    harness
        .resources
        .insert(&format!("texture-resource/{name}"), png);
    ParticleVisual::Billboard {
        sprite: ParticleSpriteRef {
            asset: format!("texture/{name}"),
            identity: format!("sha256:{name}"),
            frame_count: 1,
        },
    }
}

#[test]
fn a_particle_sprite_past_the_devices_texture_size_is_refused_alone() {
    let mut harness = Harness::new(RendererOptions::default());
    let wide = sprite(&mut harness, "wide", WIDER_THAN_ANY);
    let fits = sprite(&mut harness, "fits", 4);
    let issues = harness.apply_presentation(PresentationFrameDiff::from_ops(
        [burst(wide), burst(fits)]
            .into_iter()
            .enumerate()
            .map(|(sequence, op)| PresentationOp::Particle {
                meta: PresentationOpMeta::new(sequence as u32),
                op,
            })
            .collect(),
    ));
    let [issue] = issues.as_slice() else {
        panic!("the wide sprite alone is refused: {issues:?}");
    };
    assert_eq!(issue.op, "particle");
    assert!(
        issue
            .detail
            .contains(&format!("({WIDER_THAN_ANY}x1) could not be uploaded")),
        "{issue:?}"
    );
    harness.renderer.advance_effects(0.1, &|_| None);
    harness.render(&camera([0.0; 3], 0.0, 0.0));
    assert_eq!(harness.renderer.particle_counts(), (8, 0));
    assert_eq!(harness.renderer.particle_texture_count(), 1);
    assert_eq!(harness.gpu.lost(), None);
}

fn catalogue(count: usize) -> Vec<u8> {
    let star = Star {
        direction: [0.0, 1.0, 0.0],
        magnitude: 0.0,
        color: [1.0; 3],
    };
    pack_star_catalogue(&vec![star; count])
}

fn stars(catalogue: &str) -> RenderDiff {
    RenderDiff::SetStars {
        stars: Some(StarsDescriptor {
            catalogue: catalogue.to_owned(),
            band: None,
            orientation: [0.0, 0.0, 0.0, 1.0],
            limiting_magnitude: 6.0,
            brightness: 1.0,
            band_strength: 0.0,
            twinkle: 0.0,
        }),
    }
}

#[test]
fn a_star_catalogue_past_the_devices_buffer_size_is_refused_and_the_scene_draws() {
    let gpu =
        Gpu::headless_with_binding_limit(BUFFER_LIMIT).expect("upload tests need a wgpu adapter");
    let mut harness = Harness::on(gpu, RendererOptions::default());
    harness
        .resources
        .insert("stars/large", catalogue(TOO_MANY_STARS));
    let delta = harness
        .world
        .apply(RenderFrameDiff {
            publication: None,
            ops: vec![stars("stars/large")],
        })
        .expect("retained model admits the stars");
    let issues = harness.renderer.apply(&delta, &harness.resources);
    let [issue] = issues.as_slice() else {
        panic!("the catalogue is refused: {issues:?}");
    };
    assert!(
        issue
            .detail
            .contains(&format!("({TOO_MANY_STARS} stars) could not be uploaded")),
        "{issue:?}"
    );
    harness.render(&camera([0.0; 3], 0.0, 45.0));

    // A catalogue that fits is taken in after it.
    harness.resources.insert("stars/small", catalogue(10));
    harness.apply(vec![stars("stars/small")]);
    harness.render(&camera([0.0; 3], 0.0, 45.0));
    assert_eq!(harness.gpu.lost(), None);
}
