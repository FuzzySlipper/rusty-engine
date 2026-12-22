//! GPU visibility and indirect drawing (#5912) on a real headless device:
//! a scene of many crates spread past the frustum draws the same picture
//! whether the CPU or the GPU culls it, the GPU path keeps its candidates
//! across camera moves and rebuilds them on a regroup, and the cull reports
//! its counts and time. Needs a wgpu adapter: CI uses `WGPU_BACKEND=vulkan`
//! with llvmpipe.

mod support;

use render_host_contracts::RendererCompositionCamera;
use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

const MATERIAL: &str = "material/cull-plaster";
const GLASS: &str = "material/cull-glass";
const CRATE: &str = "static-mesh/cull-crate";
const PANE: &str = "static-mesh/cull-pane";
const FLOOR: &str = "static-mesh/cull-floor";
/// Crates in a wide grid; most lie outside any one view.
const CRATES: u64 = 400;

fn options(gpu: bool) -> RendererOptions {
    RendererOptions {
        settings: RendererSettingsDescriptor {
            gpu_culling: gpu,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    }
}

fn wide_scene() -> Harness {
    let mut harness = Harness::new(options(false));
    let mut glass = material(GLASS, [0.4, 0.7, 0.9, 0.5], None);
    glass.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material(MATERIAL, [0.6, 0.55, 0.5, 1.0], None),
        },
        RenderDiff::DefineMaterial { material: glass },
        static_mesh(
            FLOOR,
            box_mesh([-40.0, -0.2, -40.0], [40.0, 0.0, 40.0], |_| 0),
            MATERIAL,
        ),
        static_mesh(
            CRATE,
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            MATERIAL,
        ),
        static_mesh(
            PANE,
            box_mesh([-0.6, 0.0, -0.05], [0.6, 1.2, 0.05], |_| 0),
            GLASS,
        ),
        instance(10, None, FLOOR, transform([0.0; 3], 0.0, [1.0; 3])),
    ];
    for index in 0..CRATES {
        let column = (index % 20) as f32;
        let row = (index / 20) as f32;
        ops.push(instance(
            100 + index,
            None,
            CRATE,
            transform(
                [column * 3.0 - 28.5, 0.0, row * 3.0 - 28.5],
                (index * 37 % 360) as f32,
                [1.0; 3],
            ),
        ));
    }
    // A few blended panes among the crates: they stay on the CPU list.
    for index in 0..6 {
        ops.push(instance(
            600 + index,
            None,
            PANE,
            transform([index as f32 * 2.0 - 5.0, 0.0, -1.0], 0.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
    harness
}

fn view(yaw: f64) -> RendererCompositionCamera {
    camera([0.0, 2.5, 6.0], yaw, -18.0)
}

fn differing(a: &[u8], b: &[u8]) -> f64 {
    let count = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 12))
        .count();
    count as f64 / f64::from(WIDTH * HEIGHT)
}

#[test]
fn gpu_culling_draws_the_cpu_picture_across_camera_moves() {
    let mut harness = wide_scene();
    for yaw in [0.0, 90.0, 215.0] {
        harness.renderer.set_options(options(false));
        let (cpu_stats, cpu) = harness.render(&view(yaw));
        harness.renderer.set_options(options(true));
        let (gpu_stats, gpu) = harness.render(&view(yaw));
        let readout = harness.renderer.gpu_readout().gpu_culling;
        if let Some(reason) = &readout.refused {
            eprintln!("GPU culling refused on this device: {reason}");
            assert!(!readout.enabled);
            assert_eq!(cpu, gpu, "a refusal draws from the CPU list as before");
            return;
        }
        assert!(readout.enabled, "yaw {yaw}");
        assert_eq!(
            readout.candidates,
            CRATES as u32 + 1,
            "every crate and the floor are candidates"
        );
        assert!(readout.batches >= 2, "{} batches", readout.batches);
        let fraction = differing(&cpu, &gpu);
        assert!(
            fraction < 0.002,
            "yaw {yaw}: {:.2}% of pixels differ between CPU and GPU culling",
            fraction * 100.0
        );
        // The GPU path draws every candidate batch; the CPU path only the
        // culled ones, but each batch is still one draw per mesh and
        // material run.
        assert!(gpu_stats.draws >= 2 && cpu_stats.draws >= 2);
    }
    assert_screenshot("gpu-culling", &harness.render(&view(215.0)).1);
}

/// A camera-local opaque crate in the viewmodel layer, lower right of the
/// view: its own candidate list beside the world's.
fn add_viewmodel(harness: &mut Harness) {
    let mut root = RenderNode::new(Geometry::Group);
    root.layer = RenderLayer::Viewmodel;
    harness.apply(vec![
        RenderDiff::Create {
            handle: RenderHandle::new(900),
            parent: None,
            node: root,
        },
        instance(
            901,
            Some(900),
            CRATE,
            transform([0.45, -0.55, -1.4], 25.0, [0.35; 3]),
        ),
    ]);
}

#[test]
fn opaque_viewmodel_parts_draw_with_gpu_culling_across_frames() {
    let mut harness = wide_scene();
    add_viewmodel(&mut harness);
    harness.renderer.set_options(options(false));
    let cpu = harness.render(&view(0.0)).1;
    harness.renderer.set_options(options(true));
    // The primary camera draws the world then the viewmodel; a second frame
    // revisits the world with the viewmodel's upload behind it.
    let first = harness.render(&view(0.0)).1;
    let second = harness.render(&view(0.0)).1;
    let readout = harness.renderer.gpu_readout().gpu_culling;
    if readout.refused.is_some() {
        assert_eq!(cpu, first);
        return;
    }
    for (frame, gpu) in [("first", &first), ("second", &second)] {
        let fraction = differing(&cpu, gpu);
        assert!(
            fraction < 0.002,
            "{frame} frame: {:.2}% of pixels differ between CPU and GPU culling",
            fraction * 100.0
        );
    }
    // The viewmodel crate is there: hiding it changes the picture.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(901),
        transform: None,
        material: None,
        visible: Some(false),
        metadata: None,
    }]);
    let hidden = harness.render(&view(0.0)).1;
    assert!(
        differing(&second, &hidden) > 0.005,
        "the viewmodel crate drew with GPU culling"
    );
}

