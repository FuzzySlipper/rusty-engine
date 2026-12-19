//! The shadow atlas's pages are one texture array's layers (#11841): with
//! no budget, a device whose arrays hold six layers keeps the lamps nearest
//! the camera, as a budget does, and the rest light without a shadow. Its
//! own binary, so its device is the only one made while it draws.

mod support;

use render_model::*;
use render_wgpu::{Gpu, RendererOptions};
use support::*;

/// A sky light's cube takes six.
const ARRAY_LAYERS: u32 = 6;
const LAMPS: u64 = 8;

/// A floor with a crate beside each of `LAMPS` point lamps 6 m apart along
/// x, each casting six 1024 faces: four to a page, so six pages hold four
/// lamps.
fn lamp_row(harness: &mut Harness) {
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.75, 0.75, 0.72, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-4.0, -0.1, -4.0], [6.0 * LAMPS as f32, 0.0, 4.0], |_| 0),
            "material/floor",
        ),
        static_mesh(
            "mesh/crate",
            box_mesh([-0.4, 0.0, -0.4], [0.4, 0.8, 0.4], |_| 0),
            "material/floor",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
    ];
    for index in 0..LAMPS {
        let x = 6.0 * index as f32;
        ops.push(instance(
            100 + index,
            None,
            "mesh/crate",
            transform([x + 0.8, 0.0, 0.0], 0.0, [1.0; 3]),
        ));
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(1000 + index),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.85, 0.6],
                intensity: 6.0,
                enabled: true,
                position: [x, 1.6, 0.0],
                range: Some(4.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: LightShadowSettings {
                    resolution: 1024,
                    ..Default::default()
                },
            },
        });
    }
    harness.apply(ops);
}

/// #11841 review R11841-5: the camera, not the world origin, chooses.
#[test]
fn the_devices_atlas_pages_cast_the_nearest_lamps_without_a_budget() {
    let gpu = Gpu::headless_with_array_layer_limit(ARRAY_LAYERS)
        .expect("limit tests need a wgpu adapter");
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            shadows: true,
            ..RendererOptions::default()
        },
    );
    lamp_row(&mut harness);
    harness.render(&camera([3.0, 3.0, 6.0], 0.0, -25.0));
    let report = harness.renderer.shadow_report();
    assert_eq!((report.casting, report.layers, report.pages), (4, 24, 6));
    assert_eq!(report.skipped, vec![1004, 1005, 1006, 1007]);
    // Walking to the far end swaps them.
    harness.render(&camera([45.0, 3.0, 6.0], 0.0, -25.0));
    assert_eq!(
        harness.renderer.shadow_report().skipped,
        vec![1000, 1001, 1002, 1003]
    );
    assert_eq!(harness.gpu.lost(), None);
}
