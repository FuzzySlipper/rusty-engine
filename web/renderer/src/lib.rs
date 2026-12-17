//! The Engine's renderer as a browser module: `render-wgpu` on the
//! browser's WebGPU, drawing to a canvas a dedicated worker holds.
//!
//! It draws a product's committed calls as the product module beside it
//! hands them over (`rusty-web-wire`), or a scene snapshot
//! (`engine.renderer.snapshot`), the same file `rusty-scene-render` draws on
//! a desktop. Both go through the `SceneDriver` calls the desktop host
//! makes. Nothing here decides what is drawn or how.

pub mod finished;
pub mod snapshot;

#[cfg(target_arch = "wasm32")]
mod bake;
#[cfg(target_arch = "wasm32")]
mod worker;