#[test]
fn the_candidates_survive_moves_and_follow_regroups_and_the_cull_is_timed() {
    let mut harness = wide_scene();
    harness.renderer.set_options(options(true));
    for _ in 0..20 {
        harness.render(&view(0.0));
    }
    let readout = harness.renderer.gpu_readout();
    let culling = &readout.gpu_culling;
    let adapter = harness.gpu.adapter_summary();
    eprintln!(
        "{} ({}): {culling:?}, {:?}",
        adapter.name,
        adapter.backend,
        readout.passes.iter().find(|pass| pass.pass == "gpu-cull")
    );
    if culling.refused.is_some() {
        return;
    }
    assert!(culling.visible > 0 && culling.visible < culling.candidates);
    // A camera move re-culls without a new candidate list: only the blended
    // panes, sorted for the camera, upload again.
    let (stats, _) = harness.render(&view(45.0));
    assert!(
        stats.instances_uploaded <= 6,
        "a camera move uploads only the blended parts: {}",
        stats.instances_uploaded
    );
    // Hiding a crate regroups: the candidates rebuild and upload again.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(100),
        transform: None,
        material: None,
        visible: Some(false),
        metadata: None,
    }]);
    let (stats, _) = harness.render(&view(45.0));
    assert!(
        stats.instances_uploaded > 0,
        "a regroup uploads the candidates"
    );
    assert_eq!(
        harness.renderer.gpu_readout().gpu_culling.candidates,
        CRATES as u32,
        "one crate fewer"
    );
    let timing = readout
        .passes
        .iter()
        .find(|pass| pass.pass == "gpu-cull")
        .expect("the cull is a timed pass");
    if readout.timestamps {
        assert!(timing.timed_frames > 0);
        assert!(timing.median_gpu_ms.is_finite());
    }
}

/// A move re-lists only the view layer it can change: a hidden part's move
/// (a first-person rig a product keeps posed while it is put away) re-lists
/// nothing, and a shown viewmodel part's move leaves the world's list alone.
/// Under GPU culling a re-listed world view uploads its blended panes again,
/// so the uploads show which lists were rebuilt.
#[test]
fn a_move_re_lists_only_the_view_layer_it_changes() {
    let mut harness = wide_scene();
    add_viewmodel(&mut harness);
    harness.renderer.set_options(options(true));
    for _ in 0..3 {
        harness.render(&view(0.0));
    }
    if harness.renderer.gpu_readout().gpu_culling.refused.is_some() {
        return;
    }
    let update = |handle: u64, translation: [f32; 3], visible: Option<bool>| RenderDiff::Update {
        handle: RenderHandle::new(handle),
        transform: Some(transform(translation, 25.0, [0.35; 3])),
        material: None,
        visible,
        metadata: None,
    };
    let uploads = |harness: &mut Harness, diff: RenderDiff| {
        harness.apply(vec![diff]);
        harness.render(&view(0.0)).0.instances_uploaded
    };
    // Hiding regroups; moving it while hidden changes no list.
    uploads(&mut harness, update(901, [0.45, -0.55, -1.4], Some(false)));
    assert_eq!(
        uploads(&mut harness, update(901, [0.40, -0.50, -1.4], None)),
        0,
        "a hidden part's move re-lists nothing"
    );
    // Shown again, its move re-lists the viewmodel, whose opaque crate is a
    // GPU candidate, and not the world.
    uploads(&mut harness, update(901, [0.40, -0.50, -1.4], Some(true)));
    assert_eq!(
        uploads(&mut harness, update(901, [0.45, -0.55, -1.4], None)),
        0,
        "a viewmodel part's move leaves the world's list alone"
    );
    // A world crate's move re-lists the world: its panes upload again.
    let moved = RenderDiff::Update {
        handle: RenderHandle::new(100),
        transform: Some(transform([-28.0, 0.0, -28.5], 37.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    };
    assert!(
        uploads(&mut harness, moved) > 0,
        "a world part's move re-lists the world"
    );
}
