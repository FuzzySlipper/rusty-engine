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
mod puppet;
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
pub use puppet::*;
pub use scatter::*;
pub use settings_options::*;
pub use sprite_batch::*;
pub use stars::*;
pub use texture_period::*;
pub use voxel_object::*;

mod irradiance;
pub use irradiance::*;
