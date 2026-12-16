//! Colour sets a device's storage bindings have no room for are left out on a
//! device that is still alive (#11527): the asset's definition reports them,
//! the base colours and the sets that fit draw, and one that does not draws
//! the base. A device whose bindings hold 1 MiB stands in for one at its
//! limit.

mod support;

use asset_import::{import_animated_glb_asset, ImportContext, SourceUri};
use render_model::*;
use render_wgpu::{Gpu, RendererOptions};
use support::splat_glb::{splat_glb, with_color_sets, ColorSet, Gaussian};
use support::*;

const BINDING_LIMIT: u64 = 1 << 20;
/// 160,000 bytes of streams and 80,000 for each set: 11 sets fit.
const GAUSSIANS: usize = 10_000;
const SETS: u8 = 13;

#[test]
fn colour_sets_past_the_devices_binding_limit_are_left_out_and_reported() {
    let gpu =
        Gpu::headless_with_binding_limit(BINDING_LIMIT).expect("upload tests need a wgpu adapter");
    let mut harness = Harness::on(gpu, RendererOptions::default());
    let figure = [Gaussian::round([0.0; 3], 0.1, [200, 40, 40, 255]); GAUSSIANS];
    let sets: Vec<ColorSet> = (1..=SETS)
        .map(|set| ColorSet {
            colors: vec![[40, 40, 100 + 10 * set, 255]; GAUSSIANS],
            albedos: None,
        })
        .collect();
    let bytes = with_color_sets(&splat_glb(&figure, [0.0; 3]), &sets);
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("painted.glb".to_owned()),
        &bytes,
        &ImportContext::default(),
    );
    let asset = imported
        .assets
        .unwrap_or_else(|| panic!("the figure is admitted: {:?}", imported.diagnostics))
        .animated_mesh;
    let hash = asset.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    let handle = RenderHandle::new(1);
    let delta = harness
        .world
        .apply(RenderFrameDiff {
            publication: None,
            ops: vec![
                RenderDiff::DefineAnimatedMesh {
                    asset: asset.clone(),
                },
                RenderDiff::CreateAnimatedMeshInstance {
                    handle,
                    parent: None,
                    instance: AnimatedMeshInstanceDescriptor {
                        splat: Default::default(),
                        splat_groups: Vec::new(),
                        splat_color_set: 0,
                        instance_parameter: [0.0; 4],
                        playback_fade: None,
                        inspection: AnimatedMeshInspection::default(),
                        asset: asset.asset.clone(),
                        transform: transform([0.0, 0.0, -3.0], 0.0, [1.0; 3]),
                        visible: true,
                        material_overrides: Vec::new(),
                        playback: None,
                        metadata: RenderMetadata::default(),
                        layer: RenderLayer::Scene,
                        shadow_casting: Default::default(),
                    },
                },
            ],
        })
        .expect("retained model admits the figure");
    let issues = harness.renderer.apply(&delta, &harness.resources);
    let [issue] = issues.as_slice() else {
        panic!("the sets alone are refused: {issues:?}");
    };
    assert!(issue.detail.contains("2 of 13 colour sets"), "{issue:?}");

    let eye = camera([0.0; 3], 0.0, 0.0);
    let middle = ((HEIGHT / 2 * WIDTH + WIDTH / 2) * 4) as usize;
    let mut drawn = |set: u32| {
        harness.apply(vec![RenderDiff::SetSplatColorSet { handle, set }]);
        let (_, rgba) = harness.render(&eye);
        [rgba[middle], rgba[middle + 1], rgba[middle + 2]]
    };
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3);
    for (set, expected) in [
        (0, [200, 40, 40]),
        (1, [40, 40, 110]),
        (11, [40, 40, 210]),
        (12, [200, 40, 40]),
        (13, [200, 40, 40]),
    ] {
        let found = drawn(set);
        assert!(near(found, expected), "set {set}: {found:?}");
    }
    assert_eq!(harness.gpu.lost(), None);
}
