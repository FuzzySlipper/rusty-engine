# Oceans

`engine.Ocean` gives a scene an open sea: waves raised by wind and swell,
moving through one sea wherever anyone looks. `Show` draws it. The product says what the
weather is and what ground lies under the water. The Engine works out every
wave from that and answers questions about the water at any place.

```csharp
Ocean ocean = engine.Ocean.Create(
    new OceanCreateRequest(seed, depth: 60, engine.Ocean.PresetConditions(OceanPreset.OpenSwell), origin));
engine.Ocean.SetCoast(new OceanCoastRequest(ocean, corner, spacing, width, length, bed, shelter));
// Any update:
OceanSample here = engine.Ocean.Sample(ocean, swimmerPosition);
bool underwater = engine.Ocean.IsUnderwater(ocean, cameraPosition);
engine.Ocean.Show(ocean);
```

[`csharp/Rusty.Engine.Ocean.Example`](../csharp/Rusty.Engine.Ocean.Example) runs
headless: a cove with a swimmer, a camera and a storm, without a Dynamics
world, and a 30 m coaster that rides out a gale. [`fixtures/csharp-voyage`](../fixtures/csharp-voyage)
is that coaster to sail and to watch, out of a cove and into weather.

For rivers, floods and lakes that fill and drain, use a
[water field](water-fields.md). An ocean's water does not flow anywhere.

## What the sea is

An ocean is a sum of many thousand sine waves over deep water. Which waves
there are, and how high, follows from its conditions. Its seed gives each wave
its random part. An ocean with the seed, depth, conditions and sea time of
another has the same waves, so a save needs only those.

The definition is the crate `svc-ocean`, whose documentation states the
units, phase and spectrum. Gameplay and drawing both evaluate that
definition. Neither reads the other.

Distances are metres, times seconds. The waves are periodic: the longest
patch repeats after 4096 m and all of it after 16384 s, about 4.5 hours.

## Conditions

`OceanConditions` holds what raises the waves:

| Field | Meaning |
| --- | --- |
| `Level` | The mean surface above the ocean's anchor: a tide or a surge. |
| `Wind`, `Fetch` | The wind 10 m up, x and z, and how far it has blown over open water. They raise the wind sea. |
| `SwellHeight`, `SwellPeriod`, `SwellDirection` | A long swell from elsewhere, of exactly the significant height given. |
| `Chop` | How far waves carry their water sideways: 1 for real waves, 0 for rounded crests. |

`PresetConditions` returns `ShelteredBay`, `OpenSwell` or `RoughSea` to start
from; use `with` to change a value.

