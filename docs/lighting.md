# Lighting

Use retained `Graphics` lights for cave and torch illumination. They support
point/spot attenuation and directional light. `ShadowIntent.Requested` draws
shadow maps only when the renderer enables shadows (`render-wgpu`
`RendererSettingsDescriptor::shadows`). A C# product enables them for both streamed and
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

Every colour here is linear; decode an sRGB colour with `Color.FromSrgb`
([colours](csharp-lifecycle.md#colours)).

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
blend from one cascade into the next, and the shadow fades out at the range;
past it a [heightfield's ridges](heightfield-terrain.md#long-shadows) can
shade the land for kilometres when the sun is low.
A longer range spreads the same maps over more ground, so near shadows get
coarser. Each world view, a capture included, fits the cascades to its own
camera, so a composition that draws several world views a frame renders them
once for each. The brightest casting sun also casts in
[the backdrop](skies.md#the-backdrop), through four cascades of its own. For
shadows that hold still as the camera moves, see
[steady sun shadows](#steady-sun-shadows).

A blended material's parts cast no shadow (a lake does not shadow its bed,
glass throws no block of dark) unless the material sets
`TranslucentShadow`, when they cast as opaque parts do, or
`ShadowTransmission` (linear RGB `0` to `1` per channel,
[glass](materials-and-shaders.md#glass-refraction-and-tinted-sun-shadows)),
when they cast coloured directional sun shadows across shadow-map cascades
(including steady sun shadows), ray-traced sun shadows, ray-traced direct
light, ray-traced global illumination / offline reference, and baked indirect
light probes (point and spot lamps are unaffected). Cascades omit tinted
shadows cleanly on devices capped at 16 sampled textures per shader stage,
and scenes without tinted-shadow materials pay nothing. A layer re-renders
only when its view changes (the light moves, turns or changes range; a
cascade when the camera moves), a part in it is added, removed, moved or
posed, or heightfield ground in it morphs as the focus nears. A lamp that
flickers by changing colour or intensity re-renders nothing, and a moving
object re-renders only the layers that see it.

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

In a sun's or a lamp's layers every part casts from both its faces, so light
does not come in under a thin slab or along the foot of a wall. Casters draw
with a slope-scaled depth bias, and receivers look a layer up from a point
moved one and a half of its texels along their normal (two and a half for a
soft light) and half a texel nearer the light, so lit surfaces do not shadow
themselves at any resolution or distance.

A lamp may stand inside its own lantern or flame. What is nearer a point or
spot light than half a metre casts on everything past that half metre, and
only from its faces toward the lamp: a torch under its flame throws a shadow,
while the shell around a lamp, seen from within, does not shut it in. A
lantern modelled with inner faces casts from those, so its frame shows as bars
of shadow and a solid pane there would keep the light in. Nothing is lit or
shaded by what is nearer than a centimetre. Sprites, rigs, splats and scatter
copies cast only from half a metre out.

`RustyEngineProductShadowBudget` caps the shadow layers rendered at once
(0, the default, for no limit). With a budget, the Engine chooses which
requesting lights cast each frame: higher `ShadowPriority` first, then nearer
the camera (a directional or ambient light counts as nearest), each while its
layers fit; a light already casting counts a metre nearer so the choice does
not flicker. A point or spot light the budget leaves out keeps a small shadow,
64 texels a map: its edge is coarse, but its light stays behind walls. It holds
the meshes that stand still. One that moves leaves it, and is back half a second
after it comes to rest; scatter copies, sprites and splat figures are never in
it, so nothing that moves costs a lamp past the budget anything. Small maps come
on top of the budget and share one page of the atlas, room for 170 point lights,
in the same order; what is past that, and a sun or an ambient light left out,
lights without a shadow. A product keeps its intents and
priorities and needs no nearest-N policy of its own. `engine.renderer.status`
reports the layers, pages, budget, casting lights, the renderer handles of
lights the budget left out and how many of those cast a small shadow
(`smallShadowLights`), the layers and casters re-rendered last frame, and
the atlas's GPU bytes (`atlasBytes`, every allocated depth page). `readers`
names what read the layers last frame, how many each did and how many nothing
else read (`alone`), and `unreadLayers` counts those nothing read, which are
neither rendered nor held ([traced direct light](#ray-traced-direct-light)). Its
`gpu.passes` time a frame's shadow-layer rendering as `shadows`, in the frames
that render layers; with no layers it reads no frames.

A caster that moves in a layer (a posed character, a door, a carried prop)
becomes dynamic for that layer, and so is a caster whose stage moves it with
time (wind, a product caster stage). The layer keeps its static casters' depth in a static cache
and, while only dynamic casters, swaying sprites or the selected scatter
copies change, restores that depth and redraws just them: one walking
resident among thirty props draws one caster per face, not thirty-one, and
a swaying tree among a town's houses redraws the tree, with the same
shadows. A static caster that moves, joins or leaves, or a voxel volume that
is edited, renders the static depth once more. Both redraw only the rectangle
of the map that may have changed: what the caster shaded and shades now, or
the edited cells alone, with the casters that reach into it. A caster the wind
or its own stage moves redraws the whole map. Only the parts that changed are
weighed against each layer, so a layer that none of them is in costs next to
nothing, whatever the scene holds; a layer whose view changed is listed from
every caster. The cache holds a 16 MiB page
for each page of the atlas where a layer has had a dynamic caster
(`staticCacheBytes`), and makes one a frame: a layer whose page is still to
come draws all its casters. Casters of an opaque material that no wind or
stage of its own moves draw together whatever they are made of, so a layer
costs the processor little more for walls of many materials than for walls of
one. A cascade
draws whole in a frame its view changed: the camera moved or the light
turned. Each turn of a sun culls and redraws its cascades' static casters,
so a product that turns its sun by small steps many times a second pays
that every few frames; the sun's direction needs to change only as fast as
the shadow visibly moves.

### Steady sun shadows

`SteadySunShadows` (`RustyEngineProductSteadySunShadows`, off by default)
draws the suns' shadows in the world into square maps about the camera that
hold to the world, in place of the cascades. A shadow then stays as it is
while the camera turns, walks and flies; with cascades its edge crawls and
changes with the view. The first square is 32 m across, each next one up to
three times as wide, and the last reaches the light's `Range`: three squares
for the default 100 m, five for a kilometre, five at most. A receiver takes
the finest square that reaches it, so a texel of a 1024 map is 3 cm near the
camera, and 2 m at a kilometre: ask for a `ShadowResolution` of 2048 with a
long range.

- A square stands on a grid of an eighth of half its side and is drawn again
  when the camera is past the next line: every 2 m for the first, every 125 m
  for the widest of a kilometre. Turning the camera draws nothing. A still
  camera, or one that walks between lines, costs what moving casters do.
- The square that waited longest is drawn each frame; the others keep the map
  they have, which is as right where it lies. So a sun that turns by small
  steps costs a frame no more than one square, and its shadows follow within
  five frames. A square the camera has outrun is drawn at once besides. A sun
  set more than five degrees elsewhere, and a camera that jumped, have every
  square at once, and so has a [capture](presentation-capture.md) of held time.
- An edit, and a caster that comes or goes, shows in the next frame in every
  square it is in.
- Scatter copies are kept in the squares too. As the wind moves them, only
  squares of 20 texels a metre and more redraw them each frame.
- Of several world views in a frame, the squares follow the first. Another has
  those drawn again that do not reach about it, and the first takes them back
  in the next frame. The backdrop keeps its own cascades.
- On a Radeon 8060S at 1920×1080, in a valley of 12,000 trees with shadows to
  a kilometre, running takes 0.05 ms of GPU for the maps and 0.5 ms of CPU a
  frame (cascades: 0.76 and 2.2 ms), and a turning sun 0.29 and 1.0 ms (1.02
  and 2.0). Each map has a second one beside it for what stands still, so five
  squares of 2048 take 160 MB.
- Reading shadows a kilometre away costs wide views 0.25 ms there, as it does
  with cascades. A GTX 1050 pays 2 to 5 ms for a kilometre and at most 0.7 ms
  for 250 m: give a weak card a shorter `Range`.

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
with the distance from the caster; with MSAA the shadows are hard.
[Volumetric fog](weather.md#volumetric-fog) sends a ray from each cell of its
grid that has fog in it, timed within `volumetric-fog`, and a lit particle one
from the middle of each quarter of a billboard, or from a cube's middle
(`ray-particles`). Each lit pixel of a sprite, a parts rig or a splat figure
sends its own, as blended parts do (a figure on a pixel grid from the middle of
the pixel's block), and so do the cells of [powder smoke](powder-smoke.md) and
the ground seen through it. A rig placed in the viewport sends none. The other
lights and the [backdrop](skies.md#the-backdrop) keep their shadow maps.

The rays meet what the cascades would draw, from the renderer's
[ray scene](performance.md#renderer-statistics): the scene layer's shown
parts that cast, swaying with the wind, and the scatter copies within the
sun's reach, and heightfield tiles [as their pages draw](heightfield-terrain.md#drawing).
A voxel body [shown as a volume](voxel-bodies.md#on-the-screen) has no
triangles: a ray that enters its box walks its cells, so an edit shows in the
next frame and builds nothing. A masked material casts where its base texture's alpha, times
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

### Ray-traced direct light

`RayTracedDirectLight` (`RustyEngineProductRayTracedDirectLight`) traces every
light that casts shadows to the world's opaque surfaces, the sun, lamps without
a range and glowing materials among them, in place of their shadow maps. A lamp
costs no map, so the shadow budget leaves none out: each one that asks for a
shadow throws it. `gpu.passes` times it as `ray-direct`.

Each light has one owner in the picture:

| Light on an opaque surface | Brought by |
| --- | --- |
| A light with a shadow intent | Rays |
| A light without one | The light loop, unshadowed, as ever |
| A glowing material, on what is around it | A ray of this pass; global illumination's paths where they draw, and an [indirect light volume](#indirect-light-the-probe-volume) inside it |
| Ambient and hemisphere light, and the sky | As without the setting |

- **When it pays:** maps leave out the light of what glows unless global
  illumination or a light volume brings it, and hold a map for every lamp. For a
  few lamps that have maps of their own they are nearly as right as the rays,
  less noisy and cheaper.
- **How a pixel is lit:** its surface is found from a depth pass of the view's
  own, the four lights of its [cluster](csharp-product-project.md#clustered-lighting) that could be brightest
  there take a ray each, and one drawn from the rest stands for them. Up to
  five lights are therefore exact, without noise. More are right on average,
  with noise a temporal stage (`Temporal` or `Dlss` antialiasing) gathers; Ray
  Reconstruction leaves little more of it than maps have. The world pass shades them
  with the fragment's own normal and material. Where clustered lighting is off,
  or a cluster holds more lights than it names, the choice is among all of them.
- **Glowing materials** take one more ray, to a point chosen among 32 on the
  parts that glow, a voxel volume's open faces among them. Half of the 32 go to
  parts by the light they give off (their area times how bright they are) and
  half to every part alike, and within a part to a triangle by its area. A mesh
  that closes on itself is the least noisy: no candidate behind it is chosen
  from outside. The noisiest places are those within a few centimetres of a
  glowing part, and those where many parts glow and one small one beside the
  surface lights it most.
- **Edges:** a point, spot or directional light throws a hard shadow, as thin
  as what casts it, down to the contact. The sun has its disc under a temporal
  stage, as [above](#ray-traced-sun-shadows). For a soft lamp shadow, use a
  glowing part with a size. A lamp may stand in its own lantern or flame, by
  the same rule as in a shadow map, and here scatter copies follow it too.
- **What keeps shadow maps:** rays light only opaque surfaces. Blended
  materials, sprites, splats, lit particles, the sea, volumetric fog and powder
  smoke still read maps. So do opaque surfaces of an ambient light's
  [sky](#dark-caves-an-ambient-lights-sky), unless global illumination draws,
  and wetness, snow and precipitation always. A layer that none of them can read
  is not rendered, and without any the atlas is not held; `readers` says what
  keeps the rest.
- **With `RayTracedShadows` too**, they trace their own sun shadows, and the
  sun's cascades are not drawn.
- **Until it is ready** (the ray scene's first build) the shadow maps draw, as
  they do once the setting is off. A mesh stops no ray until its structure is
  built: about a million triangles and 64 new meshes a frame, the nearest
  first, after a scene's first frame. A scene that brings more at once is too
  bright for the frames that takes. The scene tool's report counts the
  meshes that wait (`gpu.rayScene.waiting`).

The rays meet the same scene as the sun's, and it is refused as they are. A
view with more than 65,534 lights draws with maps.

### Ray-traced reflections

`RayTracedReflections` (`RustyEngineProductRayTracedReflections`) sends a ray
wherever water, the sea, glass or a glossy material
([screen reflections](materials-and-shaders.md#screen-reflections)) mirrors
something the view does not show, so a tower stays in the pond when it leaves
the screen. What a pixel reflects comes from the first of these that has it:

1. the march of the view, as `ScreenReflections` sets it (with `Off`, every
   reflecting pixel sends a ray);
2. a ray, where the march finds nothing or is unsure;
3. the probes and the sky, where the ray meets nothing.

- **What a ray meets** shows its own colour, texture and glow, lit where it is
  by every light of the view. The sun's shadow on it is the one the view shows,
  from its cascades; a ray tells where none of them reaches, and everywhere with
  ray-traced sun shadows or direct light. The four strongest lamps that cast
  shadows take a shadow ray each, and the other lamps are dimmed by the share of
  those four that got through. Ambient light, probes and the sky light it as
  they light the world, but nothing it reflects is itself lit by reflections.
- **It is sharp** and without noise, as the march is: the roughness weights
  it and does not blur it.
- **The sea** is met as
  [global illumination meets it](#indirect-light-ray-traced-global-illumination),
  with the sun's glitter on it.
- **What it misses:** blended parts, sprites, splats, particles and debris are
  not in the ray scene. The march's view and a ray's agree on a surface's colour, not
  on its highlights.
- **Fog** lies before what is reflected as it does in the view: a cliff in the
  water is as pale as the cliff, less what the water takes. That holds for the
  march and for rays, in water, the sea, glass and glossy materials, with
  [distance, height](renderer-settings.md#exposure-tone-mapping-and-fog) and
  [volumetric fog](weather.md#volumetric-fog), and for what global
  illumination's paths mirror. Of volumetric fog it is the medium that fills the
  air, not fog volumes and regions. What the march finds takes it as bright as
  the view shows it there, shafts and all; what a ray meets takes it as it is
  lit half way into what it hides, without shafts. Distance fog dims a lamp
  brighter than white by its share, as it does in the view. A fog colour both
  too bright and too strong for the tone mapping to show of any light, such as
  pure blue under ACES, is mirrored as the nearest it does show. The sky a
  surface mirrors is not fogged. Without fog it costs nothing.
- **What it costs:** a ray for each pixel that reflects something the view does
  not show, up to four shadow rays where it hits, or five without the sun's
  cascades, and a look at every light row there. For water, glass and glossy
  materials `gpu.passes` has it in `world`. The sea sends its rays after it is
  drawn, in `ocean-mirror`: its waves hide one another and its far triangles are
  slivers, so its surface shades each pixel several times over, and a ray costs
  more than the rest of that. This way every second pixel sends one, also under
  multisampling, and the others take what the pixels beside them met, most from
  the one that mirrors the most nearly the same way. It holds 8 bytes a sample
  and 4 a pixel for that. Where nothing reflects, rays cost only the ray scene,
  and with the setting off nothing at all.

The rays meet the same scene as the sun's, and it is refused as they are.
Refused, or until the ray scene is ready, the march and the probes reflect
alone. Under global illumination opaque materials take their reflections from
its paths, and water and glass from these rays.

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
  square nothing is occluded. Under a [probe volume](#indirect-light-the-probe-volume)
  whose ambient light is the sky the square is not drawn once the probes
  shade every sheltered place in it, unless wetness, snow, precipitation or
  volumetric fog asks where the sky is open. Under
  [ray-traced global illumination](#indirect-light-ray-traced-global-illumination)
  it is drawn only for those and for what still takes ambient light by it:
  blended materials, sprites, splats and the sea.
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
extent, spacing, bounces, ambient, session))` asks for one volume over the box
`center ± extent`, and around it over every sheltered place, so a hall across
the valley is as dark as from its door. The Engine places probes `spacing`
apart (0.5 to 8 m, at most 262,144 in the box) on a world lattice, traces 64 rays from each through
the world's shown opaque triangles and the cells of voxel bodies shown as
volumes, and keeps what arrives as low-order
spherical harmonics (four RGB coefficients a probe). A ray that leaves the scene sees the sky:
the hemisphere light, the sky's light when it is on, and the ambient light
when `ambient` is `IndirectAmbient.Sky`. A ray that hits a surface sees its
emission (times its emission map's mean) and its colour (times its texture's
mean, or its atlas region's) lit by the directional, point and spot lights that reach it through shadow
rays; `bounces` passes (1 to 4) carry that light on, each pass one bounce
further. A probe inside rock is filled from its neighbours: one on a wall's
surface from the side its rays found open, one inside the wall from the side
its nearest way out faces. A surface that a ray meets reads the probes on its
own side of a wall, as a drawn one does, so daylight does not come through a
wall with the bounces.

Where the volume covers a surface the standard shader samples it trilinearly
(offset along the normal) in place of the ambient and hemisphere rows and
the sky's light, fading back to them over the last cell before the ground
without probes; metals reflect it. Opaque and blended parts, lit splats,
sprites, an emitter's particles with `Lit`, and [volumetric
fog](weather.md#volumetric-fog) all read it, so a figure and the mist beside
it take on the same bounced colour and lose it together. With `IndirectAmbient.Sky` an enclosed room gets only what its
torches bounce and what comes in through its openings, so a cave is dark by
itself and a doorway spills daylight a few metres in. With
`IndirectAmbient.Floor` the ambient light stays everywhere and the probes
add the hemisphere, bounce and emission over it, for a product whose ambient
is a deliberate fill. An extent of zero turns the volume off; the next frame
draws exactly as before.

- The volume is kept in bricks of 8 probes a side, 16 m at a spacing of 2 m,
  each the same cell of the world wherever the volume stands. It keeps the
  bricks the box touches, and those of the sheltered places within 32 bricks
  of the box's centre along x and z and 16 up and down (512 m and 256 m at
  2 m): where rays straight down past a brick's probes find a floor 1.5 to
  48 m under something from which next to no sky is seen (60 of 64 rays
  stopped), four of the 64 at least, with two probes around. Under a wood's
  crowns or an awning more is seen, so beyond the box the ground there is lit
  as open. The
  nearest have the room, up to 2,048 bricks (each 23 KB of texture, 48 MB at
  most, and beside it for the bake 27 KB and 25 KB more for each bounce after
  the first: 106 MB at most at two); farther ones draw as open ground, counted as
  `bricksRefused`. A brick stays while its place is sheltered and in reach,
  and bakes again only when something in reach of it changes.
- A world that moves its [origin](csharp-helpers.md) names its spatial
  `session` in the request. When that session's origin moves, by any whole
  metres, the volume stays where it is in the world and keeps its light in the
  next frame, with nothing to bake and no product call; what the product
  publishes itself has to move in the same update. With `default` for the
  session the lattice counts from the local origin, and a move of everything
  is a change of everything: the volume bakes anew, and until it has, what is
  sheltered is lit as open ground.
- The bake runs on a worker thread, never
  the render thread, which only names the parts there are, those that changed
  since the last bake anew: the worker poses the skinned meshes, builds a tree
  over the triangles of each mesh it has none of yet and a small one over the
  parts, then bakes up to 32,768 probes together, and eight bricks upload at a time
  while the old probes keep drawing. A mesh's tree stays as long as a part draws the
  mesh, so what moves, or a volume that does, costs its bricks and no tree but
  a pose's. Cubes need no tree: of a mesh of cube faces, such as a chunk, rays
  walk the cells, whose faces are a few bits each, all of the chunk's
  materials at once. Nor does a voxel body shown as a volume: rays walk its
  cells, and an edit of it brings the worker the 16-cell tiles it touched. In a browser the skinned meshes are posed on the thread that draws
  and that worker is [a module of its own](../web/README.md#the-renderer-module),
  on one core.
- A change rebakes only the probes whose light it changes. For a part's move,
  mesh, visibility or material, or an edit of a voxel body, they are those
  within 16 m with a ray to a place that is other than it was, or to one where
  the light of a lamp or the sun lands that goes past there, or did. Of a mesh
  of cubes that comes anew only the cells count that differ: a wall with a
  hole shot into it is the same wall around the hole. For a point or spot
  light they are those that have a fiftieth of their light or more from what
  it lights. With each bounce follow the probes around whose light that
  changes by as much. So a hole in a wall bakes some dozens of probes in a few
  milliseconds, where the bricks around it hold 30,000 at a spacing of 1 m, and
  after any number of such changes the light is as a bake of everything leaves
  it, to within a few percent of a probe's. What changes the light of more than
  16,384 probes, its bounces included, or of any beside a sheltered place that
  has no light yet, bakes in whole bricks: a part's own and the ones around
  them, or those within a light's range and one more. The sun, the sky, an
  ambient or hemisphere light, or a texture the sky shows rebake every brick.
- A material or texture definition is a change of the parts drawing it; one
  nothing draws yet, such as a streamed chunk's new terrain palette variant,
  rebakes nothing. Neither does a sky whose light is off, or what
  changes more than 16 m from the bricks: the next bake sees it as it is by
  then. A part that glows reaches farther, to the cells its glow still
  lights by an irradiance of 0.01 or more (its emission's luminance times the
  area of its bounds' faces, over the square of the distance): a panel 3 by
  4 m at a luminance of 4 about 70 m, a core of 0.4 m at 2 no farther than
  any part. Of a voxel volume the open faces of its glowing cells count.
  Beyond that, a probe one of whose rays happens to meet it keeps
  that ray's light until it rebakes.
- Of a [vegetation field](vegetation-fields.md) the volume sees the copies whose
  longest side is 1.5 m or more, in layers that cast shadows. Grass, flowers and
  layers that draw cards or sprites alone shade nothing in it. A copy counts as long
  as its tile is there, at one level of detail whatever the camera's distance:
  the finest mesh of at most 100,000 triangles, or else the last mesh, whatever
  sprite or card comes after it. Its tint,
  fade, thinning and sway don't count. A tile that comes or goes rebakes the ground
  its copies reach, so give such a layer a reach beyond the volume's box. A mesh is
  read once for all its copies; each bake then looks through the copies there are,
  on its worker: about 4 ms for 2,500 and 90 ms for 50,000 on a Core i7-12700K.
- A flicker or a flash rebakes nothing. A point or spot light that only changes
  colour or brightness rebakes once a channel is more than 25 % of the brighter
  level from the one its bricks were baked at, so a flame flickering by up to
  about 14 % either way leaves the volume alone, while a lamp switched on or
  off, a lasting dim, a slow fade as it adds up, a move or a new range does
  rebake. Until then its bounced light stays at the baked level and its direct
  light follows it. A lamp that comes on or changes is taken in once it has
  kept its light for a quarter of a second, or gone on changing for two
  seconds; one that goes out leaves the volume at once. So a muzzle flash, and
  the glow that fades where a shot hits, light only directly. A part rebakes
  once it is a centimetre (or a hundredth of a turn) from where its bricks last
  saw it, or its mean colour, emission or mesh changes: a texture stepping
  through a flipbook, a body at rest and the viewmodel rebake nothing.
- What moves is left out. A part that comes, is placed elsewhere or is given
  another shape once is a change like any other. Changed again within half a
  second it moves: what sees it bakes once more, as if it had gone, and then not
  until it has stood for half a second, with it where it stands. So a door lets
  the light through as it starts to open and shuts it out half a second after
  it has closed, while shots, flying debris, cloth and a turning fan rebake
  nothing. An animated mesh and all that hangs on its joints have to stand for
  five seconds, as a figure that breathes never does, and a skinned one is out
  from the start: creatures that walk, fight and stand about in between rebake
  nothing either. A part at least 2 m wide, high and deep stays in, a skinned
  one too, because somebody can be inside of it: around a ship, a lift's cabin
  or a tent that moves the light rebakes every two seconds. A still
  ([held or unwatched](presentation-capture.md)) and an offline render take
  everything in where it is.
- The viewmodel takes the light of the place where its camera stands, all of it:
  a weapon that reaches into a wall is lit as the hand is, and each side by what
  it faces in the world.
- A day that passes rebakes as it adds up. The sun, the sky and an ambient or
  hemisphere light rebake every brick once their light on a surface may differ
  by more than 5 % from what the volume was baked from: the sun after it has
  turned 2.9 degrees or its colour or brightness has changed that much, the
  sky once its mean colour or the blend of its two panoramas has. One that
  jumps rebakes at once, and one that stopped within the 5 % is baked as it
  stands ten seconds later. Until then the bounced light stays as baked while
  the direct light follows.
- A change after a quiet quarter of a second bakes 50 ms later, with what else
  has changed by then: a breach shows as soon as its probes are done, from any
  distance. What came and left again in the meantime, as a shot in flight does,
  is no change. A scene that keeps changing bakes once it has been still for a
  quarter of a second, or every two seconds. A new volume's box bakes from the
  first frame on, as soon as the light of the sky is built, so ask for it
  together with the scene: of a world that comes over many frames it shows what
  there was, and follows as any scene that keeps changing does. The box's
  bricks and what just changed go first, then new ones, the nearest first
  (`boxUnlit` counts the box's that have had no light yet: at 0 the first light
  is there, while a wood or a town around may go on for a while), then those
  far off that the sun or sky, or something that keeps moving, changed. After a
  batch of new ones beyond the box the worker rests as long as it took, after
  one of the last four times as long, so a town that comes into reach fills in
  over some seconds. Moving the request's centre bakes only the bricks the box
  or the reach newly touches; the others keep their light. `engine.renderer`
  reports `gpu.indirectLight`: probes, probes filled from neighbours, triangles
  of the meshes it traced, the parts left out as they move (`moving`), bricks,
  those sheltered places keep, the most there can be and those refused, bricks
  pending, those of the box without light yet, the last look for sheltered
  places in milliseconds, the last brick's and the slowest brick's, the last
  bake's milliseconds, whole bricks and probes, the bakes so far, the last frame's
  upload bytes, and the volume's bytes on the GPU and beside it. A brick's bake
  grows with its probes (halving the spacing gives a brick eight times the
  probes), its rays' bounces and, more slowly, what its rays pass, and a
  brick's probes bake in parallel. The first bake of a whole volume costs its
  bricks together, next to which the trees of the world's meshes are little.
  Starting a bake while the sky's light is on reads its irradiance back from
  the device (144 bytes, a short wait on the render thread). When the sky
  changes just as a bake starts, that bake still sees the last sky, and the
  volume bakes again once the new one's light is built. It also bakes again
  when the light first takes in clouds or a backdrop, or loses them.
  A first bake starts over when what it reads changes before any of its light
  is there, for two seconds at most: a level that comes in several calls is
  then not lit by its first walls alone.
- How true the light is, against the [reference](#a-reference-to-judge-by) in a
  roofed hall of `valley_light` by day without its fill: at 2 m spacing two
  bounces give 0.6 to 1.0 of the true light on walls and 0.8 to 1.1 on floors,
  four about a quarter more on the walls. Where the lattice falls against the
  walls is part of that: two like rooms can differ by 1.2 to 1.4 times on a
  wall at 2 m and by 1.1 to 1.4 on a floor; at 1 m by up to 1.2 on a wall and
  1.1 on a floor, but by 1.5 at an edge in the light from outside. A room
  first baked from afar reads the ground before its door as open
  to the sky until something there changes: up to 5 % brighter than one baked
  from nearby.
- The light inside geometry is filled from the probes outside within three
  steps, the same in whatever order the bricks bake. A passage narrower than
  the spacing may hold no probe: the volume then lights its first three
  spacings or so as the room it leaves, and the rest not at all, so give such
  passages a smaller spacing. Bricks that bake together (up to 32,768 probes)
  bounce light between them, so a room is as bright walked into as it is
  started in, to within a few percent: from the second bounce on they read the
  bricks beside them that did not bake as those are after one bounce less.
- Walls thinner than the spacing keep the light beyond them out. Each
  probe's bake also casts a ray to the next probe along each axis, and where
  that meets a wall one back from there: so each edge of a cell knows where a
  wall crosses it. The shader moves its trilinear sample to its own side of the
  wall, by as much of the cell's face as such edges have where the sample lies.
  So eaves do not darken the wall under them, and the corner of a room keeps out
  what is beyond either of its walls. Shade narrower than the spacing is not in
  the volume: right under eaves a wall is about 1.7 times as bright as the
  reference has it, with probes 1 m apart. A sample reads only probes on its
  side of a closed wall, still reads through an opening such as a door, and
  changes smoothly from cell to cell: a closed room with 1 m walls under
  2 m probes stays dark in daylight, and away from walls the volume reads as
  plain trilinear sampling does. On a software
  adapter the one-read encoding (below) keeps no walls, so there a wall
  thinner than the spacing still lets about a fifth of the light beyond it
  through: keep the spacing at or under such walls' thickness if that
  matters on software rendering.
- It is one volume. A product moves it with the player in a large world by
  re-requesting it at a new centre; keep the spacing, bounces and ambient the
  same so the move keeps the bricks instead of starting over.
- Per lit fragment the shader adds three trilinear reads of one small 3D
  texture (RGBA16F, 46 bytes a probe with its cell's walls and the edges the
  bricks share), six for metals and under the sky's light, plus an unfiltered
  read of the brick's place and one of the cell's walls, all part of the
  `world` pass. The walls cost each probe three short rays in the bake, and one
  more for each that meets a wall. On a software adapter filtered reads are
  expensive, so there the Engine uploads a one-texel encoding instead, the
  ambient coefficient in colour and the vertical coefficient's luminance (sky
  above, torch-lit floor below; no horizontal direction), and the shader reads
  it once.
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
parts, splats, sprites, fog and the viewmodel keep the probe volume and the
sky's light: set a volume (`SetIndirectLight`) for them to take on bounced
colour. It is a port of Bevy's Solari without its ReSTIR.

- **Where it is refused** (a GPU without ray queries, or no DLSS), the world
  draws with whatever the product set besides: the probe volume, the ambient
  and hemisphere rows and the sky's light. A cave with none of them is black
  there, so set a probe volume (`SetIndirectLight`) or an ambient row as well.
- **Lights:** a path samples the light rows and the parts that glow, from each
  lobe of the surfaces it meets. It aims at what glows as
  [traced direct light](#ray-traced-direct-light) does. A ray that leaves the
  scene meets the sky's cube at its sharpest, and the ambient and hemisphere
  rows as radiance. A leaf does not stop the rows: a ray that hits a masked part
  still meets them if nothing solid stands beyond it, so they fill under a
  canopy and stay out of a cave, plants and all. Clouds shade the sun and moon
  for a path as they do for a surface.
- **World cache:** a hash grid of irradiance over the surfaces paths reach, so
  a path ends at its first wide bounce. A cell takes its light where paths end
  in it, each as often as the light it carries, and keeps the mean direction the
  light comes from for a hit's gloss. One direction blurs what a shiny thing
  throws, so a path walks on from the first metal smoother than roughness 0.3:
  the patch of light a steel box casts on a wall is within 3%. What a rougher
  metal or a polished floor throws stays wide and dim. `rayGi` in the statistics reports its live cells and the
  light sources; `gi-light-tiles`, `gi-world-cache` and `gi-paths` are its
  passes.
- **What rays meet:** the opaque parts that cast shadows, the
  [ray scene](performance.md#renderer-statistics)'s rest geometry and scatter
  copies within the sun's reach, and voxel volumes, with their materials' maps.
  Grass that casts no shadow stops no path. A hit reads its base texture at the
  mesh's uv, or its material's mean past 256 textures; a product shader's
  material reads as its mean. Every ray tests masks.
- **The sea:** a path that comes down on the [sea](ocean.md) mirrors from it or
  takes its colour: the foam, the water's own, and the bed or the hull under it
  through the water between. A map that each frame draws around the camera
  (`ocean-rays`) holds the waves, their slope and foam, in eight levels: the
  waves a level is too coarse for widen its glints instead. No ray finds sea in a dry
  volume, under land or where a coast gives the water to another. The bed is
  lit as the surface above it is, without caustics; foam is even, without its
  lace; light through a crest, the film of water a wave leaves on a beach and
  the sea met from below are left out. A shadow ray passes the surface.
- **Mirrors:** Ray Reconstruction reads what a path found, not the world's
  guides: a smooth surface's reflection has motion of its own, and a mirror
  (the smoothest surface the world pass draws) gives way in depth, motion and
  guides to the surface its chain of mirrors ends on, so a reflection stays
  sharp as it moves. A reflected scatter copy counts as standing still.
- **Noise is light too under Ray Reconstruction:** it shows light that comes as
  rare, very bright samples as more than their mean. A wall that few rays found
  its signs from came out a tenth too bright, and is right with a third of the
  noise. Judge what the paths sample by one frame's error, not its mean alone.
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
pond, cave and lamp views, but for direct light:

| What | Cost |
| --- | --- |
| Asking for ray queries at start | About 52 ms of device creation and 37 MiB |
| The ray scene | 34–39 ms for its first build, then 0.5–0.8 ms a frame |
| [Ray-traced shadows](#ray-traced-sun-shadows) | Moving frames 0.5–3.3 ms shorter than the cascades', still frames 3.5–7 ms longer, 1–4 ms more CPU to draw |
| [Ray-traced direct light](#ray-traced-direct-light) | At 1920×1080 on a Radeon 8060S, 2.5 ms for glowing panels alone, 5.9 ms in a cave with torches and 7.4 ms in a market of 77 lamps, whose world pass falls from 4.0 to 1.2 ms and whose 512 MiB of shadow maps go. Moving frames there take 9.5 ms against 6.1, still ones 8.8 against 4.0, as maps that have not moved cost nothing. With global illumination and Ray Reconstruction on an RTX 4090, a moving view of the market takes 6.0 ms against 6.3 with maps, a still one 5.7 against 5.5. In the [coastline](../fixtures/csharp-coastline/README.md) at 2560×1440 on an RTX 3080 its pass takes 7–22 ms, most in the woods |
| [Ray-traced reflections](#ray-traced-reflections) | At 1920×1080 on a Radeon 8060S, 0.8 ms in the world pass for a pond that fills the view, with 4× multisampling too, and 3.3 ms for wet paving under a market's 77 lamps, besides 0.1 ms for the ray scene. The [coastline](../fixtures/csharp-coastline/README.md)'s sea is dearer: where it fills much of the view at 2560×1440, 2.1–3.8 ms on an RTX 3080, of which 0.3–0.6 ms are the mist before what it mirrors, and 5.1–10.2 ms on a Radeon 8060S. With the sun by rays, not cascades, up to 1.6 and 3.4 ms more |
| [Ray-traced occlusion](#contact-darkening-ray-traced-ambient-occlusion) | 0.7–2.2 ms, against 0.1 ms screen-space and 0.2–0.3 ms distance field |
| Ray Reconstruction | 4 ms at 1080p quality, 6.8 ms at 1440p quality, 7.7 ms at 1080p DLAA, 13.5 ms at 1440p DLAA |
| [Global illumination](#indirect-light-ray-traced-global-illumination) | 9–15 ms over a TAAU frame at DLSS quality, most among foliage: Ray Reconstruction 6.8 ms, paths 2.4–7.5 ms, world cache 0.6–0.9 ms |

- **Rest geometry:** rays meet parts as they stand, swaying with the wind. A
  trunk that bows leans straight to where its top is, centimetres from where it
  is drawn. Rays that start on it start from where the scene has it, which takes
  one short ray more a pixel, and only while something that bows stands in a
  wind. Per-vertex flutter, morph targets and a product shader's `displace`
  stage are not seen.
- **Reach:** scatter copies stand in the ray scene only within the sun's shadow
  reach of the eye. Past it they neither shadow nor stop a ray.
- **The size of a scene:** to know what a hit looks like, rays read the
  scene's meshes from one copy of them, 48 bytes a vertex and 4 an index: all
  that light can meet for global illumination and the reference, the cut-out
  ones alone for shadows and occlusion. Cubes take no part of it: they are read
  from their faces. It takes up to three buffers of
  vertices and two of indices, each as large as the device binds and at most
  2 GiB: 130 million vertices and a billion indices on a desktop GPU. What does
  not fit still stops rays, uncut, in its material's mean colour, and lights
  nothing it is not met by. One warning says so, and `bareParts` in the
  [ray scene's report](performance.md#renderer-statistics) counts the parts. They
  come back once enough of the scene has gone.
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

## A reference to judge by

`rusty-scene-render --reference` renders a snapshot's view by independent
paths, many a pixel, and writes the light they gather. It is what the live
lighting is judged against: nothing is shared between pixels or frames,
filtered, clamped or cut short, so its mean nears one answer as samples gather.
It runs offline on any GPU with ray queries on Vulkan, without DLSS.

```sh
cargo run --release -p csharp-product-runtime --example lighting-scenes -- scenes
rusty-scene-render scenes/colour-room.rscene frame.png \
  --reference room.exr --reference-spp 16384 --reference-batches 32
rusty-scene-render scenes/colour-room.rscene frame.png --frames 240 --variance-frames 64 \
  --linear live.exr --compare-reference room.exr --region silver=250,840,340,240
```

- **What is compared:** linear light before the analytic fog, bloom, exposure
  and tone mapping, without the background. The live side has the volumetric
  fog in it and the reference has none: compare with
  `--choose volumetricFog=off`. Under Ray Reconstruction the live side is
  its result; with `--gi-without-denoiser` it is the raw frames.
- **How near it is:** the samples come in batches that share none, and their
  spread is each pixel's standard error (`error.*` in the file). The report's
  `convergence` halves its error for every four times the samples.
  `--reference-seed` gives samples of their own; the same seed on the same
  device gives the same file.
- **What is written:** an uncompressed OpenEXR file. `R`, `G`, `B` are the whole
  light, and `emission`, `lightRows`, `area` (emissive parts, the sky and the
  ambient rows, straight on a surface) and `indirect` its parts.
  `--reference-direct` stops at the first surface. A PNG beside it is for
  looking at only.
- **Panes:** a blended material that [reflects the scene](materials-and-shaders.md#screen-reflections)
  keeps its reflection from its alpha here too.
- **What the comparison says:** `meanFrame` is what stays when the measured
  frames are averaged (bias, and the root mean square error, which says
  nothing below `referenceError`), `singleFrame` and `worstFrame` what one
  frame shows, with the 16-pixel block farthest off, and `noise.flashes` the
  blocks that strayed most from their own mean. An error is given as light and
  relative to the reference's; the relative one is `null` where the reference
  is black, and `framesOfBlackReference` counts the frames `singleFrame` leaves
  out of its relative errors for that. `notNumbers` counts pixels that held
  none, which Ray Reconstruction turns to 0 unseen. `--region` names parts of
  the picture to report alone: an average over the whole hides small faults.
- **Which light is off:** `--lights-alone` leaves global illumination's light out
  of the live frames and compares them with the light rows and emission. Water and
  blended parts keep the sky's light they draw with, so only opaque surfaces
  compare that way.
- **A moving view:** with `--walk`, `--turn` or `--advance`, a `{frame}` in the
  reference's path is the frame's number. Render one reference for each
  measured frame, then compare with the same flags. `--still N` holds the view
  for N frames first: traced light takes a few hundred frames to settle after a
  start, which is an error of its own.

The scene stands still: camera, time, lights and geometry are the snapshot's,
and it waits for textures, acceleration structures and the sky's light before
it samples. The first surface is the world pass's own, maps, blending, cut-outs,
water and voxel volumes included. Beyond it a path meets the ray scene, as the
live rays do, so what that lacks or simplifies is an error neither picture
shows. The report counts it (`leftOut`, `afterTheFirstSurface`), and `absent`
and `covered` mark the pixels whose own surface the ray scene lacks or hides:

- Not in the reference at all: fog, particles, debris, sprites, splats,
  precipitation, the viewmodel, the backdrop, light coming through a leaf, and
  the sea for a camera under it. From above it is there as
  [paths meet it](#indirect-light-ray-traced-global-illumination), from a map
  four times as fine.
- Only seen directly: blended parts and water, and parts that cast no shadow.
  Light passes them, except directional sunlight, which is tinted by blended
  parts that set `ShadowTransmission`.
- Simpler to a later bounce: base colour from one texture level, one roughness,
  metalness and emission for a material, no normal maps (a voxel volume keeps
  all its maps), layers, decals or weather; a product's shader by its material
  alone.
- Met as it stands before its morph: heightfield ground drawn as triangles
  (`--heightfield-triangles`), nearing a coarser ring. Where it is drawn lower,
  its own unmorphed ground shades it.
- One surface where the world pass has many: a distant plant's card is lit at
  the mean of the normals it stands for, without their spread.
- The reference blocks every light by the geometry, whether or not the light
  asks for shadows.

`lighting-scenes` writes the scenes lighting is judged on: a cave of blocks lit
by torches, a room whose one light is a glowing panel, a pond that reflects
a tower standing outside the picture, and a night market of 77 casting lights
under glowing signs. The reference itself is checked against
cases with known answers in `render-wgpu/tests/ray_reference.rs`.

## Light that holds over distance

`cargo run --release -p render-wgpu --example valley_light -- MODE --out DIR`
measures whether a place keeps its brightness as the camera comes to it from
620 m off, and how soon it answers an edit: a valley under a ridge, a street
with lamps and a hall with a hatch in its roof, with eleven patches of floor
and wall read in linear light in every frame. `reference` measures the same patches
in the [reference](#a-reference-to-judge-by)'s light. `sweep` and `walk` film the way
in, `breach` opens and shuts the hatch, `cost` times seven phases, and its
flags set the shadows', the sky's and the probes' reach (its header lists
them).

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

### Many points at once, past shut doors

`Spatial.SampleLight(SpatialLightRequest)` asks the same of many points in one call,
in any spatial session, with voxels or without:

```csharp
SpatialLightPoint[] points = [new(guard.Position), new(floorSpot, Vector3.UnitY)];
SpatialBox[] shut = [new(Door, low, high, turn)];
ReadOnlyMemory<SpatialLightSample> lit =
    engine.Spatial.SampleLight(new(session, points, lights, shut, DirectionalDistance: 60));
```

Points lie in the session's frame, as unparented lights do. One without a normal counts
light from every side. The answer has one sample for each point, in their order, with
what the voxel call gives there: irradiance, luminance, and how many lights reached it or
were blocked. What counts as light and what blocks it is the same as well, except for
`Blockers`: boxes for this call alone, each turned about the vertical through its middle,
that shadowed lights do not shine through. Give it the leaves of shut doors that are not
in the session's collision. Pass none where they are. A point or a `DirectionalDistance`
that is not finite reads as dark, with a warning. Code that asks every step hands in
[memory of its own](csharp-product-style.md#asking-every-step-without-new-memory) for the
answer.

500 points with 8 lights took 0.9 ms in two rooms of voxel rock on a 16-thread machine
(release), 1.8 ms with 20 leaves within reach of every light, and 1.0 ms with 200 out of
their reach: a light with a range asks only the boxes within it.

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
