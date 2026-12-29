//! Walkers that go round one another over a grid of cells.
//!
//! All of them are stepped together from where everybody stood before, so what
//! comes out does not depend on the threads it runs on.

mod crowd;
mod field;
mod ground;
mod near;
mod passage;
mod steer;
#[cfg(test)]
mod tests;

pub use crowd::{
    dearer_by, Alone, Area, Body, Collision, Crowd, Danger, DangerCell, DangerCosts, Face, Feeling,
    Focus, Goal, Mover, Plan, Reading, Side, State, Tally, Threads,
};
pub use ground::{Air, CellIn, Ground, LeapIn, Shut, NONE, WAYS};
