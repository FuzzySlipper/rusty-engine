//! Clustered forward shading (#5938) on a real headless device: shading a
//! scene of many ranged point lights from each fragment's cluster draws the
//! same picture as looping over every light, the lighting loop stays
//! available, and the binning reports its counts and GPU time. Needs a wgpu
//! adapter: CI uses `WGPU_BACKEND=vulkan` with llvmpipe.

mod support;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

const MATERIAL: &str = "material/cluster-plaster";
const CRATE: &str = "static-mesh/cluster-crate";
const FLOOR: &str = "static-mesh/cluster-floor";
/// Ranged point lights in the scene; several per screen tile.
const POINT_LIGHTS: u64 = 60;

fn options(clustered: bool) -> RendererOptions {
    RendererOptions {
        settings: RendererSettingsDescriptor {
            clustered_lighting: clustered,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    }
}

/// A dark floor and a row of crates under a grid of small warm point
/// lights, a cool directional light and one unbounded point light.
fn lit_scene() -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..options(false)
    });
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material(MATERIAL, [0.5, 0.48, 0.45, 1.0], None),
        },
        static_mesh(
            FLOOR,
            box_mesh([-8.0, -0.2, -8.0], [8.0, 0.0, 8.0], |_| 0),
            MATERIAL,
        ),
        static_mesh(
            CRATE,
            box_mesh([-0.4, 0.0, -0.4], [0.4, 0.8, 0.4], |_| 0),
            MATERIAL,
        ),
        instance(10, None, FLOOR, transform([0.0; 3], 0.0, [1.0; 3])),
    ];
    for index in 0..12 {
        ops.push(instance(
            20 + index,
            None,
            CRATE,
            transform(
                [index as f32 * 1.2 - 6.6, 0.0, -2.0],
                (index * 30) as f32,
                [1.0; 3],
            ),
        ));
    }
    for index in 0..POINT_LIGHTS {
        let column = (index % 10) as f32;
        let row = (index / 10) as f32;
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(100 + index),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.7 + 0.05 * row, 0.4],
                intensity: 1.5,
                enabled: true,
                position: [column * 1.5 - 6.75, 0.6, row * 1.4 - 4.0],
                range: Some(2.5),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        });
    }
    ops.push(RenderDiff::CreateLight {
        handle: RenderHandle::new(200),
        parent: None,
        light: LightDescriptor::Directional {
            color: [0.4, 0.5, 0.8],
            intensity: 0.6,
            enabled: true,
            direction: [0.3, -1.0, -0.2],
            range: None,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    });
    // A point light without a range lights everything: a global light.
    ops.push(RenderDiff::CreateLight {
        handle: RenderHandle::new(201),
        parent: None,
        light: LightDescriptor::Point {
            color: [0.2, 0.3, 0.5],
            intensity: 4.0,
            enabled: true,
            position: [0.0, 6.0, 4.0],
            range: None,
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    });
    harness.apply(ops);
    harness
}

fn view() -> RendererCompositionCamera {
    camera([0.0, 3.0, 5.5], 0.0, -28.0)
}

fn render_with(harness: &mut Harness, clustered: bool) -> Vec<u8> {
    harness.renderer.set_options(RendererOptions {
        default_world_lights: false,
        ..options(clustered)
    });
    harness.render(&view()).1
}

#[test]
fn clustered_shading_draws_the_looped_picture() {
    let mut harness = lit_scene();
    let looped = render_with(&mut harness, false);
    let loop_readout = harness.renderer.gpu_readout();
    assert!(!loop_readout.light_clusters.enabled);
    let clustered = render_with(&mut harness, true);
    let readout = harness.renderer.gpu_readout().light_clusters;
    if let Some(reason) = &readout.refused {
        eprintln!("clustering refused on this device: {reason}");
        assert!(!readout.enabled);
        assert_eq!(looped, clustered, "a refusal loops as before");
        return;
    }
    assert!(readout.enabled);
    assert_eq!(readout.grid, [16, 9, 24]);
    // The scene is lit: the floor under a lamp is warmer than the far
    // corner, so an all-dark or all-global picture would not pass.
    let lit_pixels = looped
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 60)
        .count();
    assert!(lit_pixels > 1000, "{lit_pixels} lit pixels");
    let fraction = differing_fraction(&looped, &clustered);
    assert!(
        fraction < 0.002,
        "{:.2}% of pixels differ between looped and clustered shading",
        fraction * 100.0
    );
    assert_screenshot("light-clusters", &clustered);
}

