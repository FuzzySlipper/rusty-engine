# wgpu patch

Source: crates.io `wgpu` 30.0.1, https://github.com/gfx-rs/wgpu
License: MIT OR Apache-2.0; see LICENSE.MIT and LICENSE.APACHE. Only the
browser build's workspace uses this copy (`web/Cargo.toml`); the root
workspace, its lock and every desktop build use the published crate.

wgpu 30.0.1 makes a pipeline only with the browser's synchronous
`createRenderPipeline`, which Chromium compiles on the device's queue, one
after another. Engine #11840 adds the asynchronous call, which Chromium
compiles off the queue and several at once:

- `src/api/device.rs`: `Device::create_render_pipeline_async`, for the
  WebGPU backend only (`cfg(webgpu)`).
- `src/backend/webgpu.rs`: `WebDevice::create_render_pipeline_async` calls
  `GPUDevice.createRenderPipelineAsync`, which the generated binding already
  had. `create_render_pipeline`'s descriptor mapping became
  `WebDevice::map_render_pipeline_descriptor`, its lines unchanged, so both
  calls use it.

Nothing else is changed. Every change is marked "Rusty Engine". Upstream's
own work on this is gfx-rs/wgpu PR 10438; this copy goes once a wgpu release
has asynchronous pipeline creation and the Engine is on it. Keep the version
at the one the root `Cargo.lock` names.
