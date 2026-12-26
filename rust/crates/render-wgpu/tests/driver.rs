//! The scene driver against a real headless device: applied changes land
//! with the step they reach, a drawn frame and a tool capture report what
//! they showed, an undrawn scene still ends clips on Engine time, and a
//! joint-reporting instance reports with each applied call, and a running
//! world's frames draw on past its committed time between calls. One
//! test, so the binary opens one device (parallel devices can crash the
//! Vulkan loader).

use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use render_host_contracts::{
    RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
    RendererCompositionView, RendererViewComposition, RendererViewTarget, RendererViewport,
};
use render_presentation::{video_frame, VideoClipRef, VideoPlaybackHandle, VideoProjectionOp};
use render_wgpu::{
    Gpu, NoResources, OffscreenTarget, PresentationLead, RendererOptions, ResourceSource,
    SceneCall, SceneChange, SceneDriver, SceneState, VideoFact,
};

/// `render-video`'s synthetic fixture: 1.5 s of VP9 at 10 fps.
const CLIP: &[u8] = include_bytes!("../../render-video/tests/fixtures/testsrc.webm");
const CLIP_RESOURCE: &str = "content/video/testsrc.webm";

struct Clip;

impl ResourceSource for Clip {
    fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
        (identity == CLIP_RESOURCE).then_some(Cow::Borrowed(CLIP))
    }
}

/// Hands `driver` a held call that changes nothing but the update as it is
/// dropped, which is while the driver takes up the call it came with.
struct CallsAgain(Arc<SceneDriver>, SceneState);

impl ResourceSource for CallsAgain {
    fn bytes(&self, _identity: &str) -> Option<Cow<'_, [u8]>> {
        None
    }
}

impl Drop for CallsAgain {
    fn drop(&mut self) {
        self.0.apply(call(Vec::new(), self.1), NoResources);
    }
}

/// A committed call of `changes` reading `resources`, with no entities.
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
        world_revision: step,
        step,
        held,
        lead: None,
        preparation_batch: 0,
        update: 0,
    }
}

fn composition() -> RendererViewComposition {
    RendererViewComposition {
        cameras: vec![RendererCompositionCamera {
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
        }],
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
    }
}

