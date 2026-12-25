# Voxel places

`engine.VoxelPlace` names a box of a session's voxels as one place: a
building, a cave, a level. The Engine keeps the place's rooms and the openings
between them, which is what smoke, heat and water go by. The product names a
place once and runs in it whatever it needs: [smoke and heat](smoke.md),
[water](place-water.md), [fire](fire.md), [blasts](blast.md).

How all that runs in a place works together, with a whole example, is in
[a world that reacts](reacting-worlds.md).

```csharp
VoxelPlace house = engine.VoxelPlace.Create(
    new VoxelPlaceCreateRequest(session, lowestVoxel, 96, 40, 96));
// When the door swings, and each time it moves:
engine.VoxelPlace.SetSolid(house, new VoxelPlaceSolid(
    DoorId, doorMiddle, doorRotation, doorHalfExtents, woodSlot));
```

Nothing runs where no place is named.

## What is read

A place counts in **cells** of about a metre (`Cell` fine voxels a side, 4 to
16). A cell knows more of its voxels than how full it is, so a wall one voxel
thick is a wall and not a haze:

- its bodies of air, each with its volume by height. Air parts where it
  narrows, so the two sides of a doorway are two bodies wherever the wall
  stands in the cell;
- the openings between those, with their area by height;
- its solids by material, and what they touch.

Voxels of half a metre and more are too coarse for a door or a thin wall set
into the place. `Subdivide` reads each as several fine voxels along a side: a
session of metre voxels with 8 has fine voxels of 12.5 cm.

With `Subdivide`, [smooth ground](smooth-voxel-surfaces.md) is read where its
surface runs: a fine voxel is solid if its middle is inside by the voxels'
densities. That is within a fine voxel of what is drawn, and up to half a voxel
rounder at a sharp edge. Cube and Blocky materials stay whole voxels. Without
`Subdivide` a voxel is solid or not, wherever its surface.

Past the box is the open air on every side. Ground and rock belong inside the
box where they should hold smoke or water in. The box grows along each axis to
whole cells; `Read` says what it covers.

## Edits, doors and what lets things through

A voxel edit in the session needs no call: the place sees which chunks changed.
A chunk that was never resident counts as air. One that streamed out stays as it
was last read, so a room keeps its walls and its smoke while its chunks are
away.

`SetSolids` sets turned boxes that are not in the voxels: doors, shutters,
crates, walls built of meshes. Setting an id again moves it, and a removed one
leaves what was there. A solid shuts what it stands in however thin it is. Set
a swinging door each time it moves; only its latest place is read.

[Voxel bodies](voxel-bodies.md) need no call either: a wall that can be shot to
pieces, a door made of voxels, the rubble of both. A body is solid in the places
it stands in while it is still, that is while a support cell holds it, the
solver has it asleep, or it has no Dynamics body. Cutting it is read as an edit
of the voxels is. A body on the move is not there, and a loose one that water
comes to is left for the water to float. Its cells count by the session's
material slots. A wall of cells shuts what it stands in however thin it is and
however it is turned. A hole of three fine voxels across in it is open; a
smaller one may be read as shut.

Material slots in `OpenSlots` count as air: grass, a grating. A place tells 255
materials apart and takes those met after them for the last.

## The weather outside

A place feels the weather a product gives it:

```csharp
// A fresh wind, a house 20 K warmer than the night, a downpour.
engine.VoxelPlace.SetWeather(house, wind: new(5, 0, 2), warmth: 20, rain: 30);
```

