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
`ShadeSteps` draws them smooth. Leaving out `EdgeSharpness` and
`DetailErosion` draws the volumetric clouds' rims at the default softness
([below](#volumetric-clouds)); set them with
`new CloudsRequest(...) with { EdgeSharpness = 6, DetailErosion = .8f }`.

- `Coverage` (0 to 1, clamped) is how much of the sky is cloud. 0 clears the
  layer, draws no `clouds` pass and leaves the sky exactly as without it (the
  default). [Cloud regions](#cloud-regions) under it still take the layer's
  altitude, size, drift, kind and twilight.
- `Drift` is the layer's velocity over the ground (world x, z) in metres per
  second. Pass the [wind](weather.md#wind)'s direction to have clouds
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
[video options](renderer-settings.md#video-options)), the cloud layer is raymarched through a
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
