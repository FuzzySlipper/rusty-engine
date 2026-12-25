//! Concrete Engine capability adapters behind the trusted NativeAOT ABI.

pub mod acoustics;
mod admitted_work;
pub mod air;
mod appearance;
mod audio;
mod authored_content;
mod blast;
mod camera_view;
mod collision_inspection;
mod composition;
mod content;
mod content_source;
mod crowd;
mod crowd_dangers;
mod diagnostics;
mod dynamics;
mod fire;
mod gameplay_time;
mod ground_marks;
mod heightfield;
mod host;
#[cfg(not(target_os = "emscripten"))]
mod http;
mod impacts;
mod implicit_surfaces;
mod input;
mod input_controls;
mod kinematic;
mod motion;
// Emscripten has no sockets: Http and Session refuse there.
#[cfg_attr(not(target_os = "emscripten"), allow(dead_code))]
mod no_network;
#[cfg(target_os = "emscripten")]
use no_network::{http, session};
mod ocean;
mod operation_diagnostics;
mod perception;
mod persistence;
mod player_options;
mod powder_smoke;
mod presentation;
mod render_output;
mod render_resources;
mod renderer_settings;
mod rng;
#[cfg(not(target_os = "emscripten"))]
mod session;
mod spatial;
mod tween;
mod ui;
mod vegetation;
mod video;
mod voxel;
mod voxel_bodies;
mod voxel_content;
mod voxel_place;
mod voxel_scene_presentation;
mod water_body;
mod water_field;
mod weather;
mod worker_priority;
mod world_origin;

pub use appearance::{
    AnimationRealizationFact, GhostPlateRealizationFact, LandmarkPairDrawn, LandmarkPairReport,
    LandmarkSetReport,
};
pub use audio::AudioRealizationFact;

/// How far a renderer's deferred preparation is (`render_wgpu`'s
/// `PreparationReadout`), as the runtime reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RendererPreparation {
    pub completed_batch: u64,
    pub pending: u32,
    pub failed: u64,
}
pub use composition::{
    parse_runtime_appearance_catalog, CsharpAppearanceCallOutput, CsharpAppearanceCatalog,
    CsharpEngineCallOutput, CsharpEngineServicesError, EngineServiceSet,
};
pub use gameplay_time::{rate_value as gameplay_rate_value, GameplayTimeRequest};
pub use input_controls::NativeControl;
pub use player_options::{Picture, PlayerOptions};
pub use render_output::RenderOutputWork;
pub use render_resources::{
    CsharpRenderResource, CsharpRenderResourceKind, HeldRendererResources, RenderOutputResources,
};
pub use renderer_settings::{renderer_settings_descriptor, renderer_settings_request};
pub use spatial::SharedNavigationGrids;
pub use tween::TweenTime;
pub use video::VideoRealizationFact;

pub use collision_inspection::{
    CollisionInspection, CollisionLine, CollisionLineKind, CollisionSource, InspectedCollision,
    COLLISION_INSPECTION_LINES,
};
pub use content::{ContentBytes, ProductContentBundles, StagedContent};
pub use content_source::{
    parse_edits as parse_content_source_edits, ContentSource, ContentSourceRoots, JsonEdit,
};
pub use ui::{UiFile, UiFiles};
