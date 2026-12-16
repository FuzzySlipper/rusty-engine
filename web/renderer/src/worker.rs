//! What the worker's script calls: open a snapshot on its canvas, draw a
//! frame, read the renderer's readouts.

use std::sync::Arc;

use render_presentation::PresentationWorld;
use render_wgpu::{CommittedCall, Gpu, RendererOptions, SceneDriver, WindowSurface};
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use crate::snapshot::{Resources, SceneSnapshotChange, Snapshot};

fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// A snapshot's scene on a canvas.
#[wasm_bindgen]
pub struct Scene {
    driver: Arc<SceneDriver>,
    surface: WindowSurface,
    opened: Value,
}

#[wasm_bindgen]
impl Scene {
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
        })
    }

    /// What opening took, as JSON.
    pub fn opened(&self) -> String {
        self.opened.to_string()
    }

    /// Draws one frame to the canvas. Returns what it drew, as JSON; the
    /// browser shows the canvas when the worker's task ends.
    pub fn draw(&mut self) -> String {
        let began = web_time::Instant::now();
        let frame = match self.surface.acquire(self.driver.gpu()) {
            Ok(frame) => frame,
            Err(skip) => return json!({ "skipped": format!("{skip:?}") }).to_string(),
        };
        let acquired = web_time::Instant::now();
        let surface = &mut self.surface;
        let (stats, shown) = self
            .driver
            .draw(|renderer, now| renderer.render_view_composition_to_frame(surface, &frame, now));
        let rendered = web_time::Instant::now();
        self.surface.present(self.driver.gpu(), frame);
        let milliseconds = |from: web_time::Instant, to: web_time::Instant| {
            to.duration_since(from).as_secs_f64() * 1_000.0
        };
        json!({
            "acquireMs": milliseconds(began, acquired),
            "renderMs": milliseconds(acquired, rendered),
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
        .to_string()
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
