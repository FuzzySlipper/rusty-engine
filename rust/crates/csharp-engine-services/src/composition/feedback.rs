use super::*;
use crate::audio::AudioRealizationFact;

impl EngineServiceSet {
    /// The presentation surface and anchored UI rects the page last
    /// reported, which `CameraView.ReadSurface` and `ReadViewportAnchor` read
    /// during the next product call.
    pub fn ingest_camera_surface(
        &mut self,
        surface: NativeCameraSurfaceReadout,
        viewport_anchors: render_host_contracts::RendererViewportAnchors,
    ) {
        self.camera_view.set_surface(surface, viewport_anchors);
    }

    /// How far the renderer's deferred preparation is, as
    /// `Graphics.ReadResourcePreparation` reports it during the next product
    /// call; `None` without a renderer, when nothing waits for one.
    pub fn ingest_renderer_preparation(&mut self, preparation: Option<crate::RendererPreparation>) {
        self.appearance.ingest_renderer_preparation(preparation);
    }

    /// The latest batch of deferred textures and meshes, which the renderer
    /// numbers what a committed call defines by
    /// (`render_wgpu::SceneState::preparation_batch`).
    pub fn preparation_batch(&self) -> u64 {
        self.appearance.preparation_batch()
    }

    /// The renderer's settings in effect and what the device refused, as
    /// `RendererSettings.Read` returns them during the next product call.
    pub fn ingest_renderer_settings(
        &mut self,
        readout: csharp_engine_abi::NativeRendererSettingsReadout,
    ) {
        // Chunk distance fields are built only while the renderer traces
        // them: what draws, not what was asked for, on a device that refuses.
        let traced = readout.effective.ambient_occlusion
            == csharp_engine_abi::NativeAmbientOcclusionMode::DistanceField;
        self.fields_changed |= self.spatial.set_distance_fields(traced);
        self.renderer_settings.ingest(readout);
    }

    pub fn ingest_renderer_diagnostics(
        &mut self,
        snapshot: &serde_json::Value,
    ) -> Result<(), CsharpEngineServicesError> {
        self.diagnostics.ingest_renderer(snapshot).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_RENDERER_DIAGNOSTICS_ENCODE",
                "renderer diagnostics snapshot could not be encoded",
            )
        })
    }

    pub fn renderer_diagnostics_json(&self) -> Option<&str> {
        self.diagnostics.renderer_json()
    }

    /// Copies audio output realization facts while C# is not executing. The
    /// next normal product call snapshots this store for generated reads.
    pub fn ingest_audio_realization_feedback(
        &mut self,
        replace_owner: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = AudioRealizationFact>,
    ) -> Result<(), CsharpEngineServicesError> {
        self.audio
            .ingest_realized_feedback(replace_owner, evicted_fact_count, facts)
    }

    pub fn ingest_video_realization_feedback(
        &mut self,
        replace_owner: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = crate::video::VideoRealizationFact>,
    ) -> Result<(), CsharpEngineServicesError> {
        self.video
            .ingest_realized_feedback(replace_owner, evicted_fact_count, facts)
    }

    pub fn ingest_animation_realization_feedback(
        &mut self,
        replace_owner: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = crate::appearance::AnimationRealizationFact>,
    ) {
        self.appearance.ingest_animation_realization_feedback(
            replace_owner,
            evicted_fact_count,
            facts,
        );
    }

    /// Replaces the overlay sets' landmark measures with the renderer's
    /// latest, measured on a scene showing simulation `step`
    /// (`IGraphicsService.ReadLandmarks`).
    pub fn ingest_landmarks(&mut self, step: u64, sets: Vec<crate::appearance::LandmarkSetReport>) {
        self.appearance.ingest_landmarks(step, sets);
    }

    /// Replaces the renderer's latest ghost-plate realization
    /// snapshot. Generated C# reads it during the next ordinary product call.
    pub fn ingest_ghost_plate_realization_feedback(
        &mut self,
        replace_owner: bool,
        facts: impl IntoIterator<Item = crate::appearance::GhostPlateRealizationFact>,
    ) {
        self.appearance
            .ingest_ghost_plate_realization(replace_owner, facts);
    }

    /// Clears realization observations when the exact runtime binding changes.
    pub fn reset_audio_realization_owner(&mut self) {
        self.audio.reset_realized_feedback();
    }

    pub fn reset_video_realization_owner(&mut self) {
        self.video.reset_realized_feedback();
    }

    pub fn reset_animation_realization_owner(&mut self) {
        self.appearance
            .ingest_animation_realization_feedback(true, 0, []);
    }

    pub fn reset_ghost_plate_realization_owner(&mut self) {
        self.appearance.ingest_ghost_plate_realization(true, []);
    }
}
