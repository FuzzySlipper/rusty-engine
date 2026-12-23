# Oceans

`engine.Ocean` gives a scene an open sea: waves raised by wind and swell,
moving through one sea wherever anyone looks. The product says what the
weather is and what ground lies under the water. The Engine works out every
wave from that and answers questions about the water at any place.

```csharp
Ocean ocean = engine.Ocean.Create(
    new OceanCreateRequest(seed, depth: 60, engine.Ocean.PresetConditions(OceanPreset.OpenSwell), origin));
engine.Ocean.SetCoast(new OceanCoastRequest(ocean, corner, spacing, width, length, bed, shelter));
// Any update:
OceanSample here = engine.Ocean.Sample(ocean, swimmerPosition);
bool underwater = engine.Ocean.IsUnderwater(ocean, cameraPosition);
```

[`csharp/Rusty.Engine.Ocean.Example`](../csharp/Rusty.Engine.Ocean.Example/Shore.cs)
is a cove with a swimmer, a camera and a storm, run headless.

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
changes, so a storm grows out of the sea that is there. A change made during
another one starts from the sea as it is at that moment.

## The coast

`SetCoast` gives an ocean a grid of ground heights and, optionally, shelter
from 0 (open) to 1 (behind complete shelter). Waves shrink as the water gets
shallow and behind shelter, long ones first. Past the grid the sea is open.

Low ground is the sea's only where the sea can get to it. Water spreads in
from the grid's edge over the lowest ground, so a marsh behind a bank stays
dry until the mean level rises over the lowest gap in the bank. The mean
level decides, not a passing wave.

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
meet, the product's own water owner asks each and chooses.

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
for (creating an ocean, changing its conditions and jumping in time each do
once), and `ResidentBytes` the memory.

Nothing here needs a renderer or a Dynamics world.
