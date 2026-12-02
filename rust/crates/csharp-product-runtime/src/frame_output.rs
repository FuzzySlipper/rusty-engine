//! The world rendered in this process: streamed to the browser shell, or
//! presented to the desktop shell's window.
//!
//! The product manifest's `renderer.output` selects it; `stream` is the default. With `stream`, a
//! `render-wgpu` renderer starts on a headless device when the runtime loads,
//! and the host serves the frames it draws at
//! `/__rusty/product/runtime/frames`. With `window`, the renderer is built on
//! the desktop shell's device
//! ([`crate::CsharpProductRuntimeConfig::with_window_gpu`]) and the shell
//! draws it to its window. Either way each committed call's renderer
//! publications are applied as they are committed. The browser shell never
//! receives them: it shows the frames, or lets the window show through, under
//! the product UI. Video plays in these frames, above the UI.
//!
//! Animation bounds, video and ghost plate facts reach the Engine from this
//! renderer, drawn or not: an unwatched stream advances video on Engine time
//! without drawing (#8871). Poses are evaluated by the Engine, not here.
//!
//! Playtest inspection reaches the streamed renderer through Engine debug
//! commands (the window takes only the observer camera):
//! `engine.renderer.camera` (the observer camera), `engine.renderer.drawing`
//! (continuous or on-demand) and `engine.renderer.frame` (draw one frame now
//! and wait for it). `engine.renderer.presentation` describes the last drawn
//! frame. Each answer names the frame's sequence on the frame route, so a
//! page can wait until it shows that frame.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use csharp_engine_abi::{
    NativeGhostPlateLimitationMask, NativeRendererSettingRefusal, NativeRendererSettingsReadout,
    NativeVideoFailureCode,
};
use csharp_engine_services::{
    renderer_settings_request, AnimationRealizationFact, EngineServiceSet,
    GhostPlateRealizationFact, HeldRendererResources, VideoRealizationFact,
};
use product_host::RuntimePublication;
use product_host::{
    ProductHostAmbientOcclusionPath, ProductHostAmbientOcclusionStatistics,
    ProductHostComputeLimits, ProductHostDecalStatistics, ProductHostDistanceFieldStatistics,
    ProductHostDrawingMode, ProductHostDrawnFrame, ProductHostFrameStream,
    ProductHostGpuCullingStatistics, ProductHostGpuPass, ProductHostGpuStatistics,
    ProductHostImpostorStatistics, ProductHostIndirectLightStatistics,
    ProductHostLightClusterStatistics, ProductHostOcclusionStatistics,
    ProductHostPartsRigGridStatistics, ProductHostPresentedFrame, ProductHostPuppetStatistics,
    ProductHostPuppetTexture, ProductHostRendererInspection, ProductHostRendererSettingValues,
    ProductHostRendererSettings, ProductHostRendererStatistics,
    ProductHostScatterSelectionStatistics, ProductHostScatterStatistics,
    ProductHostShadowStatistics, ProductHostSnowStatistics, ProductHostStreamMedians,
    ProductHostStreamStatistics, ProductHostTimedStep, ProductHostUiRepaints,
    ProductHostUpscaleStatistics, ProductHostWaterStatistics, ProductHostWetnessStatistics,
    ProductHostWindowMedians, ProductHostWindowStatistics,
};
use render_host_contracts::{RendererCameraPose, RendererViewComposition, RendererViewTarget};
use render_stream::{DrawnFrame, FrameStreamer, StreamStats};
use render_wgpu::{
    AmbientOcclusionPath, AnimationFact, CommittedCall, Gpu, GpuReadout, RendererOptions,
    RendererSettingsReadout, ResourceSource, SceneChange, SceneDriver, SceneState, SettingRefusal,
    VideoFact, VideoFailure,
};
use serde_json::{json, Value};

use crate::{CsharpProductRuntimeError, RenderOutput};

/// The Engine's realization feedback admits this many facts per report.
const MAX_FACTS_PER_REPORT: usize = 128;
/// How long an inspection command waits for the frame it asked for.
const INSPECTION_FRAME_WAIT: Duration = Duration::from_secs(2);
/// How often the renderer statistics C# reads are refreshed.
const STATISTICS_INTERVAL: Duration = Duration::from_secs(1);
/// Presented frames the window statistics cover: two seconds at 60 Hz.
const WINDOW_FRAMES: usize = 120;
/// Input receipts and input-consuming updates the statistics keep.
const RECENT_INPUTS: usize = 32;

/// Whether `command` is one of the runtime renderer's inspection commands.
pub(crate) fn is_inspection_command(command: &str) -> bool {
    matches!(
        command.split_whitespace().next(),
        Some("engine.renderer.camera" | "engine.renderer.drawing" | "engine.renderer.frame")
    )
}

pub(crate) struct FrameOutput {
    driver: Arc<SceneDriver>,
    /// The stream's render thread and frame route, when frames are streamed.
    stream: Option<(Arc<FrameStreamer>, Arc<ProductHostFrameStream>)>,
    next_video_fact_id: u64,
    /// When the renderer statistics C# reads (`Diagnostics.ReadRenderer`)
    /// were last refreshed.
    statistics_reported: Option<Instant>,
    /// What the desktop window reports, in window output.
    window: Option<Arc<WindowTiming>>,
    /// When recent updates that received input finished, and their steps.
    input_steps: VecDeque<(SystemTime, u64)>,
}

/// What the desktop window reports about the frames it presents and the
/// input it receives, for the renderer statistics (`engine.renderer`), and
/// the scripts live-debug asks its UI page to evaluate (`engine.ui.eval`).
#[derive(Default)]
pub struct WindowTiming(Mutex<WindowRecord>);

/// A script for the window's UI page and the way back to whoever asked.
type PageReply = mpsc::Sender<Result<String, String>>;

#[derive(Default)]
struct WindowRecord {
    frames: VecDeque<WindowFrame>,
    inputs: VecDeque<SystemTime>,
    /// The web engine drawing the UI page.
    ui: Option<String>,
    ui_imports: u64,
    ui_import_errors: u64,
    /// Recent UI repaints: when the frame drawing each was presented, and
    /// its host-thread cost.
    ui_repaints: VecDeque<(SystemTime, Duration)>,
    /// Scripts the window has not taken yet, and those it took and has not
    /// answered.
    page_scripts: VecDeque<(u64, String)>,
    page_waiting: HashMap<u64, PageReply>,
    next_page_script: u64,
}

/// One frame the window presented: the step it showed, when, and how long
/// each stage took.
#[derive(Debug, Clone, Copy)]
pub struct WindowFrame {
    pub step: u64,
    /// The presentation time it drew at.
    pub presentation_seconds: f64,
    pub presented_at: SystemTime,
    /// Waiting for the swapchain image.
    pub acquire: Duration,
    /// Waiting for the scene.
    pub lock: Duration,
    /// Encoding and submitting the frame.
    pub draw: Duration,
    pub present: Duration,
}

impl WindowTiming {
    pub fn presented(&self, frame: WindowFrame) {
        let mut record = self.record();
        if record.frames.len() == WINDOW_FRAMES {
            record.frames.pop_front();
        }
        record.frames.push_back(frame);
    }

    /// The UI page opened in `engine`.
    pub fn ui_opened(&self, engine: &str) {
        self.record().ui = Some(engine.to_owned());
    }

