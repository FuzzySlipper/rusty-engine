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
    let gpu =
        Gpu::headless_with_binding_limit(BINDING_LIMIT).expect("upload tests need a wgpu adapter");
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
