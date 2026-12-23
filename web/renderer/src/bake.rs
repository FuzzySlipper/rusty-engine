//! The indirect light volume's bake in a worker of its own (`bake.js`),
//! since no thread starts in a browser module.

use render_wgpu::{BakeWorker, Baker};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/bake.js")]
extern "C" {
    #[wasm_bindgen(js_name = startBake)]
    fn start_bake() -> u32;
    #[wasm_bindgen(js_name = sendBake)]
    fn send_bake(number: u32, words: &[u32]);
    #[wasm_bindgen(js_name = takeBake)]
    fn take_bake(number: u32) -> Option<Vec<u32>>;
    #[wasm_bindgen(js_name = endBake)]
    fn end_bake(number: u32);
}

/// The renderer's side: the worker's number in `bake.js`.
struct Worker(u32);

impl BakeWorker for Worker {
    fn send(&mut self, message: &[u32]) {
        send_bake(self.0, message);
    }

    fn take(&mut self) -> Option<Vec<u32>> {
        take_bake(self.0)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        end_bake(self.0);
    }
}

/// Indirect light volumes bake in a worker from here on.
pub fn install() {
    render_wgpu::bake_indirect_light_in(|| Box::new(Worker(start_bake())));
}

/// The worker's side.
#[wasm_bindgen]
pub struct IndirectLightBaker(Baker);

#[wasm_bindgen]
impl IndirectLightBaker {
    #[wasm_bindgen(constructor)]
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        console_error_panic_hook::set_once();
        Self(Baker::default())
    }

    /// Takes one message from the renderer.
    pub fn tell(&mut self, message: &[u32]) {
        self.0.tell(message);
    }

    /// Bakes the next bricks and returns the message that carries them;
    /// nothing when no batch is left.
    pub fn step(&mut self) -> Option<Vec<u32>> {
        self.0.step()
    }
}