    /// The window imported UI repaints (`imports` so far, `import_errors`
    /// failed), the last costing `cost` and first shown at `shown_at`.
    pub fn ui_repainted(
        &self,
        imports: u64,
        import_errors: u64,
        cost: Duration,
        shown_at: SystemTime,
    ) {
        let mut record = self.record();
        if imports != record.ui_imports {
            if record.ui_repaints.len() == WINDOW_FRAMES {
                record.ui_repaints.pop_front();
            }
            record.ui_repaints.push_back((shown_at, cost));
        }
        record.ui_imports = imports;
        record.ui_import_errors = import_errors;
    }

    /// Evaluate `source` in the window's UI page and wait up to `timeout`
    /// for its answer: the page's JSON (`{"value": ...}` or `{"error":
    /// ...}`), or why there is none. The window takes the script at its next
    /// wake, at least once a frame.
    pub fn evaluate_in_page(&self, source: String, timeout: Duration) -> Result<String, String> {
        let (reply, answer) = mpsc::channel();
        let id = {
            let mut record = self.record();
            record.next_page_script += 1;
            let id = record.next_page_script;
            record.page_scripts.push_back((id, source));
            record.page_waiting.insert(id, reply);
            id
        };
        let answer = answer.recv_timeout(timeout);
        let mut record = self.record();
        record.page_waiting.remove(&id);
        record.page_scripts.retain(|(queued, _)| *queued != id);
        answer.map_err(|_| {
            format!(
                "the window's UI page did not answer within {} s",
                timeout.as_secs_f64()
            )
        })?
    }

    /// The next script for the UI page, with the id its answer carries.
    pub fn page_script(&self) -> Option<(u64, String)> {
        self.record().page_scripts.pop_front()
    }

    /// The UI page answered script `id`.
    pub fn page_answered(&self, id: u64, answer: Result<String, String>) {
        if let Some(reply) = self.record().page_waiting.remove(&id) {
            let _ = reply.send(answer);
        }
    }

    /// A key or mouse button event reached the window at `at`.
    pub fn input_received(&self, at: SystemTime) {
        let mut record = self.record();
        if record.inputs.len() == RECENT_INPUTS {
            record.inputs.pop_front();
        }
        record.inputs.push_back(at);
    }

    fn statistics(&self) -> ProductHostWindowStatistics {
        let record = self.record();
        let frames = &record.frames;
        let median = |stage: fn(&WindowFrame) -> Duration| {
            let mut values: Vec<f64> = frames.iter().map(|frame| ms(stage(frame))).collect();
            values.sort_by(f64::total_cmp);
            values.get(values.len() / 2).copied().unwrap_or(0.0)
        };
        let span = match (frames.front(), frames.back()) {
            (Some(first), Some(last)) if frames.len() > 1 => last
                .presented_at
                .duration_since(first.presented_at)
                .map_or(0.0, |span| span.as_secs_f64()),
            _ => 0.0,
        };
        ProductHostWindowStatistics {
            ui: record.ui.clone(),
            recent_frames: frames.len(),
            frames_per_second: if span > 0.0 {
                (frames.len() - 1) as f64 / span
            } else {
                0.0
            },
            median_ms: ProductHostWindowMedians {
                acquire: median(|frame| frame.acquire),
                lock: median(|frame| frame.lock),
                draw: median(|frame| frame.draw),
                present: median(|frame| frame.present),
            },
            shown: frames
                .iter()
                .map(|frame| ProductHostPresentedFrame {
                    at_unix_ms: unix_ms(frame.presented_at),
                    step: frame.step,
                    presentation_seconds: frame.presentation_seconds,
                })
                .collect(),
            inputs_received_at_unix_ms: record.inputs.iter().copied().map(unix_ms).collect(),
            ui_repaints: ProductHostUiRepaints {
                count: record.ui_imports,
                errors: record.ui_import_errors,
                median_ms: {
                    let mut costs: Vec<f64> = record
                        .ui_repaints
                        .iter()
                        .map(|(_, cost)| ms(*cost))
                        .collect();
                    costs.sort_by(f64::total_cmp);
                    costs.get(costs.len() / 2).copied().unwrap_or(0.0)
                },
                shown_at_unix_ms: record
                    .ui_repaints
                    .iter()
                    .map(|(at, _)| unix_ms(*at))
                    .collect(),
            },
        }
    }

    fn record(&self) -> std::sync::MutexGuard<'_, WindowRecord> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl product_host::ProductHostWindowPage for WindowTiming {
    fn evaluate(&self, source: String, timeout: Duration) -> Result<String, String> {
        self.evaluate_in_page(source, timeout)
    }

    fn engine(&self) -> Option<String> {
        self.record().ui.clone()
    }
}

impl FrameOutput {
    pub(crate) fn start(
        output: RenderOutput,
        options: RendererOptions,
        window_gpu: Option<&Gpu>,
        ray_queries: bool,
    ) -> Result<Self, CsharpProductRuntimeError> {
        let error =
            |message: String| CsharpProductRuntimeError::new("CSHARP_RENDER_OUTPUT", message);
        let (driver, stream) = match output {
            RenderOutput::Window => {
                let gpu = window_gpu.ok_or_else(|| {
                    error(
                        "window output needs the desktop shell: run the pair's desktop pack (a runtime built with the `desktop` feature)"
                            .to_owned(),
                    )
                })?;
                (SceneDriver::new(gpu.clone(), options), None)
            }
            RenderOutput::Stream => {
                let gpu = Gpu::headless_for(ray_queries).map_err(|gpu| error(gpu.to_string()))?;
                let driver = SceneDriver::new(gpu, options);
                let frames = ProductHostFrameStream::new();
                let streamer = FrameStreamer::start(Arc::clone(&driver), Arc::clone(&frames))
                    .map(Arc::new)
                    .map_err(error)?;
                (driver, Some((streamer, frames)))
            }
        };
        Ok(Self {
            window: stream.is_none().then(Arc::default),
            driver,
            stream,
            next_video_fact_id: 1,
            statistics_reported: None,
            input_steps: VecDeque::with_capacity(RECENT_INPUTS),
        })
    }

    /// Where the desktop window reports its frames and input.
    pub(crate) fn window_timing(&self) -> Option<Arc<WindowTiming>> {
        self.window.clone()
    }

    /// A product update that received input finished; `step` is the step
    /// it simulated.
    pub(crate) fn record_input_step(&mut self, step: u64) {
        if self.input_steps.len() == RECENT_INPUTS {
            self.input_steps.pop_front();
        }
        self.input_steps.push_back((SystemTime::now(), step));
    }

    /// The renderer the desktop shell draws.
    pub(crate) fn driver(&self) -> Arc<SceneDriver> {
        Arc::clone(&self.driver)
    }

    /// Whether the world streams to a browser page rather than a window.
    pub(crate) fn streams(&self) -> bool {
        self.stream.is_some()
    }

    pub(crate) fn frames(&self) -> Option<Arc<ProductHostFrameStream>> {
        self.stream.as_ref().map(|(_, frames)| Arc::clone(frames))
    }

