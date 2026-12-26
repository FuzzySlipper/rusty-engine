//! The sole Rust-owned C ABI declaration for trusted NativeAOT products.
//!
//! C# raw declarations and its safe direct facade are generated mechanically
//! from these family modules. The table names Engine service families; it
//! intentionally has no generic invocation, target strings, capability
//! catalogue, or JSON command protocol.
//!
//! Every enum that C# sends to the Engine has a member at 0, its default
//! meaning: a C# field left at `default` holds 0, and a Rust enum without that
//! discriminant would read it as undefined behaviour.

mod animation;
mod appearance;
mod audio;
mod authored_content;
mod blast;
mod camera_view;
mod characters;
mod content;
mod content_source;
mod core;
mod crowd;
mod diagnostics;
mod dynamics;
mod fire;
mod generated_abi_identity;
mod ground_marks;
mod heightfield;
mod host;
mod http;
mod impacts;
mod implicit_surfaces;
mod input;
mod kinematic;
mod lifecycle;
mod motion;
mod ocean;
mod ocean_show;
mod parts_rig;
mod perception;
mod persistence;
mod place_water;
mod player_options;
mod portable_content;
mod powder_smoke;
mod presentation;
mod product;
mod render_output;
mod renderer_settings;
mod rng;
mod session;
mod smoke;
mod spatial;
mod test_host;
mod tween;
mod ui;
mod vegetation;
mod video;
mod voxel;
mod voxel_bodies;
mod voxel_body_models;
mod voxel_content;
mod voxel_place;
mod voxel_scene_presentation;
mod water_field;
mod weather;
mod world_origin;

pub use animation::*;
pub use appearance::*;
pub use audio::*;
pub use authored_content::*;
pub use blast::*;
pub use camera_view::*;
pub use characters::*;
pub use content::*;
pub use content_source::*;
pub use core::*;
pub use crowd::*;
pub use diagnostics::*;
pub use dynamics::*;
pub use fire::*;
pub use generated_abi_identity::*;
pub use ground_marks::*;
pub use heightfield::*;
pub use host::*;
pub use http::*;
pub use impacts::*;
pub use implicit_surfaces::*;
pub use input::*;
pub use kinematic::*;
pub use lifecycle::*;
pub use motion::*;
pub use ocean::*;
pub use ocean_show::*;
pub use parts_rig::*;
pub use perception::*;
pub use persistence::*;
pub use place_water::*;
pub use player_options::*;
pub use portable_content::*;
pub use powder_smoke::*;
pub use presentation::*;
pub use product::*;
pub use render_output::*;
pub use renderer_settings::*;
pub use rng::*;
pub use session::*;
pub use smoke::*;
pub use spatial::*;
pub use test_host::*;
pub use tween::*;
pub use ui::*;
pub use vegetation::*;
pub use video::*;
pub use voxel::*;
pub use voxel_bodies::*;
pub use voxel_body_models::*;
pub use voxel_content::*;
pub use voxel_place::*;
pub use voxel_scene_presentation::*;
pub use water_field::*;
pub use weather::*;
pub use world_origin::*;
