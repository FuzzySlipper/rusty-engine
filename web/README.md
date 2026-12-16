# Browser host

`web/` builds the Engine for a browser as two modules in one worker: a C#
product (its assemblies, the .NET browser runtime (Mono) and the Engine's
product-call library linked into one Emscripten module), and the renderer on
the browser's WebGPU, which draws what the product's calls commit. It is its
own Cargo workspace, outside the root one, so no desktop build, test or CI
job needs a Wasm toolchain.

- [`host`](host) (`rusty-web-host`) is the browser driver. It supplies what a
  page has (the product's bound table, a clock, input) to
  [`csharp-product-core`](../rust/crates/csharp-product-core) through the same
  scheduler step the desktop host loop calls
  (`product_host::advance_realtime_with_input_and_publish`), and hands back
  what those calls publish. It decides nothing about when a product updates,
  settles, rebaselines or publishes. Its renderer output
  (`host/src/renderer.rs`) is the renderer module. [`host/driver.mjs`](host/driver.mjs)
  is the same exports as a page's script calls them, with the page's frame
  loop.
- [`renderer`](renderer) (`rusty-web-renderer`) is
  [`render-wgpu`](../rust/crates/render-wgpu) on WebGPU, in a dedicated
  worker that owns an `OffscreenCanvas`. It draws a product's committed calls
  or a scene snapshot (`engine.renderer.snapshot`) and reports what the
  renderer says about the device and the frames.
- [`wire`](wire) (`rusty-web-wire`) is what crosses between the two: a
  committed call's changes and state one way, the renderer's readouts the
  other.
- [`fixture`](fixture) is the Gameplay Time fixture
  ([`fixtures/csharp-gameplay-time`](../fixtures/csharp-gameplay-time)) as a
  browser module, with a worker that drives it, a page that runs it on the
  browser's clock, and a check that runs both in headless Chromium.

This is experimental: there is no product UI, sound, saves or packaging, so
a product cannot ship on it yet. Chromium is the only browser it is checked
in.

## What a page calls

The module exports the driver's C functions (`host/src/exports.rs`,
`host/src/renderer.rs`); `host/driver.mjs` wraps them for a worker. The
product's C# `Main` copies the staged Product into the module's file system
and calls `rusty_web_product` with the generated `ProductExports.BindV1`,
which reads the manifest and creates nothing. The page's worker then calls:

| Export | Does |
| --- | --- |
| `rusty_web_renderer_options(&bytes, &len)` | What the product's renderer starts from: the manifest's renderer settings and default light rigs, for `Scene.start`. |
| `rusty_web_start()` | Creates the product and attaches the page. |
| `rusty_web_input(json, len)` | Queues input: the runtime-input wire array the desktop host's input route takes. |
| `rusty_web_observe(ms)` | One observation of the page's clock. Queued input is delivered and realtime advances. |
| `rusty_web_lifecycle(op)` | Pause (0), resume (1), shut down (2). |
| `rusty_web_take(&bytes, &len)` | What the calls answered since the last take, as JSON: `page` holds the outputs the desktop event stream carries (binding, baseline markers, UI projections); `receipts` holds each call's typed result in order with the range of `page` it published; `renderer` counts what left for the renderer module and what encoding it cost; `refused` and `error` report failures. |
| `rusty_web_stop()` | Destroys the product. |

A receipt is the answer the desktop host gives a page's request. An input or
an operation the runtime did not take is a receipt with `accepted` false, a
code, a diagnostic and the binding that replaces a stale one, so a page can
say that a command was lost without sending it again.

## From the product's calls to the canvas

The desktop host hands its renderer each committed call as a value
(`render_wgpu::CommittedCall`). Here the product module queues the same call
as bytes and the worker's script carries it across (`link` in
`host/driver.mjs`):

