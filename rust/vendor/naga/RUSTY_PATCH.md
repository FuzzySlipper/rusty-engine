# naga patch

Source: crates.io `naga` 30.0.1, https://github.com/gfx-rs/wgpu
License: MIT OR Apache-2.0; see LICENSE.MIT and LICENSE.APACHE.

A ray query that meets procedural geometry (the boxes a heightfield page is to
the ray scene, `rusty::terrain_ray`) generates its hits itself. naga's SPIR-V
checks each against the nearest hit so far, and 30.0.1 reads that distance
from the candidate, where a box has none, instead of the committed hit: a
nearer hit found after a farther one is dropped, and one ray in 1,500 went
through the ground.

- `src/back/spv/ray/query.rs`: `write_ray_query_generate_intersection` reads
  the committed intersection's distance, as upstream does from 31.0.

naga declares `@builtin(sample_mask)` in SPIR-V as a plain `u32`. Vulkan takes
it only as an array of 32-bit integers (VUID-SampleMask-SampleMask-04359).
Most drivers accept the scalar; the shader compiler of Intel's Windows driver
27.20.100.9664 (HD Graphics 630, 2021) crashes on it, and every opaque surface
the Engine draws writes a mask. Upstream has this open
(https://github.com/gfx-rs/wgpu/issues/7311) and 31.0.1 still has the fault.

- `src/back/spv/writer.rs`, `mod.rs`: a `SampleMask` variable is an array of
  one, loaded and stored through its element.

Nothing else is changed. The changes are marked "Rusty Engine". The ray query
change goes when the Engine is on wgpu 31; the sample mask one stays until
upstream fixes it. The browser build writes no SPIR-V and uses the published
crate.
