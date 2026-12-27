# Performance diagnostics

Rusty Engine keeps one checked performance probe that divides a frame-sized
operation into independently attributable layers:

- `rust-appearance-call-stage` measures beginning and ending a Rust graphics
  call with an 8 MiB retained renderer resource. A call owns the state for its
  duration and never copies it.
- `managed-csharp-update` measures a stable allocation-free managed update
  without Rust or browser work.
- `csharp-rust-crossover` measures generated CoreCLR and NativeAOT callbacks,
  the Engine service call, and output conversion.
- `product-host-http` adds the local product-host HTTP admission path: with
  time held, each sample is one `engine.time.advance` request admitting one
  step.

Run the complete probe from the repository root:

```sh
./scripts/run-performance-regression.sh
```

Each result is printed as a single `RUSTY_PERF` JSON record. Override the
crossover sample count with `RUSTY_PERF_ITERATIONS` (1 through 256).

The crossover and HTTP lanes use the same canonical staged Product under both
CoreCLR and NativeAOT. `fixtures/csharp-crossover-performance` consumes the
public SDK staging targets with an explicit Engine contributor override. The
runner packs the current SDK, stages one Release bundle for both loaders
through `StageRustyEngineCombinedProduct`, and launches the current Rust host
with `--product`, each `--loader` and `--performance-probe`. This measures one
small one-step UI publication; it is not a full game or graphics workload.
Loader, runtime and workload identity keep the two lanes distinct.

The runner needs an existing runtime pack for its browser shell, at
`target/runtime-pack/linux-x64` (the `scripts/build-runtime-pack.sh` default)
or at `RUSTY_PERF_RUNTIME_PACK`. It copies that shell into a disposable layout
beside the current source host. The probe draws nothing and does not execute
browser JavaScript. No release pair is published.

## Interpreting regressions

Compare records from the same machine and build mode. There is intentionally
no universal millisecond gate: a CI runner and a developer workstation are
different performance classes.
Use the first lane that regressed to localize investigation:

1. Rust staging points to Engine call-state or resource ownership work.
2. Managed C# points to downstream-style update cost or managed allocation.
3. Crossover points to generated ABI, lifecycle, or Engine service commit cost.
4. HTTP points to product-host transport or synchronization.

## Renderer statistics

