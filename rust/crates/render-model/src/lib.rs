//! Renderer-neutral retained scene vocabulary.
//!
//! This crate is the stable border between canonical retained data/projection
//! and renderer hosts. It owns no renderer objects, filesystem access, catalog,
//! runtime session, or replay behavior.

#![forbid(unsafe_code)]

mod assets;
mod audio_resource;
mod core;
mod lighting;
mod mesh;
mod mesh_partition;
mod mesh_resource;
mod overlay;
mod parts_rig;
mod playback;
mod pose;
mod scatter;
mod settings_options;
mod sprite_batch;
mod stars;
mod texture_period;
mod voxel_object;

pub use assets::*;
pub use audio_resource::*;
pub use core::*;
pub use lighting::*;
pub use mesh::*;
pub use mesh_partition::*;
pub use mesh_resource::*;
pub use overlay::*;
pub use parts_rig::*;
pub use playback::*;
pub use pose::*;
pub use scatter::*;
pub use settings_options::*;
pub use sprite_batch::*;
pub use stars::*;
pub use texture_period::*;
pub use voxel_object::*;

mod irradiance;
pub use irradiance::*;

/// The part of a resource's `content_hash` that names it: a staged file's
/// SHA-256 hex without its `sha256:` prefix, or any other name as written.
///
/// A `content_hash` is an opaque name. A file read from a bundle or container
/// keeps the `sha256:<hex>` its inventory states; a resource the Engine makes
/// at runtime has a unique name. The host never parses it or compares it with
/// the bytes: readers compare it, or derive a resource name from it here.
pub fn content_name(content_hash: &str) -> &str {
    content_hash.strip_prefix("sha256:").unwrap_or(content_hash)
}