- **Wind** in metres a second blows in at a door that faces it and draws smoke
  out of the one behind, pulls on chimneys and carries off smoke that is out of
  doors ([smoke in the wind](smoke.md#wind-and-cold)).
- **Warmth** is how many kelvin the place's air is warmer than outside while
  nothing happens in it. It draws in below and out above.
- **Rain** in millimetres an hour falls through holes in a roof and gathers as
  [water](place-water.md#rain).

Any product can say so, from a sky of its own or from the scene's `SetWind` and
`SetPrecipitation`, which this does not read. Set it when it changes; for gusts,
a few times a second. A [fire](fire.md) that burns in the place has the same
weather by itself.

**What is out of doors** the Engine finds in the voxels: past the box, and in it
air with nothing but sky above. A gap in what is overhead of less than 2.5 m
does not count, so a hole shot in a roof is an opening of the room under it and
not the end of the room; neither does a porch, an arch or a narrow yard. A place
that has never been told its weather has no outdoors but past its box.

Give the box a few metres around a house, so that smoke is carried off along its
walls and seen on its way.

## What a shock reaches

Lightning strikes a puddle, a torn cable hangs in a flooded cellar: `TraceShock`
says what is reached from a point through all that is connected and conducts.
That is water standing at least a centimetre deep (`WaterDepth`), and what is
made of the slots the product names, be it voxels, solids or bodies.

```csharp
VoxelPlaceShockResult shock = engine.VoxelPlace.TraceShock(
    new VoxelPlaceShockRequest(house, strike, Reach: 12, conductingSlots) with { Points = feet });
foreach (VoxelPlaceShockPoint foot in shock.Points.Span)
    if (foot.Reached) Hurt(Charge * (1 - foot.Distance / 12));
```

- **`Points`** gives an answer for each point asked for. A point is reached if
  it is in or within 10 cm (`Touch`) of what is, and `Distance` is how far the
  shock went to it, round corners and gaps: never less than the shortest way, and
  mostly within half a metre of it. A strike that touches nothing goes nowhere.
- **`Shocked`** is what to draw sparks on, from near to far: a piece a cell
  across at most, on the water's surface where it has one. It works in a place
  without water too, through iron alone.

What a shock is, whom it hurts and what it looks like stay the product's.

What is connected is judged by the fine voxel. A kerb a voxel high parts two
puddles, and iron across it joins them. Water running down an edge a voxel high
carries a shock; what falls farther breaks into drops and does not. Slots in
`OpenSlots` count if they are named: water runs through a grating, and a shock
along it. Those of a voxel body are not seen, and neither is a body on the move.

The answer is found in the call, from the last reading: ask when something
strikes, and a few times a second for a cable that stays live. It costs some 4
to 10 µs for each cell the shock comes to, the more the oftener it has to turn, so
`Reach` bounds it. On a Ryzen AI Max+ 395 a puddle of 2 by 2 m took 0.04 ms, a wet
floor of 20 by 20 m 1.7 ms, one of 64 by 64 m among pillars 42 ms, a pool of 20 by
20 m 4 m deep 8 ms, and one of 32 by 32 by 8 m, all of it, 49 ms.
`Wire.cs` in the [flood demo](../fixtures/csharp-flood/README.md) is a cable to
try it with.

## Time and cost

Creating a place reads all of it, a large one with the help of up to half of the
machine's threads, and nothing flows there until that is done. After that only the
cells an edit or a door changed, and those about them, are read again. A change is
read at once if none was for a tenth of a simulated second; those that follow
sooner, as while a fire eats at a wall, wait for that and are read together. While a
[blast](blast.md) goes on nothing is held back, nor before water that is poured or
smoke that is puffed: it finds the hole that was made in the same update.

Three worker threads serve all places: one reads, one runs their smoke and one
their water. The call that made an edit waits for none of them. Smoke and water each
have a queue of their own, in which an edit takes effect at the time it was made.
So when a large fire's smoke takes more than a thread has, the smoke falls behind
and drops time, and the water keeps its pace. Both run below the game's priority
and give way first where processors are short; the reader does not. **What a call reads of the two may
then be of two moments**, up to a second of the game apart; `PendingSeconds` of each
says how far it is behind.

`Read` gives the number of readings, whether a change is waiting, the last one's
cells and time, and `Load`, the reader's seconds of work for a simulated one. What it
takes smoke and water to go over to a reading is in their own loads. In a place of 48
by 16 by 40 cells on a Ryzen AI Max+ 395, a reading after a few cells changed takes 1
to 6 ms, and one after 60 did that lie apart 33 ms, as it looks at 700; to go over to
that takes water 12 ms and smoke 1 ms. While fire eats at many walls the reader's load
is 3 to 5 %. As a reading falls due after the session's voxels changed, the call
compares the chunks in the place's box, one pointer each.

The first reading of a large place, and what its water has to know of it, are shared
among half of the machine's threads. On the same processor a level of 56 by 44 m, 6 m
high in voxels of 1/16 m and with 34 doors, is read in 0.22 s, and its water is there
0.1 s later. On an i7-12700K, a hole of 3 voxels across is read again in under 1 ms in
cubes and in about 15 ms in smooth ground, whose surface it moves farther around. 500
voxel bodies at rest add less than 0.1 ms to a call.

A world-origin rebase moves nothing in a place. A place outlives its session as
it was last read; dispose it with the session.

The reading is `rust/crates/voxel-pockets`.
