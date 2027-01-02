# Voxel residency and edit costs

How voxel changes apply, their limits, and how to measure their CPU cost
with the
[`voxel_budget`](../rust/crates/engine-spatial/examples/voxel_budget.rs) and
[`voxel_edit_scaling`](../rust/crates/engine-spatial/examples/voxel_edit_scaling.rs)
probes. GPU and whole-product costs are measured separately.

## How a change is applied

`Voxel.ApplyEdits` and `Voxel.ApplyResidency` write into the scene's chunks in
place. They then rebuild only:
- the meshes of the changed chunks, plus resident neighbours whose surfaces
  touch the change;
- the colliders of the changed chunks, and of those neighbours when their
  materials are reconstructed surfaces, whose colliders are what they draw.

An evicted chunk loses its own mesh and collider, and nothing else is rebuilt.
Its neighbours keep theirs, including the border they had with it, until a
later change remeshes them; admitting it again does. A stream's trailing edge
is therefore drawn and collides as it was last built, not as a scene built
from the resident chunks alone would be: after evictions, what a trailing
border draws and collides with depends on the eviction history, not only on
the resident voxels.

Each chunk's mesh and collider are built together, on worker threads when a
change rebuilds several chunks, and installed in order before the call
returns. A deferred residency transaction builds them on a worker thread
instead, from the chunks they read, and installs them at the start of a call
once built ([residency and edits](world-streaming-contract.md#residency-and-edits-apply-in-place)).
The worker shares those chunks with the scene rather than copying them; a
chunk changed while the worker still reads it is copied then, alone. A cube chunk's collider is its collidable voxels merged into boxes.
Unchanged chunks keep their meshes and collider shapes; a bound Dynamics world
keeps those colliders too. Nothing copies, hashes or rebuilds the whole scene.

An edit receipt breaks its call down: `RebuiltMeshChunks`,
`MeshMicroseconds` and `ColliderMicroseconds` (summed over chunks, which build
in parallel) and `SettleMicroseconds`, the time spent first installing the
session's earlier deferred changes. A residency receipt reports the call's
phases as wall time: `SettleMicroseconds` (the earlier deferred changes
installed first: all of them, waiting for any still building, before a
synchronous transaction; those already built before a deferred one),
`WriteMicroseconds` (reading the payload, writing the voxels and accounting
the changed chunks) and `RebuildMicroseconds` (meshing and building colliders
for a synchronous transaction; preparing and starting the worker for a
deferred one), with `MeshMicroseconds` summed over chunks.
`VoxelScenePresentation.RefreshScene` then republishes only the chunks changed
since the last projection, and builds no mesh
([scene presentation](csharp-lifecycle.md#voxel-scene-presentation)); its readout reports the chunks
it compared, the meshes it sent, the time it took and the part of it spent
placing scatters. Coarse level-of-detail meshes are built off the update
([distance level of detail](smooth-voxel-surfaces.md#distance-level-of-detail)).

A world-origin rebase (`EntityOriginRebaser.Commit`) builds nothing either.
Meshes are chunk-local, so each resident and coarse chunk keeps its mesh and
only its placement moves; collider shapes stay in the frame they were built
in and the scene offsets every query by the moved origin, and a bound Dynamics
world moves its environment colliders rather than replacing them. Its cost is
one pass over the resident chunks, and the next `RefreshScene` sends each
chunk's new transform. The wider pieces of far greedy cubes stay as they are
too, also when that refresh comes before the camera has moved. A deferred residency change still building is not
waited for: it installs in the new frame when it is built. Deferred static
collision, content and heightfield batches install before the rebase.

A failed edit changes nothing:
- invalid coordinates, material slots or states are refused before any write;
- if a touched chunk's mesh cannot be built, the written voxels are reverted.

## Limits

| Boundary | Limit | Owner |
| --- | ---: | --- |
| Voxel coordinate | ±(2²⁴ − 1) per axis | `core-space` `MAX_VOXEL_COORDINATE_ABS` |
| Solid material slot | 1–65,535 (0 is empty) | `engine-spatial/src/voxel_edit.rs` |
| Chunk edge | 1–64 cells | `engine-spatial/src/lib.rs` |

The coordinate bound is where voxel surface tile coordinates, carried in `f32`,
stop being exact: the far corner of the outermost voxel is 2²⁴. Scenes, edits
and residency refuse a coordinate past it when it enters. Voxel assets and
voxel object frames are refused past it by the tools that write them; a running
product trusts its content and decodes them without checking it again.

Edit, residency, scene-building and primitive calls have no count caps.

## Small cubes

A scene's own voxels are drawn as meshes, however small they are. Small cubes
cost little to draw: a flat wall merges into as few faces as before, and only what
is shot up has more. The chunks of one material share buffers and
[draw as one call](performance.md#renderer-statistics), so the CPU's time does not
follow their number. A hall with 150 holes in it, in a level of 56 × 44 m in chunks
of 32 cells, at 1920×1080:

| Cells | Parts in view | Draw calls | RTX 3080: GPU, CPU | Radeon 8060S: GPU, CPU |
| ---: | ---: | ---: | ---: | ---: |
| 12.5 cm | 545 | 100 | 1.61 ms, 1.63 ms | 2.48 ms, 0.43 ms |
| 6.25 cm | 1,370 | 104 | 1.65 ms, 1.65 ms | 2.49 ms, 0.45 ms |
| 3.1 cm | 3,509 | 113 | 1.75 ms, 1.70 ms | 2.73 ms, 0.46 ms |

An edit costs the meshing of the chunks it touches, and moves no other chunk. A shot
in that hall meshes 2 chunks in 0.5 ms at 6.25 cm, and 8 in 1.2 ms at 3.1 cm, on one
thread of the Radeon's machine. The new meshes then add about 0.015 ms each and 0.1
to 0.5 ms to the frame, in a wall of 5,000 chunks. Larger chunks draw no faster, and
an edit meshes more cells: 1.1 ms and 1.6 ms in chunks of 60.

A rock with rooms and corridors in it, on a Ryzen 7 3700X: the calls' time in the middle
and the 95th of 100, from the voxels to what the renderer is given
([`cube_world_edits`](#measuring)). It depends on the cells of a chunk, not on their size:

| | Chunks of 16 | Chunks of 32 |
| --- | ---: | ---: |
| A cell or a small ball inside a chunk | 0.09, 0.11 ms | 0.3, 0.4 ms |
| A ball where eight chunks meet | 0.2, 0.3 ms | 0.9, 1.0 ms |
| A chunk evicted and admitted again | 0.2, 0.3 ms | 0.7, 0.9 ms |
| Eight chunks admitted in one call | 0.5, 0.7 ms | 1.6, 1.6 ms |

Relief costs more than small cells do, because its faces do not merge. A hall of
28 × 28 m, flat and with plates, rivets, vents, pipes and beams built from cells, at
1920×1080 with 4× MSAA; the shadows are those of four lamps, all drawn again in one
frame:

| Hall | Faces | Meshes | RTX 3080: view, shadows | Radeon 8060S: view, shadows |
| --- | ---: | ---: | ---: | ---: |
| Flat, 6.25 cm | 3,900 | 0.03 MB | 1.7 ms, 0.4 ms | 2.1 ms, 0.4 ms |
| Relief, 6.25 cm | 143,000 | 1.1 MB | 2.5 ms, 0.9 ms | 3.9 ms, 2.3 ms |
| Relief, 3.1 cm | 1,145,000 | 9 MB | 3.7 ms, 2.7 ms | 6.6 ms, 7.9 ms |

Half cubes that a material's picture cuts out of 6.25 cm cubes
([cube relief](smooth-voxel-surfaces.md#relief-of-half-cubes)) cost less than cubes of
3.1 cm, for they are near the viewer only. The demo's hall at 1920×1080, without its
shadows, and all of those drawn again in one frame:

| Hall | RTX 3080: temporal, 4× MSAA | RTX A4500: temporal, 4× MSAA, shadows | Radeon 8060S: temporal, 4× MSAA, shadows |
| --- | ---: | ---: | ---: |
| Middle, whole cubes | 2.5 ms, 2.8 ms | 3.5 ms, 3.7 ms, 1.2 ms | 3.8 ms, 4.4 ms, 1.2 ms |
| Middle, with cube relief | 3.2 ms, 3.7 ms | 4.3 ms, 4.9 ms, 2.2 ms | 4.5 ms, 6.2 ms, 2.6 ms |
| At a pillar, whole cubes | 1.9 ms, 2.0 ms | 2.6 ms, 2.6 ms, 1.2 ms | 2.8 ms, 3.1 ms, 1.2 ms |
| At a pillar, with cube relief | 2.4 ms, 2.7 ms | 3.3 ms, 3.6 ms, 2.3 ms | 3.5 ms, 4.4 ms, 2.6 ms |

Walking round the hall it adds 0.3 ms to 3.0 ms of the Radeon, and nothing to the CPU.
With such pictures on everything it adds 0.7 to 1.1 ms in the cottage, of 26 million
cubes, and 0.1 to 0.3 ms in the cave, of 45 million: the size of a level does not
count. Its meshes take 2 to 3 MB in the hall and 6 to 21 MB in the other two. The
update of a shot takes 7 ms instead of 3 to 4 on a Ryzen AI Max+ 395, since it waits
for the relief of the new hole, which was ready within 4 ms after each of 96 shots;
the frames after it take no longer. On a Ryzen 7 3700X with time running a round takes
5.6 ms instead of 1.7, and none of 72 more than 10; a blast over three times as wide
takes 9.0 ms instead of 3.1, and 7 of 24 more than 10, the longest 19.

Tracing the level instead, as `Volume` does a [voxel body](voxel-bodies.md#on-the-screen),
costs the GPU about twice as much at each of these sizes and at 1.6 cm, and in halls
with relief 1.4 to 3 times as much.

Whole scenes with relief everywhere, from the
[small cubes demo](../fixtures/csharp-cube-look/README.md): walking, at 1920×1080 with
temporal anti-aliasing,
[steady sun shadows](lighting.md#steady-sun-shadows) and
[occlusion culling](performance.md#occlusion-culling):

| Scene | Faces | Meshes | RTX 3080: GPU, CPU | Radeon 8060S: GPU, CPU |
| --- | ---: | ---: | ---: | ---: |
| Foundry hall | 144,000 | 1.2 MB | 2.6 ms, 1.5 ms | 4.2 ms, 1.0 ms |
| Cave that opens on a valley | 2,512,000 | 20 MB | 2.8 ms, 3.3 ms | 6.1 ms, 2.0 ms |
| Cottage in the woods | 9,071,000 | 73 MB | 6.7 ms, 5.1 ms | 14.2 ms, 3.9 ms |

Cells are 6.25 cm where someone can get to. Beyond, each is still about two pixels
wide: 12.5 and 50 cm in the valley, 12.5 cm to 1 m in the woods. Without the two
options the shadow cascades are drawn again with every step, and the cottage takes 13.9
and 36.7 ms of the GPU.

A blast that takes 1,000 to 2,000 cubes out of them costs its update 3 to 5 ms. Where
rock or a tree comes loose with it, 2 to 39 ms: the demo looks for what has lost its
hold itself. On a Ryzen 7 3700X the hall opens in 0.3 s, the cave in 1.2 s and the
cottage, its woods planted, in 1.7 s.
Bounced light is baked on workers and follows after 0.3 to 0.7 s, 2 to 4 s and 18 to
37 s.

On that machine, which runs Windows and has an RTX 3080, the process has 1.5 GB of its
own for the hall, 2.7 GB for the cave and 3.6 GB for the cottage, and 0.6, 0.7 and 0.8 GB
on the graphics card.

Every tree of the cottage's woods is cubes of its own there, as `cubes.planted false`
still has it. The demo plants them instead, from
[24 meshes of cubes](vegetation-fields.md#trees-of-cubes) that stand 2,700 times. The
two side by side, each drawn from its faces, on a Radeon 8060S at 1920×1080:

| Woods | Meshes | Standing, walking | All shadows drawn again | Process, card | Light bake |
| --- | ---: | ---: | ---: | ---: | ---: |
| Every tree its own | 73 MB | 8.1 ms, 7.6 ms | 18.8 ms | 1.6 GB, 0.95 GB | 7 s |
| 24 trees, planted | 42 MB | 7.7 ms, 7.5 ms | 17.2 ms | 1.5 GB, 1.0 GB | 9 s |

More trees of the same kinds cost no more meshes. The scene opens in 1.9 s with every
tree its own and in 1.5 s with planted ones. Workers make the 24 trees' meshes, four of
each (`Deferred`), so they hold the update for 0.08 s; made in the call they held it for
0.8 s. Each worker has its own copy of the cells, so while the scene opens the process
holds 2.2 GB for a moment, against 2.0 GB with every tree its own. The trees show in the
third frame either way.

## Speed over new ground

A camera that flies over land of 12.5 cm cubes for 15 seconds: chunks of 32 cells in
three rings (12.5 cm to 80 m, 50 cm to 176 m, 2 m to 704 m), grass, the sun's shadows,
direct light and reflections by rays, at 1920×1080 on an RTX 3080 and a
Ryzen 7 3700X, in a game that runs up to 63 frames a second:

| Speed | Frames a second | Frames over 25 ms | Longest frame |
| ---: | ---: | ---: | ---: |
| 10 m/s | 62 | 33 to 42 | 0.05 to 0.06 s |
| 32 m/s | 51 to 56 | 107 to 170 | 0.05 to 0.07 s |

The render thread sets the pace at 32 m/s, with 15 ms of work a frame. What it does
there follows the chunks and the patches of grass that come and go in the frame, and not
all that are there: what it keeps of a patch is read again only as the patch changes.

The game's update takes in chunks with `VoxelStreamer.Update` and shows them with
`RefreshScene`. Measured as a player is set down 200 m before a town, in land with the
same three rings, and walks there at 4.5 m/s, with the same processor and card under
Windows and the cells handed in by the game's own workers. Most of the chunks come in
after the jump, in about one update of ten. Of all updates in 14 seconds:

| Ground | 95 in 100 take at most | 99 in 100 | Chunks taken in, near, middle and far |
| --- | ---: | ---: | ---: |
| Cubes | 7 ms | 10 to 11 ms | 1150, 980, 110 |
| [Smooth](smooth-voxel-surfaces.md) | 13 to 14 ms | 23 to 24 ms | 1250, 1000, 120 |

Over smooth ground some 40 % of that is `RefreshScene` of the near ring, where the pieces
drawn and the seams between them are chosen anew as chunks arrive.

## Measuring

```sh
cargo build --release -p engine-spatial --example voxel_budget --example voxel_edit_scaling
target/release/examples/voxel_budget solid 64      # also: solid 16, checker 16, sparse 256, stateful 1
target/release/examples/voxel_edit_scaling 64      # also: 16
```

Voxel size 1, 16³ chunks, GreedyCubes. Chunks are separated by one empty chunk
along X so every surface stays exposed:
- `solid` fills each chunk;
- `checker` fills cells with even x+y+z;
- `sparse` places one cell per chunk;
- `stateful` fills one chunk with four orientations and four variants.

Each run builds the scene, then:
- toggles one corner cell seven times through `VoxelEditService`;
- replaces that chunk seven times through `VoxelChunkResidencyService`.

Each prints the median and maximum milliseconds of the seven calls and the
process's peak RSS. Compare runs on the same machine and build. A call's cost
follows the chunk that changed, not the resident world or the number of cells
changed inside it: a solid 16³ chunk's mesh and collider, or a checker chunk's
12,288-quad mesh.

`voxel_edit_scaling` clears 1–123 cells inside one chunk of a 16- or 64-chunk
world.

`cube_world_edits`, an example of `render-projection`, times cube terrain in 16³
and 32³ chunks from the call to the retained payloads: admitting eight chunks,
readmitting one, and an edit inside a chunk or where eight meet, with vertex
occlusion and without.

In a running product, the
[`csharp-voxel-edit-cost`](../fixtures/csharp-voxel-edit-cost/README.md) fixture
times `ApplyEdits` and `RefreshScene` for 1, 50 and 256 cells in one chunk,
256 cells across 16 chunks, and two edits before one refresh, in a
dual-contoured landscape of 768 chunks drawn with level of detail. Its stream
admits 8 chunks and evicts 8 each update in one deferred `ApplyResidency`,
then refreshes, and reports both calls' times and their phases.

Without a product, the ignored `streaming_cost` test in
`csharp-engine-services` streams the same way through about 800 resident
dual-contoured chunks drawn with level of detail, one update a 60 Hz frame:

```sh
cargo test --release -p csharp-engine-services --lib streaming_cost -- --ignored --nocapture
```

It prints each tenth update and the median, 95th percentile and worst of the
deferred installs at the call's start, `ApplyResidency`, `RefreshScene` and the
level-of-detail settle. Compare runs on the same machine at a similar load.

The ignored `world_origin_rebase_cost` test rebases about 2,600 resident
dual-contoured chunks 370 km and back five times, the last three just after a
deferred arrival of 64, 256 and 1,024 chunks, and prints `Prepare`, `Commit`
and the next eight updates' settle, refresh and level-of-detail times:

```sh
cargo test --release -p csharp-engine-services --lib world_origin_rebase_cost -- --ignored --nocapture
```

## Memory

A cell's value is six bytes: material, solid tag and 15 state bits. A chunk
whose cells are all alike keeps that value once. One with up to 256 different
values, air among them, keeps each once and says for every cell which it has:

| Values in the chunk | Bits a cell | 16³ cells | 32³ cells |
| --- | ---: | ---: | ---: |
| 2 | 1 | 0.5 KB | 4 KB |
| 3 to 4 | 2 | 1 KB | 8 KB |
| 5 to 16 | 4 | 2 KB | 16 KB |
| 17 to 256 | 8 | 4 KB | 32 KB |

Only a chunk with more values keeps all six bytes of each cell. Edits widen a
chunk's cells as it gets more values, and do not narrow them again. Optional C#
state input adds 16,384 bytes per 16³ chunk during admission.

Mesh cost depends on the surface, not the solid count. A solid 16³ chunk makes
six quads; a checker chunk makes 12,288. The stateful sample makes 1,536 quads,
because orientation and variant diversity stops greedy merging. Each quad of a
chunk's cubes is eight bytes, held once for the voxel scene and the
renderer together, and eight bytes more on the GPU, which draws from them: the
vertex shader makes each corner of the quad, and a ray reads there what it hit.
Four vertices and six indices would be 216 bytes. Reconstructed surfaces, and every
chunk of a scene with terrain layers, keep their indices and their vertices, 32 bytes
each, 4 more with corner shade and more with layers.

The probes' peak RSS is Engine probe memory only. It excludes the product's own chunk
data, renderer realizations and GPU memory; measure those separately.
