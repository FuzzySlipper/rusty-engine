//! Concrete Engine capability adapters behind the trusted NativeAOT ABI.
//!
//! This crate owns the callback contexts and their Engine state. The runtime
//! crate only composes this service family with a loaded product.

use std::{path::PathBuf, sync::Arc};

use core_math::Vec3;
use csharp_engine_abi::*;
use entity_state::Quat;
use runtime_diagnostics::{RuntimeDiagnosticsSink, RuntimeUpdateAttribution};

use crate::tween::TweenTime;
use crate::{
    audio::{AudioRealizationFact, RuntimeAudioBridge, RuntimeAudioCall},
    authored_content::RuntimeAuthoredContentBridge,
    camera_view::RuntimeCameraViewBridge,
    content::RuntimeContentBridge,
    dynamics::RuntimeDynamicsBridge,
    persistence::RuntimePersistenceBridge,
    rng::RuntimeRngBridge,
    spatial::RuntimeSpatialBridge,
    ui::RuntimeUiBridge,
    video::{RuntimeVideoBridge, RuntimeVideoCall},
    voxel_content::RuntimeVoxelContentBridge,
    voxel_scene_presentation::RuntimeVoxelScenePresentationBridge,
};
use render_projection::RuntimeAppearanceCatalog;
use runtime_ui::{RuntimeUiProjectionEnvelope, RuntimeUiRuntimeBinding};

pub(crate) const ABI_OK: i32 = 1;
use crate::appearance::{
    advance_sprite_playback, control_sprite_playback, create_light, create_material,
    create_primitive_appearance, create_sprite_appearance, create_sprite_atlas,
    create_sprite_batch, create_sprite_from_atlas, create_sprite_playback,
    create_static_mesh_appearance, create_static_mesh_from_content_appearance, destroy_appearance,
    destroy_light, destroy_material, destroy_sprite_atlas, destroy_sprite_playback,
    open_render_resource, publish_appearance_snapshot, read_light, read_presentation, read_sprite,
    read_sprite_playback, replace_light, replace_material, replace_primitive_appearance,
    replace_sprite_appearance, replace_sprite_from_atlas, replace_static_mesh_appearance,
    replace_static_mesh_from_content_appearance, sample_sprite_playback,
    select_sprite_playback_frame, set_sprite_emission, set_sprite_frame, set_sprite_viewport,
    update_light, update_material, update_static_mesh_material_factors,
    update_static_mesh_materials, RuntimeAppearanceBridge, RuntimeAppearanceCall,
};
use crate::render_resources::{
    create_mesh_resource, destroy_mesh_partition, partition_mesh, read_mesh_partition,
    take_mesh_partition_part, CsharpRenderResource,
};

#[allow(
    clippy::too_many_arguments,
    reason = "the generated ABI table needs independent mutable borrows of each named Engine bridge"
)]
fn engine_api(
    input_bridge: &mut crate::input::RuntimeInputBridge,
    gameplay_time_bridge: &mut crate::gameplay_time::RuntimeGameplayTimeBridge,
    diagnostics_bridge: &mut crate::diagnostics::RuntimeDiagnosticsBridge,
    appearance_bridge: &mut RuntimeAppearanceBridge,
    content_bridge: &mut RuntimeContentBridge,
    content_source_bridge: &mut crate::content_source::RuntimeContentSourceBridge,
    authored_content_bridge: &mut RuntimeAuthoredContentBridge,
    audio_bridge: &mut RuntimeAudioBridge,
    video_bridge: &mut RuntimeVideoBridge,
    render_output_bridge: &mut crate::render_output::RuntimeRenderOutputBridge,
    camera_view_bridge: &mut RuntimeCameraViewBridge,
    renderer_settings_bridge: &mut crate::renderer_settings::RuntimeRendererSettingsBridge,
    dynamics_bridge: &mut RuntimeDynamicsBridge,
    spatial_bridge: &mut RuntimeSpatialBridge,
    perception_bridge: &mut crate::perception::RuntimePerceptionBridge,
    voxel_content_bridge: &mut RuntimeVoxelContentBridge,
    voxel_scene_presentation_bridge: &mut RuntimeVoxelScenePresentationBridge,
    heightfield_bridge: &mut crate::heightfield::RuntimeHeightfieldBridge,
    vegetation_bridge: &mut crate::vegetation::RuntimeVegetationBridge,
    water_field_bridge: &mut crate::water_field::RuntimeWaterFieldBridge,
    implicit_bridge: &mut crate::implicit_surfaces::RuntimeImplicitBridge,
    rng_bridge: &mut RuntimeRngBridge,
    persistence_bridge: &mut RuntimePersistenceBridge,
    http_bridge: &mut crate::http::RuntimeHttpBridge,
    session_bridge: &mut crate::session::RuntimeSessionBridge,
    ui_bridge: &mut RuntimeUiBridge,
    host_bridge: &mut crate::host::RuntimeHostBridge,
) -> NativeEngineApi {
    appearance_bridge.bind_authored_content(authored_content_bridge);
    spatial_bridge.bind_appearance(appearance_bridge);
    dynamics_bridge.bind_appearance(appearance_bridge);
    dynamics_bridge.bind_water_fields(water_field_bridge);
    spatial_bridge.bind_implicit(implicit_bridge);
    voxel_scene_presentation_bridge.bind_spatial(spatial_bridge);
    NativeEngineApi {
        input: crate::input::api(input_bridge),
        gameplay_time: crate::gameplay_time::api(gameplay_time_bridge),
        implicit_surfaces: crate::implicit_surfaces::api(implicit_bridge, appearance_bridge),
        diagnostics: crate::diagnostics::api(diagnostics_bridge),
        dynamics: crate::dynamics::api(dynamics_bridge),
        motion: crate::motion::api(),
        kinematic: crate::kinematic::api(spatial_bridge),
        spatial: crate::spatial::api(spatial_bridge),
        perception: crate::perception::api(perception_bridge),
        world_origin: crate::world_origin::api(spatial_bridge),
        voxel: crate::voxel::api(spatial_bridge),
        voxel_content: crate::voxel_content::api_with_spatial(voxel_content_bridge, spatial_bridge),
        voxel_scene_presentation: crate::voxel_scene_presentation::api(
            voxel_scene_presentation_bridge,
            appearance_bridge,
        ),
        heightfield: crate::heightfield::api(heightfield_bridge, appearance_bridge),
        vegetation: crate::vegetation::api(vegetation_bridge, appearance_bridge),
        water_field: crate::water_field::api(water_field_bridge, appearance_bridge),
        content: crate::content::api(content_bridge),
        content_source: crate::content_source::api(content_source_bridge),
        authored_content: crate::authored_content::api(authored_content_bridge),
        graphics: NativeGraphicsApi {
            publish_changes: crate::appearance::publish_appearance_changes,
            publish_overlay_set: crate::appearance::publish_overlay_set,
            read_landmarks: crate::appearance::read_landmarks,
            context: (appearance_bridge as *mut RuntimeAppearanceBridge).cast(),
            open_resource: open_render_resource,
            read_texture_info: crate::appearance::read_texture_info,
            destroy_resource: crate::appearance::destroy_render_resource,
            open_resource_from_content: crate::appearance::open_render_resource_from_content,
            create_static_mesh_from_content_reference:
                crate::appearance::create_static_mesh_from_content_reference,
            create_material,
            update_material,
            replace_material,
            destroy_material,
            create_primitive: create_primitive_appearance,
            replace_primitive: replace_primitive_appearance,
            create_mesh_resource,
            destroy_mesh_resource: crate::appearance::destroy_mesh_resource,
            create_mesh_appearance: crate::appearance::create_mesh_appearance,
            partition_mesh,
            read_mesh_partition,
            take_mesh_partition_part,
            destroy_mesh_partition,
            create_static_mesh: create_static_mesh_appearance,
            create_static_mesh_from_content: create_static_mesh_from_content_appearance,
            replace_static_mesh: replace_static_mesh_appearance,
            replace_static_mesh_from_content: replace_static_mesh_from_content_appearance,
            update_static_mesh_materials,
            update_static_mesh_material_factors,
            create_sprite: create_sprite_appearance,
            replace_sprite: replace_sprite_appearance,
            create_sprite_atlas,
            destroy_sprite_atlas,
            create_sprite_from_atlas,
            create_sprite_batch,
            replace_sprite_from_atlas,
            set_sprite_frame,
            set_sprite_viewport,
            set_sprite_emission,
            read_sprite,
            create_sprite_playback,
            destroy_sprite_playback,
            control_sprite_playback,
            select_sprite_playback_frame,
            advance_sprite_playback,
            sample_sprite_playback,
            read_sprite_playback,
            destroy_appearance,
            publish_snapshot: publish_appearance_snapshot,
            create_light,
            update_light,
            replace_light,
            destroy_light,
            read_light,
            read_presentation,
            create_authored_material: crate::appearance::create_authored_material,
            create_terrain_layer_material: crate::appearance::create_terrain_layer_material,
            read_resource_preparation: crate::appearance::read_resource_preparation,
        },
        presentation: NativePresentationApi {
            context: (appearance_bridge as *mut RuntimeAppearanceBridge).cast(),
            create_billboard: crate::presentation::create_billboard,
            update_billboard: crate::presentation::update_billboard,
            create_structured_billboard: crate::presentation::create_structured_billboard,
            update_structured_billboard: crate::presentation::update_structured_billboard,
            destroy_billboard: crate::presentation::destroy_billboard,
            emit_particles: crate::presentation::emit_particles,
            create_emitter: crate::presentation::create_emitter,
            update_emitter: crate::presentation::update_emitter,
            destroy_emitter: crate::presentation::destroy_emitter,
            read: crate::presentation::read,
            create_ghost_plate: crate::presentation::create_ghost_plate,
            update_ghost_plate: crate::presentation::update_ghost_plate,
            recapture_ghost_plate: crate::presentation::recapture_ghost_plate,
            read_ghost_plate: crate::presentation::read_ghost_plate,
            destroy_ghost_plate: crate::presentation::destroy_ghost_plate,
        },
        tween: crate::tween::api(appearance_bridge),
        parts_rigs: crate::appearance::parts_rigs_api(appearance_bridge),
        characters: crate::appearance::characters_api(appearance_bridge),
        animation: crate::appearance::animation_api(appearance_bridge),
        audio: crate::audio::api(audio_bridge),
        video: crate::video::api(video_bridge),
        render_output: crate::render_output::api(render_output_bridge),
        renderer_settings: crate::renderer_settings::api(renderer_settings_bridge),
        camera_view: NativeCameraViewApi {
            context: (camera_view_bridge as *mut RuntimeCameraViewBridge).cast(),
            create_camera: crate::camera_view::create_camera,
            update_camera: crate::camera_view::update_camera,
            update_camera_sample: crate::camera_view::update_camera_sample,
            replace_camera: crate::camera_view::replace_camera,
            destroy_camera: crate::camera_view::destroy_camera,
            create_camera_target: crate::camera_view::create_camera_target,
            update_camera_target: crate::camera_view::update_camera_target,
            replace_camera_target: crate::camera_view::replace_camera_target,
            destroy_camera_target: crate::camera_view::destroy_camera_target,
            set_camera_composition: crate::camera_view::set_camera_composition,
            set_active_camera: crate::camera_view::set_active_camera,
            clear_active_camera: crate::camera_view::clear_active_camera,
            set_sky_background: crate::camera_view::set_sky_background,
            set_sky_background_blend: crate::camera_view::set_sky_background_blend,
            set_fog: crate::camera_view::set_fog,
            set_tone_mapping: crate::camera_view::set_tone_mapping,
            set_bloom: crate::camera_view::set_bloom,
            set_auto_exposure: crate::camera_view::set_auto_exposure,
            set_color_grading: crate::camera_view::set_color_grading,
            set_atmosphere: crate::camera_view::set_atmosphere,
            set_sun_shafts: crate::camera_view::set_sun_shafts,
            set_moon: crate::camera_view::set_moon,
            set_stars: crate::camera_view::set_stars,
            set_wind: crate::camera_view::set_wind,
            set_clouds: crate::camera_view::set_clouds,
            set_wetness: crate::camera_view::set_wetness,
            read_wetness: crate::camera_view::read_wetness,
            set_snow: crate::camera_view::set_snow,
            read_snow: crate::camera_view::read_snow,
            set_backdrop: crate::camera_view::set_backdrop,
            clear_backdrop: crate::camera_view::clear_backdrop,
            set_cloud_region: crate::camera_view::set_cloud_region,
            remove_cloud_region: crate::camera_view::remove_cloud_region,
            set_volumetric_fog: crate::camera_view::set_volumetric_fog,
            set_fog_volume: crate::camera_view::set_fog_volume,
            remove_fog_volume: crate::camera_view::remove_fog_volume,
            set_fog_region: crate::camera_view::set_fog_region,
            remove_fog_region: crate::camera_view::remove_fog_region,
            set_fog_stirrer: crate::camera_view::set_fog_stirrer,
            remove_fog_stirrer: crate::camera_view::remove_fog_stirrer,
            set_decal: crate::camera_view::set_decal,
            remove_decal: crate::camera_view::remove_decal,
            set_decal_atlas: crate::camera_view::set_decal_atlas,
            read_decals: crate::camera_view::read_decals,
            set_precipitation: crate::camera_view::set_precipitation,
            set_image_effect: crate::camera_view::set_image_effect,
            set_indirect_light: crate::camera_view::set_indirect_light,
            set_sky_light: crate::camera_view::set_sky_light,
            set_viewport_anchor: crate::camera_view::set_viewport_anchor,
            read_surface: crate::camera_view::read_surface,
            read_viewport_anchor: crate::camera_view::read_viewport_anchor,
            clear_sky_background: crate::camera_view::clear_sky_background,
            set_background_color: crate::camera_view::set_background_color,
        },
        rng: crate::rng::api(rng_bridge),
        persistence: crate::persistence::api(persistence_bridge),
        http: crate::http::api(http_bridge),
        session: crate::session::api(session_bridge),
        ui: crate::ui::api(ui_bridge),
        host: crate::host::api(host_bridge),
    }
}

pub(crate) fn native_vec3(value: Vec3) -> NativeVec3 {
    NativeVec3 {
        x: value.x,
        y: value.y,
        z: value.z,
    }
}

pub(crate) fn native_quat(value: Quat) -> NativeQuat {
    NativeQuat {
        x: value.x,
        y: value.y,
        z: value.z,
        w: value.w,
    }
}

pub(crate) fn native_quat_value(value: NativeQuat) -> Quat {
    Quat::new(value.x, value.y, value.z, value.w)
}

pub(crate) fn native_vec3_value(value: NativeVec3) -> Vec3 {
    Vec3::new(value.x, value.y, value.z)
}

pub(crate) unsafe fn borrowed_slice<'a, T>(
    pointer: *const T,
    len: usize,
    field: &'static str,
) -> Result<&'a [T], CsharpEngineServicesError> {
    if len > 0 && pointer.is_null() {
        return Err(CsharpEngineServicesError::new(
            "CSHARP_SPATIAL_POINTER",
            format!("C# {field} had length without a pointer"),
        ));
    }
    if len == 0 {
        Ok(&[])
    } else {
        // SAFETY: direct-call borrowing retains this span until callback return.
        Ok(unsafe { std::slice::from_raw_parts(pointer, len) })
    }
}

pub(crate) unsafe fn borrowed_utf8<'a>(
    pointer: *const u8,
    len: usize,
    field: &'static str,
) -> Result<&'a str, CsharpEngineServicesError> {
    if len > 0 && pointer.is_null() {
        return Err(CsharpEngineServicesError::new(
            "CSHARP_UTF8_POINTER",
            format!("C# {field} had length without bytes"),
        ));
    }
    let bytes = if len == 0 {
        &[]
    } else {
        // SAFETY: a non-empty borrowed range was checked above and is only used during this callback.
        unsafe { std::slice::from_raw_parts(pointer, len) }
    };
    std::str::from_utf8(bytes).map_err(|_| {
        CsharpEngineServicesError::new("CSHARP_UTF8", format!("C# {field} was not UTF-8"))
    })
}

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
    vegetation: crate::vegetation::RuntimeVegetationBridge,
    water_field: crate::water_field::RuntimeWaterFieldBridge,
    implicit: crate::implicit_surfaces::RuntimeImplicitBridge,
    rng: RuntimeRngBridge,
    persistence: RuntimePersistenceBridge,
    http: crate::http::RuntimeHttpBridge,
    session: crate::session::RuntimeSessionBridge,
    ui: RuntimeUiBridge,
    host: crate::host::RuntimeHostBridge,
}

/// A finished product call: its renderer work and any input mapping
/// replacement it selected. Every service already holds the call's changes.
pub struct CsharpEngineCall {
    input_mapping_replacement: Option<runtime_input::CompiledInputMappings>,
    output: CsharpEngineCallOutput,
}

/// Each service's state for the duration of one call. Services own their
/// state again when the call finishes, whether or not the call succeeded.
struct ServiceCalls {
    implicit: crate::implicit_surfaces::RuntimeImplicitCall,
    presentation_world: render_presentation::PresentationWorld,
    appearance: RuntimeAppearanceCall,
    audio: RuntimeAudioCall,
    video: RuntimeVideoCall,
    render_output: crate::render_output::RuntimeRenderOutputCall,
    camera_view: crate::camera_view::RuntimeCameraViewCall,
    renderer_settings: crate::renderer_settings::RuntimeRendererSettingsCall,
    ui: Vec<RuntimeUiProjectionEnvelope>,
    voxel_scene_presentation: crate::voxel_scene_presentation::RuntimeVoxelScenePresentationCall,
    heightfield: crate::heightfield::RuntimeHeightfieldCall,
    vegetation: crate::vegetation::RuntimeVegetationCall,
}

/// Engine observations from one product call.
#[derive(Default)]
pub struct CsharpEngineCallOutput {
    /// The call's newly settled output jobs, for the runtime's executor.
    pub render_output: Vec<crate::render_output::RenderOutputWork>,
    pub appearance: Vec<CsharpAppearanceCallOutput>,
    pub frames: Vec<render_model::RenderFrameDiff>,
    pub view_composition: Option<render_host_contracts::RendererViewComposition>,
    pub ui: Vec<RuntimeUiProjectionEnvelope>,
    pub presentation: Vec<render_presentation::PresentationFrameDiff>,
}

/// Ordered renderer realization work emitted by the existing Appearance API
/// during one product callback.
pub enum CsharpAppearanceCallOutput {
    Frame(render_model::RenderFrameDiff),
    Presentation(render_presentation::PresentationFrameDiff),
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
        let content_resources = content_resources.into();
        let mut spatial = crate::spatial::RuntimeSpatialBridge::new();
        spatial.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut perception = crate::perception::RuntimePerceptionBridge::new(&spatial);
        perception.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut dynamics = crate::dynamics::RuntimeDynamicsBridge::new(spatial.collision_source());
        dynamics.bind_diagnostics_sink(diagnostics_sink.clone());
        let content = Box::new(RuntimeContentBridge::new(content_resources.clone()));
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
        let water_field =
            crate::water_field::RuntimeWaterFieldBridge::new(spatial.collision_source());
        let mut camera_view = Box::new(RuntimeCameraViewBridge::new());
        camera_view.bind_spatial(spatial.collision_source());
        camera_view.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut renderer_settings = crate::renderer_settings::RuntimeRendererSettingsBridge::new();
        renderer_settings.bind_diagnostics_sink(diagnostics_sink.clone());
        let mut appearance = crate::appearance::create(catalog.0, content_resources.clone());
        appearance.bind_camera_view(&camera_view);
        appearance.bind_diagnostics_sink(diagnostics_sink.clone());
        appearance.bind_content(&content);
        let mut audio = RuntimeAudioBridge::new(content_resources.clone());
        audio.bind_diagnostics_sink(diagnostics_sink.clone());
        audio.bind_content(&content);
        audio.set_collision_source(spatial.collision_source());
        let mut video = RuntimeVideoBridge::new(content_resources.clone());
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
            diagnostics: crate::diagnostics::RuntimeDiagnosticsBridge::new(diagnostics_sink),
            appearance,
            content,
            authored_content,
            audio,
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
            vegetation,
            water_field,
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
            &mut self.vegetation,
            &mut self.water_field,
            &mut self.implicit,
            &mut self.rng,
            &mut self.persistence,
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

    /// The lifecycle's gameplay time selection, which `GameplayTime.Read`
    /// answers and requests build on, at the lifecycle's fixed-step rate.
    pub fn set_gameplay_time(
        &mut self,
        fixed_step_hz: u32,
        effective: runtime_lifecycle::GameplayTime,
    ) {
        self.gameplay_time.set(fixed_step_hz, effective);
    }

    /// The gameplay time the last call selected, for the runtime to settle
    /// after `finish_call` whether or not finishing failed: a request the
    /// product saw succeed is kept, as every other call change is.
    pub fn take_gameplay_time_request(&mut self) -> Option<crate::GameplayTimeRequest> {
        self.gameplay_time.take_call()
    }

    pub fn begin_call(&mut self, ui_binding: RuntimeUiRuntimeBinding) {
        self.begin_services(ui_binding, None, None, false);
    }

    /// Product construction is the only non-update callback that can select a
    /// complete initial physical map before the runtime input lane exists.
    pub fn begin_create_call(&mut self, ui_binding: RuntimeUiRuntimeBinding) {
        self.begin_services(ui_binding, None, None, true);
    }

    pub fn begin_lifecycle_call(&mut self, ui_binding: RuntimeUiRuntimeBinding) {
        self.begin_services(ui_binding, None, None, true);
    }

    /// Product shutdown. A shut-down product shows nothing, so the Engine
    /// retires its retained scene and sky first: the product then disposes
    /// what it showed in any order, however the run ended.
    pub fn begin_shutdown_call(&mut self, ui_binding: RuntimeUiRuntimeBinding) {
        self.begin_services(ui_binding, None, None, false);
        // Each only removes; a refusal would leave the product's own
        // disposal to report what is still in use.
        let _ = self.appearance.retire_snapshot();
        let _ = self.camera_view.retire_textures();
    }

    pub fn begin_update_call(
        &mut self,
        ui_binding: RuntimeUiRuntimeBinding,
        facts: NativeProductUpdateFacts,
    ) {
        self.begin_update_call_with_clock(ui_binding, facts, TweenTime::of_update(&facts));
    }

    /// An update whose tweens also advance by `clock`'s owed world time.
    pub fn begin_update_call_with_clock(
        &mut self,
        ui_binding: RuntimeUiRuntimeBinding,
        facts: NativeProductUpdateFacts,
        clock: TweenTime,
    ) {
        self.spatial.reset_update_attribution();
        self.voxel_scene_presentation.reset_update_attribution();
        self.begin_services(ui_binding, Some(facts), Some(clock), true);
    }

    /// An Engine call with no product callback that advances the tweens by
    /// `clock`, for a host observation that delivers no update; finish it
    /// with [`Self::finish_call`]. Their events wait for the next update.
    pub fn begin_tween_call(&mut self, ui_binding: RuntimeUiRuntimeBinding, clock: TweenTime) {
        self.begin_services(ui_binding, None, Some(clock), false);
    }

    /// Whether any tween plays ([`Self::begin_tween_call`]).
    pub fn tweens_playing(&self) -> bool {
        self.appearance.tweens_playing()
    }

    /// Returns every committed renderer stream continuation point. Detached
    /// attachment projectors deliberately do not participate: their revision
    /// only describes the fresh baseline construction, not the active product
    /// publication frontier that the replacement renderer must continue.
    pub fn renderer_publication_frontiers(&self) -> Vec<(String, u64)> {
        vec![(
            render_presentation::PRESENTATION_WORLD_STREAM.to_owned(),
            self.presentation_world.revision(),
        )]
    }

    /// Returns one completed update sample after the C# callback has returned.
    /// Service durations are nested within `callback_duration_us`, not additive
    /// frame stages.
    pub fn complete_update_attribution(
        &self,
        callback_duration_us: u64,
    ) -> RuntimeUpdateAttribution {
        let spatial = self.spatial.update_attribution();
        let presentation = self.voxel_scene_presentation.update_attribution();
        RuntimeUpdateAttribution {
            callback_duration_us,
            post_callback_duration_us: 0,
            character_step_calls: spatial.character_step_calls,
            character_step_duration_us: spatial.character_step_duration_us,
            character_step_cast_count: spatial.character_step_cast_count,
            character_step_candidate_count: spatial.character_step_candidate_count,
            character_step_narrow_phase_count: spatial.character_step_narrow_phase_count,
            voxel_residency_calls: spatial.voxel_residency_calls,
            voxel_residency_duration_us: spatial.voxel_residency_duration_us,
            voxel_scene_presentation_calls: presentation.voxel_scene_presentation_calls,
            voxel_scene_presentation_duration_us: presentation.voxel_scene_presentation_duration_us,
        }
    }

