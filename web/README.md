# Browser host

`web/` builds the Engine for a browser as three modules. Two run in one
worker: a C# product (its assemblies, the .NET browser runtime (Mono) and the
Engine's product-call library linked into one Emscripten module), and the
renderer on the browser's WebGPU, which draws what the product's calls
commit. The third is the Engine's mixer, in a worker of its own. It is its
own Cargo workspace, outside the root one, so no desktop build or test needs
a Wasm toolchain. In CI the pair workflow checks the workspace
(`verify-web`, [`scripts/verify-web.sh`](../scripts/verify-web.sh)) and builds
the web pack and opens a page made with it (`pair-web`).

- [`host`](host) (`rusty-web-host`) is the browser driver. It supplies what a
  page has (the product's bound table, a clock, input) to
  [`csharp-product-core`](../rust/crates/csharp-product-core) through the same
  observation the desktop host's loop makes
  (`product_host_contracts::observe_and_publish`), and hands back what those calls
  publish, in the order `product-host-contracts` gives a page on every host. It decides
  nothing about when a product updates, settles, rebaselines or publishes. Its
  renderer output (`host/src/renderer.rs`) is the renderer module.
  [`host/driver.mjs`](host/driver.mjs) is the same exports as a worker's
  script calls them, with the frame loop, and [`host/game.mjs`](host/game.mjs)
  is a product's game worker: both modules, driven on the browser's clock for
  a page. [`host/saves.mjs`](host/saves.mjs) keeps the product's saves
  ([below](#saves)).
- [`renderer`](renderer) (`rusty-web-renderer`) is
  [`render-wgpu`](../rust/crates/render-wgpu) on WebGPU, in a dedicated
  worker that owns an `OffscreenCanvas`. It draws a product's committed calls
  or a scene snapshot (`engine.renderer.snapshot`) and reports what the
  renderer says about the device and the frames.
- [`sound`](sound) (`rusty-web-sound`) is
  [`render-audio`](../rust/crates/render-audio), the desktop's mixer, without
  an audio device. [`sound/sound.mjs`](sound/sound.mjs) is the worker it runs
  in.
- [`wire`](wire) (`rusty-web-wire`) is what crosses between the modules: a
  committed call's changes and state one way and the renderer's readouts the
  other, and what is to be played one way and what was played the other.
- [`page`](page) is a product's page with no server behind it: the Engine's
  browser host mounts the product's own UI over the world's canvas, on a
  transport to the game worker in place of the local host's HTTP routes, and
  plays the mix.
- [`pack`](pack) is the browser project a product's sources compile in for
  its page (`rusty build --web`, [below](#a-products-page)) and the module's
  entry point.
- [`vendor/wgpu`](vendor/wgpu/RUSTY_PATCH.md) is wgpu with a browser's
  asynchronous pipeline creation, which no wgpu release has yet.
- [`fixture`](fixture) checks a page of the Gameplay Time fixture
  ([`fixtures/csharp-gameplay-time`](../fixtures/csharp-gameplay-time)) in
  headless Chromium: the page itself, a worker that drives its modules, and a
  page that runs them on the browser's clock.

This is experimental. A product's page is built with `rusty build --web`
([below](#a-products-page)); Chromium is the only browser it is checked in.

## What a page calls

The module exports the driver's C functions (`host/src/exports.rs`,
`host/src/renderer.rs`); `host/driver.mjs` wraps them for a worker. Each
one in the tables below is an Emscripten export of the module's project
(`EmccExportedFunction` in
[`pack/RustyEngine.Web.csproj`](pack/RustyEngine.Web.csproj), named with a
leading `_`). A module without one stops the page with a TypeError where it
is first called, so `host/driver.test.mjs` compares that list with the
driver's calls. The module's C# `Main` calls `rusty_web_product` with the
generated `ProductExports.BindV1` and where the staged Product is in the
module's file system (a page's `product.rpak`, which the game worker puts
there first), which reads the manifest and creates nothing. The manifest is read by the
desktop host's reader, `csharp_product_core::manifest`: the content root,
the fixed step, the input's intents, physical mappings and cursor mode, and
the renderer block mean here what they mean there. The page's worker then
calls:

| Export | Does |
| --- | --- |
| `rusty_web_persistence(root, len, lasts)` | Keeps the product's saves and the player's video options under this directory of the module's file system. `lasts` is 0 when the browser keeps nothing written there this time: each save fails, and a video option lasts for the session. Without the call the product's `Persistence` refuses, as on a desktop host started without a root. |
| `rusty_web_installed_content(dir, len)` | Resolves the product's relative container paths (`ProductContentBundle.OpenContainer`) in this directory of the module's file system, where the page puts the [containers it is given](#content-containers), as a desktop host resolves them beside the product. Called before `rusty_web_start`. |
| `rusty_web_renderer_options(&bytes, &len)` | What the product's renderer starts from: the manifest's renderer settings and default light rigs, with the player's video options over them, for `Scene.start`. |
| `rusty_web_start()` | Creates the product and attaches the page. |
| `rusty_web_input(json, len)` | Queues input: the runtime-input wire array the desktop host's input route takes. |
| `rusty_web_observe(ms)` | One observation of the page's clock, as the desktop host's loop takes one (`product_host_contracts::observe_and_publish`): a running product is handed its queued input and realtime advances; a paused one admits no step and is handed the input its UI queued; any other is left alone. Answers 2 for a product that faulted or was shut down: nothing changes until the page calls again. |
| `rusty_web_lifecycle(op)` | Pause (0), resume (1), shut down (2). |
| `rusty_web_debug(command, len)` | Runs one debug command, the text the desktop host's `debug/execute` route takes, after the queued input ([below](#debug-commands)). Its answer is the last `debug` receipt of the next take. |
| `rusty_web_debug_catalog()` | Names the debug commands there are, as the desktop host's `debug/catalog` route does: the last `debugCatalog` receipt of the next take. |
| `rusty_web_presentation(json, len)` | How the page presents the product: the report the desktop host's presentation route takes (size, pixel ratio, UI scale, anchored rects). The renderer follows the anchors at once; the product reads the rest (`CameraView.ReadSurface`). |
| `rusty_web_take(&bytes, &len)` | What the calls answered since the last take, as JSON: `page` holds the outputs the desktop event stream carries, in its order (binding, baseline markers, UI projections, each input's result ahead of what its call published, a readout when it changes what a page shows); `receipts` holds each call's typed result in order with the range of `page` that is its; `renderer` counts what left for the renderer module and what encoding it cost; `refused` and `error` report failures. |
| `rusty_web_ui_file(id, len, ...)` | An image or font the product granted its UI, by the ID its URL ends with: what it is served as, and its bytes. |
| `rusty_web_player_options(&bytes, &len)` | What the desktop host's player-options route answers, for the options menu, with the picture's values as the renderer last reported them. It needs the product. |
| `rusty_web_player_options_change(json, len)` | Takes the menu's change, the body that route takes: it is kept, and what of it is the renderer's queued for it. |
| `rusty_web_stop()` | Destroys the product. |

A receipt is the answer the desktop host gives a page's request. An input or
an operation the runtime did not take is a receipt with `accepted` false, a
code, a diagnostic and the binding that replaces a stale one, so a page can
say that a command was lost without sending it again.

## From the product's calls to the canvas

The desktop host hands its renderer each committed call as a value
(`render_presentation::SceneCall`). Here the product module queues the same call
as bytes and the worker's script carries it across (`link` in
`host/driver.mjs`):

| Export | Does |
| --- | --- |
| `rusty_web_renderer_report(bytes, len)` | Tells the product module what the renderer observed (`Scene.report`): the settings readout, deferred preparation and mesh inspections, each only when it changed. The first call attaches the renderer, and belongs before `rusty_web_start` so that the product is created with the renderer's settings readable, as on desktop. Without it the renderer publications stay in `page`'s calls. |
| `rusty_web_renderer_take(&bytes, &len)` | The next queued message for `Scene.message`: a committed call, a complete baseline for a renderer that starts over, a change of the simulation's step or hold, the page's anchors, or the player's video options. |
| `rusty_web_renderer_resource(held, identity, len, &bytes, &len)` | A resource's bytes as the call numbered `held` left them. The renderer module calls it through `rustyHost.resource` when its scene applies that call, and `rustyHost.release` when it has. |
| `rusty_web_renderer_release(held)` | Lets go of that call's resources. |

Each call keeps the resources it was committed with until the renderer has
applied it, so a resource the product replaces or releases before the next
frame still draws as that call left it. A body crosses from the product
module's memory once for all the calls that wait to be applied, which may name
the same one. The renderer module lets a body go with the last call that
waited.

Messages are CBOR (`wire/src/lib.rs`): JSON has no number for a float that is
not finite, and one such value would stop a whole call. A mesh's streams and a
scatter patch's copies cross as one byte string each, their values
little-endian (render-model `packed`), so the renderer reads a level's bulk
in copies rather than value by value; JSON still writes them as numbers.
Nothing here goes
through the driver's session, so the renderer reads resources while no
driver call runs.

`run` in `host/driver.mjs` is the page's frame loop: each animation frame
reports, observes the page's clock, takes what was published, hands the
renderer its messages and draws. Four rules keep a page honest:

- **No gameplay time passes before the first frame is shown.** A
  product's first frame needs every pipeline it draws with: a fraction of a
  second for a title screen, tens of seconds for a large world on a first
  visit. The browser compiles a new object's pipelines off its queue and
  the object draws nothing until they are in, so the loop waits for them
  (`Scene.prepared`), draws the product as attaching left it and waits for
  the renderer to say the GPU has finished that frame (`Scene.finished`). The
  page is handed its baseline then, which connects it. The product page
  says it is loading until its UI has that answer (`page/index.html`), and
  tells the worker once the browser has painted the page without the cover
  (`page/main.mjs`). The loop observes nothing and draws nothing more
  until then: the page's clock starts when the player sees the frame.
- **After that, a page is handed a step's outputs with the frame that drew
  the step.** In the task that draws a frame, the loop hands over
  everything taken since the frame before, oldest first; the browser takes
  the canvas when that task ends. So a page never has a step's outputs
  without its world, nor a new world over an older step's outputs. No frame
  is submitted while the GPU has not finished the one before, so a frame
  that first uses a pipeline does not make the draws behind it block, and a
  draw can be skipped (a surface being reconfigured). Once open, the
  product goes on being observed meanwhile, so a realtime game plays unseen
  for a wait like that; the page keeps the frame and outputs it has, and
  the next frame drawn brings every step since at once. The loop cannot see
  when a frame reaches the screen: a frame the GPU is slow over shows that
  much after its outputs reach the page. So `projection.shown` resolves at
  once here. A level a product loads later is
  the product's to cover, with a loading screen that lifts on
  `ReadResourcePreparation().CompletedBatch` as on a desktop. A browser
  is asked for a batch's shader variant pipelines as its call is applied,
  with `createRenderPipelineAsync`: it compiles them off the device's
  queue, several at once, frames are drawn under the cover meanwhile, and
  the batch is complete when they are compiled and taken in
  ([`vendor/wgpu`](vendor/wgpu/RUSTY_PATCH.md) adds the call). A pipeline a
  call makes itself is still compiled after the call, so the product is
  told of preparation as the newest frame the GPU has finished left it.
- **What an observation does is the runtime's to say.** The loop observes
  the page's clock every frame and decides nothing about it: the product
  module asks the runtime's schedule state, as the desktop host's loop
  does. A paused product (the host's lifecycle pause) admits no step and
  no gameplay time, the input its UI sends still reaches it, its sounds
  hold, and frames go on being drawn. The page's clock runs through a
  pause, and a resumed product owes none of it: its next observation is a
  fresh baseline. A tab behind another is not paused, and is not this
  path. Chromium goes on giving its worker animation frames, fewer of them
  (about 11 a second in a window). Each then covers several fixed steps,
  of which the runtime admits its catch-up cap
  (`lifecycle.fixedStep.maxCatchUpSteps`) and drops the rest, so the world
  runs slow behind a tab (at 60 Hz with a cap of 4, about two thirds of
  its speed) and owes nothing when the tab comes back.
  A product that faulted or was shut down is observed no more
  (`rusty_web_observe` answers 2). The loop draws one more frame, hands
  the page what the product last published, and rests: it asks for no
  animation frame, and the canvas keeps its picture. A fault's text is the
  runtime's line on the console. A call that may change what is shown
  wakes the loop for one frame (a lifecycle call, a presentation report, a
  video option), and a resumed product goes on from there.
- **A loop that stops says why.** A frame that throws stops the loop with
  the reason on the console and, on a product's page, in place of the
  game.
- **A lost graphics device is replaced.** After a driver's reset or a crash
  of the browser's GPU process the renderer asks the browser for another
  device, for up to 20 s, and the product module hands it the whole scene
  (`rusty_web_take` sees to that in every state of the product). The game
  goes on meanwhile, unseen, and the picture comes back once the scene's
  pipelines are in. It comes back on a new canvas behind the page's first
  one, which input and pointer lock stay on: Chromium gives a worker no more
  animation frames for a canvas whose GPU process died
  ([its issue](https://issues.chromium.org/40191737)). Where no device comes,
  or four are lost within a minute, the page says that it has to be loaded
  again.

`node --test host/driver.test.mjs` checks the rules on stand-ins for the
modules and the GPU.

Not carried yet: landmarks, video playback facts, the
renderer's statistics and presentation readouts, and captures.

## From the product's calls to the speakers

What a product hears is decided once, in
[`csharp_product_core::audio`](../rust/crates/csharp-product-core/src/audio.rs):
which sounds a call starts and ends, the buses and their clocks, the listener,
and what the product is told was played. The desktop host gives that code a
mixer in its own process; here its player is the sound module
(`host/src/sound.rs`), and what it is told waits for the worker's script:

| Export | Does |
| --- | --- |
| `rusty_web_sound_report(bytes, len)` | What the sound module played (`Mixer.played`): sounds that ended or could not be decoded, less those the product had stopped while the report was on its way. The first call attaches the module, and belongs before `rusty_web_start`. Without it the audio publications stay in `page`'s calls. |
| `rusty_web_sound_take(&bytes, &len)` | What the module was told since the last take, for `Mixer.tell`. A clip's bytes cross once, before the first sound that plays it, and are let go when the product's last reference to the clip is. |

`linkSound` in `host/driver.mjs` carries both with each frame, the sounds
ahead of the renderer's messages, over a port to the **sound worker**
(`sound/sound.mjs`). That worker does nothing but mix, 10 ms at a time, when
the page's audio worklet (`page/speaker.worklet.mjs`) asks. The worklet keeps
60 ms here or asked for, and nothing else buffers, so a sound is heard about
that long after the step that started it, and the game worker can stall (a
scene opening, shaders compiling) without a gap in what plays. The mix does
not run in the game worker for that reason. Each gap makes it keep 10 ms
more, up to 120 ms: a machine too busy to give the sound worker its turn
stays so.

- **Sound starts at the first gesture.** `page/speaker.mjs` makes the
  `AudioContext` on the first pointer or key press, which is when a browser
  allows it.
- **While the page plays nothing, the mix runs unheard on the clock**: before
  the first gesture, and while the browser has the page's audio suspended.
  Music has got as far as it would have when it is heard again, nothing that
  was missed is played late, and a product is told when a sound ended.
- **A page behind another tab plays on.** The browser gives its game worker
  ten to fifteen animation frames a second there, so the game goes on,
  slower, and its sound with it. Sounds end on time and nothing piles up for
  the return.
- **A browser that refuses sound** leaves the game playing in silence, with
  one warning on the console. Sounds still end on the clock. If it is the
  sound worker that fails, no sound is reported as ended, as on a desktop with
  no audio device.
- **Impact sounds are made between blocks**, for 3 ms at a time and then not
  for at least as long, because the worker has no thread to give them to. The
  seven materials are there about 4 s after they are set. The hits recorded
  for them are 1.3 MB of the sound module's 2.6 MB download.
- **A gap is counted.** `rustySound` in the sound worker holds the count
  (`gaps`, `gapFrames`) and the longest mix; the first one is a warning on
  the console.

What a browser changes:

- **A sound is not heard round a corner** (`SetAcousticSpace`). It is heard
  through the solid between it and the listener, quieter and duller, and in
  the reverb of the listener's space, as on a desktop. The open ways round
  solid come from the space's air graph, which a thread builds, and none
  starts here: where a desktop hears a sound through a doorway aside, a page
  hears it through the wall, muffled. On a 12-step walk past a wall with a
  doorway aside, a sound in the next room was 13.6 to 31 dB quieter on the
  page for the six steps nearest the doorway, where a desktop hears it come
  round; past a closed wall the two mixes were the same at every step. A
  refresh costs a page about 0.2 ms for 16 sounds in a 96 m mesh cave,
  every tenth of a second.
- **A video clip's own sound is heard after its picture**, as every sound is
  heard after the step that started it: the 60 ms kept here plus the device's
  output latency, about 0.1 s in Edge on Windows. It starts from the clip's
  start, and a desktop build plays it after only its device's latency.
- **Sounds cross and decode where they are mixed**, where a desktop build
  shares the bytes and has threads for the rest. The mix stands still while a
  clip's bytes are taken in before it first plays, and while a WAV is then
  decoded whole: nothing to hear for an effect or a few megabytes of music,
  but from about ten megabytes (three minutes of stereo as FLAC or WAV) it
  can be a gap in what already plays. MP3, Ogg Vorbis, Ogg Opus and FLAC are
  decoded ahead between blocks and keep well ahead.

## A product's page

`rusty build --web <page-dir>` writes a product's page from the product's
repository: a folder any static file host serves, with no server behind it.
The page needs a secure context (`https`, or `localhost`), which WebGPU and
service workers both require, and a host that serves `.mjs` as JavaScript
and `.wasm` as `application/wasm`. `--live-debug` makes it a playtest page
([debug commands](#debug-commands), [content containers](#content-containers)).

The command builds the product as `rusty build` does, then compiles the
product's own sources again for the browser (`PublishRustyEngineWebModule`
in the SDK package): the project the web pack carries
([`pack/RustyEngine.Web.csproj`](pack/RustyEngine.Web.csproj)) imports the
product project's sources, references and analyzers as its build resolved
them, so the product's bind export and debug catalog are generated into the
browser module too, and links the browser driver with Mono AOT. Nothing is
added to the product's repository but `obj/Rusty.Engine/Web`. The machine
needs the .NET workload `wasm-tools` and nothing else: the driver's objects
name newer Wasm features than the workload's Binaryen knows, and the link
names the features the module uses instead, so the workload's own
`wasm-opt` optimizes it.

| In the folder | From |
| --- | --- |
| `index.html`, `main.mjs`, `transport.mjs`, `files.sw.js`, `speaker.mjs`, `speaker.worklet.mjs` | [`page`](page), in the web pack |
| `game.mjs`, `driver.mjs`, `saves.mjs` | [`host`](host), in the web pack |
| `sound.mjs`, `sound/` | [`sound`](sound) and the sound module, in the web pack |
| `renderer/` | the renderer module and its `snippets/` folder, which holds the script of the indirect light's worker, in the web pack |
| `_framework/` | the product's browser module |
| `engine/product-browser-host.js`, `engine/live-debug-panel/`, `engine/options-menu/`, `engine/screen-navigation/` | the pair's runtime pack (`share/browser/engine`) |
| `product.rpak` | the staged Product (its manifest, UI and content) in one container, as a release's `product.rpak`; the game worker puts it in the module's file system before the product is named |
| `product-ui/` | the staged Product's `ui` folder, which the page mounts |
| `product-content/` | the content subtrees the product opened to its UI (`RustyEngineProductUiContent`, `content.ui` in its manifest), at the paths a desktop host serves them; their files are also in `product.rpak`, so the page carries them twice |
| `product-bootstrap.json` | the staged manifest as the page reads it, `liveDebug` with `--live-debug`, and what the page was built from: `engine.pair` and `product.commit` (`-dirty` with uncommitted changes), which the page logs when it starts; a product's tool may add the page's [`containers`](#content-containers) after the build |

The web pack (`rusty-engine-web-pack-<version>.tar.xz`, one for every
platform) is published beside the pair, and `rusty` fetches it on the first
`--web` into the pair's `web-pack/`
([`scripts/build-web-pack-archive.sh`](../scripts/build-web-pack-archive.sh)
builds it). Rebuilding a page replaces what the command writes and keeps
anything else in the folder.

`main.mjs` is the runtime pack's page shell with one difference: the
browser host (`mountProductBrowserHost`) is given `transport.mjs`'s adapter
instead of the local HTTP one. The product's UI module, the application
host's input, focus, cursor and layout, and the UI projection are the same
code as on a desktop page. The adapter carries and decides nothing:

- **Start.** The game worker loads both modules while the page mounts the
  UI. Connecting hands it the world's canvas
  (the one the application host lays out, transferred): it puts the
  product's saves in place, starts the renderer there, creates the product
  and attaches the page. The
  page's baseline goes out when the first frame is shown; the page says
  "Loading" until then, and the product stands until the page says the
  cover is off (`shown`).
- **Outputs.** With each frame drawn the worker posts, as one batch, what
  `page` held for every observation since the frame before (`run`, above).
  An input's typed result and a changed readout arrive among them, as on the
  desktop event stream, so a refused input reaches the browser host as one.
- **Input.** A batch is queued for the worker's next observation and
  answered as queued. The worker's frame loop is the only clock.
- **Presentation.** The application host's report goes to the worker
  (`reportPresentation`): the canvas follows the page's size in device
  pixels and anchored views follow their elements, without a product call.
  The page asks for no streamed frames or sound (`output: 'window'`: the
  world is drawn under the UI, here on the page's own canvas, and the sound
  is the page's own).
- **Images and fonts.** A product's UI names what the product granted it by
  URL (`/__rusty/product/runtime/ui-images/<id>`, `ui-fonts/<id>`).
  `files.sw.js`, the page's service worker, answers those from the game
  worker, asked through the page. The page waits until it is controlled
  before it mounts the UI.
- **The player's options.** The same service worker answers the route of the
  Engine's options menu (`@rusty-engine/options-menu`) from the product
  module, whose choices and store are the desktop host's
  (`csharp_engine_services::PlayerOptions`). The menu asks before the
  product has started and is answered when it has.
- **Video options.** The menu's renderer settings, their choices and their
  store are the desktop host's too (`csharp_product_core::VideoOptions`). A
  choice is drawn from the next frame, outlives the page with the [saves](#saves), and is what the renderer
  starts with on the next visit. The settings WebGPU cannot run read as
  refused with the renderer's reason ([below](#the-renderer-module)), and
  the window mode as a page has no window. A choice the browser has no room
  to keep is not made, with the reason, as on a desktop. A page whose saves
  the browser keeps none of (a second page, or no storage) starts with the
  choices it can read, and a change lasts for the session, as the menu says.

- **Live-debug panel.** A UI may import `@rusty-engine/live-debug` as on a
  desktop. A page serves none of the panel's routes, so a mounted panel says
  live debug is not available; a playtest page runs commands through
  [`rustyDebug`](#debug-commands).

A browser with no WebGPU adapter shows the device's refusal in place of the
game.

### Content containers

A page can give its product content containers (`.rpak`) made after the
page was built, and the product opens them as on desktop
([installed beside the product](../docs/csharp-product-project.md#content-containers-installed-beside-the-product)):
its relative container paths resolve in `/installed` of the module's file
system, which `Host.ReadInstalledContentText()` answers.

- **Listed by the site.** Any page installs the containers its bootstrap
  lists before the product is created: `"containers": ["modules/campaign.rpak", …]`
  in `product-bootstrap.json`, URLs resolved against the page. `rusty build
  --web` writes no list, and a rebuild rewrites the bootstrap without one:
  a product's own tool adds it after the build, beside the containers it
  copies into the folder, so a static export ships them without a rebuild.
  This turns on nothing else: a page built without `--live-debug` still has
  no debug commands, `rustyContent` or `?container=`.

A playtest page (one whose bootstrap says `"liveDebug": true`, as for
[debug commands](#debug-commands)) can also be handed them:

- **At the start.** A page opened as `index.html?container=<url>` (any
  number of them) installs each before the product is created, after those
  its bootstrap lists.
- **Later.** `rustyContent.install(url)`, for the page's own script or a
  same-origin page around it, resolves with `{ name, byteLength }` once the
  container is in place. A newer container at the same URL replaces the one
  installed: the game worker asks the site again rather than its cache. What
  the product has open goes on as it was; the product opens the new one when
  it next opens that name, as on desktop.

The game worker fetches the URL from the page's site, writes the bytes
beside their place and renames them into it whole, under the URL's file
name: the product never sees half a file. The listed containers download
while the modules load; one handed over later goes in between two of the
page's calls, and its download does not hold them. A container that cannot
be fetched installs nothing: a page that lists one or is opened with one
says why in place of the game, and `rustyContent.install` rejects with the
reason. A URL on another site
(another origin) is refused the same way, and so is a URL on the page's
site that redirects to another (the fetch is `same-origin`), so a link
cannot hand the product content from elsewhere.

A container costs its size twice while the product has it open: once in the
module's file system, which holds files in the page's memory outside the
module, and once in the module's memory, where opening it copies the file
(a desktop maps it). That copy counts against the module's 4 GB. For a
100 MB container on Tales' page: fetching and installing it took 0.7 s
(Chromium, 12700K) and 0.75 s (Edge, Ryzen 3700X), the module's memory grew
by 116 MB and 114 MB when Tales opened it, and the browser's processes by
about 200 MB in all.

### Debug commands

A page whose bootstrap says `"liveDebug": true`, as a desktop host started
with `--live-debug`, runs the product's debug commands for any script of the
page, and for a page of the same origin that shows it in a frame:

```js
const { succeeded, message } = await frame.contentWindow.rustyDebug.execute('tales.state');
const { available, commands } = await frame.contentWindow.rustyDebug.catalog();
```

`catalog()` answers what the desktop host's `debug/catalog` route does: each
command's `name`, `description` and `parameters` (`name`, `type`), the
product's and the Engine's. Those only a desktop host answers (below) are
among them.

A page built without it has no `rustyDebug` or `rustyContent` and ignores
`?container=`, and its game worker, which reads the same bootstrap, refuses
a debug command or a container sent to it: nothing outside the game worker
can reach the product, which has only the containers the site lists. The
module exports `rusty_web_debug` and `rusty_web_debug_catalog` for this (among
its project's Emscripten exports).

The command runs as on the desktop route, through the same code
(`product_host_contracts::execute_debug_with_input_and_publish`): the input the page
queued reaches the product first, a paused product answers, and the Engine's
own commands (`engine.time.*`, the content, scene and renderer widget
commands) are answered by the shared core before the product's catalogue.
`succeeded` false with the product's message is a command it refused or does
not know, which the desktop route answers with 422. A call that failed (the
product threw) rejects with the runtime's error, the desktop route's 500; as
there, the product runs on. A command runs once the page's opening frame
has been shown with its baseline (one sent earlier waits, and rejects with
the reason when the page cannot start; once the page has closed its game,
every command rejects), and what it
published reaches the page with the next frame drawn after it, in its order
among the other calls' outputs.

The commands a desktop host's outputs answer (`engine.inspect.*`, the frame
readings `engine.renderer.camera`, `.drawing` and `.frame`, the gallery,
`engine.renderer.snapshot`) and its window page's (`engine.ui.eval`,
`engine.ui.dom`) answer here that only a desktop host does.

## Saves

A product's `Persistence` works on its page as on a desktop: the same
service
([`persistence.rs`](../rust/crates/csharp-engine-services/src/persistence.rs))
decides keys, revisions, guards, tickets and failures, and writes the same
files. `saves.mjs` gives it a directory whose files outlive the page.

**Where.** In the origin private file system (OPFS) of the site the page is
served from, under `rusty-saves/<product id>/`, so two products of one site
keep theirs apart, and a product served from two sites has two sets. The
module's file system stays in memory; the game worker mounts one directory
of it whose contents were read from OPFS before the product is created, and
the Engine's write to a file there goes to OPFS within the call. OPFS opens
files only asynchronously, so `saves.mjs` keeps them all in one log, open
from the start, with a second file for rewriting it when most of it is dead.

**When a save is kept.** When `Save` returns, or a `Deferred` save's ticket
is finished, its bytes are flushed to the disk, as on a desktop: the log
follows the syncs the service asks for, and a cache store, which asks for
none, skips them. No thread can start here, so a deferred save is written by
the call that makes it, which then takes as long as one that is not deferred
(about 5 ms for 8 KB on an SSD). Closing the tab loses no save whose call
ran. The game runs once per animation frame, so a click on Save in the last
frame before the tab closes may never reach it, and a page that closes does
not shut the product down: a save a product makes only in `Shutdown` is not
made.

**When a save fails.** The browser's refusal is the file error of the save
that met it (`PersistenceStorageException`, or the ticket's failure): no
room left when the site's quota is used up, an I/O error when the browser
gives the page no storage at all or cannot read what is there, in which case
the product starts with no saves. What was saved before stands, and the game
goes on. The console names the browser's own reason.

**Two pages of one product.** The first holds the saves. Another page opened
meanwhile starts from what is there, plays, and each of its saves fails
(`Resource busy`); the console says so at its start. It stays so until it is
reloaded after the first has closed, so neither page overwrites the other's
progress.

**What can remove them.** The player clearing the site's data; a private
window being closed; and the browser itself, when the disk runs low and the
site's storage is not persistent. The page asks for persistent storage
(`navigator.storage.persist()`) on every visit: Chromium asks the player
nothing and grants it by how the site is used (a bookmark, an installed app,
visits), so a first visit is usually refused.

`node --test host/saves.test.mjs` checks the log on stand-ins for the
browser's files.

## The renderer module

`Scene.start(canvas, options)` (`renderer/src/worker.rs`) makes the device
for the canvas and builds a `SceneDriver` for a product's calls;
`message(bytes)` takes one and `report()` answers what the renderer
observed. `prepared()` resolves when the messages taken are applied and their
new objects' pipelines are compiled and in: a new object draws nothing until
then, so a check that compares each call's picture waits for it before it
draws. `Scene.open(canvas, snapshot, choices)` instead rebaselines the
driver from a snapshot, as `rusty-scene-render` does on desktop, and
resolves when the browser has compiled the snapshot's pipelines; `choices` is
a JSON object of player settings by id. Either way `draw()` draws a frame to
the canvas, answering what applying the waiting calls took (`applyMs`) apart
from drawing the frame (`renderMs`); `finished()` is a promise that the GPU
has done the frames drawn so far, which is when a frame whose pipelines the
browser had to compile is shown; and `readout()` returns the adapter, the
settings the device refused, the timed passes, the indirect light volume
and the ops the renderer skipped.

The renderer is the desktop's, built with `render-wgpu`'s `webgpu` feature.
What a browser changes is in a few places of that crate:

- **The device is made asynchronously** (`Gpu::for_canvas`), and nothing
  waits on it: a browser resolves a buffer map or an error scope only once
  the worker returns to its event loop. The readbacks that block
  (`Gpu::wait`) return nothing there: a capture is black, and a rebaseline
  or a snapshot there loses the fog field the renderer had evolved. A
  content-sized texture or buffer over the device's size limits is refused
  as on desktop (`gpu::allocating` measures what it made against the
  limits, the rule the browser refuses by): the op is skipped and reported,
  and everything else draws. A browser device's buffers hold at most 1 GiB,
  because a browser throws for a larger buffer made with its contents
  mapped, at a size it does not state; one over that is made unmapped and
  refused the same way. That covers what a product publishes as a
  resource through the retained paths (textures, meshes, skinned meshes,
  splat sets and their card atlases), a particle sprite decoded from its
  own PNG and a star catalogue, each the op's issue; a video's planes,
  whose playback fails; and a parts rig's geometry and the distance-field
  atlas's growth, which the console names once while the rig draws nothing
  and the fields past the atlas occlude nothing. A splat run takes the
  instances its projected records fit in the device's storage binding, in
  a view or a shadow layer, and the shadow atlas as many pages as the
  device's texture arrays have layers: the instances and lights past them
  are left out as past the sort's room and a shadow budget. The other
  tables the renderer sizes each frame by what the scene holds (lights,
  parts, decals, labels, overlays, skinning palettes) are not refused: a
  scene would need hundreds of thousands of rows to reach a binding, and
  one past a limit is an invalid resource, as before. One the device
  cannot make for another reason (out of memory) is known too late to
  refuse: the console names it, the renderer goes on, and what draws with
  it draws nothing.
- **No thread starts**, so deferred textures and meshes are prepared on the
  drawing thread.
- **The indirect light volume bakes in a worker of its own**
  (`renderer/src/bake.js`), which the renderer starts with a volume's first
  bake. It runs a second instance of the renderer module, without a device.
  The renderer hands it each mesh once, of a voxel volume the tiles that
  changed, and with each batch where the parts are and the lights, 2 ms or a
  little more of a frame at a time;
  the worker bakes as the desktop's threads do, on one core, and sends each
  brick back as the texture holds it. It keeps a tree of each mesh that the
  last batch had parts of, and the probes as that batch left them: they
  cross again only for a new or moved volume, or after a batch given up.
  The volume comes out as on desktop. Under a sky light its first bake, and
  every later one, starts a few frames after it is due: the sky's 144 bytes
  of irradiance are read back first, without waiting on them. Until
  the first bake ends the scene is lit without it: on a 12700K, 0.5 s for a
  tavern of 10,206 probes and 10 lights, 2 s for a dungeon of 6,912 probes
  and 97 lights, and 14 s for one of 118,976 probes over 2.3 million
  triangles. A smaller volume or a wider spacing bakes sooner.
- **Ray tracing is refused** (`NoRayQueries`): the ray scene builds through
  wgpu-hal on Vulkan.
- **The fog regions' readback is refused** (`NoBlockingWait`, in the readout
  as `fogFieldReadback`): a browser hands a mapped buffer's bytes back only
  after the caller has returned to the page. The cells are not read, so a
  renderer rebuilt for a rebaseline starts its fog regions at rest.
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
| Chromium and Node | for `fixture/run.mjs` and `renderer/run.mjs`; Playwright comes from `render/` (`pnpm --dir render exec playwright install chromium`) |
| wasm-bindgen | the CLI at the version `web/Cargo.lock` names (0.2.129), for the renderer and the sound module; with `rustup target add wasm32-unknown-unknown` |

Stable Rust's objects name Wasm features (`bulk-memory-opt`,
`call-indirect-overlong`) newer than the workload's own Binaryen (117), which
then refuses the link's `wasm-opt` step. A product's module links
with the features the module uses named instead (`-Xlinker --features=...
-Xlinker --no-check-features` in `EmccExtraLDFlags`, as
[`pack/RustyEngine.Web.csproj`](pack/RustyEngine.Web.csproj) has them):
`bulk-memory` and `reference-types` cover the newer two, and the workload's
`wasm-opt` optimizes the module.

## Build and check

```sh
scripts/verify-web.sh
```

lints the workspace and runs the tests that need no browser: the Rust ones on
this machine, and the page's scripts' on stand-ins
(`node --test page/*.test.mjs host/*.test.mjs`).

```sh
scripts/build-and-test-csharp-release-pair.sh <new directory>
scripts/build-web-pack-archive.sh --output <another new directory>
scripts/test-web-pack.sh <pair.tar.gz> <web-pack.tar.xz>
```

builds the pair and the web pack of the checked-out commit, builds the
Gameplay Time fixture's page with them as a product's machine does, and runs
[`fixture/run.mjs`](fixture/run.mjs) on it. That check runs on any page of the
fixture:

```sh
node web/fixture/run.mjs --page <page-dir>
```

It opens the page and asks that it connects, with every file it wants there
and no error on the console; Chromium's software WebGPU adapter draws it. Then
a worker drives the page's modules through eight observations, and it prints
the worker's report and `PASS` when each published the step and hold the
desktop host publishes (the world moves only while W is held), nothing was
refused or failed, a key from a binding the runtime no longer has was answered
as not taken, and pause, resume and shutdown were accepted. Otherwise it lists
what differed.

With `--renderer` (and `--out <directory>` for the pictures), on a machine
with a GPU, the fixture's worker starts the renderer module beside the
product and draws every observation at 1920×1080. The check then also asks
that the picture changed exactly when the step did, that a renderer handed
its calls only after the product was shut down and destroyed draws the
attached world the same, and that on the page's own frame loop
([`fixture/live.html`](fixture/live.html)) the step stands, runs while W is
down and stands again, and with every frame drawn the HUD shown names the
step that frame drew, on a GPU slowed by 120 ms a frame too, and that a lost
graphics device brings the same picture back. `--serve` serves
that page for a browser with WebGPU instead of checking anything.

The driver is built with `-C panic=abort` (`web/.cargo/config.toml`, so run
Cargo from `web/`): the .NET module has no support for Rust unwinding.

A snapshot draws without a product:

```sh
cd web
cargo build --release --target wasm32-unknown-unknown -p rusty-web-renderer
wasm-bindgen --target web --out-dir renderer/pkg \
    target/wasm32-unknown-unknown/release/rusty_web_renderer.wasm
cd renderer
node run.mjs <snapshot.rscene> --out web.png
```

`renderer/run.mjs` serves the page and the worker to headless Chromium
(WebGPU on Linux needs `--enable-unsafe-webgpu` and Vulkan, which both
scripts pass), draws the snapshot for `--frames` frames at 1920×1080 and prints the first
frame's cost, how long the first frame took to show from the worker's start
(`firstShownMs`), the longest draw call after it, the later frames' times
and the renderer's readout. It exits 1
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

- **Outputs.** The window, render-output and capture jobs and the inspection
  views live in `csharp-product-runtime`. The browser's outputs are the
  renderer and sound modules; the debug commands that read those desktop
  outputs [say so](#debug-commands).
- **The host loop and its routes.** The HTTP host, its mailbox, event stream,
  telemetry and live-debug routes are `product-host`'s desktop loop. A page's
  worker calls the driver's exports instead.
- **Loaders and process lifetime.** CoreCLR and NativeAOT loading and the
  supervisor are desktop only. In the browser the product is part of the
  module.
- **Http and Session services.** Their crates do not build for Emscripten;
  every call to either refuses there (`csharp-engine-services/src/no_network.rs`).
- **The implicit-surface JIT.** Emscripten cannot run generated machine code;
  `svc-implicit` evaluates with fidget's VM there.
- **Threads.** The module is single-threaded: starting a thread answers with
  an error, and the machine answers as having one core, so work the Engine
  splits across cores runs on the calling thread. Heightfield tiles and
  implicit surfaces are meshed there too, never handed to a pool, so a call
  that meshes many tiles takes as long as all of them. Content is read
  there too, and a deferred save is written by the call that makes it. So is
  what a product defers: a mesh, a mesh partition, a character's body, static
  collision or a navigation grid is made by the call that asks for it, which
  takes as long as the work, and is taken in by a later call as on a desktop
  (`csharp-engine-services/src/job.rs`). The weather's land is worked out by
  the call that sets it, and its maps some rows with each call, about 2 ms at
  a time. A crowd is stepped, and a changed grid taken in for it, as the update
  settles ([what that costs](../docs/crowds.md#cost)), and so is a fire, for at
  most a quarter of the page's time ([what that costs](../docs/fire.md#what-it-costs)).
  Of these the weather, deferred foliage meshes (Crossroads' storm and island),
  crowds (the crowds demo) and fires (the fire demo's field) have been run on a
  page; the others have not. What a thread has to go on with while the game runs
  is not here yet: blasts, water fields, and voxel places with their smoke refuse
  with that error where their product reads a refusal, and the air graph goes
  without (so no sound is heard round a corner). The SDK's own
  pool work, a product's heightfield and vegetation samplers and its
  preparation jobs (`EngineWorker`), runs on
  the page's worker between its frames, one job at a time.

A product's C# is compiled ahead of time (`RunAOTCompilation`, which needs
`PublishTrimmed`), so a page publishes in about two minutes. Interpreted, a
product's samplers held the worker for most of a streamed level, and its
frames and the GPU's answers to them waited behind them.

Mono's interpreter calls a native function pointer through a thunk its build
makes per signature, and it finds signatures only in P/Invoke declarations.
The Engine table has a call shape no .NET runtime P/Invoke shares; the
module's entry point (`pack/RustyEngineWebEntry.cs`) declares it (`rusty_web_signature`). A product that
reaches another uncovered shape aborts at that call until it is declared the
same way.
A product call that throws reaches the page as the runtime's fault, compiled
or interpreted.
