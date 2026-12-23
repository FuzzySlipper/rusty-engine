//! Smoke and heat through a small destructible place, as an experiment: how
//! little a coarse simulation needs to know about fine voxels to keep the
//! barriers and openings a player relies on.
//!
//! - [`scene`]: a heated room beside a cool passage, 12.5 cm voxels, and what
//!   is done to it while it runs.
//! - [`network`]: the coarse place, as nodes of air and solid joined by links,
//!   from more or less of its geometry ([`network::Facts`]).
//! - [`transport`]: one step of air, smoke and heat over any such network.
//! - [`reference`]: airflow on the voxels themselves, to compare with.
//! - [`run`]: a scene played on either, with its probes and its accounts.
//!
//! `examples/compare.rs` plays the scene on any of them and writes what each
//! probe read, `examples/cost.rs` times it, and `render-wgpu`'s
//! `examples/smoke_rooms.rs` draws it.
//!
//! Metres, seconds, kilograms, joules and kelvin; smoke in grams. Nothing
//! here says what heat or smoke does to anything.

pub mod network;
pub mod reference;
pub mod run;
pub mod scene;
pub mod transport;
