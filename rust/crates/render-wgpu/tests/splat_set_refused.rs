//! A splat set whose buffers the device cannot bind whole is refused with
//! its asset's definition on a device that is still alive (#11812): it draws
//! nothing, and a set that fits draws beside it. A device whose bindings
//! hold 1 MiB stands in for one at its limit.

mod support;

use asset_import::{import_animated_glb_asset, ImportContext, SourceUri};
use render_model::*;
use render_wgpu::{Gpu, RendererOptions};
use support::splat_glb::{splat_glb, Gaussian};
use support::*;

const BINDING_LIMIT: u64 = 1 << 20;
/// 32 bytes each: 1.28 MiB of them.
const TOO_MANY: usize = 40_000;
const FITS: usize = 100;
const RED: [u8; 4] = [200, 40, 40, 255];

/// One device for the binary, its bindings limited: a test that made its
/// own while others draw would race the Vulkan loader.
fn limited() -> Gpu {
    static GPU: std::sync::OnceLock<Gpu> = std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        Gpu::headless_with_binding_limit(BINDING_LIMIT).expect("upload tests need a wgpu adapter")
    })
    .clone()
}

fn figure(harness: &mut Harness, name: &str, gaussians: usize) -> AnimatedMeshAsset {
    let bytes = splat_glb(
        &vec![Gaussian::round([0.0; 3], 0.1, RED); gaussians],
        [0.0; 3],
    );
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath(format!("{name}.glb")),
        &bytes,
        &ImportContext::default(),
    );
    let asset = imported
        .assets
        .unwrap_or_else(|| panic!("{name} is admitted: {:?}", imported.diagnostics))
        .animated_mesh;
    let hash = asset.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    asset
}

fn instance(handle: u64, asset: &AnimatedMeshAsset, x: f32) -> RenderDiff {
    RenderDiff::CreateAnimatedMeshInstance {
        handle: RenderHandle::new(handle),
        parent: None,
        instance: AnimatedMeshInstanceDescriptor {
            splat: Default::default(),
            splat_groups: Vec::new(),
            splat_color_set: 0,
            instance_parameter: [0.0; 4],
            playback_fade: None,
            inspection: AnimatedMeshInspection::default(),
            asset: asset.asset.clone(),
            transform: transform([x, 0.0, -3.0], 0.0, [1.0; 3]),
            visible: true,
            material_overrides: Vec::new(),
            playback: None,
            metadata: RenderMetadata::default(),
            layer: RenderLayer::Scene,
            shadow_casting: Default::default(),
        },
    }
}

#[test]
fn a_set_past_the_devices_binding_limit_is_left_out_and_reported() {
    let gpu = limited();
    let mut harness = Harness::on(gpu, RendererOptions::default());
    let eye = camera([0.0; 3], 0.0, 0.0);
    let (_, empty) = harness.render(&eye);
    let large = figure(&mut harness, "large", TOO_MANY);
    let small = figure(&mut harness, "small", FITS);
    let delta = harness
        .world
        .apply(RenderFrameDiff {
            publication: None,
            ops: vec![
                RenderDiff::DefineAnimatedMesh {
                    asset: large.clone(),
                },
                instance(1, &large, 0.5),
                RenderDiff::DefineAnimatedMesh {
                    asset: small.clone(),
                },
                instance(2, &small, -0.5),
            ],
        })
        .expect("retained model admits the figures");
    let issues = harness.renderer.apply(&delta, &harness.resources);
    let [issue] = issues.as_slice() else {
        panic!("the large set alone is refused: {issues:?}");
    };
    assert!(
        issue
            .detail
            .contains("could not be uploaded and draws nothing")
            && issue.detail.contains("storage binding of 1048576"),
        "{issue:?}"
    );

    let (_, rgba) = harness.render(&eye);
    let focal = (HEIGHT as f32 / 2.0) / 30f32.to_radians().tan();
    let beside = |x: f32| {
        let column = (WIDTH as f32 / 2.0 + focal * x / 3.0) as u32;
        ((HEIGHT / 2 * WIDTH + column) * 4) as usize
    };
    let (kept, left_out) = (beside(-0.5), beside(0.5));
    assert!(
        rgba[kept..kept + 3]
            .iter()
            .zip(RED)
            .all(|(found, expected)| found.abs_diff(expected) <= 3),
        "{:?}",
        &rgba[kept..kept + 3]
    );
    assert_eq!(rgba[left_out..left_out + 3], empty[left_out..left_out + 3]);
    assert_eq!(harness.gpu.lost(), None);
}

