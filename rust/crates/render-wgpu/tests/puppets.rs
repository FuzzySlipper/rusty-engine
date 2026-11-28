//! A puppet texture (`render-puppet`, a trial feature): drawn on the
//! renderer's device from its descriptor's pose, sampled by an ordinary
//! sprite, redrawn only when the pose changes and dropped with its texture.

mod common;

use common::{camera, pixel, Harness, HEIGHT, WIDTH};
use render_model::*;
use render_puppet::{PuppetLoopMode, PuppetModel, PuppetPlayer};
use render_wgpu::RendererOptions;

const HERO: &[u8] =
    include_bytes!("../../../../fixtures/csharp-puppets/content/puppets/hero_sword.clm");
const RESOURCE: &str = "puppet-resource/hero";
const TEXTURE: &str = "texture/puppet-1";
const BACKGROUND: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

fn texture(values: Vec<f32>, frame: [f32; 4]) -> TextureDescriptor {
    TextureDescriptor {
        id: TEXTURE.to_owned(),
        width: 208,
        height: 256,
        filter: TextureFilter::Linear,
        wrap: TextureWrap::Clamp,
        content_hash: None,
        version: 1,
        payload: None,
        deferred: false,
        puppet: Some(PuppetTextureSource {
            resource: RESOURCE.to_owned(),
            frame,
            mirror: false,
            values,
        }),
    }
}

fn sprite(size: [f32; 2]) -> SpriteInstanceDescriptor {
    SpriteInstanceDescriptor {
        asset: "sprite/puppet-1".to_owned(),
        frame: 0,
        pivot: [0.5, 0.0],
        size,
        size_mode: SpriteSizeMode::World,
        billboard: BillboardMode::Cylindrical,
        tint: [1.0; 4],
        render_order: 0,
        depth: SpriteDepthPolicy::Default,
        layer: RenderLayer::Scene,
        viewport_placement: None,
        shading: SpriteShading::Unlit,
        material: SpriteMaterialDescriptor::default(),
        visible: true,
        transform: common::transform([0.0, 0.0, 0.0], 0.0, 1.0),
        attachment: SpriteAttachment::default(),
        metadata: RenderMetadata::default(),
    }
}

/// Pixels that are not the background.
fn covered(rgba: &[u8]) -> usize {
    (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let [r, g, b, _] = pixel(rgba, WIDTH, x, y);
            !(r < 8 && g < 8 && b > 240)
        })
        .count()
}

#[test]
fn a_puppet_texture_draws_through_a_sprite_when_its_pose_changes() {
    let model = PuppetModel::load(HERO).unwrap();
    let [x0, y0, w, h] = model.bounds();
    // The bounds widened about their centre to the texture's 208:256.
    let fw = (h * 208.0 / 256.0).max(w);
    let fh = fw * 256.0 / 208.0;
    let frame = [x0 + (w - fw) / 2.0, y0 + (h - fh) / 2.0, fw, fh];
    let mut player = PuppetPlayer::new(&model);
    let rest = player.values().to_vec();

    let mut harness = Harness::new(RendererOptions::default());
    harness
        .resources
        .0
        .insert(RESOURCE.to_owned(), HERO.to_vec());
    let scale = 1.8 / fh;
    harness.apply(vec![
        RenderDiff::SetBackgroundColor { color: BACKGROUND },
        RenderDiff::DefineTexture {
            texture: texture(rest.clone(), frame),
        },
        RenderDiff::DefineSpriteAtlas {
            atlas: SpriteAtlasDescriptor {
                id: "sprite/puppet-1".to_owned(),
                texture: TEXTURE.to_owned(),
                frames: vec![SpriteFrameRect {
                    frame: 0,
                    uv_min: [0.0, 0.0],
                    uv_max: [1.0, 1.0],
                    size: None,
                }],
            },
        },
        RenderDiff::CreateSprite {
            handle: RenderHandle::new(1),
            parent: None,
            sprite: sprite([fw * scale, fh * scale]),
        },
    ]);
    let view = camera("puppet", [0.0, 0.9, 3.0], 0.0, 0.0);
    let first = harness.single(&view);
    let readout = harness.renderer.gpu_readout().puppets;
    assert_eq!(
        readout.textures,
        [(TEXTURE.to_owned(), 208, 256)],
        "{readout:?}"
    );
    assert_eq!(readout.drawn, 1);
    assert_eq!(readout.texels, 208 * 256);
    assert!(readout.failed.is_empty(), "{:?}", readout.failed);
    let shown = covered(&first);
    assert!(shown > 1000, "the puppet covers {shown} pixels");

    // An unchanged pose draws nothing more; the picture stays.
    let again = harness.single(&view);
    assert_eq!(harness.renderer.gpu_readout().puppets.drawn, 0);
    assert_eq!(common::differing_pixels(&first, &again), 0);

    // A new pose redraws in place.
    assert!(player.play(&model, "attack", PuppetLoopMode::Once, 1.0));
    for _ in 0..30 {
        player.advance(&model, 1.0 / 60.0);
    }
    harness.apply(vec![RenderDiff::DefineTexture {
        texture: texture(player.values().to_vec(), frame),
    }]);
    let swung = harness.single(&view);
    assert_eq!(harness.renderer.gpu_readout().puppets.drawn, 1);
    assert!(
        common::differing_pixels(&first, &swung) > 50,
        "the attack's pose differs from the rest pose"
    );

    // Released, the texture goes from the readout.
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(1),
        },
        RenderDiff::ReleaseSpriteAtlas {
            id: "sprite/puppet-1".to_owned(),
        },
        RenderDiff::ReleaseTexture {
            id: TEXTURE.to_owned(),
        },
    ]);
    harness.single(&view);
    let readout = harness.renderer.gpu_readout().puppets;
    assert!(readout.textures.is_empty() && readout.texels == 0);
    assert!(harness
        .renderer
        .gpu_readout()
        .passes
        .iter()
        .any(|pass| pass.pass == "puppets"));
}
