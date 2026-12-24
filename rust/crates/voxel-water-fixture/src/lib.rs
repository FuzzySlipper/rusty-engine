//! What `flow-water` is held against: places of 12.5 cm voxels with a story,
//! a runner that plays them, and a particle solver that plays them on the
//! voxels themselves.

#![forbid(unsafe_code)]

pub mod flip;
mod run;
pub mod scenes;

pub use run::{Cost, Run, TICK};

/// Metres along a voxel, and voxels along a cell unless a run says otherwise.
pub const VOXEL: f32 = 0.125;
pub const SIDE: usize = 8;
