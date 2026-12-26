//! The render thread against a real headless device: frames reach an
//! attached viewer, follow applied steps, stop once a held scene has been
//! drawn, and answer on-demand requests. render-wgpu's `tests/driver.rs`
//! covers the driver itself. One test, so the binary opens one device
//! (parallel devices can crash the Vulkan loader).

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use product_host::ProductHostFrameStream;
use render_host_contracts::{
    RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
    RendererCompositionView, RendererViewComposition, RendererViewTarget, RendererViewport,
};
use render_stream::FrameStreamer;
use render_wgpu::{
    DeviceNews, Gpu, RendererOptions, ResourceSource, SceneCall, SceneChange, SceneDriver,
    SceneState,
};

/// A committed call of `changes`, reading no resources and following no
/// entities.
fn call(changes: Vec<SceneChange>, state: SceneState) -> SceneCall {
    SceneCall {
        changes,
        entities: Default::default(),
        state,
    }
}

fn state(step: u64, held: bool) -> SceneState {
    SceneState {
        elapsed_seconds: step as f64 / 60.0,
        world_revision: 0,
        step,
        held,
        lead: None,
        preparation_batch: 0,
        update: 0,
    }
}

/// Resources that live as long as the call they came with.
struct Holds(#[allow(dead_code)] Arc<()>);

impl ResourceSource for Holds {
    fn bytes(&self, _identity: &str) -> Option<Cow<'_, [u8]>> {
        None
    }
}

struct NoResources;

impl ResourceSource for NoResources {
    fn bytes(&self, _identity: &str) -> Option<Cow<'_, [u8]>> {
        None
    }
}

struct Header {
    sequence: u64,
    step: u64,
    update: u64,
    width: u32,
    height: u32,
    format: u8,
    held: bool,
}

fn header(frame: &[u8]) -> Header {
    assert_eq!(&frame[..4], b"RSF1");
    let u32_at = |at: usize| u32::from_le_bytes(frame[at..at + 4].try_into().unwrap());
    let u64_at = |at: usize| u64::from_le_bytes(frame[at..at + 8].try_into().unwrap());
    assert_eq!(u32_at(36) as usize, frame.len() - u32_at(4) as usize);
    Header {
        sequence: u64_at(8),
        step: u64_at(16),
        update: u64_at(40),
        width: u32_at(24),
        height: u32_at(28),
        format: frame[32],
        held: frame[33] & 1 == 1,
    }
}