/// 64 bytes of projected records each: 1.28 MiB of them, in a set of
/// 640 KiB that the device holds.
const OVER_THE_RUN: usize = 20_000;

/// #11841: a run whose projected records the device cannot bind whole is
/// refused, the instance alone, in a view and in the sun's shadow layers,
/// and a set that fits draws beside it. Before, the run buffers were made
/// past the device's limit and the uncaptured-error handler panicked.
#[test]
fn a_run_past_the_devices_binding_limit_is_left_out_of_views_and_shadows() {
    let gpu = limited();
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            shadows: true,
            ..RendererOptions::default()
        },
    );
    let eye = camera([0.0; 3], 0.0, 0.0);
    let (_, empty) = harness.render(&eye);
    let large = figure(&mut harness, "large", OVER_THE_RUN);
    let small = figure(&mut harness, "small", FITS);
    let casts = |handle: u64| RenderDiff::SetSplatAppearance {
        handle: RenderHandle::new(handle),
        appearance: SplatAppearance {
            shadow_caster: SplatShadowCaster::Splats,
            ..SplatAppearance::default()
        },
    };
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: large.clone(),
        },
        instance(1, &large, 0.5),
        casts(1),
        RenderDiff::DefineAnimatedMesh {
            asset: small.clone(),
        },
        instance(2, &small, -0.5),
        casts(2),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(20),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [1.0, -1.0, 0.05],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ]);
    harness.render(&eye);
    let (_, rgba) = harness.render(&eye);
    let focal = (HEIGHT as f32 / 2.0) / 30f32.to_radians().tan();
    let beside = |x: f32| {
        let column = (WIDTH as f32 / 2.0 + focal * x / 3.0) as u32;
        ((HEIGHT / 2 * WIDTH + column) * 4) as usize
    };
    let (kept, left_out) = (beside(-0.5), beside(0.5));
    assert!(
        rgba[kept..kept + 3]
            .iter()
            .zip(RED)
            .all(|(found, expected)| found.abs_diff(expected) <= 3),
        "{:?}",
        &rgba[kept..kept + 3]
    );
    assert_eq!(rgba[left_out..left_out + 3], empty[left_out..left_out + 3]);
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!(readout.instances, 1, "{readout:?}");
    // The view's run refuses it, and where the device casts Gaussians
    // (not a software adapter), the runs of the cascades it is in do too.
    if harness.gpu.is_software() {
        assert_eq!(readout.refused_instances, 1, "{readout:?}");
    } else {
        assert!(readout.refused_instances > 1, "{readout:?}");
    }
    assert_eq!(harness.gpu.lost(), None);
}

/// #11841 review R11841-3: a refused instance leaves the run before it as
/// it was. Back to front, an opaque instance, one past the binding and a
/// see-through one: the last draws in a run of its own at its own opacity,
/// not in the first's.
#[test]
fn a_refused_instance_leaves_the_runs_around_it_their_own() {
    let gpu = limited();
    let mut harness = Harness::on(gpu, RendererOptions::default());
    let large = figure(&mut harness, "large", OVER_THE_RUN);
    let small = figure(&mut harness, "small", FITS);
    let see_through = |handle: u64| RenderDiff::SetSplatAppearance {
        handle: RenderHandle::new(handle),
        appearance: SplatAppearance {
            transparency: 0.5,
            ..SplatAppearance::default()
        },
    };
    let mut ops = vec![
        RenderDiff::DefineAnimatedMesh {
            asset: large.clone(),
        },
        RenderDiff::DefineAnimatedMesh {
            asset: small.clone(),
        },
    ];
    for (handle, asset, z) in [(1, &small, -5.0), (2, &large, -4.0), (3, &small, -3.0)] {
        let mut placed = instance(handle, asset, 0.0);
        if let RenderDiff::CreateAnimatedMeshInstance { instance, .. } = &mut placed {
            instance.transform = transform([0.0, 0.0, z], 0.0, [1.0; 3]);
        }
        ops.push(placed);
    }
    ops.extend([see_through(2), see_through(3)]);
    harness.apply(ops);
    let eye = camera([0.0; 3], 0.0, 0.0);
    harness.render(&eye);
    harness.render(&eye);
    let readout = harness.renderer.gpu_readout().splats;
    assert_eq!(
        (readout.runs, readout.instances, readout.refused_instances),
        (2, 2, 1),
        "{readout:?}"
    );
}