    fn begin_services(
        &mut self,
        ui_binding: RuntimeUiRuntimeBinding,
        update: Option<NativeProductUpdateFacts>,
        tween_clock: Option<TweenTime>,
        accepts_input_replacement: bool,
    ) {
        if self.in_call {
            // A call that was never finished keeps its changes like any other.
            let _ = self.finish_call();
        }
        self.in_call = true;
        // Deferred residency rebuilds install before the product sees the
        // scene again (#10327).
        self.spatial.settle_deferred_residency();
        self.call_elapsed_seconds = update.map_or(0.0, |facts| {
            facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
        });
        self.appearance.set_presentation_clock(
            self.presentation_world.elapsed_seconds(),
            self.call_elapsed_seconds,
        );
        self.appearance.begin_call_with_update(update, tween_clock);
        self.input.begin_call(accepts_input_replacement);
        self.gameplay_time.begin_call();
        self.audio.begin_call();
        if let Some(facts) = update {
            self.audio
                .advance_elapsed(self.call_elapsed_seconds, facts.host_elapsed_seconds);
        }
        self.video.begin_call();
        self.render_output.begin_call();
        self.http.begin_call();
        self.host.begin_call();
        self.session.begin_call();
        self.camera_view.begin_call();
        self.renderer_settings.begin_call();
        self.ui.begin_call(ui_binding);
        self.voxel_scene_presentation.begin_call();
        self.heightfield.begin_call();
        self.vegetation.begin_call();
        self.water_field.begin_call(update);
        self.implicit.begin_call();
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

    /// Ends a product call, successful or not. Every service keeps what the
    /// call did: there is no rollback. Returns the call's renderer work,
    /// applied to the presentation world. On an error the services still own
    /// the call's changes; only the remaining renderer work is lost, and the
    /// caller rebaselines renderers.
    pub fn finish_call(&mut self) -> Result<CsharpEngineCall, CsharpEngineServicesError> {
        if !std::mem::take(&mut self.in_call) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRODUCT_CALL",
                "no product call is open",
            ));
        }
        let input_mapping_replacement = self.input.take_call();
        let mut calls = ServiceCalls {
            implicit: self.implicit.take_call()?,
            presentation_world: std::mem::take(&mut self.presentation_world),
            appearance: self.appearance.take_staged_call(),
            audio: self.audio.take_staged_call()?,
            video: self.video.take_staged_call()?,
            render_output: self.render_output.take_call()?,
            camera_view: self.camera_view.take_staged_call()?,
            renderer_settings: self.renderer_settings.take_staged_call()?,
            ui: self.ui.finish_call(),
            voxel_scene_presentation: self.voxel_scene_presentation.take_staged_call()?,
            heightfield: self.heightfield.take_staged_call()?,
            vegetation: self.vegetation.take_staged_call()?,
        };
        let output = self.settle_call(&mut calls);
        self.presentation_world = calls.presentation_world;
        self.appearance.commit(calls.appearance);
        self.implicit.commit_call(calls.implicit);
        self.audio.commit(calls.audio);
        self.video.commit(calls.video);
        self.render_output.commit(calls.render_output);
        self.camera_view.commit(calls.camera_view);
        self.voxel_scene_presentation
            .commit_call(calls.voxel_scene_presentation);
        self.heightfield.commit_call(calls.heightfield);
        self.vegetation.commit_call(calls.vegetation);
        Ok(CsharpEngineCall {
            input_mapping_replacement,
            output: output?,
        })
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

    fn settle_call(
        &mut self,
        calls: &mut ServiceCalls,
    ) -> Result<CsharpEngineCallOutput, CsharpEngineServicesError> {
        if let Some(error) = calls.appearance.release_error.take() {
            return Err(error);
        }
        // Sky resources are owned and admitted by Appearance; what names one
        // the product released this call goes out again without it.
        calls
            .camera_view
            .restage_released_textures(&calls.appearance.sky_released);
        let mut sky_frame = crate::camera_view::environment_frame(
            &mut calls.camera_view,
            &mut calls.appearance,
            calls.renderer_settings.settings,
        )?;
        if let Some(handle) = calls.camera_view.unresolved_effect_shader.take() {
            self.camera_view.warn_unresolved_effect_shader(handle);
        }
        // Backdrop links resolve into their sessions' current frames every
        // call, so a world-origin rebase re-anchors them with no product call.
        let mut scene = self.camera_view.backdrop_operations(&calls.camera_view);
        // Decals placed this call fade on the presentation timeline from the
        // time it publishes; those whose fade has ended go.
        scene.extend(crate::camera_view::decal_operations(
            &mut calls.camera_view,
            &mut calls.appearance,
            calls.presentation_world.elapsed_seconds() + self.call_elapsed_seconds,
        )?);
        if !scene.is_empty() {
            match &mut sky_frame {
                Some(frame) => frame.ops.extend(scene),
                None => sky_frame = Some(render_model::RenderFrameDiff::from_ops(scene)),
            }
        }
        // A selection this call builds or drops the sessions' fields now; the
        // device's answer arrives with the next report.
        if let Some(settings) = calls.renderer_settings.settings {
            let traced = settings.ambient_occlusion.mode
                == render_model::AmbientOcclusionMode::DistanceField;
            self.fields_changed |= self.spatial.set_distance_fields(traced);
        }
        if std::mem::take(&mut self.fields_changed) {
            self.voxel_scene_presentation
                .refresh_all(&mut calls.voxel_scene_presentation)?;
        }
        // Backdrop presentations measure from where the camera stands in
        // the backdrop, under the links resolved above.
        let viewer = calls.camera_view.primary_camera().map(|(camera, world)| {
            crate::voxel_scene_presentation::PresentationViewer {
                world,
                backdrop: self.camera_view.backdrop_eye(camera, world),
            }
        });
        self.voxel_scene_presentation
            .settle_level_of_detail(&mut calls.voxel_scene_presentation, viewer)?;
        // Heightfields and vegetation fields focused on a camera measure
        // from where it stands now, in the backdrop under its link for one
        // drawn there. Vegetation takes in what its workers placed and
        // hands them more.
        let camera_view = &self.camera_view;
        let cameras = &calls.camera_view;
        let eye = |camera, backdrop| {
            let world = cameras.camera_position(camera)?;
            if backdrop {
                camera_view.backdrop_eye(camera, world)
            } else {
                Some(world)
            }
        };
        self.heightfield.settle(&mut calls.heightfield, eye)?;
        self.vegetation.settle(&mut calls.vegetation, eye)?;
        // Copies that collide stand in their sessions as their placements
        // land and their tiles come within reach.
        self.vegetation
            .settle_colliders(&mut calls.vegetation, &mut self.spatial);
        // Water fields take the time this call admitted and draw what their
        // workers last published.
        self.water_field.settle()?;
        let mut output = Self::take_raw_outputs(calls, sky_frame);
        // Water surfaces made before this call are removed ahead of its
        // Graphics work, which may release a material they drew with.
        let early = std::mem::take(&mut self.water_field.early);
        if !early.is_empty() {
            output.appearance.insert(
                0,
                CsharpAppearanceCallOutput::Frame(render_model::RenderFrameDiff::from_ops(early)),
            );
        }
        output.frames.append(&mut self.water_field.frames);
        // Terrain, vegetation and water stage what they draw as the call
        // settles, a tile a worker placed among it in the call that takes
        // it in: a call that brings any of them something new to draw is a
        // preparation batch, as one whose Graphics work does is
        // (`appearance::push_extra_frame`).
        if output
            .frames
            .iter()
            .any(|frame| frame.ops.iter().any(crate::appearance::draws_anew))
        {
            calls.appearance.join_preparation_batch();
        }
        for item in &mut output.appearance {
            match item {
                CsharpAppearanceCallOutput::Frame(frame) => {
                    *frame = calls
                        .presentation_world
                        .apply(std::mem::take(frame))
                        .map_err(presentation_world_error)?;
                }
                CsharpAppearanceCallOutput::Presentation(frame) => {
                    *frame = calls
                        .presentation_world
                        .apply_presentation(std::mem::take(frame))
                        .map_err(presentation_world_error)?;
                }
            }
        }
        for frame in &mut output.frames {
            *frame = calls
                .presentation_world
                .apply(std::mem::take(frame))
                .map_err(presentation_world_error)?;
        }
        for frame in &mut output.presentation {
            *frame = calls
                .presentation_world
                .apply_presentation(std::mem::take(frame))
                .map_err(presentation_world_error)?;
        }
        // A call's outputs take effect at the time the call starts and its
        // poses are evaluated at its end, so playback the call starts is
        // anchored at its start here too.
        calls
            .presentation_world
            .advance_elapsed(self.call_elapsed_seconds);
        // Every realizer draws the poses evaluated here, once, after the
        // call's other changes; output jobs below take them, and the ghost
        // plates this call captured take them too.
        let settled =
            crate::appearance::evaluate_poses(&mut calls.appearance, &calls.presentation_world);
        if !settled.poses.is_empty() {
            let poses = calls
                .presentation_world
                .apply(settled.poses)
                .map_err(presentation_world_error)?;
            output.frames.push(poses);
        }
        let presentation = output
            .appearance
            .iter_mut()
            .filter_map(|item| match item {
                CsharpAppearanceCallOutput::Presentation(frame) => Some(frame),
                CsharpAppearanceCallOutput::Frame(_) => None,
            })
            .chain(&mut output.presentation);
        for frame in presentation {
            calls.presentation_world.pose_captures(frame);
        }
        self.appearance.ingest_animation_realization_feedback(
            false,
            0,
            settled.completions.into_iter().map(|completion| {
                crate::appearance::AnimationRealizationFact::NaturalCompletion {
                    object_id: completion.object_id,
                    generation: completion.generation,
                    clip: completion.clip,
                }
            }),
        );
        output.render_output = self.render_output.settle(
            &mut calls.render_output,
            &calls.presentation_world,
            &calls.camera_view,
            &calls.appearance.state,
        );
        Ok(output)
    }

    pub fn seal_resource_selection(&mut self) {
        self.appearance.seal_resource_selection();
        self.audio.seal_resource_selection();
    }

    /// Committed retained-audio baseline (voices at their Engine cursors and
    /// bus state) for an in-process audio realization.
    pub fn audio_snapshot_frame(&self) -> render_presentation::PresentationFrameDiff {
        self.audio.snapshot_frame()
    }

    /// The committed video playback (its play op, if a clip is playing),
    /// for an in-process video realization.
    pub fn video_snapshot_frame(&self) -> render_presentation::PresentationFrameDiff {
        self.video.snapshot_frame()
    }

    /// The Engine presentation timeline the committed world has reached.
    pub fn presentation_elapsed_seconds(&self) -> f64 {
        self.presentation_world.elapsed_seconds()
    }

    /// The committed presentation world, for readings of the scene.
    pub fn presentation_world(&self) -> &render_presentation::PresentationWorld {
        &self.presentation_world
    }

    /// World-space origin of the committed graphics node published for an
    /// entity, for entity-attached audio emitters.
    pub fn entity_world_position(&self, entity: u64) -> Option<[f32; 3]> {
        self.presentation_world.entity_world_position(entity)
    }

    /// The committed camera/view composition, for a realization that needs
    /// the current listener without waiting for the next camera change.
    pub fn view_composition(&self) -> render_host_contracts::RendererViewComposition {
        self.camera_view.snapshot_composition()
    }

    /// Encoded bytes of an admitted audio clip, on the heap: shared without
    /// copying, or copied once from a container map for the realizer to hold.
    pub fn audio_clip_bytes(&self, identity: &str) -> Option<Arc<[u8]>> {
        self.audio
            .clip_by_identity(identity)
            .map(|clip| clip.shared_bytes().shared())
    }

    /// The spatial session the product named as the acoustic space: its
    /// scene, its air graph and its reverb level; `None` while none is
    /// named, or once that session is gone.
    pub fn audio_acoustic_space(&self) -> Option<crate::acoustics::AcousticWorld> {
        let space = self.audio.acoustic_space()?;
        let handle = NativeSpatialSessionHandle {
            value: space.session,
        };
        let source = self.spatial.collision_source();
        Some(crate::acoustics::AcousticWorld {
            scene: source.scene(handle).ok()?,
            air: source.air(handle).ok()?,
            reverb_level: space.reverb_level,
        })
    }

    /// Whether an audio clip is still admitted.
    pub fn has_audio_clip(&self, identity: &str) -> bool {
        self.audio.clip_by_identity(identity).is_some()
    }

    /// A retained renderer resource by identity, borrowed for an in-process
    /// renderer that reads the bytes while it holds the services.
    pub fn borrowed_renderer_resource(&self, identity: &str) -> Option<&CsharpRenderResource> {
        let resources = &self.appearance.state.render_resources;
        resources
            .by_identity(identity)
            .or_else(|| {
                resources
                    .recently_released()
                    .find(|resource| resource.resource() == identity)
            })
            .or_else(|| self.audio.clip_by_resource(identity))
            .or_else(|| {
                self.video
                    .render_resources()
                    .find(|resource| resource.resource() == identity)
            })
    }

    /// Every resource a renderer may read for this call's output, held for a
    /// renderer that applies it later on its own thread. The renderer reads
    /// no audio clip.
    pub fn held_renderer_resources(&self) -> crate::HeldRendererResources {
        let resources = &self.appearance.state.render_resources;
        crate::HeldRendererResources::new(
            resources.output_resources(),
            resources
                .recently_released()
                .chain(self.video.render_resources())
                .map(|resource| (resource.resource().to_owned(), resource.shared_bytes()))
                .collect(),
        )
    }

    /// Where every entity with a retained node is, as
    /// [`Self::entity_world_position`] answers for each.
    pub fn entity_world_positions(&self) -> std::collections::HashMap<u64, [f32; 3]> {
        self.presentation_world.entity_world_positions()
    }

    /// Every resource a renderer of the committed scene may ask for.
    pub fn renderer_resources(&self) -> impl Iterator<Item = &CsharpRenderResource> {
        self.appearance
            .state
            .render_resources
            .iter()
            .chain(self.appearance.state.render_resources.recently_released())
            .chain(self.audio.render_resources())
            .chain(self.video.render_resources())
    }

    /// Latest projection of every UI stream, bound to `binding`. A browser
    /// clears UI projections when its runtime binding changes, so a control
    /// fence republishes these without rebuilding the rest of the world.
    pub fn snapshot_ui_projections(
        &self,
        binding: RuntimeUiRuntimeBinding,
    ) -> Vec<runtime_ui::RuntimeUiProjectionEnvelope> {
        self.ui.snapshot_projections(binding)
    }

    /// Complete committed state for a fresh renderer. No product callback,
    /// projector reset, resource admission, or active publication occurs.
    pub fn snapshot_outputs(&self, binding: RuntimeUiRuntimeBinding) -> CsharpEngineCallOutput {
        let snapshot = self.presentation_world.snapshot();
        // Retained effect and media baselines are built from committed state
        // only here, for the fresh renderer that needs them.
        let mut presentation = self
            .presentation_world
            .with_retained_captures(self.appearance.snapshot_presentation());
        let audio = self.audio.snapshot_frame();
        if !audio.ops.is_empty() {
            presentation.push(audio);
        }
        let video = self.video.snapshot_frame();
        if !video.ops.is_empty() {
            presentation.push(video);
        }
        CsharpEngineCallOutput {
            render_output: Vec::new(),
            appearance: vec![CsharpAppearanceCallOutput::Frame(snapshot.frame)],
            frames: Vec::new(),
            view_composition: Some(self.camera_view.snapshot_composition()),
            ui: self.ui.snapshot_projections(binding),
            presentation,
        }
    }

    fn take_raw_outputs(
        call: &mut ServiceCalls,
        sky_frame: Option<render_model::RenderFrameDiff>,
    ) -> CsharpEngineCallOutput {
        let appearance = std::mem::take(&mut call.appearance.outputs)
            .into_iter()
            .map(|output| match output {
                crate::appearance::RuntimeAppearanceCallOutput::Frame(frame) => {
                    CsharpAppearanceCallOutput::Frame(frame)
                }
                crate::appearance::RuntimeAppearanceCallOutput::Presentation(frame) => {
                    CsharpAppearanceCallOutput::Presentation(frame)
                }
            })
            .collect::<Vec<_>>();
        // Heightfield nodes made before this call go ahead of its Graphics
        // work, which may release a material they drew with.
        let mut early = std::mem::take(&mut call.heightfield.early);
        early.append(&mut call.vegetation.early);
        let appearance = if early.is_empty() {
            appearance
        } else {
            std::iter::once(CsharpAppearanceCallOutput::Frame(
                render_model::RenderFrameDiff::from_ops(early),
            ))
            .chain(appearance)
            .collect()
        };
        let mut frames = Vec::new();
        frames.extend(sky_frame);
        frames.append(&mut call.voxel_scene_presentation.frames);
        frames.append(&mut call.heightfield.frames);
        frames.append(&mut call.vegetation.frames);
        CsharpEngineCallOutput {
            render_output: Vec::new(),
            appearance,
            frames,
            view_composition: call.camera_view.take_composition(),
            ui: std::mem::take(&mut call.ui),
            presentation: call
                .audio
                .frame
                .take()
                .into_iter()
                .chain(call.video.frame.take())
                .collect(),
        }
    }
}

impl CsharpEngineCall {
    pub fn take_output(&mut self) -> CsharpEngineCallOutput {
        std::mem::take(&mut self.output)
    }

    pub fn take_input_mapping_replacement(
        &mut self,
    ) -> Option<runtime_input::CompiledInputMappings> {
        self.input_mapping_replacement.take()
    }
}

fn presentation_world_error(
    error: render_presentation::PresentationWorldError,
) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_PRESENTATION_WORLD", error.to_string())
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

#[derive(Clone, Debug)]
pub struct CsharpEngineServicesError {
    code: &'static str,
    detail: String,
}

