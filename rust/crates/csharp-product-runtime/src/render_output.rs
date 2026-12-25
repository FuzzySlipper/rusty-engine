//! RenderOutput jobs run in the runtime (#8826): `CaptureImage` through
//! render-wgpu's `capture_image`, `ExportSceneGlb` through render-export's `export_glb`. No
//! browser is involved, so unattended batches need no Chromium.
//!
//! A worker thread runs jobs in settle order, away from the product call path.
//! Each result goes back through the job's completion, and the product reads
//! it from its next callback on. Image jobs draw with a renderer of their own
//! on the device the runtime already draws with, the stream's or the
//! window's, built on the first image job. Only a runtime that draws nothing
//! (an exercise or probe run) gets a device for them, made on the first image
//! job and kept until the worker stops; a GLB export needs none.
//!
//! One device per process matters in debug builds: Ubuntu's Vulkan loader
//! (1.4.341, KhronosGroup/Vulkan-Loader#1863) can read freed memory when one
//! thread makes or drops a device while another names objects, which wgpu
//! does in debug builds.

use std::borrow::Cow;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

use csharp_engine_services::{RenderOutputResources, RenderOutputWork};
use render_export::export_glb;
use render_host_contracts::RenderOutputOperation;
use render_wgpu::{Gpu, Renderer, RendererOptions, ResourceSource, SceneDriver};

pub(crate) struct OutputExecutor {
    /// None once it is being dropped.
    jobs: Option<Sender<RenderOutputWork>>,
    worker: Option<JoinHandle<()>>,
}

/// The worker may hold the last handle of the device, and letting go of that
/// unloads the graphics drivers: it ends with the product, its queued jobs
/// done, not some time after it, when the process may be exiting.
impl Drop for OutputExecutor {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl OutputExecutor {
    /// `drawing` is what the runtime draws with, if it draws: images are
    /// made on its device.
    pub(crate) fn start(
        options: RendererOptions,
        drawing: Option<Arc<SceneDriver>>,
    ) -> std::io::Result<Self> {
        let (jobs, receiver) = mpsc::channel::<RenderOutputWork>();
        let worker = std::thread::Builder::new()
            .name("rusty-render-output".to_owned())
            .spawn(move || {
                let mut renderer: Option<Result<Renderer, String>> = None;
                for work in receiver {
                    let resources = JobResources(&work.resources);
                    // One on a lost device makes room for one on another.
                    renderer = renderer.filter(|made| {
                        made.as_ref()
                            .is_ok_and(|made| made.gpu_readout().device_lost.is_none())
                    });
                    let result = match work.job.operation {
                        RenderOutputOperation::Glb { .. } => export_glb(&work.job, &resources),
                        RenderOutputOperation::Image { .. } => renderer
                            .get_or_insert_with(|| {
                                drawing
                                    .as_ref()
                                    .map_or_else(
                                        || Gpu::headless_for(options.settings.ray_traced()),
                                        |drawing| Ok(drawing.gpu()),
                                    )
                                    .map(|gpu| Renderer::new(&gpu, options))
                                    .map_err(|error| format!("capture: no wgpu adapter: {error}"))
                            })
                            .as_ref()
                            .map_err(Clone::clone)
                            .and_then(|renderer| renderer.capture_image(&work.job, &resources)),
                    };
                    work.complete(result);
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            worker: Some(worker),
        })
    }

    /// Queue a call's settled jobs.
    pub(crate) fn submit(&self, work: Vec<RenderOutputWork>) {
        for job in work {
            // A stopped worker drops the job, which fails it.
            if let Some(jobs) = &self.jobs {
                let _ = jobs.send(job);
            }
        }
    }
}

/// The resources a job's frozen frame reads, by identity.
struct JobResources<'a>(&'a RenderOutputResources);

impl ResourceSource for JobResources<'_> {
    fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
        self.0.bytes(identity).map(Cow::Borrowed)
    }
}
