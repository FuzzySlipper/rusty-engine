//! What a scene snapshot's `scene.json` and `changes.json` hold, as serde of
//! the renderer's own types. The file reads nothing but renderer crates, so
//! the web workspace's renderer module compiles this same source to draw a
//! snapshot in a browser (`web/renderer`).

use render_host_contracts::RendererViewComposition;
use render_model::RenderFrameDiff;
use render_presentation::PresentationFrameDiff;
use render_wgpu::{SceneChange, SceneState};
use serde::{Deserialize, Serialize};

/// Where a snapshot came from and the state its baseline reaches.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotMetadata {
    pub product: Option<SceneSnapshotProduct>,
    pub host: SceneSnapshotHost,
    /// The adapter the live renderer drew with, when there was one.
    pub adapter: Option<String>,
    pub written_at_unix_ms: u64,
    pub state: SceneSnapshotState,
    pub options: SceneSnapshotOptions,
    /// The player's video-option choices, over the options and any product
    /// request; snapshots written before video options had none.
    #[serde(
        default,
        skip_serializing_if = "render_model::RendererSettingsOverrides::is_empty"
    )]
    pub player_settings: render_model::RendererSettingsOverrides,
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
    /// Snapshots written before backdrop shadows draw the backdrop without
    /// them.
    #[serde(default)]
    pub backdrop_shadows: bool,
    #[serde(default)]
    pub shadow_budget: Option<u32>,
    /// Snapshots written before ambient occlusion existed draw without it.
    #[serde(default)]
    pub ambient_occlusion: SceneSnapshotAmbientOcclusion,
    /// Snapshots written before clustered lighting existed loop over lights.
    #[serde(default)]
    pub clustered_lighting: bool,
    /// Snapshots written before GPU culling existed cull on the CPU.
    #[serde(default)]
    pub gpu_culling: bool,
    /// Snapshots written before occlusion culling existed draw every
    /// selected copy.
    #[serde(default)]
    pub occlusion_culling: bool,
    /// Snapshots written before the sample count was a setting drew with 4.
    #[serde(default = "default_samples")]
    pub samples: u32,
    /// The temporal upscale stage; snapshots written before it draw
    /// without it.
    #[serde(default)]
    pub temporal: bool,
    /// With `temporal`, DLSS draws the stage; snapshots written before it
    /// draw TAAU.
    #[serde(default)]
    pub dlss: bool,
    /// Snapshots written before vsync was a setting waited for the display.
    #[serde(default = "default_vsync")]
    pub vsync: bool,
    /// Snapshots written before the render scale was a setting drew at 1.
    #[serde(default = "default_render_scale")]
    pub render_scale: f32,
    /// Snapshots written before volumetric fog draw without it.
    #[serde(default)]
    pub volumetric_fog: render_model::VolumetricFogQuality,
    /// Snapshots written before volumetric clouds draw the flat layer.
    #[serde(default)]
    pub volumetric_clouds: render_model::VolumetricCloudsQuality,
    /// Snapshots written before screen reflections draw without them.
    #[serde(default = "reflections_off")]
    pub screen_reflections: render_model::ScreenReflectionsQuality,
    /// Snapshots written before ray-traced shadows draw the cascades.
    #[serde(default)]
    pub ray_traced_shadows: bool,
    /// Snapshots written before global illumination draw the probes.
    #[serde(default)]
    pub global_illumination: render_model::GlobalIllumination,
    /// Snapshots written before specular antialiasing draw without it.
    #[serde(default)]
    pub specular_antialiasing: bool,
    /// Snapshots written before it read their cards at the setting's default.
    #[serde(default = "default_splat_card_level_bias")]
    pub splat_card_level_bias: f32,
}

fn reflections_off() -> render_model::ScreenReflectionsQuality {
    render_model::ScreenReflectionsQuality::Off
}

fn default_splat_card_level_bias() -> f32 {
    render_model::RendererSettingsDescriptor::DEFAULT.splat_card_level_bias
}

fn default_render_scale() -> f32 {
    render_model::RendererSettingsDescriptor::DEFAULT.render_scale
}

fn default_samples() -> u32 {
    render_model::RendererSettingsDescriptor::DEFAULT
        .antialiasing
        .samples()
}

fn default_vsync() -> bool {
    render_model::RendererSettingsDescriptor::DEFAULT.vsync
}

fn default_radius() -> f32 {
    render_model::AmbientOcclusionSettings::DEFAULT.radius
}

/// `RendererOptions::ambient_occlusion` as a snapshot keeps it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotAmbientOcclusion {
    pub path: SceneSnapshotAmbientOcclusionPath,
    pub strength: f32,
    /// Snapshots written before the radius was a setting drew with 0.75 m.
    #[serde(default = "default_radius")]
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

impl Default for SceneSnapshotAmbientOcclusion {
    fn default() -> Self {
        render_wgpu::AmbientOcclusion::default().into()
    }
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
