# wgpu-hal patch

Source: crates.io `wgpu-hal` 30.0.1, https://github.com/gfx-rs/wgpu
License: MIT OR Apache-2.0; see LICENSE.MIT and LICENSE.APACHE.

wgpu makes a descriptor pool for the empty bind group layout as it makes a
device, and asks for it with no pool sizes. Vulkan allowed that only from
1.3.215 on. Intel's Windows driver 27.20.100.9664 (HD Graphics 630, 2021)
crashes inside `vkCreateDescriptorPool`, so the process ends before the Engine
can fall back to DX12.

- `src/vulkan/descriptor.rs`: `create_descriptor_pool` asks for one sampler
  when it would ask for nothing, as upstream does from 31.0.
- `src/lib.rs`: `MemoryHints::Manual` sets the size of the device's memory
  blocks alone; the host's stay those of `MemoryHints::Performance`
  (gfx-rs/wgpu#8625). The Engine asks for small device blocks (`gpu.rs`,
  `DEVICE_BLOCK_BYTES`), so that what a place leaves goes back to the driver.
- `src/vulkan` (`DeviceShared::lost`): once the driver has said that the device
  is lost, all submitted work counts as done, as it does on DX12, and the
  driver is not asked to wait again. A poll that answers a loss panics in
  wgpu, past every handler, and NVIDIA's driver may not answer a wait made
  after one. wgpu learns of the loss from `check_if_oom`, which it asks at the
  end of every poll. NVIDIA's driver also lets a wait that is under way at the
  loss run on for good and names the loss only to a submit, so a wait goes a
  second at a time and then submits nothing (`wait_asking`), with the queue's
  calls taking turns (`DeviceShared::queue_calls`). `Device::lose` is for the test (`device_lost.rs`).
  A surface of a lost device can be dropped though wgpu holds an image of it:
  wgpu gives none back once the device is lost, and upstream panics there.
- `src/vulkan/mod.rs` (`take_unexpected`): wgpu gives the device up at an
  answer of Vulkan's that it does not expect, and says neither which it was nor
  what was asked. Both are kept, and the loss names them (`gpu.rs`). The
  mapping functions are `#[track_caller]` and called from closures for that.
- `src/vulkan/swapchain/native.rs`: on Windows an image that is taken is waited
  for until the display lets go of it, a second at a time as above. Upstream
  gives the device up after one second, for a timeout it does not expect.
- `src/vulkan/mod.rs` (`SlowCall`): calls of the driver's that take 50 ms or
  more are kept with their time and thread, a pipeline's with its label and
  entry point, and the window names them beside a frame that was held up
  (`desktop-shell`).
- `src/vulkan` (`CommandBatch`): an encoder takes its command buffers sixteen at
  a time from the device and gives them back when it is reset. wgpu keeps every
  encoder it made and hands them out in turn, and upstream's keep every command
  buffer they ever used, so each came to hold a whole frame's, two for each
  pass: 4,850 instead of 560 in worlds-chaos, 360 MB on RADV (#12963).
- `Cargo.toml`: without the examples and the dev-dependencies.

Nothing else is changed. The changes are marked "Rusty Engine". The first goes
when the Engine is on wgpu 31, the second once wgpu takes the two sizes apart,
the third once a poll of a lost device returns. Both
workspaces patch it in: a browser build has no Vulkan, but the web workspace's
tests run on this machine.
