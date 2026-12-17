//! What the worker's script calls: start a renderer on its canvas for a
//! product's calls or open a snapshot there, draw a frame, read the
//! renderer's readouts.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use render_presentation::PresentationWorld;
use render_wgpu::{
    AnimationFact, CommittedCall, Gpu, RendererOptions, ResourceSource, SceneChange, SceneDriver,
    SceneState, SettingRefusal, WindowSurface,
};
use rusty_web_wire::{self as wire, Message};
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use crate::snapshot::{Resources, SceneSnapshotChange, Snapshot};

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

fn committed_call(call: wire::Call) -> CommittedCall {
    CommittedCall {
        changes: call
            .changes
            .into_iter()
            .map(|change| match change {
                wire::Change::Frame(frame) => SceneChange::Frame(frame),
                wire::Change::Presentation(frame) => SceneChange::Presentation(frame),
                wire::Change::ViewComposition(composition) => {
                    SceneChange::ViewComposition(composition)
                }
            })
            .collect(),
        resources: Box::new(Held::new(call.resources)),
        entities: call.entities.into_iter().collect(),
        state: SceneState {
            elapsed_seconds: call.state.elapsed_seconds,
            world_revision: call.state.world_revision,
            step: call.state.step,
            held: call.state.held,
            lead: call.state.lead.map(Into::into),
            preparation_batch: call.state.preparation_batch,
        },
    }
}

fn refusal(refusal: Option<SettingRefusal>) -> Option<wire::Refusal> {
    Some(match refusal? {
        SettingRefusal::NoComputeShaders => wire::Refusal::NoComputeShaders,
        SettingRefusal::NoIndirectDraws => wire::Refusal::NoIndirectDraws,
        SettingRefusal::UnsupportedSampleCount => wire::Refusal::UnsupportedSampleCount,
        SettingRefusal::VsyncOnly => wire::Refusal::VsyncOnly,
        SettingRefusal::SoftwareAdapter => wire::Refusal::SoftwareAdapter,
        SettingRefusal::TooFewTextureBindings => wire::Refusal::TooFewTextureBindings,
        SettingRefusal::NotBuilt => wire::Refusal::NotBuilt,
        SettingRefusal::UnsupportedAdapter => wire::Refusal::UnsupportedAdapter,
        SettingRefusal::InitializationFailed => wire::Refusal::InitializationFailed,
        SettingRefusal::NoRayQueries => wire::Refusal::NoRayQueries,
        SettingRefusal::NeedsDlss => wire::Refusal::NeedsDlss,
    })
}

fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// A scene on a canvas: a product's, or a snapshot's.
#[wasm_bindgen]
pub struct Scene {
    driver: Arc<SceneDriver>,
    surface: WindowSurface,
    opened: Value,
    /// The settings and preparation the product module was last told.
    reported: (Option<wire::Settings>, Option<wire::Preparation>),
}

#[wasm_bindgen]
impl Scene {
    /// Starts a renderer on `canvas`, at the canvas's size, for the calls a
    /// product module commits, from the product manifest's renderer
    /// settings (`rusty_web_wire::Options`).
    pub async fn start(canvas: web_sys::OffscreenCanvas, options: &[u8]) -> Result<Scene, JsError> {
        console_error_panic_hook::set_once();
        let options: wire::Options = wire::decode(options).map_err(|error| JsError::new(&error))?;
        let mut renderer = RendererOptions::default().with_settings(&options.settings);
        renderer.default_world_lights = options.default_world_lights;
        renderer.default_viewmodel_lights = options.default_viewmodel_lights;
        let (width, height) = (canvas.width(), canvas.height());
        let started = now_ms();
        let (gpu, surface) = Gpu::for_canvas(canvas, width, height)
            .await
            .map_err(|error| JsError::new(&error.to_string()))?;
        let device = now_ms();
        let driver = SceneDriver::new(gpu, renderer);
        Ok(Scene {
            driver,
            surface,
            opened: json!({
                "width": width,
                "height": height,
                "deviceMs": device - started,
                "rendererMs": now_ms() - device,
            }),
            reported: (None, None),
        })
    }

    /// Takes one message from the product module (`rusty_web_wire`): a
    /// committed call, a baseline, or a change of simulation. The scene
    /// applies it at its next frame, as on a desktop.
    pub fn message(&mut self, bytes: &[u8]) -> Result<(), JsError> {
        match wire::decode(bytes).map_err(|error| JsError::new(&error))? {
            Message::Call(call) => self.driver.apply(committed_call(call)),
            Message::Rebaseline(call) => self.driver.rebaseline(committed_call(call)),
            Message::Simulation { held, step } => self.driver.set_simulation(held, step),
            Message::ViewportAnchors(anchors) => self.driver.set_viewport_anchors(anchors),
        }
        Ok(())
    }

