//! Concrete Engine capability adapters behind the trusted NativeAOT ABI.
//!
//! This crate owns the callback contexts and their Engine state. The runtime
//! crate only composes this service family with a loaded product.

mod abi_values;
mod api_table;
mod calls;
mod error;
mod feedback;
mod outputs;
#[cfg(test)]
mod tests;

pub(crate) use abi_values::{
    borrowed_slice, borrowed_utf8, native_quat, native_quat_value, native_vec3, native_vec3_value,
    ABI_OK,
};
pub use error::CsharpEngineServicesError;
pub use outputs::{CsharpAppearanceCallOutput, CsharpEngineCallOutput};

use crate::appearance::RuntimeAppearanceBridge;
use crate::audio::RuntimeAudioBridge;
use crate::authored_content::RuntimeAuthoredContentBridge;
use crate::camera_view::RuntimeCameraViewBridge;
use crate::content::RuntimeContentBridge;
use crate::dynamics::RuntimeDynamicsBridge;
use crate::persistence::RuntimePersistenceBridge;
use crate::rng::RuntimeRngBridge;
use crate::spatial::RuntimeSpatialBridge;
use crate::ui::RuntimeUiBridge;
use crate::video::RuntimeVideoBridge;
use crate::voxel_content::RuntimeVoxelContentBridge;
use crate::voxel_scene_presentation::RuntimeVoxelScenePresentationBridge;
use csharp_engine_abi::*;
use render_projection::RuntimeAppearanceCatalog;
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_ui::RuntimeUiRuntimeBinding;
use std::{path::PathBuf, sync::Arc};

use api_table::engine_api;

/// The concrete callback family retained while a trusted C# product is live.
///
/// The runtime drives call boundaries. Services change their state directly
/// during a call; there is no rollback. A call only collects the renderer work
/// the product produced.
pub struct EngineServiceSet {
    in_call: bool,
    call_elapsed_seconds: f64,
    /// The spatial sessions' distance fields changed between calls: the
    /// presentations republish them at the next settle.
    fields_changed: bool,
    presentation_world: render_presentation::PresentationWorld,
    input: crate::input::RuntimeInputBridge,
    gameplay_time: crate::gameplay_time::RuntimeGameplayTimeBridge,
    diagnostics: crate::diagnostics::RuntimeDiagnosticsBridge,
    appearance: RuntimeAppearanceBridge,
    content: Box<RuntimeContentBridge>,
    content_source: crate::content_source::RuntimeContentSourceBridge,
    authored_content: RuntimeAuthoredContentBridge,
    audio: RuntimeAudioBridge,
    impacts: crate::impacts::RuntimeImpactsBridge,
    video: RuntimeVideoBridge,
    render_output: crate::render_output::RuntimeRenderOutputBridge,
    camera_view: Box<RuntimeCameraViewBridge>,
    renderer_settings: crate::renderer_settings::RuntimeRendererSettingsBridge,
    dynamics: RuntimeDynamicsBridge,
    spatial: RuntimeSpatialBridge,
    perception: crate::perception::RuntimePerceptionBridge,
    voxel_content: RuntimeVoxelContentBridge,
    voxel_scene_presentation: RuntimeVoxelScenePresentationBridge,
    heightfield: crate::heightfield::RuntimeHeightfieldBridge,
    ground_marks: crate::ground_marks::RuntimeGroundMarksBridge,
    vegetation: crate::vegetation::RuntimeVegetationBridge,
    voxel_place: crate::voxel_place::RuntimeVoxelPlaceBridge,
    pub(crate) fire: crate::fire::RuntimeFireBridge,
    pub(crate) crowd: crate::crowd::RuntimeCrowdBridge,
    blast: crate::blast::RuntimeBlastBridge,
    debris: crate::debris::RuntimeDebris,
    water_field: crate::water_field::RuntimeWaterFieldBridge,
    ocean: crate::ocean::RuntimeOceanBridge,
    powder_smoke: crate::powder_smoke::RuntimePowderSmokeBridge,
    weather: crate::weather::RuntimeWeatherBridge,
    voxel_bodies: crate::voxel_bodies::RuntimeVoxelBodiesBridge,
    implicit: crate::implicit_surfaces::RuntimeImplicitBridge,
    rng: RuntimeRngBridge,
    persistence: RuntimePersistenceBridge,
    player_options: crate::player_options::RuntimePlayerOptionsBridge,
    http: crate::http::RuntimeHttpBridge,
    session: crate::session::RuntimeSessionBridge,
    ui: RuntimeUiBridge,
    host: crate::host::RuntimeHostBridge,
}

