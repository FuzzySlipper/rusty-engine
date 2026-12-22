//! What a scene snapshot's `scene.json` and `changes.json` hold, as serde of
//! the renderer's own types. The file reads nothing but renderer crates, so
//! the web workspace's renderer module compiles this same source to draw a
//! snapshot in a browser (`web/renderer`).

use render_host_contracts::RendererViewComposition;
use render_model::RenderFrameDiff;
use render_presentation::PresentationFrameDiff;
use render_wgpu::{SceneChange, SceneState};
use serde::{Deserialize, Deserializer, Serialize};

/// A value that may be null and is always written. Without this serde reads
/// a missing `Option` as `None`.
fn written<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

/// Where a snapshot came from and the state its baseline reaches.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotMetadata {
    #[serde(deserialize_with = "written")]
    pub product: Option<SceneSnapshotProduct>,
    pub host: SceneSnapshotHost,
    /// The adapter the live renderer drew with, when there was one.
    #[serde(deserialize_with = "written")]
    pub adapter: Option<String>,
    pub written_at_unix_ms: u64,
    pub state: SceneSnapshotState,
    pub options: SceneSnapshotOptions,
    /// The player's video-option choices, over the options and any product
    /// request.
    pub player_settings: render_model::RendererSettingsOverrides,
}

