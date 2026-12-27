# Verification notes

## CI lanes

CI follows the current C# product, Rust Engine, and browser shell ownership.
Changes route to their owning lanes. A pull request's newer check run cancels
its older one; every commit pushed to `main` keeps its own runs, so each can
gate a review. Pair publications run one at a time.

The Rust lane runs as six jobs at once: `lint` (everything but the tests) and
five shares of the tests, `scripts/verify.sh tests 1/5` and so on. The check
reviews wait for, `verify-rust`, passes only when all six did.

| Lane | Default evidence |
| --- | --- |
| Rust | Formatting, an up-to-date `web/Cargo.lock`, standalone and Cargo dependency boundary checks, workspace tests (including native desktop input/parser tests), Clippy with warnings as errors |
| Shaders | Exhaustive WGSL composition on shader, dependency, profile or compiler-configuration changes, with weekly rolling-stable and manual runs |
| C# | Binding generation, a disposable packaged SDK consumer exercised through the Rust CoreCLR host, fixture compilation, and every managed example program's assertions |
| Browser | Browser shell and live-debug bundle build, closed-bundle check, compiled unit tests, performance result tooling tests |
| Docs | Local links, and that no workflow a pull request triggers reaches a self-hosted runner |
| Pair | On `main`: build the linux-x64 pair and desktop runtime pack and exercise them with a packaged consumer, lint and test the desktop window's UI code, which the Rust lane builds without (`scripts/verify-desktop.sh`), build the win-x64 pair (with DLSS) and desktop pack on den-win11's self-hosted runner and check them with the pair's verifier, build the web pack and a product's page from it and open that page in headless Chromium (`pair-web`), lint and test the `web/` workspace (`verify-web`), then publish all three; any failing fails `pair` and publishes nothing ([how pairs are published](csharp-distribution.md#how-pairs-are-published)) |

Run the corresponding `scripts/verify.sh`, `scripts/verify-csharp.sh`,
`scripts/verify-web.sh` (the `web/` workspace), `pnpm --dir render run verify`
(the browser shell and live-debug panel), or `scripts/verify-docs.sh` locally.
The browser shell needs its pnpm dependencies; C# requires .NET, Clang/libclang
and the pinned binding tools.
Every render-wgpu test target runs on llvmpipe (`mesa-vulkan-drivers`) in CI,
with individual hardware-only tests explicitly ignored. The GPU lane also
runs the full renderer suite and its hardware-only sequences on a real adapter.

The docs checker uses PyYAML to read Actions workflows. Install it with
`python3 -m pip install --user -r scripts/requirements-ci.txt` before running
`scripts/verify-docs.sh` locally. The Rust and C# checks together are
`scripts/verify-rust-and-csharp.sh`; that command does not run the other lanes.

The ordinary Rust run keeps the fast `render-shaders` behavior tests. Four
exhaustive composition tests are explicitly ignored there and run in the
`shaders` workflow (`shader-matrix`). Run the same matrix locally with:

```sh
cargo test -p render-shaders --lib --locked -- --include-ignored --test-threads=1
```

It composes every material set modeled by `Features::occurs`, the standard
world with and without motion, and each distinct caster input per product
case. The composer supplies validation. Package-specific dev profiles optimize
the shader compiler and its regex dependencies; Engine code keeps its normal
dev profile. The separate workflow watches the shader crate, manifests,
lockfile, Cargo/compiler configuration and its own workflow. A `render-wgpu`
edit alone does not change this isolated matrix's inputs; rendering integration
tests still run in the Rust lane. Weekly execution covers rolling compiler
updates without source edits.

C# fixture compilation is distinct from execution: the package smoke runs
its selected service checks, including copied Perception and WaterField results,
then the release pair's consumer (`scripts/test-csharp-consumer.sh`) on this
checkout's debug build. The release-pair exercise runs that consumer on the
shipped archive, and checks what only the archive has. The managed
examples (`csharp/*.Example`) build once in Release and execute with
`--no-build`. Some use fake services and test managed behavior alone; those
that import `csharp/EngineTestHost.props` run the Engine's own services in
process, with the test host library the script builds. Neither replaces a
visible product exercise. NativeAOT remains opt-in.

### Which checks a review names

A submission names the checks that cover its change: `verify-rust`,
`verify-csharp`, `verify-browser-shell`, `shader-matrix` and
`verify-docs-and-routing`, each only when its workflow runs for the changed
files (its `paths`).

`pair` takes the longest and builds one commit at a time, so a review names it
only for a change to what nothing else proves:

- the scripts that pack, check or publish the pair and its desktop, web and
  symbols archives, and `.github/workflows/pair.yml`;
- the desktop window's code: `rust/crates/desktop-shell`, render-wgpu's
  `src/web/`, and `desktop.rs` in csharp-product-runtime;
- the `web/` workspace, or code compiled only for the browser;
- code compiled only on Windows;
- CEF, Servo or DLSS, their versions included.

Every other change reaches `pair` on `main` after its own checks. When `pair`
fails there, whoever broke it fixes it forward.

A new task's "Done when" does not ask for a published pair either. The change is
done when it is on `main` and reviewed; whoever landed it tells the requester
the version once the pair with it is out. Only a task whose proof itself needs a
published pair asks for one: it is submitted after that pair is out, with the
version in the summary. A "Done when" that a requester already wrote stays as
written.

### Routing lanes off den-agents

The headless lanes can run on a den build worker at a commit instead of on
den-agents: `den-tool build run --repo rusty-engine --lane LANE --ref SHA`
(lanes `verify`, `verify-csharp`, `shader-matrix`, `pair` and
[`rays`](#tests-that-trace-rays); den-services' resource operations guide covers
`--host` and the workers). `verify` and `verify-csharp` draw on llvmpipe there
too, as CI does, whatever GPU the worker has. The `pair` lane runs
`scripts/build-and-test-csharp-release-pair.sh`, as the pair workflow's Linux
job does, and only proves the Linux pair: Windows and publication stay with
the workflow. The GPU lane, window
tests, `rusty dev` playtests and performance rides stay on their own hosts.

### Rusty Tales canary

After a pair publishes, the user timer `rusty-tales-canary.timer` on den-agents
runs `scripts/tales-canary.sh` every 30 minutes: it builds, tests and serves
Rusty Tales' main on each newly published pair and sends each report as crew
mail from `system/tales-canary` to the `rusty-engine.lead` and
`rusty-tales.lead` seats. It never blocks a release. A step that fails runs
again on the same pair, and the pair fails only if it fails twice.
Results and logs are in `~/.local/state/rusty-tales-canary/results/<pair>/`.

### macOS pair

macOS builds are off until a product needs them. The `pair-macos` workflow
runs only when dispatched with a published pair's version, builds its
osx-arm64 archives and adds them to its release
([macOS](csharp-distribution.md#macos)); it never holds back `pair`.

To build every pair again, give the workflow a `workflow_run` trigger on
`pair` (completed, on main) and, on den-agents, enable the user timer
`rusty-pair-macos-report.timer`. It runs `scripts/pair-macos-report.sh` every
30 minutes and mails each failed run on `main` once, from `system/pair-macos`
to the `rusty-engine.lead` seat.

## GPU verification

GitHub's runners have no GPU, so CI renders on llvmpipe, a software Vulkan
adapter. There it proves that the renderer starts, draws correctly and
refuses what the adapter cannot do; it says nothing about how a feature looks
or what it costs on a GPU. A renderer feature may refuse on a software adapter
(`Gpu::is_software`) and report the refusal through the settings readout, as
the compute features do without compute shaders. Look and cost are verified
on machines with GPUs, against that machine's own accepted images and
timings. `rusty-scene-render` says on stderr and in its report
(`softwareAdapter`) when it ran on a software adapter, so such numbers are not
mistaken for GPU evidence; they are never acceptance gates.

Look at a change, and measure it, in [a demo](demos.md) first: `rusty demo
<name>` opens one, and `rusty-gpu-lane demos` plays them on two Engine versions
and says what got slower or looks different. Go to a game for what
[no demo shows](demos.md#what-no-demo-shows). When a game shows something a demo
should have, add it to the demo.

`scripts/verify.sh` runs every test of the workspace, including every renderer
target, with several test programs at once (`scripts/run_tests.py`); a failed
one is not tried again, and one still running after half an hour is stopped and
fails, and its log ends with where its threads were (needs `gdb`). New test files run by default. Refusal/limit, packed-output,
animation lifetime, retained-state and no-consumer/no-work assertions remain
in this recurring run. Individual hardware-only cases are explicitly
ignored. Other tests return early, and pass, when the adapter refuses what they
check. Such a test says so with `not_run` (`tests/support/not_run.rs`), and the
run ends with the adapter's name and the tests it kept from checking all they
are for, listed as `NOT CHECKED`: what they left out has no evidence. The GPU
lane runs the full renderer suite and the ignored temporal cases on a real
adapter. They can also be run separately:

```sh
WGPU_ADAPTER_NAME="AMD Radeon RX 9070 XT" cargo test --release -p render-wgpu --locked
WGPU_ADAPTER_NAME="AMD Radeon RX 9070 XT" scripts/gpu-lane-temporal-tests.sh
```

Select the adapter's actual name. An explicitly invoked hardware test fails
if it receives a software adapter. On an RTX machine with the DLSS build
prerequisites, pass `--dlss` to the temporal script to include its DLSS visual
assertions. An offline DLSS capture demonstrates that path's output and
readout, but does not replace the temporal history assertions.

### Tests that trace rays

No software adapter traces rays here, so neither CI nor the `verify` lane checks
the ray-traced settings and the offline reference. This runs their tests, on a
build worker whose GPU traces rays:

```sh
den-tool build run --repo rusty-engine --lane rays --ref SHA
```

Run it for a change to the code or shaders that trace rays, or to a test that
asks for rays, before submitting it for review, and name the result in the
summary. The lane is `scripts/run_tests.py --rays`, which also runs on the
machine at hand: every render-wgpu test program that calls `ray_gpu` or
`Gpu::headless_with_ray_queries`, found by reading its source, and the crate's
unit tests. There a test that asks for rays and gets none fails. A test that
makes a device with ray queries itself calls `not_run::asked_for_rays`.

### The GPU lane

`scripts/gpu-lane.sh` runs the lane on the machine it is on, for the commit
checked out. It first runs `cargo test --release -p render-wgpu --locked` and
`scripts/gpu-lane-temporal-tests.sh`; a failing assertion stops the lane.
It then builds `rusty-scene-render` and `rusty-gpu-lane` and renders every
scene of the lane directory twice over: with the machine's accepted
baseline renderer and with the candidate, alternating which goes first, as
many times each as `scenes.json` says (`repeats`, 3 by default; den-agents
uses 5, since some passes run at one of two speeds there) or `--repeats`
asks. It prints a table and writes the run under
`runs/<machine>/<time>-<commit>/`: `report.md`, `report.json`, and for every
scene `baseline.png`, `candidate.png` and `diff.png`. It exits 0 when every
scene passes, 1 when one is flagged and 2 when the candidate could not render
one. `--scene NAME` (repeatable) runs a subset. A name that matches no scene
fails the run (`report.unmatched` lists it), and so does a run that renders
nothing, so a misspelt subset never passes unrendered.

On an RTX adapter with the DLSS SDK configured, use
`scripts/gpu-lane.sh --dlss [--scene NAME]...`. That enables DLSS for the full
renderer suite, the explicit temporal assertions and the candidate renderer.

**Renderer settings.** A renderer opens a snapshot only if it holds every
renderer setting and no other. The lane therefore asks each of its two
renderers which settings it has (`rusty-scene-render --settings`) and gives it
a copy of the scene with those: a setting the capture lacks at the renderer's
default, one the renderer lacks left out. The report lists both. So landing a
renderer setting needs nothing done to the lane, and the stored scenes stay as
captured. If the new default changes the picture, the scenes it changes are
flagged like any other change.

To open a lane scene elsewhere (a timing run, `web/renderer/run.mjs`), write
the copy yourself: `rusty-gpu-lane fit --snapshot FILE --renderer
target/release/rusty-scene-render --out FILE`.

The JSON report records each snapshot and its arguments, and the first
successful readout from each renderer: adapter, software status, product
provenance, requested/effective settings, refusals and upscale method. Record
the driver version beside the run using the host's driver tools.

The lane directory (`RUSTY_GPU_LANE_ROOT`, `/data/rusty-engine-gpu-lane` on
den-agents) holds:

| Path | What |
| --- | --- |
| `scenes.json` | The scenes and the thresholds (below) |
| `scenes/*.rscene` | Scene snapshots, from `engine.renderer.snapshot` on a fixture or a product |
| `captures.json` | Each scene file's capture recipe ([recapturing](#recapturing-scenes)) |
| `recaptures.log` | Every recapture: when, the pair, the scenes and why |
| `machines/<machine>/` | The machine's accepted baseline: `baseline.json` (its source and why) and a copy of that renderer; earlier records stay beside it, numbered |
| `runs/<machine>/` | Every run's report and images |

A scene names its snapshot, the `rusty-scene-render` flags it renders with
(an occlusion path, clustered lighting, GPU culling), notes for the review,
and any settings it overrides. The defaults:

| Setting | Default | Meaning |
| --- | --- | --- |
| `width`, `height` | 1920, 1080 | Render size |
| `frames`, `turn` | 30, 0.25 | Frames per render, and degrees the camera turns each, so timings cover more than one view; the image is the snapshot's own view, drawn before them |
| `repeats` | 3 | Renders per renderer |
| `changedAbove` | 2 | A pixel counts as changed when a colour channel moves more than this many levels |
| `changedShareFlag` | 0.0005 | Flag when more than this share of pixels changed |
| `ssimFlag` | 0.999 | Flag when the luminance SSIM falls below this |
| `passRatioFlag`, `passDeltaFlagMs` | 1.15, 0.05 | Flag a GPU pass slower by both, in its median, with every candidate repeat slower than every baseline repeat |
| `frameRatioFlag`, `frameDeltaFlagMs` | 1.10, 0.2 | The same for the frame median |

Rendering is deterministic on one adapter (two runs of one build give
identical images), so any image difference comes from the change. A scene
whose own repeats differ is reported as not deterministic and judged above
twice that noise. Timings only flag; a one-off stall on a shared machine does
not, because every candidate repeat must be slower than every baseline one.

**Review.** When a scene is flagged, the run also writes `review-prompt.md`:
a brief for a reviewing agent listing each flagged scene's images and the
`git log` and `git diff` of the change. The agent running the lane hands it
to a subagent, which opens the images and answers, per scene, intended,
regression or noise with the evidence. Only flagged scenes are reviewed.

**Gate.** `rusty-gpu-lane status --run RUN --repo FuzzySlipper/rusty-engine
--sha SHA` posts the run as the check run `gpu-render/<machine>` on the
commit, through the `gpu-lane-status` workflow (a check run needs the Actions
token). A pass posts success, a failed render failure, and a flagged run
neutral until reviewed. A run in which any render, baseline or candidate,
used a software adapter is not GPU evidence: it posts neutral, and
`--conclusion success` is refused for it. After review, post again with `--conclusion success`
or `failure` and `--review FILE`, the subagent's verdicts, which head the
check's summary. A review submission can then require
`gpu-render/<machine>` beside `csharp`.

**Baselines.** `rusty-gpu-lane accept --root DIR --renderer
target/release/rusty-scene-render --source SHA --reason TEXT` makes a renderer
this machine's baseline. Accept when a reviewed change has landed on `main`,
so the next run compares against it. Each machine keeps its own baseline,
since images differ between GPUs and drivers. When the snapshot format
changes in more than its renderer settings, an older baseline cannot open
newer scenes; the lane flags those scenes (nothing compared) until the scenes
are recaptured and a new baseline is accepted with that reason.

### Recapturing scenes

`captures.json` gives each scene file a recipe: the product's project
(`{engine}` for this checkout's fixtures), any MSBuild properties it stages
with, seconds to settle, and steps: live-debug command lines,
`{"wait": seconds}` pauses and `{"holdAt": seconds}`, which holds time with
the world at that age. `rusty-gpu-lane capture --root DIR --pair PAIR
[--checkout DIR] [--scene NAME]...` captures each one:
1. It stages the product on the pair's SDK, with live debug admitted.
2. It runs the product headless on the pair's runtime.
3. It takes the steps and writes `engine.renderer.snapshot` over the scene
   file, keeping the replaced one as `<file>.previous`.

A pair is a directory laid out as `rusty install` leaves one
(`~/.cache/rusty-engine/pairs/<version>`: `runtime-pack/`, `sdk-feed/`), or
as `scripts/gpu-lane-pair.sh OUT` builds one from a checkout. A capture that
fails keeps its scene, and a `--scene` that names no recipe is refused.

Wind, clouds and rain stand where the world's time puts them, so a scene that
shows them captures the same each time only if its recipe holds the world at a
set time: `holdAt`, or for the canyon scenes the scatter fixture's
`scatter.holdat`.

When the snapshot format changes in more than its renderer settings, or a
scene should show something new (a setting turned on, say), recapture and
rebase together:

```sh
scripts/gpu-lane-pair.sh /tmp/lane-pair
scripts/gpu-lane-recapture.sh --pair /tmp/lane-pair --reason "snapshot format v3 (#NNNN)"
```

It captures every scene (or the `--scene` subset) from the pair, then
accepts that pair's `rusty-scene-render` as this machine's baseline, and
appends the reason to `recaptures.log`. If a capture fails, nothing is
accepted. Other machines copy the new scenes and accept the same pair on
their own GPUs.

On Windows, run the script from Git Bash, or run its test and build commands
followed by `rusty-gpu-lane run` directly. Use the lane's `--dlss` option on
an RTX adapter, or include the equivalent feature flags in the direct commands.
The lane renders with Vulkan there, as the desktop window does.

NativeAOT is a separate fidelity path: `scripts/verify-csharp.sh --aot`, the
C# workflow dispatch option, and `scripts/test-csharp-release-pair.sh PAIR --aot`.

Boundary checks inspect current dependencies and artifacts, not symbol names
or exact build command text. Deliberate ABI adapter signatures may carry a
local, reasoned Clippy exception; warnings-as-errors remains active.

### Window frame timing

`engine.renderer`'s `window.shown` gives each frame the window presented, with
its time (`atUnixMs`) and the step it drew: a steady 60 Hz window shows about
1,200 in 20 s, 16.7 ms apart. On Linux, measure it in a private headless KWin
with its own cache, at an absolute path (Qt ignores a relative one and uses
the desktop's):

```sh
XDG_CACHE_HOME=/absolute/new/directory dbus-run-session -- kwin_wayland --virtual \
  --socket <name> --xwayland --no-lockscreen --width 1920 --height 1080
```

In the desktop session's `~/.cache`, a private KWin rebuilds KDE's service
cache (`ksycoca6_*`) there again and again, holding its main thread about
15 ms every half second, and the window misses a refresh or two at each:
about two gaps a second of two or three refreshes that are not the Engine's.

## Window green-path check

Game UI keeps to the [green path](csharp-product-style.md#game-ui-and-diagnostic-ui),
so a UI engine for the desktop window has to pass the green path, not be a
whole browser. `scripts/green-path/check.py` checks it with real input, for one
route and one engine at a time:

```bash
python3 scripts/green-path/check.py --route x11 --window-ui servo \
  --runtime <desktop pack> --out <new directory>
```

- **Routes.** `x11` (XTest) and `wayland` (KWin's fake-input protocol, the
  window a native Wayland client) start a private headless KWin and need
  `kwin_wayland`, `xwininfo`, `spectacle` and `node`; `windows` runs on the
  Windows desktop itself (SendInput) with Python and `node` on `PATH`. A desktop
  that others use takes a desktop lease first.
- **What runs.** With `--runtime` the check starts the controller-interaction
  fixture on that pack (`--sdk-version` and `--sdk-feed` for an unpublished
  pair); with `--origin` and `--title` it uses a window product already
  running with `--live-debug`, on this session's display (`DISPLAY` or
  `WAYLAND_DISPLAY`; its KWin must allow scripting and fake input). It loads each page in `scripts/green-path/pages`
  into the window's own page through `engine.ui.eval`
  ([the page through live debug](desktop-shell.md#shape)) and drives it:
  - `audit`: the [browser features](desktop-shell.md#browser-features-in-the-window),
    each followed by a click and a key that must still reach the page;
  - `probe`: pointer lock and its relative motion, confinement, key codes and
    locations, modifiers, repeat, a key before a message sent after it, wheel,
    focus loss and its return (the window minimized and restored through KWin
    scripting or user32);
  - `drag`: pointer capture and a drop, and a button that comes up under a held
    mouse, which the release must not press;
  - `review`: `<select>` lists in the middle of a window made 400 pixels
    high, where a long list fits on neither side, and at its edge (inside the
    view under Servo, the last option reachable by keys under both),
    `multiple`, a click on a row, and the gamepad across unplug, replug and a
    reload (a uinput pad on Linux, `--vigem-pad <vpad-win.exe>` on Windows).
    The system gives such a pad to every program. On Linux the check looks
    who has it open before it presses: while a program on another display
    does, it gets no button, and the check waits up to ten minutes for it
    before the gamepad items read `not run` with its process. `--pad-idle
    <pid,...>` goes on beside processes nobody uses. On Windows the desktop
    lease covers it;
  - `pickers`: date, time and `datetime-local` choices with the keyboard;
  - `svg`: an inline `<svg>` judged from screenshots: paint from a class
    rule and from attributes, attribute and child changes in place, names
    shown by an ancestor class, `:hover` and a pointer listener, text after
    a redraw ([inline SVG](desktop-shell.md#inline-svg-in-the-window)), and
    an `engine.ui.eval` change captured once `engine.renderer` shows its
    repaint (not run on Windows);
  - `latency`: a key to the first presented frame showing the page's
    change, and the repaint's cost, from `engine.renderer`;
  - `timers`: 200 rounds of twelve timers due at once, the first allocating
    enough to start a garbage collection, while the window is minimized and
    restored again and again; every timer has to run and the window's
    process has to stay up (Servo 0.7 freed the rest of the round's
    callbacks, [servo-script patch](../rust/vendor/servo-script/RUSTY_PATCH.md)).
- **Results.** It prints a table and writes `results.md`, `results.json`, the
  page reports (`reports.ndjson`) and screenshots to `--out`, and exits 1 when
  an item fails. Differences between the engines that
  [desktop-shell.md](desktop-shell.md) documents are results, not failures;
  the table shows them as `differs`.
  An item it cannot observe reads `not run`, never `pass`. `--only page,...`
  runs some pages.

It needs a GPU and a desktop or compositor, so it is no CI gate: run it on
den-agents and den-win11 for a Servo upgrade, a change to the window shell or
another UI engine.

## Window switching

`scripts/green-path/switching.py` plays any Engine game on a Windows desktop
and switches away and back, with real Alt+Tab presses:

```bash
python scripts/green-path/switching.py --project <game> --window-ui servo --mode maximized --out <new directory>
```

- **What runs.** Rapid switching while the game loads; away for `--away`
  seconds to a window that covers it, to a small one and to a browser that
  uses the graphics card; `--switches` rapid switches, some shorter than a
  frame; the Windows key, Win+D and minimizing; minimized for a while;
  minimized and brought back by clicks on the taskbar; the window moved and
  resized with the mouse (only `--mode windowed`); away
  with a key and a button held; and from a half-typed word in a text field.
  `front` leaves the game in front for as long, to compare with: behind another
  window it draws at most 60 frames a second, unless `--say` changes
  `backgroundFrameRate`. `--only`
  picks steps, `--say` sends live-debug commands first (a level, an option),
  `--busy` sends some between rapid switches, `--partner <title>` takes a
  window already open, such as a second game. `VK_DRIVER_FILES` set to a file
  that does not exist runs the game on DX12.
- **Results.** For each step: frames and steps a second, the longest gap, the
  first frame after the return, the slowest frames by stage (acquire, draw,
  present) with the time since the switch, processor, graphics card and sound
  while away, what memory, graphics memory, handles and threads grew by, the
  warnings the log gained, and a small screenshot. A game that died, was
  started again, hangs, lost its graphics device or gave up a renderer setting
  such as DLSS, a page that stopped answering, a view that turned by what the
  pointer did over there, a camera that walks on with no key held, and a switch
  that Windows did not make, fail the run. `results.md`, `results.json`, `frames.json` and the
  game's whole log (`game.log`) are in `--out`.
- **Growth** in a step with one switch says little: `rapid` (focus) and
  `keys` (ten times minimized) show what each switch costs.

A run with the default times takes about four minutes. Like the check above
it is no CI gate: run it for a change to the window shell, the swapchain or a
UI engine, with the desktop lease on den-win11.

## Playtest warning deltas

`scripts/capture-playtest-warning-delta.mjs` is a small report writer for one
named Playwright exercise against the product's browser page. It launches
headless Chromium through the `render` workspace's `@playwright/test`, so it
needs those pnpm dependencies and a Playwright Chromium. It covers the default
streamed output; the desktop window's UI is not a Playwright page.

It independently listens for Playwright console warnings/errors,
`pageerror` events and failed requests, and, when an Engine host origin is
provided, reads structured Engine diagnostics through
`/__rusty/product/runtime/diagnostics/read`. That route answers only when the
product was started with `--live-debug`. The report retains normalized,
512-character messages and stable fingerprints with occurrence counts; it never
forwards console arguments, request/response bodies, or stacks. Failed browser
resources carry their observed URL and status.

Warnings/errors remain findings. A later confirmed browser-host baseline can
resolve an exact attachment's settled response-delivery warning
(`PRODUCT_HOST_RESPONSE_WRITE_RESYNC`); the report preserves the original warning
and records the matching baseline sequence. A queued input acknowledgement
does not prove C# execution, so queued-input or unknown delivery certainty
remains unresolved. New tabs, missing correlation, incomplete capture, and
terminal errors cannot clear that warning.

Run a named navigation-only exercise against a product host on `PORT`:

```sh
node scripts/capture-playtest-warning-delta.mjs \
  --url http://127.0.0.1:PORT/ \
  --exercise-id renderer-smoke \
  --engine-origin http://127.0.0.1:PORT \
  --output warning-delta.json
```

For a multi-step required path, pass `--exercise path/to/exercise.mjs`. That
module must export `async function exercise({ page, url })`; it owns the
explicit navigation and interactions. The capture helper owns only listeners
and report construction.

The Engine read drains a private checkpoint to its current `throughSequence`
just before the exercise, then drains that same private cursor after it.
`--engine-cursor` can make the initial checkpoint detect an already-lagged
cursor, but does not share or advance another reader's cursor. Engine capture
is optional to configure, but an omitted, failed, lagged, dropped, or
incomplete Engine capture prevents the report from saying a clean claim is
eligible.

Compare against an explicitly named prior report:

```sh
node scripts/capture-playtest-warning-delta.mjs \
  --url http://127.0.0.1:PORT/ \
  --exercise-id renderer-smoke \
  --engine-origin http://127.0.0.1:PORT \
  --baseline previous-warning-delta.json \
  --output warning-delta.json
```

Only matching schema/protocol, exercise ID, page origin, Engine origin, and
complete baseline capture are compatible. The JSON report explicitly says
`unavailable` when no baseline was supplied, `incompatible` when it cannot be
compared, or lists new/resolved/unchanged fingerprints. The helper is
report-only: warning findings and deltas do not themselves choose an exit code;
a failed browser run still exits nonzero. `cleanClaimEligible` is false for
incomplete capture, incompatible comparison, and terminal or unknown Engine
diagnostics; explicit Error findings also require disposition before a clean
claim.
