# Viewpoints and presentation observations

Products own inspection viewpoints and any player/camera changes they cause.
`CameraQueries.TryLookAtPose(position, target, verticalYawDegrees, out pose)`
provides an optional derived camera pose in degrees. Vertical targets retain
an explicit yaw; coincident or nonfinite inputs return false. Apply the result
through ordinary `CameraView` or player look state. No Engine viewpoint registry,
automatic navigation, or global pause is required.

The controller interaction fixture exposes `viewpoint.visit entrance`, `near`
and `side` through its existing product debug module. A visit explicitly moves
the player, resets its motion and publishes the camera. Its returned viewpoint
name and pose are product facts; they are not proof that a frame has appeared.

## Engine observation

The built-in `engine.renderer.presentation` debug command describes the last
frame the runtime's streamed renderer drew:

- `runtime` is the Rust-owned instance/generation/control identity.
- `frameSequence` names the frame on the frame route, and the streamed canvas
  carries the same number as `data-rusty-frame-sequence`, so a capture of the
  page can be tied to the frame it shows (`captureCorrelation:
  "frame-sequence"`). `simulationStep` and `held` are the step the frame drew
  and whether inspection time was held.
- `views.cameras` are the poses the frame drew from: motion sampled, or the
  observer camera's where it replaced a primary view's camera (`observer`).
  `views.sourceCameras` are the product's descriptors.
- Without a streamed renderer (window output, or a runtime built without a
  renderer, as in tests) the answer is `available: false`.

A requested viewpoint can be compared against the camera the frame drew from,
rather than the latest live camera readout. Record the requested name/pose
separately. `engine.renderer.frame` draws one frame now and names it, and
`engine.renderer.drawing on-demand` keeps the renderer from drawing until
asked. GPU completion and whole-world readiness are reported as unavailable.

## Captures

Three captures are available, and they show different things:

