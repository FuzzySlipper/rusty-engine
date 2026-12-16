//! A scene snapshot read from its bytes.
//!
//! The file is a Product container written raw (`product-container`,
//! `scene_snapshot.rs`): a 32-byte header naming the JSON inventory, and
//! each entry's bytes at its offset. `product-container` maps files and
//! links zstd, which a browser module has neither of, so this reads the
//! same layout from memory. What `scene.json` and `changes.json` hold is
//! the desktop host's own source, compiled here.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use render_wgpu::{FogField, ResourceSource, SceneChange};
use serde::Deserialize;

#[path = "../../../rust/crates/csharp-product-runtime/src/scene_snapshot/format.rs"]
mod format;
pub use format::*;

const HEADER_BYTES: usize = 32;
const RESOURCES: &str = "resources/";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inventory {
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    path: String,
    byte_length: u64,
    offset: u64,
}

/// An open snapshot: its metadata and baseline, and where each entry lies
/// in the file's bytes.
pub struct Snapshot {
    bytes: Arc<[u8]>,
    entries: HashMap<String, Range<usize>>,
    pub metadata: SceneSnapshotMetadata,
    pub changes: Vec<SceneSnapshotChange>,
}

impl Snapshot {
    pub fn open(bytes: Vec<u8>) -> Result<Self, String> {
        let field = |index: usize| {
            bytes
                .get(8 + index * 8..16 + index * 8)
                .map(|field| u64::from_le_bytes(field.try_into().expect("eight bytes")) as usize)
                .ok_or("the snapshot is shorter than its header")
        };
        let (offset, length) = (field(0)?, field(1)?);
        let inventory = bytes
            .get(offset.max(HEADER_BYTES)..offset.saturating_add(length))
            .ok_or("the snapshot's inventory lies outside the file")?;
        let inventory: Inventory =
            serde_json::from_slice(inventory).map_err(|error| format!("inventory: {error}"))?;
        let entries: HashMap<String, Range<usize>> = inventory
            .entries
            .into_iter()
            .map(|entry| {
                let start = entry.offset as usize;
                (entry.path, start..start + entry.byte_length as usize)
            })
            .collect();
        let json = |name: &str| {
            entries
                .get(name)
                .and_then(|range| bytes.get(range.clone()))
                .ok_or_else(|| format!("the snapshot has no {name}"))
        };
        let metadata = serde_json::from_slice(json("scene.json")?)
            .map_err(|error| format!("scene.json: {error}"))?;
        let changes = serde_json::from_slice(json("changes.json")?)
            .map_err(|error| format!("changes.json: {error}"))?;
        Ok(Self {
            bytes: bytes.into(),
            entries,
            metadata,
            changes,
        })
    }

    pub fn scene_changes(&self) -> Vec<SceneChange> {
        self.changes
            .iter()
            .map(SceneSnapshotChange::scene_change)
            .collect()
    }

    /// The fog regions' cells the live renderer had evolved; empty in a
    /// snapshot without.
    pub fn fog_field(&self) -> FogField {
        self.entry("fog-field.bin")
            .and_then(FogField::from_bytes)
            .unwrap_or_default()
    }

    pub fn resource_count(&self) -> usize {
        self.entries
            .keys()
            .filter(|path| path.starts_with(RESOURCES))
            .count()
    }

    pub fn byte_length(&self) -> usize {
        self.bytes.len()
    }

    fn entry(&self, path: &str) -> Option<&[u8]> {
        self.bytes.get(self.entries.get(path)?.clone())
    }
}

/// The snapshot's resources, shared with the renderer taking up its
/// baseline.
pub struct Resources(pub Arc<Snapshot>);

impl ResourceSource for Resources {
    fn bytes(&self, identity: &str) -> Option<Cow<'_, [u8]>> {
        self.0
            .entry(&format!("{RESOURCES}{identity}"))
            .map(Cow::Borrowed)
    }
}
