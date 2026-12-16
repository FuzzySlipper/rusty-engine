# Browser host

`web/` builds the Engine for a browser as two modules that are not yet
joined: a C# product (its assemblies, the .NET browser runtime (Mono) and the
Engine's product-call library linked into one Emscripten module), and the
renderer on the browser's WebGPU. It is its own Cargo workspace, outside the
root one, so no desktop build, test or CI job needs a Wasm toolchain.

- [`host`](host) (`rusty-web-host`) is the browser driver. It supplies what a
  page has (the product's bound table, a clock, input) to
  [`csharp-product-core`](../rust/crates/csharp-product-core) through the same
  scheduler step the desktop host loop calls
  (`product_host::advance_realtime_with_input_and_publish`), and hands back
  what those calls publish. It decides nothing about when a product updates,
  settles, rebaselines or publishes.
- [`fixture`](fixture) is the Gameplay Time fixture
  ([`fixtures/csharp-gameplay-time`](../fixtures/csharp-gameplay-time)) as a
  browser module, with a worker that drives it and a check that runs the
  worker in headless Chromium.
- [`renderer`](renderer) (`rusty-web-renderer`) is
  [`render-wgpu`](../rust/crates/render-wgpu) on WebGPU, in a dedicated
  worker that owns an `OffscreenCanvas`. It draws a scene snapshot
  (`engine.renderer.snapshot`) and reports what the renderer says about the
  device and the frames.

This is experimental: nothing carries a product's publications to the
renderer, and there is no sound, saves or packaging, so a product cannot ship
on it yet. Chromium is the only browser it is checked in.

## What a page calls

The module exports the driver's C functions (`host/src/exports.rs`). The
product's C# `Main` copies the staged Product into the module's file system
and calls `rusty_web_start` with the generated `ProductExports.BindV1`. The
page's worker then calls:

| Export | Does |
| --- | --- |
| `rusty_web_input(json, len)` | Queues input: the runtime-input wire array the desktop host's input route takes. |
| `rusty_web_observe(ms)` | One observation of the page's clock. Queued input is delivered and realtime advances. |
| `rusty_web_lifecycle(op)` | Pause (0), resume (1), shut down (2). |
| `rusty_web_take(&bytes, &len)` | What was published since the last take, as JSON: `page` holds the outputs the desktop event stream carries (binding, baseline markers, UI projections), `renderer` counts the frame, presentation and view publications, `refused` and `error` report failures. |
| `rusty_web_stop()` | Destroys the product. |

Renderer publications are only counted: nothing hands them to the renderer
module yet.

## The renderer module

`Scene.open(canvas, snapshot, choices)` (`renderer/src/worker.rs`) makes the
device for the canvas, builds a `SceneDriver` and rebaselines it from the
snapshot, as `rusty-scene-render` does on desktop; `draw()` draws a frame to
the canvas and `readout()` returns the adapter, the settings the device
refused, the timed passes and the ops the renderer skipped. `choices` is a
JSON object of player settings by id.

The renderer is the desktop's, built with `render-wgpu`'s `webgpu` feature.
What a browser changes is in a few places of that crate:

- **The device is made asynchronously** (`Gpu::for_canvas`), and nothing
  waits on it: a browser resolves a buffer map or an error scope only once
  the worker returns to its event loop. The readbacks that block
  (`Gpu::wait`) return nothing there: a capture is black, and a rebaseline
  or a snapshot there loses the fog field the renderer had evolved. A
  content-sized allocation the device cannot make is not refused as on
  desktop: the console names it, the renderer goes on, and what would have
  drawn with it draws nothing.
- **No thread starts**, so deferred textures and meshes are prepared on the
  drawing thread, and the indirect light volume, which bakes on a thread,
  does not bake: the console says so once, and the scene is lit without it.
- **Ray tracing is refused** (`NoRayQueries`): the ray scene builds through
  wgpu-hal on Vulkan.
- **Two readbacks are refused** (`NoBlockingWait`, in the readout as
  `skyIrradianceReadback` and `fogFieldReadback`): a browser hands a mapped
  buffer's bytes back only after the caller has returned to the page. The
  sky light's irradiance is not read for an indirect light bake, and the
  fog regions' cells are not read, so a renderer rebuilt for a rebaseline
  starts its fog regions at rest.
- **Multisampling is 1 or 4**: WebGPU has no other count, so `2x` is
  refused as `UnsupportedSampleCount`.
- **Shaders reach the browser as WGSL** with derivative uniformity
  diagnostics off (`shaders.rs`): the browser's compiler refuses a
  derivative under non-uniform control flow, which the desktop's does not
  check.
- **The canvas is drawn through an sRGB view**: a browser's canvas formats
  are not sRGB.

The device asks for wgpu's default limits as on desktop, which are WebGPU's:
eight storage buffers a shader stage.

## Toolchain

| Tool | Version used |
| --- | --- |
| Rust | stable, with `rustup target add wasm32-unknown-emscripten` |
| .NET SDK | 10.0, with `dotnet workload install wasm-tools` (Emscripten 3.1.56) |
| Binaryen | 132 or newer, for a Release link |
| Chromium and Node | for `fixture/run.mjs` and `renderer/run.mjs`; Playwright comes from `render/` |
| wasm-bindgen | the CLI at the version `web/Cargo.lock` names (0.2.129), for the renderer; with `rustup target add wasm32-unknown-unknown` |

The workload's own Binaryen (117) does not know the Wasm features stable Rust
declares, so a Release link's `wasm-opt` step fails with it. Give the build a
tool directory whose `bin/` holds the workload's LLVM tools and a newer
Binaryen's `wasm-*` tools, as `-p:EmscriptenSdkToolsPath=<dir>/`. A link at
`-p:EmccLinkOptimizationFlag=-O1` skips that step and needs no second
Binaryen.

## Build and check

```sh
cd web
cargo build --release --target wasm32-unknown-emscripten -p rusty-web-host
```

The driver is built with `-C panic=abort` (`web/.cargo/config.toml`, so run
Cargo from `web/`): the .NET module has no support for Rust unwinding. The
fixture links `web/target/wasm32-unknown-emscripten/release/librusty_web_host.a`,
where that command puts it; `-p:RustyWebHostLibrary=<path>` names another.
The fixture also needs the worktree's `Rusty.Engine.dll` and product
generator: `dotnet build -c Release` in `csharp/Rusty.Engine` and in
`csharp/Rusty.Engine.ProductGenerator`, after
`scripts/generate-csharp-native-bindings.sh`. The desktop-generated bindings
serve the browser unchanged.

```sh
cd web/fixture
dotnet publish -c Release -p:EmscriptenSdkToolsPath=<tools>/
node run.mjs --chromium <chromium executable>
```

`run.mjs` prints the worker's report and `PASS` when each of its eight
observations published the step and hold the desktop host publishes (the
world moves only while W is held), nothing was refused or failed, and pause,
resume and shutdown were accepted. Otherwise it lists what differed.

The renderer needs none of the .NET toolchain:

```sh
cd web
cargo build --release --target wasm32-unknown-unknown -p rusty-web-renderer
wasm-bindgen --target web --out-dir renderer/pkg \
    target/wasm32-unknown-unknown/release/rusty_web_renderer.wasm
cd renderer
node run.mjs <snapshot.rscene> --out web.png
```

`renderer/run.mjs` serves the page and the worker to headless Chromium
(WebGPU on Linux needs `--enable-unsafe-webgpu` and Vulkan, which it passes),
draws the snapshot for `--frames` frames at 1920×1080 and prints the first
frame's cost, the later frames' times and the renderer's readout. It exits 1
if nothing drew or the console took an error (the renderer reports a
device's errors there). `--choose id=value` sets a player setting as
`rusty-scene-render --choose` does, `--profile <dir>` keeps the browser's
shader caches between runs, and `--trace <json>` writes a Chromium trace with
the worker's CPU profile. The same snapshot through
`rusty-scene-render <snapshot> first.png --frames N --last-frame desktop.png`
is the picture to compare with: the first frames of a scene differ from its
later ones on either host.

## What the browser does not have

The driver reuses the product-call library whole. These pieces of the desktop
host are not in the browser build:

- **Outputs.** The renderer, sound, window, render-output and capture jobs,
  video options and the inspection views live in `csharp-product-runtime`.
  The browser runs the core on `()` outputs, and the driver exports no debug
  command route. The renderer module draws snapshots only.
- **The Product manifest reader.** `rusty-product-host` maps `product.json`
  to a runtime configuration in its binary. The driver reads the fields it
  needs itself (content root, fixed step, intents, cursor mode) and ignores
  physical input mappings.
- **The host loop and its routes.** The HTTP host, its mailbox, event stream,
  telemetry and live-debug routes are `product-host`'s desktop loop. A page
  calls the driver's exports instead.
- **Loaders and process lifetime.** CoreCLR and NativeAOT loading and the
  supervisor are desktop only. In the browser the product is part of the
  module.
- **Http and Session services.** Their crates do not build for Emscripten;
  every call to either refuses there (`csharp-engine-services/src/no_network.rs`).
- **The implicit-surface JIT.** Emscripten cannot run generated machine code;
  `svc-implicit` evaluates with fidget's VM there.
- **Threads.** The module is single-threaded: no thread can start. Content
  is read on the calling thread. A service that works on its own thread
  (deferred saves and resources, acoustics, water fields, navigation search)
  has not been run here.
- **Saves.** The module's file system is in memory.

Mono's interpreter calls a native function pointer through a thunk its build
makes per signature, and it finds signatures only in P/Invoke declarations.
The Engine table has a call shape no .NET runtime P/Invoke shares; the
fixture's `Program.cs` declares it (`rusty_web_signature`). A product that
reaches another uncovered shape aborts at that call until it is declared the
same way.
