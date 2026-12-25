//! What the worker's script calls: start a renderer on its canvas for a
//! product's calls or open a snapshot there, draw a frame, read the
//! renderer's readouts.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use render_wgpu::{
    AnimationFact, DeviceNews, Gpu, RendererOptions, RendererSettingsReadout, ResourceSource,
    SceneDriver, WindowSurface,
};
use rusty_web_wire::{self as wire, Message};
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use crate::finished::Finished;
use crate::snapshot::{Resources, Snapshot};

#[wasm_bindgen]
extern "C" {
    /// A resource's bytes by identity from the product module, as the call
    /// whose resources are held under `held` left them.
    #[wasm_bindgen(js_namespace = rustyHost, js_name = resource)]
    fn host_resource(held: u32, identity: &str) -> Option<Vec<u8>>;

    /// The call whose resources are held under `held` has been applied.
    #[wasm_bindgen(js_namespace = rustyHost, js_name = release)]
    fn host_release(held: u32);
}

/// The calls that wait to be applied, and the bodies read from the product
/// module for them, by identity. A body crosses from the product module's
/// memory once however many waiting calls name it (a product's first call
/// and the baseline that follows it at start name the same ones), and is
/// let go with the last of them.
#[derive(Default)]
struct Waiting {
    calls: usize,
    bodies: HashMap<String, Arc<[u8]>>,
}

thread_local! {
    static WAITING: RefCell<Waiting> = RefCell::default();
    /// The promises `Scene::finished` gave that the GPU has yet to answer,
    /// each by its number, and the last number given.
    static FINISHING: RefCell<(u32, HashMap<u32, js_sys::Function>)> = RefCell::default();
}

/// A call's resources in the product module, read when the scene applies
/// the call and released when it has.
struct Held {
    /// The product module's number for the call's resources.
    set: u32,
    /// The bodies this call read, which it lends to the renderer.
    read: OnceLock<Box<Read>>,
}

/// One body a call read, and the next.
struct Read {
    identity: String,
    body: Arc<[u8]>,
    next: OnceLock<Box<Read>>,
}

impl Held {
    fn new(set: u32) -> Self {
        WAITING.with_borrow_mut(|waiting| waiting.calls += 1);
        Self {
            set,
            read: OnceLock::new(),
        }
    }
}

impl ResourceSource for Held {
    fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
        let mut last = &self.read;
        while let Some(read) = last.get() {
            if read.identity == identity {
                return Some(Cow::Borrowed(&read.body));
            }
            last = &read.next;
        }
        let read = WAITING.with_borrow(|waiting| waiting.bodies.get(identity).cloned());
        let body = match read {
            Some(body) => body,
            None => {
                let body: Arc<[u8]> = host_resource(self.set, identity)?.into();
                WAITING.with_borrow_mut(|waiting| {
                    waiting
                        .bodies
                        .insert(identity.to_owned(), Arc::clone(&body));
                });
                body
            }
        };
        let read = last.get_or_init(|| {
            Box::new(Read {
                identity: identity.to_owned(),
                body,
                next: OnceLock::new(),
            })
        });
        Some(Cow::Borrowed(&read.body))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        host_release(self.set);
        WAITING.with_borrow_mut(|waiting| {
            waiting.calls -= 1;
            if waiting.calls == 0 {
                waiting.bodies.clear();
            }
        });
    }
}

fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// A scene on a canvas: a product's, or a snapshot's.
#[wasm_bindgen]
pub struct Scene {
    driver: Arc<SceneDriver>,
    surface: WindowSurface,
    /// The device `surface` is on.
    on: Gpu,
    /// The canvas, to draw to on another device after a loss. A snapshot's
    /// scene has none: no product hands it over again.
    canvas: Option<web_sys::OffscreenCanvas>,
    opened: Value,
    /// The settings and preparation the product module was last told.
    reported: (Option<RendererSettingsReadout>, Option<wire::Preparation>),
    /// The preparation it is told: what the newest finished draw left.
    finished: Finished,
}

#[wasm_bindgen]
impl Scene {
    /// Starts a renderer on `canvas`, at the canvas's size, for the calls a
    /// product module commits, from the product manifest's renderer
    /// settings and the player's choices (`rusty_web_wire::Options`).
    pub async fn start(canvas: web_sys::OffscreenCanvas, options: &[u8]) -> Result<Scene, JsError> {
        console_error_panic_hook::set_once();
        crate::bake::install();
        let options: wire::Options = wire::decode(options).map_err(|error| JsError::new(&error))?;
        let renderer = RendererOptions {
            default_world_lights: options.default_world_lights,
            default_viewmodel_lights: options.default_viewmodel_lights,
            settings: options.settings,
            ..RendererOptions::default()
        };
        let (width, height) = (canvas.width(), canvas.height());
        let started = now_ms();
        let (gpu, surface) = Gpu::for_canvas(canvas.clone(), width, height)
            .await
            .map_err(|error| JsError::new(&error.to_string()))?;
        let device = now_ms();
        let on = gpu.clone();
        let driver = SceneDriver::new(gpu, renderer);
        driver.set_display(&surface);
        if !options.player.is_empty() {
            driver.set_player_settings(options.player);
        }
        Ok(Scene {
            driver,
            surface,
            on,
            canvas: Some(canvas),
            opened: json!({
                "width": width,
                "height": height,
                "deviceMs": device - started,
                "rendererMs": now_ms() - device,
            }),
            reported: (None, None),
            finished: Finished::default(),
        })
    }