/// An orthographic view's slices lie evenly between its planes, and a
/// fragment looks its lights up in the slice the binning put them in: near
/// the near plane, near the far one and between them.
#[test]
fn an_orthographic_view_reads_the_slices_its_lights_are_in() {
    let mut harness = lit_scene();
    let mut flat = view();
    for (near, far) in [(1.0, 97.0), (0.1, 16.0), (0.1, 11.0)] {
        flat.projection = RendererCameraProjection::Orthographic {
            vertical_size: 8.0,
            near,
            far,
        };
        let mut draw = |clustered| {
            harness.renderer.set_options(RendererOptions {
                default_world_lights: false,
                ..options(clustered)
            });
            harness.render(&flat).1
        };
        let (looped, clustered) = (draw(false), draw(true));
        let readout = harness.renderer.gpu_readout().light_clusters;
        assert!(readout.enabled || readout.refused.is_some());
        let lit = (looped.as_chunks::<4>().0.iter())
            .filter(|p| p[0] > 60)
            .count();
        assert!(lit > 1000, "{lit} lit pixels to {far} m");
        let fraction = differing_fraction(&looped, &clustered);
        assert!(
            fraction < 0.002,
            "{:.2}% of pixels differ between looped and clustered shading to {far} m",
            fraction * 100.0
        );
    }
}

/// Each kind of light, with a range and without one, lights a clustered
/// view as it lights a looped one. A fragment's cluster is shaded by
/// `add_ranged_light` alone (`lighting.wgsl`), which is right only while
/// a cluster names nothing but point and spot lights with a range
/// (`is_global`, `light_clusters.wgsl`): a kind binned that the cluster's
/// loop does not shade, or one in neither list, is a light missing here.
#[test]
fn every_kind_of_light_lights_a_clustered_view_as_a_looped_one() {
    const LIGHT: u64 = 300;
    let off = LightShadowIntent::Disabled;
    let point = |range| LightDescriptor::Point {
        color: [0.3, 0.9, 0.4],
        intensity: 6.0,
        enabled: true,
        position: [-2.0, 1.5, -1.0],
        range,
        decay: 2.0,
        shadow_intent: off,
        shadow: Default::default(),
    };
    let spot = |range| LightDescriptor::Spot {
        color: [0.9, 0.3, 0.8],
        intensity: 8.0,
        enabled: true,
        position: [2.0, 2.5, -1.0],
        direction: [0.1, -1.0, 0.1],
        range,
        decay: 2.0,
        outer_angle_radians: 0.7,
        penumbra: 0.3,
        shadow_intent: off,
        shadow: Default::default(),
    };
    let kinds = [
        (
            "ambient",
            LightDescriptor::Ambient {
                color: [0.5, 0.6, 0.9],
                intensity: 0.6,
                enabled: true,
                range: None,
                shadow_intent: off,
                shadow: Default::default(),
            },
        ),
        (
            "hemisphere",
            LightDescriptor::Hemisphere {
                color: [0.4, 0.6, 1.0],
                ground_color: [0.6, 0.4, 0.2],
                intensity: 0.8,
                enabled: true,
            },
        ),
        (
            "directional",
            LightDescriptor::Directional {
                color: [1.0, 0.9, 0.7],
                intensity: 1.2,
                enabled: true,
                direction: [0.3, -1.0, -0.2],
                range: None,
                shadow_intent: off,
                shadow: Default::default(),
            },
        ),
        ("point with a range", point(Some(5.0))),
        ("point without one", point(None)),
        ("spot with a range", spot(Some(6.0))),
        ("spot without one", spot(None)),
    ];
    // The floor and crates under one small ranged lamp in a corner, so
    // every view has a light to bin and clusters.
    let mut harness = lit_scene();
    harness.apply(
        (1..POINT_LIGHTS)
            .map(|index| 100 + index)
            .chain([200, 201])
            .map(|handle| RenderDiff::Destroy {
                handle: RenderHandle::new(handle),
            })
            .collect(),
    );
    let without = render_with(&mut harness, false);
    for (name, light) in kinds {
        harness.apply(vec![RenderDiff::CreateLight {
            handle: RenderHandle::new(LIGHT),
            parent: None,
            light,
        }]);
        let looped = render_with(&mut harness, false);
        let clustered = render_with(&mut harness, true);
        let readout = harness.renderer.gpu_readout().light_clusters;
        if let Some(reason) = &readout.refused {
            eprintln!("clustering refused on this device: {reason}");
            return;
        }
        assert!(readout.enabled, "{name}: {:?}", readout.fallback);
        // The light shows, so a view that lost it would differ.
        let shows = differing_fraction(&without, &looped);
        assert!(
            shows > 0.05,
            "{name} lights {:.2}% of the view",
            shows * 100.0
        );
        let fraction = differing_fraction(&looped, &clustered);
        assert!(
            fraction < 0.002,
            "{name}: {:.2}% of pixels differ between looped and clustered shading",
            fraction * 100.0
        );
        harness.apply(vec![RenderDiff::Destroy {
            handle: RenderHandle::new(LIGHT),
        }]);
    }
}

