//! A particle sprite decoded from its own PNG, a star catalogue and a parts
//! rig's geometry the device has no room for are refused, that alone, on a
//! device that is still alive (#11841): the sprite and the catalogue as
//! their op's issue, the rig by drawing nothing, and the rest draws. Before,
//! each was made past the device's limits and the uncaptured-error handler
//! panicked. A device whose buffers hold 1 MiB stands in for one at its
//! limit; a sprite wider than any device's textures stands in for one past
//! it.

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

/// One device for the binary, its buffers limited: a test that made its
/// own while others draw would race the Vulkan loader.
fn limited() -> Gpu {
    static GPU: std::sync::OnceLock<Gpu> = std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        Gpu::headless_with_binding_limit(BUFFER_LIMIT).expect("upload tests need a wgpu adapter")
    })
    .clone()
}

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
    let mut harness = Harness::on(limited(), RendererOptions::default());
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
    let mut harness = Harness::on(limited(), RendererOptions::default());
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

/// A rig of one page and one drawable, the page's whole square.
fn quad_rig() -> Vec<RenderDiff> {
    vec![RenderDiff::DefinePartsRig {
        asset: PartsRigAsset {
            id: "parts-rig/quads".to_owned(),
            pages: vec![PartsRigPage {
                texture: "texture/red".to_owned(),
                premultiplied: false,
                detail: None,
            }],
            drawables: vec![PartsRigDrawable {
                page: 0,
                uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                triangles: vec![0, 1, 2, 2, 3, 0],
            }]
            .into(),
            figure: [0.0; 4],
        },
    }]
}

/// A rig of `pieces` squares tiling rig units -1 to 1 in x and y, three
/// metres ahead of the eye.
fn tiled_rig(handle: u64, pieces: u32) -> [RenderDiff; 2] {
    let columns = (pieces as f32).sqrt().ceil() as u32;
    let rows = pieces.div_ceil(columns);
    let (width, height) = (2.0 / columns as f32, 2.0 / rows as f32);
    let squares: Vec<[[f32; 2]; 4]> = (0..pieces)
        .map(|index| {
            let (x, y) = (
                -1.0 + (index % columns) as f32 * width,
                -1.0 + (index / columns) as f32 * height,
            );
            [
                [x, y],
                [x + width, y],
                [x + width, y + height],
                [x, y + height],
            ]
        })
        .collect();
    let handle = RenderHandle::new(handle);
    [
        RenderDiff::CreatePartsRig {
            handle,
            parent: None,
            rig: PartsRigInstanceDescriptor {
                views: vec![PartsRigView {
                    asset: "parts-rig/quads".to_owned(),
                    heading: 0.0,
                    mirror: false,
                }],
                scale: 0.5,
                size_mode: SpriteSizeMode::World,
                billboard: BillboardMode::None,
                tint: [1.0; 4],
                render_order: 0,
                depth: SpriteDepthPolicy::Default,
                layer: RenderLayer::Scene,
                material: SpriteMaterialDescriptor::default(),
                texel_snap: 0.0,
                figure_dome: false,
                pixel_grid: 0,
                pixel_coverage: 0.5,
                palette: Vec::new(),
                pose_rate: 0.0,
                viewport_placement: None,
                visible: true,
                transform: transform([0.0, 0.0, -3.0], 0.0, [1.0; 3]),
                metadata: RenderMetadata::default(),
            },
        },
        RenderDiff::SetPartsRigPose {
            handle,
            view: 0,
            pose: PartsRigPose {
                seconds: 0.0,
                vertices: squares.into_iter().flatten().collect::<Vec<_>>().into(),
                pieces: (0..pieces)
                    .map(|_| PartsRigPiece {
                        drawable: 0,
                        clipped: None,
                        blend: PartsRigBlend::Normal,
                        color: [1.0; 4],
                        dark: [0.0; 3],
                    })
                    .collect(),
                uvs: Default::default(),
                triangles: Default::default(),
            },
        },
    ]
}

#[test]
fn a_rig_past_the_devices_buffer_size_draws_nothing_and_the_rest_draws() {
    let mut harness = Harness::on(limited(), RendererOptions::default());
    let eye = camera([0.0; 3], 0.0, 0.0);
    let (_, empty) = harness.render(&eye);
    let red = harness.resources.texture(
        "texture/red",
        4,
        4,
        &[200, 40, 40, 255].repeat(16),
        TextureWrap::Clamp,
    );
    let mut ops = vec![RenderDiff::DefineTexture { texture: red }];
    ops.extend(quad_rig());
    // Over a megabyte of vertices.
    ops.extend(tiled_rig(10, 20_000));
    harness.apply(ops);
    for _ in 0..2 {
        assert_eq!(harness.render(&eye).1, empty, "the large rig draws nothing");
    }
    // The same square in one piece draws.
    harness.apply(tiled_rig(11, 1).into());
    assert_ne!(harness.render(&eye).1, empty, "the rig that fits draws");
    assert_eq!(harness.gpu.lost(), None);
}