    /// Follows the page to a new size in device pixels: the surface gives
    /// the canvas that size when it next configures.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.surface.resize(self.driver.gpu(), width, height);
    }

    /// What the renderer observed since the last report, for the product
    /// module (`rusty_web_wire::Report`); empty when nothing changed.
    pub fn report(&mut self) -> Vec<u8> {
        let readout = self.driver.settings_readout();
        let settings = wire::Settings {
            requested: readout.requested,
            effective: readout.effective,
            ambient_occlusion: refusal(readout.ambient_occlusion),
            antialiasing: refusal(readout.antialiasing),
            vsync: refusal(readout.vsync),
            clustered_lighting: refusal(readout.clustered_lighting),
            gpu_culling: refusal(readout.gpu_culling),
            occlusion_culling: refusal(readout.occlusion_culling),
            volumetric_fog: refusal(readout.volumetric_fog),
            volumetric_clouds: refusal(readout.volumetric_clouds),
            screen_reflections: refusal(readout.screen_reflections),
            ray_traced_shadows: refusal(readout.ray_traced_shadows),
            global_illumination: refusal(readout.global_illumination),
        };
        let readout = self.driver.preparation_readout();
        let preparation = wire::Preparation {
            completed_batch: readout.completed_batch,
            pending: readout.pending,
            failed: readout.failed,
        };
        let report = wire::Report {
            settings: (self.reported.0 != Some(settings)).then_some(settings),
            preparation: (self.reported.1 != Some(preparation)).then_some(preparation),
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
        };
        self.reported = (Some(settings), Some(preparation));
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
        let (width, height) = (canvas.width(), canvas.height());
        let started = now_ms();
        let snapshot = Arc::new(Snapshot::open(snapshot).map_err(|error| JsError::new(&error))?);
        // Attached presentation follows entities through the retained
        // world, as the Engine's positions do live.
        let mut world = PresentationWorld::default();
        for change in &snapshot.changes {
            if let SceneSnapshotChange::Frame(frame) = change {
                world
                    .apply(frame.clone())
                    .map_err(|error| JsError::new(&format!("world frame: {error:?}")))?;
            }
        }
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
        let driver = SceneDriver::new(gpu, options);
        if !player.is_empty() {
            driver.set_player_settings(player);
        }
        let made = now_ms();
        driver.rebaseline(CommittedCall {
            changes: snapshot.scene_changes(),
            resources: Box::new(Resources(snapshot.clone())),
            entities: world.entity_world_positions(),
            state: snapshot.metadata.state.into(),
        });
        driver.seed_fog_field(snapshot.fog_field());
        // A snapshot's deferred textures and meshes were drawn when it was
        // written: the frames wait for them.
        driver.settle_prepared();
        let applied = now_ms();
        Ok(Scene {
            driver,
            surface,
            opened: json!({
                "width": width,
                "height": height,
                "snapshotBytes": snapshot.byte_length(),
                "resources": snapshot.resource_count(),
                "changes": snapshot.changes.len(),
                "parseMs": parsed - started,
                "deviceMs": device - parsed,
                "rendererMs": made - device,
                "applyMs": applied - made,
            }),
            reported: (None, None),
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
    /// frame's work (`finished`). Throws once the device is lost: nothing
    /// draws after that.
    pub fn draw(&mut self) -> Result<String, JsError> {
        if let Some(cause) = self.driver.gpu().lost() {
            return Err(JsError::new(&format!("the GPU device was lost ({cause})")));
        }
        let began = web_time::Instant::now();
        let frame = match self.surface.acquire(self.driver.gpu()) {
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
        self.surface.present(self.driver.gpu(), frame);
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
            ("globalIllumination", settings.global_illumination),
            ("anisotropicFiltering", settings.anisotropic_filtering),
        ]
        .into_iter()
        .filter_map(|(name, refusal)| Some((name.to_owned(), json!(format!("{:?}", refusal?)))))
        .chain(
            [
                ("skyIrradianceReadback", settings.irradiance_readback),
                ("fogFieldReadback", settings.fog_field_readback),
            ]
            .into_iter()
            .filter_map(|(name, refusal)| {
                Some((name.to_owned(), json!(format!("{:?}", refusal?))))
            }),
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
