//! Water that stands, falls and presses through the rooms of a voxel place.
//!
//! The rooms and the openings between them are [`voxel_pockets`]' reading of
//! the place's voxels; [`space`] is that as the water sees it. The place's
//! worker owns the water, tells it of an edit with the reading before and
//! after, and runs it in admitted time.
//!
//! # Model
//!
//! A node keeps a volume. How high it stands follows from the node's room at
//! each height, and a node filled past its volume presses with a head above
//! its top, [`GIVE`] of its volume for each metre, so connected vessels level
//! out without a global solve. A link keeps a speed:
//!
//! - **Side by side**, water over the opening's sill is driven by the level
//!   difference above it, held back by the speed it must gain (what arrives
//!   already moving that way is not made to gain it twice) and by Manning
//!   friction where it runs over a bed.
//! - **Downwards into air**, a pool drains at the rate its depth gives and a
//!   stream already falling goes on at its own speed. Water that rests on
//!   nothing presses on nothing beside it.
//! - **Between two full nodes one above the other**, it is driven by the
//!   difference of their heads, up or down.
//!
//! A step takes from one node exactly what it gives to another, and never more
//! than is there. Water enters and leaves by what the product feeds, streams and
//! drains, by rain and past the place's edge, all counted in [`Account`]. What has come
//! to rest is not stepped.
//!
//! [`Walls`] says what gives way under the weight of it.
//!
//! Lengths are metres from the place's lowest corner, y up.

#![forbid(unsafe_code)]

mod body;
mod edit;
mod rain;
mod readings;
mod sheet;
mod shock;
mod sources;
pub mod space;
mod walls;
mod water;

pub use body::{on_triangles, Body, Standing};
pub use edit::Displaced;
pub use readings::{Readings, Room, Sample, Wet};
pub use sheet::{Mesh, Sheet, Stream};
pub use shock::{Conductors, Gratings, Reached, Shock, Through};
pub use sources::{Outside, Pool, Source, Tank};
pub use walls::{Burst, Gave, Given, Piece, Walls};
pub use water::{Account, Saved, Water};

const GRAVITY: f32 = 9.81;
/// Kilograms in a cubic metre of it.
const DENSITY: f32 = 1_000.0;