/// Parsed optional appearance catalog retained with admitted product content.
/// The catalog remains an Engine presentation detail rather than a runtime-host
/// dependency.
pub struct CsharpAppearanceCatalog(RuntimeAppearanceCatalog);

impl EngineServiceSet {
    /// Bind metadata-only build bundles before product creation, or rebind a
    /// re-admitted inventory after a development content edit. Only later
    /// opens see the new inventory.
    pub fn bind_content_bundles(&mut self, bundles: crate::ProductContentBundles) {
        self.content.bind_bundles(bundles);
    }

    /// Binds the directory a relative `OpenContainer` path resolves in, the
    /// Product's installed-content directory. Without one, a relative path
    /// resolves in the process working directory.
    pub fn bind_installed_content(&mut self, directory: std::path::PathBuf) {
        self.host.bind_installed_content(&directory);
        self.content.bind_installed_content(directory);
    }

    /// Binds the `rusty dev` source content the ContentSource service reads
    /// and edits. Without one, every ContentSource call refuses.
    pub fn bind_content_source(&mut self, source: crate::ContentSource) {
        self.content_source.bind(source);
    }

    /// Reads the bound source content, for the Engine's own debug commands,
    /// with the SHA-256 their edit command takes as its compare-and-swap
    /// token (a product's `ReadDocument` hashes its own read the same way).
    pub fn read_content_source(
        &self,
        path: &str,
    ) -> Result<(Vec<u8>, [u8; 32]), CsharpEngineServicesError> {
        use sha2::Digest as _;
        let bytes = self.content_source.read(path)?;
        let sha256 = sha2::Sha256::digest(&bytes).into();
        Ok((bytes, sha256))
    }

    /// Edits the bound source content, for the Engine's own debug commands.
    pub fn edit_content_source(
        &self,
        path: &str,
        expected: [u8; 32],
        edits: &[crate::JsonEdit],
    ) -> Result<[u8; 32], CsharpEngineServicesError> {
        self.content_source.edit(path, expected, edits)
    }

    /// Re-admits changed loose content files after a development edit, with
    /// the SHA-256 the restage stated for each: later opens by path read the
    /// new bytes; open references keep theirs. Returns each file's path and
    /// new length.
    pub fn reload_content_files(
        &mut self,
        changed: impl Into<crate::StagedContent>,
    ) -> Vec<(String, u64)> {
        self.content.reload(changed.into())
    }

    pub fn new(
        catalog: CsharpAppearanceCatalog,
        content_resources: impl Into<crate::StagedContent>,
        persistence_root: Option<PathBuf>,
        diagnostics_sink: RuntimeDiagnosticsSink,
    ) -> Result<Self, CsharpEngineServicesError> {
        Self::with_direct_intents(
            catalog,
            content_resources,
            persistence_root,
            diagnostics_sink,
            Vec::new(),
        )
    }

