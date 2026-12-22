//! The shadow atlas's pages are one texture array's layers (#11841): with
//! no budget, a device whose arrays hold six layers keeps the lamps nearest
//! the camera, as a budget does, and the rest light without a shadow; the
//! backdrop's shadows draw with the same choice as the world's on the frame
//! it changes. Its own binary, so its device is the only one made while it
//! draws.

mod support;

use render_host_contracts::RendererCameraProjection;
use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::{Gpu, RendererOptions};
use support::*;

/// A sky light's cube takes six.
const ARRAY_LAYERS: u32 = 6;
const LAMPS: u64 = 8;

/// One device for the binary: the Vulkan loader is not safe to make devices
/// in while another test draws.
fn limited() -> Gpu {
    static GPU: std::sync::OnceLock<Gpu> = std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        Gpu::headless_with_array_layer_limit(ARRAY_LAYERS).expect("limit tests need a wgpu adapter")
    })
    .clone()
}

fn shadowed() -> RendererOptions {
    RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    }
}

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
    let mut harness = Harness::on(limited(), shadowed());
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

const SUN: u64 = 10;
const NEAR_LAMP: u64 = 2000;
const FAR_LAMP: u64 = 2001;

/// A point lamp 1.5 km up, lighting nothing below it.
fn high_lamp(handle: u64, x: f32, resolution: u32) -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(handle),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            position: [x, 1500.0, 0.0],
            range: Some(4.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: LightShadowSettings {
                resolution,
                priority: 1,
                ..Default::default()
            },
        },
    }
}

/// From 1.5 km up at `x`, looking down at the backdrop's ridge.
fn overlook(harness: &mut Harness, x: f64) -> Vec<u8> {
    let mut camera = camera([x, 1500.0, 0.0], 0.0, -22.0);
    camera.projection = RendererCameraProjection::Perspective {
        fov_y_degrees: 60.0,
        near: 0.1,
        far: 100.0,
    };
    harness.render(&camera).1
}

/// #11841 review R11841-7. A ridge in a 1:1000 backdrop under a sun whose
/// shadow falls beside it (as `tests/backdrop.rs`), with two lamps above
/// the camera that outrank the sun: at x = 0 the nearer lamp's 2048 faces
/// take all six pages; at x = 30 the other lamp's 1024 faces take two and
/// the sun's world and backdrop cascades two more. The frame that walks
/// there draws the backdrop's shadow as the frame after it does.
#[test]
fn the_backdrop_shadows_with_the_frames_choice_when_the_pages_change_it() {
    let mut harness = Harness::on(limited(), shadowed());
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.45, 0.6, 0.85, 1.0],
        }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(SUN),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.95, 0.85],
                intensity: 2.5,
                enabled: true,
                direction: [1.0, -0.5, -0.2],
                range: Some(6_500.0),
                shadow_intent: LightShadowIntent::Requested,
                shadow: LightShadowSettings {
                    resolution: 1024,
                    ..Default::default()
                },
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(11),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.5, 0.55, 0.65],
                intensity: 0.3,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        high_lamp(NEAR_LAMP, 0.0, 2048),
        high_lamp(FAR_LAMP, 30.0, 1024),
        RenderDiff::DefineMaterial {
            material: material("material/rock", [0.55, 0.45, 0.35, 1.0], None),
        },
        RenderDiff::Environment(EnvironmentOp::SetBackdrop {
            camera: None,
            backdrop: Some(BackdropDescriptor {
                anchor: [0.0; 3],
                origin: [0.0; 3],
                scale: 1000.0,
            }),
        }),
    ];
    for (index, (min, max)) in [
        ([-2.0, -0.01, -6.0], [2.0, 0.0, -2.5]),
        ([-0.1, 0.0, -5.0], [0.1, 0.3, -3.0]),
    ]
    .into_iter()
    .enumerate()
    {
        let asset = format!("mesh/ridge-{index}");
        ops.push(static_mesh(
            &asset,
            box_mesh(min, max, |_| 0),
            "material/rock",
        ));
        ops.push(RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(50 + index as u64),
            parent: None,
            instance: StaticMeshInstanceDescriptor {
                asset,
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Backdrop,
                shadow_casting: Default::default(),
            },
        });
    }
    harness.apply(ops);
    overlook(&mut harness, 0.0);
    overlook(&mut harness, 0.0);
    assert_eq!(
        harness.renderer.shadow_report().skipped,
        vec![SUN, FAR_LAMP]
    );
    let walked = overlook(&mut harness, 30.0);
    assert_eq!(harness.renderer.shadow_report().skipped, vec![NEAR_LAMP]);
    let after = overlook(&mut harness, 30.0);
    assert!(
        walked == after,
        "the walking frame's backdrop shadows as the next frame's"
    );
    assert_eq!(harness.gpu.lost(), None);
}
