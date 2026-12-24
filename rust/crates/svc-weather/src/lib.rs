//! The weather over a land: what a game's fronts bring, and what the hills
//! make of it.
//!
//! A [`Front`] is a line of points a game lays down ahead, so the weather of
//! any hour is known: nothing is stepped, and what the hours before left
//! behind (wet ground, cold air in the valleys) is worked out by looking back
//! over them. [`Ground`] is what a [`Land`] does to the air above it, worked
//! out once. [`Weather::air`] puts them together for a place and an hour, and
//! a [`Map`] is the same asked at every cell of a window.
//!
//! Lengths are metres, x east and z south; times are hours of a day of 24
//! with the sun highest at 12; warmth is in kelvin and temperatures in
//! degrees Celsius.

mod air;
mod front;
mod ground;
mod map;

pub use air::{Air, Weather};
pub use front::{Brings, Fair, Front, Point};
pub use ground::{Ground, Land};
pub use map::{Cell, Map, Window};

/// Smooth from 0 at `from` to 1 at `to`, which may be the lower.
fn smooth(from: f64, to: f64, at: f64) -> f64 {
    let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The sun's height, 1 at noon and below 0 from 18:00 to 6:00.
fn sun(hours: f64) -> f64 {
    (std::f64::consts::PI * (hours.rem_euclid(24.0) - 6.0) / 12.0).sin()
}
