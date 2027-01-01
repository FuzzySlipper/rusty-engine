# Rusty Engine documentation

This is the small, current documentation set for Rusty Engine's packaged C#
downstream lane. CoreCLR is the normal development loader and NativeAOT is an
explicit fidelity/release path. The pages describe what the source does now,
not a promise that every Rust API is exposed to C#. History stays in Git and
Den, not here.

The root [README](../README.md) is the repository landing page and
[AGENTS.md](../AGENTS.md) is the compact task-time guidance.

## Architecture

- [Architecture overview](architecture.md): the Rust, generated C#, C# product
  and TypeScript layers, source owners, runtime-rendered output, packaging.
- [Desktop shell](desktop-shell.md): the native window, `render-wgpu` on a
  window surface with the product UI composited through Servo or Chromium.

## C# SDK

- [C# SDK guide](csharp-sdk.md) is the downstream entry page: start, run,
  update and troubleshoot a product with the `rusty` CLI. Its references:
  - [product project, build and staging](csharp-product-project.md);
  - [lifecycle and services](csharp-lifecycle.md);
  - [managed helpers](csharp-helpers.md) (`EntityStore` and Engine adapters,
    class components, `Stat`/`Track`, optional `InventoryEdit`, explicit
    save/debug);
  - [offline images and GLB export](csharp-offline-images.md);
  - [implicit surfaces and other runtime services](csharp-implicit-surfaces.md).
- [C# capability map](csharp-capabilities.md) inventories the generated
  service families, managed helpers and native runtime mechanisms. The
  generated contracts and their Rust ABI sources are authoritative over it.
- [C# SDK/runtime distribution](csharp-distribution.md): the release
  pair on each platform, the desktop pack, the web pack, the pin, the shared cache, release notes and
  migration notes.
- [C# product style](csharp-product-style.md): a recommended product-side
  organization that needs no hidden Engine framework.

## Engine services

- [World interaction and controller aim assistance](controller-interaction.md):
  containers/doors, sticky targeting, controller aiming, and agent testing
  without pixel hunting. Start with `interaction.inspect`.
- [World streaming and state contract](world-streaming-contract.md): movement
  support, sparse block state and Engine call affinity.
- [Voxel residency and edit costs](voxel-budgets.md): how voxel changes apply,
  limits and how to measure their cost.
- [Smooth voxel surfaces and densities](smooth-voxel-surfaces.md): surface
  modes and characters per material, densities and brush edits, and collision
  that follows the drawn surface.
- [A world that reacts](reacting-worlds.md): how fire, smoke, water, blasts, weather,
  shocks and sound work on one world of voxels together, who acts on whom, a whole
  example, and what to turn. Begin here for voxel bodies, voxel places and what
  burns, flows and blows up in them, each of which has its page below.
- [Voxel bodies](voxel-bodies.md): destructible objects made of voxels, cut by
  batches of hits and split into the pieces that come loose.
- [Cube objects](cube-objects.md): tables, vases, barrels and lamps of small cubes from
  the Voxel Lab's files, that lie asleep until they are pushed, broken or burnt.
- [Heightfield terrain](heightfield-terrain.md): product-sampled ground in
  geomorphing clipmap rings about a focus, drawn and picked by the Engine.
- [Vegetation fields](vegetation-fields.md): grass, plants and placed things
  grown in tiles over product-sampled ground, beyond any voxel residency.
- [Voxel places](voxel-places.md): a building, a cave or a level whose rooms
  and openings the Engine keeps, for what flows through them.
- [Smoke and heat](smoke.md): smoke and heat through a voxel place, from the
  product's fires to what a point, a room or a line of sight holds.
- [Powder smoke](powder-smoke.md): the smoke of muskets and guns in the open,
  how it hangs and drifts, and how much is seen through it.
- [Fire that spreads](fire.md): what the product says can burn catches, chars,
  burns down and goes out, over a session's voxels and over open ground.
- [Crowds](crowds.md): hundreds of walkers over a session's navigation grids
  that go round one another, take turns at doors, keep ranks, flee and make way.
- [Blasts](blast.md): charges whose fronts run through a voxel place's rooms and
  round corners, break what is weaker, throw bodies, smoke, flames and water, and
  are heard as late and as muffled as they are far off.
- [Ground that takes marks](ground-marks.md): snow, mud, sand and ash that feet,
  wheels and bodies press into, that hold the mark and fill again.
- [The sound of what touches](impact-sounds.md): things that hit, scrape, roll and
  come down sound by their material, size and force, with no recorded clip.
- [Water in places](place-water.md): water that stands, falls and presses
  through a voxel place's rooms and holes, floats bodies and is drawn.
- [Water fields](water-fields.md): regions of moving column water over a
  product's ground, advanced on an Engine worker through admitted time,
  sampled and drawn.
- [Oceans](ocean.md): an open sea's waves from wind, swell and a coast,
  sampled for swimmers, cameras and floating bodies, and drawn from the
  horizon to under water.
- [Lighting](lighting.md): retained lights and shadows, indirect light, ray
  tracing and its cost, ambient occlusion, and voxel irradiance queries.
- [Skies](skies.md): the sky's light, panorama blending by product clock, sun,
  moon, stars, clouds and the backdrop.
- [Weather from fronts](weather-fronts.md): rain, cloud, fog and wet ground from
  a game's fronts, shaped by its hills, and a forecast that agrees with them.
- [Weather and wind](weather.md): precipitation, wet and snowy surfaces,
  volumetric fog and the wind.
- [Materials and shaders](materials-and-shaders.md): the standard shader,
  product shaders, water, screen reflections and decals.
- [Player options](player-options.md): the options menu, a game's own options and
  its keys, the way round its screens without a mouse, and
  the Engine's sound levels, kept for the install.
- [Renderer and video settings](renderer-settings.md): render scale, temporal
  upscaling (TAAU and DLSS), the player's video options, exposure, tone
  mapping, fog and image effects.
- [Portable assets](portable-assets.md): Engine-owned sprite/model semantics
  over loose files and bundles.
- [Appearance tweens](appearance-tweens.md): Engine-played hops, squash and
  stretch, punches, shakes and fades over published objects.
- [Parts rigs](parts-rigs.md): rig-c 2D rigs played by the Engine and drawn
  as upright pieces in the world, with a view per heading.
- [First-person held weapons and arms](first-person-held.md): authored held
  motion played as tweens, sway and head bob, and arms that reach and hold
  by rig profile, or play baked arm clips with the look riding the hand.
- [Parahuman characters](parahuman-characters.md): bodies built from
  Asset Studio parahuman bundles and recipes, fitted to a clip pack's rest,
  with faces the Engine animates as portraits.
- [Gaussian splat characters](splat-characters.md): GLBs whose mesh is a
  cloud of Gaussians, sorted on the GPU and blended in display space.
- [Skeleton poses](skeleton-poses.md): two-bone IK, joint overrides, twist
  joints and morph target weights over animated meshes, evaluated once by the
  Engine, reading the evaluated joints, and the standard full-body rig's
  description.
- [Recorded audio](recorded-audio.md): clip containers and device playback.
- [HTTP downloads](http-downloads.md): outbound HTTPS fetches, POST and PUT
  requests (JSON to a local agent or model server), library downloads and
  update checks.
- [Multiplayer sessions](multiplayer-sessions.md): hosting and joining by
  invitation, delivery guarantees, chat, and running a relay.
- [Rope physics](rope-physics.md): Dynamics tethers, character coupling,
  bodies floating in water and on waves, and ships' hulls.
- [Limited joints and ragdolls](ragdolls.md): hinges and cones between
  Dynamics bodies, animated characters that fall as ragdolls, and simulated
  bones (a cape, a tail) hanging from bones that follow the pose.
- [Solved garments](garments.md): a near character's skirt or cloak moved as
  cloth by the renderer.
- [Soft bodies](soft-bodies.md): cloth and elastic volumes in a Dynamics
  world, pinned, driven, attached to bodies or bones, blown by wind and drawn
  by the Engine.
- [Surface crawlers](surface-crawlers.md): small movers whose up follows the
  floor, wall or ceiling under them, over edges, letting go to fall, and
  surface grids that route them across floors, walls and ceilings.
- [Contact queries and melee](contact-queries.md): every actor a volume
  overlaps, ordered per-part contacts of a turning swing, poses sampled at
  simulation time, and a diagnostic copy of the collision in a box.
- [Implicit topology on ambiguous faces](implicit-topology-diagnosis.md): how
  implicit meshing resolves ambiguous faces.

## Inspection, diagnostics and verification

- [Playtest inspection](playtest-inspection.md): held time, the observer
  camera, drawing mode and the product playtest modules.
- [Recording and replaying a play session](replay.md): the same minutes
  again, and where they first differ.
- [Viewpoints and presentation observations](presentation-capture.md): frame
  identity and captures.
- [Rendering demos](demos.md): scenes to look at and to measure the renderer
  with, each started by name.
- [Performance diagnostics](performance.md) and
  [runtime profiling](runtime-profiling.md): regression lanes, renderer
  statistics, callback timing and native profiles.
- [CoreCLR diagnostics](coreclr-diagnostics.md): runtime process discovery,
  managed profiling, callback breakpoints over SSH, and dumps.
- [Verification notes](verification.md): CI lanes and the report-only
  playtest warning-delta capture.

## Working on the Engine

- [Agent review](agent-review/README.md): reviewer lanes and packets.
