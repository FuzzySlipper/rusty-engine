//! The part of a staged Product's manifest (`product.json`) every host
//! reads the same way: what its runtime is configured from (`content.root`,
//! `lifecycle` and `input`) and the `renderer` block, which a renderer's
//! initial settings and default light rigs come from wherever it runs.

use csharp_engine_abi::NativeInputCursorMode;
use render_model::{AmbientOcclusionMode, AmbientOcclusionSettings, RendererSettingsDescriptor};
use runtime_input::{DirectInputIntentDescriptor, RuntimeInputMapping};
use runtime_lifecycle::{RuntimeInstanceId, RuntimeLifecycleConfig};
use serde::Deserialize;

use crate::CsharpProductRuntimeConfig;

mod input;
pub use input::{parse_direct_intent, parse_physical_mapping};

pub const PRODUCT_MANIFEST_NAME: &str = "product.json";

/// A manifest field that cannot be used, named as hosts report it.
pub fn field_error(field: &str, detail: impl std::fmt::Display) -> String {
    format!("{PRODUCT_MANIFEST_NAME}:{field}: {detail}")
}

/// The manifest as every host reads it. A host with fields of its own (the
/// desktop's loaders, UI, server and sound) reads those beside this.
#[derive(Debug, Deserialize)]
pub struct RuntimeManifest {
    pub content: ManifestContent,
    pub lifecycle: ManifestLifecycle,
    pub input: ManifestInput,
    #[serde(default)]
    pub renderer: ManifestRenderer,
}
impl RuntimeManifest {
    /// Reads a manifest's bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes)
            .map_err(|error| field_error("manifest", format!("invalid JSON: {error}")))
    }
}
#[derive(Debug, Deserialize)]
pub struct ManifestContent {
    /// The content root, relative to the manifest.
    pub root: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestLifecycle {
    fixed_step: ManifestFixedStep,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFixedStep {
    hz: u32,
    max_catch_up_steps: u32,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestInput {
    #[serde(default)]
    cursor_mode: Option<String>,
    #[serde(default)]
    intents: Vec<ManifestIntent>,
    #[serde(default)]
    mappings: Vec<ManifestMapping>,
}
#[derive(Debug, Deserialize)]
struct ManifestIntent {
    id: String,
    value: String,
}
#[derive(Debug, Deserialize)]
struct ManifestMapping {
    id: String,
    intent: String,
    trigger: String,
}
#[derive(Debug, Default, Clone, Copy)]
pub enum ProductInputCursorMode {
    #[default]
    PointerLock,
    Unlocked,
    Confined,
}
impl ProductInputCursorMode {
    fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None | Some("pointer-lock") => Ok(Self::PointerLock),
            Some("unlocked") => Ok(Self::Unlocked),
            Some("confined") => Ok(Self::Confined),
            Some(_) => Err(field_error(
                "input.cursorMode",
                "must be pointer-lock, unlocked or confined",
            )),
        }
    }

    pub fn native(self) -> NativeInputCursorMode {
        match self {
            Self::PointerLock => NativeInputCursorMode::PointerLock,
            Self::Unlocked => NativeInputCursorMode::Unlocked,
            Self::Confined => NativeInputCursorMode::Confined,
        }
    }
}
/// The runtime a manifest configures: its fixed step and its input.
#[derive(Debug, Clone)]
pub struct ProductRuntimeSettings {
    pub lifecycle: RuntimeLifecycleConfig,
    pub direct_intents: Vec<DirectInputIntentDescriptor>,
    pub physical_mappings: Vec<RuntimeInputMapping>,
    pub cursor_mode: ProductInputCursorMode,
}
impl ProductRuntimeSettings {
    pub fn from_manifest(
        lifecycle: &ManifestLifecycle,
        input: &ManifestInput,
    ) -> Result<Self, String> {
        let lifecycle = RuntimeLifecycleConfig::new(
            lifecycle.fixed_step.hz,
            lifecycle.fixed_step.max_catch_up_steps,
        )
        .map_err(|error| field_error("lifecycle.fixedStep", error.to_string()))?;
        let direct_intents = input
            .intents
            .iter()
            .map(|intent| {
                parse_direct_intent(&format!("{}={}", intent.id, intent.value))
                    .map_err(|error| field_error("input.intents", error))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let physical_mappings = input
            .mappings
            .iter()
            .map(|mapping| {
                parse_physical_mapping(&format!(
                    "{}={}:{}",
                    mapping.id, mapping.intent, mapping.trigger
                ))
                .map_err(|error| field_error("input.mappings", error))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            lifecycle,
            direct_intents,
            physical_mappings,
            cursor_mode: ProductInputCursorMode::parse(input.cursor_mode.as_deref())?,
        })
    }

    /// The configuration of a runtime created from the manifest, which a
    /// host adds its own roots and outputs to.
    pub fn config(&self, runtime_instance_id: RuntimeInstanceId) -> CsharpProductRuntimeConfig {
        CsharpProductRuntimeConfig::new(
            runtime_instance_id,
            self.lifecycle,
            self.direct_intents.clone(),
        )
        .with_physical_mappings(self.physical_mappings.clone())
        .with_input_cursor_mode(self.cursor_mode.native())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestRenderer {
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub window_ui: Option<String>,
    /// `windowed`, `maximized` or `fullscreen`; absent is maximized.
    #[serde(default)]
    pub window_mode: Option<String>,
    /// `WIDTHxHEIGHT`; absent follows the monitor.
    #[serde(default)]
    pub window_size: Option<String>,
    #[serde(default)]
    pub presentation_aspect: Option<ManifestPresentationAspect>,
    #[serde(default)]
    pub lighting: ManifestRendererLighting,
    #[serde(default)]
    pub gpu_culling: Option<String>,
    #[serde(default)]
    pub occlusion_culling: Option<String>,
    #[serde(default)]
    pub antialiasing: Option<String>,
    #[serde(default)]
    pub vsync: Option<String>,
    #[serde(default)]
    pub render_scale: Option<f32>,
    /// Drawn clamped to −2 to 1; absent is −0.5.
    #[serde(default)]
    pub splat_card_level_bias: Option<f32>,
}
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct ManifestPresentationAspect {
    pub minimum: f64,
    pub maximum: f64,
}
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestRendererLighting {
    #[serde(default)]
    pub shadows: Option<String>,
    /// `enabled` or `disabled`; absent is enabled.
    #[serde(default)]
    pub backdrop_shadows: Option<String>,
    /// Shadow layers at once; 0 or absent for no limit.
    #[serde(default)]
    pub shadow_budget: Option<u32>,
    #[serde(default)]
    pub ambient_occlusion: Option<ManifestAmbientOcclusion>,
    #[serde(default)]
    pub clustered_lighting: Option<String>,
    /// `off`, `low` or `high`; absent is off.
    #[serde(default)]
    pub volumetric_fog: Option<String>,
    /// `off`, `low` or `high`; absent is off.
    #[serde(default)]
    pub volumetric_clouds: Option<String>,
    /// `off`, `low` or `high`; absent is off.
    #[serde(default)]
    pub screen_reflections: Option<String>,
    /// `enabled` or `disabled`; absent is disabled.
    #[serde(default)]
    pub ray_traced_shadows: Option<String>,
    pub global_illumination: Option<String>,
    /// `enabled` or `disabled`; absent is enabled.
    #[serde(default)]
    pub specular_antialiasing: Option<String>,
    #[serde(default)]
    pub default_lights: ManifestDefaultLights,
}
#[derive(Debug, Deserialize)]
pub struct ManifestAmbientOcclusion {
    pub mode: String,
    #[serde(default = "full_strength")]
    pub strength: f32,
    #[serde(default = "default_radius")]
    pub radius: f32,
}
fn full_strength() -> f32 {
    AmbientOcclusionSettings::DEFAULT.strength
}
fn default_radius() -> f32 {
    AmbientOcclusionSettings::DEFAULT.radius
}
#[derive(Debug, Deserialize)]
pub struct ManifestDefaultLights {
    #[serde(default = "neutral_lights")]
    pub world: String,
    #[serde(default = "neutral_lights")]
    pub viewmodel: String,
}
impl Default for ManifestDefaultLights {
    fn default() -> Self {
        Self {
            world: neutral_lights(),
            viewmodel: neutral_lights(),
        }
    }
}
fn neutral_lights() -> String {
    "neutral".to_owned()
}
#[derive(Debug, Clone, Copy)]
pub enum ProductDefaultLights {
    Neutral,
    Disabled,
}
impl ProductDefaultLights {
    pub fn parse(value: String, field: &str) -> Result<Self, String> {
        match value.as_str() {
            "neutral" => Ok(Self::Neutral),
            "disabled" => Ok(Self::Disabled),
            _ => Err(field_error(field, "must be neutral or disabled")),
        }
    }
}
/// The manifest's renderer settings and default light rigs.
#[derive(Debug)]
pub struct ProductRendererSettings {
    pub settings: RendererSettingsDescriptor,
    pub world: ProductDefaultLights,
    pub viewmodel: ProductDefaultLights,
}
impl ProductRendererSettings {
    /// Whether the world and viewmodel default rigs are on.
    pub fn enabled(&self) -> (bool, bool) {
        (
            matches!(self.world, ProductDefaultLights::Neutral),
            matches!(self.viewmodel, ProductDefaultLights::Neutral),
        )
    }

    pub fn from_manifest(value: ManifestRenderer) -> Result<Self, String> {
        let switch = |value: Option<&str>, field: &str| match value {
            None | Some("disabled") => Ok(false),
            Some("enabled") => Ok(true),
            Some(_) => Err(field_error(field, "must be enabled or disabled")),
        };
        let shadows = switch(
            value.lighting.shadows.as_deref(),
            "renderer.lighting.shadows",
        )?;
        let backdrop_shadows = match value.lighting.backdrop_shadows.as_deref() {
            None | Some("enabled") => true,
            Some("disabled") => false,
            Some(_) => {
                return Err(field_error(
                    "renderer.lighting.backdropShadows",
                    "must be enabled or disabled",
                ))
            }
        };
        let ambient_occlusion = match value.lighting.ambient_occlusion {
            None => AmbientOcclusionSettings::DEFAULT,
            Some(ambient_occlusion) => {
                let mode = match ambient_occlusion.mode.as_str() {
                    "disabled" => AmbientOcclusionMode::Disabled,
                    "enabled" => AmbientOcclusionMode::ScreenSpace,
                    "distanceField" => AmbientOcclusionMode::DistanceField,
                    "rayTraced" => AmbientOcclusionMode::RayTraced,
                    _ => {
                        return Err(field_error(
                            "renderer.lighting.ambientOcclusion.mode",
                            "must be enabled, distanceField, rayTraced or disabled",
                        ))
                    }
                };
                if !ambient_occlusion.strength.is_finite() || ambient_occlusion.strength < 0.0 {
                    return Err(field_error(
                        "renderer.lighting.ambientOcclusion.strength",
                        "must be a finite non-negative number",
                    ));
                }
                if !ambient_occlusion.radius.is_finite() || ambient_occlusion.radius <= 0.0 {
                    return Err(field_error(
                        "renderer.lighting.ambientOcclusion.radius",
                        "must be a finite positive number of world units",
                    ));
                }
                AmbientOcclusionSettings {
                    mode,
                    strength: ambient_occlusion.strength,
                    radius: ambient_occlusion.radius,
                }
            }
        };
        let antialiasing = match value.antialiasing.as_deref() {
            None => render_model::Antialiasing::Msaa4,
            Some(name) => render_model::Antialiasing::from_name(name).ok_or_else(|| {
                field_error(
                    "renderer.antialiasing",
                    "must be off, 2x, 4x, temporal or dlss",
                )
            })?,
        };
        let vsync = match value.vsync.as_deref() {
            None | Some("enabled") => true,
            Some("disabled") => false,
            Some(_) => return Err(field_error("renderer.vsync", "must be enabled or disabled")),
        };
        let window_mode = match value.window_mode.as_deref() {
            None => render_model::WindowMode::Maximized,
            Some(name) => render_model::WindowMode::from_name(name).ok_or_else(|| {
                field_error(
                    "renderer.windowMode",
                    "must be windowed, maximized or fullscreen",
                )
            })?,
        };
        let volumetric_fog = match value.lighting.volumetric_fog.as_deref() {
            None | Some("off") => render_model::VolumetricFogQuality::Off,
            Some("low") => render_model::VolumetricFogQuality::Low,
            Some("high") => render_model::VolumetricFogQuality::High,
            Some(_) => {
                return Err(field_error(
                    "renderer.lighting.volumetricFog",
                    "must be off, low or high",
                ))
            }
        };
        let volumetric_clouds = match value.lighting.volumetric_clouds.as_deref() {
            None | Some("off") => render_model::VolumetricCloudsQuality::Off,
            Some("low") => render_model::VolumetricCloudsQuality::Low,
            Some("high") => render_model::VolumetricCloudsQuality::High,
            Some(_) => {
                return Err(field_error(
                    "renderer.lighting.volumetricClouds",
                    "must be off, low or high",
                ))
            }
        };
        let screen_reflections = match value.lighting.screen_reflections.as_deref() {
            Some("off") => render_model::ScreenReflectionsQuality::Off,
            None | Some("low") => render_model::ScreenReflectionsQuality::Low,
            Some("high") => render_model::ScreenReflectionsQuality::High,
            Some(_) => {
                return Err(field_error(
                    "renderer.lighting.screenReflections",
                    "must be off, low or high",
                ))
            }
        };
        let global_illumination = match value.lighting.global_illumination.as_deref() {
            None | Some("off") => render_model::GlobalIllumination::Off,
            Some("rayTraced") => render_model::GlobalIllumination::RayTraced,
            Some(_) => {
                return Err(field_error(
                    "renderer.lighting.globalIllumination",
                    "must be off or rayTraced",
                ))
            }
        };
        let render_scale = value.render_scale.unwrap_or(1.0);
        if !render_scale.is_finite()
            || !(RendererSettingsDescriptor::MIN_RENDER_SCALE..=1.0).contains(&render_scale)
        {
            return Err(field_error(
                "renderer.renderScale",
                "must be a number from 0.33 to 1",
            ));
        }
        Ok(Self {
            settings: RendererSettingsDescriptor {
                shadows,
                backdrop_shadows,
                shadow_budget: value.lighting.shadow_budget.filter(|&budget| budget > 0),
                ambient_occlusion,
                antialiasing,
                render_scale,
                vsync,
                window_mode,
                clustered_lighting: match value.lighting.clustered_lighting.as_deref() {
                    None | Some("enabled") => true,
                    Some("disabled") => false,
                    Some(_) => {
                        return Err(field_error(
                            "renderer.lighting.clusteredLighting",
                            "must be enabled or disabled",
                        ))
                    }
                },
                gpu_culling: switch(value.gpu_culling.as_deref(), "renderer.gpuCulling")?,
                occlusion_culling: switch(
                    value.occlusion_culling.as_deref(),
                    "renderer.occlusionCulling",
                )?,
                volumetric_fog,
                volumetric_clouds,
                screen_reflections,
                global_illumination,
                ray_traced_shadows: switch(
                    value.lighting.ray_traced_shadows.as_deref(),
                    "renderer.lighting.rayTracedShadows",
                )?,
                specular_antialiasing: match value.lighting.specular_antialiasing.as_deref() {
                    None | Some("enabled") => true,
                    Some("disabled") => false,
                    Some(_) => {
                        return Err(field_error(
                            "renderer.lighting.specularAntialiasing",
                            "must be enabled or disabled",
                        ))
                    }
                },
                splat_card_level_bias: value
                    .splat_card_level_bias
                    .unwrap_or(RendererSettingsDescriptor::DEFAULT.splat_card_level_bias),
            },
            world: ProductDefaultLights::parse(
                value.lighting.default_lights.world,
                "renderer.lighting.defaultLights.world",
            )?,
            viewmodel: ProductDefaultLights::parse(
                value.lighting.default_lights.viewmodel,
                "renderer.lighting.defaultLights.viewmodel",
            )?,
        })
    }
}
