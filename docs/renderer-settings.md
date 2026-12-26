# Renderer and video settings

The options a product selects in the renderer, the player's own video options,
and how a frame is finished. Every colour here is linear; decode an sRGB
colour with `Color.FromSrgb` ([colours](csharp-lifecycle.md#colours)).

## Renderer settings

`RendererSettings` is the product's view of the renderer's pipeline features
and quality: `Read()` returns a `RendererSettingsReadout` and
`Set(RendererSettingsRequest)` replaces every setting from the next frame,
and `Read()` reports the change from the next product call.
`Describe()` returns the catalogue a product's own menu is built from, the
same one the Engine's options menu draws under [Video](#video-options). Each
`RendererSettingOptionReadout` gives:
- the setting's id, label, group and description;
- its kind (`Toggle`, `Choice`, or `Range` with min, max, step and unit);
- its Engine default, requested (the game's own) and drawn values, as text
  (`true`, `4x`, `none`, `0.75`);
- its refusal;
- whether a change needs a restart (only `RayTracedShadows`,
  `RayTracedDirectLight`, `RayTracedReflections` and `GlobalIllumination` do);
- whether it is cheap or dear, in words for a player of any game
  ([measured costs](performance.md#what-the-settings-cost)).

`Choices` lists each choice setting's values and labels by option id.
The request holds shadows on or off and their budget (0 for no limit),
ambient occlusion (`Disabled`, `ScreenSpace`, `DistanceField` or
`RayTraced`, with its strength and radius), antialiasing (`Off`, `Msaa2`, `Msaa4`, `Temporal`
([the temporal stage](#temporal-upscaling-taau)) or `Dlss`
([NVIDIA DLSS](#dlss))), the render scale (0.33 to
1: the world, viewmodel, labels and effects draw at that fraction of the
frame's size and are upscaled into it by the `upscale` pass, bilinearly
unless the temporal stage draws, while a playing video and the browser or
window UI keep their full size), vsync, the window mode (`Windowed`,
`Maximized` or `Fullscreen`, borderless; [the window](desktop-shell.md#shape)),
and the clustered lighting, GPU culling, occlusion culling and
[specular antialiasing](materials-and-shaders.md#glossy-highlights-specular-antialiasing) switches. The product manifest's
`RustyEngineProduct*` properties are the initial values
([the product project](csharp-product-project.md#renderer-settings)), so a
graphics menu starts from `Read().Requested`, changes what it offers and sets
the rest back unchanged. The selection is retained with the scene (a
rebaseline keeps it, and a scene snapshot records it); the Engine chooses
how each setting is drawn, such as the pass that computes screen-space
occlusion.

The readout carries `Requested`, what the product or its manifest asked for,
without the player's [video options](#video-options), and `Effective`, what
draws, the player's choices in it, with a refusal per setting the device draws
differently: `NoComputeShaders` (distance-field occlusion and clustered
lighting fall back to the screen-space pass and the light loop, and `ocean`,
C#'s `OceanRefusal`, which no setting asks for: a shown
[sea](ocean.md#what-drawing-costs) is not drawn, and a game may put plain water
there),
`NoIndirectDraws` (GPU culling keeps the CPU list), `UnsupportedSampleCount`
(the adapter cannot multisample at that count, so the default 4 draws) and
`NoDisplay` (streamed output has no display or window, so vsync and the
window mode are moot) and
`VsyncOnly` (the window's display has no immediate or mailbox present mode,
so frames wait for its refresh with vsync off), `SoftwareAdapter` (a
GPU-only feature on a software adapter, the temporal stage among them;
`voxelVolumes`, whose [voxel bodies](voxel-bodies.md#without-volumes) are meshes
there; and one no setting asks for: `anisotropicFiltering`, where material
textures sample trilinear),
`TooFewTextureBindings` (screen reflections on a device that binds fewer
than 18 sampled textures per shader stage, and one no setting asks for,
`voxelVolumeShaders`, on fewer than 23: a voxel body shown as a volume has
the standard shading where its material has
[a product's shader](voxel-bodies.md#cells-with-a-products-shader)),
`NoHalfFloats` ([garment solving](garments.md) on a device without 16-bit
floats in shaders; a browser's renderer has not got it, `NotBuilt`),
`NoRayQueries` (a ray-traced setting on a device made without ray
queries, or not on Vulkan), `NeedsDlss` (global illumination without `Dlss`
antialiasing), and for DLSS `NotBuilt`, `UnsupportedAdapter` and
`InitializationFailed` ([DLSS](#dlss)). A refused
setting is not an error. `Set` refuses a strength, radius or render scale
that is not finite (`CSHARP_RENDERER_SETTINGS`) and takes the rest as
given: a strength at or under 0 turns the occlusion off, a render scale
outside 0.33 to 1 draws clamped to that range and a radius at or under 0
is drawn as given, the last two warned of once with the same code.
`engine.renderer` reports the same under `settings`
([renderer statistics](performance.md#renderer-statistics)). The
`csharp-lighting-sky` fixture's `lighting.settings`, `lighting.antialiasing`,
`lighting.occlusion`, `lighting.shadows` and `lighting.pipeline` commands
exercise it.

### Temporal inputs

A temporal upscale stage reads more than the picture and its depth: the
renderer draws its inputs whenever such a stage is selected, and draws
nothing extra otherwise. Each primary frame then offsets its primary views'
projection by the next point of a Halton(2, 3) sequence, within half a
render pixel (8 points at render scale 1, more as the scale falls); labels,
inspection and offscreen views keep the unjittered camera. The world and
viewmodel passes write a motion target beside their colour, at render
resolution: per pixel, how far its point moved since the previous frame in
render pixels, without the jitter. Static and instanced meshes move by their
part's previous transform, scatter copies under it, swaying vegetation by
the wind at the previous frame's time, particles from where they were drawn
and falling rain or snow back along its fall. An animated mesh's skinned
vertices also move by their previous pose, ragdolls and severed pieces
included, and what hangs from a joint moves with it; projected decals take the
motion of the surface under them, and blended parts and particles cover
it with theirs where they are at least half opaque, as [powder
smoke](powder-smoke.md) does. A product shader's
displacement moves with its part, not on its own.

Beside the motion each opaque pixel keeps the depth its point had in that
frame, which tells a stage what was hidden then ([TAAU](#temporal-upscaling-taau)).
A voxel volume's cells each move by where the ray met them, and a piece that
comes off a body moves from where it was drawn as part of it.

Where the world leaves the sky open, the sky moves as the camera turns and
holds as it moves: it, the sun, the moon, the stars and a backdrop stand at
infinity. The flat clouds stand at their layer's distance, the volumetric
ones where the view meets them, and both drift: they move by their drift and the camera's move there, over the
sky's motion by their coverage. A water surface moves as itself, not as the
bed under it, however clear it is.

Beside the motion, each pixel carries a reactive mask: how much of the
current frame a temporal stage must take there, for detail whose motion is
no use to it. Water's ripples, foam and reflections move on their own, so
water marks half. A falling drop marks half however faint: it stands in a
pixel for one frame, which the history's many would all but hide. A particle less than half
opaque marks the share of its size it moved since the last frame, up to half;
a more opaque one only when it moved half its size. Labels and overlay lines, drawn unjittered into the
picture, mark it whole and keep the motion of what lies under them. TAAU
takes at least the mask's share of the current frame, and where a label or
line marks it takes the picture as it stands, so they neither smear nor
shimmer. DLSS takes the mask as its bias toward the current colour, and
where a label or line marks it the frame takes the picture as it stands
over DLSS's output, as TAAU does.
Sprites show the motion of what lies under them.

The stage is told its history no longer holds on the first frame with
motion, which a new renderer (a world replacement or rebaseline) starts
with, and when a primary camera cuts or first draws, the observer comes or
goes, the render resolution changes or a renderer setting does.
`engine.inspect.overlay show motion` draws the motion target in place of
the picture, the mask raising its blue
([inspection](playtest-inspection.md#overlays)), and
`rusty-scene-render --frames N --motion OUT.png` writes a snapshot's; the
motion is then drawn for the inspection alone, without a stage or jitter.

Beside the motion, the opaque world can also write three guide targets, the
per-pixel material a denoiser and ray-traced lighting read: diffuse albedo
(base colour less metalness), specular albedo (the reflectance at that view,
rising toward grazing angles) and the normal with the roughness. Blended
parts, sprites and particles leave them be, and an unlit surface writes no
albedo. A product shader's guides describe the surface it last shades
through `standard_shade`, so one that changes its material and shades that
gets guides of what it drew; one that shades in its own way gets the
surface it was handed. They draw only while something asks for them; today
that is `rusty-scene-render --frames N --guide
diffuse|specular|normal|roughness OUT.png`, which writes one as an image.
The world pass then writes 40 bytes a sample to its colour targets, more
than the 32 WebGPU guarantees: a device granting fewer draws no guides, the
readout says why (`guides_refused`), and the tool stops rather than write
the picture as a guide.

Labels and overlay lines draw at render resolution, so below render scale 1
they are as soft as the scale makes them. A tool's
[capture](presentation-capture.md#captures) is a reading beside the
output's frames: it draws without the stage, jitter or motion, at the render
scale through the bilinear stage, and leaves every temporal input to the
output, so the output's frames before and after it measure their motion
against each other and its history holds. It reads the volumetric clouds',
the volumetric fog's and auto exposure's histories and keeps none of them. A
capture while time is held or nobody watches
[stands alone](presentation-capture.md#captures) instead.

### Temporal upscaling (TAAU)

`antialiasing` `temporal` selects the Engine's temporal anti-aliasing and
upscaling stage, on every GPU and backend. The primary views draw jittered
at the render scale with their [temporal inputs](#temporal-inputs), single
sample, and the `upscale` pass gathers their frames into a history at the
output's resolution: each output pixel takes the history where the motion
says it was (a nearer surface's motion where a neighbour shows one, so a moving
edge carries its own, and that of what blends over the same surface, so a
bubble's thin rim or a spark does too; the viewmodel draws against a depth of its own while
the stage draws, so the world's depth still decides), clips it to the colours this frame shows around it,
and blends in this frame by how near its jittered samples fall, and by the
reactive mask where a surface marks it, so water's ripples cannot trail
far. A pixel whose point stood behind what was drawn there last frame has no
history: what a shot opened a hole onto, or what a door moved off, starts from
this frame alone. A moving pixel keeps fewer frames, fewest where its history lands
between the history's pixels, since each such resampling softens it: grass
and leaves swaying in the wind would otherwise blur frame after frame. The
result is lightly sharpened, more below render scale 1. The stage reads
the finished picture after tone mapping, so bloom, exposure and the image's
grading are already in it.

The render scale picks the mode:

| Mode | Render scale |
| --- | --- |
| Native TAA | 1 |
| Quality | 0.67 |
| Balanced | 0.58 |
| Performance | 0.5 |
| Ultra performance | 0.33 |

Any scale between draws too; MSAA is off while the stage draws (one setting
holds both). A software adapter refuses the stage (`SoftwareAdapter`) and
draws without anti-aliasing, bilinear at the render scale. A product
[image effect](#image-effects) draws over what the stage resolved. The
history starts again on a camera cut and whenever the
temporal inputs reset, the output's size changes or a frame draws without
the stage.

Thin vegetation (grass blades, leaf edges) still reads softer than under
4× MSAA, which keeps each pixel's shading where it falls (with its
jaggies), most while it sways or the camera moves. The stage's own cost
follows the output's size far more than the mode's. Up to a render scale of
0.7, where several output pixels share the same render pixels, it looks at
each render pixel's neighbours once, in a pass before the resolve, and holds
24 bytes a render pixel for that (12 MB for a 1920×1080 output at half scale).

`engine.renderer` reports the stage's GPU time as `upscale` among
`gpu.passes`, and the last frame's render and output resolutions and its
stage (`bilinear` or `taau`) under `gpu.upscale`; `rusty-scene-render`
reports them under `timing`, and `--last-frame OUT.png` writes the last timed
frame, as the stage shows it after the frames before it.

### DLSS

`antialiasing` `dlss` selects NVIDIA DLSS super resolution as the temporal
stage, on NVIDIA RTX GPUs with Vulkan (Windows and Linux), in an Engine
built with it. It reads the same [temporal inputs](#temporal-inputs) as
TAAU, and the render scale picks its mode as it does TAAU's; at 1 it is
DLAA. DLSS draws with the named mode nearest the render scale, at the
render scale held within the input sizes that mode takes (ultra performance
takes exactly a third of the output), and the readout's render resolution
is the one drawn.

Where DLSS cannot draw, the readout refuses it and TAAU draws in its place:
`NotBuilt` (an Engine built without it, as linux-x64 published pairs and
every CI build are; win-x64 published pairs carry it),
`UnsupportedAdapter` (not Vulkan, not NVIDIA, or a card NGX says cannot run
it, as before RTX) and `InitializationFailed` (NGX failed to start, or to
make or evaluate the feature). A software adapter refuses it as it refuses
TAAU (`SoftwareAdapter`), and draws bilinear. `engine.renderer` names the
stage `dlss` under `gpu.upscale`, with NGX's own words for a refusal as
`gpu.upscale.dlssRefused`; its GPU time is the `upscale` pass, DLSS and the
copy of its output into the frame.

DLSS comes from `dlss_wgpu` behind render-wgpu's `dlss` cargo feature
(`csharp-product-runtime`'s `dlss` forwards it), off by default: CI and
ordinary builds never need what it builds from. Building it needs:
- NVIDIA's DLSS SDK, v310.9.1 for `dlss_wgpu` 6.0.0
  (https://github.com/NVIDIA/DLSS), which is not redistributable: each
  contributor obtains it under NVIDIA's licence;
- the Vulkan headers and clang (libclang), for its bindings.

The SDK's location is build configuration for `dlss_wgpu`'s build script,
`DLSS_SDK`, and the headers' is `VULKAN_SDK` (with `LIBCLANG_PATH` where
clang is not on the path): set them in your own `~/.cargo/config.toml`
`[env]` for a contributor build, or pass the SDK to
`scripts/build-runtime-pack.sh --dlss <sdk>` (and
`build-desktop-runtime-pack-archive.sh --dlss <sdk>`). Nothing reads them at
run time. On Windows a build with DLSS links the C runtime statically
(`RUSTFLAGS=-C target-feature=+crt-static`, which the pack script sets):
NGX's library for the dynamic runtime cannot link beside the host's static
nethost. On the shared machines the SDK lives outside any repository at
`~/sdk/nvidia-dlss-310.9.1` (den-agents, with `VULKAN_SDK=/usr`) and
`sdk\nvidia-dlss-310.9.1` in the runner's home on den-win11 and
den-oldxps (with the Vulkan SDK in `C:\VulkanSDK\1.4.363.0` and LLVM in
`C:\Program Files\LLVM`).

A pack built with it carries NVIDIA's DLSS library beside the host in
`bin/` (`nvngx_dlss.dll` on win-x64, `libnvidia-ngx-dlss.so.310.9.1` on
linux-x64), where NGX loads it, and in `share/third-party/nvidia-dlss/` the
SDK's licence and the copyright and licence notices of the code inside the
library (`rust/crates/render-wgpu/dlss/NOTICES.txt`, from the programming
guide's notices), which NVIDIA asks every product shipping it to include.
The library keeps NVIDIA's signature: NGX loads nothing unsigned.

## Video options

A player chooses renderer settings under Video in the Engine's [options
menu](player-options.md#the-menu). It draws a catalogue of the settings this
pair has, without those about something the game has never drawn:
`backdropShadows`, `heightfieldShadows`, `splatCardLevelBias`, `voxelVolumes`,
`smallestCube`, `surfaceRelief`, `garmentSolving`, `volumetricFog` and
`volumetricClouds` are there once it has. What was drawn is kept with the
choices, so they are there from the next start on. The player's choices apply
over the game's own: over the manifest at startup and over every
`RendererSettings.Set`, so a game that sets its settings again does not undo
them, and a choice the player forgets returns to the game's value. `Read()`
reports `Requested` as the game asked for it, without the player's choices, so
a game that edits it with `Set(Read().Requested with { ... })` keeps its own
values, to which a forgotten choice still returns. A second edit before a frame
has drawn keeps the first. A choice shows in `Effective`, not as a refusal. The
choices are kept for the install in `engine-video-options.json` under the
persistence root, read at startup; a game run without a persistence root keeps
them for the session only, and a damaged file, or one holding a choice the
options do not name, is reported and ignored. A number outside its option's
range is chosen as given; the renderer draws the render scale and the splat
card level bias clamped to their ranges.

| Option | Group | Values |
| --- | --- | --- |
| `renderScale` | Display | 0.33 to 1 in steps of 0.01 |
| `antialiasing` | Display | `off`, `2x`, `4x`, `temporal`, `dlss` |
| `vsync` | Display | on or off |
| `windowMode` | Display | `windowed`, `maximized`, `fullscreen` |
| `shadows` | Quality | on or off |
| `backdropShadows` | Quality | on or off |
| `heightfieldShadows` | Quality | on or off |
| `steadySunShadows` | Quality | on or off |
| `shadowBudget` | Quality | `4`, `8`, `16`, `32`, `none` |
| `splatCardLevelBias` | Quality | −2 to 1 in steps of 0.25 |
| `voxelVolumes` | Quality | on or off |
| `smallestCube` | Quality | `0` (every cube), `1`, `2`, `3`, `4` pixels, of [scenes of cubes](smooth-voxel-surfaces.md#scenes-of-cubes) |
| `surfaceRelief` | Quality | on or off, of [cubes near the viewer](smooth-voxel-surfaces.md#relief-of-half-cubes) |
| `garmentSolving` | Quality | on or off |
| `ambientOcclusion` | Lighting | `disabled`, `screenSpace`, `distanceField` |
| `ambientOcclusionStrength` | Lighting | 0 to 2 |
| `ambientOcclusionRadius` | Lighting | 0.25 to 2 m |
| `volumetricFog` | Lighting | `off`, `low`, `high` |
| `volumetricClouds` | Lighting | `off`, `low`, `high` |
| `screenReflections` | Lighting | `off`, `low`, `high` |
| `specularAntialiasing` | Lighting | on or off |
| `clusteredLighting` | Advanced | on or off |
| `gpuCulling` | Advanced | on or off |
| `occlusionCulling` | Advanced | on or off |

The presets Low, Medium, High and Ultra set render scale, antialiasing,
shadows, their budget, the occlusion mode, volumetric fog, clouds and
screen reflections (off, off, low, high), voxel volumes (off in Low) and cloth simulation (on in Ultra alone), over
the player's other choices. Low draws at half scale and rebuilds the picture
with temporal antialiasing; a software adapter, which refuses that, stretches
the half-size picture. A setting the device refuses is shown with the reason, from the
same refusals the readout carries, and a refused toggle is disabled. A
ray-traced choice (`rayTracedShadows`, `rayTracedDirectLight`,
`rayTracedReflections`, `globalIllumination`, `rayTraced` occlusion) refused `NoRayQueries` on a GPU that traces rays on Vulkan,
whose device was made before a ray-traced setting was selected, is not
refused but `pending`: "Takes effect when the game restarts.", shown as a
note with the toggle still offered. The menu's route,
`/__rusty/product/runtime/player-options`, answers `GET` with these among the
player's options (each option's `value` drawn, `requested`, `gameDefault`, `chosen`,
`refused` and `pending`, whether a change needs a `restart` (only
`rayTracedShadows`, `rayTracedDirectLight`, `rayTracedReflections` and
`globalIllumination` do) and its `cost`
in words, which the menu shows with the description) and `POST` with one change: `{"choose": {"id", "value"}}`,
`{"forget": id}`, `{"forget": null}` for every choice, or
`{"preset": id}`. A scene snapshot records the player's choices, and
`rusty-scene-render` applies them, with its own feature flags as choices
over them. A game in a browser has the same menu, choices and route
([browser host](../web/README.md#a-products-page)).

A new renderer setting is declared once, with its type and Engine default,
in `renderer_settings!` (`render-model/src/settings.rs`): the renderer's
options, the player's stored choices, the product manifest, scene snapshots
and the readouts take it from there. Snapshots captured before it no longer
open; the GPU lane [fits its scenes to it](verification.md#the-gpu-lane). The
commit that adds it also adds:
- its entry in `RENDERER_SETTING_OPTIONS`
  (`render-model/src/settings_options.rs`): how a menu shows it, its
  `restart`, its `cost` in words without figures (what was measured goes to
  [What the settings cost](performance.md#what-the-settings-cost)) and its
  `gallery` experiment, so the menu and the feature gallery offer it to every
  game on that pair;
- its ABI field, mapped in `csharp-engine-services/src/renderer_settings.rs`,
  for `RendererSettings`;
- its MSBuild property's line in `_RustyEngineRendererSetting`
  (`Rusty.Engine.targets`), which a test holds to the catalogue;
- the code that draws it, and its refusal, if it has one, in
  `csharp-product-core/src/video_options.rs`.

## Exposure, tone mapping and fog

The world (lit and unlit meshes, voxel surfaces, GLB parts, sprites and
particles) draws in linear light into a 16-bit floating-point target, with the
view's multisampling, and blends there. A full-screen finish pass then
finishes it: bloom, exposure, colour grading, the tone mapping operator, then
distance fog, sample by sample at edges, and writes the average over the
background into the view's single-sample image. The background, a clear
colour or sky panorama, is drawn there first and never finished. Labels test
the world's depth sample by sample in their shader, so their edges keep the
multisampled coverage. These settings are retained camera-view state, like
the sky, and products change them at runtime, for a cave, underwater or at
night:

```csharp
engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, exposure));
engine.CameraView.SetFog(new(FogMode.Linear, fogColor, Start: 3, End: 30, Density: 0));
engine.CameraView.SetFog(new(FogMode.Off, default, 0, 0, 0));
engine.CameraView.SetBloom(new(Threshold: 1, Intensity: 0.6f));
engine.CameraView.SetAutoExposure(new(Enabled: true, Speed: 1.5f, MinExposure: 0.25f, MaxExposure: 4));
engine.CameraView.SetColorGrading(new(Temperature: -0.15f, Tint: 0, Contrast: 0.1f, Saturation: 0.2f));
engine.CameraView.SetAtmosphere(new(FogBaseHeight: 20, FogFalloffHeight: 40, HazeColor: new(1f, 0.7f, 0.45f, 1),
    HazeExponent: 8, SunRadiusDegrees: 1.5f, SunHalo: 0.35f));
engine.CameraView.SetSunShafts(new(Intensity: 0.8f, Length: 0));
```

- **Exposure** multiplies lit colour; it defaults to 1.
- **Operators.** `None` (the default) clamps at the target's range, so bright
  lights clip to white or a saturated primary. `Neutral` (Khronos PBR Neutral)
  keeps base colours true and compresses only highlights. `AcesFilmic` adds
  film-like contrast and rolls highlights toward white. `Rolloff` changes
  nothing below a linear value of 0.9 (243 of 255 in sRGB): it has no toe, so
  dark art stays exact, where `Neutral`'s offset and `AcesFilmic`'s contrast
  move it. Above that a colour eases toward 1 with its channels' shares kept,
  so a saturated flame stays its colour rather than turning white or a primary.
  Choose it for painted or pixel art whose palette should reach the screen
  unchanged, with light above 1 from emission or bloom; `Neutral` or
  `AcesFilmic` for lit, physically scaled scenes, where highlights should
  desaturate. Choose one before tuning light intensities: the same lights read
  differently under each.
  Emission and light above 1 are kept until the operator, so a lamp shade at
  full emission rolls off under `Neutral`, `AcesFilmic` or `Rolloff` instead of
  clipping.
- **Bloom** spreads the world's light above `Threshold` (linear, before
  exposure, with a soft knee below it) through six half-resolution mips and
  adds it back at `Intensity` (0 or more) before exposure and the operator, so
  a glow rolls off as the light does. It is off by default; an intensity of 0
  turns it off. A threshold of 1 keeps ordinary lit surfaces out and lets
  emission and highlights above white glow. The background does not bloom,
  except the sun's disc and halo when the atmosphere gives them a
  `SunRadiance` (below), and each view of a split screen blooms only its own
  viewport.
  A pixel whose light is infinite or no number (a shader of the product's
  dividing by 0, say) is left out of bloom rather than spread; the pixel
  itself still draws as it is.
- **Auto exposure** scales the exposure toward the one that brings the
  world's log-average luminance (weighted by coverage, background excluded)
  to `TargetLuminance`, clamped to `MinExposure..MaxExposure`, closing
  `1 - e^(-Speed × t)` of the gap in `t` seconds of presentation time, so it
  holds while the simulation is paused. The tone mapping exposure multiplies
  it, so it stays the product's brightness choice. The background is not
  exposed: choose a range that keeps the world in step with its sky (a dusk
  world raised to middle grey reads as day under a dusk sky). Left out, the
  target is middle grey, 0.18. A world tuned darker sets it near its sunlit
  average (a fifth argument, `TargetLuminance`), so
  sunlit views stay as they are and only what is darker adapts: on
  CraftSurvive 0.03 with a range of 1 to 4 lifts a forest under
  [global illumination](lighting.md#indirect-light-ray-traced-global-illumination)
  threefold and leaves open ground alone. The first
  frame after it is enabled takes its target at once. It is off by default;
  `Enabled: false` turns it off. It adapts once a frame, measuring the
  frame's first world view's viewport.
- **Colour grading** adjusts the world's colour before the operator, so the
  operator still rolls off what grading brightens. Each control runs from -1
  to 1, and 0 leaves the colour as it is: `Temperature` cools toward blue or
  warms toward yellow (white balance), `Tint` shifts toward green or
  magenta, `Contrast` scales the distance from middle grey on a log scale
  (flat at -1, doubled at 1) and `Saturation` the distance from grey (none
  at -1, doubled at 1). `default(ColorGradingRequest)` turns it off. A
  scene's warm lights pushing a cool material toward olive under `Neutral`
  are pulled back by a cooler temperature and a little saturation. Fog and
  the background are not graded, so fog still fades geometry into a
  background of its colour.
- **Fog.** `Linear` has none before `start` and is full at `end` (metres from
  the camera). `Exponential` leaves `exp(-density × distance)` of the colour,
  and `ExponentialSquared` leaves `exp(-(density × distance)²)`, which is
  clearer near and denser far. The colour is linear RGB; alpha is ignored.
  Fog blends after tone mapping, so a fog colour equal to the background
  colour fades distant geometry exactly into it. Over a sky panorama, pick a
  colour that matches its horizon. Solid surfaces are fogged by the depth
  buffer. What blends over them (water, glass, sprites, particles, splats,
  smoke, rain, and world labels) is fogged at its own distance, and what shows
  through it at that of what is behind. The background is not fogged, so over
  it only the fog in front of the blended thing is drawn. An added light
  (`Additive`) dims with distance and brings no fog. Debug lines take the fog
  of what is behind them, and `AlwaysOnTop` labels none. Where blended things
  that the fog hides unlike shares of overlap, only their sums are known:
  bright ones far off can darken a near one under a tone mapping curve or where
  the picture is overexposed. This takes three
  targets of the picture's size, 25 MB at 1920 × 1080 and 100 MB with 4x MSAA,
  which only a view with this fog and something that blends has. The time it
  costs is that of the pixels something blended covers. Rain and snow need
  none of it. A device that can't draw `rg11b10ufloat` or 36 bytes a sample
  fogs what blends as what is behind it.
- **Atmosphere** makes the fog read as air, and puts the sun in the sky.
  The sky's sun is the brightest enabled directional world light, unless
  `SkySunDirection` places it. All zero (`default(AtmosphereRequest)`)
  turns it off, and each part is off at zero:
  - Fog has its `SetFog` density at `FogBaseHeight` (render world y) and
    thins by `e` every `FogFalloffHeight` above it, thickening below.
    Each fragment takes the mean density along its ray from the camera,
    so valleys fill and distant peaks stand clear.
  - Looking toward the sun, the fog colour turns toward `HazeColor`
    (linear RGB) by the cosine between the view and the sun raised to
    `HazeExponent`. A larger exponent gathers the haze closer to the sun.
  - The sky, panorama or clear colour alike, shows a disc of
    `SunRadiusDegrees` and a halo a few degrees wide of
    strength `SunHalo`. Both take the sun's colour, dimmed when its
    intensity is below 1, and follow its direction.
  - `SunRadiance` (0 or more) gives the disc a linear HDR radiance of its
    own, in the sun's colour, whatever its intensity: a sun dimmed toward
    the horizon to light the ground less keeps a bright disc. The halo
    glows at `SunHalo` as a radiance too, so a halo above bloom's threshold
    blooms as well. The sky shows them at full brightness (at most 1), and with
    [bloom](#exposure-tone-mapping-and-fog) on they bloom like an emissive
    surface: their radiance is drawn at bloom's half resolution, less what
    the clouds cover, and bloom adds it where the world leaves the sky open.
    No other pass sees it. Opaque surfaces and the
    [backdrop](skies.md#the-backdrop) in front of the sun hide it and its bloom, and
    a translucent surface dims it by its opacity. Shafts still stream past
    them. It costs one half-resolution pass, timed with `bloom-exposure`,
    plus the flat layer's noise near the sun under flat clouds or one read
    of the volumetric clouds under those.
  - `SkySunDirection` (world space, toward the sun, any length) places the
    sky's sun apart from the ground's light, in `SkySunColor` (linear RGB)
    at `SkySunIntensity`. Its disc and halo,
    the haze, sun shafts and the [clouds](skies.md#clouds)' light take it; the
    world stays lit by its lights. A product that keeps its twilight light
    above the horizon, so the land stays lit after sunset, places the real
    sun below it here. Zero takes the brightest directional light.
- **Sun shafts** stream light from the sun past whatever stands in front of
  it: a tree line at dusk, a doorway. At half resolution, the sky the world
  leaves uncovered near the sun is blurred along rays toward the sun, and
  added in the sun's colour at `Intensity` (0 turns them off) before
  exposure and the operator, as bloom is. `Length` (0 to 1, clamped) is how
  far the rays reach, as a fraction of the way from each pixel to the sun;
  0 takes the Engine's default, 0.6. The sun is the atmosphere's sky sun:
  its `SkySunDirection`, or the brightest enabled directional world light.
  The shafts fade out as the sun
  nears the horizon or moves half a view beyond its edge, and draw nothing
  below the horizon or behind the camera. Each view of a split screen
  treats its own viewport.
- **Captures.** `RenderOutput.CaptureImage` uses its request's own exposure
  and tone mapping, without auto exposure or colour grading. It keeps the
  scene's fog, atmosphere, bloom, sun shafts and sky light as it keeps the
  scene's lights, whichever background it selects.

Changing any of these recompiles nothing: they are values in uniforms, so a
product may update them every frame. Fog and tone mapping do not change
`Voxel.SampleDirectLighting`, which reports linear light.

A product shader's `shade` returns linear colour, and the finish pass
finishes every fragment; `rusty::finish::finish` returns its colour
unchanged, so calling it changes nothing.

The world's target costs 8 bytes a sample (66 MB at 1920×1080 with 4×
multisampling), plus a single-sample copy (17 MB) and bloom's mips (6 MB)
while bloom or auto exposure is on. `engine.renderer` times the frame's first
world view's `world`, `particles` (soft sprites and billboards, in the frames that draw them), `bloom-exposure` and `finish` passes
([performance](performance.md)). On a software adapter the finish pass and
bloom with auto exposure are a large share of a light scene's frame.

## Image effects

A product can run its own WGSL over each primary view's finished picture:
raindrops on the view, a lightning flash, a shimmer or blur.

```csharp
var shader = engine.Graphics.OpenResource(new RenderResourceRequest("flash.wgsl")).Handle;
engine.CameraView.SetImageEffect(new ImageEffectRequest(shader, new Vector4(flash, shimmer, 0, 0)));
```

The `.wgsl` defines `fn image_effect(pixel: ImagePixel) -> vec4<f32>` and
imports what it needs from `rusty::image`:

- `ImagePixel` carries `uv` (0 to 1 across and down the picture), `color`
  (the finished colour there, alpha its coverage), `distance` (how far along
  the view the world there is, in metres, by the camera of the view the pixel
  is in; the far plane's over the sky), `sky` (whether nothing of the world is
  there), `viewmodel` (whether the viewmodel covers it) and `time` (the
  presentation time in seconds, modulo a day).
- Where the viewmodel is drawn, `color` is the viewmodel's while `distance` and
  `sky` stay the world's behind it, at every antialiasing setting. An effect
  that tints or outlines by distance leaves a held weapon alone with
  `if pixel.viewmodel { return pixel.color; }`. `viewmodel` is false where the
  viewmodel only blends (smoke, a glow, a sprite with `SpriteBlendMode.Alpha`),
  since that writes no depth.
- `picture_at(uv)` samples the finished picture anywhere, filtered, so an
  effect can refract, shift or blur it. `picture_size()` is its size in
  pixels.
- `effect_parameter(0..3)` reads `Parameter0` to `Parameter3`, and
  `effect_texture_a(uv)` / `effect_texture_b(uv)` read `TextureA` and
  `TextureB` (white when unset, or once its texture is
  [released](skies.md#blend-authored-time-of-day-skies)): a droplet normal map, a noise.

The result replaces the pixel. The picture is finished first (fog, grade,
tone mapping, bloom), so the effect works in display values, and the
product UI draws over it. Under a temporal stage ([TAAU](#temporal-upscaling-taau)
or [DLSS](#dlss)) the picture is what the stage resolved at the output's
resolution, anti-aliased, and `distance` and `sky` are still the render
resolution's nearest. Otherwise the picture is the render scale's when there is one, and
the effect upscales it. Under a temporal stage the effect needs a picture
of the output's size beside the output, 4 bytes a pixel (14.7 MB at
2560×1440).

While an effect is set, each primary view draws into a picture of its own, the
viewmodel against a depth of its own (4 bytes a sample: 33 MB at 1920×1080
with 4× multisampling), and one full-screen pass runs the effect into the
view, timed as `image-effect`. `Shader` handle 0 removes the effect, and the
views draw straight into the target again. Releasing the shader's resource
while the effect is set removes it too, with a `CSHARP_RENDER_RESOURCE_IN_USE`
warning, and the renderer lets the shader go once no material holds it, so
swapping effect shaders per region does not grow GPU memory. A shader handle
the product released, even one whose shader a material still holds, or never
opened leaves the effect off, with one `CSHARP_IMAGE_EFFECT` warning per
handle. A handle to a resource that is not a shader is refused. A shader that
does not compose leaves the effect off, and the renderer's skipped ops name
its file and line. A shader may define both `shade` and `image_effect`.
