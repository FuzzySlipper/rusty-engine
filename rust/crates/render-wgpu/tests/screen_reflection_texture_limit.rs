//! Screen reflections on a device that binds WebGPU's guaranteed 16 sampled
//! textures per stage (R11314-1): enough for the world pass with decals (15)
//! but not for a reflecting material's pass beside the occlusion and decals
//! (17). The settings readout refuses the setting, and a reflecting material
//! draws as it does with the setting off. Its own test binary: it makes a
//! device of its own.

mod support;

use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::{Gpu, RendererOptions, SettingRefusal};
use support::*;

/// A glossy reflecting floor before a glowing red wall, on `gpu`.
fn scene(gpu: &Gpu, reflections: ScreenReflectionsQuality) -> Harness {
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                screen_reflections: reflections,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    let mut ops = vec![RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [0.0, 0.0, 0.0, 1.0],
    })];
    let mut glossy = coloured_mesh("floor", floor(12.0), [0.05, 0.05, 0.05, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut glossy[0] {
        material.roughness = 0.05;
        material.screen_reflection = 0.4;
    }
    ops.extend(glossy);
    let mut wall = coloured_mesh("wall", cube(), [1.0, 0.1, 0.1, 1.0]);
    if let RenderDiff::DefineMaterial { material } = &mut wall[0] {
        material.emission_color = [1.0, 0.1, 0.1];
        material.emission_intensity = 3.0;
    }
    ops.extend(wall);
    ops.push(instance(
        1,
        None,
        "mesh/floor",
        transform([0.0, 0.0, -6.0], 0.0, [1.0; 3]),
    ));
    ops.push(instance(
        2,
        None,
        "mesh/wall",
        transform([0.0, 1.0, -9.0], 0.0, [2.0; 3]),
    ));
    harness.apply(ops);
    harness
}

#[test]
fn reflections_refuse_on_a_sixteen_texture_device() {
    let gpu = Gpu::headless_with_sampled_texture_limit(16)
        .expect("a device limited to 16 sampled textures");
    let eye = named_camera("eye", [0.0, 1.0, 0.0], 0.0, -8.0);
    let mut harness = scene(&gpu, ScreenReflectionsQuality::Low);
    let on = harness.render(&eye).1;
    let settings = harness.renderer.settings_readout();
    assert_eq!(
        settings.requested.screen_reflections,
        ScreenReflectionsQuality::Low
    );
    assert_eq!(
        settings.screen_reflections,
        Some(if gpu.is_software() {
            SettingRefusal::SoftwareAdapter
        } else {
            SettingRefusal::TooFewTextureBindings
        }),
        "the readout says the setting does not draw"
    );
    assert_eq!(
        settings.effective.screen_reflections,
        ScreenReflectionsQuality::Off
    );
    let off = scene(&gpu, ScreenReflectionsQuality::Off).render(&eye).1;
    assert_eq!(
        on, off,
        "the reflecting floor draws as with the setting off"
    );
}
