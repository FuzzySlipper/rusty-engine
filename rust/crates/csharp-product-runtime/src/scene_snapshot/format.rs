//! What a scene snapshot's `scene.json` holds beside `call.json`, the
//! committed world as the renderer takes it (`render_presentation::SceneCall`).
//! The file reads nothing but renderer crates, so the web workspace's renderer
//! module compiles this same source to draw a snapshot in a browser
//! (`web/renderer`).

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

/// Where a snapshot came from and what its renderer was set to.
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
        serde_json::from_slice(json).map_err(|error| match serde_json::from_slice::<Writer>(json) {
            Ok(Writer { host }) => host.unreadable("scene.json", &error),
            Err(_) => format!("scene.json: {error}"),
        })
    }

    /// Reads `call.json`, as [`Self::read`] reads `scene.json`.
    pub fn read_call(&self, json: &[u8]) -> Result<render_presentation::SceneCall, String> {
        serde_json::from_slice(json).map_err(|error| self.host.unreadable("call.json", &error))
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

impl SceneSnapshotHost {
    fn unreadable(&self, file: &str, error: &serde_json::Error) -> String {
        format!(
            "{file}: {error}; the snapshot was written by Engine {} with ABI {}: open it with that Engine, or capture it again",
            self.version, self.abi_fingerprint
        )
    }
}

/// What the live renderer was made with: the default light rigs and the
/// renderer settings the product's manifest selected.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSnapshotOptions {
    pub default_world_lights: bool,
    pub default_viewmodel_lights: bool,
    pub settings: render_model::RendererSettingsDescriptor,
}

impl From<SceneSnapshotOptions> for render_wgpu::RendererOptions {
    fn from(options: SceneSnapshotOptions) -> Self {
        Self {
            default_world_lights: options.default_world_lights,
            default_viewmodel_lights: options.default_viewmodel_lights,
            settings: options.settings,
            ..Self::default()
        }
    }
}

impl From<render_wgpu::RendererOptions> for SceneSnapshotOptions {
    fn from(options: render_wgpu::RendererOptions) -> Self {
        Self {
            default_world_lights: options.default_world_lights,
            default_viewmodel_lights: options.default_viewmodel_lights,
            settings: options.settings,
        }
    }
}