    /// Draws tool captures for the host's capture route, in either output:
    /// one frame at the requested size in a target of its own, so no viewer
    /// or window changes size. Window captures hold the world frame only;
    /// the product UI overlay is not in them.
    pub(crate) fn capture(&self) -> product_host::ProductHostFrameCapture {
        let driver = Arc::clone(&self.driver);
        // Streamed, a capture without a size takes the stream's frame size.
        let streamer = self
            .stream
            .as_ref()
            .map(|(streamer, _)| Arc::downgrade(streamer));
        Arc::new(move |request: product_host::ProductHostCaptureRequest| {
            let streamer = streamer.as_ref().and_then(std::sync::Weak::upgrade);
            let captured = match (&request.view, streamer) {
                (Some(view), _) => driver
                    .capture_view(view, request.size, request.overlays)
                    .ok_or_else(|| format!("INSPECT_NO_VIEW: no inspection view {view}"))?,
                (None, Some(streamer)) => streamer.capture(request.size, request.overlays),
                (None, None) => driver.capture(request.size, request.overlays),
            };
            let view = captured.view.as_ref().map(|view| {
                json!({
                    "view": crate::inspect_view::view_answer(view, None),
                    "presentationSeconds": captured.presentation_seconds,
                })
            });
            let payload = match request.format {
                product_host::ProductHostFrameFormat::Png => {
                    render_wgpu::encode_png(captured.width, captured.height, &captured.rgba)?
                }
                _ => captured.rgba,
            };
            let cameras = captured
                .composition
                .as_deref()
                .map(|composition| drawn_cameras(&composition.cameras, &captured.cameras))
                .unwrap_or_default();
            Ok(product_host::ProductHostCapture {
                sequence: captured.sequence,
                frame: product_host::ProductHostFrame {
                    width: captured.width,
                    height: captured.height,
                    format: request.format,
                    held: captured.held,
                    video: captured.video,
                    step: captured.step,
                    payload,
                },
                cameras: Value::Array(cameras),
                view,
                overlays: captured.overlays.map(|overlays| {
                    Value::Object(
                        overlays
                            .into_iter()
                            .map(|(name, revision)| (name, Value::from(revision)))
                            .collect(),
                    )
                }),
            })
        })
    }

    /// Hands a committed call's renderer publications to the renderer, with
    /// the simulation step and held state the call left. They leave
    /// `outputs`: nothing else reads them.
    pub(crate) fn realize(
        &self,
        services: &EngineServiceSet,
        outputs: &mut Vec<RuntimePublication>,
        simulation: Simulation,
    ) {
        let mut changes = Vec::new();
        outputs.retain_mut(|publication| match scene_change(publication) {
            Some(change) => {
                changes.push(change);
                false
            }
            None => true,
        });
        self.driver
            .apply(committed_call(services, changes, simulation));
    }

    /// Rebuilds the renderer from the committed world, after a call's
    /// renderer work was lost or the world was replaced.
    pub(crate) fn rebaseline(
        &self,
        services: &EngineServiceSet,
        baseline: &[RuntimePublication],
        simulation: Simulation,
    ) {
        let changes = baseline
            .iter()
            .filter_map(|publication| scene_change(&mut publication.clone()))
            .collect();
        self.driver
            .rebaseline(committed_call(services, changes, simulation));
    }

    /// Follows a lifecycle or time-mode change that no product call
    /// published.
    pub(crate) fn follow_simulation(&self, simulation: Simulation) {
        self.driver.set_simulation(simulation.held, simulation.step);
    }

    /// Whether anyone watches what this output presents: a page pulling
    /// streamed frames, or always for a window.
    pub(crate) fn watching(&self) -> bool {
        self.stream
            .as_ref()
            .is_none_or(|(_, route)| route.watching())
    }

    /// How far the renderer's deferred preparation is.
    pub(crate) fn preparation(&self) -> csharp_engine_services::RendererPreparation {
        let readout = self.driver.preparation_readout();
        csharp_engine_services::RendererPreparation {
            completed_batch: readout.completed_batch,
            pending: readout.pending,
            failed: readout.failed,
        }
    }

    /// Reports what the renderer observed since the last call, drawn or not.
    /// Call between product calls.
    pub(crate) fn report(&mut self, services: &mut EngineServiceSet) {
        services.ingest_renderer_settings(self.settings_readout());
        services.ingest_renderer_preparation(Some(self.preparation()));
        let facts: Vec<_> = self
            .driver
            .take_animation_facts()
            .into_iter()
            .map(engine_fact)
            .collect();
        let (step, sets) = self.driver.landmark_sets();
        services.ingest_landmarks(step, sets.into_iter().map(landmark_report).collect());
        for chunk in facts.chunks(MAX_FACTS_PER_REPORT) {
            services.ingest_animation_realization_feedback(false, 0, chunk.iter().cloned());
        }
        let facts = self.driver.take_video_facts();
        for chunk in facts.chunks(MAX_FACTS_PER_REPORT) {
            let facts: Vec<_> = chunk.iter().map(|fact| self.video_fact(*fact)).collect();
            // The Engine rejects no fact this renderer produces; one it did
            // would be the Engine's defect, not the product's.
            let _ = services.ingest_video_realization_feedback(false, 0, facts);
        }
        // A complete latest snapshot; it replaces the Engine's observation.
        let plates = self.driver.ghost_plate_readouts();
        services
            .ingest_ghost_plate_realization_feedback(false, plates.iter().map(ghost_plate_fact));
        if self
            .statistics_reported
            .is_none_or(|reported| reported.elapsed() >= STATISTICS_INTERVAL)
        {
            self.statistics_reported = Some(Instant::now());
            // The statistics are plain values, so they always encode.
            let _ = services.ingest_renderer_diagnostics(
                &serde_json::to_value(self.statistics()).unwrap_or_default(),
            );
        }
    }

    fn video_fact(&mut self, fact: VideoFact) -> VideoRealizationFact {
        let fact_id = self.next_video_fact_id;
        self.next_video_fact_id += 1;
        match fact {
            VideoFact::Completed { handle } => VideoRealizationFact::Completed {
                fact_id,
                handle: handle.raw(),
            },
            VideoFact::Skipped { handle } => VideoRealizationFact::Skipped {
                fact_id,
                handle: handle.raw(),
            },
            VideoFact::Failed { handle, failure } => VideoRealizationFact::Failed {
                fact_id,
                handle: handle.raw(),
                failure: match failure {
                    VideoFailure::DecodeFailed => NativeVideoFailureCode::DecodeFailed,
                    VideoFailure::HostFailure => NativeVideoFailureCode::HostFailure,
                },
            },
        }
    }

    /// Runs an inspection command (see [`is_inspection_command`]). A change
    /// draws a frame and waits for it; the answer carries that frame.
    /// `follow_observer` runs once a new observer is set and before that
    /// frame draws, so what follows the observer (collision wires) is in it.
    pub(crate) fn execute_inspection(
        &self,
        command: &str,
        follow_observer: impl FnOnce(),
    ) -> Result<ProductHostRendererInspection, String> {
        let Some((streamer, _)) = &self.stream else {
            return self.execute_window_inspection(command, follow_observer);
        };
        let words: Vec<&str> = command.split_whitespace().collect();
        let drawn = match words.as_slice() {
            ["engine.renderer.camera"] | ["engine.renderer.drawing"] => None,
            ["engine.renderer.camera", "none"] => {
                self.driver.set_observer(None);
                follow_observer();
                self.draw_now()?
            }
            ["engine.renderer.camera", x, y, z, yaw, pitch] => {
                let number = |value: &str| {
                    value
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                        .ok_or("camera values must be finite numbers")
                };
                self.driver.set_observer(Some(RendererCameraPose {
                    position: [number(x)?, number(y)?, number(z)?],
                    yaw_degrees: number(yaw)?,
                    pitch_degrees: number(pitch)?,
                }));
                follow_observer();
                self.draw_now()?
            }
            ["engine.renderer.drawing", mode @ ("continuous" | "on-demand")] => {
                streamer.set_on_demand(*mode == "on-demand");
                None
            }
            ["engine.renderer.frame"] => self.draw_now()?,
            _ => {
                return Err(
                    "usage: engine.renderer.camera [none | x y z yawDegrees pitchDegrees], \
                     engine.renderer.drawing [continuous | on-demand], engine.renderer.frame"
                        .to_owned(),
                )
            }
        };
        let inspection = streamer.inspection();
        let camera = inspection.observer.or_else(|| {
            inspection
                .composition
                .as_deref()
                .and_then(primary_camera_pose)
        });
        let frame = drawn.or(inspection.last_drawn);
        Ok(ProductHostRendererInspection {
            drawing: if inspection.on_demand {
                ProductHostDrawingMode::OnDemand
            } else {
                ProductHostDrawingMode::Continuous
            },
            output: RenderOutput::Stream,
            held: inspection.held,
            observer: inspection.observer.is_some(),
            camera: camera.map(Into::into),
            frame: frame.map(|frame| ProductHostDrawnFrame {
                sequence: frame.sequence,
                step: frame.step,
            }),
        })
    }