The probe is deliberately bounded and synthetic. On a running product started
with `--live-debug`, run `engine.renderer` in the live-debug panel or
`rusty-live-debug --origin ORIGIN --command engine.renderer`. It prints the
runtime renderer's adapter and output (`stream` or `window`), retained
operations skipped by kind, and, for streamed frames, the recent frame rate,
median render, readback and encode milliseconds, and bytes per frame and per
second. For the desktop window, `window` gives the recent presented frame
rate, the median milliseconds of each stage, and `shown`: each recent frame's
presentation time (Unix milliseconds), the step it showed, the
`presentationSeconds` it drew at
([presentation time](csharp-lifecycle.md#presentation-time)) and `stagesMs`,
what its stages took, which says where a single long frame spent its time.
They add up to the time since the frame before. `wait` runs from that one to
asking for this one's image: the window waits there until the next refresh is
near, and its UI works. `acquire` waits for the image, `acquireGpu` of it for
the GPU to finish the frame before the last, `ui` is the UI's own
work after that and taking over its picture, `lock` waits for the scene,
`draw` encodes and submits, and `present` hands the frame over. While the world
runs, `presentationSeconds` should advance every frame, even across frames
that show the same step. A window behind another draws at most 60 frames a
second unless the player chose otherwise (`window.behind`): measure it in
front. `window.uiRepaints` counts the UI page's repaints
the window imported and the imports that failed, gives the median
milliseconds a recent one cost the window's thread (for Chromium importing
it; for Servo painting it too) and when the frames first drawing recent ones
were presented. Against `inputsReceivedAtUnixMs`, those times give input to
the frame showing the page's response. A repaint of 100 ms or more also
writes a line to the host's log with the time of each of its steps.
So does a frame with a stage that long: its stages, and the calls of the
Vulkan driver that took 50 ms or more meanwhile on any thread (submitting
work, taking or giving back memory, making a pipeline, DLSS). With none, the
time went into the host's own work.
`settings` gives the renderer settings in effect: what the product or its
manifest requested, what draws, and why each refused setting differs
([renderer settings](renderer-settings.md#renderer-settings)). Of its two
pipeline switches, clustered lighting (on by default) costs the same as the
light loop with up to a few ranged lights in view and pays more the more
there are: from 8 on an RTX 3080 it shades in a third or less of the
loop's time, and Daggerfall's city, with 1,229 lights, draws its world pass
in 1.1 to 1.8 ms instead of 22. A world view with no ranged light loops
anyway, since there is nothing to bin. GPU culling buys nothing while the
CPU draw list is cheap, which it is up to a few thousand parts in view.

A draw list's cost follows its materials, not its meshes. Meshes share
vertex and index buffers of 4 to 64 MiB: static meshes, voxel chunks and
bodies, heightfield and primitive meshes, an animated mesh's rigid parts and
the vertices the GPU poses for its skinned ones alike. Instances of one skinned mesh share
its indices. Chunks and bodies of cubes alone draw from their faces, eight bytes
each in a texture, and share one index buffer. Opaque batches are ordered by material within a pipeline, then by
buffer, so a run of batches sharing a pipeline, material and buffer binds
nothing between them and draws as one multi-draw whatever their meshes.
Shadow casters and the depth pre-passes run across materials too, where the
caster shader reads none. Nothing is asked of the product. A mesh is written
into a free range of a buffer when it is defined and keeps it until it goes, so
an edited voxel chunk moves no other mesh. The buffers hold the meshes
themselves, not a second copy, with the room free in them
(`shared_buffer_bytes` in `rusty-scene-render`'s `meshMemory`). A mesh draws
by itself where it is skinned on the CPU or deformed, morphs, or has tangents and is
not skinned, has product data, a water channel's bed or a page of samples for vertices, and where it
draws as wireframe. A device without indirect first instance draws the runs one
batch at a time, and one whose draws may ignore their base vertex (OpenGL ES
before 3.2) keeps each mesh in its own buffers.
Where the adapter has timestamp queries, `gpu.passes` gives the median GPU
milliseconds of each renderer pass that is timed, over the timed frames among
the renderer's last 120 that ran it (`timedFrames`), and the longest of
those (`longestGpuMs`), which names a pass that is slow now and then. A pass that ran in none
of them reads `timedFrames` 0 and no time. A pass that runs inside another
timed pass's span names that pass in `within`, so its time is already part
of that pass's; the passes without `within` sum to the frame's timed GPU
time once. The renderer reports the nesting as it encoded the last timed
frame, so the list below need not be read to total a frame. The adapter's
compute limits are beside the passes. The passes are:
- the compute passes: `gpu-cull`, `occluder-select`, `occlusion` (the
  pyramid), `scatter-select`, `backdrop-scatter-select`,
  `light-clusters`, `volumetric-fog`, `fog-regions`
  ([fog regions](weather.md#fog-regions-and-stirrers)), the ambient occlusion passes
  (`ao-prepass`, `ao-occlusion`, `ao-blur`) and a frame's share of building
  [the sky's light](skies.md#the-skys-light) (`sky-light`), and
  `skinning`, which poses every skinned mesh with a new pose from its joint
  palette, and the [particles](csharp-lifecycle.md#particle-bursts)' `particle-steps` and `particle-lists`;
- the occluder depth pass, `occlusion-depth`
  ([occlusion culling](#occlusion-culling));
- `volume-faces`, which finds the face each pixel sees of the
  [voxel volumes](voxel-bodies.md#on-the-screen) for the world pass to light.
  The occluder depth, and the depth that rays and ambient occlusion start from,
  begin at these faces. With occlusion culling on it runs before
  `occlusion-depth`, for the volumes that occlude, and `volume-faces-rest` runs
  after the cull, for those that come into view in that frame;
- `volume-edges`, with MSAA, which finds what the samples along the edges of
  those faces see, for the world pass to light;
- the frame's shadow-layer passes together (`shadows`, and `backdrop-shadows`
  for [the backdrop](skies.md#the-backdrop)'s cascades);
- the rays that stand in for them, each with the depth pass they start from:
  `ray-mask` ([sun shadows](lighting.md#ray-traced-sun-shadows)) or
  `ray-direct` ([direct light](lighting.md#ray-traced-direct-light)), and
  `ray-particles`, the sun's shadow on lit particles;
- a shown sea's `ocean-waves`, `ocean-rays`, `ocean-submerged`, `ocean-surface`,
  `ocean-mirror` and `ocean-under` ([oceans](ocean.md#what-drawing-costs));
- the volumetric clouds' maps, light and shade, which no view owns
  (`cloudscape`), and what a view sees of clouds and rain before its world
  (`clouds-before`) ([volumetric clouds](skies.md#volumetric-clouds));
- the first world view's `world` pass, and inside it (`within: "world"`)
  the [water](materials-and-shaders.md#water)'s copy of the opaque scene
  (`water-copy`), the [splats](splat-characters.md)' passes (`splats`,
  `splats-occlusion`), ray-traced GI's (`gi-light-tiles`,
  `gi-world-cache`, `gi-paths`) and, with the eye in
  [a place's or a field's water](place-water.md#seeing-it), that water (`eye-water`). Then its `clouds`, `backdrop`,
  `powder-smoke` ([powder smoke](powder-smoke.md)), `particles`
  (soft sprites and billboards) and `precipitation` passes;
- its `bloom-exposure` passes (with sun shafts) together and its `finish`
  pass
  ([exposure, tone mapping and fog](renderer-settings.md#exposure-tone-mapping-and-fog));
- a product [image effect](renderer-settings.md#image-effects)
  (`image-effect`), or the `upscale` stage, which brings a frame drawn at a
  render scale below 1, or with
  [temporal anti-aliasing](renderer-settings.md#temporal-upscaling-taau) or
  [DLSS](renderer-settings.md#dlss), to the output's size.

`gpu.upscale` names that stage and the last frame's render and output
resolutions, and why DLSS is refused while asked for. `gpu.decals` is the [projected decals](materials-and-shaders.md#projected-decals)
(their count, grid entries, busiest cell, bytes, last rebuild and how many
emit),
`gpu.wetness` the [wetness](weather.md#wet-surfaces) and
`gpu.snow` the [snow cover](weather.md#snow-cover) in force, whose
shading is part of the `world` pass. `gpu.indirectLight`
is [the probe volume](lighting.md#indirect-light-the-probe-volume):
its probes, bricks, those of them sheltered places keep and those pending or
refused, triangles, the parts it leaves out as they move, the last brick's and
bake's times, the last frame's upload
bytes and the bytes held.
`gpu.ocean` is the [sea](ocean.md#what-drawing-costs): its maps' size, the
patches drawn, the bytes held, or why the device draws none.
`gpu.terrainPages` is the [heightfield tiles](heightfield-terrain.md#drawing)
held on the GPU: the pages and their bytes of the textures', the pages derived
and sample bytes sent since the renderer was made, the tiles no page had room
for, and the pages turned into triangles for rays and baked probes. The faces of
[meshes of cubes](voxel-budgets.md) lie in the same textures; `--cube-triangles`
draws them from vertex and index streams instead, for comparing the two.
`takenBytes` is what both take of the textures' `textureBytes`.
There are up to eight of 64 MB, the first of them smaller until it is needed: to
grow is to have one more, since the frame in which a texture comes waits the
longer the larger it is. A thread makes it once seven eighths are taken, and only
what comes faster than that waits for the thread. Once one is spare for five
seconds, as after a change of place, or a third of the first, what lies past the
new end moves before it, at most 64 runs and about 4 MB a frame (`movedBytes`),
and then it goes. `grown` and `shrunk` count both.
`gpu.groundMarks`, once any are drawn, is the [marks in soft
ground](ground-marks.md): their tiles and bytes in a texture of their own, the bytes
written since the renderer was made, the cells of heightfields they are in, and
the patches and triangles the last view drew of those.
`gpu.terrainShadows` is the ground's
[long shadows](heightfield-terrain.md#long-shadows): the maps and how far they
reach, the tiles in them, how far the resident ground stretches, and the maps
drawn since the renderer was made.
`gpu.garments` lists the characters shown with [garments](garments.md) made to
be solved, how many each wears, and whether they are solved or why they follow
the pose. The solving is `garments` in `gpu.passes`.
`gpu.voxelVolumes` is the store of the [voxel bodies](voxel-bodies.md#on-the-screen)
drawn as volumes: the volumes, the places in use (one for each 16-cell tile
with a solid cell) of those there are, and the bytes of the cells, the rows and
the materials' textures; the volumes defined and edits applied since the
renderer was made with the bytes each sent; the times the store grew with the
bytes it moved; and the tiles that draw empty because the store
holds no more, with what stopped it (`refused`): it has 131,072 places at most
and takes about 600 MB then.

To measure the renderer's frame cost without the product, take a scene
snapshot on the running product (`engine.renderer.snapshot <path>`, see
[presentation capture](presentation-capture.md#scene-snapshots)) and draw it
again on a fresh renderer:

```sh
rusty-scene-render scene.rscene out.png --width 1920 --height 1080 --frames 600
```

It prints the adapter, the time to open and apply the snapshot, the mean
and median milliseconds of the extra frames, each with readback, and of
their draw call alone (`drawMedianMs`, the renderer's CPU work), the
median draws (instanced batches), the calls that drew them (`drawCalls`),
instances and CPU microseconds spent building draw lists
per frame, the `gpu` pass medians, and the renderer `settings` drawn (the snapshot's,
changed by the flags below) with what the adapter refused. `--ambient-occlusion off|compute|raster|field` draws the
snapshot with that ambient occlusion path (`field` cone-traces the voxel
chunks' distance fields), `--ambient-occlusion-strength S` and
`--ambient-occlusion-radius R` with that strength and radius, `--render-scale S` at that fraction of the
output size, and `--indirect-light cx,cy,cz,ex,ey,ez,spacing,bounces[,floor]`
with a probe volume baked before the frames (reported under `gpu.indirectLight`), to
compare the paths on one scene. `--choose ID=VALUE` (repeatable) sets any
[video option](renderer-settings.md#video-options) as a player's choice, as
`--choose antialiasing=off` or `--choose shadows=true`: choices, like the
flags above, hold over the snapshot's own settings and over a product's
`RendererSettings.Set` recorded in it, and a snapshot's recorded player
choices apply first. `--motion OUT.png` draws the extra frames with their
[motion target](renderer-settings.md#temporal-inputs), as a temporal upscale
stage has them drawn, and writes the last frame's motion there; with
`--walk` or `--turn` it shows the camera's motion, and its `world` median
against a run without it is the target's cost. `--guide
diffuse|specular|normal|roughness OUT.png` draws them with the
[guide targets](renderer-settings.md#temporal-inputs) as well and writes the
last frame's guide there. `--last-frame OUT.png`
writes the last extra frame instead, as a temporal stage shows it once it
has gathered the frames before it, and `timing` reports the frames' render
and output resolutions, their `upscale` stage and how often its history
started again. A `{frame}` in its path is the frame's number, and every frame
is written: the same moving view in every run, to look for what only shows in
motion. The image is the snapshot's
own view, drawn before the extra frames; the report's `camera` is that view. Compare
snapshots drawn on the same adapter; `WGPU_BACKEND` selects it as for any
wgpu program. A still camera reuses work a moving one repeats (culled lists,
a directional light's shadow cascades): add `--walk M` or `--turn D` to move
the snapshot's camera M metres forward or D degrees right before each extra
frame. The snapshot holds presentation time; `--advance S` moves it on S
seconds before each extra frame, from the snapshot's, so clouds drift, wind
sways and particles and [debris](voxel-bodies.md#what-goes-flies-off) fly on (in the motion
too), and every run draws the same moments. What a game moves stands where it
stood, and debris meets only the solid ground the game had told the renderer
of, about 0.25 s of its flight: past that it falls through what it comes to. A still snapshot also renders its shadow layers only once:
`--rerender-shadows` renders them all in every extra frame, so `shadows` and
the frame times show the uncached cost. The report's `shadows` gives the
layers, pages, atlas bytes, the layers and casters the last frame rendered,
and what read the layers (`readers`, `unreadLayers`).
`--ray-scene` draws on a device with ray queries and builds the scene's
acceleration structures, as the ray-traced settings do; `gpu.rayScene`
reports their BLAS, triangles and built bytes, the parts' instances, the
scatter copies within the reach and their instances, the parts the last frame
listed again (`partsListed`: only those that changed) and how often the
scatter runs' tables were made (`runTables`) and what rays read of the parts
was laid out for all of them at once (`fullLayouts`), the bytes of the
buffers that hold it (`pooledBytes`) and the parts they had no room for
(`bareParts`, [ray-traced lighting](lighting.md#ray-traced-lighting-cost-and-limits)),
and the builds' CPU time, and the `ray-blas` and `ray-scene` passes the GPU time of the BLAS
builds (the first frame's) and of each frame's TLAS build. `--ray-reach M`
takes scatter copies within M metres of the camera into the TLAS instead
of the sun's shadow reach, and `--ray-terrain-triangles` has rays meet
heightfield tiles as triangles made on the CPU instead of in their pages.
A snapshot or `--choose` selecting a ray-traced setting
(`--choose rayTracedShadows=true`) draws on a device with ray queries too.
`--choose globalIllumination=rayTraced --choose antialiasing=dlss` draws
ray-traced global illumination, denoised by DLSS Ray Reconstruction instead of
super resolution, in a build with DLSS, with `nvngx_dlssd` beside the tool.
Ray Reconstruction denoises and upscales the world's HDR before finish, so
`upscale` reports `dlss-rr` and the `ray-reconstruction` pass holds its GPU
time; bloom, exposure, finish, overlay lines, labels and the viewmodel then
draw at output size, unjittered. `rayReconstructionRefused` says why it did
not draw, and the frame keeps super resolution or TAAU. It needs one primary
view over the whole output. `gi-light-tiles`, `gi-world-cache` and `gi-paths`
hold the rays' GPU time, and `rayGi` the cache's live cells and the light
sources. `--gi-without-denoiser` draws global illumination under any temporal
stage, noisy, on a GPU without Ray Reconstruction. Without `--advance`
presentation time holds, so auto exposure stays at what the first frame
measured: compare pictures of a scene that uses it with time advancing.

Trusted product code reads the same statistics (`ProductHostRendererStatistics`
in `product-host`) as UTF-8 JSON bytes through
`IEngineContext.Diagnostics.ReadRenderer()`. The runtime refreshes them once a
second; the generated binding copies the bytes before returning. Reading them
never draws a frame or synchronizes the GPU.

If the wgpu device is lost (a driver reset, say), `gpu.deviceLost` gives
wgpu's reason and the driver's message, and the host's stderr logs it once.
Nothing draws after that, but the runtime keeps stepping and answering, so a
game can still save and close: every later wgpu call fails quietly, and none
waits for the GPU. A stream goes black, a window keeps its last frame, a tool
capture is refused with the reason, and `rusty-scene-render` ends with it and
exit code 1. A mesh the device has no room for, out of
memory or larger than one buffer may hold, is refused: it draws nothing, and
its operation counts among those skipped, with the error as the last skip.
That holds for static, voxel and animated meshes, an instance's skinned
vertices and a mesh's morph targets; a skinned motion-history buffer without
room draws without motion history, and wireframe edges without room draw as
triangles.
Any other wgpu error is a renderer bug and panics.

## What the settings cost

The [video options](renderer-settings.md#video-options) tell a player in words
whether a setting is cheap or dear. These are the measured figures behind the
words, at 1920×1080 unless a row says otherwise. Each is one scene's: measure a
game's own with the [feature gallery](#feature-gallery).

| Setting | Scene and card | Cost |
| --- | --- | --- |
| Render scale 0.75 | a CraftSurvive meadow, RX 9070 XT | 10.7 → 9.0 ms a frame |
| 4× MSAA | the same | 0.3 ms over off |
| Temporal antialiasing | RTX 3080 | 0.15 to 0.18 ms, 0.3 ms at 2560×1440; at render scale 0.67 a CraftSurvive forest takes 10.0 ms a frame, 19.4 ms with 4× at full size |
| Shadows | the meadow, RX 9070 XT | 3.6 ms: 0.5 ms the sun's cascades, the rest reading them |
| Shadow budget, no limit | the same | 0.13 ms over the game's budget |
| Backdrop shadows | 64×64 heightfield of ranges at 1280×720, RX 9070 XT | 0.06 ms while the camera moves, 0.03 ms while it stands |
| Steady sun shadows | valley of 12,000 trees, shadows to 1 km, Radeon 8060S | running: 0.05 ms and 0.5 ms of CPU (cascades 0.76 and 2.2 ms); sun turning: 0.29 and 1.0 ms (1.02 and 2.0 ms); a 2048 map takes 32 MB, twice a cascade's |
| Long terrain shadows | 780 tiles over 5 km, Radeon 8060S | 0.13 ms while the camera moves, 0.05 to 0.15 ms to read, 0.7 ms once at a cut; 20 MB |
| Ambient occlusion | voxel canyon, room and hotel corridor, RX 9070 XT | screen space 0.6 ms, distance field 0.25 to 0.9 ms |
| the same, ray traced | CraftSurvive at 2560×1440, RTX 3080 | 0.7 to 2.2 ms, its ray scene 0.5 to 0.8 ms and 95 MB |
| Volumetric fog | meadow, canyon, room and corridor of 23 shadowed lamps, any resolution | Low 0.05 to 0.16 ms and High 0.08 to 0.37 ms on an RX 9070 XT; 0.05 to 0.12 and 0.10 to 0.29 ms on an RTX 3080 |
| Volumetric clouds | Radeon 8060S | Low 0.7 to 1.2 ms, High 0.9 to 1.6 ms, under storms 1.9 and 2.9 ms; the flat layer 0.2 to 0.3 ms |
| the same | RTX 3080 | Low 0.6 to 1.0 ms, High 0.7 to 1.5 ms, under storms 1.7 and 2.8 ms; the flat layer 0.1 to 0.2 ms |
| Screen reflections, 4× MSAA | still water in the lower view, RX 9070 XT | Low 0.18 ms, High 0.30 ms |
| the same | five glazed pillars; with a reflecting floor | 0.16 and 0.20 ms; 0.28 and 0.42 ms |
| Glossy highlight smoothing, 4× MSAA | rippled sheet over half the view, RX 9070 XT | 0.01 ms |
| Ray-traced sun shadows | CraftSurvive at 2560×1440, RTX 3080 | 0.5 to 3.3 ms less than shadow maps in motion, 3.5 to 7 ms more at rest; 95 MB |
| Ray-traced direct light | lit room, torch cave, market of 77 lamps, Radeon 8060S | rays 2.7, 5.9 and 7.4 ms; the market's world pass 4.0 → 1.2 ms, and no 512 MiB of shadow maps |
| the same, with global illumination | the market, RTX 4090 | 6.0 ms in motion (maps 6.3), 5.7 at rest (maps 5.5) |
| Ray-traced reflections | a pond filling the view; wet paving under 77 lamps, Radeon 8060S | 0.9 ms; 3.4 ms |
| Global illumination | CraftSurvive at 2560×1440 and DLSS quality, RTX 3080 | rays 2.4 to 7.5 ms, Ray Reconstruction 6.8 ms; at full size 5.5 to 16.5 and 13.5 ms; 92 MiB |
| Voxel debris as volumes | voxel corridor in sustained fire | a frame with and without: 49 and 12 ms on a GTX 1050, 176 and 60 ms on an Intel HD 630 |
| Distant cubes | woods of 6.25 cm cubes, RTX A4500 | 14.7 ms a frame with every cube, 6.7 ms at 2 pixels |
| the same | woods 500 m deep, Radeon 8060S | 20.5 ms and 60 GB with every cube, 5.2 ms and 0.9 GB at 2.4 pixels |
| Surface relief | hall of 6.25 cm cubes, Radeon 8060S | 0.6 to 0.8 ms, 1.4 ms with 4× MSAA |
| Cloth simulation | skirt of 2,300 points and cloak of 1,600, any resolution | 8 to 9 ms on an RTX 3080, 5.1 ms on a Radeon 8060S |
| Clustered lighting | RTX 3080 | binning 0.07 to 0.15 ms; eight ranged lights 0.4 ms (unclustered 1 to 1.3); Daggerfall's city with 1,229 lights 1.1 to 1.8 ms (unclustered 22) |
| GPU culling | hotel corridor, canyon, the meadow, RX 9070 XT | 0.5, 0.9 and 5.8 ms more |

[Occlusion culling](#occlusion-culling) has a table of its own.

## Occlusion culling

With the renderer setting `OcclusionCulling` (`RustyEngineProductOcclusionCulling`
in the product project, `RendererSettings.Set(... with
{ OcclusionCulling = true })`, or the player's video option *Occlusion
culling*), a world view skips the opaque parts and scattered copies hidden
behind nearer opaque geometry. The world layer's opaque parts are then
tested on the GPU (`culling.rs`): those in the frustum, from the CPU's list,
or with GPU culling on every one of the layer. Each world view runs three
steps before its world pass:

1. The cull selects the parts it found visible last frame that are inside
   this frame's frustum, and the view draws them depth-only at this
   frame's camera, at its world pass's size and samples per pixel. Only
   materials that keep every sample they cover occlude: a masked material
   never does, since the world pass may share its samples out differently,
   nor does one whose product shader has a `discard` or a caster stage.
   Lines, wireframes and scattered copies never occlude. A
   [voxel volume](voxel-bodies.md#on-the-screen) does, but for its cells
   with holes under MSAA, and its rays are walked once more for it.
2. That depth, each pixel's farthest sample, is reduced to a farthest-depth
   pyramid. Sampling as the world pass does, it keeps every opening a
   world-pass sample sees through, however narrow.
3. The cull tests each candidate against the frustum and the pyramid, and
   draws a part only when its bounds are not wholly behind the pyramid.
   The [scatter selection](vegetation-fields.md#occlusion) tests copies
   against the same pyramid.

A skipped part is hidden behind geometry the frame itself draws, so a turn,
a quick move, an origin rebase or a part appearing never shows a hole or a
part a frame late. A part coming into view is tested against what was in
view, and draws. Until a cull has marked any part (the first frame, or after
the part bounds grow), every opaque part in the frustum occludes. The
drawn parts keep the CPU list's order, so the picture is the one drawn
without the test. The shadows' lists and the backdrop are not tested.

**When it pays.** It saves GPU time where nearer opaque geometry hides much
of what is in the frustum and the frame waits on the GPU's world pass. It
costs GPU time for the depth pass and pyramid:

| Scene (RTX 3080, 1920×1080, 4×) | `world` without → with | the cull's passes |
| --- | --- | --- |
| Daggerfall city at noon (37k of 38k parts in view hidden) | 22.1 → 16.6 ms | 0.3 ms |
| the same, clustered lighting | 1.8 → 1.1 ms | 0.5 ms |
| CraftSurvive forest (123 of 678 hidden) | 11.6 → 10.9 ms | 0.2 ms |
| CraftSurvive open terrain (1 of 63 hidden) | 8.2 → 8.1 ms | 0.2 ms |

A [voxel volume](voxel-bodies.md#on-the-screen) is not traced again for the
depth pass: its rays are followed once, and that depth, the depth that traced
shadows and ambient occlusion start from and the world pass all begin at what
they met. In the voxel corridor, all volumes, at 1920×1080 and 4× on a Radeon
8060S, the depth pass takes 0.3 ms and the pyramid 0.3 ms of a 3.5 ms frame.

It also costs renderer CPU. A world view records its occlusion passes:
the selection, the depth pass, the pyramid, the test and, when it draws
[splat figures](splat-characters.md#how-it-draws), their own pyramid.
Each pyramid lies in one storage buffer and takes four dispatches (level 0,
then four levels a dispatch) over bind groups made once for its size. The
recording is a fixed cost, mostly wgpu's work in `encoder.finish()` and the
submit, about 0.02 ms a pass on a Ryzen 7 3700X. On that CPU with an RTX
3080 at 1920×1080, `examples/splat_crowd` takes 0.13 ms more a frame with
one figure and 0.14 ms more with 32. The depth pass's recording also grows
with the occluders it draws: the CraftSurvive forest above (436 of them)
takes 0.41 ms more, 3.24 → 3.65 ms.

With clustered lighting a city's world pass is already cheap, and the cull
roughly breaks even; in open country it is a small loss. Turn it on for
dense towns, interiors and walled places drawn without clustered lighting,
or where a frame is GPU-bound behind much hidden geometry.

`engine.renderer` and `rusty-scene-render` report the cost and the effect.
`gpu.passes` times each step on its own: `occluder-select`, the depth pass
`occlusion-depth` (the visible parts drawn a second time), the pyramid
`occlusion` and the test itself, `gpu-cull`. What the test saves shows in
the `world` pass. `gpu.gpuCulling` gives `occluded` (parts inside the
frustum left undrawn), `visible`, `occluders` (parts the depth pass drew)
and `candidates`, and `gpu.occlusion.parts` says that the opaque parts were
tested. A device without indirect draws tests only the scattered copies
against a depth of every opaque part, and one without compute refuses the
setting (`NoComputeShaders`).

## Feature gallery

How would this game look with a feature it leaves off? `rusty-scene-render
<snapshot> --gallery DIR [--width W] [--height H] [--frames N]` draws the
snapshot as it is, then once per renderer feature it leaves off or below its
top quality, each turned on at its Engine default:

- the [video options](renderer-settings.md#video-options) catalogue's
  features: render scale 1, 4× antialiasing, shadows, backdrop shadows, no
  shadow budget, each ambient occlusion mode not drawn, low volumetric fog,
  clouds and screen reflections, clustered lighting, GPU culling and
  occlusion culling (vsync and occlusion strength and radius are tuning,
  not features);
- indirect light, when the scene has no probe volume: one 48×24×48 m around
  the camera, labelled as a stand-in, since a game places its own;
- everything on together.

The list comes from the catalogue: each entry's `gallery` experiment names
the values to try (in turn, each that would turn the feature on or up from
the scene's own; for alternative paths, such as the two occlusion modes, each
the scene is not on), the one "everything on" takes, a setting it needs on
(the shadow budget needs shadows), and what the scene must hold. Volumetric
fog lights the scene's fog, so a scene without any gets a stand-in haze,
labelled. Volumetric clouds draw only what a product sets up, so their image
is labelled "needs product setup". A feature added to the catalogue with its
experiment joins the gallery with no gallery change. Each variant renders in its own process (20 timed frames unless
`--frames` says otherwise), so its GPU timings are its own. `DIR` gets each
variant's image and report, `sheet.png` (every image labelled with its
frame-time change and the share of pixels it changed by more than 2 levels,
or "no visible change"), and `gallery.md` and `gallery.json` with the frame
times, the GPU passes that rose most, refusals and notes. A feature with no
visible change in a scene (GPU culling, clustered lighting, distance-field
occlusion in a mesh room) shows only its cost.

Live, `engine.renderer.gallery <directory> [width height]` snapshots the
current view into `<directory>/scene.rscene` and starts the same gallery with
the `rusty-scene-render` beside the host, writing its log to
`gallery.log`; the game keeps running while it draws.

## Graphics memory

`engine.renderer.memory` (live debug, desktop hosts) says what the renderer's
device holds at that moment. It costs nothing until it is asked.

- `allocatedBytes`: what buffers and textures take. Compare this between two
  visits to a place.
- `reservedBytes`: the blocks they lie in, as taken from the driver. This, not
  `allocatedBytes`, is about what `nvidia-smi`, `amdgpu`'s `fdinfo` or a task
  manager counts. Blocks are 16 MB, and what is larger has its own. A block
  goes back to the driver only once nothing lies in it, so a place that was
  left can keep some with something small in them.
- `labels`: bytes and count for each label, largest first.
- `blocks`: each block's bytes, the bytes in use and how many things lie in
  it, the block with the most unused bytes first.

What was let go is given back with the frames that follow, so draw a few before
reading (`engine.renderer.frame settled`, then some of `engine.renderer.frame`).
Vulkan and DX12 keep this count; the command says so on a backend that does not.

## Repeatable baseline artifacts

The baseline tools retain raw samples and repeat runs. Measurements are
report-only; increases are candidates for investigation, not statistical proof
of a regression. There is no machine-independent CI timing gate, and no
baseline artifact is currently recorded in the repository.

CPU/service/voxel lanes (release builds):

```sh
./scripts/run-cpu-performance-baseline.sh /tmp/engine-cpu-baseline workstation-release
```

This repeats the service/C#/HTTP probes three times and adds three runs each
of deterministic 32³ sculpted and 40³/56³ noisy/carved DC meshes. The voxel
timing covers `mesh_scalar_samples` only; constructing the scalar field is
outside the timed region. Output geometry counts and seeds are retained. It
does not measure gameplay generation, erosion, or collision construction.

Compare artifacts from the same execution environment and workload:

```sh
node scripts/performance-results.mjs compare BASELINE.json CANDIDATE.json
# Only after choosing a workload-appropriate policy:
node scripts/performance-results.mjs compare BASELINE.json CANDIDATE.json --fail-percent 20
```

The comparison reports median/p95 changes and spread between complete runs.
A different environment label, host CPU/OS/Node, runtime or workload
configuration, or a missing lane produces an incompatible result, not a pass.
Exit 2 means incomplete/incompatible; exit 1 means the optional regression
policy failed (or the command failed). Without a threshold, compatible measured
increases remain report-only, exit 0. Repeat suspicious runs on an otherwise
idle host before selecting a threshold.

Artifacts identify the capture host's CPU/OS/Node and Git revision/dirty
state. Use a stable explicit environment label for each machine and build
configuration.
