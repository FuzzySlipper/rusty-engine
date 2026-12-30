//! What a coarse cell of a voxel space knows about the fine voxels in it.
//!
//! A coarse simulation (water, smoke, heat) moves its amounts between cells
//! of a metre or half a metre. A solid fraction per cell cannot tell a wall
//! one voxel thick from the same voxels in a heap. This crate reads, from the
//! fine voxels ([`Voxels`]), the facts that can ([`Pockets`]):
//!
//! - a cell's **pockets**: its air, connected by whole voxel faces inside the
//!   cell, each with its volume, by layer from the floor up. Water fills that
//!   table from the bottom, smoke under a ceiling from the top. Air that
//!   narrows inside the cell is parted there, or a small hole in a wall that
//!   stands inside a cell would make one pocket of the two rooms beside it;
//! - the **openings** between pockets, across a cell's faces and where one was
//!   parted, by layer for an upright one: area, sill and lintel in one;
//! - its **parts**: solid of one material, connected inside the cell, and the
//!   **contacts** of parts with pockets and with each other, which is what
//!   heat crosses.
//!
//! [`Sky`] reads from those what lies open to the sky, for wind and rain.
//!
//! [`Pockets::edit`] reads again only the cells an edit touched and those
//! about them, and says how
//! the voxels of the old pockets and parts are shared among the new
//! ([`Change`]), so each simulation can move its own amounts along. What is
//! beyond the space's edge, and what an unloaded cell does, is each
//! simulation's own rule.
//!
//! Axes are x, y, z with y up. Arrays go x fastest, then y, then z.

mod facts;
mod read;
mod rooms;
mod shared;
mod sky;
mod uneven;
mod voxels;

pub use facts::{
    Change, Contact, Label, Moved, Node, Opening, Part, Parting, Pocket, Pockets, Totals,
};
pub use read::{spread, Again, FaceAgain};
pub use rooms::DEFAULT_WIDEST;
pub use sky::Sky;
pub use uneven::uneven;
pub use voxels::Voxels;

/// The most fine voxels along a coarse cell's side.
pub const MAX_SIDE: usize = 16;
/// Air in a [`Voxels`] box; any other byte is a material.
pub const AIR: u8 = 0;

#[cfg(test)]
mod tests;