    /// The desktop window draws every frame itself; only the observer
    /// camera applies to it.
    fn execute_window_inspection(
        &self,
        command: &str,
        follow_observer: impl FnOnce(),
    ) -> Result<ProductHostRendererInspection, String> {
        let words: Vec<&str> = command.split_whitespace().collect();
        let pose = |values: &[&str]| -> Result<RendererCameraPose, String> {
            let number = |value: &str| {
                value
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .ok_or("camera values must be finite numbers")
            };
            Ok(RendererCameraPose {
                position: [number(values[0])?, number(values[1])?, number(values[2])?],
                yaw_degrees: number(values[3])?,
                pitch_degrees: number(values[4])?,
            })
        };
        match words.as_slice() {
            ["engine.renderer.camera"] => {}
            ["engine.renderer.camera", "none"] => {
                self.driver.set_observer(None);
                follow_observer();
            }
            ["engine.renderer.camera", values @ ..] if values.len() == 5 => {
                self.driver.set_observer(Some(pose(values)?));
                follow_observer();
            }
            _ => {
                return Err("the desktop window draws every frame; it takes only \
                     engine.renderer.camera [none | x y z yawDegrees pitchDegrees]"
                    .to_owned())
            }
        }
        let scene = self.driver.view_state();
        Ok(ProductHostRendererInspection {
            drawing: ProductHostDrawingMode::Continuous,
            output: RenderOutput::Window,
            held: scene.held,
            observer: scene.observer.is_some(),
            camera: scene
                .observer
                .or_else(|| scene.composition.as_deref().and_then(primary_camera_pose))
                .map(Into::into),
            frame: None,
        })
    }

    fn draw_now(&self) -> Result<Option<DrawnFrame>, String> {
        let Some((streamer, _)) = &self.stream else {
            return Ok(None);
        };
        streamer
            .draw_now(INSPECTION_FRAME_WAIT)
            .map(Some)
            .ok_or_else(|| "the renderer did not draw the requested frame in time".to_owned())
    }

    /// The `engine.renderer.presentation` observation of the last drawn
    /// frame, in the browser surface's shape. Rendering and the runtime share
    /// one process, so the observation always belongs to `runtime`.
    pub(crate) fn presentation(&self, runtime: Value) -> Value {
        let inspection = self
            .stream
            .as_ref()
            .map(|(streamer, _)| streamer.inspection());
        let Some((inspection, frame)) = inspection.and_then(|inspection| {
            inspection
                .last_drawn
                .clone()
                .map(|frame| (inspection, frame))
        }) else {
            return json!({
                "schemaVersion": 1,
                "runtime": runtime,
                "observationRuntime": runtime,
                "available": false,
                "presentation": null,
                "captureCorrelation": "unavailable",
                "worldReadiness": "unavailable",
            });
        };
        let frontiers = |revision: u64| json!([{ "stream": render_presentation::PRESENTATION_WORLD_STREAM, "revision": revision }]);
        let viewport = json!({
            "cssWidth": frame.width,
            "cssHeight": frame.height,
            "backingWidth": frame.width,
            "backingHeight": frame.height,
        });
        let views = frame.composition.as_deref().map(|composition| {
            json!({
                "schemaVersion": 1,
                "revision": frame.composition_revision,
                "cameras": drawn_cameras(&composition.cameras, &frame.cameras),
                "sourceCameras": composition.cameras,
                "targets": composition.targets,
                "views": composition.views,
                "presentations": composition.presentations,
            })
        });
        json!({
            "schemaVersion": 1,
            "runtime": runtime,
            "observationRuntime": runtime,
            "available": true,
            "observationAgeMs": frame.drawn_at.elapsed().as_millis() as u64,
            "presentation": {
                "surfaceId": format!("runtime-stream-{}", frame.renderer_id),
                "state": if inspection.pending { "pending" } else { "submitted" },
                "pendingRealizations": 0,
                "realizedPublicationFrontiers": frontiers(frame.world_revision),
                "realizedViewRevision": frame.composition_revision,
                "submitted": {
                    "renderSequence": frame.sequence,
                    "frameSequence": frame.sequence,
                    "simulationStep": frame.step,
                    "held": frame.held,
                    "video": frame.video,
                    "publicationFrontiers": frontiers(frame.world_revision),
                    "viewRevision": frame.composition_revision,
                    "viewport": viewport,
                    "fallbackCamera": null,
                    "observer": frame.observer,
                    "views": views,
                    // The inspection views this frame drew, with their cameras then.
                    "inspectionViews": frame
                        .inspection_views
                        .iter()
                        .map(|view| crate::inspect_view::view_answer(view, None))
                        .collect::<Vec<_>>(),
                },
                "gpuCompletion": "unavailable",
                "captureCorrelation": "frame-sequence",
            },
            "captureCorrelation": "frame-sequence",
            "worldReadiness": "unavailable",

        })
    }

    /// The renderer's settings in effect and what the device refused, as
    /// `RendererSettings.Read` returns them. Streamed output has no display
    /// to synchronise with and no window to show, so its vsync and window
    /// mode are refused.
    pub(crate) fn settings_readout(&self) -> NativeRendererSettingsReadout {
        let readout = self.driver.settings_readout();
        let refusal = |refusal: Option<SettingRefusal>| match refusal {
            None => NativeRendererSettingRefusal::None,
            Some(SettingRefusal::NoComputeShaders) => {
                NativeRendererSettingRefusal::NoComputeShaders
            }
            Some(SettingRefusal::NoIndirectDraws) => NativeRendererSettingRefusal::NoIndirectDraws,
            Some(SettingRefusal::UnsupportedSampleCount) => {
                NativeRendererSettingRefusal::UnsupportedSampleCount
            }
            Some(SettingRefusal::VsyncOnly) => NativeRendererSettingRefusal::VsyncOnly,
            Some(SettingRefusal::SoftwareAdapter) => NativeRendererSettingRefusal::SoftwareAdapter,
            Some(SettingRefusal::TooFewTextureBindings) => {
                NativeRendererSettingRefusal::TooFewTextureBindings
            }
            Some(SettingRefusal::NotBuilt) => NativeRendererSettingRefusal::NotBuilt,
            Some(SettingRefusal::UnsupportedAdapter) => {
                NativeRendererSettingRefusal::UnsupportedAdapter
            }
            Some(SettingRefusal::InitializationFailed) => {
                NativeRendererSettingRefusal::InitializationFailed
            }
            Some(SettingRefusal::NoRayQueries) => NativeRendererSettingRefusal::NoRayQueries,
            Some(SettingRefusal::NeedsDlss) => NativeRendererSettingRefusal::NeedsDlss,
        };
        let mut effective = readout.effective;
        let vsync_refusal = if self.stream.is_some() && readout.requested.vsync {
            effective.vsync = false;
            NativeRendererSettingRefusal::NoDisplay
        } else {
            refusal(readout.vsync)
        };
        NativeRendererSettingsReadout {
            requested: renderer_settings_request(&readout.requested),
            effective: renderer_settings_request(&effective),
            ambient_occlusion_refusal: refusal(readout.ambient_occlusion),
            antialiasing_refusal: refusal(readout.antialiasing),
            vsync_refusal,
            window_mode_refusal: if self.stream.is_some() {
                NativeRendererSettingRefusal::NoDisplay
            } else {
                NativeRendererSettingRefusal::None
            },
            clustered_lighting_refusal: refusal(readout.clustered_lighting),
            gpu_culling_refusal: refusal(readout.gpu_culling),
            occlusion_culling_refusal: refusal(readout.occlusion_culling),
            volumetric_fog_refusal: refusal(readout.volumetric_fog),
            volumetric_clouds_refusal: refusal(readout.volumetric_clouds),
            screen_reflections_refusal: refusal(readout.screen_reflections),
            ray_traced_shadows_refusal: refusal(readout.ray_traced_shadows),
            global_illumination_refusal: refusal(readout.global_illumination),
        }
    }

