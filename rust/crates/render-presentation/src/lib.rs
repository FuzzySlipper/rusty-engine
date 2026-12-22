//! The retained world and the presentation effects the renderer realizes.
//!
//! `world` owns the canonical retained graphics graph: projectors apply typed
//! render changes to it and the renderer reads its deltas. The effect
//! projectors (audio, billboard, particle, ghost plate and video) validate
//! typed presentation intent, retain only the state realization needs, and
//! emit `PresentationFrameDiff` (`frame`); `asset_view` resolves the assets
//! they name. `animation` is the controller state machine that decides which
//! clips a graph plays. `scene_call` is what a committed product call hands a
//! renderer. The crate owns no renderer objects, gameplay
//! authority, project catalog, filesystem access, or persistence.

#![forbid(unsafe_code)]

mod animation;
mod asset_view;
mod audio;
mod audio_player;
mod billboard;
mod frame;
mod ghost_plate;
mod motion;
mod particle;
mod scene_call;
mod video;
mod world;

pub use animation::*;
pub use asset_view::*;
pub use audio::*;
pub use audio_player::*;
pub use billboard::*;
pub use frame::*;
pub use ghost_plate::*;
pub use motion::*;
pub use particle::*;
pub use scene_call::*;
pub use video::*;
pub use world::*;
