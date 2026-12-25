//! After a lost device the driver makes another, asks for the whole scene
//! and draws the same picture on it; it gives up on a scene that loses one
//! device after the other (#12697).

mod support;

use std::borrow::Cow;

use render_model::RenderFrameDiff;
use render_wgpu::{
    DeviceNews, Gpu, OffscreenTarget, RendererOptions, ResourceSource, SceneCall, SceneChange,
    SceneDriver, SceneState,
};
use support::*;

struct NoResources;

impl ResourceSource for NoResources {
    fn bytes(&self, _identity: &str) -> Option<Cow<'_, [u8]>> {
        None
    }
}

fn state(step: u64) -> SceneState {
    SceneState {
        elapsed_seconds: 1.0,
        world_revision: step,
        step,
        held: true,
        lead: None,
        preparation_batch: 0,
    }
}

/// A red triangle before the camera, or one `aside`.
fn scene(aside: f32, step: u64) -> SceneCall {
    let triangle = payload(
        vec![-1.0, -1.0, 0.0, 1.0, -1.0, 0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0].repeat(3),
        vec![0.0; 6],
        vec![0, 1, 2],
        &[(0, 3)],
    );
    let at = transform([aside, 0.0, -3.0], 0.0, [1.0; 3]);
    let ops = vec![
        render_model::RenderDiff::DefineMaterial {
            material: material("material/red", [1.0, 0.0, 0.0, 1.0], None),
        },
        static_mesh("mesh/triangle", triangle, "material/red"),
        instance(1, None, "mesh/triangle", at),
        directional([0.0, 0.0, -1.0], false),
    ];
    SceneCall {
        changes: vec![
            SceneChange::ViewComposition(composition_of(camera([0.0; 3], 0.0, 0.0))),
            SceneChange::Frame(RenderFrameDiff { ops }),
        ],
        entities: Default::default(),
        state: state(step),
    }
}

fn picture(driver: &SceneDriver, gpu: &Gpu) -> Vec<u8> {
    let target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, driver.primary_samples());
    driver.draw(|renderer, now| renderer.render_view_composition(&target, now));
    let mut pixels = Vec::new();
    target.read_rgba_into(gpu, &mut pixels);
    pixels
}

#[test]
fn a_lost_device_is_replaced_and_the_picture_comes_back() {
    let first = Gpu::headless().expect("a headless adapter");
    let driver = SceneDriver::new(first.clone(), RendererOptions::default());
    driver.apply(scene(0.0, 1), NoResources);
    driver.settle_prepared();
    let before = picture(&driver, &first);
    assert!(before.chunks(4).any(|pixel| pixel != &before[..4]));
    assert!(driver.device().unwrap().unwrap().is_same(&first));
    assert_eq!(driver.take_news(), None);

    if !first.lose_device() {
        return not_run::not_run("the device is not Vulkan's");
    }
    assert!(!first.wait());

    // Another device is made and waits for the scene. What the runtime hands
    // over before the whole of it does not reach the old renderer's place.
    assert!(driver.device().unwrap().is_none());
    assert!(
        matches!(driver.take_news(), Some(DeviceNews::Another(why)) if why.starts_with("Unknown"))
    );
    assert_eq!(driver.take_news(), None);
    driver.apply(scene(0.5, 2), NoResources);
    assert!(driver.device().unwrap().is_none());
    assert!(driver.refuse_lost().is_err());

    driver.rebaseline(scene(0.0, 3), NoResources);
    // A tool that takes the scene now leaves the change of devices to the
    // output.
    assert!(driver.capture(Some((WIDTH, HEIGHT)), false).rgba.is_empty());
    let second = driver.device().unwrap().expect("the other device");
    assert!(!second.is_same(&first));
    assert!(driver.gpu().is_same(&second));
    assert!(driver.view_state().changed, "the picture is drawn again");
    assert_eq!(picture(&driver, &second), before);
    assert!(driver.refuse_lost().is_ok());
    assert_eq!(driver.gpu_readout().device_lost, None);

    // Lost over and over, the scene is what loses it.
    let mut gpu = second;
    let why = loop {
        assert!(gpu.lose_device());
        assert!(!gpu.wait());
        match driver.device() {
            Ok(None) => driver.rebaseline(scene(0.0, 4), NoResources),
            Ok(Some(_)) => unreachable!("the scene was not handed over"),
            Err(why) => break why,
        }
        gpu = driver.device().unwrap().expect("one more device");
    };
    assert!(why.contains("4 times within a minute"), "{why}");
    assert!(matches!(driver.take_news(), Some(DeviceNews::Gone(_))));
    assert_eq!(driver.device().err(), Some(why));
}
