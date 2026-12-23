//! Indirect light baked in a worker the host makes
//! (`render_wgpu::bake_indirect_light_in`), as a browser's is: one of this
//! process here. The worker is the process's, so these tests have a binary
//! of their own.

mod support;

use render_model::*;
use render_wgpu::{bake_indirect_light_in, BakeWorker, Baker, RendererOptions};
use std::sync::atomic::{AtomicUsize, Ordering};
use support::*;

/// What the workers sent back so far.
static ANSWERS: AtomicUsize = AtomicUsize::new(0);

/// One answer a frame, so frames stop between any two of a batch.
#[derive(Default)]
struct Worker {
    baker: Baker,
    answered: bool,
}

impl BakeWorker for Worker {
    fn send(&mut self, message: &[u32]) {
        self.baker.tell(message);
    }

    fn take(&mut self) -> Option<Vec<u32>> {
        self.answered = !self.answered;
        let answer = self.answered.then(|| self.baker.step()).flatten();
        ANSWERS.fetch_add(usize::from(answer.is_some()), Ordering::Relaxed);
        answer
    }
}

/// From above the crate, at the ground around it.
fn view() -> render_host_contracts::RendererCompositionCamera {
    camera([10.0, 14.0, 10.0], 0.0, -89.0)
}

/// Draws until the frames' own bake has nothing left to do.
fn baked_by_frames(harness: &mut Harness) {
    let started = std::time::Instant::now();
    let before = ANSWERS.load(Ordering::Relaxed);
    loop {
        harness.render(&view());
        if !harness.renderer.indirect_light_readout().pending {
            break;
        }
        assert!(started.elapsed().as_secs() < 60, "the volume bakes");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(ANSWERS.load(Ordering::Relaxed) > before, "in the worker");
}

fn baked_now(harness: &mut Harness) {
    harness.render(&view());
    harness
        .renderer
        .bake_indirect_light_now()
        .expect("a volume is requested");
}

/// Open ground with a lamp over it, whose volume bakes in the worker.
fn under_the_lamp() -> Harness {
    bake_indirect_light_in(|| Box::<Worker>::default());
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut stone = material("material/ground", [0.6, 0.6, 0.6, 1.0], None);
    stone.roughness = 1.0;
    harness.apply(vec![
        RenderDiff::DefineMaterial { material: stone },
        static_mesh(
            "mesh/ground",
            box_mesh([-30.0, -1.0, -30.0], [30.0, 0.0, 30.0], |_| 0),
            "material/ground",
        ),
        instance(30, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(1),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.2,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(2),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.7, 0.4],
                intensity: 400.0,
                enabled: true,
                position: [0.0, 6.0, 0.0],
                range: Some(40.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center: [0.0, 2.0, 0.0],
                extent: [24.0, 4.0, 24.0],
                spacing: 2.0,
                bounces: 1,
                ambient: IndirectAmbient::Sky,
                origin: [0; 3],
            }),
        }),
    ]);
    harness
}

/// The lamp's ground, baked in the worker; the lamp goes, baked now; then a
/// crate comes, baked by `last`.
fn after_the_lamp(last: fn(&mut Harness)) -> Vec<u8> {
    let mut harness = under_the_lamp();
    baked_by_frames(&mut harness);

    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(2),
    }]);
    baked_now(&mut harness);

    harness.apply(vec![
        static_mesh(
            "mesh/crate",
            box_mesh([19.0, 0.0, 19.0], [21.0, 2.0, 21.0], |_| 0),
            "material/ground",
        ),
        instance(31, None, "mesh/crate", transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    last(&mut harness);
    harness.render(&view()).1
}

/// The worker keeps the probes of its last batch. One asked for now is baked
/// here, so the worker's are out of date, though it was not baking then: its
/// next batch starts from the renderer's.
#[test]
fn a_worker_starts_from_the_light_a_bake_asked_for_now_left() {
    let here = after_the_lamp(baked_now);
    let worker = after_the_lamp(baked_by_frames);
    let most = (here.iter().zip(&worker))
        .map(|(a, b)| a.abs_diff(*b))
        .max();
    assert_eq!(most, Some(0), "the most a channel differs");
}

/// The frames took the batch's last bricks and drew no further when the
/// volume is asked for now: it is there, and the batch is the last one.
#[test]
fn a_bake_asked_for_now_finishes_one_whose_bricks_all_came() {
    let mut fresh = under_the_lamp();
    baked_now(&mut fresh);
    let whole = fresh.renderer.indirect_light_readout();
    let mut harness = under_the_lamp();
    let started = std::time::Instant::now();
    loop {
        harness.render(&view());
        let readout = harness.renderer.indirect_light_readout();
        if readout.probes > 0 && readout.bricks_pending == 0 {
            break;
        }
        assert!(started.elapsed().as_secs() < 60, "the bricks come");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let readout = harness
        .renderer
        .bake_indirect_light_now()
        .expect("a volume is requested");
    assert!(!readout.pending, "{readout:?}");
    assert_eq!(
        (readout.bakes, readout.last_batch_bricks, readout.triangles),
        (whole.bakes, whole.last_batch_bricks, whole.triangles)
    );
    assert!(harness.render(&view()).1 == fresh.render(&view()).1);
}
