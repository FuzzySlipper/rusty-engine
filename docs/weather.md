# Weather and wind

Rain and snow, what they leave on surfaces, volumetric fog and the wind. A game
whose weather comes and goes over a land lets
[its fronts](weather-fronts.md) say how wet each place is and what falls there.
Every colour here is linear; decode an sRGB colour with `Color.FromSrgb`
([colours](csharp-lifecycle.md#colours)).

What wind and rain do to fire, smoke and rooms is in
[a world that reacts](reacting-worlds.md).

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
  clouds' [`PixelMetres`](skies.md#clouds) does. A block has no soft edge: its alpha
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
  draws in its own pass over the finished picture, timed as `precipitation`:
  it takes the tone mapping and the fog as the world does. Drops brighter than
  [bloom](renderer-settings.md)'s threshold glow. Auto exposure does not count
  them.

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
  layer ([the sky's occlusion](skies.md#the-skys-light)), what it shades (the ground
  under a roof, a cave) stays dry. Without such a light every surface counts
  as open.
- `Puddles` (0 to 1, clamped) gathers standing water in patches about 2.5 m
  across on flat ground, as much as the surface is wet: darker still, nearly
  smooth and flat.
- Far off, where a pixel takes in whole puddles, they go over into an even
  sheen, and wet ground shines less (roughness 0.5), as ground that slopes every way
  within a pixel does.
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
  sky layer ([dark caves](lighting.md#dark-caves-an-ambient-lights-sky)), the ground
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
- It can be [soft ground](ground-marks.md): it then has a depth on heightfields,
  and feet, wheels and bodies leave their marks in it.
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

## Volumetric fog

Fog that light passes through: shafts where the sun reaches past a wall or a
tree, a torch's glow in a misty cave, a valley bank, a wall of dust. It draws
while the renderer's `VolumetricFog` setting is `Low` or `High`
(`RustyEngineProductVolumetricFog`, `RendererSettings`, or the player's
[video options](renderer-settings.md#video-options)). Within the medium's reach (`Distance`)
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
  reaches; `Ambient` how much ambient, sky and indirect light it scatters.
- **Fog volumes.** `SetFogVolume` places or replaces a box or ellipsoid by
  `Id` (the 64 lowest ids draw): `Density` at its heart, fading to nothing over `Edge` (0
  to 1, clamped) of its half extent; `Emission` light it gives off per unit of
  density (a glowing storm, an arcane haze); 3D noise cells `NoiseScale`
  metres across thin it by `NoiseStrength` as they drift at `NoiseVelocity`.
  Positions are in the renderer's world space, as an indirect light volume's.
  `RemoveFogVolume` takes one away.
- **The light.** Every light of the view lights it through its shadows
  (sun cascades, point and spot shadows), the sun and moon through the cloud
  layer, plus the ambient and hemisphere lights and the sky's light, or in their
  place an [indirect light volume](lighting.md#indirect-light-the-probe-volume)
  where one covers it, so mist in a cave takes on what its walls send back. Light
  shafts come from the shadows: fog in a wall's shadow stays dark.
- **How it draws.** A froxel grid over each world view (`Low` 96×54×48 cells,
  `High` 160×90×64, spaced quadratically in distance out to `Distance`) is
  lit and integrated front to back in two compute dispatches, timed as
  `volumetric-fog`, once the solid surfaces are drawn. A full-screen pass
  then dims each solid surface by the fog in front of it and adds the light
  the fog scatters, and the background is seen through the grid's whole
  depth. A surface reads the grid a cell nearer than itself, so fog behind it
  does not leak through. Bloom, auto exposure and sun shafts read the picture
  with its fog. What water, the sea and glossy materials mirror stands behind
  fog too ([reflections](lighting.md#ray-traced-reflections)).
- **What light goes through.** Particles, flames, blended sprites and parts
  rigs, splats, glass and other blended materials, water, blended voxels, powder
  smoke, rain and snow draw over the fogged picture, and each takes only the fog
  between it and the eye, whatever is behind it (a solid or cut-out sprite or rig
  is a solid surface): a flame a metre off in a smoky room
  is as bright as a metre of smoke leaves it. Glow that adds to the picture is
  only dimmed. Each fragment reads the grid once at its own distance. The fog
  *behind* a flame is in the picture it draws over, but the grid holds no
  light from the flame itself: give a flame a lamp to light its smoke.
  A billboard label in the world (`DepthTested` or `Occluded`) stands in the
  fog at its anchor's distance, and what the fog hides of it shows the fog's
  light, exposed and tone mapped as the picture is. A label meant to be read
  through smoke is `AlwaysOnTop`, which takes none; nor does one that its
  layout holds at the view's edge for an anchor outside it. The overlay's
  lines and ghost plates take no fog either.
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
  cost more, and `High` more than `Low`. Laying it over the picture follows
  the resolution, and at edges under multisampling each depth is fogged apart.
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
    Push: .8f, Clear: .7f, Outward: 0));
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
- **A stirrer** (`SetFogStirrer`, by `Id`; the 32 lowest stir) is a sphere of
  `Radius` metres at `Position` moving at `Velocity`, which the product gives;
  it acts on every region it overlaps. `Push` (0 to 1) drags the flow toward
  the flow round a moving sphere out to three radii: forward ahead of it and
  behind it, backward at its sides, so the mist parts ahead and swirls in
  behind. `Clear` (0 to 1) empties the mist inside it. Inside it the flow is
  the current, so the hole it clears stays where it was made, a wake trailing
  it that fills back in as it settles. A still stirrer that clears is a clear
  pocket. `Outward` blows what is near away from its middle, at so many metres
  per second: a blast is a stirrer as wide as it, set for a tenth of a second.
  Stirrers move [particles](csharp-lifecycle.md#particle-bursts) that have
  drag and part [powder smoke](powder-smoke.md) too. A product moves its
  stirrers each step its bodies move; an unchanged one is not sent again.
- **The noise follows the flow.** Where a region's flow strays from its
  current (in a wake, around a body), its noise is carried along with it, so
  a passing body bends and swirls the detail already there, not only the
  density.
- **A field** (`SetFogField`, by its region's `Id`) gives every cell a flow and
  a density of its own to rest at, in place of the current and 1: a product's
  own smoke, gas or mist, as many cells as `FogRegionRequest.Cells` counts, x
  fastest, then y, then z. Set it again as it changes, a few times a second:
  the region goes over to each new one within `EaseSeconds` and is not placed
  anew. The region's flow carries only what strays from the field, whose own
  movement the product has in it already; stirrers part, drag and clear its
  mist, and that settles back to it. The noise goes with the field's flow. A
  field with another number of cells than its region is warned of and not
  drawn. `RemoveFogField` lets the mist settle back to an even one.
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
  16 bytes each, twice (the step reads a copy); the scene's limit is 8 MiB,
  and as much again once a region has a field.
- **Snapshots and new renderers.** The cells are the renderer's, not part of
  the committed scene, so they cross with it: `engine.renderer.snapshot`
  writes them as the live renderer evolved them (`fog-field.bin`), and
  `rusty-scene-render` starts the snapshot's regions from them, so it draws
  the same wakes; a renderer that replaces another (a rebaseline) starts
  from the old one's. A region at another place or with other cells than
  the carried ones starts at rest. Fields are part of the scene.
- **Cost.** The step costs per cell and stirrer and does not follow the
  froxel grid or the output size; the light pass reads a region's cells
  only in the froxels inside its box, which then cost about as a box fog
  volume's do, plus a second noise sample where the flow strays from the
  current. A sump-sized region with a few stirrers adds a few thousandths of
  a millisecond on a desktop GPU at either quality. A field is copied in the
  call and uploaded once, 16 bytes a cell, in the next frame. On a Core
  i7-12700K 21,504 cells take 0.1 ms of each, and the most a region holds,
  131,072, take 0.7 ms.
- It draws with the volumetric fog, at its quality, and is refused with it
  (a software adapter, a device without compute shaders). `fixtures/csharp-fog-stir`
  shows a body crossing a sump under a sweeping lantern.

## Wind

`engine.CameraView.SetWind(new(Direction: new Vector2(1, 0.3f), Strength:
1.5f, Gust: 0.6f))` blows a wind over the scene: materials with a wind bend or
flutter ([the standard shader](materials-and-shaders.md#the-standard-shader)) and sprites with a wind
bend sway in it, and product shaders read it in a displace stage ([product shaders](materials-and-shaders.md#product-shaders)).
`Direction` is over the ground (world x, z; any length); `Strength` (0 or
more; 1 is 3 metres per second, which particles drift with) scales every
material's bend and flutter, and 0 stills the scene (the default, and
`SetWind` with strength 0); `Gust` (0 to 1, clamped) is the share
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
