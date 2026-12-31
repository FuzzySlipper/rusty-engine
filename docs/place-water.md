# Water in places

`engine.PlaceWater` runs water through a [voxel place](voxel-places.md): a tank
shot open over a cellar, a flooded tunnel, a cave with a sump. It stands, falls
through holes from floor to floor, fills rooms to the ceiling, presses up the
other side of a bend and levels out. The product says what feeds and drains it
and reads levels, currents and falls. Breath, damage and what floating things
are worth stay the product's.

How it works together with the rest of what runs in a place, with a whole example, is in
[a world that reacts](reacting-worlds.md).

```csharp
engine.PlaceWater.Fill(house, tankMiddle, tankHalfExtents);     // has long stood there
engine.PlaceWater.SetSource(house, new PlaceWaterSource(MainId, burst, default, Rate: .2f));
engine.PlaceWater.Present(house, waterMaterial, fallsMaterial);

PlaceWaterSample here = engine.PlaceWater.Sample(house, eyes);  // here.Wet, here.Depth, here.Velocity
engine.Dynamics.SetWater(new DynamicsWaterRequest(world, house));     // all that is loose floats
```

Use it where water stacks, falls or goes through holes. A river, a lake or a
flood over open ground is a [water field](water-fields.md) and the sea an
[ocean](ocean.md): both cost less over large areas, and [a place joins
them](#the-edge).

The first call for a place starts its water. Time is the simulation's admitted
time, run on a worker that does the water of every place, so it stops with the game;
a call reads what the worker last finished. Smoke [has its own](voxel-places.md#time-and-cost)
and does not hold it up.

## What goes in and out

- **`Fill`**: boxes of water that has long stood there, each as high as its
  box. Nothing stirs until something opens. Two tanks that stand at different
  heights take two boxes, and a tank with a corner in it takes two in one call.
- **Sources** (`SetSources`, by id): a spring, a burst main, a pump, or with a
  rate below nothing a drain, which takes what stands over the foot of its box.
  One goes on until it is changed or taken away.
- **`Pour`**: cubic metres put into a box at once, or taken out of it.

- **Rain**: see [below](#rain).

Holes, doors and built walls are the [place's](voxel-places.md#edits-doors-and-what-lets-things-through),
and take effect as it is read again. What is set down in water pushes it aside.

### Rain

Rain is part of the place's [weather](voxel-places.md#the-weather-outside). It
falls straight down on whatever is topmost: through a hole in a roof onto the
floor under it, down a shaft, into an open tank. It becomes water where it is
held, in a hollow half a metre deep or more; what falls on roofs, lawns and open
ground runs off and is no water of the place, so a house in the rain costs
nothing until its roof is open.

A cloudburst of 100 mm an hour through a hole of a square metre is 1.7 litres a
minute, a puddle within the hour and not a flood. Nothing seeps away or dries: a
product drains what should. The rain that is seen is
[the camera's](weather.md#precipitation).

## What gives way

Water presses on what holds it in: 9,810 Pa for each metre it stands higher than
what is behind. A pane, a floor of boards or a shut door gives way to that, once it is
told what they stand, by the same numbers as for [a blast](blast.md#what-breaks):

```csharp
engine.PlaceWater.SetMatters(house, BlastMatters.Glass(PaneSlot), BlastMatters.Boards(BoardSlot));  // or MatterTable.Tell
foreach (BlastBreak broke in engine.PlaceWater.ReadBreaks(house).Span) ...                          // or VoxelUpkeep.Follow
```

`ReadBreaks` tells once of each voxel, solid of the place and piece of a voxel body that
gave way, with how fast and which way it leaves, as a blast's does. It stands there until the
product takes it away, and then the water goes through. A `VoxelUpkeep` with the place
does all of it with what burnt and what a blast broke. A slot that was not named stands
whatever presses on it, and `Removed` makes one so again.

- **A wall, a floor or a window** of the session's voxels or a voxel body bears its load
  over a metre of its height, or over all of a lower one. A pane a metre high goes with some
  0.7 m of water against it, boards with 1.3 m, and bricks stand to 3 m. Twice as thick
  stands four times as much. Ground behind it holds it, and so does the place's edge.
- **It goes at its weakest place first.** Some voxels stand up to 1.6 times what is said,
  in lumps. What is beside a hole stands 0.6 of it, so the rest of a pane follows while the
  water still presses, and stays when it has run out.
- **A solid**, a door or a shutter, is one piece and bears its load over all of itself: two
  metres of boards go with 1.8 m of water on one side. It breaks and is not pushed open: hinges are the
  product's, which can `Sample` both sides and swing it.
- **With as much water behind it** anything stands, and goes when that runs out.

What gives way was pressed too hard for a tenth of a second. Water at rest costs nothing
here either: walls are looked at ten times a second where the water beside them
rises or falls, and once where something was built or broken. `Read` counts what gave way
in `Broken`.

## The edge

Past the place's box is lower ground: water that flows out there is gone, and
counted. `SetOutsides` names what stands past the openings in a box instead:

- still water at a `Level`. A wave that comes to it is thrown back, as where a
  canal opens into a lake. `GoesOn` says that the canal itself goes on past the
  edge, and the wave runs out along it. Take it for every canal, river and sewer
  that the place cuts off: between two fixed levels its water swings for minutes;
- a **water field**, which takes what runs out and floods the place when it
  stands higher. What the one gives the other gets, to rounding;
- an **ocean**, whose waves come in.

One outside has one level, so give a long shore several boxes. A field's is
where its water in the box would come to stand, so a bank above it may lie in
the box too. A field that has run dry there gives nothing, and openings onto one
field, of however many places, share what it has. What crosses is the field's a
call later, also when the outside or the place has gone by then. Water that a
place drew just as the field's own drain or open edge took the last of it is the
place's, and comes off the field's `SinkVolume` or outflow.

A point inside a place has the place's water and no other: a dry cellar below
the sea's level is dry to swimmers and to what floats, though the ocean or a
field covers it. What draws the sea does not know that; keep it out with the
ocean's [dry volumes](ocean.md#dry-spaces).

## What comes out

`Sample` reads points: whether one is under water, how deep, the surface over
it and its slope, the current, the head it is pressed with, and how much of the
air there is falling water. `ReadRoom` gives the water in a box and how high it
stands. `ReadStreams` lists what falls through the air, from the opening to
where it strikes, with its flow and speed: where to put the sound and spray.

`Read` is the account: cubic metres in the place, given since it was made,
taken out, gone past the edge, and lost because solid shut them in. What is in
it is what was given less the rest, to rounding.

`Save` gives the water of every cell and `Restore` puts it into a place of the
same box and cells. `Save` first waits for the worker to do what it was given,
so nothing poured a moment ago is missing. What was flowing starts again from
rest. To unload a place beside a field, destroy it in the call that saves it:
the field then has just what was not saved.

## Floating and swimming

A place is water for a [Dynamics world](rope-physics.md#floating-bodies) beside
planes, fields and oceans, and the first asked: where a body's centre is inside
the place, it floats in the place's water or in none. Bodies are pushed by
their shapes and [hulls](rope-physics.md#hulls) and carried by the current. The
water does not feel them.

For a swimmer, sample at the feet and the eyes. `sample.Swimming(feet, ...)` is
the step's [movement request](world-streaming-contract.md) and
`sample.Velocity` its external velocity, for the current to carry them. `Wet`
at the eyes is the view under water.

Whether a shock reaches someone through the water is
[the place's to say](voxel-places.md#what-a-shock-reaches).

## Seeing it

`Present` draws the surface with a [water material](materials-and-shaders.md#water).
The surface is the worker's: a patch in each cell that lies as the water does,
cut by the walls to the voxel, and skirts where it goes over an edge. It is
drawn again when it has moved. What falls is drawn with `FallsMaterial`: rougher,
with faster ripples, and one-sided, as it is closed all round. The surface's own
material is two-sided where one can dive. Water thinner than 4 mm is not drawn.

Behind the voxels of `ClearSlots` (glass) the water's side is drawn too, with
`SideMaterial`, one-sided so that nothing of it shows from within the water. Tell
Voxel that glass [hides nothing](csharp-lifecycle.md#voxel-material-occlusion),
or the walls it touches are missing behind it.

The surface has no splash or foam trail of its own. A `WaterPresentation` draws the
spray where streams strike: mist and drops, as much as the flow gives and thrown as
high as the water comes fast.

```csharp
var spray = new WaterPresentation(engine, place);
spray.Update(seconds);          // once an update
```

It is two emitters over [a list of places](csharp-lifecycle.md#particle-bursts), however
many streams there are. `SprayLook` has the colours and amounts, and `Vary` for sprites
of the game's own. A game that builds its place anew sets `Place`.

**From inside it** the Engine draws the water by itself, from the same material.
What stands in it is dimmed by `AbsorptionColor` over each `AbsorptionDistance`
and turns to the water's own colour, `ShallowColor` near the eye and `DeepColor`
farther off, by `e` every `DepthScale` metres, lit by the light that reaches the
water there. What blends there, particles and smoke too, is seen through it as
what is solid is. The surface, if its material is two-sided, shows what is above
within 49 degrees of straight up and mirrors the water past that. With the eye at
the surface the water ends in a line across the picture, where the near plane
meets the surface as it is drawn. A product has nothing to do for any of this; it
muffles the sound, with [`Audio.SetBusLowPass`](recorded-audio.md#buses) by `Wet`
at the eyes, as the flood demo's `Sounds.cs` does.

It is drawn for the nearest water about the eye of the view: a glass wall with
water behind it is the surface's and the side's to draw. The air's fogs stop at the
surface, for an eye in the water: what is seen through the surface has none. It
needs compute shaders, and a software adapter draws it too.

## What it costs

Water at rest (`AtRest`) takes no time at all, and only the bodies of air whose
water moves are stepped. Two rooms joined by a hole come to rest some two
minutes after their levels meet. `Read` gives how many those are, the worker's time for
a step and for a surface, and its load, seconds of work per simulated second. A
worker more than a second behind drops time and counts it, and gives what it has
after about every tenth of a second of work, so the water moves slowly then and not
in jumps.

As a scale: a cistern of 17 by 11 by 4 m emptying through four floors, in cells
of a metre, takes 6 ms of a Ryzen 7 3700X for a simulated second and 0.7 ms
for its largest surface, of 10,200 triangles. In cells of half a metre it takes
52 ms, nearly nine times as much, and 0.9 ms for a surface of 15,900. The game's
thread does nothing but hand over a finished surface.

In the [quarter](../fixtures/csharp-quarter/README.md), with a flood, fire, blasts and
smoke at once, 2,500 cells of a metre move. A Ryzen 7 3700X takes about 1 ms for a step of
them and 3 to 5 ms for a surface: a load of 30 to 60 %, so some 4,000 moving cells are the
most for such a PC. Water at rest does not count.

The [flood demo](../fixtures/csharp-flood/README.md), 22 by 10 by 5 m with some
450 cells moving, takes 2 to 8% of one core and up to a millisecond for a surface
of 11,500 triangles. A whole frame of it takes 1.2 to 1.5 ms of a Radeon 8060S at
1920 by 1080, and 1.7 to 5 of an RTX 3080 at 2560 by 1370, which so light a scene
leaves at a quarter to a half of its clock.

With the eye in the water a frame takes 0.1 to 0.35 ms more of a Radeon 8060S at
1920 by 1080: the `eye-water` pass is 0.2 ms, 0.47 with four samples a pixel, and
the volumetric fog has less to do. With no eye in any it takes nothing.

## How near it is

Checked against particles of water a voxel across and against textbook
orifices, weirs and channels, on voxels of 12.5 cm in cells of a metre:

- **Holes in floors** pass 0.61 to 0.76 of what an ideal one would, by how thick
  the floor is, as real ones do. Holes in walls pass 0.54 to 0.67, and doorways
  0.72 to 0.83 of what the particles did.
- **Where a hole lies in its cell matters a little.** The same shot through the
  floor of the same tank let out 28 to 31 m³ in 18 seconds over twelve places
  of the building in the cells, and the particles 36. A hole in a wall read from
  elsewhere passed 0.42 now and then. The same place always gives the same
  story, dug in play or loaded as it is.
- **Tunnels** pass 0.65 to 0.8 of the textbook's flow, so a flooded passage
  drains a little late. Dense rubble and gratings are within a tenth of the
  book's, and loose rubble passes a third too little.
- Water has no waves, splash or swirl of its own; a cell's water moves as a
  whole. A flood's front is as sharp as a cell.
- Cells of half a metre or less follow a flood's front and a narrow room better,
  not a hole's flow.

The transport is `rust/crates/flow-water`.
