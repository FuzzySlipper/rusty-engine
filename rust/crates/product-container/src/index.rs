//! The staged loose-content inventory: every content file a stage wrote,
//! bundle members included, with the length, write time and SHA-256 staging
//! recorded for it. The running product takes these digests as written and
//! hashes no body; staging reuses a digest whose length and write time are
//! unchanged.

use serde::Deserialize;

use crate::{join, Error, ProductSource};

/// The inventory's file name in a staged content root. The SDK reserves it,
/// as it does the bundle inventory, and a container does not store it.
pub const CONTENT_INDEX: &str = ".rusty-content.json";

/// One staged loose file.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedFile {
    /// Content-root-relative, with `/` on every OS.
    pub path: String,
    pub byte_length: u64,
    /// Lowercase hex, as staging wrote it.
    pub sha256: String,
}

/// The loose content a stage listed.
#[derive(Debug, Clone, Deserialize)]
pub struct ContentIndex {
    pub files: Vec<IndexedFile>,
}

impl ContentIndex {
    /// The inventory of the loose content under `root` in `source`, read as
    /// written, or `None` when the content root holds none (it was not
    /// staged).
    pub fn read(source: &ProductSource, root: &str) -> Result<Option<Self>, Error> {
        let path = join(root, CONTENT_INDEX);
        if !source.is_file(&path) {
            return Ok(None);
        }
        let bytes = source.read(&path)?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| Error::Corrupt {
                path: path.into(),
                detail: error.to_string(),
            })
    }
}
