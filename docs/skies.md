# Skies

What a scene shows above and behind its world, and the light it gives. Every
colour here is linear; decode an sRGB colour with `Color.FromSrgb`
([colours](csharp-lifecycle.md#colours)).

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
- An ambient light's [sky layer](lighting.md#dark-caves-an-ambient-lights-sky), occlusion
  maps and screen-space ambient occlusion shade the sky's light as they shade
  ambient light, so a cave stays dark.
- `Intensity` (0 or more) scales the background's radiance: panorama colours
  are read as linear light, so at 1 a white surface under a white sky is
  white. A new intensity under a sky that stays shows in the next frame. One
  set in the same update as a new sky waits for that sky's light: until it is
  built, the last sky's light holds at its own intensity.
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

## Blend authored time-of-day skies

Open two ordinary retained 2:1 sRGB, clamp-wrapped panoramas once, then call:

```csharp
engine.CameraView.SetSkyBackgroundBlend(new(dayTexture, nightTexture, amount));
```

`amount` must be finite and in [0,1]. The product maps its own clock to this
value and chooses authored keyframes, horizon tint and stars in the
panoramas. A sun painted into a panorama stays where it was painted; the
[atmosphere](renderer-settings.md#exposure-tone-mapping-and-fog)'s sun disc follows the directional light instead, so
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
atlas's and an [image effect](renderer-settings.md#image-effects)'s textures release the same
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
  [atmosphere](renderer-settings.md#exposure-tone-mapping-and-fog)'s `SkySunDirection`, or the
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
- With [bloom](renderer-settings.md#exposure-tone-mapping-and-fog) on, a radiance above bloom's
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
`ShadeSteps` draws them smooth. `EdgeSharpness`, `DetailErosion`, `Wisps` and
`Session` are set with
`new CloudsRequest(...) with { DetailErosion = .8f, Wisps = .4f }`.

- `Coverage` (0 to 1, clamped) is how much of the sky is cloud. 0 clears the
  layer, draws no `clouds` pass and leaves the sky exactly as without it (the
  default). [Cloud regions](#cloud-regions) under it still take the layer's
  altitude, size, drift, kind and twilight.
- `Drift` is the layer's velocity over the ground (world x, z) in metres per
  second. Pass the [wind](weather.md#wind)'s direction to have clouds
  follow it. Setting another drift turns the clouds from where they are.
  Clouds move with presentation time, so they hold while the
  simulation is paused.
- `Altitude` and `Scale` (above 0) are the layer's height
  and the size of one cloud, in metres. `Altitude` is above the world's
  zero, not above the camera. The view ray meets a plane at that height, so
  clouds look larger overhead and shrink toward the horizon, where they
  fade into the panorama, or into the clear colour of `SetBackgroundColor`.
  A camera at or above the altitude sees no flat layer overhead.
- With a `Session` the clouds and `Altitude` stay where they are in the world
  when that spatial session's origin moves. Without one they are the scene's.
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
  ([above](#blend-authored-time-of-day-skies)) warms them at dusk and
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
    Coverage: .95f, Darkness: .6f, Drift: new(6, 2), Kind: CloudKind.Cumulonimbus, Thickness: 9000)
    { Rain = .8f });
engine.CameraView.RemoveCloudRegion(new(1));
```

- Within two thirds of its `Radius` (metres) of `Center` (world x, z) the sky
  holds at least the region's `Coverage`; past that it fades to the layer's
  own. It drifts at `Drift` metres per second from where it was placed. Placing
  it again with the same `Center` leaves it where it has drifted to, so its
  rain, glow, size and even its `Drift` can change on the way; another
  `Center` moves it there, and to start one over from the same place, remove
  it first. A `Session` keeps it in place in
  the world when that session's origin moves. `Darkness` (0 to 1, clamped) darkens its clouds'
  undersides and lets even less sun through them.
- The flat layer, the volumetric clouds and the shade on the ground all read
  it, so a storm overhead shades the ground under it. A region needs no layer
  coverage: it draws under the layer at coverage 0, lit as the layer would
  be (its twilight included), and with no layer set, under a default one
  1500 m up with 600 m clouds. The 32 lowest ids
  draw, and more are kept and warned of; they are retained camera-view state.
- Its volumetric clouds take its own `Kind` and `Thickness` (metres from the
  layer's altitude; 0 for the layer's), blending into the layer's over its
  outer third.
- A `Cumulonimbus` region is **one storm** to the volumetric clouds: a shelf,
  towers heaped out of it and, from about 5 km tall, an anvil that spreads
  down the wind, the wider the taller the storm. Its shape comes from its `Id` and it keeps it while it is placed,
  so the storm on the horizon is the storm that arrives overhead, from any
  side. Build a front from several, and let one grow by its `Thickness` and
  `Radius` together: it stays the same storm, and its anvil spreads as it
  rises. One whose radius over its height changes by more than 1.8 times
  becomes another storm.
- `Rain` (0 to 1) hangs rain or snow from the region's volumetric clouds down
  to the ground, seen from far off and dimming the land behind it. What falls
  about the camera is still the product's
  [precipitation](weather.md#precipitation), so start it as the region
  arrives.
- `Glow` (linear) is light a `Cumulonimbus` region holds within itself, as a
  storm that glows of its own accord. It lights the cloud about the storm too.
  Lightning is better a [light of its own](#lights-within-the-clouds), which
  has a place in the storm.

### Lights within the clouds

A cloud light lights the clouds from within about a place, for as long as it is
set: lightning in a storm on the horizon, for a few frames.

```csharp
engine.CameraView.SetCloudLight(new(Id: 1, Center: new(-12_000, 800), Reach: 4000,
    Color: new Vector3(1.3f, 1.5f, 2f) * flicker));
engine.CameraView.RemoveCloudLight(new(1));   // or a black Color
```

- **It lights whatever cloud is there**: the layer's, a region's, or that of
  the [weather a game's fronts bring](weather-fronts.md#what-it-draws). The
  rain under it takes half as much. The land and what stands on it are lit by
  the game's own [lights](lighting.md), so a strike near by wants one of those too.
- `Center` is over the ground (world x, z). `Height` is metres above the
  world's zero, and 0, the default, is the middle of the cloud there. A
  `Session` keeps it in place in the world when that session's origin moves.
- `Reach` (metres) is how far from it a tenth of its light is left. A light in
  the middle of a storm 6 km thick is seen from outside only if it reaches the
  storm's face, so take 3000 to 6000 for a flash that shows from afar, or put it
  nearer the side the camera is on.
- `Color` is linear. 1 lights a cloud about as a high sun does, and more runs
  out softly into white. By day a flash needs several times what it does at
  night.
- The 8 lit ones with the lowest ids draw. More are kept and warned of
  (`CSHARP_CLOUD_LIGHT_LIMIT`), and a black one counts for none.
- **It is there for the frames it is set and no longer.** None of the clouds'
  maps, light or shade is made again for it, and what the clouds gather over
  frames never holds it. A temporal stage starts the lit cloud anew each time a
  light changes; only the outline of a hill before it, one pixel wide, takes some
  frames to settle again. A cloud light leaves the
  [sky's light](#the-skys-light) alone, which is made over frames too: set a
  light of the game's own where the flash should light the world.
- **The flat layer** (`VolumetricClouds` `Off`, or a software adapter) is lit
  too, at the layer's altitude. It fades toward the horizon as the layer does,
  so a storm 15 km off shows little of it.
- **What it costs.** Nothing while none is lit. With storms across the horizon
  at 1920×1080 one adds 0.09 ms to `clouds` and `clouds-before` together on an
  RTX 3080, at `Low` as at `High`, and eight add 0.17 and 0.24 ms; on a
  Radeon 8060S one adds 0.14 and 0.22 ms, eight 0.19 and 0.32 ms.
  From its first light on a view holds 8 MB more graphics memory, 12 MB under a
  temporal stage.

### Volumetric clouds

With the renderer's `VolumetricClouds` setting `Low` or `High`
(`RustyEngineProductVolumetricClouds`, `RendererSettings`, the player's
[video options](renderer-settings.md#video-options)), the sky has depth: the
layer and its regions stand in the world from the layer's altitude up, sink
behind the horizon with the curve of the ground, and hide behind hills or
drift before them as they lie. `Off` draws the flat layer, and so does a
software adapter, which refuses them (`SoftwareAdapter`).

- **What stands where.** One weather map about the camera holds how much
  cloud stands at each place, of what kind and how high: 96 km across in
  cells of 375 m, and 410 km across in coarser ones. It is made each frame
  from the layer and the regions, or from the
  [weather a game's fronts bring](weather-fronts.md) where the scene shows it. The layer's clouds are cut from noise about
  `Scale` across, by their `Kind`: `Stratus` an even sheet with a soft
  underside, `Cumulus` (the default) flat-bottomed heaps, `Cumulonimbus` tall
  towers. Each cumulonimbus region has a volume of its own.
- **`Thickness`** is how tall the layer's clouds grow (0: six tenths of the
  altitude). A small one with a `Scale` near it gives fair-weather heaps; two
  or three kilometres give towering ones.
- **`EdgeSharpness`** (0 for the default, 3) is how steeply a cloud's density
  rises from its rim: higher draws crisper rims, 1 and below soft ones.
- **`DetailErosion`** (0 for the default, 0.55; about 1 strong) wears the
  rims into finer billows, the dense cores keeping their shape. Only the view
  takes it: the light and the shade keep the broader shape. Pass a small
  value such as 0.01 for nearly smooth clouds.
- **`Wisps`** (0 to 1) is how much of the sky high streaks of ice cover,
  9.5 km up. They hold a sunset long after the lower deck has lost it.
- **The light.** Each point is lit by the sun and the moons through the cloud
  between, by the sky above through the cloud over it, and by the ground
  below. How much cloud lies toward each is kept in a volume about the camera
  that every view shares. It is made a share a frame over 16 frames and
  crossed into over the next 16, so a turning sun never steps, and a sun or a
  weather that changes at once is followed in about half a second. The first
  frame and a jump of the camera make it whole.
- **The shade on the ground** is taken from the same clouds toward the same
  lights, on a map out to 64 km, so a cloud and its shadow agree. The world,
  the water and the volumetric fog read it.
- **Before the world.** Clouds and rain nearer than the land behind them
  cover it, so a camera on a mountain looks down on a deck and a shower
  crosses a valley. A part drawn translucent stands before them.
- **Filtering.** The clouds are marched at half the view's resolution each
  way and gathered over frames: each pixel is joined with its cloud as the
  previous frame saw it, carried by the camera's move and the clouds' drift
  and held to what its neighbours show now. A view seen for the first time, a
  new size, or a camera that jumps more than 50 m starts afresh. `Low` takes
  up to 72 steps a ray and `High` 144, and both skip clear air. The shapes,
  openings and shadows are the same in both; `Low` is softer in the fine
  detail and far off.
- **What it costs.** `clouds` is the march and what gathers it, `cloudscape`
  the maps, light and shade, which no view owns, and `clouds-before` what
  stands before the world. The first two follow the view's resolution and how
  much cloud it holds, not how many regions there are; a region past the
  map's reach costs nothing. The volumes and maps take about 95 MB of
  graphics memory while the setting is on and any cloud is set, 57 MB of it
  the storms' volumes, and each view about 15 MB more at 1920×1080.
- The sky's light and reflections see them as drawn
  ([the sky's light](#the-skys-light)).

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