#[test]
fn frames_follow_viewers_and_simulation_time() {
    let frames = ProductHostFrameStream::new();
    let gpu = Gpu::headless().expect("a headless adapter");
    let scene = SceneDriver::new(gpu.clone(), RendererOptions::default());
    let streamer =
        FrameStreamer::start(scene.clone(), frames.clone()).expect("the render thread starts");
    let wait = Duration::from_secs(5);
    // A new viewer gets the held scene as a JPEG frame.
    let first = frames.next_after(0, Some((64, 32)), wait).unwrap();
    let head = header(&first);
    assert_eq!((head.width, head.height, head.format), (64, 32, 1));
    assert_eq!(&first[48..50], &[0xFF, 0xD8], "a JPEG payload");
    assert!(head.held);

    // Running: each applied step draws a frame that shows that step.
    let mut running = Vec::new();
    for step in 1..=10 {
        scene.apply(call(Vec::new(), state(step, false)), NoResources);
        let after = running
            .last()
            .map_or(head.sequence, |last: &Header| last.sequence);
        if let Some(frame) = frames.next_after(after, None, wait) {
            let shown = header(&frame);
            assert_eq!(
                shown.step, step,
                "a frame shows the step it was applied with"
            );
            running.push(shown);
        }
    }
    assert!(
        running.len() >= 5,
        "only {} frames while running",
        running.len()
    );
    assert!(!running.last().unwrap().held);
    let last = running.last().unwrap();

    // Held again: one frame shows the change, then nothing until the next one.
    // A lifecycle change no call published (pause) draws once.
    scene.set_simulation(true, 8);
    let mut after = last.sequence;
    let held = loop {
        let head = header(&frames.next_after(after, None, wait).unwrap());
        after = head.sequence;
        if head.held {
            break head;
        }
    };
    assert_eq!(held.step, 8);
    assert!(frames
        .next_after(after, None, Duration::from_millis(400))
        .is_none());

    // A held call's step lands with its changes: one frame, at the new
    // step, and no second frame for the same change.
    scene.apply(call(Vec::new(), state(9, true)), NoResources);
    let stepped = header(&frames.next_after(held.sequence, None, wait).unwrap());
    assert_eq!((stepped.step, stepped.held), (9, true));
    assert!(frames
        .next_after(stepped.sequence, None, Duration::from_millis(300))
        .is_none());

    // A held call that changes nothing is drawn too: a page waits for a
    // picture of the call that published its facts.
    let told = SceneState {
        update: 21,
        ..state(9, true)
    };
    scene.apply(call(Vec::new(), told), NoResources);
    let told = header(&frames.next_after(stepped.sequence, None, wait).unwrap());
    assert_eq!((told.step, told.held, told.update), (9, true, 21));
    let held = told;

    // On demand: a change waits for a request, which draws exactly one frame.
    streamer.set_on_demand(true);
    scene.apply(call(Vec::new(), state(10, true)), NoResources);
    assert!(frames
        .next_after(held.sequence, None, Duration::from_millis(300))
        .is_none());
    assert!(streamer.inspection().pending);
    let drawn = streamer.draw_now(wait).expect("a requested frame");
    assert!(drawn.sequence > held.sequence && drawn.held);
    let shown = header(&frames.next_after(held.sequence, None, wait).unwrap());
    assert_eq!(shown.sequence, drawn.sequence);
    let inspection = streamer.inspection();
    assert!(inspection.on_demand && !inspection.pending);
    assert_eq!(inspection.last_drawn.unwrap().sequence, drawn.sequence);

    // Each frame records the camera it drew from: the product's camera,
    // then the observer that replaced it in the primary view (#8841).
    let product = RendererCompositionCamera {
        id: "main".to_owned(),
        pose: RendererCameraPose {
            position: [0.0, 1.0, 4.0],
            pitch_degrees: -10.0,
            yaw_degrees: 0.0,
        },
        basis: None,
        projection: RendererCameraProjection::Perspective {
            fov_y_degrees: 60.0,
            near: 0.1,
            far: 100.0,
        },
        motion: None,
        viewmodel_fov_y_degrees: 0.0,
    };
    let composition = RendererViewComposition {
        cameras: vec![product],
        targets: Vec::new(),
        views: vec![RendererCompositionView {
            id: "main".to_owned(),
            camera_id: "main".to_owned(),
            target: RendererViewTarget::Primary,
            viewport: RendererViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            order: 0,
            viewport_anchor: None,
        }],
        presentations: Vec::new(),
    };
    scene.apply(
        call(
            vec![SceneChange::ViewComposition(composition.clone())],
            state(11, true),
        ),
        NoResources,
    );
    let own = streamer.draw_now(wait).expect("a requested frame");
    let near = |actual: [f64; 3], expected: [f64; 3]| {
        actual
            .iter()
            .zip(expected)
            .all(|(actual, expected)| (actual - expected).abs() < 1e-3)
    };
    assert_eq!(own.cameras.len(), 1);
    assert!(!own.cameras[0].observer);
    assert!(near(own.cameras[0].pose.position, [0.0, 1.0, 4.0]));
    assert!((own.cameras[0].pose.pitch_degrees + 10.0).abs() < 1e-3);
    let observer = RendererCameraPose {
        position: [3.0, 2.0, 1.0],
        pitch_degrees: -20.0,
        yaw_degrees: 45.0,
    };
    scene.set_observer(Some(observer));
    let observed = streamer.draw_now(wait).expect("a requested frame");
    assert!(observed.cameras[0].observer);
    assert!(near(observed.cameras[0].pose.position, observer.position));
    assert!((observed.cameras[0].pose.yaw_degrees - 45.0).abs() < 1e-3);
    assert!(observed.cameras[0].offscreen.is_none(), "no offscreen view");

    // A tool's capture publishes nothing to the stream; without a size it
    // takes the stream's last frame size.
    let latest = streamer.inspection().last_drawn.unwrap().sequence;
    let default = streamer.capture(None, false).unwrap();
    assert_eq!(
        (default.width, default.height),
        (observed.width, observed.height)
    );
    assert!(
        default.cameras[0].observer,
        "it draws what the stream draws"
    );
    assert!(
        frames
            .next_after(latest, None, Duration::from_millis(300))
            .is_none(),
        "a capture publishes no frame"
    );

    // A viewer wider than the device can draw, at device pixel ratio 2: the
    // frame is made smaller at the same aspect, and the renderer draws at the
    // fitted frame's ratio, so authored CSS sizes keep their size when the
    // viewer stretches the frame to the size it asked for.
    let side = gpu.max_texture_dimension();
    frames.set_viewer_pixel_ratio(2.0);
    let _ = frames.next_after(latest, Some((side * 5 / 4, 80)), Duration::from_millis(50));
    let wide = streamer.draw_now(wait).expect("a requested frame");
    assert_eq!(wide.width, side);
    let drawn_ratio = || scene.draw(|renderer, _| renderer.pixel_ratio()).0;
    assert_eq!(drawn_ratio(), 1.6);
    // A capture at the stream's size draws that frame; one larger than the
    // device draws at its own fitted ratio and leaves the stream's.
    let default = streamer.capture(None, false).unwrap();
    assert_eq!((default.width, default.height), (wide.width, wide.height));
    let oversized = streamer.capture(Some((side * 2, 64)), false).unwrap();
    assert_eq!(oversized.width, side);
    assert_eq!(drawn_ratio(), 1.6);

    // A lost device: the stream asks for the whole scene on another, and
    // its frames go on with that (#12697).
    let latest = streamer.inspection().last_drawn.unwrap().sequence;
    streamer.set_on_demand(false);
    let _ = frames.next_after(latest, Some((64, 32)), Duration::from_millis(300));
    if gpu.lose_device() {
        gpu.wait();
        let asked = std::time::Instant::now();
        while scene.take_news().is_none() {
            assert!(asked.elapsed() < 6 * wait, "no other device");
            std::thread::sleep(Duration::from_millis(10));
        }
        scene.rebaseline(
            call(
                vec![SceneChange::ViewComposition(composition)],
                state(12, true),
            ),
            NoResources,
        );
        let mut after = latest;
        loop {
            let frame = header(&frames.next_after(after, Some((64, 32)), 6 * wait).unwrap());
            after = frame.sequence;
            if frame.step == 12 {
                break;
            }
        }
        assert!(!scene.gpu().is_same(&gpu));

        // Lost over and over, the stream ends. The game goes on, and what it
        // hands over is let go though nothing is drawn.
        let ended = std::time::Instant::now();
        while frames.ended().is_none() {
            assert!(ended.elapsed() < 6 * wait, "the stream goes on");
            scene.gpu().lose_device();
            scene.gpu().wait();
            if let Some(DeviceNews::Another(_)) = scene.take_news() {
                scene.rebaseline(call(Vec::new(), state(13, true)), NoResources);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let held = Arc::new(());
        for step in 14..=30 {
            scene.apply(call(Vec::new(), state(step, false)), Holds(held.clone()));
        }
        scene.rebaseline(call(Vec::new(), state(31, true)), Holds(held.clone()));
        let handed = std::time::Instant::now();
        while Arc::strong_count(&held) > 1 {
            assert!(handed.elapsed() < 6 * wait, "the calls are kept");
            std::thread::sleep(Duration::from_millis(10));
        }
        let last = header(&frames.next_after(0, None, wait).unwrap());
        assert!(last.step < 14, "a frame after the end: {}", last.step);
        assert!(streamer.capture(None, false).is_err());
    }
    drop(streamer);
}
