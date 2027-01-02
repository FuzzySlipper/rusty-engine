# Engine architecture

Rusty Engine hosts an ordinary C# product. The product decides game
meaning; the Engine guarantees reusable mechanisms and integration.

## Ownership flow

```text
C# product application and state
  │  product rules, orchestration, content meaning, policy
  ▼
Rusty.Engine safe services and optional managed helpers
  │  generated contracts/values plus product-side composition helpers
  ▼
Rusty.Engine native bridge and C ABI function table
  │  compiled interop and service implementations, copied values, borrowed results;
  │  a small generated product export selects the product and its debug catalog
  ▼
Rust Engine services and runtime host
  │  lifecycle, input, renderer, spatial mechanisms, content, persistence
  ▼
render-wgpu frames: a native desktop window, or streamed to a browser page,
with the product's TypeScript DOM UI over them
```

The arrows describe a cooperation boundary, not a hierarchy of game authority.
C# does not need to imitate Rust. Rust mechanisms remain upstream so a product
does not grow its own renderer, platform host, resource loader, or native ABI.

## Source owners

| Layer | Current owner | Source of truth |
| --- | --- | --- |
| ABI declarations | Rust | [`csharp-engine-abi`](../rust/crates/csharp-engine-abi) defines the C ABI and named function tables. |
| Concrete Engine bridges | Rust | [`csharp-engine-services`](../rust/crates/csharp-engine-services) implements ABI-backed named capabilities. |
| Dynamics bodies, ropes and ragdolls | Rust | `svc-collision::DynamicsSolver` keeps one live Rapier world per Dynamics world (bodies, static colliders, rope joints, limited joints) and changes it in place; a body may be made of several shapes; a voxel body collides with its own cells, and an edit changes its live collider and turns each piece that came loose into a body of its own; it builds ragdolls from bone descriptions and evaluated joint placements. The Dynamics bridge maps generated handles onto it, owns chains and ragdolls, and binds Spatial collision scenes. After each step a ragdoll places its instance's bones as world-space pose overrides through the Animation bridge, and a soft body that moved reshapes its appearances' retained mesh. See [rope physics](rope-physics.md), [ragdolls](ragdolls.md) and [soft bodies](soft-bodies.md). |
| Impact sounds | Rust | `svc-impact` tells blows, slides and rolls from what rests, gathers them into a few places and makes each material's sounds; it knows no solver and no mixer. The Dynamics bridge hears the contacts of a listened world's steps, the Impacts bridge finds what each side is made of and commits the places with the call, and `render-audio` plays a place as a source of its own. It makes a blast's bang from its energy too: the Blast bridge commits what went off, and the mixer has it heard as its front gets to the listener. See [the sound of what touches](impact-sounds.md) and [blasts](blast.md#what-is-heard). |
| Voxel bodies | Rust | [`svc-volume`](../rust/crates/svc-volume) holds destructible voxel objects (`VoxelBody`: a small dense grid with a pose, support cells and a revision each for pose, material and occupancy) and commits edits to them. Each commit leaves one `VoxelBodyEdit`, the record physics and every renderer read for what changed; the bodies hold what is there now. `engine-spatial` takes a body out of a voxel scene and finds where its cells go when it settles back. The VoxelBodies bridge owns the product's bodies, puts them in the Dynamics bridge's worlds, and shows them through `render-projection`: `VoxelBodyLook` is what every way of drawing takes, and the bridge brings the drawing up to date once as each call ends. See [voxel bodies](voxel-bodies.md). |
| Retained graphics intent | Rust | `render-presentation::PresentationWorld` owns the committed graphics graph, snapshots, and publication revision. Existing appearance and voxel projectors feed typed changes into it. |
| wgpu realization | Rust | [`render-wgpu`](../rust/crates/render-wgpu) applies `PresentationWorld` deltas to typed GPU tables and renders offscreen (with readback) or to a window surface. It is the only crate that may depend on wgpu. Its node table is a derived GPU-side twin, not a second retained world. It holds only what encoding a view needs, it is crate-private, and no other crate reads it. It draws animated meshes in the poses the Engine evaluated for them (`SetEvaluatedPose`) and evaluates none: it skins a pose on the GPU (`skin.rs`, a compute pass before anything else the frame draws) when a new one arrives and a frame draws, and composes each node's world matrix through its parents, a joint-attached child at its parent's evaluated joint, in one pass over dirty subtrees. Other consumers take positions from `PresentationWorld::entity_world_position`, which places a joint-attached child at its parent node. Its `SceneDriver` holds the committed scene for both outputs: the runtime hands each committed call's renderer changes to it, and the stream's render thread or the desktop window applies them and draws it (below). render-wgpu depends only on animation-pose, render-model, render-host-contracts, render-presentation, render-shaders, render-video, svc-ground-marks, svc-heightfield and svc-ocean, so the runtime, its host and its publications never enter it (`dependency_boundary_check.py`). It is the only renderer. It draws the primary views at a render resolution and brings them to the output's through a selectable upscale stage (bilinear, the Engine's TAAU, or DLSS in a build with the `dlss` feature), drawing jitter and a motion target for a temporal one ([renderer settings](renderer-settings.md#renderer-settings)). It also owns the renderer's compute passes (culling, light clusters, ambient occlusion, volumetric fog and others): their pipelines, buffers and place in the frame. A kernel checks the adapter's compute limits and refuses cleanly, the frame presents without it, and `gpu.passes` times every compute and render pass ([renderer statistics](performance.md#renderer-statistics)). |
| The sea | Rust | [`svc-ocean`](../rust/crates/svc-ocean) is the one definition of a sea's waves: spectrum, bands, phases, coordinates, changes of conditions and the shore's calming. Gameplay evaluates it on the CPU (`svc-ocean`'s keyframes, prepared by a worker in `csharp-engine-services`; [oceans](ocean.md)) and `render-wgpu` on the GPU, and both are tested against its direct sum. |
| Heightfield ground | Rust | [`svc-heightfield`](../rust/crates/svc-heightfield) is the one definition of a heightfield tile's surface: its normals, diagonals, morph targets, level and triangles, and a ray against them. The picker (`svc-mesh::heightfield_tiles`, which decides what draws) and `render-wgpu` both take it from there. See [heightfield terrain](heightfield-terrain.md). |
| Marks in soft ground | Rust | [`svc-ground-marks`](../rust/crates/svc-ground-marks) is the one store of what was pressed into soft ground: presses, rims, slumping, filling, and the bytes of a save. `csharp-engine-services` keeps the stores and says into the scene which one is shown and which of its tiles changed; `render-wgpu` keeps those in the terrain pages and draws them. See [ground that takes marks](ground-marks.md). |
| Cube faces | Rust | [`svc-cube-faces`](../rust/crates/svc-cube-faces) is the one definition of a mesh of cubes: a face in eight bytes, and the vertices, tile coordinates, shade and triangles it stands for. The mesher (`svc-mesh`) writes the faces, a voxel scene and the renderer share them, and whoever needs triangles expands them. |
| Animated mesh glTF | Rust | [`asset-import`](../rust/crates/asset-import) owns admission and every Engine-visible fact, [`animation-pose`](../rust/crates/animation-pose) is the one pose evaluator, and [`render-wgpu`](../rust/crates/render-wgpu) `glb.rs` only realizes the admitted bytes. See [who reads an animated mesh](skeleton-poses.md#who-reads-an-animated-mesh). |
| Parts rigs | Rust | [`animation-parts-rig`](../rust/crates/animation-parts-rig) reads rig-c's documents and poses them; the services keep a player per rig node and pose it once as each call settles; render-wgpu draws the posed pieces. See [how a rig is posed and drawn](parts-rigs.md#how-a-rig-is-posed-and-drawn). |
| Shaders | Rust | [`render-shaders`](../rust/crates/render-shaders) holds the standard shader's WGSL modules and composes them (naga_oil, only here) into the modules render-wgpu makes pipelines from, with each material's compiled features and any product shader. Compute kernels are modules here too and import the same `rusty::` modules. The modules the renderer makes for itself, the same in every game, are composed as render-wgpu is built (its `build.rs`, from the list in `src/shaders/own.rs`) and read at a start; one the list lacks is composed as it is wanted, on the thread that draws. The world's shaders leave out what a scene with nothing outdoors has no use for (`Features::INDOORS`, `open_air.rs`), until the first of it. render-wgpu composes a product's `.wgsl` on its preparation workers when a material uses it, never where a call is applied or a frame drawn, and a shader error names its file and line in the renderer's skipped ops. |
| Voxel volumes | Rust | A voxel body can be drawn from its cells without a mesh. [`render-model`](../rust/crates/render-model) `voxel_volume.rs` retains the cells and applies edits to them, so a snapshot holds the carved volume; [`render-projection`](../rust/crates/render-projection) `voxel_volume.rs` turns a `VoxelBody` and its edits into those operations; [`render-wgpu`](../rust/crates/render-wgpu) `volumes.rs` stores the solid tiles in shared 3D textures and draws each instance as one box, whose fragments walk the grid (`rusty::volume`). A volume casts and receives shadows, takes decals and writes its own depth. It is in the ray scene as a box whose cells a ray walks by the same code; it is not in the indirect light's bake, which traces triangles. |
| Voxel body meshes | Rust | A voxel body can also be drawn as cube meshes. [`render-projection`](../rust/crates/render-projection) `voxel_body_mesh.rs` keeps a group at the body's pose and, under it, a static mesh for each block of 16 cells a side that shows a face, or one for all of a body of 32 or fewer a side. An edit meshes only the blocks that read a changed cell, up to eight at a corner, and a move sends the group alone. The blocks take the materials, shadows, decals and lights any static mesh does. Each is in the ray scene too, where a new mesh's structure is built in the first frame that draws it, until a frame brings more than about a million triangles or 64 new meshes. |
| GLB export | Rust | [`render-export`](../rust/crates/render-export) writes a `RenderOutput` job's frozen frame as binary glTF, on the CPU. It takes the built-in geometry, mesh streams, decoded GLBs and slot colours from `render_wgpu::cpu`, so an export holds what is drawn; those values cross as plain arrays. render-wgpu writes no documents: the boundary check refuses `serde_json` there. |
| Math vocabulary | Rust | Engine value types are plain arrays and the small f32 [`core-math`](../rust/crates/core-math) types. World-space spatial work is f64 and uses nalgebra through parry and rapier inside `svc-collision` and `svc-implicit`. glam belongs to `render-wgpu`, which needs f32 column-major matrices for GPU rows, and to `animation-pose`, the evaluator it shares poses with; `scripts/dependency_boundary_check.py` refuses it anywhere else. Conversions between Engine arrays and glam go only through `render-wgpu/src/convert.rs`. |
| Work a call shares out | Rust | A call that waits for its own work splits it with [`core_threads::share` or `each`](../rust/crates/core-threads/src/lib.rs): the caller takes piece after piece, standing helpers join when they get a turn, and it waits only for pieces a helper has begun. Threads started per call, or a pool the caller must wait for, hold the update up for as long as other programs keep the processors. A thread that builds for long calls `run_without_boosts` first: Windows would put it level with the update for some 30 ms each time it is woken. Work of some hundred short pieces in a row, as a step of a blast is, leads a [`crew`](../rust/crates/core-threads/src/crew.rs) of its own threads: they look out for the next piece and never give their processor away while they wait, as Rayon's do. |
| Desktop window | Rust | [`desktop-shell`](../rust/crates/desktop-shell) opens the native window, presents `render-wgpu` to its surface, and composites the product UI rendered by Servo (or Chromium, CEF) over it. It draws with Vulkan on Linux and Windows, and on Windows with DX12 where Vulkan makes no device. See [desktop shell](desktop-shell.md). |
| Streamed frames | Rust | [`render-stream`](../rust/crates/render-stream) draws render-wgpu's `SceneDriver` offscreen on its own thread while a viewer watches, answers on-demand frame requests, and JPEG-encodes frames (the only crate that may depend on the encoder). `product-host` serves them at `/__rusty/product/runtime/frames`. |
| Runtime serialization | Rust | [`product-host-contracts`](../rust/crates/product-host-contracts) is what a runtime and its host say to each other, on every host; `product-host` is the desktop's HTTP server over it. Its `RuntimeSession` is a mutex around one runtime instance, held so a runtime call and its output handover happen in one ordered scope. Its `scheduler` module holds what one observation of the host's clock does in each schedule state (`observe_and_publish`) and the order a page is shown a call's results in; the desktop host's loop and the browser host's module both call it. |
| Runtime publications | Rust | `product-host-contracts`'s `publication` module carries typed graphics, presentation, UI, and baseline facts. The runtime's renderer and audio output apply them in process; the host sends the browser shell only its binding, baseline markers and UI projections. Input acknowledgements and the runtime readout remain host observations. |
| Runtime diagnostics | Rust | `runtime-diagnostics` owns bounded events, cursors, coalescing, and raw update attribution. The product host attaches its file/stderr writer to the shared sink. |
| Binding generation | Engine tooling | [`generate-csharp-native-bindings.sh`](../scripts/generate-csharp-native-bindings.sh) runs cbindgen, ClangSharp, and the binding generator. |
| Safe C# contracts and native bridge | Generated and handwritten C# | [`Rusty.Engine`](../csharp/Rusty.Engine) compiles the generated contracts, values, internal interop and service implementations from ignored `obj/Generated` output, plus the handwritten [`ProductBridge`](../csharp/Rusty.Engine/NativeProduct/ProductBridge.cs) that implements the product ABI table and lifetime. |
| Product bootstrap | Generated C# | [`Rusty.Engine.ProductGenerator`](../csharp/Rusty.Engine.ProductGenerator) emits only what depends on the product: a safe `rusty_product_bind_v1` export naming the product constructor, and the product's debug command catalog. It serves CoreCLR and NativeAOT alike. |
| Product calls | Rust | [`csharp-product-core`](../rust/crates/csharp-product-core) owns the bound product: admission, input delivery, call settlement, gameplay time, receipt order and publication. It is generic over a host's outputs (`RuntimeOutputs`), which is where a host realizes what the calls committed, and it compiles for desktop and for `wasm32-unknown-emscripten`. It also reads the product manifest's `renderer` block (`manifest`), which a renderer starts from on either host. |
| Desktop host | Rust | [`csharp-product-runtime`](../rust/crates/csharp-product-runtime) loads the product (CoreCLR or NativeAOT), owns the process, and supplies the outputs: renderer, sound, window, render-output and capture jobs, inspection. |
| Browser host | Rust and C# | [`web/host`](../web/host) drives the same core with a page's clock and input, linked into the product's .NET browser module, and [`web/renderer`](../web/renderer) is `render-wgpu` on WebGPU in the same worker, drawing the calls the product commits. [`web/sound`](../web/sound) is `render-audio` in a worker of its own, playing what `csharp-product-core` decides there as on a desktop. [`web/page`](../web/page) mounts the product's UI over that canvas with the desktop page's browser host, on a transport to the worker in place of the HTTP routes. `rusty build --web` assembles a product's page from the pair's web pack ([a product's page](../web/README.md#a-products-page)). |
| Product unit tests and tools | Rust and C# | [`csharp-engine-test-host`](../rust/crates/csharp-engine-test-host) exports the same `EngineServiceSet`, headless and in process, as `librusty_engine_test_host.so` (`rusty_engine_test_host.dll` on Windows) in the runtime pack; `Rusty.Engine.Testing.EngineTestHost` loads it for a product's test project or tool executable. It adds no rule of its own. |
| Product logic | Downstream C# | The product implements the generated `IEngineProduct` contract and owns its own state and code organization. |
| UI and host/backend implementation | TypeScript/host | DOM UI and explicit Engine host/backend work only; not downstream gameplay ownership or game-rendering substitution. |

The generated ABI surface is deliberately a capability surface, not a claim of
full source-level Rust API coverage. Its current shape is defined by the Rust
ABI crate and binding generator; use current Den coverage guidance for
planning, rather than copying a volatile service table into this document.

Named capabilities should expose composable Engine mechanisms to trusted C#
callers. A convenient helper or authored-content route must not be the only
way to select facts that an underlying mechanism already supports. Keep
resource ownership, retained state, and realization in the Engine while
providing direct typed operations for those facts. Defaults should guide
ordinary use without silently overriding an explicit caller selection.
Missing bindings and restrictive adapter policy are upstream gaps, distinct
from genuinely new Engine mechanisms; exposing every implementation detail
is not the objective.

Apply the same distinction to failures. A failing Engine operation returns its
status and diagnostic to C#, and that is its only consequence: a product that
catches `EngineCallException` continues normally.

A product call is not a transaction. Engine services change their state
directly while the product runs, and there is no rollback. When a C# exception
escapes a callback (or the Engine fails while finishing the call's renderer
work), the runtime keeps everything the call did, publishes it, and logs the
full exception with its stack trace. It then moves the lifecycle to `Faulted`:
simulation stops, the product stays loaded for inspection, and renderers get a
fresh baseline. `Resume` continues the same product and `Restart` resets it.
A runtime error never ends the host process; the supervisor restarts the
runtime only when the process itself dies (see *Packaging and development*).

## Trusted runtime resource delivery

Engine-owned resource delivery trusts the supplied identity and bytes. Browser
loading and renderer admission do not rehash bodies or repeat format checks;
the consuming decoder handles the format. Resource buffers are immutable by
contract and may be borrowed. Copy only where an API needs its own storage
(for example, audio decoding that detaches its input) or an exact buffer range.
Build/import content identity and cache invalidation remain separate concerns.
Add runtime verification only for a concrete identified requirement.

- What admission perceives about trusted content is a warning in the runtime
  diagnostics, where the session log and playtest warning capture read it,
  and admission goes on. A service warns through
  `diagnostics::warn_on_admission`, once per staged or imported body. A
  refusal is for where going on would crash or corrupt memory.
- A resource's kind comes from what declares it (the API called, a glTF
  `mimeType`, a manifest field, a file extension, the store that wrote a
  file), never from its first bytes.
- No hash is computed to make a name. An identity an inventory or the SDK
  already states is used as written; a resource the Engine makes at runtime
  gets a plain unique name or counted id. The tool that stages or packs
  content states identities, and the running product never hashes a content
  body; bytes a product supplies at runtime get a counted id and no digest.

## Lifecycle and data movement

1. The packaged Rust runtime loads the staged Product through CoreCLR during
   ordinary development, or through its NativeAOT module during an explicit
   fidelity/release check, and calls the same generated versioned bind.
2. That bind verifies the exact SDK/runtime ABI identity before product
   construction. The generated bootstrap then constructs an `IEngineContext`
   from named safe Engine services, copies product content/input configuration,
   and creates the product with `ProductCreateContext`.
3. Rust sends lifecycle calls and update facts. The generated bootstrap copies
   input events into C# values and forwards `ProductUpdate` to the product.
4. The product uses named services to read or publish facts. Disposable C#
   handles own retained native resources. Every transient result is borrowed:
   a `Native*Result` with pointer/`_len` collections points into bridge storage
   that stays valid until the next call on the same service context. The
   diagnostics of a refused call's `NativeOperationErrorReceipt` lie in one
   receipt per thread that every service shares, so a native caller copies them
   before its next call on any service. The generated wrapper copies both
   before returning or throwing; there is no result handle or destroy call.
   A request's text and any stream whose C# layout differs from the native one
   are written into memory the calling thread keeps and the next call reuses;
   the rest are pinned where the product holds them. A call therefore allocates
   only what it returns.
5. The Engine turns admitted product presentation facts into its renderer
   state. DOM UI observes Engine-supported UI/projection paths and emits
   semantic input; it does not become a second game implementation.

The Engine fixtures exercise provider generation, ABI, lifecycle, and both
loaders. They are not downstream product architecture or launch templates.

## Reconstructible presentation

C# selects presentation facts through named services. Rust commits the
resulting graphics intent into `PresentationWorld`, and `render-wgpu` realizes
it in the runtime process. Graphics snapshots preserve active handles and
resource dependencies, with a `presentation-world` continuation revision. The
runtime moves owned typed publications through operation settlement to its
renderer without cloning or readmitting already admitted payloads; the
renderer reads resource bodies from the committed services while it holds
them. A call whose renderer work was lost, or a world replacement, rebuilds
the renderer from the committed snapshot without calling the product.

A product call owns each service's state for its duration and hands it back
when it finishes, so a call's first write never copies the graphics or
`PresentationWorld` state. Idle settlement reuses retained Appearance effect
frames; audio/video cursors update separately. Render-output resource catalogs
are copied only for a requested capture. Explicit scene captures remain
independent snapshots.

`PresentationWorld` also commits the retained audio/effect baseline and stamps
auxiliary presentation deltas with the same revision as graphics. Named Rust
mechanisms admit their state; the ABI adapter supplies their copied snapshots.

Playback cursors advance from admitted Engine update facts. Audio baselines
resume loops and preserve paused or completed voices; direct sounds and emitter
creation bursts are not replayed. `render-audio` realizes audio where the
frames go ([recorded audio](recorded-audio.md#realization)): with streamed
frames it mixes in real time and the host streams the mix to the watching
pages; with a window, or `audio.output` `device-optional` or
`device-required` in `product.json` (`RustyEngineProductAudioOutput`), it
plays on the runtime's output device. A machine with no device then runs
silent after one warning, with no completions reported, unless the device is
required.
Continuous emitters restart their cosmetic simulation from their retained
descriptor. What an animated instance plays, its controller and its pose
controls stay with the services; the world and its baselines carry its
evaluated pose.

### Runtime outputs to the browser shell

The browser shell realizes no world. Each operation's outputs for the page
(its binding, the product UI projections, the runtime readout and scheduled
input results) become ordered output batches, each sent as one SSE event of
any size; there is no default byte or count cap and no fragmenting. A binding
opens a baseline that must complete within the same operation.

There is no output history and no resume. Every SSE connection starts from a
fresh complete baseline: a reload, a dropped connection, and a replaced runtime
all reconnect the same way. Each subscriber gets its own live queue from the
moment its baseline is captured. A subscriber that falls
`MAX_SUBSCRIBER_QUEUE_EVENTS` (256) events behind, or stops reading for the
750 ms write timeout, is closed, and the browser reconnects for a fresh
baseline; the page ignores incremental outputs until that baseline arrives.
SSE ids remain only as an output sequence, so a caller can wait until an
operation's outputs have been observed. Immutable host bundles and C# content
have no default file/count/aggregate byte quotas.

Every shape that crosses to the browser shell is declared once, in Rust:
- the outputs, operation results and requests;
- the product bootstrap and the input and UI projection wires;
- the diagnostics and telemetry;
- the Engine's own live-debug answers;
- the `RSF1` frame header.

ts-rs emits them into `render/packages/*/src/generated/contracts.ts`. The
TypeScript reads them as typed values and does not check their shape again: the
host is first-party, and the Rust decoders reject bad requests.
`product-host`'s `typescript_contracts_are_current` test fails while a
checked-in file differs from the Rust types, and
`scripts/generate-typescript-contracts.sh` rewrites them.

### Runtime-rendered output

The product manifest's `renderer.output` selects where the runtime's renderer
draws: `stream` (the default) streams frames to the browser shell, and
`window` presents to the [desktop shell](desktop-shell.md)'s native window
(`csharp-product-runtime/src/frame_output.rs`, render-wgpu's `SceneDriver`,
`render-stream`). The product project sets it with
`RustyEngineProductRenderOutput`, and `rusty dev --output` overrides it for one
launch. No environment variable selects Engine behaviour:
`scripts/test_architecture_checks.py` flags ordinary environment reads in the runtime, host,
renderer, shell and CLI crates beyond the platform's own (`PATH`, `HOME`,
`USERPROFILE`, `XDG_CACHE_HOME`, `DOTNET_ROOT`, `WAYLAND_DISPLAY`,
`WGPU_BACKEND`).

- **Runtime.** Each finished product call's frame, presentation and view
  composition publications are handed to the renderer as they are committed,
  complete: with the resource bodies they read (the services' shared body
  map), every entity's position, and the simulation step and held state the
  call left. Whoever takes the scene next (a frame, a capture, a snapshot or
  any other reading) applies everything handed over first, whole and in
  order, so a frame never shows a call's changes under the previous step and
  the update never waits on a frame. The renderer's readouts and facts are
  read beside the scene, as whoever last held it left them. Animation
  bounds and video facts reach the Engine through the ordinary
  realization feedback; animation completions come from the pose evaluation
  itself. In stream output the renderer draws when a change is
  applied and a viewer watches: every step while the simulation runs, once
  per change while it is paused or inspection time is held. With no viewer it
  still advances video on Engine time without drawing, so
  completions do not wait for a page. It takes the product manifest's default light rigs.
  Once a second it refreshes the renderer statistics C# reads with
  `Diagnostics.ReadRenderer`; `engine.renderer.status` shows the same.
- **Transport.** A viewer pulls frames one at a time:
  `GET /__rusty/product/runtime/frames?after=N&width=W&height=H&cssWidth=C`
  answers with the latest frame newer than `N`, or `204` after a second. Each
  frame is a 40-byte `RSF1` header (sequence, simulation step, size, format,
  held and video flags) and a JPEG (quality 80) payload;
  `product-host/src/frames.rs` is the format's source. A page states its
  size only when it attaches, resizes or regains focus, and its other
  requests leave the size out, so the most recently attached, resized or
  focused page owns the render size; it also reports its presentation
  again then. The renderer draws at the size last stated, and at its pixel
  ratio (`W / C`): labels, pixel-sized sprites and particle points are CSS
  pixels
  (`Renderer::set_pixel_ratio`). The desktop window uses its scale factor.
- **Browser.** `product-bootstrap.json` carries `renderer.output`. The
  runtime-pack shell (`product-browser-host` over `application-host`) owns the
  Engine canvas: with `stream` it paints the frames under the unchanged
  product UI and marks the canvas with `data-rusty-frame-sequence`, `-step`,
  `-held` and `-video`; with `window` it leaves the page transparent over the
  native window. The canvas stays the focus, pointer-lock and input target.
- **Facts and their picture.** The Engine counts the product calls. The
  projections a call publishes carry its number (`update`), and so do the
  scene state it hands the renderer and each picture drawn from that. The
  page's `projection.shown` compares them: a streamed page with the number in
  the frame it shows, the desktop window's page by asking
  `GET frames/shown?update=N`, which waits up to a second for the window to
  present such a picture, and only while UI waits. A web build's page gets an
  update's facts with the frame that drew it.
- **Video.** The runtime renderer plays video clips into the frames and the
  window. A streamed frame a clip covers carries the video flag, and the page
  shows it above the product UI (z-index 1000) until a frame without it
  arrives. The clip's sound plays with the runtime's device audio.
- **Inspection.** The runtime renderer answers playtest inspection through
  Engine debug commands: `engine.renderer.camera` (read; set an observer pose
  that replaces every primary view's camera; `none` restores),
  `engine.renderer.drawing` (`continuous` or `on-demand`, which draws only on
  request) and `engine.renderer.frame` (draw one frame now; `settled` first
  waits for all that is still being prepared). A change draws a
  frame and the answer names its sequence and step; the page's
  `__rustyPlaytest` hook waits until the canvas shows that frame.
  `engine.renderer.presentation` describes the last drawn frame, with
  `frameSequence`, `simulationStep`, `held` and `observer`, and
  `captureCorrelation: "frame-sequence"`. Its `views.cameras` are the poses the
  frame drew from (motion sampled, or the observer's where it replaced a
  primary view's camera, marked `observer`, with `offscreenPose` for that
  camera's offscreen views); `views.sourceCameras` are the product's
  descriptors. The observer and drawing mode belong to the runtime, so every
  attached page sees them. A tool captures lossless frames at its own size,
  in either output and without resizing any viewer, through
  `GET frames/capture` ([presentation capture](presentation-capture.md)).
  `engine.renderer.snapshot <path>` writes the committed scene and its
  resources to a file that `rusty-scene-render` draws without the product.
  Held simulation time is the runtime's own. The renderer has no picking.

The public C# service is `Graphics`; `Appearance` remains a resource/fact name.
Facts can form a hierarchy, so equipment and layered visuals compose with
ordinary resources rather than feature-specific ABI calls.
`RuntimeAppearanceProjector` (`render-projection`) retains each object's last
fact, a parent/child index and the objects using each appearance. A batch of
changes resolves references, parents and joints and emits operations for the
named objects, plus any whose appearance or mesh definition changed. A
complete snapshot is an adapter over the same path. Descriptors, colours and
imported assets are validated once, where the services admit them; the
projection, the frames the Engine builds and the presentation world trust
them. Typed runtime mesh
admission copies C# triangle streams into retained Engine resources. Mesh
appearances reuse the existing material and static-mesh projection; explicit
resource release removes its canonical definition and GPU realization.

## Packaging and development

The Engine publishes two matched artifacts: an immutable `Rusty.Engine` SDK
package and a runtime pack containing `rusty`, `rusty-product-host`, and the
Engine-owned browser shell. A desktop runtime pack with the same ABI adds the
window host with both UI engines and Chromium's runtime; `rusty` fetches it on first use of window
output ([distribution](csharp-distribution.md)). The package makes the product project build its
own bind export and stages a loose Product directory from that build. `rusty dev` asks the package to stage that
directory, launches CoreCLR, and watches only the declared Product inputs.
A release packs the staged manifest, UI and content into one container file,
`product.rpak`, with the managed or native artifacts loose beside it
(`rusty build --pack`, [release container](csharp-product-project.md#release-container)).
The runtime reads a loose directory and a container through one reader
(`product_container::ProductSource`). `rusty dev` keeps loose files, so an
asset-only restage reloads in place without re-packing.

Packaged CoreCLR launches (`rusty dev` and a direct `rusty-product-host
--product … --loader coreclr`) and any `--supervised` or `--headless` launch run
two processes. The runtime uses the loader the launch selected, so a
supervised or headless NativeAOT launch runs its native module:

- A small **supervisor** binds the product listener and keeps terminal
  signals. It owns `rusty dev` replacement, one automatic restart after a
  runtime crash, the failure pause, and headless browser launch. It never
  relays product traffic.
- One **runtime** process (the selected loader, the Engine, the product, HTTP
  and SSE)
  runs in its own process group and serves that listener directly. Closing
  its stdin is the clean stop: the product is disposed before exit.
- On Windows the runtime inherits the listener's socket handle and loads its
  CoreCLR assemblies from a private copy in the temporary directory, because
  Windows keeps a loaded file from being replaced; `rusty dev` can then
  restage the Product while it runs.

`rusty dev` sends the supervisor commands on its stdin. After a full restage
it sends `replace-runtime`. After a UI-only or content-bundle-only restage it
sends `reload-assets`, which the supervisor forwards to the running runtime's
stdin; the runtime re-reads its staged UI and bundle inventory in place, with
no product restart. It then sends each attached page a `rusty-ui-reloaded` SSE
event, and the page calls `location.reload()`: a page keeps running the UI
module it loaded, and the `--headless` page has no one to refresh it. The
reloaded page attaches with a fresh baseline; the product keeps running. After
restaging live loose content it sends `reload-content` with the
content-relative paths; the runtime re-admits those files, and the product's
next update lists them. Pages are not reloaded.

Replacement stops the old runtime first, so persistence is never shared
between two incarnations, then starts the next one. While no runtime is
serving, the supervisor answers requests with 503: JSON for runtime routes,
and a page that refreshes itself for navigations. An open page's output
stream reconnects fresh, retrying through 503s. When the baseline comes from a
new runtime incarnation, the page calls `location.reload()` instead of
attaching: the new runtime may serve a different UI. A reconnect to the same
incarnation attaches the fresh baseline in place.

A direct launch stops with a named nonzero exit if its runtime crashes. Under
`rusty dev`, a second crash pauses until the next source restage. NativeAOT,
`--exercise` and `--performance-probe` run in one process.

Neither artifact contains product meaning. A Product repository does not carry
Engine JavaScript, generated bindings, a checked native bootstrap, or an Engine
Rust host. Selecting `--engine-source` is an explicit Engine-contributor
override that still uses the packaged contract; normal downstream development
never searches for an adjacent checkout.

## What stays out of downstream code

- Handwritten P/Invoke declarations, `UnmanagedCallersOnly` exports, raw
  function-table use, pointer ownership, and browser/native host adaptation.
- A custom renderer, retained frame format, browser canvas owner, TypeScript
  game renderer, or downstream TypeScript gameplay path.
- JSON invocation protocols, generic command buses, reflection/discovery
  frameworks, or policy/security layers at the trusted product boundary.

When a product needs a mechanism that current generated services cannot
express, name that mechanism precisely and create or link the upstream request.
Stopping there is preferable to a local substitute.

## Character tether ownership

The existing `CharacterControllerService` owns optional tether projection,
collision-swept correction and canonical motion continuation. Dynamics observes
body-local anchors on the live solver body, including mass, inertia and locked
axes. The character returns bounded equal-and-opposite reaction proposals; the
product applies them through `Dynamics.StepWithReactions` at its chosen update
order. A reaction is an ordinary impulse at the observed point, with no revision
check. Attachment selection, reel controls, consequences and presentation remain
product policy.
See [character tether use](csharp-lifecycle.md#character-tethers) and the
[bounded rope contract](rope-physics.md#kinematic-character-coupling).
