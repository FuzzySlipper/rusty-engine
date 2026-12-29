//! Tinted sun shadows on a device that binds only WebGPU's guaranteed 16
//! sampled textures per stage: the world pass binds 16 before `sun_tint_maps`
//! (17), so tinted sun shadows are omitted there and a stained-glass scene
//! still starts and draws cleanly with ordinary cascades. Its own test binary:
//! it makes a device of its own.

mod support;

use render_model::*;
use render_wgpu::{Gpu, RendererOptions};
use support::*;

#[test]
fn tinted_sun_shadows_degrade_cleanly_on_a_sixteen_texture_device() {
    let gpu = Gpu::headless_with_sampled_texture_limit(16)
        .expect("a device limited to 16 sampled textures");
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );

    let mut floor_mat = material("material/floor", [0.85, 0.85, 0.85, 1.0], None);
    floor_mat.roughness = 1.0;

    let mut glass_mat = material("material/red-glass", [0.92, 0.12, 0.12, 0.25], None);
    glass_mat.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    glass_mat.roughness = 0.08;
    glass_mat.shadow_transmission = [0.92, 0.08, 0.08];

    let palette = [None, Some(1)].map(|see_through| VolumePaletteEntry {
        see_through,
        ..Default::default()
    });

    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: floor_mat,
        },
        RenderDiff::DefineMaterial {
            material: glass_mat,
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-12.0, -0.2, -12.0], [12.0, 0.0, 12.0], |_| 0),
            "material/floor",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
        static_mesh(
            "mesh/pane",
            box_mesh([-2.5, 0.0, -2.5], [-0.5, 2.0, -1.5], |_| 0),
            "material/red-glass",
        ),
        instance(2, None, "mesh/pane", Transform::IDENTITY),
        RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: "volume/pane".to_owned(),
                cell_size: 1.0,
                texture_origin: [0; 3],
                half_cells: false,
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: [2, 2, 1],
                }),
                corner_occlusion: 0.0,
                palette: palette.into(),
                materials: vec!["material/red-glass".to_owned()],
                cells: VolumeCells::from_fn([2, 2, 1], |_| 1),
            },
        },
        RenderDiff::CreateVoxelVolumeInstance {
            handle: RenderHandle::new(3),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: "volume/pane".to_owned(),
                transform: transform([0.5, 0.0, -2.5], 0.0, [1.0; 3]),
                visible: true,
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
                in_place_of: None,
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [0.0, -1.0, 1.0],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ]);

    let eye = camera([0.0, 4.5, 4.0], 0.0, -40.0);
    let (_, image) = harness.render(&eye);
    // Floor stays visibly lit (non-black, neutral sunlit colour) without error.
    let mid = pixel(&image, WIDTH, WIDTH / 2, HEIGHT * 2 / 3);
    assert!(
        mid[0] > 100 && mid[1] > 100 && mid[2] > 100,
        "16-texture device should draw the sunlit floor cleanly: {mid:?}"
    );
    assert_eq!(
        differing_pixels(&harness.render_fresh(&eye).1, &image),
        0,
        "16-texture tinted-shadow fallback must be fresh-deterministic"
    );
}