- **World frames.** `GET /__rusty/product/runtime/frames?after=N` returns the
  next frame the runtime drew, with its `RSF1` header: sequence, simulation
  step, size, format, held and video flags (see
  [architecture](architecture.md#runtime-rendered-output)). The frame holds
  the world only, not the product's DOM UI. The step in the header is the
  frame's own, so no separate observation is needed to correlate it. While
  time is held, a change draws one frame, and more of the same step only
  while they still settle: light, cards and the ray scene that are built over
  frames, and what the clouds, the fog and a temporal stage filter over them.
  The last frame shows the change in full, and then none follow, but for the
  bake of a light that changed only a little
  ([what rebakes](lighting.md#indirect-light-the-probe-volume)), whose frames
  come ten seconds later.
- **Tool captures.**
  `GET /__rusty/product/runtime/frames/capture?format=png|rgba[&width=W&height=H][&overlays=1][&view=ID]`
  draws one world frame for a tool, in stream or window output.
  - **Its own target.** It draws at the requested size, or else at the
    output's (the stream's last frame, or the window's surface). It never
    counts as a viewer and is not published to the stream, so no page or
    window changes size. It leaves the output's frames alone: under a
    temporal anti-aliasing stage it draws without the stage (no jitter, no
    temporal anti-aliasing, bilinear at the render scale), and the output's
    history goes on from the output's last frame; it reads the volumetric
    clouds', fog's and auto exposure's histories and moves none of them on
    ([temporal inputs](renderer-settings.md#temporal-inputs)). The motion
    view shows in the output's frames only.
  - **The answer.** An `RSF1` frame with a lossless PNG (format `3`, the
    default) or raw RGBA (`2`), with the simulation step and the held and
    video flags. Its sequence counts captures, apart from the stream's.
  - **Adapter.** `X-Rusty-Frame-Adapter` names the backend and adapter
    that drew it, as `engine.renderer`'s `adapter` does (`Vulkan on NVIDIA
    GeForce RTX 3080`, `DX12 on Microsoft Basic Render Driver (software)`).
  - **Cameras.** `X-Rusty-Frame-Cameras` holds the drawn cameras, as
    `engine.renderer.presentation` reports them.
  - **Overlays.** A capture leaves out what inspection shows
    ([overlays](playtest-inspection.md#overlays)) unless it asks with
    `overlays=1`. Then `X-Rusty-Frame-Overlays` holds the overlay sets it
    drew and their revisions, as `{"name": revision}`: for a view capture
    the sets that view shows, for a composition capture those the player
    view and the inspection views it drew show.
  - **Inspection views.** `view=ID` draws that
    [inspection view](playtest-inspection.md#inspection-views) instead of
    the product's composition. `X-Rusty-Frame-View` holds the view (id,
    camera pose and projection, focus) and the presentation time it shows;
    the frame header carries its step and held flag as for any capture.
  - **Window output.** A window capture holds the world only; the UI
    overlay is not in it.
  - **Held or unwatched.** While time is held, or no viewer has drawn the
    last changes, a capture stands alone. It first finishes what the renderer
    spreads over frames: the sky's light, the indirect light volume, the cards
    of scatter copies, the ground's long shadows and the ray scene. It takes
    nothing from the clouds' and fog's histories, which may show the scene as
    it was last watched. With no viewer it also moves on what an output's frame
    would: auto exposure, fog regions and the sea's foam. So the first capture
    after a change is right, and costs that work when there is some.
  - **What it does not wait for.** Deferred textures and meshes show once the
    workers have made them. A sun or sky that has only drifted a little
    rebakes the light volume when it would for a viewer
    ([what rebakes](lighting.md#indirect-light-the-probe-volume)).
  - **Tying a capture to a step.** Hold time with `engine.time.mode manual`,
    advance it with `engine.time.advance`, and capture: the header's step is
    the one `engine.time` reports.
- **Composite page screenshots.** A screenshot of the page shows the world
  frame under the product UI and HUD. Read the canvas's
  `data-rusty-frame-sequence` (and `-step`, `-held`) at capture time, or
  record an `engine.renderer.presentation` answer next to the image.

The stream draws at the size last stated, and a page states its size when
it attaches, resizes or regains focus, so a page attached beside another
(a capture beside `--headless`'s page) takes the size over and keeps it. A
harness pulling `frames` with a size changes an attached page's resolution; a harness
uses `frames/capture` instead. Tool captures are how a harness sees the world
(crew-services' engine backend names each by its step); a page screenshot is
for checks that need the product UI in the image. Record the viewport with a page screenshot. Keep product overlays and diagnostics unless the
capture says otherwise; `engine.renderer.hide` hides only the Engine metrics.

## Scene snapshots

`engine.renderer.snapshot <path>` writes the committed scene to one file: the
baseline a fresh renderer is built from (the retained world frame, the
presentation frames with ghost-plate captures, and the view composition), the
Engine state it reaches (presentation time, world revision, step, held), the
product and host identity, the manifest's renderer options, and every renderer
resource the Engine holds. A relative path resolves against the host's working
directory. It works in stream, window and headless runs and while time is
held; the answer reports the file's size, entry count and write time.

The file is a [Product container](csharp-product-project.md#release-container):
`scene.json` holds the metadata, `call.json` the baseline with its state, as
the value a renderer is handed, and `resources/<identity>` each resource. Inline
mesh streams are stored as packed binary mesh resources; a mesh of cubes stays in
the call as its faces.

`rusty-scene-render <snapshot> <out.png> [--width W] [--height H] [--frames
N] [--walk M] [--turn D]` (in the runtime pack's `bin/`) applies the snapshot to a fresh renderer on
a headless device and writes a PNG, drawn as a tool capture is. Effects run on
the renderer's own clock, so particles and other time-driven presentation can
differ from a live capture of the same held step; retained geometry, lights and
ghost plates match on the same adapter.

With `--reference` it renders a converged picture of the view's light instead,
and with `--linear` and `--compare-reference` it measures the frames it draws
against one ([a reference to judge by](lighting.md#a-reference-to-judge-by)).