#[test]
fn the_driver_reports_what_it_drew_and_ends_clips_undrawn() {
    let gpu = Gpu::headless().expect("a headless adapter");
    let scene = Arc::new(SceneDriver::new(gpu.clone(), RendererOptions::default()));
    assert!(scene.view_state().changed, "a new scene is drawn once");

    // A call's changes land with the step and revision it reached.
    let composition = composition();
    scene.apply(
        call(
            vec![SceneChange::ViewComposition(composition.clone())],
            state(3, true),
        ),
        NoResources,
    );
    let target = OffscreenTarget::new(&gpu, 64, 32, 4);
    let (video, shown) =
        scene.draw(|renderer, now| renderer.render_view_composition(&target, now).video);
    assert!(!video);
    assert_eq!((shown.step, shown.held, shown.world_revision), (3, true, 3));
    assert_eq!(shown.composition_revision, 1);
    assert_eq!(shown.cameras.len(), 1);
    assert!(!shown.cameras[0].observer);
    assert!(!scene.view_state().changed, "a draw consumes the change");

    // A held call that changes only the update is drawn, also when it comes
    // while a draw takes up the call before it.
    let update = |update| SceneState {
        update,
        ..state(3, true)
    };
    let again = CallsAgain(Arc::clone(&scene), update(2));
    scene.apply(call(Vec::new(), update(1)), again);
    let ((), shown) = scene.draw(|_, _| ());
    assert_eq!(shown.update, 1);
    scene.advance_undrawn();
    assert!(scene.view_state().changed, "the second call is not drawn");
    let ((), shown) = scene.draw(|_, _| ());
    assert_eq!(shown.update, 2);
    assert!(!scene.view_state().changed);

    // The observer replaces the product camera in the primary view.
    let observer = RendererCameraPose {
        position: [3.0, 2.0, 1.0],
        pitch_degrees: -20.0,
        yaw_degrees: 45.0,
    };
    scene.set_observer(Some(observer));
    assert!(scene.view_state().changed);
    let ((), shown) = scene.draw(|renderer, now| {
        renderer.render_view_composition(&target, now);
    });
    assert_eq!(shown.observer, Some(observer));
    assert!(shown.cameras[0].observer);

    // A tool's capture draws at its own size and counts its own sequence;
    // with no size and no window it draws at 1920x1080.
    let capture = scene.capture(Some((40, 20)), false).unwrap();
    assert_eq!(
        (capture.width, capture.height, capture.rgba.len()),
        (40, 20, 40 * 20 * 4)
    );
    assert_eq!((capture.step, capture.held, capture.sequence), (3, true, 1));
    assert!(capture.cameras[0].observer, "it draws what an output draws");
    let default = scene.capture(None, false).unwrap();
    assert_eq!(
        (default.width, default.height, default.sequence),
        (1920, 1080, 2)
    );

    // wait_for_change answers at once when ready, and wakes on a change.
    assert_eq!(
        scene.wait_for_change(Duration::from_secs(5), |_| Some(1)),
        Some(1)
    );
    let started = Instant::now();
    assert_eq!(
        scene.wait_for_change(Duration::from_millis(50), |changed| changed.then_some(())),
        None
    );
    assert!(started.elapsed() >= Duration::from_millis(50));
    scene.mark_changed();
    assert_eq!(
        scene.wait_for_change(Duration::from_secs(5), |changed| changed.then_some(())),
        Some(())
    );

    // The player's video-option choices survive a rebaseline, which builds
    // a new renderer.
    let mut player = render_model::RendererSettingsOverrides::default();
    player
        .choose("antialiasing", &serde_json::json!("off"))
        .unwrap();
    scene.set_player_settings(player);
    // The player restores the window through the window manager, from the
    // default maximized: the window's draw makes that their choice, and it
    // survives too.
    scene.draw(|renderer, _| renderer.adopt_window_mode(render_model::WindowMode::Windowed));
    player.window_mode = Some(render_model::WindowMode::Windowed);
    scene.rebaseline(call(Vec::new(), state(4, true)), NoResources);
    // The readouts are as the scene was last left: a reading that takes the
    // scene takes the rebaseline up first.
    scene.settle_prepared();
    let readout = scene.settings_readout();
    assert_eq!(readout.player, player);
    assert_eq!(
        readout.requested.antialiasing,
        render_model::Antialiasing::Off
    );
    drop(scene);

    // A running world's frames draw on past its committed time between
    // calls, so what moves with presentation time moves every frame: from
    // what admission already owed, never behind the frame before, and no
    // more than two and a half steps ahead. A held world draws its committed time
    // exactly (#9912, #12329).
    let running = SceneDriver::new(gpu.clone(), RendererOptions::default());
    const STEP: f64 = 1.0 / 60.0;
    let lead = PresentationLead {
        owed_seconds: 0.25 * STEP,
        rate: 1.0,
        step_seconds: STEP,
        observed_ns: 1,
    };
    let drawn = |driver: &SceneDriver| {
        let ((), shown) = driver.draw(|renderer, now| {
            renderer.render_view_composition(&target, now);
        });
        shown.presentation_seconds
    };
    let apply = |step: u64, lead: Option<PresentationLead>| {
        running.apply(
            call(
                Vec::new(),
                SceneState {
                    lead,
                    ..state(step, lead.is_none())
                },
            ),
            NoResources,
        );
    };
    apply(6, Some(lead));
    let (committed, next) = (6.0 / 60.0, 6.0 / 60.0 + STEP);
    let first = drawn(&running);
    assert!(
        first >= committed + lead.owed_seconds && first < next,
        "{first} runs on from {committed} plus what was owed"
    );
    std::thread::sleep(Duration::from_millis(4));
    let later = drawn(&running);
    let furthest = committed + 2.5 * STEP;
    assert!(
        later > first && later <= furthest,
        "{later} moves on from {first}"
    );
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        (drawn(&running) - furthest).abs() < 1e-9,
        "no more than two and a half steps ahead"
    );
    // The next step's call owes nothing yet: frames go on from where they
    // drew.
    apply(
        7,
        Some(PresentationLead {
            owed_seconds: 0.0,
            observed_ns: 2,
            ..lead
        }),
    );
    assert!(drawn(&running) >= next);
    apply(7, None);
    assert_eq!(drawn(&running), 7.0 / 60.0, "held, the committed time");
    std::thread::sleep(Duration::from_millis(4));
    assert_eq!(drawn(&running), 7.0 / 60.0, "and it stays");
    apply(8, Some(lead));
    running.set_simulation(true, 8);
    assert_eq!(drawn(&running), 8.0 / 60.0, "paused, the committed time");
    // A call without a new host observation (a debug command between
    // updates) brings the same lead: the clock runs on from its anchor
    // rather than being set back to the owed time.
    let resumed = PresentationLead {
        owed_seconds: 0.0,
        observed_ns: 3,
        ..lead
    };
    apply(9, Some(resumed));
    let start = drawn(&running);
    std::thread::sleep(Duration::from_millis(4));
    apply(9, Some(resumed));
    std::thread::sleep(Duration::from_millis(4));
    let after = drawn(&running);
    assert!(
        after - start >= 0.007,
        "{after} ran on from {start} across a call with no new observation"
    );
    drop(running);

    // A frame holds the scene while it draws, and nothing the runtime hands
    // over or reads between calls waits on it: a call and the simulation
    // state land with the next frame, in the order they were handed over,
    // and the readouts and facts are as the scene was last left (#10700).
    let drawing = SceneDriver::new(gpu.clone(), RendererOptions::default());
    drawing.apply(
        call(
            vec![SceneChange::ViewComposition(composition.clone())],
            state(11, true),
        ),
        NoResources,
    );
    // A first frame takes the call up and leaves the readings at step 11.
    drawing.draw(|renderer, now| {
        renderer.render_view_composition(&target, now);
    });
    let (entered, in_draw) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (read, reads) = std::sync::mpsc::channel();
    let (driver, frame_target) = (&drawing, &target);
    std::thread::scope(|threads| {
        let frame = threads.spawn(move || {
            driver.draw(|renderer, now| {
                entered.send(()).unwrap();
                released.recv().unwrap();
                renderer.render_view_composition(frame_target, now);
            })
        });
        in_draw.recv().unwrap();
        threads.spawn(move || {
            driver.apply(call(Vec::new(), state(12, false)), NoResources);
            driver.set_simulation(true, 12);
            driver.view_state();
            driver.primary_camera();
            let preparation = driver.preparation_readout();
            let (step, _) = driver.landmark_sets();
            let facts = (
                driver.take_animation_facts().len(),
                driver.take_video_facts().len(),
            );
            driver.settings_readout();
            driver.collision_shown();
            driver.gpu_readout();
            driver.scatter_upload_readout();
            driver.skipped_ops();
            read.send((preparation.pending, step, facts)).unwrap();
        });
        let read = reads
            .recv_timeout(Duration::from_secs(10))
            .expect("the runtime reads without waiting on the frame");
        // First, or a failure below would wait for the frame for good.
        release.send(()).unwrap();
        let ((), shown) = frame.join().unwrap();
        assert_eq!(read, (0, 11, (0, 0)));
        assert_eq!(
            (shown.step, shown.held),
            (11, true),
            "the frame drew as it began"
        );
    });
    let ((), shown) = drawing.draw(|renderer, now| {
        renderer.render_view_composition(&target, now);
    });
    assert_eq!(
        (shown.step, shown.held),
        (12, true),
        "the next frame takes them up, in order"
    );
    drop(drawing);

    // Consecutive pause changes with no call between land in order, whether
    // or not a frame took the first up in between.
    let paused = SceneDriver::new(gpu.clone(), RendererOptions::default());
    paused.set_simulation(false, 0);
    paused.set_simulation(true, 0);
    assert_eq!(drawn_state(&paused, &target), (0, true), "both handed over");
    paused.set_simulation(false, 0);
    assert_eq!(drawn_state(&paused, &target), (0, false));
    paused.set_simulation(true, 0);
    assert_eq!(drawn_state(&paused, &target), (0, true), "after a frame");
    paused.apply(call(Vec::new(), state(5, true)), NoResources);
    paused.set_simulation(false, 5);
    paused.set_simulation(true, 5);
    assert_eq!(
        drawn_state(&paused, &target),
        (5, true),
        "back to the call's own state"
    );
    drop(paused);

    // Undrawn, a clip still ends on Engine time: waiting advances the scene
    // to the latest call, and the completion reaches the Engine (#8871).
    let unwatched = SceneDriver::new(gpu.clone(), RendererOptions::default());
    let handle = VideoPlaybackHandle::new(7);
    let play = video_frame([VideoProjectionOp::Play {
        handle,
        clip: VideoClipRef {
            asset: CLIP_RESOURCE.to_owned(),
            identity: "sha256:fixture".to_owned(),
            media_type: "video/webm".to_owned(),
        },
    }]);
    unwatched.apply(
        call(vec![SceneChange::Presentation(play)], state(1, false)),
        Clip,
    );
    assert!(unwatched.take_video_facts().is_empty());
    for step in 2..=120 {
        unwatched.apply(call(Vec::new(), state(step, false)), Clip);
    }
    let never = |_| None::<()>;
    unwatched.wait_for_change(Duration::from_millis(1), never);
    assert_eq!(
        unwatched.take_video_facts(),
        [VideoFact::Completed { handle }]
    );
    drop(unwatched);
}

/// The step and pause the next frame of `driver` shows.
fn drawn_state(driver: &SceneDriver, target: &OffscreenTarget) -> (u64, bool) {
    let ((), shown) = driver.draw(|renderer, now| {
        renderer.render_view_composition(target, now);
    });
    (shown.step, shown.held)
}
