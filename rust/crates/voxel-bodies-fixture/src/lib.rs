//! The voxel bodies scene, once, as plain data: what every track cuts, drops
//! and draws, so a crate runs its part without copying the scene.
//!
//! Coordinates are right-handed and Y-up. A cell with integer index `i` spans
//! `[i, i + 1)` in cell units and its centre is `i + 0.5`; multiply by
//! [`VOXEL_SIZE`] for metres. Grids are dense and X-fastest
//! (`x + dims.x * (y + dims.y * z)`), one byte a cell, zero for air.
//!
//! The cuts and splits in [`Grid`] are the plain reference answers a track
//! compares its own with, not an implementation to call.

pub mod controls;
pub mod corridor;
mod grid;
pub mod material;
pub mod paint;
mod pose;
pub mod replay;
mod rng;
pub mod shots;
pub mod smooth;
pub mod staging;
pub mod stress;

pub use controls::Impulse;
pub use grid::{CellBox, Grid, Piece, Sphere};
pub use pose::Pose;
pub use rng::Rng;

/// Metres along one cell's edge.
pub const VOXEL_SIZE: f64 = 0.125;
/// Simulation steps a second.
pub const STEPS_PER_SECOND: u32 = 60;
