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

How it works together with the rest of what runs in a place, with a whole example, is in
[a world that reacts](reacting-worlds.md). A game that uses more than one of them
names each material once for all, in a `MatterTable`.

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
time, run on a worker that does the smoke of every place, so it stops with the game;
a call reads what the worker last finished.

## What goes in

- **Sources** (`SetSources`, by id): a fire, a heater, a leak, a cold store
  with less than nothing for watts. One gives until it is changed or taken
  away. `Radiant` is the share of its heat that shines on the solid it sees
  and leaves the air alone.
- **Shafts** (`SetShafts`, by id): a chimney, a duct or a fan leading from one
  point to another however solid what is between is. Warm air draws itself up
  one. An end past the place's edge leads outside.
- **Puffs** (`Puff`): grams and joules put into a box at once.
- **Steam**, from a source or in a puff, in grams: a kettle, a burst pipe
  ([below](#steam)).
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
and steam between two points and the share of light that gets through them, and `ReadCells`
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

`ReadLeaving` says where smoke goes out of the place now: at each spot the grams
a second, their warmth, where it is and how fast it goes
([past the edge](#past-the-edge)).

## Steam

Water that dries on something hot in a [fire](fire.md#what-lights-it-and-puts-it-out)
comes in here as steam by itself. A `SmokeSource` or a `SmokePuff` with `Steam` puts in
more: a kettle gives 0.7 g a second.

Air takes water in and shows none of it until it has too much. Over what the outside air
has in it that is 4 g in a cubic metre as cold as outside, 42 at 40 degrees and 595 where
water boils. It shows in the colder parts of the air first, which are taken for half as
warm as all of it. So a splash on a burning wall makes a white cloud at the wall, which rises,
spreads and is gone within seconds, sooner in a warm room. Half of what shows settles
every three seconds.

`Steam` in a sample, a room and a line is what shows, `Read` has all of it, and
`ReadAlong` counts it in `Seen`: a gram hides a square metre, a ninth of what smoke
does. It is shown with the smoke, white, in a fog region of its own while there is
any, on the same cells, and never as thick as all of it would be, or nothing in it would
be seen.

Steam brings no heat of its own. A fire takes what makes it from what the water fell on,
and what droplets give back as they form is left out.

## Wind and cold

Tell the place [its weather](voxel-places.md#the-weather-outside) and it blows
through:

- Wind presses on every opening to the outside by the way it faces: 0.6 of the
  wind's own pressure in at a wall that faces it, 0.44 out at the sides, 0.36 out
  behind, 0.6 out upwards. One open door lets little through; with another open behind it
  the wind airs the house. A shaft is pulled on at an end that is outside, so a
  chimney draws better in the wind.
- Cold outside draws in low and out high, in a house as in a chimney.
- Walls are tight. A house with nothing open but its chimney has no air to give
  it, and the fire smokes into the room: leave a window or a gap open.
- Out of doors within the place's box the air goes with the wind, round the
  walls, and takes smoke with it.

Rooms with no smoke, no fire and nothing odd in them stay at rest in any wind,
and what blows through them is still known: `Sample` gives the draught in a
doorway only where the air is stepped, and out of doors the wind.

## Where water stands

[Water](place-water.md) in the place takes the room of the air there, with nothing to
set. A cellar that floods pushes its smoke and warm air out by the stair, the doors
and the windows.

- Nothing is under water: a point there reads no smoke, no warmth and no draught, and
  a room's are those of its air over the water. A line of sight meets none there, and
  a picture shows none.
- An opening counts for as much of it as is dry. One that is all under water, or leads
  to a room that is, lets nothing through, and a shaft with an end in water is shut.
- **What finds no way out stays.** The smoke of a sealed room that floods is out of
  sight and there again as the water falls. Air pressed together there gives way
  within a second, and its heat with it (`HeatRemoved`): no room bursts.
- What a source or a puff would give to where water stands to the ceiling is not taken,
  nor counted as given.
- Falling water takes no room, and no water washes smoke out or cools the air, but what
  [boils off a fire](#steam).

The smoke hears of the water ten times a simulated second while there is any smoke, and
fills or clears a cell over two seconds at the fastest.

## Past the edge

Smoke that leaves the box is out of the Engine's hands, and so is what the wind
takes from a chimney's top or a wall into air that is otherwise clear. A
`SmokePresentation` shows it go on, as in the
[weather house](../fixtures/csharp-weather-house/README.md): puffs that go with the wind
from where `ReadLeaving` says it goes, narrow out of a chimney and wide past the edge.

```csharp
var drift = new SmokePresentation(engine, house);
drift.Update(seconds, wind);    // once an update
```

The puffs go with the scene's wind (`CameraView.SetWind`) by themselves. `wind` is for
a scene without one: what the place is told. `DriftLook` has the colour, the amount and
how long they last. It is one emitter, however many spots there are.

[`PowderSmoke`](powder-smoke.md) drifts and thins by itself, for a few large
plumes. No weather system carries smoke on for the product, and smoke does not
come back in.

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
behind drops time and counts it, and gives what it has after about every tenth of
a second of work, so the smoke moves slowly then and not in jumps.

The [smoke house](../fixtures/csharp-smoke-house/README.md), 12 by 4 by 7 m on
336 cells of a metre, with all its rooms full of smoke, takes 0.3 ms of the
worker for a step and 1 to 1.4 ms for a picture on a Ryzen AI Max+ 395, a
hundredth of its time. Its smoke adds 0.2 to 0.35 ms to a frame at 1920 by 1080
on that machine's Radeon 8060S, nearly all of it in the volumetric fog at `high`,
and 0.2 ms on an RTX 3080, which so light a scene leaves below its full clock.

Steam is a twentieth to a tenth of a step, whether there is any or not. While some shows it
has a picture of its own, which costs what the smoke's does.

Wind wakes more cells, as it carries smoke past what stands downwind, and each
costs up to half as much again. On the same Ryzen, for burning houses of 520 cells in
a row, a step took by itself and in a wind of 5 m/s along the row:

| | Cells of 1 m, still | In the wind | Cells of 0.5 m, still | In the wind |
| --- | --- | --- | --- | --- |
| 1 house | 0.16 ms | 0.13 ms | 0.6 ms | 0.8 ms |
| 4 houses | 0.5 ms | 0.8 ms | 2.7 ms | 5 ms |
| 16 houses | 2.4 ms | 4.1 ms | 16 ms | 29 ms |

A step is a tenth of a second, and a picture is made four times a second: 6 ms for those
16 houses on cells of a metre, and 11 to 12 on cells of half a metre. The largest of them
in the wind is a third of what a worker has. The first `SetWeather` of a place reads its sky and the way round its
walls, 1 ms for the house and 30 ms for the 16; a gust costs a fifth of a
millisecond and 2 to 3 ms.

Water that stands still in the place adds nothing. While it rises or falls, each cell
it moves in costs up to four times as much. With 1.2 m of it going up and down in all
the rooms of those 16 houses at once, a step on cells of a metre took 8.5 ms in place of
2.3 (6,600 cells, the same Ryzen). In the [quarter](../fixtures/csharp-quarter/README.md),
as two cellars flood under 10,000 cells of smoke, it is 8.7 ms in place of 6.7.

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
  ceiling layer. Cells of half a metre keep the layer up, for four to seven
  times the work.
- Smoke has no swirl or jet of its own: a cell's air moves as a whole. What is
  drawn takes its curl from the [fog region](weather.md#fog-regions-and-stirrers)
  that shows it.
- Solids under 5 K warm may be left so, once nothing else happens there.

And the wind, against the textbook's two openings in a row and a pressure by the
way a wall faces (Swami and Chandra 1987):

- Two holes in the wind pass within a seventh of the book's, at 2, 5 and 12 m/s,
  wherever the walls lie in the cells. Two windows 3 m apart in height in a house
  20 K warmer than outside pass 3% too little.
- The pressure is a steady one and that of a house standing alone. There are no
  gusts but those a product gives, no lee behind a neighbour, and a wall's edge
  is pressed on as its middle.
- **A draught airs the corners beside its way too slowly.** It has no jet that stirs
  them: the first minute is right, and what is left then goes three to four times
  slower than it would.
- In a gale of 10 m/s a room takes in up to 6% more air than leaves it.
- Air that comes in from the cold counts at once as warm as the house, and smoke
  that comes out into it rises no faster for the cold.
- How doors inside hold the wind up is not counted in rooms at rest.

The transport is `rust/crates/flow-smoke`.