    /// The renderer's adapter and what its recent frames cost, for
    /// `engine.renderer.*` and `Diagnostics.ReadRenderer`.
    pub(crate) fn statistics(&self) -> ProductHostRendererStatistics {
        let Some((streamer, route)) = &self.stream else {
            let (skipped_ops, last_skip) = self.driver.skipped_ops();
            let adapter = self.driver.gpu().adapter_summary();
            return ProductHostRendererStatistics {
                adapter: format!("{} ({})", adapter.name, adapter.backend),
                output: RenderOutput::Window,
                stream: None,
                window: self.window.as_deref().map(WindowTiming::statistics),
                input_steps: self.input_steps(),
                skipped_ops: skipped_op_counts(skipped_ops),
                last_skip,
                shadows: shadow_statistics(&self.driver),
                gpu: gpu_statistics(self.driver.gpu_readout()),
                settings: settings_statistics(
                    self.driver.settings_readout(),
                    self.stream.is_some(),
                ),
                scatter: scatter_statistics(self.driver.scatter_upload_readout()),
            };
        };
        let StreamStats {
            adapter,
            frames,
            frames_per_second,
            render_ms,
            readback_ms,
            encode_ms,
            bytes_per_frame,
            bytes_per_second,
            shown,
            skipped_ops,
            last_skip,
        } = streamer.stats();
        ProductHostRendererStatistics {
            adapter,
            output: RenderOutput::Stream,
            stream: Some(ProductHostStreamStatistics {
                viewer_size: route.wanted_size(),
                recent_frames: frames,
                frames_per_second,
                median_ms: ProductHostStreamMedians {
                    render: render_ms,
                    readback: readback_ms,
                    encode: encode_ms,
                },
                median_bytes_per_frame: bytes_per_frame,
                bytes_per_second,
                shown: shown
                    .into_iter()
                    .map(|(at, step)| timed_step(at, step))
                    .collect(),
            }),
            window: None,
            input_steps: self.input_steps(),
            skipped_ops: skipped_op_counts(skipped_ops),
            last_skip,
            shadows: shadow_statistics(&self.driver),
            gpu: gpu_statistics(self.driver.gpu_readout()),
            settings: settings_statistics(self.driver.settings_readout(), self.stream.is_some()),
            scatter: scatter_statistics(self.driver.scatter_upload_readout()),
        }
    }

    fn input_steps(&self) -> Vec<ProductHostTimedStep> {
        self.input_steps
            .iter()
            .map(|(at, step)| timed_step(*at, *step))
            .collect()
    }
}

/// A renderer's animation fact as the Engine reports it.
fn engine_fact(fact: AnimationFact) -> AnimationRealizationFact {
    match fact {
        AnimationFact::MeshInspection {
            object_id,
            generation,
            request,
            bounds,
        } => AnimationRealizationFact::MeshInspection {
            object_id,
            generation,
            request,
            bounds_min: bounds.map_or([0.0; 3], |(min, _)| min),
            bounds_max: bounds.map_or([0.0; 3], |(_, max)| max),
            has_bounds: bounds.is_some(),
            voxel_normal_meshes: 0,
        },
    }
}

/// The resources a call's changes read, held as the call left them.
struct EngineResources(HeldRendererResources);

impl ResourceSource for EngineResources {
    fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
        self.0
            .get(identity)
            .map(|bytes| Cow::Borrowed(bytes.as_ref()))
    }

    fn shared(&self, identity: &str) -> Option<render_wgpu::SharedBytes> {
        self.0
            .get(identity)
            .map(|bytes| Arc::new(bytes.clone()) as render_wgpu::SharedBytes)
    }
}

/// A call's renderer changes, complete: the resources they read and the
/// entity positions they follow, as the call left them.
fn committed_call(
    services: &EngineServiceSet,
    changes: Vec<SceneChange>,
    simulation: Simulation,
) -> CommittedCall {
    CommittedCall {
        changes,
        resources: Box::new(EngineResources(services.held_renderer_resources())),
        entities: services.entity_world_positions(),
        state: scene_state(services, simulation),
    }
}

/// The simulation step a frame shows, whether time is held, and how
/// presentation time runs on until the next call while it is not.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Simulation {
    pub held: bool,
    pub step: u64,
    pub lead: Option<render_wgpu::PresentationLead>,
}

/// A renderer change a publication carries, taken out of it.
fn scene_change(publication: &mut RuntimePublication) -> Option<SceneChange> {
    match publication {
        RuntimePublication::Frame(frame) => Some(SceneChange::Frame(std::mem::take(frame))),
        RuntimePublication::Presentation(frame) => {
            Some(SceneChange::Presentation(std::mem::take(frame)))
        }
        RuntimePublication::ViewComposition(composition) => {
            Some(SceneChange::ViewComposition(composition.clone()))
        }
        _ => None,
    }
}

pub(crate) fn scene_state(services: &EngineServiceSet, simulation: Simulation) -> SceneState {
    SceneState {
        elapsed_seconds: services.presentation_elapsed_seconds(),
        world_revision: services
            .renderer_publication_frontiers()
            .first()
            .map_or(0, |(_, revision)| *revision),
        step: simulation.step,
        held: simulation.held,
        lead: simulation.lead,
        preparation_batch: services.preparation_batch(),
    }
}

fn timed_step(at: SystemTime, step: u64) -> ProductHostTimedStep {
    ProductHostTimedStep {
        at_unix_ms: unix_ms(at),
        step,
    }
}

fn unix_ms(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64() * 1000.0)
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn scatter_statistics(readout: render_wgpu::ScatterUploadReadout) -> ProductHostScatterStatistics {
    ProductHostScatterStatistics {
        patches: readout.patches,
        copies: readout.copies,
        apply_microseconds: readout.apply_microseconds,
        row_bytes: readout.row_bytes,
    }
}

