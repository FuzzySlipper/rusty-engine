//! A product's shader on a voxel volume's cells, on a device that binds fewer
//! sampled textures per stage than the draw of them needs: the settings readout
//! says so, and the cells have the standard shading. Its own test binary: it
//! makes a device of its own.

mod support;

use core_space::ChunkDims;
use core_voxel::VoxelValue;
use engine_spatial::{SurfaceMeshOptions, VoxelBodies, VoxelBody};
use render_model::*;
use render_projection::{VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook};
use render_wgpu::{Gpu, RendererOptions, SettingRefusal};
use support::*;

const RED: &str = "#import rusty::types::Surface

fn shade(surface: Surface) -> vec4<f32> {
    return vec4<f32>(1.0, 0.0, 0.0, 1.0);
}
";

/// A cube of eight cells on `gpu`, shaded by `RED` or as the standard does.
fn picture(gpu: &Gpu, shaded: bool) -> (Vec<u8>, Option<SettingRefusal>) {
    let mut harness = Harness::on(gpu.clone(), RendererOptions::default());
    let mut stone = material("stone", [0.2, 0.8, 0.3, 1.0], None);
    stone.shader = shaded.then(|| MaterialShaderDescriptor {
        shader: "shader/red".to_owned(),
        parameters: Default::default(),
        textures: [None, None],
        displacement_bound: 0.0,
        skinned: false,
    });
    let mut bodies = VoxelBodies::default();
    let cells = vec![VoxelValue::solid_raw(1); 8];
    let dims = ChunkDims::cubic(2).expect("a grid");
    let id = bodies.insert(VoxelBody::new(dims, 0.5, &cells).expect("a body"));
    let look = VoxelBodyLook {
        materials: [(1, stone.id.clone())].into(),
        ..VoxelBodyLook::default()
    };
    let mut drawings = VoxelBodyDrawings::new("cube", 16, SurfaceMeshOptions::default());
    let body = bodies.get(id).expect("inserted");
    let shown = drawings.show(id, body, look, VoxelBodyDrawing::Volume, None, |_| true);
    harness.apply(vec![
        RenderDiff::DefineShader {
            shader: ShaderDescriptor {
                id: "shader/red".to_owned(),
                path: "red.wgsl".to_owned(),
                source: RED.to_owned(),
                keywords: Vec::new(),
            },
        },
        RenderDiff::DefineMaterial { material: stone },
    ]);
    harness.apply(shown);
    let eye = camera([0.5, 0.7, 3.0], 0.0, 0.0);
    let picture = harness.render(&eye).1;
    let refused = harness.renderer.settings_readout().voxel_volume_shaders;
    (picture, refused)
}

#[test]
fn a_volumes_cells_have_the_standard_shading_where_a_product_shader_cannot_bind() {
    // What a volume that reflects may bind, and no more.
    let limited = Gpu::headless_with_sampled_texture_limit(22).expect("a limited device");
    let (plain, refused) = picture(&limited, false);
    assert_eq!(refused, Some(SettingRefusal::TooFewTextureBindings));
    let (shaded, _) = picture(&limited, true);
    assert_eq!(differing_pixels(&plain, &shaded), 0);

    let whole = Gpu::headless_with_sampled_texture_limit(23).expect("a device");
    let (shaded, refused) = picture(&whole, true);
    assert_eq!(refused, None);
    assert_eq!(
        pixel(&shaded, WIDTH, WIDTH / 2, HEIGHT / 2),
        [255, 0, 0, 255]
    );
    assert!(differing_fraction(&plain, &shaded) > 0.05);
}
