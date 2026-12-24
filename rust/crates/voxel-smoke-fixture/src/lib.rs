//! A small destructible place that smoke and heat go through, to hold
//! [`flow_smoke`] against a fine airflow solver.
//!
//! - [`scene`]: a heated room beside a cool passage, 12.5 cm voxels, and what
//!   is done to it while it runs.
//! - [`reference`]: airflow on the voxels themselves, to compare with.
//! - [`run`]: a scene played on [`flow_smoke`] or on the reference, with its
//!   probes and its accounts.
//!
//! `examples/compare.rs` plays the scene on either and writes what each probe
//! read, `examples/cost.rs` times it, and `render-wgpu`'s
//! `examples/smoke_rooms.rs` draws it.
//!
//! Metres, seconds, kilograms, joules and kelvin; smoke in grams. Nothing
//! here says what heat or smoke does to anything.

pub mod reference;
pub mod run;
pub mod scene;