fn settings_statistics(
    readout: RendererSettingsReadout,
    streamed: bool,
) -> ProductHostRendererSettings {
    let values =
        |settings: &render_model::RendererSettingsDescriptor| ProductHostRendererSettingValues {
            shadows: settings.shadows,
            backdrop_shadows: settings.backdrop_shadows,
            shadow_budget: settings.shadow_budget,
            ambient_occlusion: match settings.ambient_occlusion.mode {
                render_model::AmbientOcclusionMode::Disabled => "disabled",
                render_model::AmbientOcclusionMode::ScreenSpace => "screenSpace",
                render_model::AmbientOcclusionMode::DistanceField => "distanceField",
                render_model::AmbientOcclusionMode::RayTraced => "rayTraced",
            }
            .to_owned(),
            ambient_occlusion_strength: settings.ambient_occlusion.strength,
            ambient_occlusion_radius: settings.ambient_occlusion.radius,
            antialiasing: settings.antialiasing.name().to_owned(),
            render_scale: settings.render_scale,
            vsync: settings.vsync,
            window_mode: settings.window_mode.name().to_owned(),
            clustered_lighting: settings.clustered_lighting,
            gpu_culling: settings.gpu_culling,
            occlusion_culling: settings.occlusion_culling,
            volumetric_fog: match settings.volumetric_fog {
                render_model::VolumetricFogQuality::Off => "off",
                render_model::VolumetricFogQuality::Low => "low",
                render_model::VolumetricFogQuality::High => "high",
            }
            .to_owned(),
            volumetric_clouds: match settings.volumetric_clouds {
                render_model::VolumetricCloudsQuality::Off => "off",
                render_model::VolumetricCloudsQuality::Low => "low",
                render_model::VolumetricCloudsQuality::High => "high",
            }
            .to_owned(),
            screen_reflections: match settings.screen_reflections {
                render_model::ScreenReflectionsQuality::Off => "off",
                render_model::ScreenReflectionsQuality::Low => "low",
                render_model::ScreenReflectionsQuality::High => "high",
            }
            .to_owned(),
            ray_traced_shadows: settings.ray_traced_shadows,
            global_illumination: match settings.global_illumination {
                render_model::GlobalIllumination::Off => "off",
                render_model::GlobalIllumination::RayTraced => "rayTraced",
            }
            .to_owned(),
        };
    let reason = |refusal: SettingRefusal| match refusal {
        SettingRefusal::NoComputeShaders => "the adapter has no compute shaders",
        SettingRefusal::NoIndirectDraws => {
            "the adapter cannot draw from GPU-written indirect arguments"
        }
        SettingRefusal::UnsupportedSampleCount => "the adapter cannot multisample at that count",
        SettingRefusal::VsyncOnly => "the display presents only in step with its refresh",
        SettingRefusal::SoftwareAdapter => "a software adapter draws without it",
        SettingRefusal::TooFewTextureBindings => {
            "the adapter binds too few textures per shader stage"
        }
        SettingRefusal::NotBuilt => "this build of the Engine does not have it",
        SettingRefusal::UnsupportedAdapter => "the adapter cannot run it",
        SettingRefusal::InitializationFailed => "it failed to start on this device",
        SettingRefusal::NoRayQueries if readout.ray_queries_after_restart => {
            "the device was made without ray queries: it draws after a restart"
        }
        SettingRefusal::NoRayQueries => "the adapter has no ray queries",
        SettingRefusal::NeedsDlss => "it draws only under DLSS antialiasing",
    };
    let mut effective = readout.effective;
    let mut refused = std::collections::BTreeMap::new();
    for (setting, refusal) in [
        ("ambientOcclusion", readout.ambient_occlusion),
        ("antialiasing", readout.antialiasing),
        ("vsync", readout.vsync),
        ("clusteredLighting", readout.clustered_lighting),
        ("gpuCulling", readout.gpu_culling),
        ("occlusionCulling", readout.occlusion_culling),
        ("volumetricFog", readout.volumetric_fog),
        ("volumetricClouds", readout.volumetric_clouds),
        ("screenReflections", readout.screen_reflections),
        ("rayTracedShadows", readout.ray_traced_shadows),
        ("globalIllumination", readout.global_illumination),
        ("anisotropicFiltering", readout.anisotropic_filtering),
    ] {
        if let Some(refusal) = refusal {
            refused.insert(setting.to_owned(), reason(refusal).to_owned());
        }
    }
    if streamed && readout.requested.vsync {
        effective.vsync = false;
        refused.insert(
            "vsync".to_owned(),
            "streamed output has no display to synchronise with".to_owned(),
        );
    }
    if streamed {
        refused.insert(
            "windowMode".to_owned(),
            "streamed output has no window".to_owned(),
        );
    }
    ProductHostRendererSettings {
        requested: values(&readout.requested),
        effective: values(&effective),
        refused,
    }
}

