# Smoke and heat

`engine.Smoke` runs smoke and heat through a [voxel place](voxel-places.md).
Smoke rises, fills a room from its ceiling down, goes out by doors, windows and
shot holes and up chimneys, and heat goes into walls and comes out of their
other side. The product says what burns and what its materials do with heat,
and reads smoke, warmth and draught. What those do to anyone (choking, burns,
who sees whom) is the product's. What catches fire next is
[`engine.Fire`](fire.md)'s, which puts its heat and smoke in here by itself; a
source set here burns as it is told and spreads nothing. A
[blast](blast.md) drives the smoke ahead of it and adds its dust. The smoke of guns
in the open air, where there is no place, is
[`engine.PowderSmoke`](powder-smoke.md)'s.

```csharp
engine.Smoke.SetMaterials(new SmokeMaterialsRequest(house, new[]
{
    new SmokeMaterial(WoodSlot, Conductivity: .15f, HeatCapacity: 800_000),
}));
engine.Smoke.SetSource(house, new SmokeSource(FireId, hearth, new(.4f, .3f, .4f),
    Watts: 120_000, Smoke: .2f, Radiant: .3f));

SmokeSample air = engine.Smoke.Sample(house, eyes);      // smoke, warmth, draught
SmokeRoom room = engine.Smoke.ReadRoom(new(house, low, high));
SmokeLine line = engine.Smoke.ReadAlong(new(house, eyes, target)); // line.Seen
```

The first call for a place starts its smoke. Time is the simulation's admitted
time, run on the places' worker, so it stops with the game; a call reads what
the worker last finished.

## What goes in

- **Sources** (`SetSources`, by id): a fire, a heater, a leak, a cold store
  with less than nothing for watts. One gives until it is changed or taken
  away. `Radiant` is the share of its heat that shines on the solid it sees
  and leaves the air alone.
- **Shafts** (`SetShafts`, by id): a chimney, a duct or a fan leading from one
  point to another however solid what is between is. Warm air draws itself up
  one. An end past the place's edge leads outside.
- **Puffs** (`Puff`): grams and joules put into a box at once.
- **Materials** (`SetMaterials`, by slot): how well a material passes heat and
  how much it holds. Slots never set are stone.
- **`SetPolicy`**: the seconds in which half the smoke settles, 1200 unless set.

Doors, holes and built walls are the [place's](voxel-places.md#edits-doors-and-what-lets-things-through),
and take effect as it is read again. Air pressed out of where something was set
down takes its smoke with it.

As a scale: a wood fire gives 0.1 to 0.2 g of smoke for each 100 kJ and burning
foam up to 1 g; a chair or a sofa burns at 1 to 4 MW at its height. In a tenth
of a gram in a cubic metre a wall is seen 3 m off and a lamp 9 m; in a gram,
nothing is.

## What comes out

`Sample` reads points, `ReadRoom` the air in a box, `ReadAlong` the smoke
between two points and the share of light that gets through it, and `ReadCells`
all the place's cells. Warmth is in kelvin over the outside, whose own
temperature is the product's to add. A room's `Flow` is the draught of all its
air taken together: air that goes in at one side and out at the other shows in
it, air that only goes round cancels out. `Fastest` is the draught where it is
strongest.

`Read` is the account: grams and joules in the place, given since it was made,
gone out past its edge, and settled or shut into solid. What is in it is what
was given less what went, to rounding.

A save keeps nothing of the smoke. A product that wants it back reads the cells
and puts them in again as puffs.

## Seeing it

```csharp
engine.Smoke.Show(house, fogRegion: 1);
```

shows the smoke in a [fog region](weather.md#fog-regions-and-stirrers) the
Engine places over the place and fills four times a second, easing from one
filling to the next. It is there while there is smoke to see and drawn by the
volumetric fog, which a product turns on. `SmokeLook` gives its colour, glow
and billows; `Hides` is how much a gram hides, and `ReadAlong` counts with 8.7
square metres. Stirrers part it as they part any mist, which changes the
picture and not the smoke. The billows go with the draught.

The picture holds the smoke measured, spread evenly from cell to cell and not
through solid. Its cells are the finest that fit one region, so in a large
place a wall thinner than a cell shows a little smoke on its far side. Smoke
that leaves the place is gone from the picture, which thins to nothing over the
last metre before an open side. A place whose box reaches a few metres past a
window shows the smoke come out of it.

A product with smoke of its own fills a region itself with
`CameraView.SetFogField`.

## What it costs

Only cells where something happens are stepped, ten times a simulated second,
and those beside them. A place at rest (`AtRest`) takes no time at all. `Read`
gives the cells stepped, the worker's time for a step and for a picture, and
its load, seconds of work per simulated second. A worker more than a second
behind drops time and counts it.

The [smoke house](../fixtures/csharp-smoke-house/README.md), 12 by 4 by 7 m on
336 cells of a metre, with all its rooms full of smoke, takes 0.3 ms of the
worker for a step and 1 to 1.4 ms for a picture on a Ryzen AI Max+ 395, a
hundredth of its time. Its smoke adds 0.2 to 0.35 ms to a frame at 1920 by 1080
on that machine's Radeon 8060S, nearly all of it in the volumetric fog at `high`,
and 0.2 ms on an RTX 3080, which so light a scene leaves below its full clock.

## How near it is

Checked against a solver of the moving air on 12.5 cm cells in a building of
three rooms, two doors, a hole and a chimney, and against textbook doorways,
chimneys, walls and radiators:

- What a hole and a chimney carry is within a tenth or so.
- **A doorway between warm and cold exchanges a fifth to a third too much** both
  ways, so a room clears of smoke a little early.
- **Smoke that goes round a bend comes down too far.** On cells of a metre the
  corridor past a corner has about 0.04 g in a cubic metre at head height where
  the solver has 0.01: thin haze where there should be clear air under a
  ceiling layer. Cells of half a metre keep the layer up, for about ten times
  the work.
- Smoke has no swirl or jet of its own: a cell's air moves as a whole. What is
  drawn takes its curl from the [fog region](weather.md#fog-regions-and-stirrers)
  that shows it.
- Wind does not blow in, and solids under 5 K warm may be left so, once nothing
  else happens there.

The transport is `rust/crates/flow-smoke`.