impl CsharpEngineServicesError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
    pub const fn code(&self) -> &'static str {
        self.code
    }
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl std::fmt::Display for CsharpEngineServicesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}
impl std::error::Error for CsharpEngineServicesError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn a_body_warning_is_published_when_the_resource_is_first_staged_not_per_open() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::from([(
                "broken.png".to_owned(),
                crate::ContentBytes::from(&b"not a png"[..]),
            )]),
            None,
            sink.clone(),
        )
        .unwrap();
        services.begin_call(binding());
        let api = services.api();
        let open = || {
            let mut texture = NativeRenderResourceInfo::default();
            assert_eq!(
                unsafe {
                    (api.graphics.open_resource)(
                        api.graphics.context,
                        &crate::appearance::tests::resource_request("broken.png"),
                        &mut texture,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            texture
        };
        let (first, second) = (open(), open());
        assert_eq!(first.handle.value, second.handle.value);
        let warnings = sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "RENDER_RESOURCE_TEXTURE_HEADER")
            .count();
        assert_eq!(warnings, 1, "one warning for one staged body");
    }

    #[test]
    fn settlement_builds_no_effect_or_media_baseline_until_a_snapshot_reads_it() {
        use crate::appearance::{
            GRAPHICS_SNAPSHOT_READS, MEDIA_SNAPSHOT_READS, RESOURCE_INVENTORY_READS,
        };
        let billboards = |services: &EngineServiceSet| {
            services
                .snapshot_outputs(binding())
                .presentation
                .iter()
                .flat_map(|frame| &frame.ops)
                .filter(|op| matches!(op, render_presentation::PresentationOp::Billboard { .. }))
                .count()
        };
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::from([(
                "sky.png".to_owned(),
                crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
            )]),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        GRAPHICS_SNAPSHOT_READS.with(|c| c.set(0));
        MEDIA_SNAPSHOT_READS.with(|c| c.set(0));
        services.begin_call(binding());
        let api = services.api();
        let mut texture = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request("sky.png"),
                    &mut texture,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let key = b"status";
        let text = b"Ready";
        let font = b"sans-serif";
        let empty = NativeUtf8Slice {
            bytes: std::ptr::null(),
            len: 0,
        };
        let slice = |value: &[u8]| NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        };
        let anchor = NativePresentationAnchor {
            kind: NativePresentationAnchorKind::World,
            position: NativeVec3::default(),
            entity: 0,
            offset: NativeVec3::default(),
        };
        let color = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let billboard = services
            .appearance
            .presentation_create_billboard(&NativePresentationBillboardDescriptor {
                logical_id: 7,
                anchor,
                content_kind: NativeBillboardContentKind::Text,
                localization_key: slice(key),
                fallback_text: slice(text),
                value: empty,
                unit_key: empty,
                fallback_unit: empty,
                texture: NativeRenderResourceReference::default(),
                font_kind: NativePresentationFontKind::System,
                font_asset: NativeRenderResourceReference::default(),
                font_family: slice(font),
                height_pixels: 16.0,
                color,
                background: NativeColor::default(),
                max_distance: 100.0,
                layer: NativePresentationBillboardLayer::AlwaysOnTop,
                visible: true,
            })
            .expect("text billboard");
        services.finish_call().unwrap();
        // Creating a retained billboard changes appearance state, but
        // settlement no longer rebuilds the effect or media baselines.
        GRAPHICS_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 0));
        MEDIA_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 0));
        RESOURCE_INVENTORY_READS.with(|c| c.set(0));
        for _ in 0..3 {
            services.begin_update_call(
                binding(),
                NativeProductUpdateFacts {
                    lifecycle_state: NativeProductLifecycleState::Running,
                    generation: 1,
                    control_revision: 1,
                    observed_host_time_nanoseconds: 0,
                    simulation_step: 1,
                    fixed_step_hz: 60,
                    admitted_step_count: 1,
                    dropped_step_count: 0,
                    fixed_delta_seconds: 1.0 / 60.0,
                    gameplay_time_selected: false,
                    gameplay_rate: 1.0,
                    gameplay_advance_remaining_steps: 0,
                    host_elapsed_seconds: 0.0,
                },
            );
            services.finish_call().unwrap();
        }
        GRAPHICS_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 0));
        MEDIA_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 0));
        RESOURCE_INVENTORY_READS.with(|c| assert_eq!(c.get(), 0));
        // A fresh attachment builds them once, from committed state.
        assert_eq!(billboards(&services), 1);
        GRAPHICS_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 1));
        MEDIA_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 2));
        services.begin_call(binding());
        services
            .appearance
            .presentation_destroy_billboard(billboard)
            .unwrap();
        services.finish_call().unwrap();
        GRAPHICS_SNAPSHOT_READS.with(|c| assert_eq!(c.get(), 1));
        assert_eq!(billboards(&services), 0);
    }

    #[test]
    fn a_gameplay_time_request_survives_a_failed_call_settlement() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        services.set_gameplay_time(60, runtime_lifecycle::GameplayTime::default());
        services.begin_call(binding());
        let api = services.api();
        let mut readout = NativeGameplayTimeReadout::default();
        let mut error = crate::operation_diagnostics::empty_receipt();
        let status = unsafe {
            (api.gameplay_time.select_rate)(
                api.gameplay_time.context,
                &NativeGameplayTimeRateRequest { rate: 0.0 },
                &mut readout,
                &mut error,
            )
        };
        assert_eq!(status, ABI_OK, "the product sees its hold succeed");
        services.appearance.fail_settlement_for_test();
        assert!(services.finish_call().is_err());
        assert_eq!(
            services.take_gameplay_time_request(),
            Some(crate::GameplayTimeRequest::Rate(
                runtime_lifecycle::GameplayRate::HOLD
            ))
        );
        // Taken once; the next call starts with nothing staged.
        assert_eq!(services.take_gameplay_time_request(), None);
    }

    #[test]
    fn world_presentation_time_advances_only_with_admitted_steps() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        let update = |services: &mut EngineServiceSet, step: u64, steps: u32| {
            services.begin_update_call(
                binding(),
                NativeProductUpdateFacts {
                    lifecycle_state: NativeProductLifecycleState::Running,
                    generation: 1,
                    control_revision: 1,
                    observed_host_time_nanoseconds: 0,
                    simulation_step: step,
                    fixed_step_hz: 60,
                    admitted_step_count: steps,
                    dropped_step_count: 0,
                    fixed_delta_seconds: 1.0 / 60.0,
                    gameplay_time_selected: true,
                    gameplay_rate: 0.0,
                    gameplay_advance_remaining_steps: 0,
                    host_elapsed_seconds: 1.0 / 60.0,
                },
            );
            services.finish_call().unwrap();
        };
        // Held: updates without steps, however much host time passes, add
        // no world time (animation, particles, shader time, audio cursors).
        for _ in 0..600 {
            update(&mut services, 0, 0);
        }
        assert_eq!(services.presentation_elapsed_seconds(), 0.0);
        // A two-second advance, step by step and in catch-up batches,
        // counts every admitted step exactly once.
        for step in 0..60 {
            update(&mut services, step, 1);
        }
        for batch in 0..15 {
            update(&mut services, 60 + batch * 4, 4);
        }
        assert!((services.presentation_elapsed_seconds() - 2.0).abs() < 1e-9);
    }

    /// A portrait plays on unscaled host time: with gameplay time held, so
    /// that updates admit no steps and world time stands still, it still
    /// blinks and talks, as in paused dialogue.
    #[test]
    fn a_portrait_blinks_and_talks_while_gameplay_time_is_held() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            crate::appearance::characters_content_for_test(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        let held = NativeProductUpdateFacts {
            lifecycle_state: NativeProductLifecycleState::Running,
            generation: 1,
            control_revision: 1,
            observed_host_time_nanoseconds: 0,
            simulation_step: 0,
            fixed_step_hz: 60,
            admitted_step_count: 0,
            dropped_step_count: 0,
            fixed_delta_seconds: 1.0 / 60.0,
            gameplay_time_selected: true,
            gameplay_rate: 0.0,
            gameplay_advance_remaining_steps: 0,
            host_elapsed_seconds: 0.05,
        };
        services.begin_update_call(binding(), held);
        crate::appearance::portrait_for_test(&mut services.appearance);
        services.finish_call().unwrap();
        let (blink, open) = (0, 2);
        let mut blinked = false;
        let (mut low, mut high) = (1.0f32, 0.0f32);
        for _ in 0..60 {
            services.begin_update_call(binding(), held);
            let mut call = services.finish_call().unwrap();
            let output = call.take_output();
            for op in output.frames.iter().flat_map(|frame| &frame.ops) {
                if let render_model::RenderDiff::SetEvaluatedPose { pose, .. } = op {
                    blinked |= pose.morph_weights[blink] > 0.9;
                    low = low.min(pose.morph_weights[open]);
                    high = high.max(pose.morph_weights[open]);
                }
            }
        }
        assert_eq!(services.presentation_elapsed_seconds(), 0.0);
        assert!(blinked, "it blinks within three seconds held");
        assert!(high - low > 0.3, "its mouth moves held: {low}..{high}");
    }

    /// A ghost plate created in the call that publishes its animated source
    /// captures the source in the pose that call evaluated, as the live
    /// source draws it after the call, not at rest (R10222-2).
    #[test]
    fn a_ghost_plate_of_a_source_published_in_its_call_takes_the_calls_pose() {
        let mut content = BTreeMap::new();
        content.insert(
            "body.glb".to_owned(),
            crate::ContentBytes::from(
                &include_bytes!("../../../../fixtures/csharp-joint-attachments/content/body.glb")[..],
            ),
        );
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            content,
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        services.begin_update_call(
            binding(),
            NativeProductUpdateFacts {
                lifecycle_state: NativeProductLifecycleState::Running,
                generation: 1,
                control_revision: 1,
                observed_host_time_nanoseconds: 0,
                simulation_step: 1,
                fixed_step_hz: 60,
                admitted_step_count: 6,
                dropped_step_count: 0,
                fixed_delta_seconds: 1.0 / 60.0,
                gameplay_time_selected: true,
                gameplay_rate: 1.0,
                gameplay_advance_remaining_steps: 0,
                host_elapsed_seconds: 0.1,
            },
        );
        let (instance, _) = crate::appearance::character_for_test(&mut services.appearance);
        let api = services.api();
        let clip = b"run";
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let status = unsafe {
            (api.animation.set_playback)(
                api.animation.context,
                &NativeAnimationPlaybackRequest {
                    instance,
                    kind: NativeAnimationPlaybackKind::Sample,
                    clip: NativeUtf8Slice {
                        bytes: clip.as_ptr(),
                        len: clip.len(),
                    },
                    loop_mode: NativeAnimationLoopMode::Repeat,
                    speed: 1.0,
                    weight: 1.0,
                    restart: true,
                    fade_seconds: 0.0,
                    has_fade: false,
                    normalized_time: 0.5,
                },
                &mut error,
            )
        };
        assert_eq!(status, ABI_OK);
        services
            .appearance
            .presentation_create_ghost_plate(crate::appearance::tests::ghost_plate_request(7))
            .expect("a ghost plate of the character");
        let mut call = services.finish_call().unwrap();
        let output = call.take_output();
        let posed = |ops: &[render_model::RenderDiff]| {
            ops.iter()
                .filter_map(|op| match op {
                    render_model::RenderDiff::SetEvaluatedPose { handle, pose } => {
                        Some((*handle, pose.clone()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let drawn = posed(output.frames.last().map_or(&[], |frame| &frame.ops));
        assert_eq!(drawn.len(), 1, "the character is posed");
        let captured_of = |frames: &mut dyn Iterator<
            Item = &render_presentation::PresentationFrameDiff,
        >| {
            frames
                .flat_map(|frame| &frame.ops)
                .find_map(|op| match op {
                    render_presentation::PresentationOp::GhostPlate {
                        op: render_presentation::GhostPlateProjectionOp::Create { descriptor, .. },
                        ..
                    } => descriptor.captured_scene.clone(),
                    _ => None,
                })
                .expect("a captured scene")
        };
        let sent = captured_of(&mut output.appearance.iter().filter_map(|item| match item {
            CsharpAppearanceCallOutput::Presentation(frame) => Some(frame),
            CsharpAppearanceCallOutput::Frame(_) => None,
        }));
        assert_eq!(posed(&sent.ops), drawn, "the plate takes the call's pose");
        // A renderer built anew takes the same capture.
        let baseline = services.snapshot_outputs(binding());
        let retained = captured_of(&mut baseline.presentation.iter());
        assert_eq!(posed(&retained.ops), drawn);
    }

    /// A call's playback takes effect at the call's start, and its poses are
    /// evaluated once at its end, retained with the world and handed to
    /// realizers with the call's changes.
    #[test]
    fn playback_takes_effect_at_the_calls_start_and_is_posed_at_its_end() {
        let mut content = BTreeMap::new();
        content.insert(
            "body.glb".to_owned(),
            crate::ContentBytes::from(
                &include_bytes!("../../../../fixtures/csharp-joint-attachments/content/body.glb")[..],
            ),
        );
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            content,
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        services.begin_update_call(
            binding(),
            NativeProductUpdateFacts {
                lifecycle_state: NativeProductLifecycleState::Running,
                generation: 1,
                control_revision: 1,
                observed_host_time_nanoseconds: 0,
                simulation_step: 1,
                fixed_step_hz: 60,
                admitted_step_count: 6,
                dropped_step_count: 0,
                fixed_delta_seconds: 1.0 / 60.0,
                gameplay_time_selected: true,
                gameplay_rate: 1.0,
                gameplay_advance_remaining_steps: 0,
                host_elapsed_seconds: 0.1,
            },
        );
        let (instance, _) = crate::appearance::character_for_test(&mut services.appearance);
        let api = services.api();
        let clip = b"idle";
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let status = unsafe {
            (api.animation.set_playback)(
                api.animation.context,
                &NativeAnimationPlaybackRequest {
                    instance,
                    kind: NativeAnimationPlaybackKind::Play,
                    clip: NativeUtf8Slice {
                        bytes: clip.as_ptr(),
                        len: clip.len(),
                    },
                    loop_mode: NativeAnimationLoopMode::Repeat,
                    speed: 1.0,
                    weight: 1.0,
                    restart: true,
                    fade_seconds: 0.0,
                    has_fade: false,
                    normalized_time: 0.0,
                },
                &mut error,
            )
        };
        assert_eq!(status, ABI_OK);
        let mut call = services.finish_call().unwrap();
        assert!((services.presentation_elapsed_seconds() - 0.1).abs() < 1e-9);
        let evaluated = |ops: &[render_model::RenderDiff]| {
            ops.iter()
                .filter_map(|op| match op {
                    render_model::RenderDiff::SetEvaluatedPose { pose, .. } => Some(pose.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let output = call.take_output();
        let sent = evaluated(output.frames.last().map_or(&[], |frame| &frame.ops));
        assert_eq!(sent.len(), 1, "the call's pose goes last");
        assert_eq!(sent[0].seconds, 0.1);
        let retained = evaluated(&services.presentation_world().snapshot().frame.ops);
        assert_eq!(retained, sent, "the world retains the pose");
        let offset = services
            .presentation_world()
            .snapshot()
            .frame
            .ops
            .iter()
            .find_map(|op| match op {
                render_model::RenderDiff::CreateAnimatedMeshInstance { instance, .. } => {
                    match &instance.playback {
                        Some(render_model::AnimatedMeshPlaybackCommand::Play {
                            start_offset_seconds,
                            ..
                        }) => *start_offset_seconds,
                        _ => None,
                    }
                }
                _ => None,
            })
            .expect("the retained instance plays");
        assert!(
            (offset - 0.1).abs() < 1e-9,
            "idle started at the call's start, so it is 0.1 s in: {offset}"
        );
    }

    #[test]
    fn refused_audio_and_graphics_calls_retain_their_own_reason_until_exact_release() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        services.begin_call(binding());
        let api = services.api();
        let mut audio_error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let mut graphics_error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let mut voice = NativeAudioVoiceHandle::default();
        let request = NativeAudioSourceDescriptor {
            clip: NativeAudioClipHandle { value: 99 },
            bus: NativeAudioBus::Sfx,
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            spatial_blend: 0.0,
            max_distance: 1.0,
            rolloff: NativeAudioRolloff::Linear,
            pan: 0.0,
            emitter_kind: NativeAudioEmitterKind::Global2d,
            position: NativeVec3::default(),
            entity: 0,
            offset: NativeVec3::default(),
            acoustics: NativeAudioAcoustics::World,
        };
        assert_eq!(
            unsafe {
                (api.audio.create_voice)(api.audio.context, &request, &mut voice, &mut audio_error)
            },
            0
        );
        assert_eq!(
            unsafe {
                (api.graphics.destroy_sprite_atlas)(
                    api.graphics.context,
                    NativeSpriteAtlasHandle { value: 99 },
                    &mut graphics_error,
                )
            },
            0
        );
        for (receipt, code, detail) in [
            (
                &audio_error,
                "CSHARP_AUDIO_CLIP_HANDLE",
                "audio clip handle is not admitted",
            ),
            (
                &graphics_error,
                "CSHARP_SPRITE_ATLAS_HANDLE",
                "sprite atlas is not live",
            ),
        ] {
            assert_eq!(receipt.diagnostics_len, 1);
            let diagnostic = unsafe { &*receipt.diagnostics };
            assert_eq!(
                unsafe { borrowed_utf8(diagnostic.code.bytes, diagnostic.code.len, "code") }
                    .unwrap(),
                code
            );
            assert_eq!(
                unsafe {
                    borrowed_utf8(diagnostic.message.bytes, diagnostic.message.len, "message")
                }
                .unwrap(),
                detail
            );
        }
    }
    use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};

    fn binding() -> RuntimeUiRuntimeBinding {
        RuntimeUiRuntimeBinding::new(
            RuntimeInstanceId::new(1),
            RuntimeGeneration::new(1),
            RuntimeControlRevision::new(1),
        )
    }

    /// A service set publishing its diagnostics to `sink`.
    fn services_warning_to(sink: &RuntimeDiagnosticsSink) -> EngineServiceSet {
        EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            sink.clone(),
        )
        .expect("service set")
    }

    /// The codes `sink` was warned of, in order.
    fn warned(sink: &RuntimeDiagnosticsSink) -> Vec<String> {
        sink.snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect()
    }

    fn navigation_request(
        session: NativeSpatialSessionHandle,
        cells: &[NativePlanarNavCell],
        chunk_size: u32,
    ) -> NativeNavigationReplaceRequest {
        NativeNavigationReplaceRequest {
            session,
            config: NativePlanarNavConfig {
                grid_id: 1,
                cell_size: 1.0,
                chunk_size,
                max_step_cells: 1,
            },
            cells: cells.as_ptr(),
            cells_len: cells.len(),
        }
    }

    #[test]
    fn sky_background_publishes_its_texture_before_selection_and_rebuilds_on_attach() {
        let mut content = BTreeMap::new();
        content.insert(
            "sky.png".to_owned(),
            crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
        );
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            content,
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");

        services.begin_call(binding());
        let api = services.api();
        let mut texture = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request("sky.png"),
                    &mut texture,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.camera_view.set_sky_background)(
                    api.camera_view.context,
                    texture.handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut staged = services.finish_call().expect("sky call");
        let output = staged.take_output();
        assert!(matches!(
            output.frames[0].ops.as_slice(),
            [
                render_model::RenderDiff::DefineTexture { texture: defined },
                render_model::RenderDiff::SetSkyBackground { background: Some(background) },
            ] if defined.id == background.texture
                && defined.payload.is_some()
                && defined.identity.is_some()
        ));

        let attachment_output = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment_output.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(matches!(
            frame.ops.as_slice(),
            [
                render_model::RenderDiff::DefineTexture { texture: defined },
                render_model::RenderDiff::SetSkyBackground { background: Some(background) },
            ] if defined.id == background.texture
        ));

        // Re-selecting the same retained texture cannot emit a stale version
        // update or advance the canonical graphics frontier.
        let frontier = services.renderer_publication_frontiers();
        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.set_sky_background)(
                    api.camera_view.context,
                    texture.handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut call = services.finish_call().unwrap();
        assert!(call
            .take_output()
            .frames
            .iter()
            .all(|frame| frame.ops.is_empty()));
        assert_eq!(services.renderer_publication_frontiers(), frontier);

        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.set_sky_background)(
                    api.camera_view.context,
                    NativeRenderResourceHandle { value: u64::MAX },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK,
            "camera staging cannot inspect Appearance-owned handles"
        );
        // A sky naming a texture the Engine does not hold draws the default
        // sky, as one released under it does.
        let mut call = services
            .finish_call()
            .expect("an unknown sky texture is not an error");
        assert!(!call
            .take_output()
            .frames
            .iter()
            .any(|frame| frame.ops.iter().any(|op| matches!(
                op,
                render_model::RenderDiff::SetSkyBackground {
                    background: Some(_)
                }
            ))));

        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.set_background_color)(
                    api.camera_view.context,
                    &NativeSetBackgroundColorRequest {
                        color: NativeColor {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        },
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut colored = services.finish_call().expect("background color");
        let colored_output = colored.take_output();
        assert!(matches!(
            colored_output.frames[0].ops.as_slice(),
            [render_model::RenderDiff::SetBackgroundColor { color }]
                if *color == [0.0, 0.0, 0.0, 1.0]
        ));

        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.clear_sky_background)(
                    api.camera_view.context,
                    &NativeClearSkyBackgroundRequest::default(),
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut cleared = services.finish_call().expect("clear sky");
        let cleared_output = cleared.take_output();
        assert!(matches!(
            cleared_output.frames[0].ops.as_slice(),
            [render_model::RenderDiff::SetSkyBackground { background: None }]
        ));
    }

    /// A sky texture something else still holds: released by the product,
    /// the sky drops it in that call, and the holder's release frees it
    /// later without the committed sky ever naming it.
    #[test]
    fn a_held_sky_texture_released_leaves_the_sky_in_the_same_call() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::from([(
                "sky.png".to_owned(),
                crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
            )]),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        let mut world = render_presentation::PresentationWorld::default();
        let mut finish = |services: &mut EngineServiceSet| {
            let mut call = services.finish_call().expect("call");
            let ops: Vec<_> = call
                .take_output()
                .frames
                .into_iter()
                .inspect(|frame| {
                    world.apply(frame.clone()).expect("the world applies it");
                })
                .flat_map(|frame| frame.ops)
                .collect();
            ops
        };
        services.begin_call(binding());
        let api = services.api();
        let mut texture = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request("sky.png"),
                    &mut texture,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let frames = [NativeSpriteAtlasFrame {
            frame_id: 1,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        }];
        let mut atlas = NativeSpriteAtlasHandle::default();
        assert_eq!(
            unsafe {
                (api.graphics.create_sprite_atlas)(
                    api.graphics.context,
                    &NativeSpriteAtlasCreateRequest {
                        texture: texture.handle,
                        frames: frames.as_ptr(),
                        frames_len: frames.len(),
                    },
                    &mut atlas,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.camera_view.set_sky_background)(
                    api.camera_view.context,
                    texture.handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        finish(&mut services);

        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.graphics.destroy_resource)(
                    api.graphics.context,
                    texture.handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let ops = finish(&mut services);
        assert!(
            ops.contains(&render_model::RenderDiff::SetSkyBackground { background: None }),
            "{ops:?}"
        );
        assert!(!ops
            .iter()
            .any(|op| matches!(op, render_model::RenderDiff::ReleaseTexture { .. })));

        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.graphics.destroy_sprite_atlas)(
                    api.graphics.context,
                    atlas,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let ops = finish(&mut services);
        assert!(
            !ops.iter()
                .any(|op| matches!(op, render_model::RenderDiff::SetSkyBackground { .. })),
            "{ops:?}"
        );
        assert!(!world.snapshot().frame.ops.iter().any(|op| matches!(
            op,
            render_model::RenderDiff::SetSkyBackground {
                background: Some(_)
            }
        )));
    }

    /// Views of the textures the camera view names, for the swap tests: a
    /// service set whose content holds `count` distinct textures per kind
    /// and an image effect's shader, and the world its calls build.
    struct ViewTextureScene {
        services: EngineServiceSet,
        sink: RuntimeDiagnosticsSink,
        world: render_presentation::PresentationWorld,
        /// Every op each call published, appearance frames first, as the
        /// runtime applies them.
        published: Vec<render_model::RenderDiff>,
    }

    const VIEW_TEXTURE_KINDS: [&str; 4] = ["sky", "moon", "decal", "effect"];

    impl ViewTextureScene {
        fn new(count: usize) -> Self {
            let mut content = BTreeMap::from([(
                "effect.wgsl".to_owned(),
                crate::ContentBytes::from(b"fn effect() {}".as_slice()),
            )]);
            for index in 0..count {
                content.insert(
                    format!("effect-{index}.wgsl"),
                    crate::ContentBytes::from(format!("fn effect_{index}() {{}}").into_bytes()),
                );
            }
            // Each file is its own body: a byte after the image's end sets
            // it apart without changing the image.
            let mut body = 0u8;
            for kind in VIEW_TEXTURE_KINDS {
                for index in 0..count {
                    body += 1;
                    let bytes = [crate::appearance::tests::RGBA_PNG, &[body]].concat();
                    content.insert(
                        format!("{kind}-{index}.png"),
                        crate::ContentBytes::from(bytes),
                    );
                }
            }
            let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
            Self {
                services: EngineServiceSet::new(
                    parse_runtime_appearance_catalog(None).expect("default catalog"),
                    content,
                    None,
                    sink.clone(),
                )
                .expect("service set"),
                sink,
                world: render_presentation::PresentationWorld::default(),
                published: Vec::new(),
            }
        }

        fn open(&mut self, path: &str) -> NativeRenderResourceHandle {
            let api = self.services.api();
            let request = NativeRenderResourceRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                ..crate::appearance::tests::resource_request("")
            };
            let mut info = NativeRenderResourceInfo::default();
            assert_eq!(
                unsafe {
                    (api.graphics.open_resource)(
                        api.graphics.context,
                        &request,
                        &mut info,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK,
                "{path}"
            );
            info.handle
        }

        /// Ends the call and applies what it published to the world.
        fn finish(&mut self) {
            let mut call = self.services.finish_call().expect("call");
            let output = call.take_output();
            let frames = output
                .appearance
                .into_iter()
                .filter_map(|output| match output {
                    CsharpAppearanceCallOutput::Frame(frame) => Some(frame),
                    CsharpAppearanceCallOutput::Presentation(_) => None,
                })
                .chain(output.frames);
            for frame in frames {
                self.world
                    .apply(frame.clone())
                    .expect("the world applies it");
                self.published.extend(frame.ops);
            }
        }

        /// The shaders the world defines: what a renderer applying the same
        /// frames holds.
        fn defined_shaders(&self) -> Vec<String> {
            self.world
                .snapshot()
                .frame
                .ops
                .into_iter()
                .filter_map(|op| match op {
                    render_model::RenderDiff::DefineShader { shader } => Some(shader.id),
                    _ => None,
                })
                .collect()
        }

        /// The textures the world defines: what a renderer applying the
        /// same frames holds.
        fn defined_textures(&self) -> Vec<String> {
            self.world
                .snapshot()
                .frame
                .ops
                .into_iter()
                .filter_map(|op| match op {
                    render_model::RenderDiff::DefineTexture { texture } => Some(texture.id),
                    _ => None,
                })
                .collect()
        }
    }

    fn view_texture_reference(handle: NativeRenderResourceHandle) -> NativeRenderResourceReference {
        NativeRenderResourceReference {
            value: handle.value,
        }
    }

    fn image_effect_request(
        shader: NativeRenderResourceHandle,
        texture: NativeRenderResourceHandle,
    ) -> NativeImageEffectRequest {
        NativeImageEffectRequest {
            shader: view_texture_reference(shader),
            parameter_0: NativeVec4::default(),
            parameter_1: NativeVec4::default(),
            parameter_2: NativeVec4::default(),
            parameter_3: NativeVec4::default(),
            texture_a: view_texture_reference(texture),
            texture_b: NativeRenderResourceReference::default(),
        }
    }

    fn set_image_effect(services: &mut EngineServiceSet, request: NativeImageEffectRequest) {
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.set_image_effect)(
                    api.camera_view.context,
                    &request,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
    }

    /// A product that swaps its sky, a moon, its decal atlas and an image
    /// effect's texture region by region, releasing each texture it is
    /// done with, leaves the renderer holding only the textures it draws:
    /// the camera view's textures go with their resources (#11599).
    #[test]
    fn swapped_view_textures_are_released_with_their_resources() {
        const SWAPS: usize = 5;
        let mut scene = ViewTextureScene::new(SWAPS);
        scene.services.begin_call(binding());
        let shader = scene.open("effect.wgsl");
        scene.finish();
        let mut previous: Vec<NativeRenderResourceHandle> = Vec::new();
        let mut counts = Vec::new();
        for swap in 0..SWAPS {
            scene.services.begin_call(binding());
            let [sky, moon, decal, effect] =
                VIEW_TEXTURE_KINDS.map(|kind| scene.open(&format!("{kind}-{swap}.png")));
            let api = scene.services.api();
            unsafe {
                assert_eq!(
                    (api.camera_view.set_sky_background)(
                        api.camera_view.context,
                        sky,
                        std::ptr::null_mut(),
                    ),
                    ABI_OK
                );
                assert_eq!(
                    (api.camera_view.set_decal_atlas)(
                        api.camera_view.context,
                        &NativeDecalAtlasRequest {
                            color: view_texture_reference(decal),
                            normals: NativeRenderResourceReference::default(),
                            emission: NativeRenderResourceReference::default(),
                        },
                        std::ptr::null_mut(),
                    ),
                    ABI_OK
                );
            }
            set_image_effect(&mut scene.services, image_effect_request(shader, effect));
            set_moon(&mut scene.services, textured_moon(0, 1.0, moon, 0.0));
            for texture in std::mem::replace(&mut previous, vec![sky, moon, decal, effect]) {
                release(&mut scene.services, texture);
            }
            scene.finish();
            counts.push(scene.defined_textures().len());
        }
        assert_eq!(
            counts,
            [VIEW_TEXTURE_KINDS.len(); SWAPS],
            "textures the world holds after each swap"
        );
    }

    /// Decals in one view each name their own atlas: each publishes the
    /// texture ids it samples, defined with their resources. A texture
    /// released under a decal goes with a warning, and the decal is
    /// republished without it, its fade kept (#11971).
    #[test]
    fn decals_name_their_own_atlases_and_a_released_one_republishes_them_without_it() {
        let mut scene = ViewTextureScene::new(3);
        scene.services.begin_call(binding());
        let scorch = scene.open("decal-0.png");
        let sigil = scene.open("decal-1.png");
        let camera = scene.open("decal-2.png");
        let api = scene.services.api();
        // The camera's atlas is another image, which a decal whose own
        // image goes must not take up.
        assert_eq!(
            unsafe {
                (api.camera_view.set_decal_atlas)(
                    api.camera_view.context,
                    &NativeDecalAtlasRequest {
                        color: view_texture_reference(camera),
                        normals: NativeRenderResourceReference::default(),
                        emission: view_texture_reference(camera),
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        for (id, texture, life) in [(1, scorch, 5.0), (2, sigil, 0.0)] {
            let request = NativeDecalRequest {
                atlas: NativeDecalAtlasRequest {
                    color: view_texture_reference(texture),
                    normals: NativeRenderResourceReference::default(),
                    emission: view_texture_reference(texture),
                },
                ..decal_request(id, life, 1.0)
            };
            assert_eq!(
                unsafe {
                    (api.camera_view.set_decal)(
                        api.camera_view.context,
                        &request,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
        }
        scene.finish();
        let defined = scene.defined_textures();
        assert_eq!(
            defined.len(),
            3,
            "each decal's own texture and the camera's"
        );
        let atlases: Vec<_> = scene
            .published
            .iter()
            .filter_map(|op| match op {
                render_model::RenderDiff::SetDecal { id, decal } => {
                    Some((*id, decal.atlas.clone().expect("its own atlas")))
                }
                _ => None,
            })
            .collect();
        assert_eq!(atlases.len(), 2);
        assert_ne!(atlases[0].1.color, atlases[1].1.color);
        assert_eq!(atlases[0].1.emission, atlases[0].1.color);
        assert!(atlases
            .iter()
            .all(|(_, atlas)| defined.contains(atlas.color.as_ref().expect("a colour"))));
        let faded = |published: &[render_model::RenderDiff]| {
            published.iter().find_map(|op| match op {
                render_model::RenderDiff::SetDecal { id: 1, decal } => Some(decal.clone()),
                _ => None,
            })
        };
        let first = faded(&scene.published).expect("decal 1");
        assert!(first.fade_end > 0.0);

        scene.published.clear();
        scene.services.begin_call(binding());
        release(&mut scene.services, scorch);
        scene.finish();
        let warnings = scene
            .sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
            .count();
        assert_eq!(warnings, 1);
        let again = faded(&scene.published).expect("decal 1 republished");
        assert_eq!(
            again.atlas,
            Some(render_model::DecalAtlasDescriptor {
                color: None,
                normals: None,
                emission: None,
            }),
            "its own atlas, without the texture that went, not the camera's"
        );
        assert_eq!(
            (again.fade_start, again.fade_end),
            (first.fade_start, first.fade_end)
        );
        assert!(scene
            .published
            .contains(&render_model::RenderDiff::ReleaseTexture {
                id: atlases[0].1.color.clone().expect("a colour")
            }));
        let defined = scene.defined_textures();
        assert_eq!(defined.len(), 2, "the sigil's and the camera's");
        assert!(defined.contains(atlases[1].1.color.as_ref().expect("a colour")));
    }

    /// An image effect's texture released while the effect samples it goes
    /// with a warning, as the sky's does: the release call republishes the
    /// effect without it and the renderer lets it go, so the committed
    /// effect never names a texture the Engine released (#11599).
    #[test]
    fn an_image_effect_texture_released_under_the_effect_goes_with_a_warning() {
        let mut scene = ViewTextureScene::new(1);
        scene.services.begin_call(binding());
        let shader = scene.open("effect.wgsl");
        let lut = scene.open("effect-0.png");
        set_image_effect(&mut scene.services, image_effect_request(shader, lut));
        scene.finish();
        let defined = scene.defined_textures();
        assert_eq!(defined.len(), 1, "the effect's texture");

        scene.published.clear();
        scene.services.begin_call(binding());
        release(&mut scene.services, lut);
        scene.finish();
        let warnings: Vec<_> = scene
            .sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
            .map(|event| event.message().to_owned())
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("image effect"), "{warnings:?}");
        let untextured = |op: &render_model::RenderDiff| {
            matches!(op, render_model::RenderDiff::SetImageEffect {
                effect: Some(effect)
            } if effect.textures == [None, None])
        };
        assert!(
            scene.published.iter().any(untextured),
            "{:?}",
            scene.published
        );
        assert!(scene
            .published
            .contains(&render_model::RenderDiff::ReleaseTexture {
                id: defined[0].clone()
            }));
        assert!(scene.defined_textures().is_empty());
        assert!(scene.world.snapshot().frame.ops.iter().any(untextured));
    }

    /// A product that swaps its image effect's shader region by region,
    /// releasing each shader it is done with, leaves the renderer holding
    /// only the shader it draws: the effect's shader goes with its resource
    /// (#11616).
    #[test]
    fn swapped_image_effect_shaders_are_released_with_their_resources() {
        const SWAPS: usize = 5;
        let mut scene = ViewTextureScene::new(SWAPS);
        let mut previous = None;
        let mut counts = Vec::new();
        for swap in 0..SWAPS {
            scene.services.begin_call(binding());
            let shader = scene.open(&format!("effect-{swap}.wgsl"));
            set_image_effect(
                &mut scene.services,
                image_effect_request(shader, NativeRenderResourceHandle::default()),
            );
            if let Some(previous) = previous.replace(shader) {
                release(&mut scene.services, previous);
            }
            scene.finish();
            counts.push(scene.defined_shaders().len());
        }
        assert_eq!(
            counts, [1; SWAPS],
            "shaders the world holds after each swap"
        );

        // Released under the effect, the shader goes with the effect.
        scene.services.begin_call(binding());
        release(&mut scene.services, previous.expect("the last shader"));
        scene.finish();
        assert!(scene.defined_shaders().is_empty());
    }

    /// An image effect whose shader handle names no resource the product
    /// holds is off, with one warning per handle: one released while a
    /// material still holds its shader, or one never opened. The effect
    /// follows the caller's handle, so it never names a shader released
    /// when the material goes. A handle to a resource that is not a shader
    /// is still refused (#11616).
    #[test]
    fn an_image_effect_with_a_shader_the_product_does_not_hold_is_off_with_one_warning() {
        let mut scene = ViewTextureScene::new(1);
        scene.services.begin_call(binding());
        let shader = scene.open("effect-0.wgsl");
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let request = NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: csharp_engine_abi::NativeMaterialShader {
                shader: view_texture_reference(shader),
                ..Default::default()
            },
            triplanar_sharpness: 0.0,
            color: white,
            texture: NativeRenderResourceReference::default(),
            roughness: 1.0,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            unlit: false,
            emission_map: NativeRenderResourceReference::default(),
            occlusion_map: NativeRenderResourceReference::default(),
            orm_map: Default::default(),
            occlusion_strength: 0.0,
            flat_shading: false,
            keep_dry: false,
            sinks_under_snow: false,
            billboard: Default::default(),
            wind_bend: 0.0,
            wind_flutter: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let api = scene.services.api();
        let mut material = NativeMaterialHandle::default();
        assert_eq!(
            unsafe {
                (api.graphics.create_material)(
                    api.graphics.context,
                    request,
                    &mut material,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        release(&mut scene.services, shader);
        let effect = |shader| image_effect_request(shader, NativeRenderResourceHandle::default());
        set_image_effect(&mut scene.services, effect(shader));
        scene.finish();
        let no_effect = |scene: &ViewTextureScene| {
            let on = |op: &render_model::RenderDiff| {
                matches!(
                    op,
                    render_model::RenderDiff::SetImageEffect { effect: Some(_) }
                )
            };
            assert!(!scene.published.iter().any(on));
            assert!(!scene.world.snapshot().frame.ops.iter().any(on));
        };
        no_effect(&scene);
        let effect_warnings = |scene: &ViewTextureScene| {
            scene
                .sink
                .snapshot()
                .events
                .iter()
                .filter(|event| event.code() == "CSHARP_IMAGE_EFFECT")
                .count()
        };
        assert_eq!(effect_warnings(&scene), 1);

        // Set again every update, the same handle warns no more; a handle
        // never opened warns once of its own.
        let never_opened = NativeRenderResourceHandle { value: 0xdead };
        for _ in 0..2 {
            scene.services.begin_call(binding());
            set_image_effect(&mut scene.services, effect(shader));
            set_image_effect(&mut scene.services, effect(never_opened));
            scene.finish();
        }
        assert_eq!(effect_warnings(&scene), 2);
        no_effect(&scene);

        // An effect that is on goes off when set with such a handle.
        scene.services.begin_call(binding());
        let live = scene.open("effect.wgsl");
        set_image_effect(&mut scene.services, effect(live));
        scene.finish();
        scene.published.clear();
        scene.services.begin_call(binding());
        set_image_effect(&mut scene.services, effect(never_opened));
        scene.finish();
        assert!(scene
            .published
            .contains(&render_model::RenderDiff::SetImageEffect { effect: None }));
        no_effect(&scene);
        assert_eq!(effect_warnings(&scene), 2, "that handle warned already");

        // A texture is not a shader: refused.
        scene.services.begin_call(binding());
        let texture = scene.open("effect-0.png");
        set_image_effect(&mut scene.services, effect(texture));
        let error = scene
            .services
            .finish_call()
            .err()
            .expect("a texture as the shader is refused");
        assert_eq!(error.code(), "CSHARP_IMAGE_EFFECT", "{error:?}");
    }

    /// An image effect whose shader is released goes with a warning, alone
    /// or with its texture: a texture released later republishes nothing
    /// that names the shader, and the renderer lets the texture go (#11599).
    #[test]
    fn an_image_effect_goes_with_its_released_shader_and_its_texture_after() {
        let effect_set = || {
            let mut scene = ViewTextureScene::new(1);
            scene.services.begin_call(binding());
            let shader = scene.open("effect.wgsl");
            let lut = scene.open("effect-0.png");
            set_image_effect(&mut scene.services, image_effect_request(shader, lut));
            scene.finish();
            scene.published.clear();
            (scene, shader, lut)
        };
        let gone = |scene: &ViewTextureScene| {
            assert!(scene
                .published
                .contains(&render_model::RenderDiff::SetImageEffect { effect: None }));
            assert!(!scene.world.snapshot().frame.ops.iter().any(|op| matches!(
                op,
                render_model::RenderDiff::SetImageEffect { effect: Some(_) }
            )));
        };

        // The shader, then the texture.
        let (mut scene, shader, lut) = effect_set();
        scene.services.begin_call(binding());
        release(&mut scene.services, shader);
        scene.finish();
        gone(&scene);
        scene.services.begin_call(binding());
        release(&mut scene.services, lut);
        scene.finish();
        assert!(scene.defined_textures().is_empty());

        // Both in one call.
        let (mut scene, shader, lut) = effect_set();
        scene.services.begin_call(binding());
        release(&mut scene.services, shader);
        release(&mut scene.services, lut);
        scene.finish();
        gone(&scene);
        assert!(scene.defined_textures().is_empty());
        let warnings = scene
            .sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
            .count();
        assert_eq!(warnings, 2, "one for the shader, one for the texture");
    }

    #[test]
    fn renderer_settings_publish_as_a_retained_op_and_read_returns_the_renderer_report() {
        use csharp_engine_abi::{
            NativeAmbientOcclusionMode, NativeAntialiasing, NativeRendererSettingRefusal,
            NativeRendererSettingsReadout, NativeRendererSettingsRequest,
        };
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let request = NativeRendererSettingsRequest {
            shadows: true,
            backdrop_shadows: false,
            shadow_budget: 3,
            ambient_occlusion: NativeAmbientOcclusionMode::DistanceField,
            ambient_occlusion_strength: 0.8,
            ambient_occlusion_radius: 1.5,
            antialiasing: NativeAntialiasing::Msaa2,
            render_scale: 0.75,
            vsync: false,
            window_mode: csharp_engine_abi::NativeWindowMode::Fullscreen,
            clustered_lighting: true,
            gpu_culling: true,
            occlusion_culling: true,
            volumetric_fog: csharp_engine_abi::NativeVolumetricFogQuality::Off,
            volumetric_clouds: csharp_engine_abi::NativeVolumetricCloudsQuality::Off,
            screen_reflections: csharp_engine_abi::NativeScreenReflectionsQuality::Off,
            ray_traced_shadows: false,
            global_illumination: csharp_engine_abi::NativeGlobalIllumination::Off,
            specular_antialiasing: false,
            splat_card_level_bias: -1.25,
        };
        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativeRendererSettingsRequest, refusal| unsafe {
            (api.renderer_settings.set)(api.renderer_settings.context, &request, refusal)
        };
        assert_eq!(set(request, std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("settings call");
        let selected = render_model::RenderDiff::SetRendererSettings {
            settings: render_model::RendererSettingsDescriptor {
                shadows: true,
                backdrop_shadows: false,
                shadow_budget: Some(3),
                ambient_occlusion: render_model::AmbientOcclusionSettings {
                    mode: render_model::AmbientOcclusionMode::DistanceField,
                    strength: 0.8,
                    radius: 1.5,
                },
                antialiasing: render_model::Antialiasing::Msaa2,
                render_scale: 0.75,
                vsync: false,
                window_mode: render_model::WindowMode::Fullscreen,
                clustered_lighting: true,
                gpu_culling: true,
                occlusion_culling: true,
                volumetric_fog: render_model::VolumetricFogQuality::Off,
                volumetric_clouds: render_model::VolumetricCloudsQuality::Off,
                screen_reflections: render_model::ScreenReflectionsQuality::Off,
                ray_traced_shadows: false,
                global_illumination: render_model::GlobalIllumination::Off,
                specular_antialiasing: false,
                splat_card_level_bias: -1.25,
            },
        };
        assert_eq!(call.take_output().frames[0].ops, vec![selected.clone()]);
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(
            frame.ops.contains(&selected),
            "a rebaseline keeps the selection"
        );

        // The runtime's report is what Read returns; an invalid request is
        // refused with a code and changes nothing.
        let mut readout = NativeRendererSettingsReadout {
            requested: request,
            effective: request,
            ambient_occlusion_refusal: NativeRendererSettingRefusal::NoComputeShaders,
            antialiasing_refusal: NativeRendererSettingRefusal::None,
            vsync_refusal: NativeRendererSettingRefusal::NoDisplay,
            window_mode_refusal: NativeRendererSettingRefusal::NoDisplay,
            clustered_lighting_refusal: NativeRendererSettingRefusal::None,
            gpu_culling_refusal: NativeRendererSettingRefusal::None,
            occlusion_culling_refusal: NativeRendererSettingRefusal::None,
            volumetric_fog_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
            volumetric_clouds_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
            screen_reflections_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
            ray_traced_shadows_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
            global_illumination_refusal: csharp_engine_abi::NativeRendererSettingRefusal::None,
        };
        readout.effective.ambient_occlusion = NativeAmbientOcclusionMode::ScreenSpace;
        services.ingest_renderer_settings(readout);
        services.begin_call(binding());
        let api = services.api();
        let mut read = NativeRendererSettingsReadout {
            ambient_occlusion_refusal: NativeRendererSettingRefusal::None,
            ..readout
        };
        assert_eq!(
            unsafe {
                (api.renderer_settings.read)(
                    api.renderer_settings.context,
                    &mut read,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            read.ambient_occlusion_refusal,
            NativeRendererSettingRefusal::NoComputeShaders
        );
        assert_eq!(
            read.effective.ambient_occlusion,
            NativeAmbientOcclusionMode::ScreenSpace
        );
        assert_eq!(read.vsync_refusal, NativeRendererSettingRefusal::NoDisplay);
        // Requests are trusted: a negative strength is no occlusion, and a
        // render scale past its range is published as given (the renderer
        // draws it clamped) with one warning. One that is not finite is
        // refused: the retained description keeps it.
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        assert_eq!(
            unsafe {
                (api.renderer_settings.set)(
                    api.renderer_settings.context,
                    &NativeRendererSettingsRequest {
                        render_scale: f32::NAN,
                        ..request
                    },
                    &mut refusal,
                )
            },
            0
        );
        assert_eq!(
            crate::operation_diagnostics::receipt_codes(&refusal),
            ["CSHARP_RENDERER_SETTINGS"]
        );
        for render_scale in [0.75, 4.0, 0.1] {
            assert_eq!(
                unsafe {
                    (api.renderer_settings.set)(
                        api.renderer_settings.context,
                        &NativeRendererSettingsRequest {
                            ambient_occlusion_strength: -1.0,
                            render_scale,
                            ..request
                        },
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            assert_eq!(
                warned(&sink),
                if render_scale == 0.75 {
                    Vec::<String>::new()
                } else {
                    vec!["CSHARP_RENDERER_SETTINGS".to_owned()]
                }
            );
        }
        let mut call = services.finish_call().expect("trusted call");
        let render_model::RenderDiff::SetRendererSettings { settings } =
            call.take_output().frames[0].ops[0]
        else {
            panic!("renderer settings");
        };
        assert_eq!(settings.ambient_occlusion.strength, -1.0);
        assert_eq!(settings.render_scale, 0.1);
    }

    /// Look values above the old ranges publish as they are, share values
    /// clamp into 0 to 1, and an infinite fog density is still refused, as
    /// the fog history would keep it.
    #[test]
    fn environment_look_values_publish_shares_clamp_and_an_infinite_density_is_refused() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let view = &api.camera_view;
        let fog = |density| NativeVolumetricFogRequest {
            density,
            albedo: NativeVec3 {
                x: 1.5,
                y: 1.5,
                z: 1.5,
            },
            anisotropy: 0.5,
            base_height: 0.0,
            falloff_height: 20.0,
            distance: 2_000.0,
            ambient: 6.0,
        };
        unsafe {
            assert_eq!(
                (view.set_bloom)(
                    view.context,
                    &NativeBloomRequest {
                        threshold: 1.0,
                        intensity: 20.0,
                    },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            assert_eq!(
                (view.set_wind)(
                    view.context,
                    &NativeWindRequest {
                        direction: NativeVec2 { x: 1.0, y: 0.0 },
                        strength: 24.0,
                        gust: 1.5,
                    },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            assert_eq!(
                (view.set_volumetric_fog)(view.context, &fog(3.0), std::ptr::null_mut()),
                ABI_OK
            );
            let mut refusal = empty_receipt();
            assert_eq!(
                (view.set_volumetric_fog)(view.context, &fog(f32::INFINITY), &mut refusal),
                0
            );
            assert_eq!(receipt_codes(&refusal), ["CSHARP_VOLUMETRIC_FOG"]);
        }
        let mut call = services.finish_call().expect("environment call");
        let ops = call.take_output().frames[0].ops.clone();
        assert_eq!(
            ops,
            [
                render_model::RenderDiff::SetBloom {
                    bloom: Some(render_model::BloomDescriptor {
                        threshold: 1.0,
                        intensity: 20.0,
                    }),
                },
                render_model::RenderDiff::SetWind {
                    wind: Some(render_model::WindDescriptor {
                        direction: [1.0, 0.0],
                        strength: 24.0,
                        gust: 1.0,
                    }),
                },
                render_model::RenderDiff::SetVolumetricFog {
                    fog: render_model::VolumetricFogDescriptor {
                        density: 3.0,
                        albedo: [1.5; 3],
                        anisotropy: 0.5,
                        base_height: 0.0,
                        falloff_height: 20.0,
                        distance: 2_000.0,
                        ambient: 6.0,
                    },
                },
            ]
        );
    }

    #[test]
    fn bloom_and_auto_exposure_publish_as_retained_environment_and_warn_of_values_out_of_range() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let auto = |enabled, speed, min_exposure, max_exposure| NativeAutoExposureRequest {
            enabled,
            speed,
            min_exposure,
            max_exposure,
            target_luminance: 0.05,
        };
        services.begin_call(binding());
        let api = services.api();
        let bloom = |request: NativeBloomRequest, refusal| unsafe {
            (api.camera_view.set_bloom)(api.camera_view.context, &request, refusal)
        };
        let exposure = |request: NativeAutoExposureRequest, refusal| unsafe {
            (api.camera_view.set_auto_exposure)(api.camera_view.context, &request, refusal)
        };
        let bright = NativeBloomRequest {
            threshold: 1.2,
            intensity: 0.6,
        };
        assert_eq!(bloom(bright, std::ptr::null_mut()), ABI_OK);
        assert_eq!(
            exposure(auto(true, 1.5, 0.25, 4.0), std::ptr::null_mut()),
            ABI_OK
        );
        let mut call = services.finish_call().expect("environment call");
        let selected = [
            render_model::RenderDiff::SetBloom {
                bloom: Some(render_model::BloomDescriptor {
                    threshold: 1.2,
                    intensity: 0.6,
                }),
            },
            render_model::RenderDiff::SetAutoExposure {
                auto_exposure: Some(render_model::AutoExposureDescriptor {
                    speed: 1.5,
                    min_exposure: 0.25,
                    max_exposure: 4.0,
                    target_luminance: 0.05,
                }),
            },
        ];
        assert_eq!(call.take_output().frames[0].ops, selected);
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(selected.iter().all(|op| frame.ops.contains(op)));

        // A bloom threshold or exposure range out of range, a range ending at
        // 0 among them, is drawn as given and warned of once; a negative
        // speed, which drives the adapted exposure's history toward
        // infinity, and a value that is not finite are refused; zero
        // intensity and disabled turn them off.
        services.begin_call(binding());
        let api = services.api();
        let bloom = |request: NativeBloomRequest, refusal| unsafe {
            (api.camera_view.set_bloom)(api.camera_view.context, &request, refusal)
        };
        let exposure = |request: NativeAutoExposureRequest, refusal| unsafe {
            (api.camera_view.set_auto_exposure)(api.camera_view.context, &request, refusal)
        };
        let mut refusal = empty_receipt();
        assert_eq!(
            bloom(
                NativeBloomRequest {
                    threshold: -1.0,
                    intensity: 1.0,
                },
                &mut refusal
            ),
            ABI_OK
        );
        assert_eq!(
            exposure(auto(true, 1.0, 2.0, 1.0), std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(
            exposure(auto(true, 1.0, 0.0, 1.0), std::ptr::null_mut()),
            ABI_OK
        );
        let mut refusal = empty_receipt();
        assert_eq!(
            bloom(
                NativeBloomRequest {
                    threshold: f32::NAN,
                    intensity: 1.0,
                },
                &mut refusal
            ),
            0
        );
        assert_eq!(receipt_codes(&refusal), ["CSHARP_BLOOM"]);
        for refused in [auto(true, -1.0, 0.5, 1.0), auto(true, f32::NAN, 0.5, 1.0)] {
            let mut refusal = empty_receipt();
            assert_eq!(exposure(refused, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_AUTO_EXPOSURE"]);
        }
        assert_eq!(warned(&sink), ["CSHARP_BLOOM", "CSHARP_AUTO_EXPOSURE"]);
        assert_eq!(
            bloom(
                NativeBloomRequest {
                    threshold: 1.0,
                    intensity: 0.0,
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        assert_eq!(
            exposure(auto(false, 0.0, 0.0, 0.0), std::ptr::null_mut()),
            ABI_OK
        );
        let mut call = services.finish_call().expect("off");
        assert_eq!(
            call.take_output().frames[0].ops,
            [
                render_model::RenderDiff::SetBloom { bloom: None },
                render_model::RenderDiff::SetAutoExposure {
                    auto_exposure: None
                },
            ]
        );
    }

    #[test]
    fn the_sky_light_publishes_as_retained_environment_and_zero_turns_it_off() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let set = |intensity, refusal| unsafe {
            (api.camera_view.set_sky_light)(
                api.camera_view.context,
                &NativeSkyLightRequest { intensity },
                refusal,
            )
        };
        assert_eq!(set(0.8, std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("sky light call");
        let selected = render_model::RenderDiff::SetSkyLight {
            sky_light: Some(render_model::SkyLightDescriptor { intensity: 0.8 }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        let set = |intensity, refusal| unsafe {
            (api.camera_view.set_sky_light)(
                api.camera_view.context,
                &NativeSkyLightRequest { intensity },
                refusal,
            )
        };
        // An intensity that is not finite would stay in the probe bake and
        // the fog history; a negative one is no sky light, as 0 is.
        for refused in [f32::INFINITY, f32::NAN] {
            let mut refusal = empty_receipt();
            assert_eq!(set(refused, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_SKY_LIGHT"]);
        }
        for intensity in [-1.0, 0.0] {
            assert_eq!(set(intensity, std::ptr::null_mut()), ABI_OK);
        }
        let mut call = services.finish_call().expect("off");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetSkyLight { sky_light: None }]
        );
    }

    #[test]
    fn the_moon_publishes_as_retained_environment_and_zero_radiance_takes_it_away() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let request = |radiance, phase| NativeMoonRequest {
            direction: NativeVec3 {
                x: 0.3,
                y: 0.4,
                z: -1.0,
            },
            radius_degrees: 1.2,
            color: NativeVec3 {
                x: 1.0,
                y: 0.95,
                z: 0.85,
            },
            radiance,
            phase,
            earthshine: 0.05,
            halo: 0.2,
            light_intensity: 0.25,
            slot: 0,
            texture: NativeRenderResourceReference::default(),
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2::default(),
        };
        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativeMoonRequest, refusal| unsafe {
            (api.camera_view.set_moon)(api.camera_view.context, &request, refusal)
        };
        assert_eq!(set(request(4.0, 0.25), std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("moon call");
        let selected = render_model::RenderDiff::SetMoon {
            slot: 0,
            moon: Some(render_model::MoonDescriptor {
                direction: [0.3, 0.4, -1.0],
                radius_degrees: 1.2,
                color: [1.0, 0.95, 0.85],
                radiance: 4.0,
                phase: 0.25,
                earthshine: 0.05,
                halo: 0.2,
                light_intensity: 0.25,
                ..Default::default()
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativeMoonRequest, refusal| unsafe {
            (api.camera_view.set_moon)(api.camera_view.context, &request, refusal)
        };
        let nowhere = NativeMoonRequest {
            direction: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            ..request(4.0, 0.5)
        };
        let no_slot = NativeMoonRequest {
            slot: render_model::MOON_SLOTS as u32,
            ..request(4.0, 0.5)
        };
        // A slot past the sky's and a value that is not finite (the clouds'
        // history and the sky's light keep it) are refused, and warn of
        // nothing; a negative radiance is drawn as given and warned of, and a
        // direction without length places the moon nowhere.
        for refused in [request(4.0, f32::NAN), no_slot] {
            let mut refusal = empty_receipt();
            assert_eq!(set(refused, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_MOON"]);
        }
        assert!(warned(&sink).is_empty());
        for drawn in [request(-1.0, 0.5), nowhere] {
            assert_eq!(set(drawn, std::ptr::null_mut()), ABI_OK);
        }
        assert_eq!(warned(&sink), ["CSHARP_MOON"]);
        // The default request takes it away.
        let off: NativeMoonRequest = unsafe { std::mem::zeroed() };
        assert_eq!(set(off, std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("off");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetMoon {
                slot: 0,
                moon: None,
            }]
        );
    }

    #[test]
    fn a_moons_texture_is_defined_once_and_a_moon_released_under_draws_white() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::from([(
                "moon.png".to_owned(),
                crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
            )]),
            None,
            sink.clone(),
        )
        .unwrap();
        services.begin_call(binding());
        let api = services.api();
        let mut info = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request("moon.png"),
                    &mut info,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let request = |slot, x: f32| NativeMoonRequest {
            direction: NativeVec3 { x, y: 1.0, z: -1.0 },
            radius_degrees: 2.0,
            color: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
            radiance: 1.0,
            phase: 1.0,
            earthshine: 0.0,
            halo: 0.0,
            light_intensity: 0.0,
            slot,
            texture: NativeRenderResourceReference {
                value: info.handle.value,
            },
            uv_min: NativeVec2 { x: 0.5, y: 0.0 },
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        };
        let set = |request: NativeMoonRequest| {
            assert_eq!(
                unsafe {
                    (api.camera_view.set_moon)(
                        api.camera_view.context,
                        &request,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
        };
        set(request(1, 0.0));
        let mut call = services.finish_call().expect("moon call");
        let ops = call.take_output().frames[0].ops.clone();
        let Some(render_model::RenderDiff::SetMoon {
            slot: 1,
            moon: Some(moon),
        }) = ops.last()
        else {
            panic!("the moon is published last: {ops:?}");
        };
        let texture = moon.texture.clone().expect("a texture");
        assert_eq!(moon.uv_min, [0.5, 0.0]);
        assert!(
            ops.iter().any(|op| matches!(op,
            render_model::RenderDiff::DefineTexture { texture: defined } if defined.id == texture))
        );

        // A moon moves every update: its texture goes out once.
        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.set_moon)(
                    api.camera_view.context,
                    &request(1, 0.5),
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut call = services.finish_call().expect("moved");
        let ops = call.take_output().frames[0].ops.clone();
        assert_eq!(ops.len(), 1, "only the moon: {ops:?}");
        assert!(matches!(&ops[0], render_model::RenderDiff::SetMoon {
            moon: Some(moon), ..
        } if moon.texture.as_ref() == Some(&texture)));

        // Released while the moon draws with it, the texture goes with a
        // warning, and the release call itself publishes the moon
        // untextured; the next update moves it untextured.
        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.graphics.destroy_resource)(
                    api.graphics.context,
                    info.handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let warnings: Vec<_> = sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
            .map(|event| event.message().to_owned())
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains(&texture), "{warnings:?}");
        let mut call = services.finish_call().expect("released");
        let ops: Vec<_> = call
            .take_output()
            .frames
            .iter()
            .flat_map(|frame| frame.ops.clone())
            .collect();
        assert!(
            ops.iter()
                .any(|op| matches!(op, render_model::RenderDiff::SetMoon {
                slot: 1,
                moon: Some(moon),
            } if moon.texture.is_none())),
            "{ops:?}"
        );
        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.set_moon)(
                    api.camera_view.context,
                    &request(1, 0.75),
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut call = services.finish_call().expect("an update after the release");
        let ops = call.take_output().frames[0].ops.clone();
        assert!(
            matches!(&ops[..], [render_model::RenderDiff::SetMoon {
                moon: Some(moon), ..
            }] if moon.texture.is_none()),
            "{ops:?}"
        );

        // Radiance 0 clears its own slot.
        services.begin_call(binding());
        let api = services.api();
        let off = NativeMoonRequest {
            radiance: 0.0,
            ..request(1, 0.0)
        };
        assert_eq!(
            unsafe {
                (api.camera_view.set_moon)(api.camera_view.context, &off, std::ptr::null_mut())
            },
            ABI_OK
        );
        let mut call = services.finish_call().expect("off");
        assert!(call.take_output().frames[0]
            .ops
            .contains(&render_model::RenderDiff::SetMoon {
                slot: 1,
                moon: None
            }));
    }

    /// A 1×1 image unlike `RGBA_PNG`: equal bytes open as one resource.
    const OTHER_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xe0,
        0x3a, 0x21, 0xf7, 0x1f, 0x00, 0x03, 0xc0, 0x01, 0xf0, 0xcf, 0x27, 0xb5, 0xa8, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    /// Services holding two moon textures opened in a call, and the moon a
    /// slot draws with a texture.
    /// A texture opened deferred is published in the call that opens it, so
    /// the renderer prepares it with that call's batch before anything
    /// samples it; a material made later defines nothing new.
    #[test]
    fn a_texture_opened_deferred_is_published_in_its_call_before_any_material_samples_it() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::from([(
                "one.png".to_owned(),
                crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
            )]),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        let ops = |call: &mut CsharpEngineCall| -> Vec<render_model::RenderDiff> {
            call.take_output()
                .appearance
                .into_iter()
                .filter_map(|output| match output {
                    CsharpAppearanceCallOutput::Frame(frame) => Some(frame.ops),
                    CsharpAppearanceCallOutput::Presentation(_) => None,
                })
                .flatten()
                .collect()
        };
        let read = |services: &mut EngineServiceSet| {
            let api = services.api();
            let mut readout = csharp_engine_abi::NativeResourcePreparationReadout::default();
            assert_eq!(
                unsafe {
                    (api.graphics.read_resource_preparation)(
                        api.graphics.context,
                        &mut readout,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            readout
        };

        services.begin_call(binding());
        let content = services.appearance.content_path("one.png").unwrap();
        let info = services
            .appearance
            .admit_resource(
                content,
                NativeTextureFilter::Nearest,
                NativeTextureWrap::Repeat,
                NativeTextureColorSpace::Srgb,
                &[],
                true,
            )
            .unwrap();
        assert_eq!(read(&mut services).last_batch, 1);
        let mut call = services.finish_call().expect("the opening call");
        let published = ops(&mut call);
        let texture = published
            .iter()
            .find_map(|op| match op {
                render_model::RenderDiff::DefineTexture { texture } if texture.deferred => {
                    Some(texture.id.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("published deferred in its own call: {published:?}"));
        assert_eq!(services.preparation_batch(), 1);

        services.begin_call(binding());
        let api = services.api();
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let request = NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: white,
            texture: NativeRenderResourceReference {
                value: info.handle.value,
            },
            roughness: 1.0,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            unlit: false,
            emission_map: NativeRenderResourceReference::default(),
            occlusion_map: NativeRenderResourceReference::default(),
            orm_map: Default::default(),
            occlusion_strength: 0.0,
            flat_shading: false,
            keep_dry: false,
            sinks_under_snow: false,
            billboard: Default::default(),
            wind_bend: 0.0,
            wind_flutter: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let mut material = NativeMaterialHandle::default();
        assert_eq!(
            unsafe {
                (api.graphics.create_material)(
                    api.graphics.context,
                    request,
                    &mut material,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut call = services.finish_call().expect("the material's call");
        let published = ops(&mut call);
        let resources = services.appearance.state.projector.resources();
        assert!(
            resources
                .materials
                .iter()
                .any(|material| material.texture.as_ref() == Some(&texture)),
            "the material samples it"
        );
        assert_eq!(resources.textures.iter().count(), 1, "retained once");
        assert!(
            !published
                .iter()
                .any(|op| matches!(op, render_model::RenderDiff::DefineTexture { .. })),
            "nothing is prepared again: {published:?}"
        );
        assert_eq!(services.preparation_batch(), 1);
    }

    #[test]
    fn a_renderer_rebuilt_from_the_world_does_not_reopen_a_finished_batch() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        let preparation = |completed_batch| {
            Some(crate::RendererPreparation {
                completed_batch,
                pending: 0,
                failed: 0,
            })
        };
        services.ingest_renderer_preparation(preparation(3));
        services.ingest_renderer_preparation(preparation(2));
        assert_eq!(
            services
                .appearance
                .renderer_preparation
                .map(|readout| readout.completed_batch),
            Some(3)
        );
    }

    fn moon_textures() -> (
        EngineServiceSet,
        NativeRenderResourceHandle,
        NativeRenderResourceHandle,
    ) {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::from([
                (
                    "one.png".to_owned(),
                    crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
                ),
                ("two.png".to_owned(), crate::ContentBytes::from(OTHER_PNG)),
            ]),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .unwrap();
        services.begin_call(binding());
        let api = services.api();
        let open = |path: &'static str| {
            let mut info = NativeRenderResourceInfo::default();
            let status = unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request(path),
                    &mut info,
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(status, ABI_OK);
            info.handle
        };
        let textures = (open("one.png"), open("two.png"));
        assert_ne!(textures.0, textures.1, "two resources");
        (services, textures.0, textures.1)
    }

    fn textured_moon(
        slot: u32,
        radiance: f32,
        texture: NativeRenderResourceHandle,
        x: f32,
    ) -> NativeMoonRequest {
        NativeMoonRequest {
            direction: NativeVec3 { x, y: 1.0, z: -1.0 },
            radius_degrees: 2.0,
            color: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
            radiance,
            phase: 1.0,
            earthshine: 0.0,
            halo: 0.0,
            light_intensity: 0.0,
            slot,
            texture: NativeRenderResourceReference {
                value: texture.value,
            },
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2::default(),
        }
    }

    fn set_moon(services: &mut EngineServiceSet, request: NativeMoonRequest) {
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.set_moon)(api.camera_view.context, &request, std::ptr::null_mut())
            },
            ABI_OK
        );
    }

    fn release(services: &mut EngineServiceSet, texture: NativeRenderResourceHandle) {
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.graphics.destroy_resource)(api.graphics.context, texture, std::ptr::null_mut())
            },
            ABI_OK
        );
    }

    /// A callback may set a moon, then clear or replace it and release what
    /// it no longer draws: only each slot's last request is published, so the
    /// released texture is not read again.
    #[test]
    fn a_superseded_moon_does_not_hold_the_texture_a_call_released() {
        // Set, clear, release: the slot was empty and stays so.
        let (mut services, one, _) = moon_textures();
        set_moon(&mut services, textured_moon(1, 1.0, one, 0.0));
        set_moon(&mut services, textured_moon(1, 0.0, one, 0.0));
        release(&mut services, one);
        let mut call = services.finish_call().expect("set, clear, release");
        let ops = call.take_output().frames[0].ops.clone();
        assert!(
            !ops.iter().any(|op| matches!(
                op,
                render_model::RenderDiff::SetMoon { moon: Some(_), .. }
                    | render_model::RenderDiff::DefineTexture { .. }
            )),
            "nothing of the released texture: {ops:?}"
        );

        // Set, replace, release.
        let (mut services, one, two) = moon_textures();
        set_moon(&mut services, textured_moon(1, 1.0, one, 0.0));
        set_moon(&mut services, textured_moon(1, 1.0, two, 0.5));
        release(&mut services, one);
        let mut call = services.finish_call().expect("set, replace, release");
        let ops = call.take_output().frames[0].ops.clone();
        let moons: Vec<_> = ops
            .iter()
            .filter_map(|op| match op {
                render_model::RenderDiff::SetMoon {
                    slot,
                    moon: Some(moon),
                } => Some((*slot, moon)),
                _ => None,
            })
            .collect();
        assert_eq!(moons.len(), 1, "one moon, the last: {ops:?}");
        assert_eq!(moons[0].0, 1);
        assert_eq!(moons[0].1.direction[0], 0.5);
        let texture = moons[0].1.texture.clone().expect("the second texture");
        assert!(
            ops.iter().any(|op| matches!(op,
            render_model::RenderDiff::DefineTexture { texture: defined } if defined.id == texture))
        );

        // A moon a later call clears and releases publishes the slot empty.
        services.begin_call(binding());
        set_moon(&mut services, textured_moon(1, 0.0, two, 0.0));
        release(&mut services, two);
        let mut call = services.finish_call().expect("clear, release");
        assert!(call.take_output().frames[0]
            .ops
            .contains(&render_model::RenderDiff::SetMoon {
                slot: 1,
                moon: None
            }));
    }

    /// A moon set and moved in one callback still defines its texture: the
    /// last request carries what the first would have sent.
    #[test]
    fn a_moon_moved_in_the_call_that_set_it_still_defines_its_texture() {
        let (mut services, one, _) = moon_textures();
        set_moon(&mut services, textured_moon(0, 1.0, one, 0.0));
        set_moon(&mut services, textured_moon(0, 1.0, one, 0.5));
        let mut call = services.finish_call().expect("set, moved");
        let ops = call.take_output().frames[0].ops.clone();
        let Some(render_model::RenderDiff::SetMoon {
            moon: Some(moon), ..
        }) = ops.last()
        else {
            panic!("the moon is published last: {ops:?}");
        };
        assert_eq!(moon.direction[0], 0.5);
        let texture = moon.texture.clone().expect("a texture");
        assert!(
            ops.iter().any(|op| matches!(op,
            render_model::RenderDiff::DefineTexture { texture: defined } if defined.id == texture))
        );
    }

    #[test]
    fn a_star_field_publishes_its_catalogue_and_band_and_holds_them_while_it_draws() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let catalogue = br#"{"format": "rusty.stars.v1", "stars": [[0, 1, 0, 2, 1, 1, 1], [1, 0, 0, 4, 1, 0.9, 0.8]]}"#;
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).unwrap(),
            BTreeMap::from([
                (
                    "band.png".to_owned(),
                    crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
                ),
                (
                    "sky.stars.json".to_owned(),
                    crate::ContentBytes::from(&catalogue[..]),
                ),
                (
                    "bad.stars.json".to_owned(),
                    crate::ContentBytes::from(&b"{}"[..]),
                ),
            ]),
            None,
            sink.clone(),
        )
        .unwrap();
        services.begin_call(binding());
        let api = services.api();
        let open = |path: &'static str, refusal| {
            let mut info = NativeRenderResourceInfo::default();
            let status = unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request(path),
                    &mut info,
                    refusal,
                )
            };
            (status, info)
        };
        let (status, stars) = open("sky.stars.json", std::ptr::null_mut());
        assert_eq!(status, ABI_OK);
        assert_eq!(stars.kind, NativeRenderResourceKind::StarCatalogue);
        let (_, band) = open("band.png", std::ptr::null_mut());
        let mut refusal = empty_receipt();
        assert_eq!(open("bad.stars.json", &mut refusal).0, 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_STAR_CATALOGUE"]);
        let request = |limit: f32, band_strength: f32| NativeStarsRequest {
            catalogue: NativeRenderResourceReference {
                value: stars.handle.value,
            },
            band: NativeRenderResourceReference {
                value: band.handle.value,
            },
            orientation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 2.0,
            },
            limiting_magnitude: limit,
            brightness: 1.0,
            band_strength,
            twinkle: 0.2,
        };
        let set = |request: NativeStarsRequest, refusal| unsafe {
            (api.camera_view.set_stars)(api.camera_view.context, &request, refusal)
        };
        assert_eq!(set(request(5.0, 0.5), std::ptr::null_mut()), ABI_OK);
        // A value that is not finite, or a band strength past 1 that would
        // overflow the sky's light capture, is refused; a limiting magnitude
        // past 30 or a negative band strength is drawn as given and warned
        // of.
        for refused in [request(f32::NAN, 0.5), request(5.0, 2.0)] {
            let mut refusal = empty_receipt();
            assert_eq!(set(refused, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_STARS"]);
        }
        assert!(!warned(&sink).iter().any(|code| code == "CSHARP_STARS"));
        assert_eq!(set(request(40.0, -0.5), std::ptr::null_mut()), ABI_OK);
        assert!(warned(&sink).iter().any(|code| code == "CSHARP_STARS"));
        assert_eq!(set(request(5.0, 0.5), std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("stars call");
        let ops = call.take_output().frames[0].ops.clone();
        let Some(render_model::RenderDiff::SetStars { stars: Some(field) }) = ops.last() else {
            panic!("the field is published last: {ops:?}");
        };
        assert!(field.catalogue.starts_with("stars/"));
        assert_eq!(field.limiting_magnitude, 5.0);
        let band_id = field.band.clone().expect("a band");
        assert!(ops.iter().any(|op| matches!(op, render_model::RenderDiff::DefineTexture { texture } if texture.id == band_id)));
        // The catalogue is the renderer's to read, packed.
        let packed = services
            .borrowed_renderer_resource(&field.catalogue)
            .expect("catalogue resource");
        assert_eq!(render_model::unpack_star_catalogue(packed.bytes()).len(), 2);

        // Released under the field, the band goes, and the release call
        // itself publishes the stars without it; with the catalogue released
        // too, the field goes.
        let released = |services: &mut EngineServiceSet, resource| {
            services.begin_call(binding());
            let api = services.api();
            assert_eq!(
                unsafe {
                    (api.graphics.destroy_resource)(
                        api.graphics.context,
                        resource,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            let mut call = services.finish_call().expect("the release");
            let ops = call.take_output().frames[0].ops.clone();
            ops.into_iter()
                .rev()
                .find_map(|op| match op {
                    render_model::RenderDiff::SetStars { stars } => Some(stars),
                    _ => None,
                })
                .expect("the field is published")
        };
        let field = released(&mut services, band.handle).expect("the stars draw");
        assert_eq!(field.band, None);
        assert_eq!(field.limiting_magnitude, 5.0);
        assert_eq!(released(&mut services, stars.handle), None);

        // Catalogue 0 takes the field away.
        services.begin_call(binding());
        let api = services.api();
        let off: NativeStarsRequest = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.camera_view.set_stars)(api.camera_view.context, &off, std::ptr::null_mut())
            },
            ABI_OK
        );
        services.finish_call().expect("off");
    }

    #[test]
    fn sun_shafts_publish_as_retained_environment_and_zero_intensity_turns_them_off() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        services.begin_call(binding());
        let api = services.api();
        let set = |intensity, length, refusal| unsafe {
            (api.camera_view.set_sun_shafts)(
                api.camera_view.context,
                &NativeSunShaftsRequest { intensity, length },
                refusal,
            )
        };
        assert_eq!(set(1.5, 0.4, std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("shafts call");
        let selected = render_model::RenderDiff::SetSunShafts {
            sun_shafts: Some(render_model::SunShaftsDescriptor {
                intensity: 1.5,
                length: 0.4,
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        let set = |intensity, length, refusal| unsafe {
            (api.camera_view.set_sun_shafts)(
                api.camera_view.context,
                &NativeSunShaftsRequest { intensity, length },
                refusal,
            )
        };
        // A value that is not finite is refused; a negative intensity is no
        // shafts.
        for (intensity, length) in [(1.0, f32::NAN), (f32::NAN, 0.5), (f32::INFINITY, 0.5)] {
            let mut refusal = crate::operation_diagnostics::empty_receipt();
            assert_eq!(set(intensity, length, &mut refusal), 0);
            assert_eq!(
                crate::operation_diagnostics::receipt_codes(&refusal),
                ["CSHARP_SUN_SHAFTS"]
            );
        }
        for (intensity, length) in [(-1.0, 0.5), (0.0, 0.5)] {
            assert_eq!(set(intensity, length, std::ptr::null_mut()), ABI_OK);
        }
        assert!(warned(&sink).is_empty());
        let mut call = services.finish_call().expect("off");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetSunShafts { sun_shafts: None }]
        );
    }

    #[test]
    fn the_wind_publishes_as_retained_environment_and_zero_strength_stills_it() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let set = |x, y, strength, gust, refusal| unsafe {
            (api.camera_view.set_wind)(
                api.camera_view.context,
                &NativeWindRequest {
                    direction: NativeVec2 { x, y },
                    strength,
                    gust,
                },
                refusal,
            )
        };
        assert_eq!(set(3.0, 4.0, 1.5, 0.4, std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("wind call");
        let selected = render_model::RenderDiff::SetWind {
            wind: Some(render_model::WindDescriptor {
                direction: [3.0, 4.0],
                strength: 1.5,
                gust: 0.4,
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        let set = |x, y, strength, gust, refusal| unsafe {
            (api.camera_view.set_wind)(
                api.camera_view.context,
                &NativeWindRequest {
                    direction: NativeVec2 { x, y },
                    strength,
                    gust,
                },
                refusal,
            )
        };
        // The ray-traced scene's instances lean in the wind: a direction or
        // gust that is not finite and an infinite strength are refused. A
        // direction without length leans nothing and a negative strength is
        // no wind.
        for (x, y, strength, gust) in [
            (1.0, 0.0, 1.0, f32::NAN),
            (f32::NAN, 0.0, 1.0, 0.0),
            (1.0, 0.0, f32::INFINITY, 0.0),
        ] {
            let mut refusal = empty_receipt();
            assert_eq!(set(x, y, strength, gust, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_WIND"]);
        }
        for (x, y, strength) in [(0.0, 0.0, 1.0), (1.0, 0.0, -1.0)] {
            assert_eq!(set(x, y, strength, 0.0, std::ptr::null_mut()), ABI_OK);
        }
        assert_eq!(set(1.0, 0.0, 0.0, 0.5, std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("still");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetWind { wind: None }]
        );
    }

    #[test]
    fn an_image_effect_refuses_unfinite_values_and_shader_zero_removes_it_or_nothing() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let row = |x| NativeVec4 {
            x,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        };
        let request = |shader, first| NativeImageEffectRequest {
            shader: NativeRenderResourceReference { value: shader },
            parameter_0: row(first),
            parameter_1: row(0.0),
            parameter_2: row(0.0),
            parameter_3: row(0.0),
            texture_a: NativeRenderResourceReference { value: 0 },
            texture_b: NativeRenderResourceReference { value: 0 },
        };
        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativeImageEffectRequest, refusal| unsafe {
            (api.camera_view.set_image_effect)(api.camera_view.context, &request, refusal)
        };
        // The retained description keeps an effect's parameters: a NaN one
        // is refused, and warns of nothing.
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        assert_eq!(set(request(7, f32::NAN), &mut refusal), 0);
        assert_eq!(
            crate::operation_diagnostics::receipt_codes(&refusal),
            ["CSHARP_IMAGE_EFFECT"]
        );
        assert!(warned(&sink).is_empty());
        assert_eq!(set(request(0, 1.0), std::ptr::null_mut()), ABI_OK);
        // No effect was committed, so removing it changes nothing.
        let mut call = services.finish_call().expect("removal");
        assert!(call
            .take_output()
            .frames
            .iter()
            .all(|frame| frame.ops.is_empty()));
    }

    #[test]
    fn precipitation_publishes_as_retained_environment_and_no_drops_stops_it() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let request = |drops, fall: f32, size, radius| NativePrecipitationRequest {
            drops,
            shape: NativePrecipitationShape::Flake,
            velocity: NativeVec3 {
                x: 1.0,
                y: fall,
                z: 0.0,
            },
            size,
            streak_seconds: 0.0,
            color: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.8,
            },
            additive: true,
            radius,
            height: 10.0,
            pixel_size: 3.0,
        };
        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativePrecipitationRequest, refusal| unsafe {
            (api.camera_view.set_precipitation)(api.camera_view.context, &request, refusal)
        };
        assert_eq!(
            set(request(5_000, -1.5, 0.1, 20.0), std::ptr::null_mut()),
            ABI_OK
        );
        let mut call = services.finish_call().expect("precipitation call");
        let selected = render_model::RenderDiff::SetPrecipitation {
            precipitation: Some(render_model::PrecipitationDescriptor {
                drops: 5_000,
                shape: render_model::PrecipitationShape::Flake,
                velocity: [1.0, -1.5, 0.0],
                size: 0.1,
                streak_seconds: 0.0,
                color: [1.0, 1.0, 1.0, 0.8],
                additive: true,
                radius: 20.0,
                height: 10.0,
                pixel_size: 3.0,
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativePrecipitationRequest, refusal| unsafe {
            (api.camera_view.set_precipitation)(api.camera_view.context, &request, refusal)
        };
        // More drops than the draw holds and a value that is not finite are
        // refused and warn of nothing; finite values that reach only each
        // frame's world pass are drawn as given and warned of once.
        for refused in [
            request(300_000, -1.5, 0.1, 20.0),
            request(5_000, f32::NAN, 0.1, 20.0),
        ] {
            let mut refusal = empty_receipt();
            assert_eq!(set(refused, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_PRECIPITATION"]);
        }
        assert!(warned(&sink).is_empty());
        for drawn in [
            request(5_000, -1.5, 0.0, 20.0),
            request(5_000, -1.5, 0.1, 0.5),
            NativePrecipitationRequest {
                pixel_size: -1.0,
                ..request(5_000, -1.5, 0.1, 20.0)
            },
        ] {
            assert_eq!(set(drawn, std::ptr::null_mut()), ABI_OK);
        }
        assert_eq!(warned(&sink), ["CSHARP_PRECIPITATION"]);
        assert_eq!(
            set(request(0, -1.5, 0.1, 20.0), std::ptr::null_mut()),
            ABI_OK
        );
        let mut call = services.finish_call().expect("stop");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetPrecipitation {
                precipitation: None
            }]
        );
    }

    #[test]
    fn wetness_publishes_as_retained_environment_reads_back_and_zero_dries() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let read = |api: &NativeEngineApi| unsafe {
            let mut readout = NativeWetnessReadout::default();
            assert_eq!(
                (api.camera_view.read_wetness)(
                    api.camera_view.context,
                    &mut readout,
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            (readout.wetness, readout.puddles, readout.frozen)
        };
        services.begin_call(binding());
        let api = services.api();
        assert_eq!(read(&api), (0.0, 0.0, 0.0));
        let set = |wetness, puddles, frozen, refusal| unsafe {
            (api.camera_view.set_wetness)(
                api.camera_view.context,
                &NativeWetnessRequest {
                    wetness,
                    puddles,
                    frozen,
                },
                refusal,
            )
        };
        assert_eq!(set(0.7, 0.4, 1.5, std::ptr::null_mut()), ABI_OK);
        assert_eq!(read(&api), (0.7, 0.4, 1.0), "frozen clamps");
        let mut call = services.finish_call().expect("wetness call");
        let selected = render_model::RenderDiff::SetWetness {
            wetness: Some(render_model::WetnessDescriptor {
                wetness: 0.7,
                puddles: 0.4,
                frozen: 1.0,
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        assert_eq!(read(&api), (0.7, 0.4, 1.0), "the wetness stays in force");
        let set = |wetness, puddles, frozen, refusal| unsafe {
            (api.camera_view.set_wetness)(
                api.camera_view.context,
                &NativeWetnessRequest {
                    wetness,
                    puddles,
                    frozen,
                },
                refusal,
            )
        };
        // A NaN is refused: the retained description keeps it. Values past
        // 0 to 1 are clamped into it, so nothing is warned of.
        for (wetness, puddles, frozen) in [
            (f32::NAN, 0.0, 0.0),
            (0.5, f32::NAN, 0.0),
            (0.5, 0.5, f32::NAN),
        ] {
            let mut refusal = crate::operation_diagnostics::empty_receipt();
            assert_eq!(set(wetness, puddles, frozen, &mut refusal), 0);
            assert_eq!(
                crate::operation_diagnostics::receipt_codes(&refusal),
                ["CSHARP_WETNESS"]
            );
        }
        assert_eq!(read(&api), (0.7, 0.4, 1.0), "a refusal changes nothing");
        assert!(warned(&sink).is_empty());
        assert_eq!(set(0.0, 1.0, 1.0, std::ptr::null_mut()), ABI_OK);
        assert_eq!(read(&api), (0.0, 0.0, 0.0));
        let mut call = services.finish_call().expect("dry");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetWetness { wetness: None }]
        );
    }

    #[test]
    fn snow_publishes_as_retained_environment_reads_back_and_zero_clears() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let vec3 = |x, y, z| NativeVec3 { x, y, z };
        let read = |api: &NativeEngineApi| unsafe {
            let mut readout = NativeSnowReadout::default();
            assert_eq!(
                (api.camera_view.read_snow)(
                    api.camera_view.context,
                    &mut readout,
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            readout
        };
        services.begin_call(binding());
        let api = services.api();
        assert_eq!(read(&api).amount, 0.0);
        let set = |amount, color, texels_per_metre, refusal| unsafe {
            (api.camera_view.set_snow)(
                api.camera_view.context,
                &NativeSnowRequest {
                    amount,
                    color,
                    texels_per_metre,
                },
                refusal,
            )
        };
        assert_eq!(
            set(1.5, vec3(0.9, 0.9, 1.0), 32.0, std::ptr::null_mut()),
            ABI_OK
        );
        let readout = read(&api);
        assert_eq!(
            (readout.amount, readout.color.z, readout.texels_per_metre),
            (1.0, 1.0, 32.0),
            "the amount clamps and the cover reads back within the call"
        );
        let mut call = services.finish_call().expect("snow call");
        let selected = render_model::RenderDiff::SetSnow {
            snow: Some(render_model::SnowDescriptor {
                amount: 1.0,
                color: [0.9, 0.9, 1.0],
                texels_per_metre: 32.0,
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        assert_eq!(read(&api).amount, 1.0, "the cover stays in force");
        let set = |amount, color, texels_per_metre, refusal| unsafe {
            (api.camera_view.set_snow)(
                api.camera_view.context,
                &NativeSnowRequest {
                    amount,
                    color,
                    texels_per_metre,
                },
                refusal,
            )
        };
        // A value that is not finite is refused: the retained description
        // keeps it. Snow reaches only each frame's world pass, so a negative
        // colour is drawn as given and warned of.
        for (amount, color, texels) in [
            (f32::NAN, vec3(1.0, 1.0, 1.0), 0.0),
            (0.5, vec3(1.0, 1.0, 1.0), f32::INFINITY),
        ] {
            let mut refusal = crate::operation_diagnostics::empty_receipt();
            assert_eq!(set(amount, color, texels, &mut refusal), 0);
            assert_eq!(
                crate::operation_diagnostics::receipt_codes(&refusal),
                ["CSHARP_SNOW"]
            );
        }
        assert_eq!(read(&api).amount, 1.0, "a refusal changes nothing");
        assert!(warned(&sink).is_empty());
        assert_eq!(
            set(0.5, vec3(-1.0, 1.0, 1.0), 0.0, std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(warned(&sink), ["CSHARP_SNOW"]);
        // No colour takes the Engine's snow white.
        assert_eq!(
            set(0.25, vec3(0.0, 0.0, 0.0), 0.0, std::ptr::null_mut()),
            ABI_OK
        );
        let readout = read(&api);
        assert_eq!(
            [readout.color.x, readout.color.y, readout.color.z],
            crate::camera_view::SNOW_WHITE
        );
        assert_eq!(
            set(0.0, vec3(1.0, 1.0, 1.0), 0.0, std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(read(&api).amount, 0.0);
        let mut call = services.finish_call().expect("thaw");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetSnow { snow: None }]
        );
    }

    fn decal_request(id: u64, life_seconds: f32, fade_seconds: f32) -> NativeDecalRequest {
        NativeDecalRequest {
            id,
            center: NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 2.0,
            },
            rotation: NativeQuat::default(),
            size: NativeVec3 {
                x: 0.5,
                y: 0.4,
                z: 0.5,
            },
            region: NativeVec4::default(),
            color: NativeColor {
                r: 0.2,
                g: 0.1,
                b: 0.1,
                a: 0.8,
            },
            roughness: 0.0,
            normal_strength: 0.0,
            emission: NativeVec3::default(),
            angle_falloff: true,
            on_vegetation: false,
            on_animated_meshes: false,
            life_seconds,
            fade_seconds,
            atlas: NativeDecalAtlasRequest::default(),
        }
    }

    /// Decals publish as retained scene state: a decal with a life fades
    /// from the presentation time its call publishes at and is removed once
    /// faded; replacing one changes its emission; removing, the readout,
    /// the atlas and the refusals.
    #[test]
    fn decals_publish_fade_on_the_presentation_timeline_and_go_when_faded() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::from([(
                "atlas.png".to_owned(),
                crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
            )]),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        let update = |services: &mut EngineServiceSet, step: u64, steps: u32| {
            services.begin_update_call(
                binding(),
                NativeProductUpdateFacts {
                    lifecycle_state: NativeProductLifecycleState::Running,
                    generation: 1,
                    control_revision: 1,
                    observed_host_time_nanoseconds: 0,
                    simulation_step: step,
                    fixed_step_hz: 10,
                    admitted_step_count: steps,
                    dropped_step_count: 0,
                    fixed_delta_seconds: 0.1,
                    gameplay_time_selected: true,
                    gameplay_rate: 1.0,
                    gameplay_advance_remaining_steps: 0,
                    host_elapsed_seconds: 0.1,
                },
            );
        };
        let calls = |api: &NativeEngineApi| {
            let api = *api;
            (
                move |request: NativeDecalRequest, refusal| unsafe {
                    (api.camera_view.set_decal)(api.camera_view.context, &request, refusal)
                },
                move || unsafe {
                    let mut readout = NativeDecalReadout::default();
                    assert_eq!(
                        (api.camera_view.read_decals)(
                            api.camera_view.context,
                            &mut readout,
                            std::ptr::null_mut()
                        ),
                        ABI_OK
                    );
                    readout
                },
            )
        };
        // Ten steps (one second) of presentation time first.
        update(&mut services, 0, 10);
        services.finish_call().expect("a second");
        update(&mut services, 10, 1);
        let api = services.api();
        let (set, read) = calls(&api);
        let mut atlas_info = NativeRenderResourceInfo::default();
        assert_eq!(
            unsafe {
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request("atlas.png"),
                    &mut atlas_info,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let atlas = NativeDecalAtlasRequest {
            color: NativeRenderResourceReference {
                value: atlas_info.handle.value,
            },
            normals: NativeRenderResourceReference::default(),
            emission: NativeRenderResourceReference {
                value: atlas_info.handle.value,
            },
        };
        assert_eq!(
            unsafe {
                (api.camera_view.set_decal_atlas)(
                    api.camera_view.context,
                    &atlas,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            set(decal_request(1, 0.0, 0.0), std::ptr::null_mut()),
            ABI_OK
        );
        let glowing = NativeVec3 {
            x: 4.0,
            y: 1.5,
            z: 0.2,
        };
        assert_eq!(
            set(
                NativeDecalRequest {
                    emission: glowing,
                    ..decal_request(2, 0.5, 0.25)
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        assert_eq!(read().emissive, 1);
        // Placing decal 2 again cools it; placing it glowing again restores it.
        assert_eq!(
            set(decal_request(2, 0.5, 0.25), std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(read().emissive, 0);
        assert_eq!(
            set(
                NativeDecalRequest {
                    emission: glowing,
                    ..decal_request(2, 0.5, 0.25)
                },
                std::ptr::null_mut()
            ),
            ABI_OK
        );
        // A centre or size that is not finite would overflow the decal's
        // span of bucket cells: refused, so nothing is placed.
        let mut refused = decal_request(3, 0.0, 0.0);
        for bad in [
            NativeVec3 {
                x: f32::INFINITY,
                y: 1.0,
                z: 1.0,
            },
            NativeVec3 {
                x: f32::NAN,
                y: 1.0,
                z: 1.0,
            },
        ] {
            refused.size = bad;
            let mut refusal = empty_receipt();
            assert_eq!(set(refused, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_DECAL"]);
        }
        refused.size = NativeVec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        };
        refused.center.x = f32::NEG_INFINITY;
        let mut refusal = empty_receipt();
        assert_eq!(set(refused, &mut refusal), 0);
        assert_eq!(receipt_codes(&refusal), ["CSHARP_DECAL"]);
        assert_eq!((read().decals, read().emissive), (2, 1));
        let mut call = services.finish_call().expect("decal call");
        let ops = call.take_output().frames[0].ops.clone();
        let placed = |id: u64| {
            ops.iter().find_map(|op| match op {
                render_model::RenderDiff::SetDecal { id: placed, decal } if *placed == id => {
                    Some(decal.clone())
                }
                _ => None,
            })
        };
        assert!(ops.iter().any(|op| matches!(
            op,
            render_model::RenderDiff::SetDecalAtlas {
                atlas: Some(render_model::DecalAtlasDescriptor {
                    normals: None,
                    emission: Some(_),
                    ..
                })
            }
        )));
        let lasting = placed(1).expect("decal 1");
        assert_eq!(
            (lasting.rotation, lasting.uv_rect, lasting.fade_end),
            ([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0], 0.0),
            "no turn and no region take the whole atlas unturned; no life stays"
        );
        // Published at 1.1 s: decal 2 fades from 1.6 s to 1.85 s.
        let fading = placed(2).expect("decal 2");
        assert_eq!(fading.emission, [4.0, 1.5, 0.2]);
        assert!((fading.fade_start - 1.6).abs() < 1e-9 && (fading.fade_end - 1.85).abs() < 1e-9);

        // Past its fade, decal 2 goes; decal 1 is removed by the product.
        update(&mut services, 11, 8);
        let api = services.api();
        let (_, read) = calls(&api);
        assert_eq!(
            unsafe {
                (api.camera_view.remove_decal)(
                    api.camera_view.context,
                    &NativeDecalRemoval { id: 1 },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(read().decals, 1);
        let mut call = services.finish_call().expect("removal call");
        let ops = call.take_output().frames[0].ops.clone();
        assert_eq!(
            ops,
            [
                render_model::RenderDiff::RemoveDecal { id: 1 },
                render_model::RenderDiff::RemoveDecal { id: 2 },
            ]
        );
        update(&mut services, 19, 1);
        let api = services.api();
        assert_eq!(calls(&api).1().decals, 0);
        services.finish_call().expect("empty");
    }

    #[test]
    fn volumetric_fog_and_fog_volumes_publish_in_call_order_and_bad_values_are_refused() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let vec3 = |x, y, z| NativeVec3 { x, y, z };
        let medium = |density, distance| NativeVolumetricFogRequest {
            density,
            albedo: vec3(0.9, 0.9, 0.9),
            anisotropy: 0.5,
            base_height: 0.0,
            falloff_height: 20.0,
            distance,
            ambient: 1.0,
        };
        let volume = |id, density| NativeFogVolumeRequest {
            id,
            shape: NativeFogVolumeShape::Box,
            center: vec3(1.0, 2.0, 3.0),
            half_extents: vec3(4.0, 2.0, 4.0),
            yaw_degrees: 30.0,
            density,
            albedo: vec3(0.8, 0.8, 0.8),
            emission: vec3(0.0, 0.0, 0.0),
            edge: 0.3,
            noise_scale: 2.0,
            noise_strength: 0.5,
            noise_velocity: vec3(1.0, 0.0, 0.0),
        };
        unsafe {
            let view = &api.camera_view;
            assert_eq!(
                (view.set_volumetric_fog)(view.context, &medium(0.02, 96.0), std::ptr::null_mut()),
                ABI_OK
            );
            assert_eq!(
                (view.set_fog_volume)(view.context, &volume(3, 0.5), std::ptr::null_mut()),
                ABI_OK
            );
            assert_eq!(
                (view.remove_fog_volume)(
                    view.context,
                    &NativeFogVolumeRemoval { id: 3 },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            let mut refusal = empty_receipt();
            assert_eq!(
                (view.set_volumetric_fog)(view.context, &medium(0.02, 0.0), &mut refusal),
                0
            );
            assert_eq!(receipt_codes(&refusal), ["CSHARP_VOLUMETRIC_FOG"]);
            let mut refusal = empty_receipt();
            assert_eq!(
                (view.set_fog_volume)(view.context, &volume(4, f32::INFINITY), &mut refusal),
                0
            );
            assert_eq!(receipt_codes(&refusal), ["CSHARP_FOG_VOLUME"]);
        }
        let mut call = services.finish_call().expect("fog call");
        let ops = &call.take_output().frames[0].ops;
        assert!(
            matches!(
                ops.as_slice(),
                [
                    render_model::RenderDiff::SetVolumetricFog { fog },
                    render_model::RenderDiff::SetFogVolume { id: 3, volume },
                    render_model::RenderDiff::RemoveFogVolume { id: 3 },
                ] if fog.density == 0.02 && fog.falloff_height == 20.0
                    && volume.half_extents == [4.0, 2.0, 4.0]
                    && volume.shape == render_model::FogVolumeShape::Box
            ),
            "{ops:?}"
        );
    }

    /// Fog regions and stirrers publish in call order; a region with too
    /// many cells along an axis and a stirrer without a radius are refused.
    #[test]
    fn fog_regions_and_stirrers_publish_in_call_order_and_bad_values_are_refused() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let vec3 = |x, y, z| NativeVec3 { x, y, z };
        // A 30 x 6 x 4 m sump at quarter-metre cells: 120 x 24 x 16.
        let region = |id, cell_size| NativeFogRegionRequest {
            id,
            center: vec3(0.0, 3.0, 0.0),
            half_extents: vec3(15.0, 3.0, 2.0),
            yaw_degrees: 0.0,
            cell_size,
            density: 0.6,
            albedo: vec3(0.6, 0.6, 0.65),
            emission: vec3(0.0, 0.0, 0.0),
            edge: 2.0,
            noise_scale: 1.5,
            noise_strength: 0.5,
            current: vec3(0.3, 0.0, 0.0),
            settle_seconds: 3.0,
        };
        let stirrer = |id, radius| NativeFogStirrerRequest {
            id,
            position: vec3(-10.0, 1.0, 0.0),
            velocity: vec3(3.0, 0.0, 0.0),
            radius,
            push: 0.8,
            clear: 1.5,
        };
        unsafe {
            let view = &api.camera_view;
            assert_eq!(
                (view.set_fog_region)(view.context, &region(1, 0.25), std::ptr::null_mut()),
                ABI_OK
            );
            assert_eq!(
                (view.set_fog_stirrer)(view.context, &stirrer(7, 0.6), std::ptr::null_mut()),
                ABI_OK
            );
            assert_eq!(
                (view.remove_fog_stirrer)(
                    view.context,
                    &NativeFogStirrerRemoval { id: 7 },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            assert_eq!(
                (view.remove_fog_region)(
                    view.context,
                    &NativeFogRegionRemoval { id: 1 },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            // 30 m at 0.2 m is 150 cells along x.
            let mut refusal = empty_receipt();
            assert_eq!(
                (view.set_fog_region)(view.context, &region(2, 0.2), &mut refusal),
                0
            );
            assert_eq!(receipt_codes(&refusal), ["CSHARP_FOG_REGION"]);
            let mut refusal = empty_receipt();
            assert_eq!(
                (view.set_fog_stirrer)(view.context, &stirrer(8, f32::NAN), &mut refusal),
                0
            );
            assert_eq!(receipt_codes(&refusal), ["CSHARP_FOG_STIRRER"]);
        }
        let mut call = services.finish_call().expect("fog call");
        let ops = &call.take_output().frames[0].ops;
        assert!(
            matches!(
                ops.as_slice(),
                [
                    render_model::RenderDiff::SetFogRegion { id: 1, region },
                    render_model::RenderDiff::RemoveFogRegion { id: 1 },
                    render_model::RenderDiff::SetFogStirrer { id: 7, stirrer },
                    render_model::RenderDiff::RemoveFogStirrer { id: 7 },
                ] if region.cells() == [120, 24, 16] && region.edge == 1.0
                    && stirrer.clear == 1.0 && stirrer.velocity == [3.0, 0.0, 0.0]
            ),
            "{ops:?}"
        );
    }

    /// A backdrop link anchored in a spatial session's world stays put when
    /// that session's origin rebases, with no product call; a camera's own
    /// link names its camera.
    #[test]
    fn backdrop_links_follow_their_camera_and_their_sessions_rebase() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let mut session = NativeSpatialSessionHandle::default();
        let mut camera = NativeCameraHandle::default();
        let backdrop = |camera, session| NativeBackdropRequest {
            camera: NativeOptionalCamera { camera },
            session: NativeOptionalSpatialSession { session },
            anchor: NativeWorldOriginGlobalPosition {
                cell_x: 5000,
                cell_y: 0,
                cell_z: -3000,
                offset_x: 0.5,
                offset_y: 0.0,
                offset_z: 0.25,
            },
            origin: NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            scale: 1000.0,
        };
        unsafe {
            assert_eq!(
                (api.spatial.create_session)(
                    api.spatial.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 16,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
            let view = &api.camera_view;
            let descriptor = NativeCameraDescriptor {
                pose: NativeCameraPose::default(),
                basis_mode: NativeCameraBasisMode::Derived,
                basis: NativeCameraBasis::default(),
                projection: NativeCameraProjection {
                    kind: NativeCameraProjectionKind::Perspective,
                    fov_y_degrees: 60.0,
                    vertical_size: 1.0,
                    near: 0.1,
                    far: 100.0,
                },
                viewport: NativeCameraViewport {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                },
                viewmodel_fov_y_degrees: 0.0,
            };
            assert_eq!(
                (view.create_camera)(view.context, &descriptor, &mut camera, std::ptr::null_mut()),
                ABI_OK
            );
            assert_eq!(
                (view.set_backdrop)(
                    view.context,
                    &backdrop(camera, session),
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            let mut refusal = empty_receipt();
            assert_eq!(
                (view.set_backdrop)(
                    view.context,
                    &backdrop(camera, NativeSpatialSessionHandle { value: 999 }),
                    &mut refusal
                ),
                0,
                "a session that does not live is refused"
            );
            assert_eq!(receipt_codes(&refusal), ["CSHARP_BACKDROP"]);
        }
        let backdrops = |call: &mut CsharpEngineCall| -> Vec<(Option<String>, Option<[f64; 3]>)> {
            call.take_output()
                .frames
                .iter()
                .flat_map(|frame| frame.ops.iter())
                .filter_map(|op| match op {
                    render_model::RenderDiff::SetBackdrop { camera, backdrop } => {
                        Some((camera.clone(), backdrop.map(|backdrop| backdrop.anchor)))
                    }
                    _ => None,
                })
                .collect()
        };
        let mut call = services.finish_call().expect("backdrop call");
        let camera_id = Some(format!("csharp-camera-{}", camera.value));
        assert_eq!(
            backdrops(&mut call),
            [(camera_id.clone(), Some([5000.5, 0.0, -2999.75]))],
            "the camera's link, its anchor at the session's zero origin"
        );
        // A call with no backdrop call emits nothing.
        services.begin_call(binding());
        let mut call = services.finish_call().expect("quiet call");
        assert!(backdrops(&mut call).is_empty());
        // The session's origin rebases by 4096 m east and 1024 m north: the
        // next call re-anchors the link in the new frame, untouched by the
        // product.
        services.begin_call(binding());
        let api = services.api();
        unsafe {
            let origin = &api.world_origin;
            let mut prepared = NativeWorldOriginPreparedHandle::default();
            assert_eq!(
                (origin.prepare)(
                    origin.context,
                    &NativeWorldOriginPrepareRequest {
                        session,
                        target_cell_x: 4096,
                        target_cell_y: 0,
                        target_cell_z: -1024,
                        entities: std::ptr::null(),
                        entities_len: 0,
                        exclude_outside_envelope: false,
                    },
                    &mut prepared,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
            let mut receipt = NativeWorldOriginCommitReceipt::default();
            assert_eq!(
                (origin.commit)(
                    origin.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut receipt,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
        }
        let mut call = services.finish_call().expect("rebase call");
        assert_eq!(
            backdrops(&mut call),
            [(camera_id.clone(), Some([904.5, 0.0, -1975.75]))],
            "re-anchored in the rebased frame"
        );
        // Clearing the camera's link removes it.
        services.begin_call(binding());
        let api = services.api();
        unsafe {
            let view = &api.camera_view;
            assert_eq!(
                (view.clear_backdrop)(
                    view.context,
                    &NativeClearBackdropRequest {
                        camera: NativeOptionalCamera { camera },
                    },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
        }
        let mut call = services.finish_call().expect("clear call");
        assert_eq!(backdrops(&mut call), [(camera_id, None)]);
    }

    /// Backdrop voxel presentations measure their level of detail from where
    /// the primary camera stands in the backdrop, under the link its view
    /// takes as each call settles: walking 100 m at 1:1000 moves that eye
    /// 0.1 units, and clearing the link leaves only the world camera.
    #[test]
    fn backdrop_presentations_measure_from_the_primary_cameras_backdrop_eye() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        let descriptor = |z: f32| NativeCameraDescriptor {
            pose: NativeCameraPose {
                position: NativeVec3 { x: 0.0, y: 1.0, z },
                pitch_degrees: 0.0,
                yaw_degrees: 0.0,
            },
            basis_mode: NativeCameraBasisMode::Derived,
            basis: NativeCameraBasis::default(),
            projection: NativeCameraProjection {
                kind: NativeCameraProjectionKind::Perspective,
                fov_y_degrees: 60.0,
                vertical_size: 1.0,
                near: 0.1,
                far: 100.0,
            },
            viewport: NativeCameraViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            viewmodel_fov_y_degrees: 0.0,
        };
        services.begin_call(binding());
        let api = services.api();
        let mut camera = NativeCameraHandle::default();
        unsafe {
            let view = &api.camera_view;
            assert_eq!(
                (view.create_camera)(
                    view.context,
                    &descriptor(0.0),
                    &mut camera,
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            assert_eq!(
                (view.set_active_camera)(view.context, camera, std::ptr::null_mut()),
                ABI_OK
            );
            assert_eq!(
                (view.set_backdrop)(
                    view.context,
                    &NativeBackdropRequest {
                        camera: NativeOptionalCamera::default(),
                        session: NativeOptionalSpatialSession::default(),
                        anchor: NativeWorldOriginGlobalPosition::default(),
                        origin: NativeVec3 {
                            x: 2.0,
                            y: 0.0,
                            z: 0.0,
                        },
                        scale: 1000.0,
                    },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
        }
        services.finish_call().expect("link call");
        let viewer = services.voxel_scene_presentation.viewer().expect("viewer");
        assert_eq!(viewer.world, [0.0, 1.0, 0.0]);
        assert_eq!(viewer.backdrop, Some([2.0, 0.001, 0.0]));

        // Walking 100 m north moves the backdrop's eye 0.1 units.
        services.begin_call(binding());
        let api = services.api();
        unsafe {
            let view = &api.camera_view;
            assert_eq!(
                (view.update_camera)(
                    view.context,
                    &NativeCameraUpdateRequest {
                        camera,
                        descriptor: descriptor(-100.0),
                    },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
        }
        services.finish_call().expect("walk call");
        let viewer = services.voxel_scene_presentation.viewer().expect("viewer");
        assert_eq!(viewer.backdrop, Some([2.0, 0.001, -0.1]));

        // Clearing the link leaves the world camera alone.
        services.begin_call(binding());
        let api = services.api();
        unsafe {
            let view = &api.camera_view;
            assert_eq!(
                (view.clear_backdrop)(
                    view.context,
                    &NativeClearBackdropRequest {
                        camera: NativeOptionalCamera::default(),
                    },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
        }
        services.finish_call().expect("clear call");
        let viewer = services.voxel_scene_presentation.viewer().expect("viewer");
        assert_eq!(viewer.world, [0.0, 1.0, -100.0]);
        assert_eq!(viewer.backdrop, None);
    }

    #[test]
    fn cloud_regions_publish_in_call_order_and_bad_ones_are_refused() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let region = |id, radius| NativeCloudRegionRequest {
            id,
            center: NativeVec2 { x: 100.0, y: -40.0 },
            radius,
            coverage: 0.9,
            darkness: 0.5,
            drift: NativeVec2 { x: 3.0, y: 0.0 },
            thickness: 6000.0,
            kind: NativeCloudKind::Cumulonimbus,
        };
        unsafe {
            let view = &api.camera_view;
            assert_eq!(
                (view.set_cloud_region)(view.context, &region(7, 800.0), std::ptr::null_mut()),
                ABI_OK
            );
            assert_eq!(
                (view.remove_cloud_region)(
                    view.context,
                    &NativeCloudRegionRemoval { id: 7 },
                    std::ptr::null_mut()
                ),
                ABI_OK
            );
            let mut refusal = empty_receipt();
            assert_eq!(
                (view.set_cloud_region)(view.context, &region(8, 0.0), &mut refusal),
                0
            );
            assert_eq!(receipt_codes(&refusal), ["CSHARP_CLOUD_REGION"]);
        }
        let mut call = services.finish_call().expect("cloud call");
        let ops = &call.take_output().frames[0].ops;
        assert!(
            matches!(
                ops.as_slice(),
                [
                    render_model::RenderDiff::SetCloudRegion { id: 7, region },
                    render_model::RenderDiff::RemoveCloudRegion { id: 7 },
                ] if region.center == [100.0, -40.0]
                    && region.drift == [3.0, 0.0]
                    && region.kind == render_model::CloudKind::Cumulonimbus
                    && region.thickness == 6000.0
            ),
            "{ops:?}"
        );
    }

    /// The renderer keeps every region and draws the first 32 by id; the
    /// product hears of it once, whatever it sets or takes away after.
    #[test]
    fn one_cloud_region_past_what_draws_is_published_and_warned_of_once() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        services.begin_call(binding());
        let api = services.api();
        let view = &api.camera_view;
        let set = |id| {
            let region = NativeCloudRegionRequest {
                id,
                center: NativeVec2 { x: 0.0, y: 0.0 },
                radius: 100.0,
                coverage: 1.0,
                darkness: 0.0,
                drift: NativeVec2 { x: 0.0, y: 0.0 },
                thickness: 0.0,
                kind: NativeCloudKind::Cumulus,
            };
            let status =
                unsafe { (view.set_cloud_region)(view.context, &region, std::ptr::null_mut()) };
            assert_eq!(status, ABI_OK);
        };
        let limit = render_model::CloudRegionDescriptor::MAX_REGIONS as u32;
        (0..limit).for_each(&set);
        // Placing a live region again is not one more.
        set(0);
        assert!(warned(&sink).is_empty());
        set(limit);
        set(limit + 1);
        assert_eq!(warned(&sink), ["CSHARP_CLOUD_REGION_LIMIT"]);
        let mut call = services.finish_call().expect("cloud call");
        assert_eq!(
            call.take_output().frames[0].ops.len(),
            limit as usize + 2,
            "every region is published"
        );
    }

    #[test]
    fn clouds_publish_as_retained_environment_and_zero_coverage_keeps_the_layer_for_regions() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let request = |coverage, drift: f32, altitude, scale, red| NativeCloudsRequest {
            coverage,
            drift: NativeVec2 { x: drift, y: 2.0 },
            altitude,
            scale,
            color: NativeVec3 {
                x: red,
                y: 1.0,
                z: 1.0,
            },
            thickness: 0.0,
            kind: NativeCloudKind::Cumulus,
            twilight_degrees: 0.0,
            pixel_metres: 0.0,
            shade_steps: 0,
            edge_sharpness: 0.0,
            detail_erosion: 0.0,
        };
        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativeCloudsRequest, refusal| unsafe {
            (api.camera_view.set_clouds)(api.camera_view.context, &request, refusal)
        };
        assert_eq!(
            set(request(0.6, 8.0, 1500.0, 600.0, 1.0), std::ptr::null_mut()),
            ABI_OK
        );
        let mut call = services.finish_call().expect("clouds call");
        let selected = render_model::RenderDiff::SetClouds {
            clouds: Some(render_model::CloudsDescriptor {
                coverage: 0.6,
                drift: [8.0, 2.0],
                altitude: 1500.0,
                scale: 600.0,
                color: [1.0; 3],
                thickness: 0.0,
                kind: render_model::CloudKind::Cumulus,
                twilight_degrees: 0.0,
                pixel_metres: 0.0,
                shade_steps: 0,
                edge_sharpness: 0.0,
                detail_erosion: 0.0,
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativeCloudsRequest, refusal| unsafe {
            (api.camera_view.set_clouds)(api.camera_view.context, &request, refusal)
        };
        // What the cloud and fog histories would keep is refused, and warns
        // of nothing.
        for refused in [
            request(f32::NAN, 8.0, 1500.0, 600.0, 1.0),
            request(0.5, f32::NAN, 1500.0, 600.0, 1.0),
            request(0.5, 8.0, 1500.0, 0.0, 1.0),
            NativeCloudsRequest {
                twilight_degrees: f32::NAN,
                ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
            },
            NativeCloudsRequest {
                edge_sharpness: f32::INFINITY,
                ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
            },
            NativeCloudsRequest {
                detail_erosion: f32::NAN,
                ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
            },
        ] {
            let mut refusal = empty_receipt();
            assert_eq!(set(refused, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_CLOUDS"]);
        }
        assert!(warned(&sink).is_empty());
        // A finite altitude at 0, a negative scale or colour is drawn as given
        // and warned of once; a negative twilight, cell size or edge
        // sharpness is that part's none or default.
        for drawn in [
            request(0.5, 8.0, 0.0, 600.0, 1.0),
            request(0.5, 8.0, 1500.0, -1.0, 1.0),
            request(0.5, 8.0, 1500.0, 600.0, -1.0),
            NativeCloudsRequest {
                twilight_degrees: -1.0,
                ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
            },
            NativeCloudsRequest {
                pixel_metres: -1.0,
                ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
            },
            NativeCloudsRequest {
                edge_sharpness: -1.0,
                ..request(0.5, 8.0, 1500.0, 600.0, 1.0)
            },
        ] {
            assert_eq!(set(drawn, std::ptr::null_mut()), ABI_OK);
        }
        assert_eq!(warned(&sink), ["CSHARP_CLOUDS"]);
        assert_eq!(
            set(request(0.0, 8.0, 1500.0, 600.0, 1.0), std::ptr::null_mut()),
            ABI_OK
        );
        // Coverage 0 draws no layer; its settings and twilight still reach
        // the cloud regions under it.
        let mut call = services.finish_call().expect("clear");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetClouds {
                clouds: Some(render_model::CloudsDescriptor {
                    coverage: 0.0,
                    drift: [8.0, 2.0],
                    altitude: 1500.0,
                    scale: 600.0,
                    color: [1.0; 3],
                    thickness: 0.0,
                    kind: render_model::CloudKind::Cumulus,
                    twilight_degrees: 0.0,
                    pixel_metres: 0.0,
                    shade_steps: 0,
                    edge_sharpness: 0.0,
                    detail_erosion: 0.0,
                }),
            }]
        );
    }

    #[test]
    fn the_atmosphere_publishes_as_retained_environment_and_all_zero_turns_it_off() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let request = |falloff: f32, radius: f32| NativeAtmosphereRequest {
            fog_base_height: 40.0,
            fog_falloff_height: falloff,
            haze_color: NativeColor {
                r: 1.0,
                g: 0.6,
                b: 0.3,
                a: 1.0,
            },
            haze_exponent: 8.0,
            sun_radius_degrees: radius,
            sun_halo: 0.4,
            sun_radiance: 40.0,
            sky_sun_direction: NativeVec3 {
                x: 0.0,
                y: -0.05,
                z: -1.0,
            },
            sky_sun_color: NativeColor {
                r: 1.0,
                g: 0.5,
                b: 0.3,
                a: 1.0,
            },
            sky_sun_intensity: 2.0,
        };
        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativeAtmosphereRequest, refusal| unsafe {
            (api.camera_view.set_atmosphere)(api.camera_view.context, &request, refusal)
        };
        assert_eq!(set(request(25.0, 1.5), std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("atmosphere call");
        let selected = render_model::RenderDiff::SetAtmosphere {
            atmosphere: Some(render_model::AtmosphereDescriptor {
                fog_base_height: 40.0,
                fog_falloff_height: 25.0,
                haze_color: [1.0, 0.6, 0.3],
                haze_exponent: 8.0,
                sun_radius_degrees: 1.5,
                sun_halo: 0.4,
                sun_radiance: 40.0,
                sky_sun_direction: [0.0, -0.05, -1.0],
                sky_sun_color: [1.0, 0.5, 0.3],
                sky_sun_intensity: 2.0,
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        let set = |request: NativeAtmosphereRequest, refusal| unsafe {
            (api.camera_view.set_atmosphere)(api.camera_view.context, &request, refusal)
        };
        // A value that is not finite is refused: the retained description
        // keeps it, the sky's sun lights the clouds' history and the disc is
        // drawn into the sky's light capture.
        for refused in [
            request(10.0, f32::NAN),
            NativeAtmosphereRequest {
                sky_sun_intensity: f32::INFINITY,
                ..request(10.0, 1.0)
            },
            NativeAtmosphereRequest {
                fog_base_height: f32::NAN,
                ..request(10.0, 1.0)
            },
        ] {
            let mut refusal = empty_receipt();
            assert_eq!(set(refused, &mut refusal), 0);
            assert_eq!(receipt_codes(&refusal), ["CSHARP_ATMOSPHERE"]);
        }
        // A negative falloff is fog of one density and a negative radiance
        // follows the light: drawn as given, and a negative halo warned of.
        for drawn in [
            request(-1.0, 1.0),
            NativeAtmosphereRequest {
                sun_radiance: -1.0,
                ..request(10.0, 1.0)
            },
            NativeAtmosphereRequest {
                sun_halo: -1.0,
                ..request(10.0, 1.0)
            },
        ] {
            assert_eq!(set(drawn, std::ptr::null_mut()), ABI_OK);
        }
        assert_eq!(warned(&sink), ["CSHARP_ATMOSPHERE"]);
        let off = NativeAtmosphereRequest {
            fog_base_height: 0.0,
            fog_falloff_height: 0.0,
            haze_color: NativeColor {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
            haze_exponent: 0.0,
            sun_radius_degrees: 0.0,
            sun_halo: 0.0,
            sun_radiance: 0.0,
            sky_sun_direction: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            sky_sun_color: NativeColor {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            },
            sky_sun_intensity: 0.0,
        };
        assert_eq!(set(off, std::ptr::null_mut()), ABI_OK);
        let mut call = services.finish_call().expect("off");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetAtmosphere { atmosphere: None }]
        );
    }

    #[test]
    fn colour_grading_publishes_as_retained_environment_and_neutral_turns_it_off() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let request = |temperature, tint, contrast, saturation| NativeColorGradingRequest {
            temperature,
            tint,
            contrast,
            saturation,
        };
        services.begin_call(binding());
        let api = services.api();
        let grade = |request: NativeColorGradingRequest, refusal| unsafe {
            (api.camera_view.set_color_grading)(api.camera_view.context, &request, refusal)
        };
        assert_eq!(
            grade(request(-0.2, 0.05, 0.1, 0.15), std::ptr::null_mut()),
            ABI_OK
        );
        let mut call = services.finish_call().expect("grading call");
        let selected = render_model::RenderDiff::SetColorGrading {
            color_grading: Some(render_model::ColorGradingDescriptor {
                temperature: -0.2,
                tint: 0.05,
                contrast: 0.1,
                saturation: 0.15,
            }),
        };
        assert_eq!(
            call.take_output().frames[0].ops,
            std::slice::from_ref(&selected)
        );
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(frame.ops.contains(&selected));

        services.begin_call(binding());
        let api = services.api();
        let grade = |request: NativeColorGradingRequest, refusal| unsafe {
            (api.camera_view.set_color_grading)(api.camera_view.context, &request, refusal)
        };
        // Grading reaches only each frame's finish: a control outside -1 to
        // 1 is drawn as given and warned of once. One that is not finite is
        // refused: the retained description keeps it.
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        assert_eq!(grade(request(f32::NAN, 0.0, 0.0, 0.0), &mut refusal), 0);
        assert_eq!(
            crate::operation_diagnostics::receipt_codes(&refusal),
            ["CSHARP_COLOR_GRADING"]
        );
        assert_eq!(
            grade(request(0.0, 0.0, 1.5, 0.0), std::ptr::null_mut()),
            ABI_OK
        );
        assert_eq!(warned(&sink), ["CSHARP_COLOR_GRADING"]);
        assert_eq!(
            grade(request(0.0, 0.0, 0.0, 0.0), std::ptr::null_mut()),
            ABI_OK
        );
        let mut call = services.finish_call().expect("neutral");
        assert_eq!(
            call.take_output().frames[0].ops,
            [render_model::RenderDiff::SetColorGrading {
                color_grading: None
            }]
        );
    }

    #[test]
    fn fog_and_tone_mapping_publish_as_retained_environment_and_warn_of_values_out_of_range() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut services = services_warning_to(&sink);
        let fog = |mode, start, end, density| NativeFogRequest {
            mode,
            color: NativeColor {
                r: 0.3,
                g: 0.35,
                b: 0.4,
                a: 1.0,
            },
            start,
            end,
            density,
        };

        services.begin_call(binding());
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.camera_view.set_fog)(
                    api.camera_view.context,
                    &fog(NativeFogMode::Linear, 3.0, 30.0, 0.0),
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.camera_view.set_tone_mapping)(
                    api.camera_view.context,
                    &NativeToneMappingRequest {
                        operator: NativeToneMappingOperator::AcesFilmic,
                        exposure: 0.8,
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut call = services.finish_call().expect("environment call");
        let selected = [
            render_model::RenderDiff::SetFog {
                fog: Some(render_model::FogDescriptor::Linear {
                    color: [0.3, 0.35, 0.4],
                    start: 3.0,
                    end: 30.0,
                }),
            },
            render_model::RenderDiff::SetToneMapping {
                tone_mapping: render_model::ToneMappingDescriptor {
                    operator: render_model::ToneMappingOperator::AcesFilmic,
                    exposure: 0.8,
                },
            },
        ];
        assert_eq!(call.take_output().frames[0].ops, selected);

        // A fresh attachment's baseline carries the retained selections.
        let attachment = services.snapshot_outputs(binding());
        let CsharpAppearanceCallOutput::Frame(frame) = &attachment.appearance[0] else {
            panic!("baseline graphics frame");
        };
        assert!(selected.iter().all(|op| frame.ops.contains(op)));

        // Fog and tone mapping reach only each frame's finish: finite values
        // out of range are drawn as given and warned of once per code, and
        // values that are not finite refused.
        services.begin_call(binding());
        let api = services.api();
        for request in [
            fog(NativeFogMode::Linear, 10.0, 5.0, 0.0),
            fog(NativeFogMode::Exponential, 0.0, 0.0, 0.0),
        ] {
            assert_eq!(
                unsafe {
                    (api.camera_view.set_fog)(
                        api.camera_view.context,
                        &request,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
        }
        assert_eq!(
            unsafe {
                (api.camera_view.set_tone_mapping)(
                    api.camera_view.context,
                    &NativeToneMappingRequest {
                        operator: NativeToneMappingOperator::Neutral,
                        exposure: -1.0,
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(warned(&sink), ["CSHARP_FOG", "CSHARP_TONE_MAPPING"]);
        for (fog_request, exposure) in [
            (fog(NativeFogMode::Exponential, 0.0, 0.0, f32::NAN), 1.0),
            (fog(NativeFogMode::Off, 0.0, 0.0, 0.0), f32::INFINITY),
        ] {
            let mut refusal = crate::operation_diagnostics::empty_receipt();
            let status = unsafe {
                if exposure.is_finite() {
                    (api.camera_view.set_fog)(api.camera_view.context, &fog_request, &mut refusal)
                } else {
                    (api.camera_view.set_tone_mapping)(
                        api.camera_view.context,
                        &NativeToneMappingRequest {
                            operator: NativeToneMappingOperator::Neutral,
                            exposure,
                        },
                        &mut refusal,
                    )
                }
            };
            assert_eq!(status, 0);
            assert_eq!(
                crate::operation_diagnostics::receipt_codes(&refusal).len(),
                1
            );
        }
        assert_eq!(
            unsafe {
                (api.camera_view.set_fog)(
                    api.camera_view.context,
                    &fog(NativeFogMode::Off, 0.0, 0.0, 0.0),
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut call = services.finish_call().expect("fog off");
        let ops = &call.take_output().frames[0].ops;
        assert!(
            matches!(
                ops.as_slice(),
                [
                    render_model::RenderDiff::SetFog { fog: None },
                    render_model::RenderDiff::SetToneMapping { tone_mapping },
                ] if tone_mapping.exposure == -1.0
            ),
            "{ops:?}"
        );
    }

    #[test]
    fn spatial_mutation_survives_later_call_failure_and_outer_discard() {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (api.spatial.create_session)(
                    api.spatial.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let cells = [NativePlanarNavCell::default()];
        let mut first = NativeNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.spatial.replace_navigation)(
                    api.spatial.context,
                    &navigation_request(session, &cells, 8),
                    &mut first,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(first.navigation_revision, 1);

        let mut rejected = NativeNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.spatial.replace_navigation)(
                    api.spatial.context,
                    &navigation_request(session, &cells, 0),
                    &mut rejected,
                    std::ptr::null_mut(),
                )
            },
            0,
            "the later generated call would throw and fail the product callback"
        );
        let _ = services.finish_call();

        let api = services.api();
        let mut after_discard = NativeNavigationProjectionReadout::default();
        assert_eq!(
            unsafe {
                (api.spatial.read_navigation_projection)(
                    api.spatial.context,
                    NativeNavigationProjectionReadRequest {
                        session,
                        grid_id: 0,
                    },
                    &mut after_discard,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(after_discard.present);
        assert_eq!(after_discard.navigation_revision, first.navigation_revision);
        assert_eq!(after_discard.projection_hash, first.projection_hash);

        services.begin_call(binding());
        let api = services.api();
        let mut retry = NativeNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.spatial.replace_navigation)(
                    api.spatial.context,
                    &navigation_request(session, &cells, 8),
                    &mut retry,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(retry.navigation_revision, 2);
        services.finish_call().expect("unrelated staged families");
    }

    #[test]
    fn content_backed_spatial_replacement_is_identified_and_fail_atomic() {
        let valid_path = "spatial/example/collision-navigation.json";
        let invalid_path = "spatial/example/invalid-collision-navigation.json";
        let valid = br#"{
            "schemaVersion":1,
            "staticMeshArtifactId":"mesh/example",
            "bounds":{"min":[0.0,0.0,0.0],"max":[3.0,20.0,2.0]},
            "collision":{"positions":[[0.0,0.0,0.0],[2.0,0.0,0.0],[0.0,0.0,2.0]],"triangles":[[0,1,2]]},
            "navigation":{"id":"navigation/example","config":{"schemaVersion":1,"cellSize":0.8,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1},"cells":[{"column":0,"row":0,"level":51,"supportHeight":12.8,"walkable":true},{"column":1,"row":0,"level":51,"supportHeight":12.8,"walkable":true},{"column":2,"row":0,"level":51,"supportHeight":12.8,"walkable":true}]}
        }"#;
        let invalid = br#"{
            "schemaVersion":1,
            "staticMeshArtifactId":"mesh/invalid",
            "bounds":{"min":[0.0,0.0,0.0],"max":[2.0,1.0,2.0]},
            "collision":{"positions":[[0.0,0.0,0.0],[2.0,0.0,0.0],[0.0,0.0,2.0]],"triangles":[[0,1,9]]},
            "navigation":{"id":"navigation/invalid","config":{"schemaVersion":1,"cellSize":1.0,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1},"cells":[]}
        }"#;
        let mut content = BTreeMap::new();
        content.insert(
            valid_path.to_owned(),
            crate::ContentBytes::from(valid.as_slice()),
        );
        content.insert(
            invalid_path.to_owned(),
            crate::ContentBytes::from(invalid.as_slice()),
        );
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            content,
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (api.spatial.create_session)(
                    api.spatial.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut valid_reference = NativeContentReferenceHandle::default();
        let valid_open = NativeContentOpenRequest {
            path: NativeUtf8Slice {
                bytes: valid_path.as_ptr(),
                len: valid_path.len(),
            },
        };
        assert_eq!(
            unsafe {
                (api.content.open_reference)(
                    api.content.context,
                    &valid_open,
                    &mut valid_reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let request = NativeSpatialContentArtifactReplaceRequest {
            session,
            content: valid_reference,
            navigation_grid_id: 7,
            navigation_chunk_size: 8,
            navigation_max_step_cells: 1,
        };
        let mut receipt = NativeSpatialContentArtifactReplaceReceipt::default();
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                (api.spatial.replace_content_artifact)(
                    api.spatial.context,
                    &request,
                    &mut receipt,
                    &mut error,
                )
            },
            ABI_OK
        );
        assert_eq!(receipt.content_reference_value, valid_reference.value);
        assert_eq!(receipt.collision_vertex_count, 3);
        assert_eq!(receipt.collision_triangle_count, 1);
        assert_eq!(receipt.navigation_cell_count, 3);

        let mut step = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.spatial.evaluate_navigation_step)(
                    api.spatial.context,
                    NativeNavigationStepRequest {
                        session,
                        from: NativeVec3 {
                            x: 0.4,
                            y: 12.8,
                            z: 0.4,
                        },
                        target: NativeVec3 {
                            x: 2.0,
                            y: 12.8,
                            z: 0.4,
                        },
                        max_step_units: 0.5,
                        max_visited: 32,
                        grid_id: 0,
                    },
                    &mut step,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);
        assert_eq!(step.next_path_cell.y, 51);
        assert!((step.next_waypoint.y - 12.8).abs() < f32::EPSILON);

        let mut readout = NativeSpatialContentArtifactReadout::default();
        assert_eq!(
            unsafe {
                (api.spatial.read_content_artifact)(
                    api.spatial.context,
                    NativeSpatialContentArtifactReadRequest { session },
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(readout.present);
        assert_eq!(
            readout.content_reference_value,
            receipt.content_reference_value
        );
        assert_eq!(
            readout.collision_projection_hash,
            receipt.collision_projection_hash
        );
        assert_eq!(
            readout.navigation_projection_hash,
            receipt.navigation_projection_hash
        );

        let mut invalid_reference = NativeContentReferenceHandle::default();
        let invalid_open = NativeContentOpenRequest {
            path: NativeUtf8Slice {
                bytes: invalid_path.as_ptr(),
                len: invalid_path.len(),
            },
        };
        assert_eq!(
            unsafe {
                (api.content.open_reference)(
                    api.content.context,
                    &invalid_open,
                    &mut invalid_reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let scene_before = Arc::clone(&services.spatial.sessions[&session.value].scene);
        let invalid_request = NativeSpatialContentArtifactReplaceRequest {
            content: invalid_reference,
            ..request
        };
        let mut rejected = NativeSpatialContentArtifactReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (api.spatial.replace_content_artifact)(
                    api.spatial.context,
                    &invalid_request,
                    &mut rejected,
                    &mut error,
                )
            },
            0
        );
        assert_spatial_admission_diagnostic(error, "CSHARP_SPATIAL_CONTENT_COLLISION");
        let mut after_rejection = NativeSpatialContentArtifactReadout::default();
        assert_eq!(
            unsafe {
                (api.spatial.read_content_artifact)(
                    api.spatial.context,
                    NativeSpatialContentArtifactReadRequest { session },
                    &mut after_rejection,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(after_rejection, readout);
        assert!(
            Arc::ptr_eq(
                &scene_before,
                &services.spatial.sessions[&session.value].scene
            ),
            "refusal must preserve the exact scene, including collision and residency"
        );

        assert_eq!(
            unsafe { (api.content.destroy_reference)(api.content.context, valid_reference) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.spatial.replace_content_artifact)(
                    api.spatial.context,
                    &request,
                    &mut rejected,
                    &mut error,
                )
            },
            0,
            "a stale Content reference was accepted"
        );
        assert_spatial_admission_diagnostic(error, "CSHARP_SPATIAL_CONTENT_REFERENCE");

        // Collision residency that removes the base artifact's instance takes
        // the base out of the composition: its cells leave navigation in the
        // same call. Its asset stays while an ordinary instance uses it.
        // The first admission's collider asset id, counted down from the top.
        let base_asset = u64::MAX;
        let collision_residency = |instances: &[NativeStaticMeshInstance],
                                   removed_instances: &[u64]| {
            let mut collision = NativeCollisionReplaceReceipt::default();
            let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe {
                    (api.spatial.apply_collision_residency)(
                        api.spatial.context,
                        &NativeCollisionResidencyRequest {
                            session,
                            assets: std::ptr::null(),
                            assets_len: 0,
                            vertices: std::ptr::null(),
                            vertices_len: 0,
                            triangles: std::ptr::null(),
                            triangles_len: 0,
                            instances: instances.as_ptr(),
                            instances_len: instances.len(),
                            removed_assets: std::ptr::null(),
                            removed_assets_len: 0,
                            removed_instances: removed_instances.as_ptr(),
                            removed_instances_len: removed_instances.len(),
                            deferred: false,
                        },
                        &mut collision,
                        &mut error,
                    )
                },
                ABI_OK
            );
            collision
        };
        let product_copy = [NativeStaticMeshInstance {
            id: 77,
            asset: base_asset,
            transform: NativeTransform {
                translation: NativeVec3 {
                    x: 10.0,
                    y: 0.0,
                    z: 0.0,
                },
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
        }];
        collision_residency(&product_copy, &[]);
        let collision = collision_residency(&[], &[base_asset]);
        assert_eq!((collision.asset_count, collision.instance_count), (1, 1));
        match services.spatial.sessions[&session.value]
            .scene
            .raycast_world([10.4, 5.0, 0.4], [0.0, -1.0, 0.0], 50.0)
        {
            Some(engine_spatial::SpatialCollisionHit::StaticMesh(hit)) => {
                assert_eq!((hit.instance.0, hit.asset.0), (77, base_asset));
            }
            other => panic!("the base asset's copy was not hit: {other:?}"),
        }
        let mut removed = NativeNavigationStepResult::default();
        assert_eq!(
            unsafe {
                (api.spatial.evaluate_navigation_step)(
                    api.spatial.context,
                    NativeNavigationStepRequest {
                        session,
                        from: NativeVec3 {
                            x: 0.4,
                            y: 12.8,
                            z: 0.4,
                        },
                        target: NativeVec3 {
                            x: 2.0,
                            y: 12.8,
                            z: 0.4,
                        },
                        max_step_units: 0.5,
                        max_visited: 32,
                        grid_id: 0,
                    },
                    &mut removed,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            removed.outcome,
            NativeNavigationPathOutcome::StartNotWalkable
        );
        assert!(removed.navigation_revision > step.navigation_revision);
        let mut without_base = NativeSpatialContentArtifactReadout::default();
        assert_eq!(
            unsafe {
                (api.spatial.read_content_artifact)(
                    api.spatial.context,
                    NativeSpatialContentArtifactReadRequest { session },
                    &mut without_base,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(!without_base.present);
        let _ = services.finish_call();
    }
    /// An admitted artifact's navigation, like its collision, follows a
    /// world-origin commit by a non-whole number of its 0.8 m cells, and a
    /// replacement admitted afterwards keeps the committed origin.
    #[test]
    fn content_artifact_navigation_follows_world_origin_commits() {
        let path = "spatial/example/collision-navigation.json";
        let artifact = br#"{
            "schemaVersion":1,
            "staticMeshArtifactId":"mesh/example",
            "bounds":{"min":[0.0,0.0,0.0],"max":[3.0,20.0,2.0]},
            "collision":{"positions":[[0.0,0.0,0.0],[2.0,0.0,0.0],[0.0,0.0,2.0]],"triangles":[[0,1,2]]},
            "navigation":{"id":"navigation/example","config":{"schemaVersion":1,"cellSize":0.8,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1},"cells":[{"column":0,"row":0,"level":51,"supportHeight":12.8,"walkable":true},{"column":1,"row":0,"level":51,"supportHeight":12.8,"walkable":true},{"column":2,"row":0,"level":51,"supportHeight":12.8,"walkable":true}]}
        }"#;
        let mut content = BTreeMap::new();
        content.insert(
            path.to_owned(),
            crate::ContentBytes::from(artifact.as_slice()),
        );
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            content,
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (api.spatial.create_session)(
                    api.spatial.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.content.open_reference)(
                    api.content.context,
                    &NativeContentOpenRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let replace = || {
            let mut receipt = NativeSpatialContentArtifactReplaceReceipt::default();
            let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe {
                    (api.spatial.replace_content_artifact)(
                        api.spatial.context,
                        &NativeSpatialContentArtifactReplaceRequest {
                            session,
                            content: reference,
                            navigation_grid_id: 7,
                            navigation_chunk_size: 8,
                            navigation_max_step_cells: 1,
                        },
                        &mut receipt,
                        &mut error,
                    )
                },
                ABI_OK
            );
        };
        let step = |from: [f32; 3], target: [f32; 3]| {
            let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
            let mut step = NativeNavigationStepResult::default();
            assert_eq!(
                unsafe {
                    (api.spatial.evaluate_navigation_step)(
                        api.spatial.context,
                        NativeNavigationStepRequest {
                            session,
                            from: vec3(from),
                            target: vec3(target),
                            max_step_units: 0.5,
                            max_visited: 32,
                            grid_id: 0,
                        },
                        &mut step,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            step
        };
        let ray_distance = |services: &EngineServiceSet, from: [f32; 3]| {
            let hit = services.spatial.sessions[&session.value]
                .scene
                .raycast_world(from.map(f64::from), [0.0, -1.0, 0.0], 50.0);
            match hit {
                Some(engine_spatial::SpatialCollisionHit::StaticMesh(hit)) => Some(hit.distance),
                _ => None,
            }
        };
        let moved =
            |point: [f32; 3], delta: [f32; 3]| [0, 1, 2].map(|axis| point[axis] + delta[axis]);
        let (from, target, above) = ([0.4, 12.8, 0.4], [2.0, 12.8, 0.4], [0.5, 5.0, 0.5]);

        replace();
        let before = step(from, target);
        assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);
        let distance = ray_distance(&services, above).expect("the artifact collision is resident");

        let mut prepared = NativeWorldOriginPreparedHandle::default();
        assert_eq!(
            unsafe {
                (api.world_origin.prepare)(
                    api.world_origin.context,
                    &NativeWorldOriginPrepareRequest {
                        session,
                        target_cell_x: 1_000,
                        target_cell_y: 3,
                        target_cell_z: 5,
                        entities: std::ptr::null(),
                        entities_len: 0,
                        exclude_outside_envelope: false,
                    },
                    &mut prepared,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut commit = NativeWorldOriginCommitReceipt::default();
        assert_eq!(
            unsafe {
                (api.world_origin.commit)(
                    api.world_origin.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut commit,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let delta = [-1_000.0, -3.0, -5.0];

        let after = step(moved(from, delta), moved(target, delta));
        assert_eq!(after.outcome, NativeNavigationPathOutcome::Reached);
        assert_eq!(
            (
                after.next_path_cell.x,
                after.next_path_cell.y,
                after.next_path_cell.z
            ),
            (
                before.next_path_cell.x,
                before.next_path_cell.y,
                before.next_path_cell.z
            )
        );
        let expected = moved(
            [
                before.next_waypoint.x,
                before.next_waypoint.y,
                before.next_waypoint.z,
            ],
            delta,
        );
        assert!(
            (after.next_waypoint.x - expected[0]).abs() < 1.0e-3
                && (after.next_waypoint.y - expected[1]).abs() < 1.0e-3
                && (after.next_waypoint.z - expected[2]).abs() < 1.0e-3,
            "waypoint {:?} is not {expected:?}",
            after.next_waypoint
        );
        assert_eq!(
            step(from, target).outcome,
            NativeNavigationPathOutcome::StartNotWalkable,
            "the pre-commit local position still navigated"
        );
        assert_eq!(ray_distance(&services, moved(above, delta)), Some(distance));

        // A whole-content replacement keeps the committed origin and admits
        // the artifact's collision and navigation together in the current frame.
        replace();
        let mut origin = NativeWorldOriginReadout::default();
        assert_eq!(
            unsafe {
                (api.world_origin.read)(
                    api.world_origin.context,
                    NativeWorldOriginReadRequest { session },
                    &mut origin,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!((origin.cell_x, origin.cell_y, origin.cell_z), (1_000, 3, 5));
        assert_eq!(
            step(from, target).outcome,
            NativeNavigationPathOutcome::Reached
        );
        assert_eq!(ray_distance(&services, above), Some(distance));
        let _ = services.finish_call();
    }

    /// Placed spatial artifacts compose with each other, the session's own
    /// static collision and world-origin commits, and each comes and goes
    /// under its identity without touching the rest.
    #[test]
    fn placed_content_artifacts_compose_and_unload_independently() {
        // A strip of `columns` walkable 1 m cells at height 0, floored by two
        // collision triangles.
        let strip = |name: &str, columns: usize| {
            let cells: Vec<String> = (0..columns)
                .map(|column| {
                    format!(r#"{{"column":{column},"row":0,"level":0,"supportHeight":0.0,"walkable":true}}"#)
                })
                .collect();
            format!(
                r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/{name}","bounds":{{"min":[0.0,-1.0,0.0],"max":[{columns}.0,1.0,1.0]}},"collision":{{"positions":[[0.0,0.0,0.0],[{columns}.0,0.0,0.0],[0.0,0.0,1.0],[{columns}.0,0.0,1.0]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/{name}","config":{{"schemaVersion":1,"cellSize":1.0,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
                cells.join(",")
            )
        };
        let mut content = BTreeMap::new();
        for (path, bytes) in [
            ("spatial/west.json", strip("west", 3)),
            ("spatial/east.json", strip("east", 2)),
            ("spatial/broken.json", "{\"schemaVersion\":1}".to_owned()),
        ] {
            content.insert(path.to_owned(), crate::ContentBytes::from(bytes.as_bytes()));
        }
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            content,
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (api.spatial.create_session)(
                    api.spatial.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let open = |path: &str| {
            let mut reference = NativeContentReferenceHandle::default();
            assert_eq!(
                unsafe {
                    (api.content.open_reference)(
                        api.content.context,
                        &NativeContentOpenRequest {
                            path: NativeUtf8Slice {
                                bytes: path.as_ptr(),
                                len: path.len(),
                            },
                        },
                        &mut reference,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            reference
        };
        let (west, east, broken) = (
            open("spatial/west.json"),
            open("spatial/east.json"),
            open("spatial/broken.json"),
        );
        let place = |id, content, column_offset| NativeSpatialContentArtifactInstance {
            id,
            content,
            column_offset,
            level_offset: 0,
            row_offset: 0,
            quarter_turns: 0,
            translation: NativeVec3::default(),
        };
        let translated =
            |id, content, column_offset, translation| NativeSpatialContentArtifactInstance {
                translation,
                ..place(id, content, column_offset)
            };
        let residency = |admitted: &[NativeSpatialContentArtifactInstance], removed: &[u64]| {
            let mut receipt = NativeSpatialContentArtifactResidencyReceipt::default();
            let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let status = unsafe {
                (api.spatial.apply_content_artifact_residency)(
                    api.spatial.context,
                    &NativeSpatialContentArtifactResidencyRequest {
                        session,
                        admitted: admitted.as_ptr(),
                        admitted_len: admitted.len(),
                        removed: removed.as_ptr(),
                        removed_len: removed.len(),
                        navigation_grid_id: 7,
                        navigation_chunk_size: 8,
                        navigation_max_step_cells: 1,
                        deferred: false,
                    },
                    &mut receipt,
                    &mut error,
                )
            };
            if status == ABI_OK {
                Ok(receipt)
            } else {
                assert_eq!(error.diagnostics_len, 1);
                let diagnostic = unsafe { *error.diagnostics };
                Err(unsafe {
                    std::str::from_utf8(std::slice::from_raw_parts(
                        diagnostic.code.bytes,
                        diagnostic.code.len,
                    ))
                    .unwrap()
                    .to_owned()
                })
            }
        };
        let step = |from: [f32; 3], target: [f32; 3]| {
            let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
            let mut step = NativeNavigationStepResult::default();
            assert_eq!(
                unsafe {
                    (api.spatial.evaluate_navigation_step)(
                        api.spatial.context,
                        NativeNavigationStepRequest {
                            session,
                            from: vec3(from),
                            target: vec3(target),
                            max_step_units: 0.5,
                            max_visited: 64,
                            grid_id: 0,
                        },
                        &mut step,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            step
        };
        let floor_height = |services: &EngineServiceSet, [x, z]: [f32; 2]| match services
            .spatial
            .sessions[&session.value]
            .scene
            .raycast_world([f64::from(x), 5.0, f64::from(z)], [0.0, -1.0, 0.0], 50.0)
        {
            Some(engine_spatial::SpatialCollisionHit::StaticMesh(hit)) => Some(hit.point.y),
            _ => None,
        };
        let floor_below =
            |services: &EngineServiceSet, point| floor_height(services, point).is_some();
        let has_instance = |services: &EngineServiceSet, id: u64| {
            services.spatial.sessions[&session.value]
                .scene
                .static_mesh_instance(engine_spatial::StaticMeshInstanceId(id))
                .is_some()
        };

        // The session's own static collision: a terrain tile far away.
        let terrain_vertices = [
            NativeVec3 {
                x: 20.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 22.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 20.0,
                y: 0.0,
                z: 2.0,
            },
        ];
        let terrain_triangle = [NativeTriangle { a: 0, b: 1, c: 2 }];
        let terrain_asset = [NativeStaticMeshAsset {
            id: 500,
            mesh_resource: NativeMeshResourceReference { value: 0 },
            first_vertex: 0,
            vertex_count: 3,
            first_triangle: 0,
            triangle_count: 1,
        }];
        let identity = NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        };
        let terrain_instance = [NativeStaticMeshInstance {
            id: 500,
            asset: 500,
            transform: identity,
        }];
        let collision_residency = |assets: &[NativeStaticMeshAsset],
                                   instances: &[NativeStaticMeshInstance],
                                   removed_instances: &[u64]| {
            let mut receipt = NativeCollisionReplaceReceipt::default();
            let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe {
                    (api.spatial.apply_collision_residency)(
                        api.spatial.context,
                        &NativeCollisionResidencyRequest {
                            session,
                            assets: assets.as_ptr(),
                            assets_len: assets.len(),
                            vertices: terrain_vertices.as_ptr(),
                            vertices_len: terrain_vertices.len(),
                            triangles: terrain_triangle.as_ptr(),
                            triangles_len: terrain_triangle.len(),
                            instances: instances.as_ptr(),
                            instances_len: instances.len(),
                            removed_assets: std::ptr::null(),
                            removed_assets_len: 0,
                            removed_instances: removed_instances.as_ptr(),
                            removed_instances_len: removed_instances.len(),
                            deferred: false,
                        },
                        &mut receipt,
                        &mut error,
                    )
                },
                ABI_OK
            );
            receipt
        };
        collision_residency(&terrain_asset, &terrain_instance, &[]);

        // Two closures side by side: one navigation across their boundary.
        let translated_west = NativeVec3 {
            x: 0.25,
            y: 0.375,
            z: 0.25,
        };
        // The west strip's floor stands where its translation lifts it.
        let west_floor = translated_west.y;
        let translated_east = NativeVec3 {
            x: 0.1,
            y: 0.125,
            z: 0.2,
        };
        let receipt = residency(
            &[
                translated(1, west, 0, translated_west),
                translated(2, east, 3, translated_east),
            ],
            &[],
        )
        .unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (2, 5)
        );
        let across = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
        assert_eq!(across.outcome, NativeNavigationPathOutcome::Reached);
        // The step keeps to the translated floor it starts on.
        assert!((across.next_waypoint.y - west_floor).abs() < 1.0e-3);
        assert!((floor_height(&services, [1.5, 0.5]).unwrap() - 0.375).abs() < 1.0e-9);
        assert!((floor_height(&services, [4.5, 0.5]).unwrap() - 0.125).abs() < 1.0e-9);
        assert!(floor_below(&services, [1.5, 0.5]) && floor_below(&services, [4.5, 0.5]));
        assert!(
            has_instance(&services, 500),
            "the session's own collision stays"
        );
        // The translated west artifact begins at x=.25. Navigation maps a
        // position within a cell of that translated footprint onto it, as
        // collision-derived navigation's snap across does; one farther out
        // fails rather than falling back to its integer cell.
        assert!(floor_height(&services, [0.05, 0.5]).is_none());
        assert_eq!(
            step([0.05, west_floor, 0.5], [1.5, west_floor, 0.5]).outcome,
            NativeNavigationPathOutcome::Reached
        );
        assert_eq!(
            step([-0.8, west_floor, 0.5], [1.5, west_floor, 0.5]).outcome,
            NativeNavigationPathOutcome::StartNotWalkable
        );

        // Malformed artifacts refuse and change nothing.
        let revision = across.navigation_revision;
        assert_eq!(
            residency(&[place(3, west, 6), place(4, broken, 9)], &[]).unwrap_err(),
            "CSHARP_SPATIAL_CONTENT_SCHEMA"
        );
        let malformed_translation = translated(
            3,
            west,
            6,
            NativeVec3 {
                x: f32::NAN,
                y: 0.0,
                z: 0.0,
            },
        );
        assert_eq!(
            residency(&[malformed_translation], &[]).unwrap_err(),
            "CSHARP_SPATIAL_CONTENT_TRANSFORM"
        );
        let unchanged = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
        assert_eq!(unchanged.navigation_revision, revision);
        assert!(!has_instance(&services, 3) && has_instance(&services, 1));

        // A resident identity placed again is replaced, and the last of
        // a repeated identity wins.
        let receipt = residency(&[place(1, west, 6), place(1, east, 6)], &[]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (2, 4)
        );
        assert!(!floor_below(&services, [1.5, 0.5]) && floor_below(&services, [6.5, 0.5]));
        residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
        assert!(floor_below(&services, [1.5, 0.5]));

        // Collision residency may remove a placed artifact's instance; the
        // placement leaves the composition with it, its navigation cells at
        // once and its asset with its last user.
        let before = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
        assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);
        let receipt = collision_residency(&[], &[], &[1]);
        assert_eq!(
            receipt.asset_count, 2,
            "the terrain and east assets stay, the west one leaves"
        );
        assert!(!has_instance(&services, 1) && !floor_below(&services, [1.5, 0.5]));
        let removed = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
        assert_eq!(
            removed.outcome,
            NativeNavigationPathOutcome::StartNotWalkable
        );
        assert!(removed.navigation_revision > before.navigation_revision);
        let receipt = residency(&[], &[]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (1, 2)
        );
        let receipt = residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (2, 5)
        );
        let before = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
        assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);

        // So may replacing it with the product's own instance.
        let product_instance = [NativeStaticMeshInstance {
            id: 1,
            asset: 500,
            transform: identity,
        }];
        let receipt = collision_residency(&[], &product_instance, &[]);
        assert_eq!(receipt.asset_count, 2);
        assert!(has_instance(&services, 1) && !floor_below(&services, [1.5, 0.5]));
        let replaced = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
        assert_eq!(
            replaced.outcome,
            NativeNavigationPathOutcome::StartNotWalkable
        );
        assert!(replaced.navigation_revision > before.navigation_revision);
        // Placing the artifact again replaces the product's instance.
        let receipt = residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (2, 5)
        );
        assert!(floor_below(&services, [1.5, 0.5]));

        // Unload one closure; the other and the terrain stay.
        let receipt = residency(&[], &[1]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (1, 2)
        );
        assert!(
            !has_instance(&services, 1)
                && has_instance(&services, 2)
                && has_instance(&services, 500)
        );
        assert!(!floor_below(&services, [1.5, 0.5]) && floor_below(&services, [4.5, 0.5]));
        assert_eq!(
            step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]).outcome,
            NativeNavigationPathOutcome::StartNotWalkable
        );
        // Reload it under the same identity.
        let receipt = residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (2, 5)
        );
        assert!(floor_below(&services, [1.5, 0.5]));

        // An ordinary instance of the west artifact's asset keeps the asset
        // when the artifact leaves, through collision or content residency.
        let west_asset = services.spatial.sessions[&session.value]
            .scene
            .static_mesh_instance(engine_spatial::StaticMeshInstanceId(1))
            .unwrap()
            .0;
        let product_copy = [NativeStaticMeshInstance {
            id: 600,
            asset: west_asset.0,
            transform: NativeTransform {
                translation: NativeVec3 {
                    x: 30.0,
                    y: 0.0,
                    z: 0.0,
                },
                ..identity
            },
        }];
        let copy_hit = |services: &EngineServiceSet| match services.spatial.sessions[&session.value]
            .scene
            .raycast_world([30.5, 5.0, 0.5], [0.0, -1.0, 0.0], 50.0)
        {
            Some(engine_spatial::SpatialCollisionHit::StaticMesh(hit)) => {
                Some((hit.instance.0, hit.asset))
            }
            _ => None,
        };
        collision_residency(&[], &product_copy, &[]);
        assert_eq!(copy_hit(&services), Some((600, west_asset)));
        let before = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
        assert_eq!(before.outcome, NativeNavigationPathOutcome::Reached);
        let receipt = collision_residency(&[], &[], &[1]);
        assert_eq!(
            (receipt.asset_count, receipt.instance_count),
            (3, 3),
            "terrain, east and the west asset its copy still uses"
        );
        assert!(!has_instance(&services, 1) && !floor_below(&services, [1.5, 0.5]));
        assert_eq!(copy_hit(&services), Some((600, west_asset)));
        let removed = step([0.5, west_floor, 0.5], [4.5, 0.0, 0.5]);
        assert_eq!(
            removed.outcome,
            NativeNavigationPathOutcome::StartNotWalkable
        );
        assert!(removed.navigation_revision > before.navigation_revision);
        residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
        let receipt = residency(&[], &[1]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (1, 2)
        );
        assert!(!has_instance(&services, 1) && !floor_below(&services, [1.5, 0.5]));
        assert_eq!(copy_hit(&services), Some((600, west_asset)));
        collision_residency(&[], &[], &[600]);
        let receipt = residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (2, 5)
        );
        assert!(floor_below(&services, [1.5, 0.5]));

        // A quarter turn takes the east strip from +X to -Z: its cells run
        // north from the west strip's first one, and so does its floor.
        let turned = NativeSpatialContentArtifactInstance {
            quarter_turns: 1,
            ..place(9, east, 0)
        };
        let receipt = residency(&[turned], &[]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (3, 7)
        );
        assert_eq!(
            step([0.5, west_floor, 0.5], [0.5, 0.0, -1.5]).outcome,
            NativeNavigationPathOutcome::Reached
        );
        assert!(floor_below(&services, [0.5, -1.5]) && !floor_below(&services, [1.5, -0.5]));
        let receipt = residency(&[], &[9]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (2, 5)
        );

        // A world-origin commit moves every closure; a later placement lands
        // on the same grid.
        let mut prepared = NativeWorldOriginPreparedHandle::default();
        assert_eq!(
            unsafe {
                (api.world_origin.prepare)(
                    api.world_origin.context,
                    &NativeWorldOriginPrepareRequest {
                        session,
                        target_cell_x: 10,
                        target_cell_y: 0,
                        target_cell_z: 0,
                        entities: std::ptr::null(),
                        entities_len: 0,
                        exclude_outside_envelope: false,
                    },
                    &mut prepared,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut commit = NativeWorldOriginCommitReceipt::default();
        assert_eq!(
            unsafe {
                (api.world_origin.commit)(
                    api.world_origin.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut commit,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            step([-9.5, west_floor, 0.5], [-5.5, 0.0, 0.5]).outcome,
            NativeNavigationPathOutcome::Reached
        );
        assert!(floor_below(&services, [-5.5, 0.5]));
        assert!((floor_height(&services, [-5.5, 0.5]).unwrap() - 0.125).abs() < 1.0e-9);
        let receipt = residency(&[place(4, east, 5)], &[]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (3, 7)
        );
        assert_eq!(
            step([-9.5, west_floor, 0.5], [-3.5, 0.0, 0.5]).outcome,
            NativeNavigationPathOutcome::Reached
        );
        assert!(floor_below(&services, [-3.5, 0.5]));

        let receipt = residency(&[], &[1, 2, 4]).unwrap();
        assert_eq!(
            (receipt.instance_count, receipt.navigation_cell_count),
            (0, 0)
        );
        assert!(has_instance(&services, 500));
        // Unloading every closure keeps the rebased grid for the next one.
        residency(&[translated(1, west, 0, translated_west)], &[]).unwrap();
        assert!(floor_below(&services, [-8.5, 0.5]) && !floor_below(&services, [1.5, 0.5]));
        assert!((floor_height(&services, [-8.5, 0.5]).unwrap() - 0.375).abs() < 1.0e-9);
        assert_eq!(
            step([-9.5, west_floor, 0.5], [-8.5, west_floor, 0.5]).outcome,
            NativeNavigationPathOutcome::Reached
        );
        let _ = services.finish_call();
    }

    /// A navigation step on a 64-block composed city of about a million
    /// walkable cells, against one block alone, aligned and translated.
    /// `cargo test --release -p csharp-engine-services --lib measure_composed_navigation_step -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing measurement"]
    fn measure_composed_navigation_step() {
        const BLOCK: usize = 128;
        const BLOCKS_PER_SIDE: i64 = 8;
        const STEPS: u32 = 200;
        let cells: Vec<String> = (0..BLOCK * BLOCK)
            .map(|index| {
                let (column, row) = (index % BLOCK, index / BLOCK);
                format!(r#"{{"column":{column},"row":{row},"level":0,"supportHeight":0.0,"walkable":true}}"#)
            })
            .collect();
        let block = format!(
            r#"{{"schemaVersion":1,"staticMeshArtifactId":"mesh/block","bounds":{{"min":[0.0,-1.0,0.0],"max":[{BLOCK}.0,1.0,{BLOCK}.0]}},"collision":{{"positions":[[0.0,0.0,0.0],[{BLOCK}.0,0.0,0.0],[0.0,0.0,{BLOCK}.0],[{BLOCK}.0,0.0,{BLOCK}.0]],"triangles":[[0,1,2],[1,3,2]]}},"navigation":{{"id":"navigation/block","config":{{"schemaVersion":1,"cellSize":1.0,"levelQuantum":0.25,"maximumSlopeDegrees":45.0,"requiredHeadroom":1.0,"supportProbeDrop":0.1}},"cells":[{}]}}}}"#,
            cells.join(",")
        );
        let mut content = BTreeMap::new();
        content.insert(
            "spatial/block.json".to_owned(),
            crate::ContentBytes::from(block.as_bytes()),
        );
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            content,
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (api.spatial.create_session)(
                    api.spatial.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let path = "spatial/block.json";
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.content.open_reference)(
                    api.content.context,
                    &NativeContentOpenRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let instance = |index: i64, translation| NativeSpatialContentArtifactInstance {
            id: index as u64 + 1,
            content: reference,
            column_offset: (index % BLOCKS_PER_SIDE) * BLOCK as i64,
            level_offset: 0,
            row_offset: (index / BLOCKS_PER_SIDE) * BLOCK as i64,
            quarter_turns: 0,
            translation,
        };
        let residency = |admitted: &[NativeSpatialContentArtifactInstance], removed: &[u64]| {
            let mut receipt = NativeSpatialContentArtifactResidencyReceipt::default();
            assert_eq!(
                unsafe {
                    (api.spatial.apply_content_artifact_residency)(
                        api.spatial.context,
                        &NativeSpatialContentArtifactResidencyRequest {
                            session,
                            admitted: admitted.as_ptr(),
                            admitted_len: admitted.len(),
                            removed: removed.as_ptr(),
                            removed_len: removed.len(),
                            navigation_grid_id: 7,
                            navigation_chunk_size: 8,
                            navigation_max_step_cells: 1,
                            deferred: false,
                        },
                        &mut receipt,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            receipt
        };
        let step = |from: [f32; 3], target: [f32; 3]| {
            let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
            let mut step = NativeNavigationStepResult::default();
            assert_eq!(
                unsafe {
                    (api.spatial.evaluate_navigation_step)(
                        api.spatial.context,
                        NativeNavigationStepRequest {
                            session,
                            from: vec3(from),
                            target: vec3(target),
                            max_step_units: 0.5,
                            max_visited: 64,
                            grid_id: 0,
                        },
                        &mut step,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            step
        };
        // Steps a few cells across the last block, which every layout holds.
        let last = BLOCKS_PER_SIDE * BLOCKS_PER_SIDE - 1;
        let corner = [last % BLOCKS_PER_SIDE, last / BLOCKS_PER_SIDE]
            .map(|offset| (offset * BLOCK as i64) as f32 + 10.5);
        let measure = |label: &str| {
            let from = [corner[0], 0.0, corner[1]];
            let target = [corner[0] + 3.0, 0.0, corner[1]];
            assert_eq!(
                step(from, target).outcome,
                NativeNavigationPathOutcome::Reached
            );
            let started = std::time::Instant::now();
            for _ in 0..STEPS {
                std::hint::black_box(step(from, target));
            }
            let per_step = started.elapsed() / STEPS;
            println!("{label}: {per_step:?} per step");
            per_step
        };
        let shifted = NativeVec3 {
            x: 0.25,
            y: 0.0,
            z: 0.25,
        };
        let mut results = Vec::new();
        for (layout, translation) in [("aligned", NativeVec3::default()), ("translated", shifted)] {
            let started = std::time::Instant::now();
            let one = residency(&[instance(last, translation)], &[]);
            println!(
                "{layout} single block: {} cells admitted in {:?}",
                one.navigation_cell_count,
                started.elapsed()
            );
            let single = measure(&format!("{layout} single block"));
            let rest: Vec<_> = (0..last)
                .map(|index| instance(index, translation))
                .collect();
            let started = std::time::Instant::now();
            let city = residency(&rest, &[]);
            println!(
                "{layout} city: {} cells admitted in {:?}",
                city.navigation_cell_count,
                started.elapsed()
            );
            let composed = measure(&format!("{layout} city"));
            results.push((layout, single, composed));
            let every: Vec<u64> = (0..=last).map(|index| index as u64 + 1).collect();
            residency(&[], &every);
            assert_eq!(
                step(
                    [corner[0], 0.0, corner[1]],
                    [corner[0] + 3.0, 0.0, corner[1]]
                )
                .outcome,
                NativeNavigationPathOutcome::StartNotWalkable,
                "removed blocks leave the lookup"
            );
        }
        let _ = services.finish_call();
        for (layout, single, composed) in results {
            assert!(
                composed < single * 4,
                "{layout}: a step on the city ({composed:?}) is not within a small factor of one block ({single:?})"
            );
        }
    }

    fn assert_spatial_admission_diagnostic(error: NativeOperationErrorReceipt, expected: &str) {
        assert_eq!(error.diagnostics_len, 1);
        let diagnostic = unsafe { *error.diagnostics };
        let text = |value: NativeUtf8Slice| unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(value.bytes, value.len)).unwrap()
        };
        assert_eq!(text(diagnostic.code), expected);
        assert!(!text(diagnostic.message).is_empty());
    }

    /// Product shutdown retires the published scene and sky first, so a
    /// product disposes an appearance and a texture still in use as it
    /// leaves them, in any order. An ordinary call still refuses.
    #[test]
    fn shutdown_disposes_what_the_product_still_shows() {
        use crate::operation_diagnostics::{empty_receipt, receipt_codes};
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::from([(
                "sky.png".to_owned(),
                crate::ContentBytes::from(crate::appearance::tests::RGBA_PNG),
            )]),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        services.begin_call(binding());
        let api = services.api();
        let mut texture = NativeRenderResourceInfo::default();
        let mut appearance = NativeAppearanceHandle::default();
        unsafe {
            assert_eq!(
                (api.graphics.open_resource)(
                    api.graphics.context,
                    &crate::appearance::tests::resource_request("sky.png"),
                    &mut texture,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
            assert_eq!(
                (api.camera_view.set_sky_background)(
                    api.camera_view.context,
                    texture.handle,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
            assert_eq!(
                (api.graphics.create_primitive)(
                    api.graphics.context,
                    crate::appearance::tests::primitive_request(),
                    &mut appearance,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
            let fact = crate::appearance::tests::appearance_fact(appearance);
            assert_eq!(
                (api.graphics.publish_snapshot)(
                    api.graphics.context,
                    &fact,
                    1,
                    std::ptr::null_mut(),
                ),
                ABI_OK
            );
        }
        let ghost = services
            .appearance
            .presentation_create_ghost_plate(crate::appearance::tests::ghost_plate_request(
                crate::appearance::tests::appearance_fact(appearance).object_id,
            ))
            .expect("a ghost plate of the shown object");
        services.finish_call().expect("published");
        // A refusal is borrowed until the next call, so each is read at once.
        let codes = |status, refusal: &NativeOperationErrorReceipt| {
            if status == ABI_OK {
                Vec::new()
            } else {
                receipt_codes(refusal)
            }
        };
        let dispose = |api: &NativeEngineApi| unsafe {
            let mut refusal = empty_receipt();
            let status =
                (api.graphics.destroy_appearance)(api.graphics.context, appearance, &mut refusal);
            codes(status, &refusal)
        };

        services.begin_call(binding());
        // The sky's texture releases under it, with a warning.
        let api = services.api();
        assert_eq!(
            unsafe {
                (api.graphics.destroy_resource)(
                    api.graphics.context,
                    texture.handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        services.finish_call().expect("released call");

        services.begin_shutdown_call(binding());
        services
            .appearance
            .presentation_destroy_ghost_plate(ghost)
            .expect("the retired ghost plate is still the product's to dispose");
        assert_eq!(dispose(&services.api()), Vec::<String>::new());
        services.finish_call().expect("shutdown call");
    }
}