    pub fn with_direct_intents(
        catalog: CsharpAppearanceCatalog,
        content_resources: impl Into<crate::StagedContent>,
        persistence_root: Option<PathBuf>,
        diagnostics_sink: RuntimeDiagnosticsSink,
        direct_intents: Vec<runtime_input::DirectInputIntentDescriptor>,
    ) -> Result<Self, CsharpEngineServicesError> {
        let mut spatial = crate::spatial::RuntimeSpatialBridge::new();
        spatial.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut perception = crate::perception::RuntimePerceptionBridge::new(&spatial);
        perception.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut dynamics = crate::dynamics::RuntimeDynamicsBridge::new(spatial.collision_source());
        dynamics.bind_diagnostics_sink(diagnostics_sink.clone());
        let content = Box::new(RuntimeContentBridge::new(content_resources));
        spatial.bind_content(&content);
        let mut authored_content = RuntimeAuthoredContentBridge::new();
        authored_content.bind_content(&content);
        let mut voxel_scene_presentation =
            RuntimeVoxelScenePresentationBridge::new(spatial.collision_source());
        voxel_scene_presentation.bind_diagnostics_sink(diagnostics_sink.clone());
        let heightfield =
            crate::heightfield::RuntimeHeightfieldBridge::new(spatial.collision_source());
        let mut vegetation =
            crate::vegetation::RuntimeVegetationBridge::new(spatial.collision_source());
        vegetation.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut voxel_place =
            crate::voxel_place::RuntimeVoxelPlaceBridge::new(spatial.collision_source());
        voxel_place.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut ground_marks =
            crate::ground_marks::RuntimeGroundMarksBridge::new(spatial.collision_source());
        ground_marks.bind_diagnostics_sink(diagnostics_sink.clone());
        let fire = crate::fire::RuntimeFireBridge::new(spatial.collision_source());
        let crowd = crate::crowd::RuntimeCrowdBridge::new(spatial.collision_source());
        let blast = crate::blast::RuntimeBlastBridge::new(spatial.collision_source());
        let water_field =
            crate::water_field::RuntimeWaterFieldBridge::new(spatial.collision_source());
        let mut voxel_bodies = crate::voxel_bodies::RuntimeVoxelBodiesBridge::default();
        voxel_bodies.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut ocean = crate::ocean::RuntimeOceanBridge::new(spatial.collision_source());
        ocean.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut powder_smoke = crate::powder_smoke::RuntimePowderSmokeBridge::default();
        powder_smoke.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut camera_view = Box::new(RuntimeCameraViewBridge::new());
        camera_view.bind_spatial(spatial.collision_source());
        camera_view.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut renderer_settings = crate::renderer_settings::RuntimeRendererSettingsBridge::new();
        renderer_settings.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut appearance = crate::appearance::RuntimeAppearanceBridge::new(catalog.0);
        appearance.bind_camera_view(&mut camera_view);
        appearance.bind_diagnostics_sink(diagnostics_sink.clone());
        appearance.bind_content(&content);
        let mut audio = RuntimeAudioBridge::new();
        audio.bind_diagnostics_sink(diagnostics_sink.clone());
        audio.bind_content(&content);
        audio.set_collision_source(spatial.collision_source());
        let mut impacts = crate::impacts::RuntimeImpactsBridge::new(spatial.collision_source());
        impacts.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut video = RuntimeVideoBridge::new();
        video.bind_content(&content);
        let mut voxel_content = RuntimeVoxelContentBridge::new();
        voxel_content.bind_content(&content);
        let mut ui = crate::ui::RuntimeUiBridge::new();
        ui.bind_content(&content);
        Ok(Self {
            in_call: false,
            call_elapsed_seconds: 0.0,
            fields_changed: false,
            presentation_world: render_presentation::PresentationWorld::default(),
            input: crate::input::RuntimeInputBridge::new(direct_intents),
            gameplay_time: crate::gameplay_time::RuntimeGameplayTimeBridge::new(),
            content_source: crate::content_source::RuntimeContentSourceBridge::new(Some(
                diagnostics_sink.clone(),
            )),
            player_options: crate::player_options::RuntimePlayerOptionsBridge::new(
                persistence_root.as_deref(),
                diagnostics_sink.clone(),
            ),
            diagnostics: crate::diagnostics::RuntimeDiagnosticsBridge::new(diagnostics_sink),
            appearance,
            content,
            authored_content,
            audio,
            impacts,
            video,
            render_output: crate::render_output::RuntimeRenderOutputBridge::new(),
            camera_view,
            renderer_settings,
            dynamics,
            spatial,
            perception,
            voxel_content,
            voxel_scene_presentation,
            heightfield,
            ground_marks,
            vegetation,
            voxel_place,
            fire,
            crowd,
            blast,
            debris: Default::default(),
            water_field,
            powder_smoke,
            weather: Default::default(),
            voxel_bodies,
            ocean,
            implicit: crate::implicit_surfaces::RuntimeImplicitBridge::new(),
            rng: crate::rng::RuntimeRngBridge::new(),
            session: crate::session::RuntimeSessionBridge::new(persistence_root.clone()),
            persistence: crate::persistence::RuntimePersistenceBridge::new(persistence_root),
            http: crate::http::RuntimeHttpBridge::new(),
            ui,
            host: crate::host::RuntimeHostBridge::default(),
        })
    }

    /// The images and fonts the product granted its UI, which the product host serves.
    /// The retained collision within `radius` along each axis of `center`,
    /// in the cameras' local frame, as at most `lines` wire lines and the
    /// colliders they draw ([`crate::collision_inspection`]).
    pub fn inspect_collision(
        &self,
        center: [f64; 3],
        radius: f64,
        lines: usize,
    ) -> crate::CollisionInspection {
        let region = crate::collision_inspection::Region::around(center, radius);
        let mut inspection = crate::CollisionInspection::default();
        let mut wires = crate::collision_inspection::Wires {
            inspection: &mut inspection,
            budget: lines,
        };
        self.spatial.inspect_primitives(region, &mut wires);
        self.dynamics.inspect_bodies(region, &mut wires);
        self.spatial.inspect_projections(region, &mut wires);
        inspection
    }

