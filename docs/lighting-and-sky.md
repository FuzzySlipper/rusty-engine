# Voxel lighting and product-driven skies

Use retained `Graphics` lights for cave and torch illumination. They support
point/spot attenuation and directional light. `ShadowIntent.Requested` draws
shadow maps only when the renderer enables shadows (`render-wgpu`
`RendererOptions::shadows`). A C# product enables them for both streamed and
window presentation with `RustyEngineProductSceneShadows` set to `enabled` in
its project. The default is `disabled`; requesting a light's shadows alone does
not enable the renderer. The CPU sample below uses each light's intent independently. Set
`RustyEngineProductDefaultWorldLights` to `disabled` for a dark unlit world;
otherwise the default neutral rig lights it. Emissive material
color makes a surface visible but does not emit light onto other surfaces. Pair
a torch's emissive appearance with a retained point light when it should light
its surroundings. Updating or disabling that light changes the same retained light.
Sprites emit the same way, so a lantern's iron can take the night while its
flame shines: [`SpriteMaterialDescriptor`](csharp-lifecycle.md#sprite-emission)
takes `EmissionColor`, `EmissionIntensity` and an `EmissionMap`. The emission
adds after the sprite's lighting in every lighting mode, before bloom and the
tone operator, so above 1 it blooms as a material's does.

Every colour on this page (lights, the hemisphere's ground, fog, haze, clouds,
volumetric fog, precipitation, water, the background) is linear; decode an
sRGB colour with `Color.FromSrgb` ([colours](csharp-lifecycle.md#colours)).

## Shadows

Each shadowed light renders the scene into layers of a shadow atlas: four
cascades for a directional light, one layer for a spot light, six for a point
light. Every shown part of the scene layer casts, so a new object needs no
shadow setup, unless its appearance fact says `ShadowCasting.None`: a water
plane, glass or a fog card then throws no shadow, and small clutter costs no
caster draws; it still receives shadows. A layer draws only the casters inside
its view and, for a point or spot light with a `Range`, the ones that range
reaches. Give lamps a range: a lamp without one casts from everything within
500 m of it.

A directional light's shadow follows the camera, wherever its node is. Its
cascades split the view from the camera's near plane out to the light's
`Range` (set `HasRange`; 100 m by default, never past the camera's far
plane), each nearer cascade covering less ground in more detail. Receivers
blend from one cascade into the next, and the shadow fades out at the range.
A longer range spreads the same maps over more ground, so near shadows get
coarser. Each world view, a capture included, fits the cascades to its own
camera, so a composition that draws several world views a frame renders them
once for each. The brightest casting sun also casts in
[the backdrop](#the-backdrop), through four cascades of its own.

A blended material's parts cast no shadow (a lake does not shadow its bed,
glass throws no block of dark) unless the material sets
`TranslucentShadow`, when they cast as opaque parts do. A layer re-renders
only when its view changes (the light moves, turns or changes range; a
cascade when the camera moves) or a part in it is added, removed, moved or
posed. A lamp that flickers by changing colour or intensity
re-renders nothing, and a moving object re-renders only the layers that see
it.

### Quality and budget

A light's descriptor tunes its own shadow:

- `ShadowResolution`: texels on a side of each of its layers, 256, 512, 1024
  or 2048 (other values round up; 0 takes the default: 512 for point and spot
  lights and an ambient light's sky, 1024 for each cascade). Layers share
  2048² atlas pages by size, so a 2048 layer takes a page, a 512 one a
  sixteenth. A lamp a metre from a wall needs fewer texels than a sun.
- `ShadowSoft`: a wider filter, 5×5 samples rather than 3×3, for softer edges
  at more sampling cost.
- `ShadowPriority`: which lights a shadow budget keeps (below).

Casters draw with a slope-scaled depth bias, and receivers look a layer up
from a point moved one and a half of its texels along their normal, so lit
surfaces do not shadow themselves at any resolution or distance.

`RustyEngineProductShadowBudget` caps the shadow layers rendered at once
(0, the default, for no limit). With a budget, the Engine chooses which
requesting lights cast each frame: higher `ShadowPriority` first, then nearer
the camera (a directional or ambient light counts as nearest), each while its
layers fit; a light already casting counts a metre nearer so the choice does
not flicker. The others light without a shadow. A product keeps its intents and
priorities and needs no nearest-N policy of its own. `engine.renderer.status`
reports the layers, pages, budget, casting lights, the renderer handles of
lights the budget left out, the layers and casters re-rendered last frame, and
the atlas's GPU bytes (`atlasBytes`, every allocated depth page). Its
`gpu.passes` time a frame's shadow-layer rendering as `shadows`, in the frames
that render layers; with no layers it reads no frames.

A point or spot light's layer re-renders only when a caster in it moves. A
caster that moves while the layer draws it (a posed character, a door, a
carried prop) becomes dynamic for that layer, and in every layer, cascades
included, so is a caster whose stage moves it with time (wind, a product
caster stage). The layer keeps its static casters' depth in a static cache
and, while only dynamic casters, swaying sprites or the selected scatter
copies change, restores that depth and redraws just them: one walking
resident among thirty props draws one caster per face, not thirty-one, and
a swaying tree among a town's houses redraws the tree, with the same
shadows. A static caster that moves, joins or leaves renders the static
depth once more. The cache is a depth array the size of the atlas, built
the first time a layer has a dynamic caster (`staticCacheBytes`). A cascade
draws whole in a frame its view changed: the camera moved or the light
turned. Each turn of a sun culls and redraws its cascades' static casters,
so a product that turns its sun by small steps many times a second pays
that every few frames; the sun's direction needs to change only as fast as
the shadow visibly moves.

### Ray-traced sun shadows

`RayTracedShadows` (`RustyEngineProductRayTracedShadows`) traces the
brightest casting sun's shadows in the world as rays, one a pixel toward
the sun from the view's opaque depth, in place of its four cascades; a
blended part traces its own. `gpu.passes` times the depth and the rays as
`ray-mask`. They reach as far as the cascades
would (its `Range`), and are as sharp at 80 m as at 1 m: no texel steps, no
cascade seams, no gap where an object meets its shadow. Under a temporal stage
(`Temporal` or `Dlss` antialiasing) each pixel's ray leans to a point of the
sun's disc, by blue noise that turns each frame (the atmosphere's `SunRadiusDegrees`, the
real sun's 0.27° at least), and the stage gathers a penumbra that widens
with the distance from the caster; with MSAA the shadows are hard. The
other lights and the [backdrop](#the-backdrop) keep their shadow maps.

The rays meet what the cascades would draw, from the renderer's
[ray scene](performance.md#renderer-statistics): the scene layer's shown
parts that cast, swaying with the wind, and the scatter copies within the
sun's reach. A masked material casts where its base texture's alpha, times
its part's and vertices' colour alpha, reaches the cutoff, read at the
mesh's uv through the sampler its material binds, a voxel surface's tiling
included (a triplanar material's projection is not followed). Per-vertex flutter, morph targets and a product shader's
`displace` stage are not seen: rays meet rest geometry. A product shader's
`cast_shadow` does not run; its parts cast whole.

It draws on a GPU with ray queries on Vulkan. A device asks for them only
when the setting is selected as it starts (the manifest or a saved player
choice); selected later, it is refused with `NoRayQueries` until the next
start, and the catalogue marks it `restart`. A software adapter refuses it
(`SoftwareAdapter`). Refused, the sun's cascades draw.

## Dark caves: an ambient light's sky

An ambient light reaches every surface alike, so on its own a cave is as
bright as the open ground beside it. Give the sky's ambient light
`ShadowIntent.Requested` (with renderer shadows enabled) and it reaches a
surface only where the sky above it is open: ground under rock, an overhang
or a roof loses it, fading over about a metre at a cave mouth, while open
ground and the walls facing out of it keep it. Keep a second, unshadowed
ambient light for the fill a dark interior should still have, and torches for
the rest.

- The sky is looked at straight down over a square centred on the light's
  position and snapped to its texels, so move the light with the player (or
  camera) in a large world. The square is 64 m a side by default; the
  light's `Range` (set `HasRange`) is half its side, so a landscape's view
  distance or one room gets its own extent. A wider square spreads the same
  texels over more ground (raise `ShadowResolution` with it). Outside the
  square nothing is occluded.
- It is one more shadow layer: every shown part inside the square casts into
  it, and it re-renders only when the square moves or a part in it changes. Each lit fragment takes 25
  more comparison samples. Meshing is unchanged.
- It is presentation only. `Voxel.SampleDirectLighting` (below) still treats
  ambient light as unoccluded.

## A hemisphere light

`LightKind.Hemisphere` lights a surface from the sky above and the ground
below, blended by how far it faces up: its `Color` is the sky's, its
`GroundColor` the ground's, both scaled by `Intensity`
(`LightDescriptor.Hemisphere(sky, ground, intensity)`). The Engine's neutral
rig lights the world with one, so a product that disables the default world
lights (`RustyEngineProductDefaultWorldLights`) to own its lighting makes its
own rather than falling back to a flat ambient. It casts no shadow, metals
reflect it as they reflect ambient light, and `Voxel.SampleDirectLighting`
blends it by the sample's normal.

## Indirect light: the probe volume

An ambient light's sky ([above](#dark-caves-an-ambient-lights-sky)) darkens
a cave under one light; the probe volume lights an interior from what is
actually there. `CameraView.SetIndirectLight(new IndirectLightRequest(center,
extent, spacing, bounces, ambient))` asks for one volume over the box
`center ± extent`. The Engine places probes `spacing` apart (0.5 to 8 m, at
most 262,144 probes) on a world lattice, traces 64 rays from each through
the world's shown opaque triangles, and keeps what arrives as low-order
spherical harmonics (four RGB coefficients a probe). A ray that leaves the scene sees the sky:
the hemisphere light, the sky's light when it is on, and the ambient light
when `ambient` is `IndirectAmbient.Sky`. A ray that hits a surface sees its
emission (times its emission map's mean) and its colour (times its texture's
mean, or its atlas region's) lit by the directional, point and spot lights that reach it through shadow
rays; `bounces` passes (1 to 4) carry that light on, each pass one bounce
further. A probe inside rock is filled from its neighbours: one on a wall's
surface from the side its rays found open, one inside the wall from the side
its nearest way out faces.

Where the volume covers a surface the standard shader samples it trilinearly
(offset along the normal) in place of the ambient and hemisphere rows and
the sky's light, fading back to them over one cell past the box; metals
reflect it. With `IndirectAmbient.Sky` an enclosed room gets only what its
torches bounce and what comes in through its openings, so a cave is dark by
itself and a doorway spills daylight a few metres in. With
`IndirectAmbient.Floor` the ambient light stays everywhere and the probes
add the hemisphere, bounce and emission over it, for a product whose ambient
is a deliberate fill. An extent of zero turns the volume off; the next frame
draws exactly as before.

- The volume is kept in 16 m bricks. The bake runs on a worker thread, never
  the render thread, which only names the parts there are, those that changed
  since the last bake anew: the worker poses the skinned meshes, builds a tree
  over the triangles of each mesh it has none of yet and a small one over the
  parts, then bakes a few bricks at a time, and each brick uploads alone while
  the old probes keep drawing. A mesh's tree stays as long as a part draws the
  mesh, so what moves, or a volume that does, costs its bricks and no tree but
  a pose's. In a browser the skinned meshes are posed on the thread that draws
  and that worker is [a module of its own](../web/README.md#the-renderer-module),
  on one core. A retained change rebakes only what it reaches: a part's move,
  mesh, visibility or material rebakes its cells and the ones around them, and
  so does a material or texture definition for the parts drawing it (one
  nothing draws yet, such as a streamed chunk's new terrain palette variant,
  rebakes nothing); a point or spot light the cells within its range plus one;
  the sun, the sky, an ambient or hemisphere light, or a texture the sky shows
  every brick. A sky whose light is off rebakes nothing, and neither does what
  changes more than a brick beyond the volume: the next bake sees it as it is
  by then. A part that glows reaches farther, to the cells its glow still
  lights by an irradiance of 0.01 or more (its emission's luminance times the
  area of its bounds' faces, over the square of the distance): a panel 3 by
  4 m at a luminance of 4 about 70 m, a core of 0.4 m at 2 no farther than
  any part. Beyond that, a probe one of whose rays happens to meet it keeps
  that ray's light until its brick rebakes.
- A flicker rebakes nothing. A point or spot light that only
  changes colour or brightness rebakes once a channel is more than 25 % of
  the brighter level from the one its bricks were baked at, so a flame
  flickering by up to about 14 % either way leaves the volume alone, while a
  lamp switched on or off, a lasting dim, a slow fade as it adds up, a move
  or a new range does rebake. Until then its bounced light stays at the
  baked level and its direct light follows it. A part rebakes once it is a
  centimetre (or a hundredth of a turn) from where its bricks last saw it,
  or its mean colour, emission or mesh changes: a texture stepping through a
  flipbook, a body at rest and the viewmodel rebake nothing.
- A day that passes rebakes as it adds up. The sun, the sky and an ambient or
  hemisphere light rebake every brick once their light on a surface may differ
  by more than 5 % from what the volume was baked from: the sun after it has
  turned 2.9 degrees or its colour or brightness has changed that much, the
  sky once its mean colour or the blend of its two panoramas has. One that
  jumps rebakes at once, and one that stopped within the 5 % is baked as it
  stands ten seconds later. Until then the bounced light stays as baked while
  the direct light follows.
- Bakes start once the scene has been still for a quarter second, so a world
  built over many frames bakes once; while something inside keeps moving every
  frame they start every two seconds instead. Moving the request's centre
  scrolls the volume: probes still covered keep their values, only the newly
  covered bricks (and a brick the old box only partly covered) bake, and until
  they do they draw the nearest old probe's value. `engine.renderer` reports
  `gpu.indirectLight`: probes, probes filled from neighbours, triangles of the
  parts it traced, bricks and bricks pending, the last brick's and the slowest
  brick's milliseconds, the last batch's milliseconds and brick count, the
  bakes so far, the last frame's upload bytes, and the volume's GPU bytes. A
  brick's bake grows with its probes (halving the spacing gives a brick eight
  times the probes), its rays' bounces and, more slowly, what its rays pass,
  and a brick's probes bake in parallel. The first bake of a whole volume
  costs its bricks together plus the trees of the world's meshes. Starting a
  bake while the sky's light is on reads its irradiance back from the device
  (144 bytes, a short wait on the render thread). When the sky changes just as
  a bake starts, that bake still sees the last sky, and the volume bakes again
  once the new one's light is built.
- The light inside geometry is filled from the probes outside within three
  steps, the same in whatever order the bricks bake. A passage narrower than
  the spacing may hold no probe: the volume then lights its first three
  spacings or so as the room it leaves, and the rest not at all, so give such
  passages a smaller spacing. The bounced light does
  depend on it: from the second bounce on a brick reads its neighbours as they
  were when the batch began, so a volume that moved somewhere and one first
  baked there differ a little, by at most 9 of 255 in pictures of two dungeons
  from where a player stands, and less each time their bricks bake again.
- Walls thinner than the spacing keep the light beyond them out. Each
  probe's bake also casts a ray along each axis to see whether a wall lies
  within the next spacing, and the shader moves its trilinear sample to its
  own side of a wall across its cell, by as much of the cell's face as the
  probes that met the wall cover there. A sample reads only probes on its
  side of a closed wall, still reads through an opening such as a door, and
  changes smoothly from cell to cell: a closed room with 1 m walls under
  2 m probes stays dark in daylight, and away from walls the volume reads as
  plain trilinear sampling does. On a software
  adapter the one-read encoding (below) keeps no walls, so there a wall
  thinner than the spacing still lets about a fifth of the light beyond it
  through: keep the spacing at or under such walls' thickness if that
  matters on software rendering.
- It is one volume. A product moves it with the player in a large world by
  re-requesting it at a new centre; keep the spacing, extent, bounces and
  ambient the same so the move scrolls instead of starting over.
- Per lit fragment the shader adds three trilinear reads of one small 3D
  texture (RGBA16F, 32 bytes a probe with its cell's walls), six for metals
  and under the sky's light, plus one unfiltered read of the cell's walls,
  all part of the `world` pass. The walls cost each probe three short rays
  in the bake. On a software adapter filtered reads are expensive, so there
  the Engine uploads a one-texel encoding instead, the ambient coefficient
  in colour and the vertical coefficient's luminance (sky above, torch-lit
  floor below; no horizontal direction), and the shader reads it once.
  `rusty-scene-render
  --indirect-light cx,cy,cz,ex,ey,ez,spacing,bounces[,floor]` bakes a volume
  before its frames and reports it under `gpu.indirectLight`.

## Indirect light: ray-traced global illumination

`GlobalIllumination` (`RustyEngineProductGlobalIllumination`, `off` or
`rayTraced`) traces the world's indirect light in place of the probe volume,
the ambient and hemisphere rows and the sky's light. The opaque world draws
direct light alone. Half the pixels then trace one path each from their depth
and guides, in a checkerboard that turns each frame, the others taking their
neighbours' light, and a smooth surface's pixels all trace. A surface's diffuse
and specular light are scaled by their albedos and added to the HDR picture,
and DLSS Ray Reconstruction denoises it in place of super resolution. Blended
parts and the viewmodel keep the probes and the
sky's light. It is a port of Bevy's Solari without its ReSTIR.

- **Lights:** a path samples the light rows and the emissive parts through 128
  presampled tiles. A ray that leaves the scene meets the sky's prefiltered
  cube, and the ambient and hemisphere rows as radiance. A leaf does not stop
  the rows: a ray that hits a masked part still meets them if nothing solid
  stands beyond it, so they fill under a canopy and stay out of a cave, plants
  and all. A cloud layer does not shade the sun for a path.
- **World cache:** a hash grid of irradiance over the surfaces paths reach, so
  a path ends at its first wide bounce. `rayGi` in the statistics reports its
  live cells and the light sources; `gi-light-tiles`, `gi-world-cache` and
  `gi-paths` are its passes.
- **What rays meet:** the opaque parts that cast shadows, the
  [ray scene](performance.md#renderer-statistics)'s rest geometry and scatter
  copies within the sun's reach. Grass that casts no shadow stops no path. A
  hit reads its base texture at the mesh's uv, or its material's mean past 256
  textures; a product shader's material reads as its mean. Every ray tests
  masks.
- **Mirrors:** Ray Reconstruction reads what a path found, not the world's
  guides: a smooth surface's reflection has motion of its own, and a mirror
  (the smoothest surface the world pass draws) gives way in depth, motion and
  guides to the surface its chain of mirrors ends on, so a reflection stays
  sharp as it moves. A reflected scatter copy counts as standing still.
- **Look:** light is what the scene lets through. A hemisphere light and the
  sky's light reach every surface in the forward pass; here a surface takes
  them only where its rays get out, so a product tuned without rays looks
  darker wherever the sky is hidden, most of all under a closed canopy.
  Exposure and lights tuned for the forward pass need tuning again: an auto
  exposure held at 1 cannot brighten there, and its `TargetLuminance` lets
  it adapt without moving sunlit views.

It draws on a GPU with ray queries on Vulkan, under `Dlss` antialiasing with
Ray Reconstruction running and one primary view over the whole output. A
device asks for ray queries when it starts with the setting selected;
selected later, it refuses `NoRayQueries` until a restart. It refuses
`NeedsDlss` under any other antialiasing, Ray Reconstruction's `NotBuilt`,
`UnsupportedAdapter` or `InitializationFailed`, and `SoftwareAdapter`.
Refused, the probes and the sky's light draw.

## Ray-traced lighting: cost and limits

Measured on an RTX 3080 at full clocks and 2560×1440, on CraftSurvive's forest,
pond, cave and lamp views:

| What | Cost |
| --- | --- |
| Asking for ray queries at start | About 52 ms of device creation and 37 MiB |
| The ray scene | 34–39 ms for its first build, then 0.5–0.8 ms a frame |
| [Ray-traced shadows](#ray-traced-sun-shadows) | Moving frames 0.5–3.3 ms shorter than the cascades', still frames 3.5–7 ms longer, 1–4 ms more CPU to draw |
| [Ray-traced occlusion](#contact-darkening-ray-traced-ambient-occlusion) | 0.7–2.2 ms, against 0.1 ms screen-space and 0.2–0.3 ms distance field |
| Ray Reconstruction | 4 ms at 1080p quality, 6.8 ms at 1440p quality, 7.7 ms at 1080p DLAA, 13.5 ms at 1440p DLAA |
| [Global illumination](#indirect-light-ray-traced-global-illumination) | 9–15 ms over a TAAU frame at DLSS quality, most among foliage: Ray Reconstruction 6.8 ms, paths 2.4–7.5 ms, world cache 0.6–0.9 ms |

- **Rest geometry:** rays meet parts as they stand, swaying with the wind.
  Per-vertex flutter, morph targets and a product shader's `displace` stage are
  not seen.
- **Reach:** scatter copies stand in the ray scene only within the sun's shadow
  reach of the eye. Past it they neither shadow nor stop a ray.
- **NVIDIA only for global illumination:** the Engine has no denoiser of its
  own and no vendor-neutral one, so global illumination needs Ray
  Reconstruction. Ray-traced shadows and occlusion draw on any hardware Vulkan
  GPU with ray queries.
- **Experimental ray queries:** wgpu's ray queries need an unsafe device
  opt-in, it has no ray-tracing pipelines, and it cannot refit, so a skinned
  mesh builds new geometry for each pose.
- **Unsafe code:** the ray scene builds its TLAS through wgpu-hal. That code
  is confined to `render-wgpu/src/ray_scene.rs`, and `tests/unsafe_code.rs`
  fails on unsafe code anywhere else in the crate.
- **Steam Deck:** its cost is unknown; nothing here has been measured on one.

## The sky's light

The background can light the world: a sky panorama (or the two a blend
mixes), or the clear colour as a uniform sky. It is off by default, so a
scene keeps its look until the product turns it on:

```csharp
engine.CameraView.SetSkyLight(new(Intensity: 1));
```

- Every standard-shader surface takes the sky's irradiance as diffuse light,
  from nine spherical-harmonics coefficients, so ground under a blue sky
  turns blue and a sunset warms what faces it. Every surface also reflects
  the sky, prefiltered for its roughness from a 128² cube with
  GGX-prefiltered mips. A metal tints the reflection with its colour; a
  dielectric reflects a few percent, more at grazing angles, so wet rock,
  water and glossy paint show the sky. This reflection replaces a metal's
  uniform reflection of ambient and hemisphere light. Those lights still
  light diffusely.
- An ambient light's [sky layer](#dark-caves-an-ambient-lights-sky), occlusion
  maps and screen-space ambient occlusion shade the sky's light as they shade
  ambient light, so a cave stays dark.
- `Intensity` (0 or more) scales the background's radiance: panorama colours
  are read as linear light, so at 1 a white surface under a white sky is
  white.
- The Engine builds it on the GPU whenever the background changes (its
  selection, blend amount or colour). The first build lands in its frame. A
  blend that moves every frame is built over the next three frames while the
  last light holds, a third of a build a frame. A still sky
  costs a cube sample and nine coefficients per shaded fragment.
  `engine.renderer` times the build as `sky-light`.
- While the [cloud layer](#clouds) (flat or volumetric, with its regions)
  draws, or the first primary view has [a backdrop](#the-backdrop) linked
  with anything shown in it (in view or behind it), the light is built
  instead from what that view draws around its eye: its background (the panorama
  or colour, the sun and the clouds) and its backdrop, finished as drawn,
  captured into six 128² faces without the world. A mirror reflects the
  ranges on the horizon and the cover overhead, and a storm overhead
  darkens what faces up. The first capture renders all six faces in one
  frame; later ones two a frame, never while the last is being built, and
  the build then takes its three frames, so the light follows the scene a
  few times a second. A capture begins again when the camera moved, the
  scene changed, or (with clouds, which drift, or backdrop particles)
  presentation time moved since the last began; a still scene with a
  backdrop and no clouds settles and costs nothing more. With neither, the
  light is built from the background alone. A capture frame costs what
  drawing the background, clouds and backdrop into those faces costs. Capture
  and build frames are both timed as `sky-light`.
- Product shaders that call `standard_shade` get it with the rest of the
  standard lighting.

## Renderer settings

`RendererSettings` is the product's view of the renderer's pipeline features
and quality: `Read()` returns a `RendererSettingsReadout` and
`Set(RendererSettingsRequest)` replaces every setting from the next frame,
and `Read()` reports the change from the next product call.
`Describe()` returns the catalogue a product's own menu is built from, the
same one the Engine's [video options](#video-options) panel draws. Each
`RendererSettingOptionReadout` gives:
- the setting's id, label, group and description;
- its kind (`Toggle`, `Choice`, or `Range` with min, max, step and unit);
- its Engine default, requested (the game's own) and drawn values, as text
  (`true`, `4x`, `none`, `0.75`);
- its refusal;
- whether a change needs a restart (only `RayTracedShadows` and
  `GlobalIllumination` do);
- its measured cost.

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
[specular antialiasing](#glossy-highlights-specular-antialiasing) switches. The product manifest's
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
lighting fall back to the screen-space pass and the light loop),
`NoIndirectDraws` (GPU culling keeps the CPU list), `UnsupportedSampleCount`
(the adapter cannot multisample at that count, so the default 4 draws) and
`NoDisplay` (streamed output has no display or window, so vsync and the
window mode are moot) and
`VsyncOnly` (the window's display has no immediate or mailbox present mode,
so frames wait for its refresh with vsync off), `SoftwareAdapter` (a
GPU-only feature on a software adapter, the temporal stage among them,
and `anisotropicFiltering`, which no setting asks for: material textures
sample trilinear there),
`TooFewTextureBindings` (screen reflections on a device that binds fewer
than 17 sampled textures per shader stage), `NoRayQueries` (a ray-traced setting on a device made without ray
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
it with theirs where they are at least half opaque. A product shader's
displacement moves with its part, not on its own.

Where the world leaves the sky open, the sky moves as the camera turns and
holds as it moves: it, the sun, the moon, the stars and a backdrop stand at
infinity. Its clouds, flat or volumetric, stand at their layer's distance
and drift: they move by their drift and the camera's move there, over the
sky's motion by their coverage. A water surface moves as itself, not as the
bed under it, however clear it is.

Beside the motion, each pixel carries a reactive mask: how much of the
current frame a temporal stage must take there, for detail whose motion is
no use to it. Water's ripples, foam and reflections move on their own, so
water marks half. Labels and overlay lines, drawn unjittered into the
picture, mark it whole and keep the motion of what lies under them. TAAU
takes at least the mask's share of the current frame, and where a label or
line marks it takes the picture as it stands, so they neither smear nor
shimmer. DLSS takes the mask as its bias toward the current colour, and
where a label or line marks it the frame takes the picture as it stands
over DLSS's output, as TAAU does.
Sprites and ghost plates show the motion of what lies under them.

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
the volumetric fog's and auto exposure's histories and keeps none of them.

### Temporal upscaling (TAAU)

`antialiasing` `temporal` selects the Engine's temporal anti-aliasing and
upscaling stage, on every GPU and backend. The primary views draw jittered
at the render scale with their [temporal inputs](#temporal-inputs), single
sample, and the `upscale` pass gathers their frames into a history at the
output's resolution: each output pixel takes the history where the motion
says it was (the nearest surface's motion among its neighbours, so a moving
edge carries its own; the viewmodel draws against a depth of its own while
the stage draws, so the world's depth still decides), clips it to the colours this frame shows around it,
and blends in this frame by how near its jittered samples fall, and by the
reactive mask where a surface marks it, so water's ripples cannot trail
far. A moving pixel keeps fewer frames, fewest where its history lands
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
follows the output's size, not the mode.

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
`C:\Users\agent\sdk\nvidia-dlss-310.9.1` (den-win11, with the Vulkan SDK
in `C:\VulkanSDK\1.4.363.0` and LLVM in `C:\Program Files\LLVM`).

A pack built with it carries NVIDIA's DLSS library beside the host in
`bin/` (`nvngx_dlss.dll` on win-x64, `libnvidia-ngx-dlss.so.310.9.1` on
linux-x64), where NGX loads it, and in `share/third-party/nvidia-dlss/` the
SDK's licence and the copyright and licence notices of the code inside the
library (`rust/crates/render-wgpu/dlss/NOTICES.txt`, from the programming
guide's notices), which NVIDIA asks every product shipping it to include.
The library keeps NVIDIA's signature: NGX loads nothing unsigned.

## Video options

A player chooses renderer settings in the game's options menu: the Engine's
video options panel
([the product project](csharp-product-project.md#video-options)), which
draws a catalogue of every setting this pair has. The player's choices apply
over the game's own: over the manifest at startup and over every
`RendererSettings.Set`, so a game that sets its settings again does not undo
them, and a choice the player forgets returns to the game's value. `Read()`
reports `Requested` as the game asked for it, without the player's choices,
so a game that edits it with `Set(Read().Requested with { ... })` keeps its
own values and the panel's "Game default" still returns to them. A choice
shows in `Effective`, not as a refusal. The choices are kept for
the install in `engine-video-options.json` under the persistence root, read
at startup; a game run without a persistence root keeps them for the session
only, and a damaged file, or one holding a choice the options do not name,
is reported and ignored. A number outside its option's range is chosen as
given; the renderer draws the render scale and the splat card level bias
clamped to their ranges.

| Option | Group | Values |
| --- | --- | --- |
| `renderScale` | Display | 0.33 to 1 in steps of 0.01 |
| `antialiasing` | Display | `off`, `2x`, `4x`, `temporal`, `dlss` |
| `vsync` | Display | on or off |
| `windowMode` | Display | `windowed`, `maximized`, `fullscreen` |
| `shadows` | Quality | on or off |
| `backdropShadows` | Quality | on or off |
| `shadowBudget` | Quality | `4`, `8`, `16`, `32`, `none` |
| `splatCardLevelBias` | Quality | −2 to 1 in steps of 0.25 |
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
shadows, their budget, the occlusion mode, and volumetric fog, clouds and
screen reflections (off, off, low, high), over the player's other choices. A setting the device refuses is shown with the reason, from the
same refusals the readout carries, and a refused toggle is disabled. A
ray-traced choice (`rayTracedShadows`, `globalIllumination`, `rayTraced`
occlusion) refused `NoRayQueries` on a GPU that traces rays on Vulkan,
whose device was made before a ray-traced setting was selected, is not
refused but `pending`: "Takes effect when the game restarts.", shown as a
note with the toggle still offered. The panel's route,
`/__rusty/product/runtime/video-options`, answers `GET` with the catalogue
(each option's `value` drawn, `requested`, `gameDefault`, `chosen`,
`refused` and `pending`, whether a change needs a `restart` (only
`rayTracedShadows` and `globalIllumination` do) and its measured
`cost`, which the panel shows under the description) and `POST` with one change: `{"choose": {"id", "value"}}`,
`{"forget": id}`, `{"forget": null}` for every choice, or
`{"preset": id}`. A scene snapshot records the player's choices, and
`rusty-scene-render` applies them, with its own feature flags as choices
over them. A game in a browser has the same panel, choices and route
([browser host](../web/README.md#a-products-page)).

A new renderer setting joins the catalogue in the commit that adds it:
its entry in `RENDERER_SETTING_OPTIONS`, its field and value mapping in
`RendererSettingsOverrides` and `renderer_setting_value`
(`render-model/src/settings_options.rs`), its `restart`, its measured
`cost` and its `gallery` experiment there too, and its refusal, if it has
one, in `csharp-product-core/src/video_options.rs`. The panel and the
feature gallery then offer it to every game on that pair.

## Contact darkening: ray-traced ambient occlusion

`AmbientOcclusionMode.RayTraced` (`rayTraced` in the manifest and the video
options) replaces the occlusion pass below with two short rays a
half-resolution texel against the renderer's
[ray scene](#ray-traced-sun-shadows): each takes away as much ambient light
as it falls short of the radius. Everything shown that is opaque occludes,
on screen or off, a masked material through its clear texels, and the
strength, radius, blur and what the world pass does with the result are the
screen-space path's. Dense vegetation and deep relief darken far more than
under the screen-space pass, which sees only what the view shows: lower the
strength or the radius to suit. Noise changes each frame under a temporal
stage and holds still otherwise. It needs a device made with ray queries, as
[ray-traced shadows](#ray-traced-sun-shadows) do; refused (`NoRayQueries`,
`SoftwareAdapter`), the screen-space pass draws, and the readout says why.

## Contact darkening: screen-space ambient occlusion

The sky's shadow darkens at the scale of a cave; screen-space ambient
occlusion darkens within about 0.75 m where surfaces meet: corners, the foot
of a wall, a crate on the floor. It scales only the ambient and hemisphere
light of opaque, lit parts (`Surface.occlusion`, so product shaders calling
`standard_shade` get it), so it shows where ambient light carries the scene
and barely in one lit mostly by torches. It is off by default; a product
turns it on with `RustyEngineProductAmbientOcclusion` (see
[the product project](csharp-product-project.md#screen-space-ambient-occlusion)),
and `engine.renderer` reports its passes' GPU time.

`RustyEngineProductAmbientOcclusionRadius` (0.75 m by default) is how far
it looks; the pass costs the same at any radius. A wider radius reaches past
contact into the creases a world is built from, darkening more of the
picture without halos. The default suits props and rooms; a world built on 1 m voxels or
pieces reads its corners better at 1 to 1.25 m.

A voxel session can instead, or as well, bake occlusion into its surfaces
at mesh time from the voxels around each vertex
([vertex occlusion](smooth-voxel-surfaces.md#vertex-occlusion)): no pass,
no view dependence, and it reaches into every corner the lattice knows,
at the scale of a voxel rather than of the screen.

What each path is for:

| Path | For | Not for |
| --- | --- | --- |
| Screen-space (`enabled`) | contact under anything drawn: props, foliage, characters, building pieces, terrain creases in view | occluders off screen; it darkens nothing a frame cannot see |
| Distance field (`distanceField`) | voxel worlds that want occlusion from geometry out of view, out to half a chunk | props and foliage, which have no field |
| Ray traced (`rayTraced`) | anything shown occluding, on screen or off, on a GPU made for it | software adapters and devices without ray queries, which take screen space |
| Vertex occlusion (per voxel session) | voxel corners, crevices and cave walls at no per-frame cost, steady as the camera turns | anything that is not a voxel surface; coarse distant chunks |

They combine: vertex occlusion bakes the lattice's corners and a pass adds
the contact around what stands on them. For a voxel world the Engine
recommends screen-space occlusion at about a voxel's radius, with vertex
occlusion on the sessions whose corners carry the look (cubic interiors,
dungeons, built structures).

Its `distanceField` mode replaces the screen-space pass with a cone trace
through the voxel chunks' signed distance fields, which the chunk mesher
builds from the chunk and its neighbours and the renderer keeps in one 3D
atlas; occlusion then comes from the world around a surface, out to half a
chunk, rather than from what the view shows. The depth pre-pass and the blur
stay the same, so the two modes swap on one product setting. The fields are
built, published and held in the atlas only while that mode draws: a scene
whose product does not select it pays nothing for them.

## The standard shader

Retained meshes, voxel surfaces and GLB parts all draw with the Engine's
standard shader: metallic-roughness lighting (Lambert diffuse plus GGX
specular) from the scene's lights and requested shadows, in linear light,
then finished by the product's exposure, tone mapping and fog (below).
`MaterialRequest.Metalness` (and a GLB's metallic factor) runs from 0, a
dielectric, to 1, a metal. A metal has no diffuse; its specular takes the base
colour, and it reflects ambient light (and a hemisphere light along the
reflection) as a uniform environment, so its look depends on those lights.
Dielectrics take ambient light as diffuse only. With [the sky's
light](#the-skys-light) on, every surface reflects the sky instead. A
material compiles only the features its contents use:

| Feature | A material has it when |
| --- | --- |
| Unlit | it is a GLB `KHR_materials_unlit` material, an Engine primitive, or `MaterialRequest.Unlit` is set (signage, UI in the world: the base colour as it is, no lights or emission) |
| Alpha mask | its alpha mode is `MaterialAlphaMode.Mask`, or its voxel surface is masked |
| Voxel surface | it carries a voxel surface mapping |
| Normal map | it is a GLB material with a normal texture, or `MaterialRequest.NormalMap` names one |
| Emissive map | it is a GLB material with an emissive texture, or `MaterialRequest.EmissionMap` names one (sRGB; it multiplies `EmissionColor` × `EmissionIntensity`) |
| Occlusion map | it is a GLB material with an occlusion texture, or `MaterialRequest.OcclusionMap` names one (opened with `TextureColorSpace.Linear`; its red channel scales the ambient, hemisphere and sky light the surface takes, by `OcclusionStrength`: 1, or 0, applies it fully) |
| ORM map | `MaterialRequest.OrmMap` names a packed occlusion, roughness, metalness texture (glTF's R, G, B; opened with `TextureColorSpace.Linear`; a material takes it or `OcclusionMap`, not both). Red is occlusion as above; green multiplies `Roughness` and blue `Metalness` per texel, so one texture mixes matte and glossy or metal and dielectric regions. It reads as the base texture does: the mesh uv or the triplanar planes, with the same repeats, offset and stochastic tiling |
| Triplanar | its `TriplanarSharpness` is nonzero ([three planes](smooth-voxel-surfaces.md#textures-on-reconstructed-surfaces)) |
| Flat shading | `MaterialRequest.FlatShading` is set (or a static mesh asset's material says `flatShading`): each triangle shades from its own plane, taken from the world position's screen derivatives and turned to face the mesh's normal, so a low-poly prop with welded smooth normals reads as faceted; its normal map is ignored. A GLB's authored materials are never flat by themselves: replace a slot's material with a flat one through `Animation.UpdateAnimatedMeshMaterials` or bind it on a static mesh |
| Stochastic tiling | its `StochasticTiling` is nonzero (three blended hex tiles per sample) |
| Water | `MaterialRequest.Water` (or an authored material's `Water`) has a depth scale, on a blended material: the surface is tinted by the depth of the scene behind it, foams along the shore, ripples and reflects at grazing angles ([water](#water)) |
| Screen reflection | `MaterialRequest.ScreenReflection` is nonzero on an opaque or masked, lit material: it reflects what the view shows up to that roughness ([screen reflections](#screen-reflections)) |
| Wind | `MaterialRequest.WindBend` or `WindFlutter` is nonzero (or a static mesh asset's material has `wind`): the part sways in [the scene's wind](#wind) in the world and shadow passes alike. `WindBend` is how far each metre of a vertex's height above the part's origin leans with the wind at unit strength, in metres, so a trunk or stalk bends from its root; `WindFlutter` is how far a vertex circles at unit strength, in metres, times its colour's alpha, so leaves and grass tips flutter while their roots (alpha 0) hold; a mesh without vertex colours flutters whole. Masked leaves resolve anti-aliased under multisampling: a masked material covers its pixel's samples by its alpha sharpened about the cutoff, and masked sprites do the same |

Materials with the same features share pipelines and batch together. A new
feature set, a material's with the mesh's own streams (terrain layer
weights, vertex occlusion), compiles once for each pass it draws in, on the
renderer's workers, when the first object drawing it is created; the object
draws nothing until then, and its call's [preparation
batch](csharp-product-project.md#deferred-textures-and-meshes) says when. A
feature set is made only on the targets its objects' layer draws into: the
scene's are not made for the sky light's capture of the backdrop. A target nobody could name before it
drew (a capture's, one a setting just changed), and the first shadow or
ambient occlusion pass, make every feature set already in use as they first
draw. The shader is composed from importable WGSL modules in
`render-shaders/src/shaders/` (`types`, `view`, `material`, `surface`,
`lighting`, `tonemap`, `finish`, `shade`).

Instances of one mesh need not each have a material to look different:
`Graphics.UpdateStaticMeshMaterialFactors(new(appearance, factors))` sets,
per material slot of one static mesh appearance, a base colour, a texture
tint and an emission over the slot's material (`MeshMaterialFactors.Tint`
for the common case), as `Animation.UpdateAnimatedMeshMaterialFactors` does
for a GLB's slots; an empty set restores the materials' own. Appearances of
one mesh each carry their own factors, and the instances still batch.

### Glossy highlights (specular antialiasing)

A low roughness puts a light's whole GGX highlight on a few pixels: at
roughness 0.05 its peak is tens of thousands of times its edge. Where the
shading normal turns quickly across the screen (ripples, beads, texel facets,
curved formations), the peak lands on single pixels and jumps between them as
the normal or the view moves, and no antialiasing settles it: multisampling
shades once a pixel, and the temporal stage cannot hold a peak that moves
every frame. With the renderer setting `SpecularAntialiasing` (on by
default; `RustyEngineProductSpecularAntialiasing`, the player's video option
*Glossy highlight smoothing*), the standard shade stage widens the surface's
roughness by how fast its normal turns across the pixel before it lights
anything (`rusty::lighting::filtered_roughness`; Kaplanyan et al. 2016, as
Filament has it): alpha² gains 2 × 0.25 × (|dpdx n|² + |dpdy n|²), at most
0.18. The widened roughness feeds every light's GGX, the sky's prefiltered
reflection, the environment term and the [screen reflection](#screen-reflections)
march, so wet ground, puddles, ice, water and any material set glossy get it
alike. A flat glossy surface keeps its roughness (its normal does not turn),
and a smooth curve barely changes; a rippled one shows a soft sheen in place
of sparkle and still reads glossy.

How it meets a [product shader](#product-shaders): `Surface.roughness`
arrives as the material gives it, not widened, since `shade` may still change
the normal. A `shade` that ends in `standard_shade` is widened from the
normal it hands over, its own ripples included, so it needs no widening of
its own; one that already widens should drop that, or it is widened twice (a
kernel about twice as wide, nothing worse). A `shade` that wants its
roughness as it is calls `standard_radiance` and `finish` itself, which are
never widened. The widening takes screen derivatives, so `standard_shade`
belongs where every fragment of the pixel quad calls it; inside a branch
that splits a quad its widening there is undefined.

It costs a few instructions a fragment: about 0.01 ms of the world pass for
a rippled glossy sheet filling half a 1920×1080 view with 4× multisampling
on an RX 9070 XT (measured beside another game's GPU load); off, the shade
stage skips the derivatives. On rippled sheets at roughness 0.05 under a
near lamp, the pixels that jump from dark to bright between frames fell by
83 to 100% multisampled and 69 to 86% under the temporal stage; a flat sheet and a
rough (0.6) one drew the same or within a few levels.

### Surfaces close together

The world pass projects each vertex from its offset from the camera, so depth
resolves as finely kilometres from the world origin as beside it. A surface
drawn just in front of another (a kit wall over a voxel wall, a panel on a
wall) shows whole while it stands clear by more than the depth buffer
resolves: about z² / near × 6·10⁻⁸ m at distance z, which with a 0.05 m near
plane is 0.4 mm at 18 m and 3 mm at 50 m. Closer than that, or behind, the
other surface shows through in crisp patches that change as the view turns.
A reconstructed voxel surface can stand millimetres off its cell boundary, so
a piece meant to cover a voxel wall keeps a centimetre or more in front of
that boundary. Marks laid on a surface are [projected decals](#projected-decals).

## Product shaders

Grow the standard shader through an Engine request when a look is common. For
a look of the product's own (toon or rim lighting, dissolves, stylised
colour), write a shader. It is one WGSL file in the product's content, opened
like a texture:

```csharp
RenderResource toon = engine.Graphics.OpenResource(new RenderResourceRequest("shaders/toon.wgsl")).Handle;
Material material = engine.Graphics.CreateMaterial(request with
{
    Shader = new MaterialShader(toon, new Vector4(0.2f, 0.8f, 1f, 3f)),
});
```

The file defines `shade`, which the world pass calls in place of the standard
shade stage, after the standard stages have sampled the material's textures,
normal map, triplanar planes and alpha mask:

```wgsl
#import rusty::types::Surface
#import rusty::material::material
#import rusty::view::frame
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    let lit = standard_shade(surface);
    let view = normalize(frame.camera.xyz - surface.world_position);
    let rim = pow(1.0 - max(dot(surface.normal, view), 0.0), material.parameters[0].w);
    return vec4<f32>(lit.rgb + material.parameters[0].rgb * rim, lit.a);
}
```

- **Per material, and one vector per instance.** `MaterialShader`'s eight
  parameter vectors (`Parameter0` to `Parameter7`) and two textures belong
  to the material, like the standard shader's colour and maps
  (`UpdateMaterial` changes them at runtime), and the per-instance factors
  above (base colour, texture tint, emission) still apply over a
  product-shaded material. An animated instance also has one vector of its
  own, `Surface.instance_parameter`, which every part of its mesh reads
  whatever material it draws with: `Animation.SetInstanceParameter(new(instance,
  value))`, zero until set. It is meant to change every update (a face's
  expression, a fade): characters sharing one material each read their own,
  a changed value rewrites only that instance's GPU part rows, and an
  unchanged one sends nothing. `fixtures/csharp-skinned-product-shader`
  draws two skinned chains sharing one material, each with its own value.
- **What it gets.** `Surface` holds the base colour and alpha, the tint
  (material, node and vertex colour without the texture), the shading normal,
  world position, uv, roughness, metalness, occlusion and emission.
  `material.parameters` holds the eight `MaterialShader` vectors, and
  `product_map_a` and `product_map_b` (with `product_sampler_a`/`_b`, in
  `rusty::material`) its `TextureA` and `TextureB`: white when unset, sampled
  as they were opened (a ramp or noise read as data is opened with
  `TextureColorSpace.Linear`). `frame.time.x` (`rusty::view`) is the Engine's
  [presentation time](csharp-lifecycle.md#presentation-time) in seconds: it
  advances with the simulation, every presented frame, holds while it is
  paused, and needs no material update, so scrolling, pulsing and dissolving
  cost nothing per frame on the C# side. `material.parameters` change only
  when an update sets them, so motion integrated in C# steps at the update
  rate; so does `Surface.instance_parameter`. Any standard module may
  be imported: `rusty::shade::standard_shade` lights and finishes a surface
  (its roughness [widened](#glossy-highlights-specular-antialiasing) first),
  `rusty::lighting` has `standard_radiance` and the light rows (laid out
  in `rusty::types::Light`; a shadowed directional light's row carries its
  cascades' split depths and view axis rather than a position and range),
  `rusty::finish::finish` returns its colour unchanged (the finish pass
  finishes everything the world draws), and `rusty::material` has the
  material's textures and samplers.
- **Product data.** An inline mesh may carry four values per vertex that
  the Engine never reads (`MeshResourceCreateRequest.ProductData`, a
  `Vector4` per vertex, any values), and `shade` reads them interpolated as
  `Surface.product_data`: where a fragment lies on a piece, codes that shape
  it, anything that is not a colour. A mesh without them reads zero.
  Partitions carry them as they carry colours. Slots whose material has no
  product shader ignore them. A mesh with them costs 16 bytes a vertex on
  the GPU and draws outside the static mesh pool (as a skinned or
  tangent-mapped mesh does); one without costs nothing. The displace and
  caster stages do not see them. `fixtures/csharp-mesh-composition`
  (`mesh.productdata true`) draws them as colour, whole, cut into parts and
  absent.
- **What it returns.** The fragment's colour in linear light, and its
  alpha. The [finish pass](#exposure-tone-mapping-and-fog) applies bloom,
  exposure, tone mapping and fog after it. It may `discard`.
- **Variants.** It compiles once per standard feature set its materials use
  and may test them (`#ifdef NORMAL_MAP`, `UNLIT`, `VOXEL_SURFACE`,
  `TRIPLANAR`…). Its own keywords, like Unity's shader features, are chosen
  when it is opened: `new RenderResourceRequest("shaders/fx.wgsl") with {
  ShaderKeywords = "DISSOLVE GLOW" }` opens that variant as its own resource
  (in any order), compiled with `#ifdef DISSOLVE` and `#ifdef GLOW` true.
  Keywords are upper case (`[A-Z_][A-Z0-9_]*`) and may not be a standard
  feature's name. Materials sharing a shader variant and feature set batch
  together; each variant adds its own pipelines.
- **Shadows.** A shader may also define `fn cast_shadow(caster: Caster)`,
  which the shadow pass calls for its materials after the alpha mask and
  which may `discard`, so a dissolve's shadow follows its image. `Caster`
  holds the uv, world position and alpha (part, vertex and base texture).
  It may read `frame.time`: while such a caster draws, the shadow maps
  redraw as presentation time moves. Defined under a keyword's `#ifdef`, only
  that variant has it. Without it, materials cast through the standard
  caster.
- **Vertices.** A shader may define `fn displace(vertex: Vertex) ->
  vec3<f32>`, which the world and shadow passes' vertex stages call for the
  vertex's world position, so a banner waves, a flag ripples or a creature
  breathes in its image and its shadow alike. `Vertex` holds the world
  position and normal as the part's transform (and the wind feature, when
  the material has it) placed them, the mesh's own position and normal, the
  uv, the vertex colour, the part's origin in the world and its part index.
  It may read `frame.time` and the scene's wind (`frame.wind`: xy its unit
  direction over the ground, z its strength, w its gust share), and
  `rusty::wind::wind_displace` is the wind feature's own sway. While a
  displacing material draws, the shadow maps redraw as presentation time
  moves, as they do for a caster stage. The view and the shadows cull a part
  by its mesh's bounds, so a vertex moved beyond them can vanish at the
  view's edge. Declare how far the stage can move a vertex, in metres, as
  `MaterialShader.DisplacementBound` (finite, non-negative; 0 by default):
  the material's parts cull by their bounds grown that far, so storm waves
  or a creature's leap stay drawn and shadowed. Growing it costs only the
  extra parts drawn near the view's edge. `UpdateMaterial` with a new bound
  regrows them.
- **Displaced normals.** Displacement that tilts the surface leaves the
  mesh's normal behind. A shader may also define
  `fn displace_normal(vertex: Vertex) -> vec3<f32>`, which the world pass's
  vertex stage calls with the same `Vertex` for the world normal (any
  length; the Engine normalizes it). It is interpolated across triangles
  like a mesh normal, so the normal map, triplanar planes, the water look's
  ripples and the lighting all start from it, and `Surface.normal` carries
  it. Give it the closed-form slope of the same sum `displace` moves by: for
  a wave `y = a sin(k·xz)` it is `(-a k.x cos(k·xz), 1, -a k.y cos(k·xz))`.
  A normal rebuilt in `shade` from `dpdx`/`dpdy` of the world position is
  one per triangle, so it shows the mesh's facets. The shadow pass needs no
  normal and does not call it; without it, the mesh's normal shades.
- **Compiled off the update.** `OpenResource` only reads a shader: it
  refuses one that is not UTF-8 or has a malformed keyword with
  `CSHARP_SHADER`, and costs what opening any small file costs. The renderer
  composes the shader with the standard modules, and makes its pipelines, on
  its workers once a material uses it, from when the call creating the
  material ends; a keyword variant is compiled the same way. An object
  drawing with a new material draws nothing until it is taken in at the
  start of a later call, usually a few frames on (seconds with a cold driver
  shader cache), so the window, the stream and a capture show it from the
  same frame. A material updated in place stays as it was until then, for
  every object drawing it, and so does a static mesh object whose
  appearance is replaced (`ReplaceStaticMesh`) or whose material bindings
  are updated (`UpdateStaticMeshMaterials`): it draws its old appearance
  until the new one is in. The material's call joins a [preparation
  batch](csharp-product-project.md#deferred-textures-and-meshes), so
  `ReadResourcePreparation` says when it draws, and making a material before
  anything draws with it compiles the shader ahead. A skinned mesh draws a
  material with variants of its own; a material that skinned meshes draw
  sets `MaterialShader.Skinned`, and its call makes those (with and without
  vertex tangents) in the same batch, so once the batch is done a character
  shown with it draws in its first frame. Without it, a skinned part waits
  for them at its first draw. A shader that does not
  compose counts as failed there, its materials draw with the standard shade
  stage, and the renderer's skipped ops name its file, line and column. A
  product shader draws in blended passes too.
- **Lifetime.** A shader resource is held while a material uses it. Under
  `rusty dev`, an edited loose `.wgsl` restarts the runtime and is checked
  again; the stream and the window draw it alike.

```wgsl
#import rusty::types::{Surface, Caster}
#import rusty::material::{material, product_map_a, product_sampler_a}
#import rusty::view::frame
#import rusty::shade::standard_shade

// Noise below a rising threshold is cut away, in the image and the shadow.
fn dissolved(uv: vec2<f32>) -> bool {
    let noise = textureSampleLevel(product_map_a, product_sampler_a, uv, 0.0).r;
    return noise < fract(frame.time.x * material.parameters[0].x);
}

fn shade(surface: Surface) -> vec4<f32> {
#ifdef DISSOLVE
    if dissolved(surface.uv) {
        discard;
    }
#endif
    return standard_shade(surface);
}

fn cast_shadow(caster: Caster) {
#ifdef DISSOLVE
    if dissolved(caster.uv) {
        discard;
    }
#endif
}
```

## Water

A blended material with `MaterialRequest.Water` set (`MaterialWater`; an
authored voxel material takes the same on
`AuthoredMaterialAppearanceRequest.Water`) draws as a water surface. The
blend pass copies the opaque pass's depth before the surface draws, so each
pixel knows what lies behind it along its view ray:

- **Depth tint.** The view through the water turns from `ShallowColor` to
  `DeepColor` (linear RGB, multiplied by the material's colour and texture)
  by `e` every `DepthScale` metres of water along the ray, and turns opaque
  with it, so a bed shows through the shallows and a lake reads deep.
- **Foam.** Where the scene lies within `ShorelineWidth` metres below the
  surface (a bank, a post, a swimmer) the surface foams white where
  `FoamTexture` (any texture, read as a mask and scrolled by `FoamScroll`
  repeats per second) exceeds `FoamThreshold` (0 to 1); without a texture,
  bands roll in toward the shore.
- **Ripples.** The material's normal map, scrolled by `NormalScrollA`, and
  `RippleTexture` as a second normal map (opened with
  `TextureColorSpace.Linear`) scrolled by `NormalScrollB`, both read over the
  ground every `WaveScale` metres, ripple the surface; without either it
  ripples procedurally. The material's `NormalScale` scales the ripples
  either way, with or without a normal map: 0 draws a flat surface, 0.5
  half the tilt.
  The two water textures take a product shader's two texture slots. The sun's specular and, with [the sky's light](#the-skys-light),
  the sky's reflection follow the ripples.
- **Fresnel.** The alpha rises toward the reflectance at grazing angles, so
  a lake seen along its length mirrors the sky while the shallows under the
  eye stay clear. Water is a dielectric (metalness 0) that still reflects
  the ambient and hemisphere light along the reflection, weighted by the
  same Fresnel term metals use, so it mirrors its surroundings without the
  sky's light; with the sky's light on, the prefiltered sky takes over as
  for every surface.

With `AbsorptionDistance` or `Refraction` above 0, the water reads a copy of
the opaque scene's colour, taken with the depth copy, and draws what shows
through it itself:

- **Absorption.** Every `AbsorptionDistance` metres of water along the view
  ray keeps `AbsorptionColor` (linear RGB, 0 to 1) of the light from the
  scene behind, channel by channel, so a bed fades toward blue-green with
  depth while the shallows keep their colour. 0 (the default) absorbs
  nothing. It acts on what shows through; the depth tint above still
  colours the water's own surface and its opacity.
- **Refraction.** The scene behind shifts along the ripples' tilt by
  `Refraction` (0 to 1) metres per metre of water there (up to 2 m deep),
  at most a twentieth of the view, so a bed wavers under the ripples. A
  flat surface does not shift it. Where the shift would land on something
  in front of the water, or on the background, the water shows the scene
  straight behind it.
- **Limits.** The copy holds the opaque scene only: blended parts and
  particles behind such water do not show through it. Where nothing opaque
  lies behind (the background), the water blends as water without these.

On a [heightfield water channel](heightfield-terrain.md#water-channel) the
depth tint, foam and absorption read the channel's own bed depth instead of
the depth copy, and the surface is cut where the bed meets the ground.

The water needs no vertex motion; a product that wants waves gives the
material a [displace stage](#product-shaders) or a wind bend. A water view
costs one depth copy per view that draws water, and the blended parts and
particles draw in a second pass after it; views without water draw no copy.
The copy is timed as the `water-copy` pass. Blended materials cast no shadow unless
`TranslucentShadow` is set, so a lake does not shadow its own bed.

The water pass with the colour copy binds 13 sampled textures per shader
stage, within the 16 WebGPU guarantees, so every device reads the scene for
absorption and refraction. [Reflections](#screen-reflections) need more.

```csharp
Material lake = engine.Graphics.CreateMaterial(new MaterialRequest(new Color(1, 1, 1, 0.35f), default, 0.08f, white, Vector3.Zero, 0, true, MaterialAlphaMode.Blend, 0) with
{
    NormalMap = ripples, NormalScale = 0.6f,
    Water = new MaterialWater(new Color(0.18f, 0.55f, 0.5f, 1), new Color(0.01f, 0.08f, 0.2f, 1), DepthScale: 1.8f, ShorelineWidth: 0.35f, FoamThreshold: 0.55f,
        FoamScroll: new Vector2(0.03f, 0.02f), NormalScrollA: new Vector2(0.04f, 0.03f), NormalScrollB: new Vector2(-0.02f, 0.035f), WaveScale: 3f,
        FoamTexture: foam, RippleTexture: ripples) with
        {
            AbsorptionColor = new Color(0.25f, 0.7f, 0.65f, 1), AbsorptionDistance = 2f, Refraction = 0.3f,
        },
});
```

## Screen reflections

With the renderer's `ScreenReflections` setting `Low` (the default) or `High`
(`RustyEngineProductScreenReflections`, `RendererSettings`, the player's
[video options](#video-options)), water and glossy opaque materials reflect
what the view shows: each pixel follows its reflected ray across a copy of
the view's opaque scene, and where the ray passes behind it, the colour
there takes the place of the standard reflection, by the same Fresnel
weight. It suits many small pools and glossy formations at different heights
as well as one lake: there is no view per plane. `Off` reflects the sky's
light and the probes alone.

Every [water](#water) material reflects this way, through the same copy as
absorption. An opaque or masked material asks for it with
`MaterialRequest.ScreenReflection`, the roughness up to which it reflects:

```csharp
// Ice glaze on cave formations: mirrors the passage around it.
Material glaze = engine.Graphics.CreateMaterial(new MaterialRequest(iceColor, default, 0.05f, white, Vector3.Zero, 0, false) with
{
    ScreenReflection = 0.3f,
});
// Wet rock: an ORM map's roughness keeps the reflection to the wet film.
Material wetRock = engine.Graphics.CreateMaterial(new MaterialRequest(rockColor, rockTexture, 1f, white, Vector3.Zero, 0, false) with
{
    OrmMap = wetness, ScreenReflection = 0.25f,
});
```

- The reflection is whole below half the limit and fades out toward it, so
  a roughness map limits it to the texels glossy enough, and rougher texels
  skip the march. 0 (the default) reflects as before. A blended material
  with it is refused (`InvalidScreenReflection`); an unlit one ignores it.
- It reflects with the normal and roughness the surface shades with: a
  [product shader](#product-shaders) whose `shade` ends in
  `standard_shade` (or calls `standard_radiance`) reflects with whatever it
  set, such as a glaze's smoothed normal or a wet film's roughness
  (through `standard_shade`, [widened](#glossy-highlights-specular-antialiasing)). A
  `shade` that never calls them draws no reflection.
- A view with reflecting materials copies its opaque pass's depth and colour
  before they draw, and draws them in a second opaque pass after the copy,
  so a reflecting surface never finds itself. The copy is the water's
  (timed as `water-copy`; a view with both water and reflecting materials
  copies twice, and `water-copy` reports the last). With GPU culling, a
  reflecting material anywhere in the layer makes the copy, seen or not.
- `Low` marches 16 steps out to 24 m, `High` 40 steps out to 48 m, spread
  evenly over the ray's length on screen and offset per pixel, then refined
  by halving where the ray first passes behind the scene.
- Where the ray leaves the view, passes behind something thicker than its
  step, or reaches its end, the probes and the sky's light reflect as
  without the setting, faded in over about a twelfth of the view at its edges
  and the last quarter of the reach, so the reflection has no seam.

What it misses:

- Only what the view shows reflects: anything off-screen, behind the
  camera (a ray turning toward the camera is cut at its plane), the far
  side of a pillar, or a lamp above the top of the view does not. The sky
  is not in the copy: the sky's light and probes reflect it as before.
- Blended parts, particles and sprites do not reflect, nor do reflecting
  materials one another: they draw after the copy, so a reflecting surface
  marches past another one to what lies behind it. Water reflects them, as
  its copy is taken after them.
- A selected scatter copy (a scatter run's crossfading levels) draws
  without it.
- The reflection is sharp whatever the roughness below the limit, which
  weights it as it weights the standard reflection: no blur.
- Under [ray-traced global illumination](#indirect-light-ray-traced-global-illumination)
  the rays bring the reflection: opaque materials draw without the march,
  and no copy is taken for them.

A software adapter draws without it (`SoftwareAdapter` in the readout), and
so does a device that binds fewer than 17 sampled textures per shader stage
(`TooFewTextureBindings`): a reflecting material's pass binds the copy
beside the view's occlusion and the decals. Water still absorbs and refracts
through the copy there. Views
without water or reflecting materials pay nothing; the cost is part of the
`world` pass:

the `world` pass's median at 1920×1080 with 4× multisampling on an RX 9070
XT rises by

| View | `Low` | `High` |
| --- | --- | --- |
| Five glazed pillars in a lit cave | 0.16 ms | 0.20 ms |
| The same with a reflecting floor filling the lower half | 0.28 ms | 0.42 ms |
| Still water filling the lower view before a wall | 0.18 ms | 0.30 ms |
| No water or reflecting materials | none | none |

of which the copy of the scene's colour is about 0.07 ms.

## Wind

`engine.CameraView.SetWind(new(Direction: new Vector2(1, 0.3f), Strength:
1.5f, Gust: 0.6f))` blows a wind over the scene: materials with a wind bend or
flutter ([the standard shader](#the-standard-shader)) and sprites with a wind
bend sway in it, and product shaders read it in a displace stage ([product shaders](#product-shaders)).
`Direction` is over the ground (world x, z; any length); `Strength` (0 or
more) scales every material's bend and flutter, and 0 stills the scene (the
default, and `SetWind` with strength 0); `Gust` (0 to 1, clamped) is the share
of the lean that rises and falls in slow gusts rather than holding steady. The
sway moves with presentation time, so it holds while the simulation is paused
and costs nothing per frame on the C# side; each part's lean is phased by
where it stands, so neighbouring trees differ, and each vertex's flutter by
where it is. The wind is retained with the other environment settings and
survives a runtime restart. A swaying material's shadow sways too: while one
draws, the shadow maps redraw every frame, so give the wind feature to trees,
grass and banners rather than to whole terrains.

Sprites and sprite batches stay out of the wind until their
`SpriteMaterialDescriptor` sets `WindBend` (0 or more, the lean per metre of the
sprite's height at unit wind, as a material's bend). The bottom row stays
planted and the lean grows toward the top, in every lighting mode, following
`SetWind`'s direction, strength and gust, phased by where the sprite stands (in
a batch, each instance), so a stand of trees does not move in lockstep. A
camera-facing sprite leans along the wind in the world, so a wind toward the
eye shows little. `WindWholeTexels` leans along the sprite's own width alone,
each row of texels by a whole number of texels, so nearest-filtered pixel art
moves in hard steps rather than sliding. Zero wind draws an opted-in sprite exactly as an unset one. A sprite
placed in the viewport takes no wind. Sprites write no motion vectors, so a
temporal stage does not follow their lean.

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
  [global illumination](#indirect-light-ray-traced-global-illumination)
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
  colour that matches its horizon. Distance comes from the depth buffer: a
  blended surface takes the fog of what is behind it, and over the background
  it is not fogged.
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
    [backdrop](#the-backdrop) in front of the sun hide it and its bloom, and
    a translucent surface dims it by its opacity. Shafts still stream past
    them. It costs one half-resolution pass, timed with `bloom-exposure`,
    plus the flat layer's noise near the sun under flat clouds or one read
    of the volumetric clouds under those.
  - `SkySunDirection` (world space, toward the sun, any length) places the
    sky's sun apart from the ground's light, in `SkySunColor` (linear RGB)
    at `SkySunIntensity`. Its disc and halo,
    the haze, sun shafts and the [clouds](#clouds)' light take it; the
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

## Read light at a voxel location

`Voxel.SampleDirectLighting(VoxelLightSampleRequest)` evaluates the same typed
`LightDescriptor` values used by `Graphics.CreateLight` / `UpdateLight`. Keep
those descriptors in product state and pass the selected world lights to both
operations. Do not create a product renderer, flood-fill solver, or second light
registry. The query returns linear RGB incident irradiance, luminance, counts
of contributing/occluded sources, and scene/voxel-collision/static-collision/rebase revision facts.

The sample point is `(Address + Offset) * voxelSize - worldOrigin`, with offset
in voxel units. `(0.5,0.5,0.5)` samples a cell center. A zero `Normal` samples
incident light without an orientation cosine; a nonzero normal is normalized
and selects surface irradiance. Sample just outside a solid face to avoid
self-occlusion. Light positions/directions must already be in local world space;
parent-relative descriptors must be transformed by the product's ordinary
scene composition before sampling. `DirectionalDistance` is a finite positive
shadow-query horizon chosen for the loaded world.

Point/spot light uses inverse-power decay and a smooth range cutoff, matching
the renderer's direct-light attenuation. Spot cones include penumbra; directional
lights use their opposite travel direction. Ambient light is unoccluded here,
even when it requests shadows ([its sky](#dark-caves-an-ambient-lights-sky)
is presentation only), so it cannot make sealed caves dark. Disabled/zero-intensity and out-of-range lights
contribute nothing.
`ShadowIntent.Requested` enables a ray against the current
voxel and retained static-mesh **collision** projection. This is an explicit
CPU lighting proxy, not GPU shadow-map or final-pixel readback: non-collidable
visual occluders, active entities, translucent shadow transmission, indirect
bounce, tone mapping and material response are not included. Keep the relevant
opaque cave geometry collision-resident. Unloaded geometry cannot occlude.

This direct-light sample gives dark enclosed rooms, local gradients, and
product-readable light at addresses. It does not store or propagate a
Minecraft-style sky/block-light lattice, or supply indirect light around corners.
The visual path is the renderer's ordinary lights and shadows.

### Persistence and cost

Persist the source light descriptors alongside the product's own voxel data in
its save envelope. On load, replace the chunks through `Voxel.ApplyResidency`,
restore the same descriptors through `Graphics`, then resample. Handles and derived light samples
are not persistence authority. `fixtures/csharp-lighting-sky` demonstrates a
source-generated JSON envelope that round-trips both values without a second
Engine voxel store.

Each sample visits the supplied lights once, with at most one accelerated
world-collision ray per contributing shadowed nonambient source. The bridge
copies the descriptor span for the call; work and temporary memory are O(L),
plus spatial query cost. Sampling Q addresses costs Q times that work. There is
no whole-world allocation/remesh on light placement, and no stored-light memory
per voxel. Products choose sampling frequency and spatial budget; cache only
while light descriptors and relevant scene/collision/origin facts are unchanged.
Rendering shadows has separate GPU cost (point shadows require six views); the
CPU readout is not a frame-rate or exact visual-brightness guarantee.

## Blend authored time-of-day skies

Open two ordinary retained 2:1 sRGB, clamp-wrapped panoramas once, then call:

```csharp
engine.CameraView.SetSkyBackgroundBlend(new(dayTexture, nightTexture, amount));
```

`amount` must be finite and in [0,1]. The product maps its own clock to this
value and chooses authored keyframes, horizon tint and stars in the
panoramas. A sun painted into a panorama stays where it was painted; the
atmosphere's sun disc (above) follows the directional light instead, so
moving the light with the same clock moves the sun in the sky. Blend consecutive pairs for dawn/day/dusk/night;
use coherent features and artwork to avoid double sun/moon images during a
crossfade. A blend is not a physical atmosphere simulation; distance fog is
`CameraView.SetFog`.
Update ordinary scene lights from the same product clock when illumination
should change too. With [the sky's light](#the-skys-light) on, the blend
lights the world as it moves.

The Engine retains both texture dependencies and one sky shader/geometry.
Changing the amount updates uniforms only, with no texture upload, mesh rebuild,
or new renderer resource. Cost is two panorama samples per visible sky pixel.
Different panorama resolutions are supported. The blend is retained
presentation state like the rest of the camera view.

`SetSkyBackground(texture)` selects a single panorama;
`SetBackgroundColor` selects an opaque clear color; `ClearSkyBackground` returns
to the Engine default. Selecting one replaces the other. A panorama released
while selected goes, with a `CSHARP_RENDER_RESOURCE_IN_USE` warning: the call
that releases it republishes the sky without it, a blend showing the panorama
left and a sky with none the Engine default, even while a material or atlas
still holds the texture. A moon's, the star field's, the decal
atlas's and an [image effect](#image-effects)'s textures release the same
way: the moon draws white, the stars lose their band or, without their
catalogue, go, the decals lose their normals or emission or, without their
colour, go, and the effect reads white where the texture was. The renderer
lets each texture go once its resource is released and nothing else holds
it, so swapping panoramas or effect textures per region does not grow GPU
memory. The Engine owns GPU lifetime and panorama orientation.

## The moon

Up to four moons stand in the sky beside the sun, each with a phase:

```csharp
engine.CameraView.SetMoon(new(Direction: towardMoon, RadiusDegrees: 0.8f,
    Color: new Vector3(1, 0.95f, 0.85f), Radiance: 2, Phase: 0.3f, Earthshine: 0.05f, Halo: 0.2f,
    LightIntensity: 0.25f * 0.3f));
engine.CameraView.SetMoon(default); // no moon in slot 0
engine.CameraView.SetMoon(new(towardSecond, 1.5f, Vector3.One, 2, 1, 0, 0, 0,
    Slot: 1, Texture: moonFrames, UvMin: new(.5f, 0), UvMax: new(1, 1)));
```

- `Slot` (0 to 3; 0 the default) names the moon, so each moves and changes on
  its own and a request leaves the others alone. Radiance 0 clears that slot.
  A higher slot stands in front of a lower one: its whole disc, its dark part
  too, hides the moon behind it, so a crossing reads the same whichever way
  they move.
- `Texture` (the zero handle, the default, for a plain disc) draws an image on
  the disc, upright with its top toward the zenith, sampled with the filter it
  was opened with, so a nearest image stays crisp. Its colour and alpha
  multiply the disc, which keeps its round edge. `UvMin` and `UvMax` pick a
  region of it, equal for the whole image. `Phase` still shades a textured
  moon; a product with art per phase picks the frame and passes `Phase` 1,
  which draws the image as it is. Bloom reads the plain disc, not the image.
- `Direction` (world space, toward the moon, any length) places it, and
  `RadiusDegrees` sizes its disc. `Color` (linear) and `Radiance` (0, the
  default, takes the moon away) light it. A product warms and enlarges a
  rising moon by changing them.
- `Phase` is the lit fraction, 0 (new) to 1 (full), clamped. The lit limb
  turns toward the sky's sun (the
  [atmosphere](#exposure-tone-mapping-and-fog)'s `SkySunDirection`, or the
  brightest directional light; up without one): a crescent at dusk faces the
  setting sun. The terminator softens over a few pixels. The dark part shows
  the sky behind it, lit by `Earthshine` (0 to 1, clamped, a share of the
  radiance), and `Halo` adds a glow a few degrees wide.
- It is added over the sky, panorama or clear colour, after the sun's disc:
  by day its lit part is a pale disc over the blue and its dark part is the
  sky. The background is never finished, so it shows at most at full
  brightness. The cloud layer covers it as it covers the sky, toward the
  horizon fading into it, and the world and the [backdrop](#the-backdrop)
  hide it.
- With [bloom](#exposure-tone-mapping-and-fog) on, a radiance above bloom's
  threshold blooms as the sun's disc does, through the same pass: only
  where the world leaves the sky open, less what the clouds cover.
- `LightIntensity` (0, the default, for none) lights the
  [clouds](#clouds) from the moon in its colour. Several moons light them as
  one light, the sum of what each gives from their directions weighted by it,
  so a second moon adds no cost: a second light beside the
  sky's sun, layer and regions, flat and volumetric, with the same
  self-shadowing, fading as the moon nears the horizon. A full moon's is
  about 0.2 to 0.3 against a sun's 1.5. A product scales it with the phase.
  A cloud field under a high full moon reads silver at its edges toward it,
  where a moon without light leaves it dark. The volumetric clouds march a
  second light ray a sample while it is on.
- It lights nothing else: the haze and sun shafts keep the sky's sun, and a
  product lights its world at night with its own directional moonlight.
- It is retained camera-view state, like the atmosphere. Each moon costs one
  fullscreen draw in the background pass, as the sun's disc does, and with
  bloom a share of the sun's glow pass.

## The stars

A star field stands in the sky, turning with the product's sidereal time:

```csharp
RenderResource catalogue = engine.Graphics.OpenResource(new("sky.stars.json", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
RenderResource band = engine.Graphics.OpenResource(new("milky-way.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle;
engine.CameraView.SetStars(new(catalogue, band, Orientation: poleTilt * Quaternion.CreateFromAxisAngle(Vector3.UnitY, siderealAngle),
    LimitingMagnitude: 4.5f, Brightness: 1, BandStrength: 0.6f, Twinkle: 0.3f));
engine.CameraView.SetStars(default); // no stars
```

- The catalogue is a content file, `*.stars.json`, opened as a renderer
  resource (`RenderResourceKind.StarCatalogue`). It holds stars, each
  `[x, y, z, magnitude, r, g, b]` under
  `{"format": "rusty.stars.v1", "stars": [...]}`: toward the star in the
  catalogue's frame (any length), its astronomical magnitude (smaller is
  brighter) and its linear colour. The Engine reads it as written when it
  is opened, refusing only JSON without its stars, and keeps a packed copy
  for the renderer. A resource the field draws can't
  be released until the field stops.
- `Orientation` turns the catalogue's frame into the world. A product puts
  its pole where its latitude places it and spins the field about it with
  sidereal time; the pole star then stands still while the rest wheel.
- Stars brighter than `LimitingMagnitude` show, fading out over half a
  magnitude either side of it, so as the product raises it after sunset the
  brightest come first. Each magnitude dims a star by about 1.6 times (half
  the eye's ratio, so a sky to magnitude 6 stays readable), and
  `Brightness` (0 to 1000) scales them all. `Twinkle` (0 to 1) flickers each
  star on its own. A product lowers the limit and the brightness for
  twilight, moonlight and murk.
- Each star is a soft point about a pixel across at any resolution. As the
  field turns, its light shifts between pixels rather than flickering.
- `Band` (a texture resource, or `default` for none) is a 2:1
  equirectangular image in the catalogue's frame, added over the sky at
  `BandStrength` (0 to 1): the Milky Way, turning with the stars.
- The field is added over the sky panorama (or the clear colour), before
  the sun's disc and the [moon](#the-moon). The moon's whole disc, its dark
  part too, hides the stars and band behind it, a star fading as it passes
  behind the rim. The clouds cover the field as they cover the sky, the
  world and the [backdrop](#the-backdrop) hide it, and it is not fogged. It
  is off by default and is retained camera-view state.
- It costs one instanced draw of a five-pixel square a star into the
  background pass, and with a band one fullscreen draw.

## Clouds

A cloud layer drifts over the sky panorama or the clear colour, lit by the sun:

```csharp
engine.CameraView.SetClouds(new(Coverage: .6f, Drift: new Vector2(8, 3),
    Altitude: 1200, Scale: 500, Color: Vector3.One, Thickness: 0, Kind: CloudKind.Cumulus,
    TwilightDegrees: 6));
```

`Thickness` and `Kind` shape the [volumetric clouds](#volumetric-clouds). A
product that leaves them out (`new(Coverage, Drift, Altitude, Scale, Color)`)
gets cumulus six tenths of the altitude thick; a cloud region left without
them is cumulus as thick as the layer. Leaving out `TwilightDegrees` lights
the clouds only while the sun is up. Leaving out `PixelMetres` and
`ShadeSteps` draws them smooth. Leaving out `EdgeSharpness` and
`DetailErosion` draws the volumetric clouds' rims at the default softness
([below](#volumetric-clouds)); set them with
`new CloudsRequest(...) with { EdgeSharpness = 6, DetailErosion = .8f }`.

- `Coverage` (0 to 1, clamped) is how much of the sky is cloud. 0 clears the
  layer, draws no `clouds` pass and leaves the sky exactly as without it (the
  default). [Cloud regions](#cloud-regions) under it still take the layer's
  altitude, size, drift, kind and twilight.
- `Drift` is the layer's velocity over the ground (world x, z) in metres per
  second. Pass the [wind](#wind)'s direction to have clouds
  follow it. Clouds move with presentation time, so they hold while the
  simulation is paused.
- `Altitude` and `Scale` (above 0) are the layer's height
  and the size of one cloud, in metres. `Altitude` is above the world's
  zero, not above the camera. The view ray meets a plane at that height, so
  clouds look larger overhead and shrink toward the horizon, where they
  fade into the panorama, or into the clear colour of `SetBackgroundColor`.
  A camera at or above the altitude sees no flat layer overhead.
- `Color` (linear) tints the light the clouds take.
- `PixelMetres` (above 0) draws the flat layer in square cells of that side in
  the cloud plane, each one flat colour, to sit with nearest-filtered pixel
  art. The cells are anchored to the clouds, so they drift with them and hold
  their shape as the camera turns, which a screen-space `SetImageEffect`
  cannot do. Toward the horizon a cell foreshortens below a pixel and would
  alias, so neighbours merge into cells of two, four and more times the side
  until they span about four of the view's pixels. Which cells merge depends
  on where they lie from the camera and on the view's resolution, not on its
  turn, and each picks its own distance, so no ring follows the camera; the
  layer's horizon fade then takes them out. A size near a tenth of `Scale`
  reads as chunky pixels.
- `ShadeSteps` (0, the default, for smooth; at least 2) limits the flat layer
  to that many shades between lit and shadowed cloud and that many levels of
  cover. It works with or without cells. The sky behind and the sun's colour
  still vary slowly across the layer.
- `PixelMetres` and `ShadeSteps` leave the [volumetric
  clouds](#volumetric-clouds) and the shade on the ground as they are, so a
  cell overhead and its shadow agree in place, not in outline.
- The clouds take the sky's sun's colour and direction (the atmosphere's
  `SkySunDirection`, or the brightest directional light), less where more
  cloud lies between them and the sun, and brighter at their thin edges
  toward it. They also take a greyed share of the panorama's colour behind
  them. Moving the sun and blending the panoramas with the product clock
  ([below](#blend-authored-time-of-day-skies)) warms them at dusk and
  darkens them at night with no other call. Without a twilight their sun
  fades out as it reaches the horizon. At night the [moon](#the-moon)'s
  `LightIntensity` lights them as a second light.
- `TwilightDegrees` (0 or more) keeps them lit after sunset: the sun lights
  them in full while it is up, and below the horizon until it is that far
  down for a cloud at the layer's altitude. A higher cloud sees it longer,
  as over the curve of the ground (a cloud at altitude h sees a sun d down
  while d < √(2h / R)): its light lasts `TwilightDegrees` × √(h / altitude).
  It reddens as it sinks, through orange, then fades. Below the horizon it
  lights the clouds from beneath: the flat layer's undersides take it
  directly, past the other clouds, and a volumetric cloud's light crosses
  the cloud between each point and the sun, so the side facing the low sun
  glows and the far side stays in its own shadow. Pair
  it with an atmosphere `SkySunDirection` below the horizon to keep the
  ground's light apart: the clouds catch the sunset while the land is in
  shadow.
- The layer draws over a sky panorama (or a blend), after the sun's disc,
  which it covers. Over a clear colour it draws nothing.
- It shades the ground. Every directional light (sun or moon) is met by the
  layer where the ray toward it crosses the layer's altitude, and a cloud
  there lets through a fifth of the light, specular included. The shade
  takes the sky's own noise along that ray, so from any height the cloud
  seen in front of the sun is the cloud that shades you (a thin wisp of
  the sky's finest detail casts none). Under a broken
  sky the shade lies in patches that drift with `Drift`. Under a full
  overcast every point is shaded, so the sky's light and the fills carry
  more of the scene. A light at or below the horizon is not shaded.
- A heavy layer greys the panorama behind it: with the square of the
  coverage the sky loses up to 60 % of its colour toward a slightly darker
  grey. A clear colour stays as it is, and lights the clouds as a panorama
  of that colour would. Coverage 0 leaves the sky exactly as without clouds.
- The [sky's light](#the-skys-light) and reflections see the layer while
  the sky's light is on: it is built from a capture of the sky as drawn.
- The layer is retained camera-view state like the wind, and survives a
  runtime restart.
- `engine.renderer` times it as the `clouds` pass, in the frames that draw
  it. It is one pass over the screen: two four-octave noise samples and two
  panorama reads a pixel.
  The shade on the ground is drawn in the world pass instead: a two-octave
  sample per lit fragment facing a directional light, only while the layer
  has coverage.

### Cloud regions

A cloud region is more cloud in one place: a weather front's storm over the
plain, a squall the player can see coming.

```csharp
engine.CameraView.SetCloudRegion(new(Id: 1, Center: new(4000, -2500), Radius: 3000,
    Coverage: .95f, Darkness: .6f, Drift: new(6, 2), Kind: CloudKind.Cumulonimbus, Thickness: 9000));
engine.CameraView.RemoveCloudRegion(new(1));
```

- Within two thirds of its `Radius` (metres) of `Center` (world x, z) the sky
  holds at least the region's `Coverage`; past that it fades to the layer's
  own. It drifts at `Drift` metres per second from where it was placed, so
  move it by placing it again. `Darkness` (0 to 1, clamped) darkens its clouds'
  undersides and lets even less sun through them.
- The flat layer, the volumetric clouds and the shade on the ground all read
  it, so a storm overhead shades the ground under it. A region needs no layer
  coverage: it draws under the layer at coverage 0, lit as the layer would
  be (its twilight included), and with no layer set, under a default one
  1500 m up with 600 m clouds. The 32 lowest ids
  draw, and more are kept and warned of; they are retained camera-view state.
- Its volumetric clouds take its own `Kind` and `Thickness` (metres from the
  layer's altitude; 0 for the layer's), blending into the layer's over its
  outer third. A towering cumulonimbus front and a thin stratus overcast can
  stand at one base height.

### Volumetric clouds

With the renderer's `VolumetricClouds` setting `Low` or `High`
(`RustyEngineProductVolumetricClouds`, `RendererSettings`, the player's
[video options](#video-options)), the cloud layer is raymarched through a
slab from its altitude up by its `Thickness` (0: six tenths of the
altitude; a region's own where it stands), instead of drawn as a sheet:
billows of 3D noise at the cloud size, kept where they rise above the sky's
coverage (the layer's, raised by its regions), shaped by height by their
`Kind`: `Stratus` a thin even sheet, `Cumulus` (the default) flat bottoms
thinning toward the top, `Cumulonimbus` full almost to its top, with tall
billows. A stratus layer also draws smoother as the flat layer. Each sample is lit by the sun through the cloud between it and
the sun (Beer's law with a multiple-scattering term, a forward lobe toward the
sun and darker edges), and by the panorama behind it; a region's darkness
darkens it. The ground's shade samples the same density a third of the way
up the slab, so a cloud and its shadow agree.

- `EdgeSharpness` (0 for the default, 3) is how steeply a cloud's density
  rises from its rim: the gain on the noise above the coverage's threshold.
  Higher draws crisper rims and fuller cores, lower softer, wispier clouds.
  The light inside the clouds and their shade on the ground take it too, so
  a cloud and its shadow still agree.
- `DetailErosion` (0, the default, for none; about 1 strong) erodes the
  rims with a finer octave of the noise, the more the thinner the cloud, so
  the dense cores keep their shape and the edges break into smaller billows.
  Only the view's march takes it: the light through the clouds and the
  ground's shade keep the broader shape. It samples that octave once more
  per step where there is cloud: at `Low` under a 60 % cumulonimbus layer
  at 1920×1080 on an RTX 3080, the `clouds` pass took about 0.1 ms more
  (0.49 ms to 0.59 ms) with `DetailErosion` 1.
- The clouds are marched at half the view's resolution each way, into a
  target each world view keeps (by camera and viewport), and drawn over the
  sky upscaled. `Low` takes 12 steps a ray and `High` 24, with two steps
  toward the sun.
- Each frame the steps' per-pixel offset moves (a golden-ratio sequence),
  and each pixel is blended with its cloud as the previous frame saw it:
  reprojected by the camera's move, from the cloud's opacity-weighted
  distance, and by the clouds' drift since then. That is 20 % new a frame
  at `Low` and 10 % at `High`, more where the cloud moved across the
  target. Banding turns into a smooth fill over a few frames, and drifting
  clouds and a turning camera leave no trails.
  - A view seen for the first time, a new size, or a camera that jumps
    more than 50 m starts afresh with no history.
- It is timed as the `clouds` pass, the march and the composite together.
  `High` marches twice `Low`'s steps, and both follow the view's resolution.

- Off draws the flat layer; a software adapter refuses
  it (`SoftwareAdapter`) and draws the flat layer.
- Seen low across the sky, rays cross many clouds, so a given coverage looks
  fuller than the flat layer's. The sky's light and reflections see them
  as drawn ([the sky's light](#the-skys-light)).

## Wet surfaces

After rain, the scene's lit surfaces can read as wet:

```csharp
engine.CameraView.SetWetness(new(Wetness: .8f, Puddles: .5f, Frozen: 0));
WetnessReadout wet = engine.CameraView.ReadWetness();
```

- `Wetness` (0 to 1, clamped) darkens a surface's diffuse colour toward 55 %
  (metals keep theirs) and lowers its roughness toward 0.15, so the sun and
  sky glint off it. Up-facing surfaces take the full wetness, walls half of
  it, and undersides none.
- Only surfaces under the open sky get wet. Where an ambient light has a sky
  layer ([the sky's occlusion](#the-skys-light)), what it shades (the ground
  under a roof, a cave) stays dry. Without such a light every surface counts
  as open.
- `Puddles` (0 to 1, clamped) gathers standing water in patches about 2.5 m
  across on flat ground, as much as the surface is wet: darker still, nearly
  smooth and flat.
- `Frozen` (0 to 1, clamped; `new WetnessRequest(.8f, .5f, Frozen: .5f)`)
  turns the puddles to ice: it grows in from each puddle's edge, a thin rim
  at 0.25, about half at 0.5 and the whole puddle at 1, so lowering it again
  reads as a thaw, the ice shrinking back to water. Ice is paler and a
  little blue, flat, with blurred reflections (roughness 0.35); the wet
  ground around it stays as the wetness leaves it. [Snow](#snow-cover) lies
  over ice as over the ground. The two-argument `WetnessRequest(Wetness,
  Puddles)` is unfrozen.
- `ReadWetness()` returns the wetness in force from the end of the call
  (all zero while dry); `engine.renderer` reports it as `gpu.wetness`.
- A material can keep dry: `new MaterialRequest(...) with { KeepDry = true }`
  shades it as on a dry day beside surfaces that wet, such as a sheltered
  sign, an awning's underside or a waxed hull. Its product shader, if any,
  receives the dry surface.
- It applies to standard-lit world materials before their shade stage, so
  a product `shade(Surface)` receives the wetted surface. Water and unlit
  materials, sprites and particles are left as they are. Product WGSL reads
  the values as `frame.weather.x` (wetness), `.y` (puddles) and
  `frame.ice.x` (frozen).
- 0 (the default) draws exactly as dry. The setting is retained camera-view
  state like the wind. It costs nothing while 0; while wet, each lit
  fragment reads the sky layer once more. Frozen puddles cost no more than
  liquid ones.

## Snow cover

Snow lies on what faces up under the open sky, by one rule for the whole
scene: heightfield and voxel terrain, meshes, vegetation copies and their
impostors, and skinned meshes.

```csharp
engine.CameraView.SetSnow(new(Amount: .6f, Color: Vector3.Zero, TexelsPerMetre: 32));
SnowReadout snow = engine.CameraView.ReadSnow();
```

- `Amount` (0 to 1, clamped) is how much lies: at 1 all of flat ground is
  covered, at 0.5 about half of it in patches. A face holds less as it
  steepens and none from about 73 degrees from up, so walls and undersides
  stay clear. Noise over the ground (x, z) in patches about 1.7 m across
  breaks the cover's edge, as snow falls from above: soft on flat ground and
  sharper on steep faces. Where the amount, the slope and the sky decide the
  cover outright (open flat ground under a full cover), the noise is not
  computed.
- `Color` is linear; zero takes the Engine's snow white (0.82, 0.86, 0.92).
  Covered surfaces take it, rough (0.8) and not metallic.
- `TexelsPerMetre` above 0 decides the cover per texel of a world grid of
  that density over the ground, so its edge steps as painted pixels
  (CraftSurvive's 32 per metre matches its textures); 0 blends it smoothly.
- Only surfaces under the open sky are covered: where an ambient light has a
  sky layer ([dark caves](#dark-caves-an-ambient-lights-sky)), the ground
  under a roof, an overhang or a tree's crown stays clear. Without such a
  light every surface counts as open.
- Grass and flowers sink into it: scatter copies (vegetation fields, voxel
  scatter, scatter patches) drawn with a material that sets
  `SinksUnderSnow` shorten toward their origin, to a fifth of their height
  under a full cover, and pale toward the snow's colour, as much as the snow
  lies and the sky is open over the copy, so clumps under a tree keep their
  height and green. The sky is looked up once per vertex, the same for the
  whole copy, just above the top of the copy's mesh: a roof or a crown above
  it shelters it, its own blades (which cast into the sky's layer) do not.
  Their shadows and the depth pre-pass sink by the amount alone, since those
  passes cannot read the sky's layer; a change of the snow's amount redraws
  the shadow layers while any material sinks. Trees and rocks keep
  materials without it; other parts drawn with such a material do not
  move. It draws cheaper than
  standing grass under the same snow, since the sunk clumps cover fewer
  pixels.
- Snow lies over wetness: covered ground is the snow's colour and
  roughness, and the ground between patches stays as wet as the rain left it.
  `KeepDry` keeps a material dry, not clear of snow.
- It applies to standard-lit world materials after the wetness and before
  their shade stage, so a product `shade(Surface)` receives the covered
  surface; water and unlit materials, sprites and particles are left as
  they are. Product WGSL reads the amount and texel density as
  `frame.weather.z` and `.w` and the colour as `frame.snow_color.rgb`.
- `ReadSnow` returns the snow in force from the end of the call: the amount
  as clamped (0 without snow), the colour drawn and the texel density.
  `engine.renderer` reports it under `gpu.snow`.
- 0 (the default) draws exactly as none. The setting is retained camera-view
  state like the wetness, and costs nothing while 0. With snow, each lit
  fragment that faces up reads the sky layer once (shared with the wetness)
  and, where the cover is not decided outright, two octaves of noise, so a
  partial cover costs more than a full one.

## Projected decals

Marks that follow the ground and meshes (footprints and tracks, a scorch,
blood, an ash ring, a wet patch, a worn path) are decals: each is a box the
world pass projects an atlas region through, down the box's own -y, onto the
opaque surfaces inside it.

```csharp
engine.CameraView.SetDecalAtlas(new(marks, Normals: default, Emission: default)); // opened NearestMipmapped
engine.CameraView.SetDecal(new(Id: 7, Center: foot, Rotation: facing, Size: new(.3f, .6f, .3f),
    Region: new(0, 0, .5f, .5f), Color: new Color(1, 1, 1, .9f), Roughness: 0, NormalStrength: 0,
    Emission: Vector3.Zero, AngleFalloff: true, OnVegetation: false, OnAnimatedMeshes: false, LifeSeconds: 60, FadeSeconds: 10,
    Atlas: default)); // the camera's atlas
engine.CameraView.SetDecal(scorch with { Id = 8, Atlas = new(scorchImage, Normals: default, Emission: default) }); // its own
engine.CameraView.RemoveDecal(new(7));
DecalReadout decals = engine.CameraView.ReadDecals();
```

- `SetDecal` places or replaces decal `Id`. Every opaque, lit surface inside
  the box takes it: voxel and heightfield terrain, static meshes, a slope, a
  step's edge or a curved stone, so a mark never floats or clips as a flat
  quad would. `Rotation` zero is unturned; `Size` is metres along the box's
  own axes; `Region` is the atlas region its x and z span (zero: the whole
  atlas), v growing toward the box's +z.
- `Atlas` names the decal's own atlas (colour, normals, emission, as
  `SetDecalAtlas` takes them); `default` draws the camera's. Decals in one
  view may each name a different image: a product whose decal images are
  separate content images (one per module, say) names each on its decals
  and packs nothing itself. See [decal images](#decal-images) for what that
  costs.
- The atlas texel times `Color` blends over the surface's colour by the
  texel's alpha times `Color`'s alpha, before the surface is lit, so a decal
  takes the scene's light and shadow. Without an atlas a decal is its colour.
  `Roughness` above 0 lays that roughness where it covers (a wet patch);
  `NormalStrength` bends the surface by the normal atlas (`SetDecalAtlas`'s
  `Normals`: red along the box's +x, green up the region).
- `Emission` (linear RGB, may exceed 1) is light the decal gives off where
  it covers: times the emission atlas's texel (`SetDecalAtlas`'s
  `Emission`, laid out like the colour atlas), or the colour atlas's texel
  without one, by the same cover as its colour. It is added after the
  surface is lit, as a material's `EmissionColor` is, so shadows and night
  leave it glowing and above bloom's threshold it blooms; the colour blend
  is unchanged. It lights nothing else: a fire's light on its surroundings
  stays the product's point lights. Placing the decal again by `Id` with a
  new `Emission` (no remove) lets coals cool; `ReadDecals` counts the
  decals that emit.
- `AngleFalloff` fades the decal on faces turning away from the box's +y,
  whole up to about 60 degrees and gone from about 80, so a step's riser or
  a wall does not show the projection smeared along it. Without it every
  face in the box takes the decal.
- Vegetation copies (scatter, their impostors) and animated meshes are
  passed by unless `OnVegetation` or `OnAnimatedMeshes`: a footprint's box
  does not paint the grass or the walker's feet. Water, unlit and blended
  materials, sprites and particles are left as they are.
- Decals lay after the [wetness](#wet-surfaces) and the
  [snow](#snow-cover), so tracks show in the snow, and before the shade
  stage, so a product `shade(Surface)` receives the marked surface.
- `LifeSeconds` above 0 shows the decal that long in Engine presentation
  time from the call that places it, then fades it out over `FadeSeconds`
  in the shader, with no further calls, and the Engine removes it. 0 keeps it
  until it is removed or replaced; a product may also fade one by replacing
  it with a lower opacity.
- Each image is sampled with its own texture's filter, with mip levels
  chosen from the projection's screen gradients: open it `NearestMipmapped`
  for crisp texels up close (CraftSurvive's crunch rule), `Linear` for
  smooth ones. An image bound as itself also keeps its wrap, so a
  `Repeat` atlas repeats across a `Region` wider than it; its normal and
  emission images, laid out as it is, wrap as it does.
  `SetDecalAtlas(default)` removes the camera's atlas. An image released
  while a decal samples it is warned of (`CSHARP_RENDER_RESOURCE_IN_USE`),
  and the decal goes on without it; a decal whose own colour image goes
  draws its colour, never the camera's atlas.
- A scene holds at most 4,096 decals (`ReadDecals` gives the count and the
  budget); one more is refused as `CSHARP_DECAL_BUDGET`. They are retained
  scene state like the fog volumes, in a world-space grid of 2 m cells the
  renderer rebuilds when they change; a still set costs no upload. A
  fragment tests only the decals whose box reaches its cell. `engine.renderer`
  reports `gpu.decals`: the count, grid entries, the busiest cell's count,
  the buffer's bytes, the last upload and its CPU time, and how many emit
  and whether an emission atlas gives their light. Their shading is part of
  the `world` pass and grows with the decals per cell; a world view with
  none placed pays one read, and a decal that emits nothing skips the
  emission. A decal placed again rebuilds the grid like any change, so a
  product cooling its coals every update pays that rebuild each update.
- The world pass with them binds 15 sampled textures per shader stage,
  within the 16 WebGPU guarantees, so every device lays them.

### Decal images

The world pass binds one texture array per channel (colour, normals,
emission), whatever the number of images:

- Where every decal samples one image for a channel (the camera's atlas
  alone, as before, or one image of their own), that image is bound as
  itself with its own sampler, filter and wrap: nothing is copied and it
  draws and costs what one atlas did.
- Where decals sample several, the renderer copies each with its mip chain
  into decal pages: a square power-of-two slot per image (the power of two
  holding its larger side), packed largest first into layers the size of
  the largest slot. A copy is exact, not resampled, and is made once: the
  pages are packed again only when a decal names an image they lack or an
  image is defined again. A repack keeps the images already packed while
  they fit in pages no larger than the ones it replaces, and drops images
  no decal names any more once keeping them would need larger pages.
  Removing decals never repacks, so transient decals cycling over a few
  images stop repacking once those images share the pages.
- Each decal's row carries its region, layer and filter per channel, and
  a table after the rows each packed image's place in its pages. A packed
  image's samples stay inside the image at every mip level the filter
  reads, as its own sampler's clamp keeps them alone, so the images beside
  it in a page never bleed in, at a distance, at a grazing angle or at a
  crop of its edge: the footprint is held to the largest power of two
  within the image, and each axis keeps half a texel of the level read,
  and the anisotropic taps' spread along it, inside the image. A crisp
  (`NearestMipmapped`) image is minified without anisotropy there, as its
  own sampler does. That costs a few instructions per decal over a
  fragment, which an image bound as itself skips, and it means a packed
  image clamps at its own edge: the part of a `Region` past the image
  draws the image's edge in pages, never the image beside it.
- Pages are colour and emission sRGB, normals linear. An image declared in
  the other colour space is copied as stored, so it looks wrong (a warning
  says so): open normal images `Linear`. An image the pages cannot copy
  (not 8 bits a channel), larger than the device's texture side or past its
  layers is left out with a warning, and so are all of a channel's images
  when its pages cannot be allocated; their decals draw without them.
- Packed images take GPU memory again in the pages: the layers times the
  page side squared, 4 bytes a texel and a third more for mips, per channel
  used. At most 256 layers a channel; the page side doubles past that, up
  to the device's texture side. An image whose sides are not powers of two
  has the last texels of each mip level copied again to cover it, and may
  shift by up to a texel at distance, where its levels round down.
- `gpu.decals` reports the images, the pages' layers, side and bytes, how
  many times they were packed and the images left out. Software adapters
  and the browser's WebGPU take the same path: texture arrays and texture
  copies are core WebGPU.

## Precipitation

Rain or snow falls around the camera:

```csharp
engine.CameraView.SetPrecipitation(new(Drops: 30_000, PrecipitationShape.Streak,
    Velocity: new(1.5f, -14, 0.5f), Size: .03f, StreakSeconds: .05f,
    Color: new(1.6f, 1.7f, 1.9f, .6f), Additive: false, Radius: 16, Height: 10));
```

- `Drops` (at most 200,000; 0 stops it) fall at `Velocity` (world metres per
  second, wind included) through a box `Radius` metres to each side of the
  camera and `Height` metres above and below it. The box is tiled across the
  world and wraps as the camera moves, so the drops stay put in the world and
  the density stays even. Set `Drops` each update to change how hard it falls.
- `PrecipitationShape.Streak` draws thin streaks as long as a drop travels in
  `StreakSeconds`, stretched along the velocity (rain).
  `PrecipitationShape.Flake` draws round flakes facing the camera (snow, ash,
  glitter). `Size` is a drop's width in metres.
- `Color` is linear radiance and alpha: scale it with the time of day, as the
  drops take no light of their own. `Additive` adds it to the frame (glints),
  otherwise it blends over it.
- `PixelSize` (above 0) draws the drops as hard blocks of that many output
  pixels on a screen grid, to sit with nearest-filtered pixel art as the
  clouds' [`PixelMetres`](#clouds) does. A block has no soft edge: its alpha
  is `Color`'s times the fades below, whole over the block, though the world
  in front still cuts it. A flake is one block, or up to three across as it
  nears the eye, by `Size` on the screen. A streak is a stepped line one block
  wide along its projected travel, at most ten blocks long, and `StreakSeconds`
  sets that length as before. Drops move a whole block at a time. Far drops
  stay a block however small `Size`, so a block size suits larger `Size` and
  fewer `Drops` than a smooth fall. 0 (the default) draws them smooth.
- No drop falls where an ambient light's sky layer says the sky is closed
  overhead, so it does not rain under a roof or in a cave. Drops hide behind
  the world and fade softly into it, and fade out toward the box's sides.
- Nothing is simulated: each drop is one instanced quad placed by its index
  and the presentation time, so it holds while the simulation is paused. It
  draws in its own pass after the world, timed as `precipitation`.

## Volumetric fog

Fog that light passes through: shafts where the sun reaches past a wall or a
tree, a torch's glow in a misty cave, a valley bank, a wall of dust. It draws
while the renderer's `VolumetricFog` setting is `Low` or `High`
(`RustyEngineProductVolumetricFog`, `RendererSettings`, or the player's
[video options](#video-options)). Within the medium's reach (`Distance`)
it replaces the analytic distance fog (`SetFog`), which begins only where it
ends, so no surface is fogged by both; the analytic fog keeps fogging the
far view and the backdrop beyond. Refused or off, the analytic fog fogs the
whole view as before.

```csharp
engine.CameraView.SetVolumetricFog(new(Density: .02f, Albedo: new(.9f, .9f, .92f),
    Anisotropy: .6f, BaseHeight: 0, FalloffHeight: 25, Distance: 96, Ambient: 1));
engine.CameraView.SetFogVolume(new(Id: 1, FogVolumeShape.Ellipsoid, Center: new(40, 3, -20),
    HalfExtents: new(30, 6, 30), YawDegrees: 0, Density: .15f, Albedo: new(.85f, .8f, .7f),
    Emission: Vector3.Zero, Edge: .4f, NoiseScale: 6, NoiseStrength: .6f,
    NoiseVelocity: new(2, 0, 1)));
engine.CameraView.RemoveFogVolume(new(1));
```

- **The medium.** `SetVolumetricFog` fills the air: `Density` (extinction
  per metre at `BaseHeight`; 0 fills none, so only fog volumes
  draw) thinning by e every `FalloffHeight` metres up (0: one density
  everywhere); `Albedo` the colour it scatters; `Anisotropy` (-1 to 1,
  drawn clamped to it) scatters forward when positive, so fog glows
  looking toward a light;
  `Distance` (above 0, in metres; 96 by default) how far the fog grid
  reaches; `Ambient` how much ambient and sky light it scatters.
- **Fog volumes.** `SetFogVolume` places or replaces a box or ellipsoid by
  `Id` (the 64 lowest ids draw): `Density` at its heart, fading to nothing over `Edge` (0
  to 1, clamped) of its half extent; `Emission` light it gives off per unit of
  density (a glowing storm, an arcane haze); 3D noise cells `NoiseScale`
  metres across thin it by `NoiseStrength` as they drift at `NoiseVelocity`.
  Positions are in the renderer's world space, as an indirect light volume's.
  `RemoveFogVolume` takes one away.
- **The light.** Every light of the view lights it through its shadows
  (sun cascades, point and spot shadows), the sun and moon through the cloud
  layer, plus the ambient and hemisphere lights and the sky's light. Light
  shafts come from the shadows: fog in a wall's shadow stays dark.
- **How it draws.** A froxel grid over each world view (`Low` 96×54×48 cells,
  `High` 160×90×64, spaced quadratically in distance out to `Distance`) is
  lit and integrated front to back in two compute dispatches, timed as
  `volumetric-fog`; the finish pass dims each surface by the fog in front of
  it and adds the light it scatters, before exposure, and the background is
  seen through the grid's whole depth. A surface reads the grid a cell nearer
  than itself, so fog behind it does not leak through.
- **Temporal filtering.** Each world view (by camera and viewport) keeps the
  last frame's grid. Every frame each cell is sampled at a jittered point
  within it (a 16-point Halton cycle) and blended with its centre
  reprojected into that history: 25 % new each frame at `Low`, 10 % at
  `High`, more as a cell's centre moves across the grid, so near fog
  follows a moving camera without trailing. Shafts thinner than a cell
  build up over a few frames instead of blurring to the cell.
  - A view seen for the first time, a new grid or reach, or a camera that
    jumps more than a tenth of the reach in a frame starts afresh. That
    frame samples cell centres with no history, exactly as an unfiltered
    grid would, so a still capture draws the same.
  - The history adds one grid-sized copy a frame.
- It is timed as the `volumetric-fog` pass. The grid does not follow the
  resolution, so it costs the same at any output size; more lights in reach
  cost more, and `High` more than `Low`. The finish pass reads the grid once
  a pixel.
- It needs compute shaders on a GPU: a device without them, or a software
  adapter, refuses the setting (`NoComputeShaders`, `SoftwareAdapter`) and
  draws the analytic fog alone. Off, or on with no medium, volumes or
  regions, it draws exactly as without it. The medium, the volumes, and the
  fog regions and stirrers below are retained camera-view state, kept by a
  rebaseline and recorded by a scene snapshot.

### Fog regions and stirrers

Mist that moves where something passes: a sump whose mist parts around a
creature and closes into a swirling wake behind it, or a pocket kept clear
around a lantern. A fog region is a box of mist like a box fog volume, but
the Engine keeps a grid of cells over it, each with a flow and a density
factor that rests at 1, and moves them every frame. Stirrers are moving
bodies the product places in it.

```csharp
// A 30 x 6 x 4 m sump at quarter-metre cells (120 x 24 x 16), drifting along +x.
engine.CameraView.SetFogRegion(new(Id: 1, Center: new(0, 3, 0), HalfExtents: new(15, 3, 2),
    YawDegrees: 0, CellSize: .25f, Density: .45f, Albedo: new(.62f, .64f, .7f),
    Emission: Vector3.Zero, Edge: .08f, NoiseScale: 1.4f, NoiseStrength: .55f,
    Current: new(.35f, 0, 0), SettleSeconds: 3));
// Each step a foe moves: where it is, how fast it goes, how big it is.
engine.CameraView.SetFogStirrer(new(Id: 7, Position: foe, Velocity: foeVelocity, Radius: .7f,
    Push: .8f, Clear: .7f));
engine.CameraView.RemoveFogStirrer(new(7));
engine.CameraView.RemoveFogRegion(new(1));
```

- **A region** (`SetFogRegion`, by `Id`; the 8 lowest draw): `Density` at rest,
  `Albedo`, `Emission`, `Edge` and the noise as a fog volume's, turned
  `YawDegrees` about the vertical. `CellSize` (above 0) sets its cells: at
  most 128 along an axis, or the call is refused, and 131,072 in all, or
  it is warned of; all regions together hold at most 262,144, and a region
  that would go past that, in id order, is not drawn. `Current` (metres per second) is the
  flow at rest: it carries the noise as a fog volume's `NoiseVelocity`
  does. Over `SettleSeconds` (above 0; about two thirds gone after that
  long) a disturbance settles: density refills to 1 and the flow returns
  to the current.
- **A stirrer** (`SetFogStirrer`, by `Id`; the 32 lowest stir) is a
  sphere of `Radius` metres at `Position` moving at `Velocity`, which the
  product gives; it acts on every region it overlaps. `Push` (0 to 1)
  drags the flow toward the flow round a moving sphere out to three radii:
  forward ahead of it and behind it, backward at its sides, so the mist
  parts ahead and swirls in behind. `Clear` (0 to 1) empties the mist
  inside it. Inside it the flow is the current, so the hole it clears stays
  where it was made, a wake trailing it that fills back in as it settles.
  A still stirrer that clears is a clear pocket. A product moves its
  stirrers each step its bodies move; an unchanged one is not sent again.
- **The noise follows the flow.** Where a region's flow strays from its
  current (in a wake, around a body), its noise is carried along with it, so
  a passing body bends and swirls the detail already there, not only the
  density.
- **The light.** The froxel pass adds a region to the medium like a fog
  volume and lights it the same way: the lantern and point lights scatter in
  it through their shadows, and its own `Emission` glows. Positions are in
  the renderer's world space, so a product places a region in a separate
  space as it places that space's fog volumes.
- **How it moves.** Each output frame a compute step, timed as
  `fog-regions`, moves every region's cells on by the time since the last
  frame (at most 1/20 s): each cell takes what its flow brought from
  upstream, from the rest state beyond the region, settles, and is dragged
  and cleared by the stirrers within reach. A region placed anew, or moved,
  turned, resized or given a new cell size, starts at rest; changing its
  density, colours, noise, current or settle time keeps its cells. A
  reading (a tool's capture) draws the cells as they are and moves nothing,
  so the output's frames are the same with or without one. The cells cost
  16 bytes each, twice (the step reads a copy); the scene's limit is 8 MiB.
- **Snapshots and new renderers.** The cells are the renderer's, not part of
  the committed scene, so they cross with it: `engine.renderer.snapshot`
  writes them as the live renderer evolved them (`fog-field.bin`), and
  `rusty-scene-render` starts the snapshot's regions from them, so it draws
  the same wakes; a renderer that replaces another (a rebaseline) starts
  from the old one's. A region at another place or with other cells than
  the carried ones starts at rest.
- **Cost.** The step costs per cell and stirrer and does not follow the
  froxel grid or the output size; the light pass reads a region's cells
  only in the froxels inside its box, which then cost about as a box fog
  volume's do, plus a second noise sample where the flow strays from the
  current. A sump-sized region with a few stirrers adds a few thousandths of
  a millisecond on a desktop GPU at either quality.
- It draws with the volumetric fog, at its quality, and is refused with it
  (a software adapter, a device without compute shaders). `fixtures/csharp-fog-stir`
  shows a body crossing a sump under a sweeping lantern.

## The backdrop

A second scene can stand behind the world, drawn by a camera linked to each
world view: distant ranges on the skyline at the scale of a world map, or a
miniature of space behind a ship. This is the multi-camera "3D skybox".
Appearances placed in the `Backdrop` render layer, voxel scene
presentations moved there, and heightfields and
[vegetation fields](vegetation-fields.md#in-the-backdrop) made there stand in
**backdrop units**. The product links
the layer to the world's cameras:

```csharp
// Every view without a link of its own (no camera), anchored at a world point of the walking session.
engine.CameraView.SetBackdrop(new(Camera: default, Session: walking,
    Anchor: new(CellX: 0, CellY: 0, CellZ: 0, OffsetX: 0, OffsetY: 0, OffsetZ: 0),
    Origin: Vector3.Zero, Scale: 1000));
engine.Graphics.PublishSnapshot([new AppearanceFact(id, false, 0, at, ranges, true, RenderLayer.Backdrop)]);
engine.VoxelScenePresentation.SetLayer(new(mapTerrain, RenderLayer.Backdrop));
engine.Presentation.CreateEmitter(smoke with { Backdrop = true });
```

**The link**
- `Scale` is world metres per backdrop unit: 1 draws the backdrop at world
  scale (a far field beyond the world's far plane), 1000 a 1:1000 miniature.
- `Anchor` is a world point, exact (integer metres and a fraction), and
  `Origin` is where it lies in the backdrop. With a `Session`, the anchor is
  resolved into that spatial session's local frame at its current world
  origin, and again after every `WorldOrigin.Commit`, so the backdrop stays
  where it was with no product call. Without one (`default`), the anchor is
  in the cameras' local frame as given. The product moves either whenever
  it wants, for example to recentre on a region.
- `Camera` links one camera's views; `default` links every view without a
  link of its own. Two views can take different links, or only one view a
  backdrop. `ClearBackdrop(new(camera))` removes one, and
  `ClearBackdrop(new(default))` the link every view takes. (`Camera` and
  `Session` are `OptionalCamera` and `OptionalSpatialSession`: a camera or
  session converts to one, and `default` is none.)
- Each world view draws the backdrop with its own rotation and field of view
  from `Origin + (eye − Anchor) / Scale`, so walking 100 m at 1:1000 moves
  the backdrop camera 0.1 units, and turning turns both alike.

**Drawing**
- The backdrop draws over the sky, the sun and the clouds and before the
  world. The world then clears depth and draws over it, so world geometry
  always covers it, however near the backdrop's own depth is.
- Its camera's depth range is fitted to what the backdrop shows. The
  world's depth precision is unchanged, and nearer backdrop than a
  ten-thousandth of its far plane is clipped (the world covers it).
- It is lit by the world's ambient, hemisphere and directional lights, and
  by the sky's light. Lights placed in the backdrop light only the backdrop.
- The brightest directional light that casts in the world (`shadows` on,
  `LightShadowIntent.Requested`, kept by the budget) also casts in the
  backdrop, through four more cascades fitted to each backdrop camera over
  its whole depth range, the light's `Range` aside. Every shown backdrop
  part casts (unless its fact says `ShadowCasting.None`) and every backdrop
  surface receives, so a range shades itself and the valleys behind it. The
  cascades are fitted as the world would fit them at world scale, so a 1:1000
  range's shadow falls as the same range's would at 1:1 (`tests/backdrop.rs`
  checks both), its texels a thousand times finer in backdrop units. Other
  lights cast no shadow there. The renderer setting `BackdropShadows`
  (`RustyEngineProductBackdropShadows`, the `backdropShadows` video option;
  on by default) turns it off, which draws the backdrop exactly as without
  shadows.
- Distance fog, height fog and the atmosphere's haze are reckoned at the
  backdrop's **world-equivalent** distance and height, and the cloud layer
  shades it where it would stand in the world. A backdrop range 5 km out at
  1:1000 therefore draws as the same range would at world scale
  (`tests/backdrop.rs` checks this pixel for pixel across turns and walks),
  and fog matches at the join.
- Volumetric fog over the world covers the backdrop, as it covers the
  background.
- Static meshes, animated meshes, sprites, voxel presentations and particle
  emitters (`Backdrop = true`: anchor, velocities and sizes in backdrop
  units, no collision) can stand in it, opaque, masked, blended, soft and
  water alike. A backdrop of particles alone draws. The backdrop casts no
  shadow on the world, is never pickable, and adds nothing to collision. A
  voxel presentation's session still owns its collision, apart from the
  walking session's.
- A voxel presentation in it measures its level of detail and its scatters
  from the backdrop's eye: where the camera of the lowest-ordered primary
  view stands in the backdrop under that view's link, as each update
  settles. Its coarse distance and its scatters' radius, fade and density
  (copies per square unit) are in backdrop units, as its voxels are: a
  1:1000 continent coarse beyond 20 units is coarse beyond 20 km
  world-equivalent. Moving or clearing the link updates it on the next
  update; without a link it draws every chunk at full resolution and grows
  nothing.

**Cost**
- Without a link, or with nothing shown in the layer, nothing is drawn and
  nothing changes.
- With one it is a pass of its own, timed as `backdrop`: the backdrop's
  parts listed on the CPU, drawn and finished. The world view's background
  is submitted before it.
- Its cascades render in a pass of their own, timed as `backdrop-shadows`,
  when the backdrop camera's fit moves them or a caster in them changes,
  and not while the camera stands. Sampling them is part of the `backdrop`
  pass. They take four more 1024²
  atlas layers while a backdrop is linked.
- Perspective views only: an orthographic view draws no backdrop.
- With the sky's light on, the light and reflections see the backdrop as
  the first primary view draws it around its eye
  ([the sky's light](#the-skys-light)): water and wet ground reflect the
  ranges on the horizon.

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
  (the finished colour there, alpha its coverage), `depth` (the world's
  depth there, 0 at the near plane, 1 at the far plane and over the sky)
  and `time` (the presentation time in seconds, modulo a day).
- `picture_at(uv)` samples the finished picture anywhere, filtered, so an
  effect can refract, shift or blur it. `picture_size()` is its size in
  pixels.
- `effect_parameter(0..3)` reads `Parameter0` to `Parameter3`, and
  `effect_texture_a(uv)` / `effect_texture_b(uv)` read `TextureA` and
  `TextureB` (white when unset, or once its texture is
  [released](#blend-authored-time-of-day-skies)): a droplet normal map, a noise.

The result replaces the pixel. The picture is finished first (fog, grade,
tone mapping, bloom), so the effect works in display values, and the
product UI draws over it. Under a temporal stage ([TAAU](#temporal-upscaling-taau)
or [DLSS](#dlss)) the picture is what the stage resolved at the output's
resolution, anti-aliased, and `depth` is still the render resolution's
nearest. Otherwise the picture is the render scale's when there is one, and
the effect upscales it. Under a temporal stage the effect needs a picture
of the output's size beside the output, 4 bytes a pixel (14.7 MB at
2560×1440).

While an effect is set, each primary view draws into a picture of its own,
and one full-screen pass runs the effect into the view, timed as
`image-effect`. `Shader` handle 0 removes the effect, and the views draw
straight into the target again. Releasing the shader's resource while the
effect is set removes it too, with a `CSHARP_RENDER_RESOURCE_IN_USE`
warning, and the renderer lets the shader go once no material holds it, so
swapping effect shaders per region does not grow GPU memory. A shader
handle the product released, even one whose shader a material still holds,
or never opened leaves the effect off, with one `CSHARP_IMAGE_EFFECT`
warning per handle. A handle to a resource that is not a shader is
refused. A shader that does not compose leaves the
effect off, and the renderer's skipped ops name its file and line. A shader may define both
`shade` and `image_effect`.

## Fixture

`fixtures/csharp-lighting-sky` uses the packaged SDK, a voxel room, a retained
torch light, a persistence round-trip and two deterministic authored panoramas.
Commands: `lighting.inspect`, `lighting.torch true|false`, `lighting.sky 0..1`,
`lighting.room`, `lighting.cave` (from the back wall toward the doorway),
`lighting.indirect sky|floor|off` (the probe volume over the room),
`lighting.dig <x> <y> <z>` (clear one of the room's voxels: its chunk
re-meshes and only the probe bricks around it rebake),
`lighting.follow <x> <y> <z>` (move the volume's centre),
`lighting.fog <density>` (0 turns it off),
`lighting.exposure <exposure>` (ACES filmic), `lighting.atmosphere true|false`
(height fog, sun haze, disc and halo), `lighting.panorama` and
`lighting.torch.flame true|false` (a fire by the wall: a soft additive flame
flipbook, soft additive embers and soft alpha smoke, with the camera on it;
`lighting.torch.softness 0` gives them hard depth edges again and 1 the
authored softness; [particle bursts](csharp-lifecycle.md#particle-bursts)
describes the two options), `lighting.facets true|false` (a welded
low-poly sphere and the fixture's low-poly tree twice: their authored smooth
normals on the left, the flat-shading material on the right, by the torch),
and `lighting.wind <strength>` (the tree under a material with a wind bend,
a clump of grass cards whose vertex alpha weights their flutter, and a
banner a product displace stage (`content/wave.wgsl`) waves, with the
camera on them; 0 stills the wind, below 0 clears the scene),
`lighting.water 3|2|1|0|-1` (a dual-contoured sand bank sloping into a water
slab with a cube pier, seen from the bank under the sun: 1 the water
feature with the fixture's foam and ripple textures, 2 the same water
absorbing and refracting the sand behind it, 3 an opaque glossy ice slab
reflecting through `ScreenReflection`, 0 the same slab as a plain
blended material, below 0 clears the scene),
`lighting.reflections off|low|high` (the renderer's screen
reflections: the bank and the pier in the water or the ice), and
`lighting.vertexocclusion <strength>` (the room's cube vertices darkened by
the voxels around them, with the camera on the room's far corner), and
`lighting.flash <strength> <shimmer>` (an image effect from
`content/flash.wgsl`),
`lighting.precipitation <drops> <shape> <pixelSize>` (rain, shape 0, or snow,
shape 1, around the camera, as hard blocks of that many pixels or smooth at 0;
none in the room under its roof),
`lighting.wetness <wetness> <puddles>` (the room's surfaces wet after rain),
`lighting.frozen <frozen>` (their puddles frozen, keeping the wetness in
force),
`lighting.snow <amount> <texels per metre>` (snow on the mesa and the open
ground, none on the room's floor under its roof),
`lighting.clouds <coverage>` (a drifting cloud layer over the panorama, with
the camera up toward it; 0 clears it, and `lighting.sky` moves the sun that
lights it from noon to dusk),
`lighting.moon <phase> <radiance>` (the moon beside the sun, with the
camera up toward it; radiance 0 takes it away),
`lighting.stars <limit> <spin>` (the star field from
`content/sky.stars.json` with its band, to that limiting magnitude, turned
that many degrees about a pole 40° up, with the camera on the pole; a limit
below -30 takes it away),
`lighting.twilight <elevation> <radiance>` (the sky's sun apart from the
ground's light at that elevation, below the horizon when negative, its disc
blooming at that radiance, over clouds lit through an 8° twilight;
`lighting.atmosphere true` restores the light's sun),
`lighting.backdrop <scale>` (ranges ringing the room 1.5 to 6 km out, a
heightfield mesh, and a dual-contoured mesa, drawn behind the world at
1:`scale` and seen out of the doorway; 0 removes them), with
`lighting.backdrop.shadows <enabled>` (the sun's shadow over them, under
`lighting.shadows`).
`generate-particles.py` regenerates its three authored sprites and
`generate-water.py` the foam and ripple textures.
`lighting.sky` also moves the fixture's sun from noon at 0 to a low dusk sun
at 1. Debug selection is explicit fixture
assistance; no downstream gameplay acceptance is implied.