#[test]
fn more_global_lights_than_the_list_names_loop_and_say_so() {
    let mut harness = lit_scene();
    // 62 faint directional lights join the two unbounded lights: 64 in all.
    let mut ops = Vec::new();
    for index in 0..62_u64 {
        let angle = index as f32 * 0.1;
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(300 + index),
            parent: None,
            light: LightDescriptor::Directional {
                color: [0.4, 0.4, 0.5],
                intensity: 0.02,
                enabled: true,
                direction: [angle.sin(), -1.0, angle.cos()],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        });
    }
    harness.apply(ops);
    let looped = render_with(&mut harness, false);
    let clustered = render_with(&mut harness, true);
    let readout = harness.renderer.gpu_readout().light_clusters;
    if readout.refused.is_some() {
        return;
    }
    assert!(!readout.enabled, "the pass looped");
    assert!(
        readout
            .fallback
            .as_deref()
            .is_some_and(|reason| reason.starts_with("64 unbounded lights")),
        "{:?}",
        readout.fallback
    );
    assert_eq!(looped, clustered, "every global light still shades");
    // Below the list's capacity the pass clusters again.
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(300),
    }]);
    render_with(&mut harness, true);
    let readout = harness.renderer.gpu_readout().light_clusters;
    assert!(readout.enabled && readout.fallback.is_none());
}

#[test]
fn a_view_without_ranged_lights_loops_and_says_so() {
    // Only the sun and the unbounded point light: nothing to bin.
    let mut harness = lit_scene();
    harness.apply(
        (0..POINT_LIGHTS)
            .map(|index| RenderDiff::Destroy {
                handle: RenderHandle::new(100 + index),
            })
            .collect(),
    );
    let looped = render_with(&mut harness, false);
    let clustered = render_with(&mut harness, true);
    let readout = harness.renderer.gpu_readout().light_clusters;
    if readout.refused.is_some() {
        return;
    }
    assert!(!readout.enabled, "the pass looped");
    assert!(
        readout
            .fallback
            .as_deref()
            .is_some_and(|reason| reason.contains("has a range")),
        "{:?}",
        readout.fallback
    );
    assert_eq!(looped, clustered);
    // One ranged light brings the clusters back.
    harness.apply(vec![RenderDiff::CreateLight {
        handle: RenderHandle::new(100),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0, 0.7, 0.4],
            intensity: 1.5,
            enabled: true,
            position: [0.0, 0.6, -2.0],
            range: Some(2.5),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }]);
    render_with(&mut harness, true);
    let readout = harness.renderer.gpu_readout().light_clusters;
    assert!(readout.enabled && readout.fallback.is_none());
}

#[test]
fn the_binning_reports_its_lists_and_time() {
    let mut harness = lit_scene();
    harness.renderer.set_options(RendererOptions {
        default_world_lights: false,
        ..options(true)
    });
    // Stats and stamps read back a frame or more after they are written.
    for _ in 0..30 {
        harness.render(&view());
    }
    let readout = harness.renderer.gpu_readout();
    let clusters = &readout.light_clusters;
    let adapter = harness.gpu.adapter_summary();
    eprintln!(
        "{} ({}): {clusters:?}, {:?}",
        adapter.name,
        adapter.backend,
        readout
            .passes
            .iter()
            .find(|pass| pass.pass == "light-clusters")
    );
    if clusters.refused.is_some() {
        return;
    }
    assert_eq!(
        clusters.global_lights, 2,
        "the directional light and the unbounded point light"
    );
    assert!(
        clusters.binned_lights > POINT_LIGHTS as u32,
        "each ranged light lands in several clusters: {}",
        clusters.binned_lights
    );
    assert_eq!(clusters.overflowed_clusters, 0);
    let timing = readout
        .passes
        .iter()
        .find(|pass| pass.pass == "light-clusters")
        .expect("the binning is a timed pass");
    if readout.timestamps {
        assert!(timing.timed_frames > 0);
        assert!(timing.median_gpu_ms.is_finite() && timing.median_gpu_ms >= 0.0);
    }
}
