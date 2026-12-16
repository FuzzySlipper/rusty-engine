//! The Engine's renderer as a browser module: `render-wgpu` on the
//! browser's WebGPU, drawing to a canvas a dedicated worker holds.
//!
//! It draws a scene snapshot (`engine.renderer.snapshot`), the same file
//! `rusty-scene-render` draws on a desktop, through the same
//! `SceneDriver` calls. Nothing here decides what is drawn or how.

pub mod snapshot;

#[cfg(target_arch = "wasm32")]
mod worker;