    /// Takes one message from the product module (`rusty_web_wire`): a
    /// committed call, a baseline, a change of simulation, the page's
    /// anchors or the player's video options. The scene applies a call at
    /// its next frame, as on a desktop.
    pub fn message(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        match wire::decode(bytes).map_err(|error| JsError::new(&error))? {
            Message::Call(call, held) => self.driver.apply(call, Held::new(held)),
            Message::Rebaseline(call, held) => self.driver.rebaseline(call, Held::new(held)),
            Message::Simulation { held, step } => self.driver.set_simulation(held, step),
            Message::ViewportAnchors(anchors) => self.driver.set_viewport_anchors(anchors),
            Message::PlayerSettings(player) => self.driver.set_player_settings(player),
        }
        Ok(())
    }

    /// A promise that resolves when the messages taken so far are applied
    /// and what they asked to prepare is prepared and taken in, so the next
    /// `draw` shows their new objects: a browser compiles a new object's
    /// pipelines off its queue, and the object draws nothing until they
    /// are in. One at a time (`SceneDriver::settle_prepared_later`).
    pub fn prepared(&self) -> js_sys::Promise {
        let driver = Arc::clone(&self.driver);
        wasm_bindgen_futures::future_to_promise(async move {
            driver.settle_prepared_later().await;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Follows the page to a new size in device pixels: the surface gives
    /// the canvas that size when it next configures.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.surface.resize(&self.driver.gpu(), width, height);
    }

    /// What the renderer observed since the last report, for the product
    /// module (`rusty_web_wire::Report`); empty when nothing changed.
    /// Deferred preparation is as the newest draw the GPU has finished left
    /// it (`finished.rs`), so a batch is complete when its pipelines are
    /// compiled, not when they were asked for.
    pub fn report(&mut self) -> Vec<u8> {
        let settings = self.driver.settings_readout();
        let preparation = self.finished.readout();
        let report = wire::Report {
            settings: (self.reported.0 != Some(settings)).then_some(settings),
            preparation: preparation.filter(|told| self.reported.1 != Some(*told)),
            mesh_inspections: self
                .driver
                .take_animation_facts()
                .into_iter()
                .map(|fact| match fact {
                    AnimationFact::MeshInspection {
                        object_id,
                        generation,
                        request,
                        bounds,
                    } => wire::MeshInspection {
                        object_id,
                        generation,
                        request,
                        bounds,
                    },
                })
                .collect(),
            device_replaced: match self.driver.take_news() {
                Some(DeviceNews::Another(why)) => Some(why),
                // `draw` says so, and the page's loop ends.
                Some(DeviceNews::Gone(_)) | None => None,
            },
        };
        self.reported = (Some(settings), preparation.or(self.reported.1));
        if report.is_empty() {
            Vec::new()
        } else {
            wire::encode(&report)
        }
    }

    /// Opens `snapshot` (a `.rscene` file's bytes) on `canvas`, at the
    /// canvas's size. `choices` is a JSON object of renderer setting
    /// choices over the snapshot's own, as `rusty-scene-render --set` takes
    /// them; `{}` draws it as written.
    pub async fn open(
        canvas: web_sys::OffscreenCanvas,
        snapshot: Vec<u8>,
        choices: String,
    ) -> Result<Scene, JsError> {
        console_error_panic_hook::set_once();
        crate::bake::install();
        let (width, height) = (canvas.width(), canvas.height());
        let started = now_ms();
        let snapshot = Arc::new(Snapshot::open(snapshot).map_err(|error| JsError::new(&error))?);
        let parsed = now_ms();
        let (gpu, surface) = Gpu::for_canvas(canvas, width, height)
            .await
            .map_err(|error| JsError::new(&error.to_string()))?;
        let device = now_ms();
        let options: RendererOptions = snapshot.metadata.options.into();
        let mut player = snapshot.metadata.player_settings;
        let choices: serde_json::Map<String, Value> =
            serde_json::from_str(&choices).map_err(|error| JsError::new(&error.to_string()))?;
        for (id, value) in &choices {
            player
                .choose(id, value)
                .map_err(|error| JsError::new(&error))?;
        }
        let on = gpu.clone();
        let driver = SceneDriver::new(gpu, options);
        if !player.is_empty() {
            driver.set_player_settings(player);
        }
        let made = now_ms();
        driver.rebaseline(snapshot.scene.clone(), Resources(snapshot.clone()));
        driver.seed_fog_field(snapshot.fog_field());
        // A snapshot's deferred textures and meshes were drawn when it was
        // written: the frames wait for them.
        driver.settle_prepared_later().await;
        let applied = now_ms();
        Ok(Scene {
            driver,
            surface,
            on,
            canvas: None,
            opened: json!({
                "width": width,
                "height": height,
                "snapshotBytes": snapshot.byte_length(),
                "resources": snapshot.resource_count(),
                "changes": snapshot.scene.changes.len(),
                "parseMs": parsed - started,
                "deviceMs": device - parsed,
                "rendererMs": made - device,
                "applyMs": applied - made,
            }),
            reported: (None, None),
            finished: Finished::default(),
        })
    }

    /// What opening took, as JSON.
    pub fn opened(&self) -> String {
        self.opened.to_string()
    }

    /// Draws one frame to the canvas. Returns what it drew, as JSON, with
    /// what applying the waiting calls took (`applyMs`) apart from drawing
    /// the frame (`renderMs`). The browser takes the canvas when the
    /// worker's task ends and shows it when its GPU process has done the
    /// frame's work (`finished`).
    ///
    /// A lost device is replaced (`SceneDriver::device`): draws are skipped
    /// until another is there and has the scene. The one that finds it
    /// answers `replaced` and draws nothing either: its caller names the
    /// canvas to go on with (`drawOn`) and waits for the scene's pipelines
    /// (`prepared`). Answers `gone` once none will come, in words for the
    /// player: nothing draws after that.
    pub fn draw(&mut self) -> Result<String, JsError> {
        if self.canvas.is_none() {
            self.on.refuse_lost().map_err(|why| JsError::new(&why))?;
            return self.draw_frame();
        }
        match self.driver.device() {
            Ok(Some(gpu)) if gpu.is_same(&self.on) => self.draw_frame(),
            Ok(Some(_)) => Ok(json!({ "skipped": "Replaced", "replaced": true }).to_string()),
            Ok(None) => {
                // The game goes on: what it hands over is let go.
                self.driver.advance_undrawn();
                Ok(json!({ "skipped": "Lost" }).to_string())
            }
            // The console has the reason.
            Err(_) => Ok(json!({
                "skipped": "Gone",
                "gone": "The graphics card stopped and did not come back. \
                         Load the page again to go on playing; if that does \
                         not help, close the browser and open it again.",
            })
            .to_string()),
        }
    }

    /// Goes on, on the device that took a lost one's place, on `canvas`,
    /// else on the one before.
    #[wasm_bindgen(js_name = drawOn)]
    pub fn draw_on(&mut self, canvas: Option<web_sys::OffscreenCanvas>) -> Result<(), JsError> {
        let Some(canvas) = canvas.or(self.canvas.take()) else {
            return Ok(());
        };
        let (gpu, (width, height)) = (self.driver.gpu(), self.surface.size());
        self.surface = WindowSurface::for_canvas(&gpu, canvas.clone(), width, height)
            .map_err(|error| JsError::new(&error.to_string()))?;
        (self.on, self.canvas) = (gpu, Some(canvas));
        Ok(())
    }

    fn draw_frame(&mut self) -> Result<String, JsError> {
        let began = web_time::Instant::now();
        let frame = match self.surface.acquire(&self.driver.gpu()) {
            Ok(frame) => frame,
            Err(skip) => return Ok(json!({ "skipped": format!("{skip:?}") }).to_string()),
        };
        let acquired = web_time::Instant::now();
        let surface = &mut self.surface;
        // The driver applies the calls that wait before it hands over the
        // renderer for the frame.
        let mut applied = acquired;
        let (stats, shown) = self.driver.draw(|renderer, now| {
            applied = web_time::Instant::now();
            renderer.render_view_composition_to_frame(surface, &frame, now)
        });
        let rendered = web_time::Instant::now();
        self.surface.present(&self.driver.gpu(), frame);
        // What the calls this draw applied left of deferred preparation is
        // true of the GPU once it has finished this draw's work.
        let told = self.finished.drawn_by(&self.driver);
        self.driver.gpu().on_submitted_work_done(told);
        let milliseconds = |from: web_time::Instant, to: web_time::Instant| {
            to.duration_since(from).as_secs_f64() * 1_000.0
        };
        Ok(json!({
            "acquireMs": milliseconds(began, acquired),
            "applyMs": milliseconds(acquired, applied),
            "renderMs": milliseconds(applied, rendered),
            "presentMs": milliseconds(rendered, web_time::Instant::now()),
            "step": shown.step,
            "held": shown.held,
            "presentationSeconds": shown.presentation_seconds,
            "draws": stats.draws,
            "drawCalls": stats.draw_calls,
            "instances": stats.instances,
            "lights": stats.lights,
            "shadowDraws": stats.shadow_draws,
            "pipelinesCreated": stats.pipelines_created,
            "pipelineBinds": stats.pipeline_binds,
            "partsUploaded": stats.parts_uploaded,
        })
        .to_string())
    }

    /// A promise that resolves when the GPU has finished the frames drawn
    /// so far. A draw returns before the browser has compiled the
    /// pipelines its frame needs: a first frame, or one that first uses a
    /// shader, is shown only then, and a frame submitted behind that work
    /// blocks in its draw. A lost device resolves it too, and the next
    /// `draw` says so.
    pub fn finished(&self) -> js_sys::Promise {
        let gpu = self.driver.gpu();
        js_sys::Promise::new(&mut |resolve, _| {
            let number = FINISHING.with(|finishing| {
                let mut finishing = finishing.borrow_mut();
                finishing.0 = finishing.0.wrapping_add(1);
                let number = finishing.0;
                finishing.1.insert(number, resolve);
                number
            });
            gpu.on_submitted_work_done(move || {
                let resolve = FINISHING.with(|finishing| finishing.borrow_mut().1.remove(&number));
                if let Some(resolve) = resolve {
                    let _ = resolve.call0(&JsValue::UNDEFINED);
                }
            });
        })
    }

    /// The renderer's readouts, as JSON: the adapter, each setting the
    /// device refused, the timed passes, deferred preparation and the ops
    /// the renderer skipped.
    pub fn readout(&self) -> String {
        let gpu = self.driver.gpu();
        let adapter = gpu.adapter_summary();
        let settings = self.driver.settings_readout();
        let readout = self.driver.gpu_readout();
        let preparation = self.driver.preparation_readout();
        let (skipped, last_skip) = self.driver.skipped_ops();
        let refused: serde_json::Map<String, Value> = [
            ("ambientOcclusion", settings.ambient_occlusion),
            ("antialiasing", settings.antialiasing),
            ("vsync", settings.vsync),
            ("clusteredLighting", settings.clustered_lighting),
            ("gpuCulling", settings.gpu_culling),
            ("occlusionCulling", settings.occlusion_culling),
            ("volumetricFog", settings.volumetric_fog),
            ("volumetricClouds", settings.volumetric_clouds),
            ("screenReflections", settings.screen_reflections),
            ("rayTracedShadows", settings.ray_traced_shadows),
            ("rayTracedDirectLight", settings.ray_traced_direct_light),
            ("rayTracedReflections", settings.ray_traced_reflections),
            ("globalIllumination", settings.global_illumination),
            ("anisotropicFiltering", settings.anisotropic_filtering),
        ]
        .into_iter()
        .filter_map(|(name, refusal)| Some((name.to_owned(), json!(format!("{:?}", refusal?)))))
        .chain(
            settings
                .fog_field_readback
                .map(|refusal| ("fogFieldReadback".to_owned(), json!(format!("{refusal:?}")))),
        )
        .collect();
        json!({
            "adapter": {
                "name": adapter.name,
                "backend": adapter.backend,
                "deviceType": adapter.device_type,
                "driver": adapter.driver,
            },
            "software": gpu.is_software(),
            "refused": refused,
            "requested": format!("{:?}", settings.requested),
            "effective": format!("{:?}", settings.effective),
            "timestamps": readout.timestamps,
            "passes": readout.passes.iter().map(|pass| json!({
                "pass": pass.pass,
                "timedFrames": pass.timed_frames,
                "medianGpuMs": pass.median_gpu_ms,
                "within": pass.within,
            })).collect::<Vec<_>>(),
            "upscale": format!("{:?}", readout.upscale),
            "splats": format!("{:?}", readout.splats),
            "occlusion": format!("{:?}", readout.occlusion),
            "gpuCulling": format!("{:?}", readout.gpu_culling),
            "lightClusters": format!("{:?}", readout.light_clusters),
            "indirectLight": format!("{:?}", readout.indirect_light),
            "ambientOcclusionReadout": format!("{:?}", readout.ambient_occlusion),
            "deviceLost": readout.device_lost,
            "preparation": {
                "completedBatch": preparation.completed_batch,
                "pending": preparation.pending,
                "installed": preparation.installed,
                "failed": preparation.failed,
            },
            "skippedOps": skipped.iter().map(|(op, count)| (op.to_string(), json!(count))).collect::<serde_json::Map<_, _>>(),
            "lastSkip": last_skip,
        })
        .to_string()
    }
}
