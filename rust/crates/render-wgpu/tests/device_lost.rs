//! A lost device leaves the renderer applying and drawing without a panic or
//! a wait that does not end, and says why it was lost (#10272, #12685). A
//! product mesh uploaded after the loss panicked the realtime scheduler in
//! `create_buffer_init`, poisoning the runtime, and the loss itself went
//! unreported. Found with work under way, a loss made wgpu's poll panic, or
//! had the next wait ask a driver that never answered.

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use render_wgpu::RendererOptions;
use support::*;

fn triangle(id: u64) -> Vec<render_model::RenderDiff> {
    let triangle = payload(
        vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0].repeat(3),
        vec![0.0; 6],
        vec![0, 1, 2],
        &[(0, 3)],
    );
    let (mesh, look) = (format!("mesh/runtime-{id}"), format!("material/plain-{id}"));
    vec![
        render_model::RenderDiff::DefineMaterial {
            material: material(&look, [1.0; 4], None),
        },
        static_mesh(&mesh, triangle, &look),
        instance(id, None, &mesh, transform([0.0, 0.0, -3.0], 0.0, [1.0; 3])),
    ]
}

#[test]
fn a_device_lost_at_work_leaves_the_renderer_going_and_says_why() {
    let mut harness = Harness::new(RendererOptions::default());
    let eye = camera([0.0, 0.0, 0.0], 0.0, 0.0);
    harness.apply(triangle(1));
    let (_, drawn) = harness.render(&eye);
    assert_eq!(drawn.len(), (WIDTH * HEIGHT * 4) as usize);
    assert_eq!(harness.gpu.lost(), None);

    let ended = Arc::new(AtomicBool::new(false));
    let told = Arc::clone(&ended);
    harness.renderer.render_offscreen(&eye, &harness.target);
    harness
        .gpu
        .on_submitted_work_done(move || told.store(true, Ordering::Release));
    if !harness.gpu.lose_device() {
        return not_run::not_run("the device is not Vulkan's");
    }
    // The first to find the loss is a wait, with the frame not yet polled for.
    assert!(!ended.load(Ordering::Acquire));
    assert!(!harness.gpu.wait());
    let lost = harness.gpu.lost().expect("the loss is reported");
    assert!(lost.starts_with("Unknown"), "{lost}");
    assert!(ended.load(Ordering::Acquire), "a callback never ran");

    harness.apply(triangle(2));
    let (_, drawn) = harness.render(&eye);
    assert!(drawn.is_empty(), "a picture of a lost device");
    assert_eq!(harness.renderer.gpu_readout().device_lost, Some(lost));
}