| Export | Does |
| --- | --- |
| `rusty_web_renderer_report(bytes, len)` | Tells the product module what the renderer observed (`Scene.report`): the settings readout, deferred preparation and mesh inspections, each only when it changed. The first call attaches the renderer, and belongs before `rusty_web_start` so that the product is created with the renderer's settings readable, as on desktop. Without it the renderer publications stay in `page`'s calls. |
| `rusty_web_renderer_take(&bytes, &len)` | The next queued message for `Scene.message`: a committed call, a complete baseline for a renderer that starts over, or a change of the simulation's step or hold. |
| `rusty_web_renderer_resource(held, identity, len, &bytes, &len)` | A resource's bytes as the call numbered `held` left them. The renderer module calls it through `rustyHost.resource` when its scene applies that call, and `rustyHost.release` when it has. |
| `rusty_web_renderer_release(held)` | Lets go of that call's resources. |

Each call keeps the resources it was committed with until the renderer has
applied it, so a resource the product replaces or releases before the next
frame still draws as that call left it. Messages are CBOR
(`wire/src/lib.rs`): JSON has no number for a float that is not finite, and
one such value would stop a whole call. Nothing here goes through the
driver's session, so the renderer reads resources while no driver call runs.

`run` in `host/driver.mjs` is the page's frame loop: each animation frame
reports, observes the page's clock, takes what was published, hands the
renderer its messages and draws. It submits no frame while the GPU has not
finished the one before, which is where a first frame's pipelines compile;
the product goes on being observed meanwhile.

Not carried yet: landmarks, video playback facts, ghost plates, the
renderer's statistics and presentation readouts, captures, debug commands
and sound.

## The renderer module

`Scene.start(canvas, options)` (`renderer/src/worker.rs`) makes the device
for the canvas and builds a `SceneDriver` for a product's calls;
`message(bytes)` takes one and `report()` answers what the renderer
observed. `Scene.open(canvas, snapshot, choices)` instead rebaselines the
driver from a snapshot, as `rusty-scene-render` does on desktop; `choices` is
a JSON object of player settings by id. Either way `draw()` draws a frame to
the canvas and `readout()` returns the adapter, the settings the device
refused, the timed passes and the ops the renderer skipped.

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
world moves only while W is held), nothing was refused or failed, a key from
a binding the runtime no longer has was answered as not taken, and pause,
resume and shutdown were accepted. Otherwise it lists what differed.

The renderer needs none of the .NET toolchain:

```sh
cd web
cargo build --release --target wasm32-unknown-unknown -p rusty-web-renderer
wasm-bindgen --target web --out-dir renderer/pkg \
    target/wasm32-unknown-unknown/release/rusty_web_renderer.wasm
cd fixture
node run.mjs --chromium <chromium executable> --renderer --out <directory>
```

With `--renderer` the fixture's worker starts the renderer module beside the
product and draws every observation at 1920×1080. The check then also asks
that the picture changed exactly when the step did, that a renderer handed
its calls only after the product was shut down and destroyed draws the
attached world the same, and that on the page's own frame loop
([`fixture/live.html`](fixture/live.html)) the step stands, runs while W is
down and stands again. `--serve` serves that page for a browser with WebGPU
instead of checking anything.

A snapshot draws without a product:

```sh
cd web/renderer
node run.mjs <snapshot.rscene> --out web.png
```

`renderer/run.mjs` serves the page and the worker to headless Chromium
(WebGPU on Linux needs `--enable-unsafe-webgpu` and Vulkan, which both
scripts pass), draws the snapshot for `--frames` frames at 1920×1080 and prints the first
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

- **Outputs.** Sound, the window, render-output and capture jobs, video
  options and the inspection views live in `csharp-product-runtime`. The
  browser's only output is the renderer module, and the driver exports no
  debug command route.
- **The Product manifest reader.** `rusty-product-host` maps `product.json`
  to a runtime configuration in its binary. The driver reads the fields it
  needs itself (content root, fixed step, intents, cursor mode) and ignores
  physical input mappings. The `renderer` block is the exception: both
  hosts read it with `csharp_product_core::manifest`.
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