fn gpu_statistics(readout: GpuReadout) -> ProductHostGpuStatistics {
    let ambient_occlusion = readout.ambient_occlusion;
    ProductHostGpuStatistics {
        device_lost: readout.device_lost,
        timestamps: readout.timestamps,
        limits: ProductHostComputeLimits {
            workgroup_size: readout.limits.workgroup_size,
            invocations_per_workgroup: readout.limits.invocations_per_workgroup,
            workgroups_per_dimension: readout.limits.workgroups_per_dimension,
            workgroup_storage_bytes: readout.limits.workgroup_storage_bytes,
            storage_buffer_binding_bytes: readout.limits.storage_buffer_binding_bytes,
        },
        passes: readout
            .passes
            .into_iter()
            .map(|pass| ProductHostGpuPass {
                pass: pass.pass.to_owned(),
                timed_frames: pass.timed_frames,
                median_gpu_ms: pass.median_gpu_ms,
                within: pass.within.map(str::to_owned),
            })
            .collect(),
        ambient_occlusion: ProductHostAmbientOcclusionStatistics {
            path: match ambient_occlusion.path {
                AmbientOcclusionPath::Off => ProductHostAmbientOcclusionPath::Off,
                AmbientOcclusionPath::Compute => ProductHostAmbientOcclusionPath::Compute,
                AmbientOcclusionPath::Raster => ProductHostAmbientOcclusionPath::Raster,
                AmbientOcclusionPath::DistanceField => {
                    ProductHostAmbientOcclusionPath::DistanceField
                }
                AmbientOcclusionPath::RayTraced => ProductHostAmbientOcclusionPath::RayTraced,
            },
            compute_refused: ambient_occlusion.compute_refused,
            workgroups: ambient_occlusion.workgroups,
            texture: ambient_occlusion.texture,
        },
        distance_fields: ProductHostDistanceFieldStatistics {
            refused: readout.distance_fields.refused,
            resident_fields: readout.distance_fields.resident_fields,
            atlas_bricks: readout.distance_fields.atlas_bricks,
            atlas_bytes: readout.distance_fields.atlas_bytes,
            lookup_entries: readout.distance_fields.lookup_entries,
        },
        light_clusters: ProductHostLightClusterStatistics {
            enabled: readout.light_clusters.enabled,
            refused: readout.light_clusters.refused,
            fallback: readout.light_clusters.fallback,
            grid: readout.light_clusters.grid,
            cluster_capacity: readout.light_clusters.cluster_stride - 1,
            binned_lights: readout.light_clusters.binned_lights,
            global_lights: readout.light_clusters.global_lights,
            overflowed_clusters: readout.light_clusters.overflowed_clusters,
        },
        gpu_culling: ProductHostGpuCullingStatistics {
            enabled: readout.gpu_culling.enabled,
            refused: readout.gpu_culling.refused,
            candidates: readout.gpu_culling.candidates,
            batches: readout.gpu_culling.batches,
            visible: readout.gpu_culling.visible,
            occlusion: readout.gpu_culling.occlusion,
            occluded: readout.gpu_culling.occluded,
            occluders: readout.gpu_culling.occluders,
            multi_draws: readout.gpu_culling.multi_draws,
        },
        scatter_selection: ProductHostScatterSelectionStatistics {
            enabled: readout.scatter_selection.enabled,
            refused: readout.scatter_selection.refused,
            runs: readout.scatter_selection.runs,
            parts: readout.scatter_selection.parts,
            draws: readout.scatter_selection.draws,
            commands: readout.scatter_selection.commands,
            pool_bytes: readout.scatter_selection.pool_bytes,
            copies: readout.scatter_selection.copies,
            tested: readout.scatter_selection.tested,
            drawn: readout.scatter_selection.drawn,
            shadow: readout.scatter_selection.shadow,
            thinned: readout.scatter_selection.thinned,
            outside: readout.scatter_selection.outside,
            occluded: readout.scatter_selection.occluded,
            levels: readout.scatter_selection.levels,
            over_limit: readout.scatter_selection.over_limit,
        },
        occlusion: ProductHostOcclusionStatistics {
            enabled: readout.occlusion.enabled,
            parts: readout.occlusion.parts,
            refused: readout.occlusion.refused,
            size: readout.occlusion.size,
            levels: readout.occlusion.levels,
            samples: readout.occlusion.samples,
        },
        impostors: ProductHostImpostorStatistics {
            impostors: readout.impostors.impostors,
            bytes: readout.impostors.bytes,
            bake_ms: readout.impostors.bake_ms,
        },
        indirect_light: ProductHostIndirectLightStatistics {
            enabled: readout.indirect_light.enabled,
            dims: readout.indirect_light.dims,
            probes: readout.indirect_light.probes,
            invalid: readout.indirect_light.invalid,
            triangles: readout.indirect_light.triangles,
            bake_ms: readout.indirect_light.bake_ms,
            bakes: readout.indirect_light.bakes,
            pending: readout.indirect_light.pending,
            bytes: readout.indirect_light.bytes,
            bricks: readout.indirect_light.bricks,
            bricks_pending: readout.indirect_light.bricks_pending,
            brick_ms: readout.indirect_light.brick_ms,
            brick_ms_max: readout.indirect_light.brick_ms_max,
            upload_bytes: readout.indirect_light.upload_bytes,
            last_batch_bricks: readout.indirect_light.last_batch_bricks,
        },
        decals: ProductHostDecalStatistics {
            refused: readout.decals.refused,
            decals: readout.decals.decals,
            entries: readout.decals.entries,
            busiest_bucket: readout.decals.busiest_bucket,
            bytes: readout.decals.bytes,
            upload_bytes: readout.decals.upload_bytes,
            build_micros: readout.decals.build_micros,
            normals: readout.decals.normals,
            emissive: readout.decals.emissive,
            emission: readout.decals.emission,
        },
        parts_rig_grid: ProductHostPartsRigGridStatistics {
            drawn: readout.parts_rig_grid.drawn,
            smooth: readout.parts_rig_grid.smooth,
        },
        puppets: ProductHostPuppetStatistics {
            textures: readout
                .puppets
                .textures
                .iter()
                .map(|(id, width, height)| ProductHostPuppetTexture {
                    id: id.clone(),
                    width: *width,
                    height: *height,
                })
                .collect(),
            texels: readout.puppets.texels,
            drawn: readout.puppets.drawn,
            draw_micros: (readout.puppets.draw_ms * 1e3).round() as u64,
        },
        water: ProductHostWaterStatistics {
            refused: readout.water.refused,
        },
        upscale: ProductHostUpscaleStatistics {
            method: readout
                .upscale
                .method
                .map(|method| method.name().to_owned()),
            render: readout.upscale.resolution.render.into(),
            output: readout.upscale.resolution.output.into(),
            dlss_refused: readout.dlss.map(|refused| refused.detail),
        },
        wetness: readout.wetness.map(|wetness| ProductHostWetnessStatistics {
            wetness: wetness.wetness,
            puddles: wetness.puddles,
            frozen: wetness.frozen,
        }),
        snow: readout.snow.map(|snow| ProductHostSnowStatistics {
            amount: snow.amount,
            color: snow.color,
            texels_per_metre: snow.texels_per_metre,
        }),
    }
}

fn skipped_op_counts(
    skipped: std::collections::BTreeMap<&'static str, u64>,
) -> std::collections::BTreeMap<String, u64> {
    skipped
        .into_iter()
        .map(|(op, count)| (op.to_owned(), count))
        .collect()
}

/// The camera pose of the lowest-ordered primary view.
fn primary_camera_pose(composition: &RendererViewComposition) -> Option<RendererCameraPose> {
    let view = composition
        .views
        .iter()
        .filter(|view| matches!(view.target, RendererViewTarget::Primary))
        .min_by(|left, right| left.order.cmp(&right.order).then(left.id.cmp(&right.id)))?;
    composition
        .cameras
        .iter()
        .find(|camera| camera.id == view.camera_id)
        .map(|camera| camera.pose)
}

/// One realized ghost plate as the Engine's realization fact. The limitation
/// profile follows the plate's capture bank: a single capture view with one
/// sector, otherwise a directional capture bank. The plate is built from
/// its own descriptor's captured source, so the source always matches. A plate
/// whose capture failed is not realized and has no fact. The whole CPU build
/// (the plate's isolated renderer and every sector's capture) is its capture
/// submission time. Its meshes and materials are the frozen source's parts and
/// materials; it borrows no textures.
fn ghost_plate_fact(plate: &render_wgpu::GhostPlateReadout) -> GhostPlateRealizationFact {
    GhostPlateRealizationFact {
        handle: plate.handle.raw(),
        source_matches: true,
        current_sector: plate.current_sector,
        local_angular_offset_degrees: Some(plate.local_azimuth_degrees),
        limitation_mask: if plate.sector_count == 1 {
            NativeGhostPlateLimitationMask::SingleCaptureViewProfile
        } else {
            NativeGhostPlateLimitationMask::DirectionalCaptureBankProfile
        },
        preparation_cpu_milliseconds: None,
        capture_cpu_submission_milliseconds: Some(plate.capture_milliseconds),
        retained_sector_count: plate.sector_count,
        retained_mesh_count: plate.parts,
        retained_material_count: plate.materials,
        retained_borrowed_texture_count: 0,
    }
}

/// The submitted cameras: each composition camera with the pose and basis it
/// drew from in this frame (motion sampled, or the observer's where the
/// observer replaced it in primary views). `observer` marks the latter, and
/// `offscreenPose` keeps the sampled pose its offscreen views still drew.
/// The authored descriptors stay in `sourceCameras`.
fn drawn_cameras(
    descriptors: &[render_host_contracts::RendererCompositionCamera],
    drawn: &[render_wgpu::DrawnCamera],
) -> Vec<Value> {
    descriptors
        .iter()
        .enumerate()
        .map(|(index, descriptor)| {
            let mut camera = json!(descriptor);
            if let (Some(drawn), Value::Object(fields)) = (drawn.get(index), &mut camera) {
                fields.insert("pose".to_owned(), json!(drawn.pose));
                fields.insert("basis".to_owned(), json!(drawn.basis));
                fields.insert("observer".to_owned(), json!(drawn.observer));
                if let Some((pose, basis)) = &drawn.offscreen {
                    fields.insert("offscreenPose".to_owned(), json!(pose));
                    fields.insert("offscreenBasis".to_owned(), json!(basis));
                }
            }
            camera
        })
        .collect()
}

