//! Leaves (#12192): a material marked as foliage lets light on its far side
//! through, and its mask keeps the share of a pixel it covers when its
//! texels are smaller than the pixel.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

/// A leaf facing the camera 4 m off, 1 m a side.
fn leaf(back_lit: bool, foliage: Option<MaterialFoliageDescriptor>) -> Vec<RenderDiff> {
    let mut ops = vec![RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [0.0, 0.0, 0.0, 1.0],
    })];
    let mut made = coloured_mesh("leaf", quad(1.0), [0.8, 0.8, 0.8, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut made[0] {
        material.double_sided = true;
        material.foliage = foliage;
    }
    ops.extend(made);
    ops.push(instance(
        1,
        None,
        "mesh/leaf",
        transform([0.0, 0.0, -4.0], 0.0, [1.0; 3]),
    ));
    ops.push(directional(
        [0.0, 0.0, if back_lit { 1.0 } else { -1.0 }],
        false,
    ));
    ops
}

fn quad(side: f32) -> MeshPayloadDescriptor {
    let half = side * 0.5;
    payload(
        vec![
            -half, -half, 0.0, half, -half, 0.0, half, half, 0.0, -half, half, 0.0,
        ],
        [0.0, 0.0, 1.0].repeat(4),
        vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        vec![0, 1, 2, 0, 2, 3],
        &[(0, 6)],
    )
}

fn harness() -> Harness {
    Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    })
}

fn eye() -> render_host_contracts::RendererCompositionCamera {
    named_camera("eye", [0.0; 3], 0.0, 0.0)
}

const LEAVES: MaterialFoliageDescriptor = MaterialFoliageDescriptor {
    transmission: [0.0, 1.0, 0.0],
};

#[test]
fn light_behind_a_leaf_comes_through_it_in_its_transmitted_colour() {
    let mut harness = harness();
    let mut middle = |back_lit, foliage| {
        harness.clear();
        harness.apply(leaf(back_lit, foliage));
        let (_, frame) = harness.render(&eye());
        pixel(&frame, WIDTH, WIDTH / 2, HEIGHT / 2)
    };
    let front = middle(false, Some(LEAVES));
    assert_eq!(front, middle(false, None), "lit from the front as before");
    assert_eq!(middle(true, None)[1], 0, "an ordinary surface stays dark");
    let through = middle(true, Some(LEAVES));
    assert!(
        through[1] > 100 && through[0] == 0 && through[2] == 0,
        "only the green comes through: {through:?}"
    );
}

#[test]
fn a_masked_leaf_keeps_its_share_of_the_pixels_it_shrinks_to() {
    // A texture a third covered by one-texel stripes, 256 of them across a
    // quad of about 60 pixels: many texels fall in a pixel.
    let mut harness = harness();
    let texels: Vec<u8> = (0..256 * 256)
        .flat_map(|at| [255, 255, 255, if at % 256 % 3 == 0 { 255 } else { 0 }])
        .collect();
    let (define, _) = harness.resources.define_texture(
        "texture/stripes",
        256,
        256,
        &texels,
        TextureFilter::Linear,
    );
    let mut covered = |foliage| {
        harness.clear();
        let mut ops = leaf(false, foliage);
        if let RenderDiff::DefineMaterial { material } = &mut ops[1] {
            material.texture = Some("texture/stripes".to_owned());
            material.unlit = foliage.is_none();
            material.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
        }
        ops.insert(1, define.clone());
        harness.apply(ops);
        let (_, frame) = harness.render(&eye());
        let bright: u32 = frame
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| u32::from(pixel[3].min(pixel[1])))
            .map(|green| u32::from(green > 0))
            .sum();
        bright
    };
    assert_eq!(covered(None), 0, "the cutoff loses the whole leaf");
    assert!(covered(Some(LEAVES)) > 500, "the leaf's stripes still draw");
}
