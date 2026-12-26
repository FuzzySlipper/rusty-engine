//! Renderer-neutral retained scene vocabulary.
//!
//! This crate is the stable border between canonical retained data/projection
//! and renderer hosts. It owns no renderer objects, filesystem access, catalog,
//! runtime session, or replay behavior.

#![forbid(unsafe_code)]

mod assets;
mod audio_resource;
mod core;
mod environment;
mod foliage_mesh;
mod ground_marks;
mod lighting;
mod mesh;
mod mesh_partition;
mod mesh_resource;
mod ocean;
mod overlay;
pub mod packed;
mod parts_rig;
mod playback;
mod pose;
mod scatter;
mod settings;
mod settings_options;
mod settings_readout;
mod smoke;
mod sprite_batch;
mod stars;
mod static_mesh_file;
mod texture_period;
mod voxel_volume;
mod water_body;
mod weather_map;

pub use assets::*;
pub use audio_resource::*;
pub use core::*;
pub use environment::*;
pub use foliage_mesh::*;
pub use ground_marks::*;
pub use lighting::*;
pub use mesh::*;
pub use mesh_partition::*;
pub use mesh_resource::*;
pub use ocean::*;
pub use overlay::*;
pub use parts_rig::*;
pub use playback::*;
pub use pose::*;
pub use scatter::*;
pub use settings::*;
pub use settings_options::*;
pub use settings_readout::*;
pub use smoke::*;
pub use sprite_batch::*;
pub use stars::*;
pub use static_mesh_file::*;
pub use texture_period::*;
pub use voxel_volume::*;
pub use water_body::*;
pub use weather_map::*;

mod irradiance;
pub use irradiance::*;

/// The part of a resource's `identity` that names it: a staged file's
/// SHA-256 hex without its `sha256:` prefix, or any other name as written.
///
/// An `identity` is an opaque name. A file read from a bundle or container
/// keeps the `sha256:<hex>` its inventory states; a resource the Engine makes
/// at runtime has a unique name. The host never parses it or compares it with
/// the bytes: readers compare it, or derive a resource name from it here.
pub fn content_name(identity: &str) -> &str {
    identity.strip_prefix("sha256:").unwrap_or(identity)
}