impl SceneSnapshotMetadata {
    /// Reads `scene.json`. A snapshot opens with the Engine that wrote it: one
    /// without a field this Engine writes refuses, naming its writer.
    pub fn read(json: &[u8]) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Writer {
            host: SceneSnapshotHost,
        }
        serde_json::from_slice(json).map_err(|error| {
            match serde_json::from_slice::<Writer>(json) {
                Ok(Writer { host }) => format!(
                    "scene.json: {error}; the snapshot was written by Engine {} with ABI {}: open it with that Engine, or capture it again",
                    host.version, host.abi_fingerprint
                ),
                Err(_) => format!("scene.json: {error}"),
            }
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneSnapshotProduct {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotHost {
    pub version: String,
    pub abi_fingerprint: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotState {
    pub elapsed_seconds: f64,
    pub world_revision: u64,
    pub step: u64,
    pub held: bool,
}

impl From<SceneSnapshotState> for SceneState {
    fn from(state: SceneSnapshotState) -> Self {
        Self {
            elapsed_seconds: state.elapsed_seconds,
            world_revision: state.world_revision,
            step: state.step,
            held: state.held,
            lead: None,
            // A snapshot is written settled: nothing it holds is pending.
            preparation_batch: 0,
        }
    }
}

impl From<SceneState> for SceneSnapshotState {
    fn from(state: SceneState) -> Self {
        Self {
            elapsed_seconds: state.elapsed_seconds,
            world_revision: state.world_revision,
            step: state.step,
            held: state.held,
        }
    }
}

/// The renderer options the product's manifest selected.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotOptions {
    pub default_world_lights: bool,
    pub default_viewmodel_lights: bool,
    pub shadows: bool,
    pub backdrop_shadows: bool,
    #[serde(deserialize_with = "written")]
    pub shadow_budget: Option<u32>,
    pub ambient_occlusion: SceneSnapshotAmbientOcclusion,
    pub clustered_lighting: bool,
    pub gpu_culling: bool,
    pub occlusion_culling: bool,
    pub samples: u32,
    /// The temporal upscale stage.
    pub temporal: bool,
    /// With `temporal`, DLSS draws the stage; otherwise TAAU does.
    pub dlss: bool,
    pub vsync: bool,
    pub render_scale: f32,
    pub volumetric_fog: render_model::VolumetricFogQuality,
    pub volumetric_clouds: render_model::VolumetricCloudsQuality,
    pub screen_reflections: render_model::ScreenReflectionsQuality,
    pub ray_traced_shadows: bool,
    pub global_illumination: render_model::GlobalIllumination,
    pub specular_antialiasing: bool,
    pub splat_card_level_bias: f32,
}

/// `RendererOptions::ambient_occlusion` as a snapshot keeps it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotAmbientOcclusion {
    pub path: SceneSnapshotAmbientOcclusionPath,
    pub strength: f32,
    pub radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SceneSnapshotAmbientOcclusionPath {
    Off,
    Compute,
    Raster,
    DistanceField,
    RayTraced,
}

impl From<SceneSnapshotAmbientOcclusion> for render_wgpu::AmbientOcclusion {
    fn from(options: SceneSnapshotAmbientOcclusion) -> Self {
        Self {
            path: match options.path {
                SceneSnapshotAmbientOcclusionPath::Off => render_wgpu::AmbientOcclusionPath::Off,
                SceneSnapshotAmbientOcclusionPath::Compute => {
                    render_wgpu::AmbientOcclusionPath::Compute
                }
                SceneSnapshotAmbientOcclusionPath::Raster => {
                    render_wgpu::AmbientOcclusionPath::Raster
                }
                SceneSnapshotAmbientOcclusionPath::DistanceField => {
                    render_wgpu::AmbientOcclusionPath::DistanceField
                }
                SceneSnapshotAmbientOcclusionPath::RayTraced => {
                    render_wgpu::AmbientOcclusionPath::RayTraced
                }
            },
            strength: options.strength,
            radius: options.radius,
        }
    }
}

impl From<render_wgpu::AmbientOcclusion> for SceneSnapshotAmbientOcclusion {
    fn from(options: render_wgpu::AmbientOcclusion) -> Self {
        Self {
            path: match options.path {
                render_wgpu::AmbientOcclusionPath::Off => SceneSnapshotAmbientOcclusionPath::Off,
                render_wgpu::AmbientOcclusionPath::Compute => {
                    SceneSnapshotAmbientOcclusionPath::Compute
                }
                render_wgpu::AmbientOcclusionPath::Raster => {
                    SceneSnapshotAmbientOcclusionPath::Raster
                }
                render_wgpu::AmbientOcclusionPath::DistanceField => {
                    SceneSnapshotAmbientOcclusionPath::DistanceField
                }
                render_wgpu::AmbientOcclusionPath::RayTraced => {
                    SceneSnapshotAmbientOcclusionPath::RayTraced
                }
            },
            strength: options.strength,
            radius: options.radius,
        }
    }
}

impl From<SceneSnapshotOptions> for render_wgpu::RendererOptions {
    fn from(options: SceneSnapshotOptions) -> Self {
        Self {
            default_world_lights: options.default_world_lights,
            default_viewmodel_lights: options.default_viewmodel_lights,
            shadows: options.shadows,
            backdrop_shadows: options.backdrop_shadows,
            shadow_budget: options.shadow_budget,
            ambient_occlusion: options.ambient_occlusion.into(),
            clustered_lighting: options.clustered_lighting,
            gpu_culling: options.gpu_culling,
            occlusion_culling: options.occlusion_culling,
            samples: options.samples,
            temporal: options.temporal,
            dlss: options.dlss,
            vsync: options.vsync,
            // An offline render has no window.
            window_mode: render_model::WindowMode::default(),
            render_scale: options.render_scale,
            volumetric_fog: options.volumetric_fog,
            volumetric_clouds: options.volumetric_clouds,
            screen_reflections: options.screen_reflections,
            ray_traced_shadows: options.ray_traced_shadows,
            global_illumination: options.global_illumination,
            specular_antialiasing: options.specular_antialiasing,
            splat_card_level_bias: options.splat_card_level_bias,
            // Skinned as the live frame is (`skin.rs`).
            cpu_skinning: false,
        }
    }
}

impl From<render_wgpu::RendererOptions> for SceneSnapshotOptions {
    fn from(options: render_wgpu::RendererOptions) -> Self {
        Self {
            default_world_lights: options.default_world_lights,
            default_viewmodel_lights: options.default_viewmodel_lights,
            shadows: options.shadows,
            backdrop_shadows: options.backdrop_shadows,
            shadow_budget: options.shadow_budget,
            ambient_occlusion: options.ambient_occlusion.into(),
            clustered_lighting: options.clustered_lighting,
            gpu_culling: options.gpu_culling,
            occlusion_culling: options.occlusion_culling,
            samples: options.samples,
            temporal: options.temporal,
            dlss: options.dlss,
            vsync: options.vsync,
            render_scale: options.render_scale,
            volumetric_fog: options.volumetric_fog,
            volumetric_clouds: options.volumetric_clouds,
            screen_reflections: options.screen_reflections,
            ray_traced_shadows: options.ray_traced_shadows,
            global_illumination: options.global_illumination,
            specular_antialiasing: options.specular_antialiasing,
            splat_card_level_bias: options.splat_card_level_bias,
        }
    }
}

/// One baseline change, in the order a rebaseline applies it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SceneSnapshotChange {
    Frame(RenderFrameDiff),
    Presentation(PresentationFrameDiff),
    ViewComposition(RendererViewComposition),
}

impl SceneSnapshotChange {
    pub fn scene_change(&self) -> SceneChange {
        match self.clone() {
            Self::Frame(frame) => SceneChange::Frame(frame),
            Self::Presentation(frame) => SceneChange::Presentation(frame),
            Self::ViewComposition(composition) => SceneChange::ViewComposition(composition),
        }
    }
}

/// Where the entities are that a snapshot's labels and emitters follow, as
/// the Engine's own world places them live.
pub fn followed_entity_positions(
    changes: &[SceneSnapshotChange],
) -> Result<std::collections::HashMap<u64, [f32; 3]>, String> {
    let mut world = render_presentation::PresentationWorld::default();
    let mut followed = Vec::new();
    for change in changes {
        match change {
            SceneSnapshotChange::Frame(frame) => {
                world
                    .apply(frame.clone())
                    .map_err(|error| format!("world frame: {error:?}"))?;
            }
            SceneSnapshotChange::Presentation(frame) => followed.extend(frame.followed_entities()),
            SceneSnapshotChange::ViewComposition(_) => {}
        }
    }
    Ok(world.entity_world_positions(followed))
}