    /// How much debris there is in the game as a whole, and about how many
    /// cubes there are now.
    pub fn debris(&self) -> (NativeVoxelDebrisSettings, usize) {
        (self.spatial.debris, self.debris.there())
    }

    pub fn set_debris(&mut self, settings: NativeVoxelDebrisSettings) {
        self.spatial.debris = settings;
    }

    /// The player's choices, for the host to answer the options menu from.
    pub fn player_options(&self) -> Arc<crate::PlayerOptions> {
        self.player_options.options()
    }

    /// The player's sound levels, over what the game sets, as of this call.
    pub fn sound_levels(&self) -> render_presentation::SoundLevels {
        self.player_options.sound_levels()
    }

    pub fn ui_files(&self) -> Arc<crate::UiFiles> {
        self.ui.files()
    }

    pub fn api(&mut self) -> NativeEngineApi {
        engine_api(
            &mut self.input,
            &mut self.gameplay_time,
            &mut self.diagnostics,
            &mut self.appearance,
            &mut self.content,
            &mut self.content_source,
            &mut self.authored_content,
            &mut self.audio,
            &mut self.impacts,
            &mut self.video,
            &mut self.render_output,
            &mut self.camera_view,
            &mut self.renderer_settings,
            &mut self.dynamics,
            &mut self.spatial,
            &mut self.perception,
            &mut self.voxel_content,
            &mut self.voxel_scene_presentation,
            &mut self.heightfield,
            &mut self.ground_marks,
            &mut self.vegetation,
            &mut self.voxel_place,
            &mut self.fire,
            &mut self.crowd,
            &mut self.blast,
            &mut self.water_field,
            &mut self.ocean,
            &mut self.powder_smoke,
            &mut self.weather,
            &mut self.voxel_bodies,
            &mut self.implicit,
            &mut self.rng,
            &mut self.persistence,
            &mut self.player_options,
            &mut self.http,
            &mut self.session,
            &mut self.ui,
            &mut self.host,
        )
    }

    /// The tools the product declares (`RustyEngineProductTool`), each by
    /// its project name with its executable, which `Host.RunTool` may start.
    pub fn bind_product_tools(
        &mut self,
        tools: std::collections::BTreeMap<String, std::path::PathBuf>,
    ) {
        self.host.bind_tools(tools);
    }

    /// Makes `Host.RequestExit` available, for a host with a window, and
    /// returns the flag a request sets once the product asks to end.
    pub fn enable_host_exit(&mut self) -> Arc<std::sync::atomic::AtomicBool> {
        self.host.enable_exit()
    }

    /// The spatial sessions, for tests that read what services put there.
    #[cfg(test)]
    pub(crate) fn spatial_bridge(&mut self) -> &mut RuntimeSpatialBridge {
        &mut self.spatial
    }

    /// Wait for vegetation placements on workers; whether a call has some
    /// to take in.
    #[cfg(test)]
    pub(crate) fn wait_for_vegetation_placement(&mut self) -> bool {
        self.vegetation.wait_for_placement()
    }

    /// Wait until the ocean's worker has made every keyframe asked of it.
    #[cfg(test)]
    pub(crate) fn wait_for_ocean_keyframes(&self) {
        self.ocean.wait_for_keyframes();
    }

    /// Cumulative `(look_over_calls, place_sync_visits, body_reconcile_visits)`
    /// across voxel place settlements, for verifying incremental sleeping-body
    /// skipping.
    #[cfg(test)]
    pub(crate) fn voxel_place_body_visits(&self) -> (usize, usize, usize) {
        (
            self.voxel_place.look_over_calls(),
            self.voxel_bodies.place_sync_visits(),
            self.voxel_place.body_reconcile_visits(),
        )
    }
}

/// Admits the optional retained-appearance catalog carried by product content.
pub fn parse_runtime_appearance_catalog(
    bytes: Option<&[u8]>,
) -> Result<CsharpAppearanceCatalog, CsharpEngineServicesError> {
    match bytes {
        Some(bytes) => serde_json::from_slice(bytes)
            .map(CsharpAppearanceCatalog)
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_RUNTIME_APPEARANCES", error.to_string())
            }),
        None => Ok(CsharpAppearanceCatalog(RuntimeAppearanceCatalog::default())),
    }
}
