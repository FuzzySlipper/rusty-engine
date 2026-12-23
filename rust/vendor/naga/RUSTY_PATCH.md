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

Nothing else is changed. The change is marked "Rusty Engine". This copy goes
when the Engine is on wgpu 31. The browser build traces no rays and uses the
published crate.