`SetConditions(ocean, conditions, seconds)` moves the sea to new conditions
over a time. Every wave keeps its place and timing, and only its height
changes, so a storm grows out of the sea that is there. The change begins
about half a second after it is asked for, past the instants the worker has
already evaluated ([cost](#cost)), so no step waits for the new waves. One of
0 seconds is at once, and its step does wait.

A change made during another one starts from the sea as it is at that moment.
One made before the last has begun waits until it has, and a sea that is in the
middle of four changes finishes the running one first; it then takes the last
one asked for. So conditions may be set at every step, and the sea follows
them a change or two behind.

## The coast

`SetCoast` gives an ocean a grid of ground heights and, optionally, shelter
from 0 (open) to 1 (behind complete shelter). Waves shrink as the water gets
shallow and behind shelter, long ones first. By default (`OceanCoastBeyond.OpenSea`),
past the grid's margin (one spacing beyond its outermost samples) the sea gives
way to an outer coast if one is set, or open water of the sea's depth.

Where a river or a lake has the surface — or over dry inland beyond drawn
world terrain, such as under a [backdrop](skies.md#the-backdrop) — give the
grid the sea's `Share` of the water: 1 at sea, 0 where there is no sea, and
between them where waters mingle. The sea's waves die out toward 0, so it meets
another water level, and it has no water and draws nothing at 0. A sample
reports its place's `Share`. From one grid point to the next the share changes
evenly, and between about 0.9 and 0.1 the surface breaks up into tongues and
specks. On a coarse grid that is a wide strip: with points 200 m apart, 160 m of
specks inland of the last point at sea. Where drawn ground doesn't cover it, put
the points closer together.

Low ground is the sea's only where the sea can get to it. Water spreads in
from the grid's edge over the lowest ground, so a marsh behind a bank stays
dry until the mean level rises over the lowest gap in the bank. The mean
level decides, not a passing wave.

For a continent or large world where `SetCoast` streams a local fine window
around the player, two options control the sea past that window's edge in both
gameplay (`Sample`, `CastRay`, floating) and drawing (surface, underwater and
traced rays):

- **`SetOuterCoast`** sets a second, coarse grid (for example covering a whole
  continent or horizon) using the same `OceanCoastRequest`. Inside the fine
  window the fine grid wins; across its one-cell margin it blends smoothly into
  the outer grid; beyond the fine window the outer grid governs depth, shelter,
  sills and `Share` (so distant bays and peninsulas remain accurate while
  inland `Share = 0` keeps open sea from drawing over distant inland terrain or
  backdrop valleys). Updating `SetCoast` leaves the outer grid resident on the
  GPU. Pass a width or length of 0 to clear it.
- **`OceanCoastRequest.Beyond = OceanCoastBeyond.ClampEdge`** clamps coordinates
  outside a coast grid to its nearest border sample instead of fading to open
  sea, extending an inland border (`Share = 0`) or seaward border (`Share = 1`)
  out to the horizon. This works on `SetCoast` alone for simple coastlines, or
  on `SetOuterCoast` to keep continental borders from reverting to open sea past
  the outer grid's far edge.

## Time

The sea runs on the world's presentation time, the time a frame is drawn at.
It pauses with a [gameplay hold](csharp-lifecycle.md#gameplay-time) and slows
with slow motion. `StartSeconds` sets the sea time an ocean starts at.

A call's samples are at the time the call commits. `Ahead` asks for a later
or an earlier moment.

## Samples and rays

`Sample` takes scene points and returns the water there:

- `Surface`, `Bed` and `Depth`, and whether the place is `Wet` and the point
  `Submerged`. Crests lean: the surface over a place is water that came from
  beside it, and the sample finds it. `Residual` says how far off that was.
- `Normal`, and the water's `Velocity` at the point. Deep water moves less
  than the surface.
- `Compression`: 1 at rest, near 0 in a breaking crest. Below 0 the surface
  folds over itself, and the sample is one of the sheets of water there.

`CastRay` finds where a line first meets the surface, from above or below.

A swimmer takes its water from a sample
(`sample.Swimming(position, ...)` is the step's movement request, and
`sample.Velocity` its external velocity), and a camera asks `IsUnderwater`.

An ocean never decides over other water. Where a sea, a river and a lake
meet, the coast's `Share` says whose the surface is, and the product's own
water owner asks each for its samples.

## Floating bodies

An ocean is water for a [Dynamics world](rope-physics.md#floating-bodies): name
it in `Dynamics.SetWater`, and whatever is loose rides it, rafts and barrels by
their shapes and ships by their [hulls](rope-physics.md#hulls).

```csharp
engine.Dynamics.SetWater(new DynamicsWaterRequest(world, ocean));
```

## Dry spaces

`SetDryVolumes(objectId, volumes)` keeps the sea out of the inside of a ship.
Each `OceanDryVolume` is a box in the space of the published appearance object
that draws the hull, and may narrow toward its ends and its floor to lie inside
the planking. It moves with that object, and is nowhere while the object is not
published. Without an object it stands in the scene, as a dry dock does.

The sea is not drawn there, and a camera inside sees air even below the waves.
A sample inside is `Dry` and neither `Wet` nor `Submerged`, whatever the waves
do outside; its other values are the sea's beside the hull. A ray passes
through. A view draws the eight dry volumes nearest its camera.

A dry volume is not what floats the ship. `HullForm` makes both from one shape.

## World origin

With a `Session`, the anchor is the world point `Anchor` resolved into that
spatial session's frame, again after every world-origin rebase. A rebase does
not move the waves over the ground.

## Cost

A worker evaluates the sea at instants 0.125 s apart, a quarter of a second
ahead of the calls that read them, and a sample interpolates between them. A
call that needs an instant that is not ready evaluates it itself, so a sample
never depends on how busy the worker was. `Read` returns the counts:
`Keyframes` and `KeyframeMicroseconds` are the worker's instants and the last
one's cost, `WaitedKeyframes` and `WaitedMicroseconds` what calls had to wait
for (creating an ocean, changing its conditions at once and jumping in time
each do once), and `ResidentBytes` the memory.

Samples and rays need neither a renderer nor a Dynamics world.

On one CCX of a Ryzen 7 3700X, in a rough sea:

| What | Costs |
| --- | --- |
| an instant, on the worker, 8 a second | 1.1 ms each |
| the waves of a change of conditions, on the worker | 12 ms, up to 80 ms in the middle of others |
| 1000 samples | 2.2 ms |
| 100 rays of 500 m | 6.8 ms |
| an update that steps 1, 4 or 16 hulls of 64 cells | 0.1, 0.35, 1.25 ms |
| the same for 1 or 16, with a tether or limited joint in the world | 0.2, 2.5 ms |
| memory | 9 MB an ocean |

The renderer makes its own waves of a change once more, on a thread, while it
draws the sea from before the change. A browser has no thread to spare for
either, so there both are made in the frame that needs them.

A tether or a limited joint has its whole world step four times as finely
([rope physics](rope-physics.md)). The sea is still read once a step, and the
rest of a hull's work is done at every substep.

## On the screen

`Show(ocean, look)` draws an ocean, from the horizon to under its surface. A
scene shows one ocean at a time: showing another replaces it, `Hide` takes it
away, and calling `Show` again changes its look. A product shows an ocean
once. The renderer works out the same waves gameplay samples, at the time each
frame is drawn, so nothing is sent for a frame. A renderer that starts later
draws the same sea, foam included, also while a change is yet to begin.

`OceanLook` is the water's colours, per channel and linear:

| Field | Meaning |
| --- | --- |
| `WaterColor` | The share of daylight deep water sends back up: the sea's colour from above. |
| `Absorption` | How much light each metre of water takes. It tints the bed and what lies in the water by depth. |
| `CrestColor` | The light that comes through a crest with the sun behind it. |
| `FoamColor` | The share of light foam sends back. |
| `Foam` | How readily crests break: 0 never, 1 as a real sea does, more for a whiter one. |

`PresetLook` returns `Temperate`, `Tropical` or `Silty` water to start from.

- **Light.** The sea takes the scene's directional and sky light with its
  shadows, and reflects the sky. With
  [screen reflections](renderer-settings.md) on, it reflects what stands on it
  too, and with [ray-traced ones](lighting.md#ray-traced-reflections) what the
  view does not show. Those rays, and
  [global illumination](lighting.md#indirect-light-ray-traced-global-illumination)'s,
  meet the sea too: it lights a cliff or a ship's side, and stands in a mirror.
- **Foam** forms where waves crush the surface, drifts with the wind and
  fades over about twelve seconds. A held world holds it. After a jump in time
  the renderer runs the last twelve seconds again, so the foam is what it
  would have been.
- **Shores.** With a coast, waves calm in the drawing exactly as they do in
  samples, shallows show their bed, and swell breaks where the water is about
  as deep as it is high. Give the coast the ground the scene draws. Where the
  two differ, water stands off the visible shore.
- **Under the surface** the water takes over from the scene's distance and
  volumetric fog. A camera half under sees both, split where the wave stands
  on its lens.
- **What lives in it** shows through from above: solid parts, and blended
  materials, sprites, particles and splats too, each bent, lit and tinted by
  the water over it. What stands half out of the water shows on both sides of
  the waterline. From inside the water each takes the haze of its own
  distance, before open water too. Where blended things overlap in a pixel,
  the water's own colour before them is that of one distance, the mean of
  theirs, and from above so is what it takes of their light.

Other [water materials](materials-and-shaders.md#water) that lie under the sea
do not show through it.

## What drawing costs

`gpu.passes` times `ocean-waves` (the wave maps, once a frame however many views
there are), `ocean-surface`, `ocean-submerged` while something blended may lie
in the water, `ocean-under` while the camera is in or near the water,
`ocean-rays` while traced reflections or global illumination draw, and
`ocean-mirror`, the sea's own [traced reflections](lighting.md#ray-traced-reflections),
while those do.
`ocean-submerged` draws those things a second time, so it costs what they cost,
and holds 13 bytes a pixel once there is something to draw. `ocean-under` works
out the shafts of sunlight at half the view's size each way, and holds 4 bytes a
pixel for them. `ocean-rays` draws the map rays meet the sea by, and holds 8 MiB.
Splats are drawn once and only laid over the view twice.
`gpu.ocean` reports the maps' size, the patches drawn and the bytes held. The
first frame after a start or a jump costs several milliseconds more (30 on a GTX
1050), for its foam; `ocean-waves` leaves that frame out.

The renderer needs compute shaders for its waves. Without them it draws no sea
and says so, whether or not one is shown, as `OceanRefusal` in the
[settings readout](renderer-settings.md) (`ocean` in the live-debug one) and in
`gpu.ocean.refused`; samples go on. A software adapter draws coarser maps, which leave out some of the shorter
waves. No renderer setting changes the waves a boat floats on.

The example `cargo run --release -p render-wgpu --example ocean -- --shot deck`
sails over a sea without a product and renders stills or a video; its header
lists the views. `--shot bayreef --sea bay` looks down on fish, weed and
bubbles.
