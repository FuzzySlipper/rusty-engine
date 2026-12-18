//! What a product is told of deferred preparation: the readout as the
//! newest frame the GPU has finished left it.
//!
//! A browser's renderer has no workers. A batch's shader variants are
//! finished when the browser has compiled their pipelines
//! (`VariantWork::make_later`), but a pipeline a call makes itself is made
//! as the call is applied, and making one returns before the browser's GPU
//! process has compiled it. A draw that applies several calls can apply
//! the batch's call and then take its work in, and so end with the batch
//! complete while the GPU still compiles. The frame is held until then
//! (`Scene::finished`); a product told of the batch before would lift its
//! loading screen over the freeze. So each draw's readout waits for that
//! draw's work on the GPU, which is queued behind the compiling.

use std::sync::{Arc, Mutex, PoisonError};

use render_wgpu::SceneDriver;
use rusty_web_wire::Preparation;

/// The readout of the newest draw the GPU has finished.
#[derive(Default)]
pub struct Finished {
    draws: u64,
    /// That draw's number, and what it left.
    newest: Arc<Mutex<(u64, Option<Preparation>)>>,
}

impl Finished {
    /// `driver` has drawn a frame. Returns what to call when the GPU has
    /// finished the work submitted up to that draw: the whole readout the
    /// draw left (batch, pending and failed, which agree) is told from
    /// then.
    pub fn drawn_by(&mut self, driver: &SceneDriver) -> impl FnOnce() + Send + 'static {
        let readout = driver.preparation_readout();
        self.drawn(Preparation {
            completed_batch: readout.completed_batch,
            pending: readout.pending,
            failed: readout.failed,
        })
    }

    fn drawn(&mut self, readout: Preparation) -> impl FnOnce() + Send + 'static {
        self.draws += 1;
        let (draw, newest) = (self.draws, Arc::clone(&self.newest));
        move || {
            let mut newest = newest.lock().unwrap_or_else(PoisonError::into_inner);
            if newest.0 < draw {
                *newest = (draw, Some(readout));
            }
        }
    }

    /// What the newest finished draw left; none before the first.
    pub fn readout(&self) -> Option<Preparation> {
        self.newest.lock().unwrap_or_else(PoisonError::into_inner).1
    }
}

#[cfg(test)]
mod tests {
    use render_host_contracts::{
        RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
    };
    use render_model::{Geometry, RenderDiff, RenderFrameDiff, RenderHandle, RenderNode};
    use render_wgpu::{
        CommittedCall, Gpu, NoResources, OffscreenTarget, RendererOptions, SceneChange, SceneState,
    };

    use super::*;

    fn camera() -> RendererCompositionCamera {
        RendererCompositionCamera {
            id: "camera".to_owned(),
            pose: RendererCameraPose {
                position: [0.0, 0.0, 3.0],
                pitch_degrees: 0.0,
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
        }
    }

    /// A call at `step` of batch 1: with `level`, the one that publishes a
    /// cube; without, one that publishes nothing.
    fn call(step: u64, level: bool) -> CommittedCall {
        let mut changes = Vec::new();
        if level {
            let frame = render_presentation::PresentationWorld::default()
                .apply(RenderFrameDiff {
                    publication: None,
                    ops: vec![RenderDiff::Create {
                        handle: RenderHandle::new(1),
                        parent: None,
                        node: RenderNode::new(Geometry::Cube),
                    }],
                })
                .expect("the cube is admitted");
            changes.push(SceneChange::Frame(frame));
        }
        CommittedCall {
            changes,
            resources: Box::new(NoResources),
            entities: Default::default(),
            state: SceneState {
                elapsed_seconds: 0.0,
                world_revision: step,
                step,
                held: true,
                lead: None,
                preparation_batch: 1,
            },
        }
    }

    /// Several calls drained by one draw, the last of which takes the
    /// level's pipelines in, leave the batch complete as that draw ends.
    /// With the GPU's answer for that draw held, the product is still told
    /// what the draw before left, whole; the answer brings the new readout.
    #[test]
    fn calls_drained_by_one_draw_are_told_when_the_gpu_has_finished_that_draw() {
        let gpu = Gpu::headless().expect("a device");
        let driver = SceneDriver::new(gpu, RendererOptions::default());
        let mut finished = Finished::default();
        let draw = |finished: &mut Finished| {
            driver.draw(|renderer, _| {
                let target = OffscreenTarget::new(driver.gpu(), 64, 64, renderer.samples());
                renderer.render_offscreen(&camera(), &target);
            });
            (finished.drawn_by(&driver), driver.preparation_readout())
        };
        // The level's call is applied and its pipelines asked for: a
        // browser makes them here, a desktop's workers after.
        driver.apply(call(1, true));
        let (answer, left) = draw(&mut finished);
        assert_eq!((left.completed_batch, left.pending > 0), (0, true));
        answer();
        let waiting = finished.readout().expect("a finished draw");
        assert_eq!(waiting.completed_batch, 0);
        assert!(waiting.pending > 0);
        // Two more calls before each draw, until one draw takes the
        // pipelines in and ends with the batch complete.
        let mut step = 1;
        let held = loop {
            for _ in 0..2 {
                step += 1;
                driver.apply(call(step, false));
            }
            let (answer, left) = draw(&mut finished);
            if left.completed_batch == 1 {
                assert_eq!(left.pending, 0);
                break answer;
            }
            answer();
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        // The GPU has not answered for that draw: nothing of it is told.
        assert_eq!(finished.readout(), Some(waiting));
        held();
        let told = finished.readout().expect("a finished draw");
        assert_eq!((told.completed_batch, told.pending, told.failed), (1, 0, 0));
    }

    fn batch(completed_batch: u64) -> Preparation {
        Preparation {
            completed_batch,
            pending: 0,
            failed: 0,
        }
    }

    /// One draw applies a level's call and the call after it, which takes
    /// the level's pipelines in: the draw leaves the batch complete, and
    /// the product hears of it only when the GPU has finished that draw.
    #[test]
    fn a_batch_a_draw_completes_is_told_once_the_gpu_has_finished_the_draw() {
        let mut finished = Finished::default();
        assert_eq!(finished.readout(), None);
        let before = finished.drawn(batch(0));
        before();
        let level = finished.drawn(batch(1));
        assert_eq!(finished.readout(), Some(batch(0)), "the GPU compiles");
        level();
        assert_eq!(finished.readout(), Some(batch(1)));
    }

    /// The newest finished draw's readout stands, whatever order the GPU's
    /// answers arrive in.
    #[test]
    fn an_older_draws_answer_does_not_replace_a_newer_ones() {
        let mut finished = Finished::default();
        let older = finished.drawn(batch(1));
        let newer = finished.drawn(batch(2));
        newer();
        older();
        assert_eq!(finished.readout(), Some(batch(2)));
    }
}