fn shadow_statistics(driver: &SceneDriver) -> ProductHostShadowStatistics {
    let report = driver.shadow_report();
    ProductHostShadowStatistics {
        layers: report.layers,
        pages: report.pages,
        budget: report.budget,
        casting_lights: report.casting,
        skipped_lights: report.skipped,
        rendered_layers: report.rendered_layers,
        rendered_casters: report.rendered_casters,
        atlas_bytes: report.atlas_bytes,
        static_cache_bytes: report.static_cache_bytes,
    }
}

/// A set's landmark measures as the services hold them.
fn landmark_report(
    set: render_wgpu::LandmarkSetReadout,
) -> csharp_engine_services::LandmarkSetReport {
    csharp_engine_services::LandmarkSetReport {
        name: set.name,
        revision: set.revision,
        pairs: set
            .pairs
            .into_iter()
            .map(|pair| csharp_engine_services::LandmarkPairReport {
                name: pair.name,
                tolerance: pair.tolerance,
                aim: pair.aim,
                angle_tolerance: pair.angle_tolerance,
                drawn: pair
                    .drawn
                    .map(|drawn| csharp_engine_services::LandmarkPairDrawn {
                        distance: drawn.distance,
                        angle: drawn.angle,
                        within: drawn.within,
                        from: drawn.from,
                        to: drawn.to,
                        offset: drawn.offset,
                    }),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_host_contracts::{
        RendererCameraBasis, RendererCameraPose, RendererCameraProjection,
        RendererCompositionCamera, RendererCompositionView, RendererViewComposition,
        RendererViewTarget, RendererViewport,
    };

    /// Collision wires follow the observer (#10288): what follows it runs
    /// once the new observer is set, and the command's frame draws after
    /// it, even held and drawing on demand, where nothing else would draw.
    #[test]
    fn an_observer_command_draws_its_frame_after_what_follows_the_observer() {
        let frames = FrameOutput::start(
            RenderOutput::Stream,
            RendererOptions::default(),
            None,
            false,
        )
        .expect("a headless frame output starts");
        frames.driver().set_simulation(true, 1);
        frames
            .execute_inspection("engine.renderer.drawing on-demand", || {})
            .unwrap();
        let streamer = &frames.stream.as_ref().expect("a stream").0;
        let seen = std::cell::Cell::new(None);
        let answer = frames
            .execute_inspection("engine.renderer.camera 40 2 0 -90 0", || {
                seen.set(Some((
                    frames
                        .driver()
                        .view_state()
                        .observer
                        .map(|pose| pose.position),
                    streamer.inspection().last_drawn.map(|frame| frame.sequence),
                )))
            })
            .unwrap();
        let (observer, drawn_before) = seen.get().expect("the observer was followed");
        assert_eq!(
            observer,
            Some([40.0, 2.0, 0.0]),
            "the new observer is set first"
        );
        let drawn = answer.frame.expect("the command draws a frame").sequence;
        assert!(
            drawn_before.is_none_or(|before| drawn > before),
            "the frame draws after: {drawn_before:?} then {drawn}"
        );
        assert!(answer.held && answer.observer);
    }

    #[test]
    fn a_drawn_ghost_plate_reports_its_sector_and_bank_profile() {
        let readout = |sector_count: u32| render_wgpu::GhostPlateReadout {
            handle: render_presentation::GhostPlateHandle::new(7),
            source: render_model::RenderHandle::new(41),
            sector_count,
            current_sector: sector_count - 1,
            local_azimuth_degrees: 271.5,
            capture_milliseconds: 3.25,
            parts: 2,
            materials: 1,
        };
        let fact = ghost_plate_fact(&readout(4));
        assert_eq!(fact.handle, 7);
        assert!(fact.source_matches);
        assert_eq!(fact.current_sector, 3, "the sector the last view drew");
        assert_eq!(fact.local_angular_offset_degrees, Some(271.5));
        assert_eq!(
            fact.limitation_mask,
            NativeGhostPlateLimitationMask::DirectionalCaptureBankProfile
        );
        assert_eq!(fact.preparation_cpu_milliseconds, None);
        assert_eq!(fact.capture_cpu_submission_milliseconds, Some(3.25));
        assert_eq!(
            (
                fact.retained_sector_count,
                fact.retained_mesh_count,
                fact.retained_material_count,
                fact.retained_borrowed_texture_count
            ),
            (4, 2, 1, 0)
        );
        assert_eq!(
            ghost_plate_fact(&readout(1)).limitation_mask,
            NativeGhostPlateLimitationMask::SingleCaptureViewProfile
        );
    }

    #[test]
    fn submitted_cameras_carry_the_drawn_pose_and_keep_the_offscreen_one() {
        let pose = |x: f64, yaw: f64| RendererCameraPose {
            position: [x, 1.0, 2.0],
            pitch_degrees: 0.0,
            yaw_degrees: yaw,
        };
        let basis = RendererCameraBasis {
            forward: [0.0, 0.0, -1.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
        };
        let descriptor = RendererCompositionCamera {
            id: "player".to_owned(),
            pose: pose(0.0, 0.0),
            basis: None,
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: 60.0,
                near: 0.1,
                far: 100.0,
            },
            motion: None,
            viewmodel_fov_y_degrees: 0.0,
        };
        let drawn = render_wgpu::DrawnCamera {
            pose: pose(5.0, 30.0),
            basis,
            observer: true,
            offscreen: Some((pose(0.5, 0.0), basis)),
        };
        let cameras = drawn_cameras(std::slice::from_ref(&descriptor), &[drawn]);
        let camera = &cameras[0];
        assert_eq!(camera["id"], "player");
        assert_eq!(camera["pose"]["position"], json!([5.0, 1.0, 2.0]));
        assert_eq!(camera["pose"]["yawDegrees"], 30.0);
        assert_eq!(camera["observer"], true);
        assert_eq!(camera["offscreenPose"]["position"], json!([0.5, 1.0, 2.0]));
        assert_eq!(camera["projection"], json!(descriptor.projection));
        // A frame drawn before any camera report keeps the descriptor.
        let unreported = drawn_cameras(std::slice::from_ref(&descriptor), &[]);
        assert_eq!(unreported[0], json!(descriptor));
    }

    #[test]
    fn the_reported_camera_is_the_primary_views_not_the_first_listed() {
        let camera = |id: &str, x: f64| RendererCompositionCamera {
            id: id.to_owned(),
            pose: RendererCameraPose {
                position: [x, 1.0, 0.0],
                yaw_degrees: 0.0,
                pitch_degrees: 0.0,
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
        let whole = RendererViewport {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        let view = |id: &str, camera_id: &str, target: RendererViewTarget, order: u64| {
            RendererCompositionView {
                id: id.to_owned(),
                camera_id: camera_id.to_owned(),
                target,
                viewport: whole,
                order,
                viewport_anchor: None,
            }
        };
        // A minimap camera listed first, drawn offscreen and earlier.
        let mut composition = RendererViewComposition {
            cameras: vec![camera("minimap", 9.0), camera("player", 2.0)],
            targets: Vec::new(),
            views: vec![
                view(
                    "map",
                    "minimap",
                    RendererViewTarget::Offscreen {
                        target_id: "map".to_owned(),
                        target_revision: 1,
                    },
                    0,
                ),
                view("main", "player", RendererViewTarget::Primary, 1),
            ],
            presentations: Vec::new(),
        };
        let pose = primary_camera_pose(&composition).expect("a primary view");
        assert_eq!(pose.position, [2.0, 1.0, 0.0]);
        // No primary view: no pose to report or move from.
        composition.views.remove(1);
        assert!(primary_camera_pose(&composition).is_none());
    }
}
