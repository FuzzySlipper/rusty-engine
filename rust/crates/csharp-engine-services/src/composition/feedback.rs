use super::*;
use crate::{
    appearance::{AnimationRealizationFact, GhostPlateRealizationFact},
    audio::AudioRealizationFact,
    video::VideoRealizationFact,
};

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
        if runtime_replay::report_state("preparation", &preparation) {
            self.appearance.ingest_renderer_preparation(preparation);
        }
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
        if runtime_replay::report_state("renderer settings", &readout) {
            self.follow_renderer_settings(readout);
        }
    }

    fn follow_renderer_settings(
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
        let facts: Vec<_> = facts.into_iter().collect();
        let nothing = !replace_owner && evicted_fact_count == 0 && facts.is_empty();
        let report = (replace_owner, evicted_fact_count, facts);
        if !nothing && !runtime_replay::report("sound", &report) {
            return Ok(());
        }
        self.audio
            .ingest_realized_feedback(report.0, report.1, report.2)
    }

    pub fn ingest_video_realization_feedback(
        &mut self,
        replace_owner: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = crate::video::VideoRealizationFact>,
    ) -> Result<(), CsharpEngineServicesError> {
        let report = (
            replace_owner,
            evicted_fact_count,
            facts.into_iter().collect::<Vec<_>>(),
        );
        if !runtime_replay::report("video", &report) {
            return Ok(());
        }
        self.video
            .ingest_realized_feedback(report.0, report.1, report.2)
    }

    pub fn ingest_animation_realization_feedback(
        &mut self,
        replace_owner: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = crate::appearance::AnimationRealizationFact>,
    ) {
        let report = (
            replace_owner,
            evicted_fact_count,
            facts.into_iter().collect::<Vec<_>>(),
        );
        if runtime_replay::report("animation", &report) {
            self.appearance
                .ingest_animation_realization_feedback(report.0, report.1, report.2);
        }
    }

    /// Replaces the overlay sets' landmark measures with the renderer's
    /// latest, measured on a scene showing simulation `step`
    /// (`IGraphicsService.ReadLandmarks`).
    pub fn ingest_landmarks(&mut self, step: u64, sets: Vec<crate::appearance::LandmarkSetReport>) {
        // Without a set, the step it was measured at says nothing.
        let step = if sets.is_empty() { 0 } else { step };
        let report = (step, sets);
        if runtime_replay::report_state("landmarks", &report) {
            self.appearance.ingest_landmarks(report.0, report.1);
        }
    }

    /// Replaces the renderer's latest ghost-plate realization
    /// snapshot. Generated C# reads it during the next ordinary product call.
    pub fn ingest_ghost_plate_realization_feedback(
        &mut self,
        replace_owner: bool,
        facts: impl IntoIterator<Item = crate::appearance::GhostPlateRealizationFact>,
    ) {
        let report = (replace_owner, facts.into_iter().collect::<Vec<_>>());
        if runtime_replay::report_state("ghost plates", &report) {
            self.appearance
                .ingest_ghost_plate_realization(report.0, report.1);
        }
    }

    /// In a replay, takes in what the renderer and the sound device reported
    /// before the recorded call, in place of what they report now.
    pub fn take_in_recorded_reports(&mut self) {
        for readout in runtime_replay::reported("renderer settings") {
            self.follow_renderer_settings(readout);
        }
        for preparation in runtime_replay::reported("preparation") {
            self.appearance.ingest_renderer_preparation(preparation);
        }
        // What the recorded run admitted is admitted again.
        for (replace, evicted, facts) in
            runtime_replay::reported::<(bool, u64, Vec<AudioRealizationFact>)>("sound")
        {
            let _ = (self.audio).ingest_realized_feedback(replace, evicted, facts);
        }
        for (step, sets) in runtime_replay::reported("landmarks") {
            self.appearance.ingest_landmarks(step, sets);
        }
        for (replace, evicted, facts) in
            runtime_replay::reported::<(bool, u64, Vec<AnimationRealizationFact>)>("animation")
        {
            self.appearance
                .ingest_animation_realization_feedback(replace, evicted, facts);
        }
        for (replace, evicted, facts) in
            runtime_replay::reported::<(bool, u64, Vec<VideoRealizationFact>)>("video")
        {
            let _ = (self.video).ingest_realized_feedback(replace, evicted, facts);
        }
        for (replace, facts) in
            runtime_replay::reported::<(bool, Vec<GhostPlateRealizationFact>)>("ghost plates")
        {
            self.appearance
                .ingest_ghost_plate_realization(replace, facts);
        }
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
