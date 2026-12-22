//! The part of a staged Product's manifest (`product.json`) every host
//! reads the same way: what its runtime is configured from (`content.root`,
//! `lifecycle` and `input`) and the `renderer` block, which a renderer's
//! initial settings and default light rigs come from wherever it runs.

use std::collections::BTreeMap;

use csharp_engine_abi::NativeInputCursorMode;
use render_model::{RendererSettingsDescriptor, RendererSettingsOverrides};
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
    /// `WIDTHxHEIGHT`; absent follows the monitor.
    #[serde(default)]
    pub window_size: Option<String>,
    /// The renderer settings the product's project sets, each the text of
    /// its MSBuild property (`RendererSettingsOverrides::from_properties`);
    /// one that is absent has the Engine's default.
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    #[serde(default)]
    pub default_lights: ManifestDefaultLights,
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
        Ok(Self {
            settings: RendererSettingsOverrides::from_properties(&value.settings)
                .map_err(|error| field_error("renderer.settings", error))?
                .apply(RendererSettingsDescriptor::DEFAULT),
            world: ProductDefaultLights::parse(
                value.default_lights.world,
                "renderer.defaultLights.world",
            )?,
            viewmodel: ProductDefaultLights::parse(
                value.default_lights.viewmodel,
                "renderer.defaultLights.viewmodel",
            )?,
        })
    }
}
