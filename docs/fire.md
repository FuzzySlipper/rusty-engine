# Fire that spreads

`engine.Fire` burns a session's voxels, open ground beside them,
[voxel bodies](voxel-bodies.md) and the doors of a place. Flames rise,
lean with the wind and lick along what they meet, their light crosses gaps, and
what gets hot enough catches, chars, burns down and goes out. The product says
what burns and lights it. How it spreads follows from that: a wall in a corner
goes up where a flat one goes out, a field burns with the wind and stops at a
path, and a shut room starves its fire.

How it works together with smoke, water, blasts and weather, with a whole example, is in
[a world that reacts](reacting-worlds.md). A game that uses more than one of them
names each material once for all, in a `MatterTable`.

```csharp
Fire fire = engine.Fire.Create(new FireCreateRequest(session));
engine.Fire.SetMatters(fire,
    FireMatters.Timber(WoodSlot, charSlot: CharSlot), FireMatters.Char(CharSlot),
    FireMatters.Cloth(CurtainSlot));
engine.Fire.SetPlaces(fire, house);                 // its heat and smoke go to engine.Smoke
engine.Fire.SetTorch(fire, TorchId, handPosition);  // each update it is held to something

// Each update: make the world what the fire says it is.
kept.Follow();                                      // a VoxelUpkeep: what burnt goes, what hung on it falls
flames.Update(seconds);                             // a FirePresentation: flames, sparks, light
```

Time is the simulation's admitted time, so it stops with the game. A worker of the
fire's own runs it, with [up to three threads more](#what-it-costs) while much burns, and
a call reads what that last finished. In the open, the same seed, world and calls burn
the same way. In a voxel place they burn nearly so:
the fire and the place's air run on two workers, and each reads what the other last
finished. A [replayed session](replay.md) burns exactly as the recorded one.

### By the game's own steps

A game that counts its own steps, and wants the same ones to end the same way each
time, runs the fire itself:

```csharp
Fire fire = engine.Fire.Create(new FireCreateRequest(session) with { Stepping = FireStepping.Product });

// Each step of the game:
engine.Fire.Step(fire, 1.0 / 60);
var burning = engine.Fire.ReadBurning(fire);        // as it is after that step
```

Such a fire never burns by itself. The same `Step`s with the same calls between them
come out the same on any machine, whether an update makes one of them or twenty, and
in a call without one, as in `EngineTestHost`. No time is dropped.

- `Step` leaves the worker to it. The next read, or the next `Step`, waits until it is
  done. A game that reads at the start of its next step gives the worker the time
  between. A fire that is [too much for its worker](#what-it-costs) holds the game up.
- The fire still goes by tenths of a second of its own. One `Step` may be as long as
  you like, but what the game does about it comes after: a wall that burnt through
  in the middle stands until then, and a field spreads only over the tiles it has.
  What a `Step` has left over when a tenth ends goes with the next one, so the worker
  always has the time between two steps, whether they divide a tenth or not.
- The voxel places it is given run with it: their air, smoke and water take their
  time from its `Step`s and not from the updates, and come out the same too. `Step`
  waits for them at each tenth of a second. They are read before the first `Step`, so a
  loading screen can wait for that; later a change to one is `Pending` until a `Step`.
  A place named by two such fires goes with
  the first. What still goes by the updates is a [blast](blast.md) in such a place and
  the [water](place-water.md) that comes from outside it.
- A capture between two `Step`s has all that was done since the first, and changes
  nothing of how the fire goes on.
- Where bodies stand is what it was at the `Step`. Bodies that physics moves go by
  the updates.

## What burns

A **matter** is a table of numbers for a material slot: the warmth it catches at,
how much heat its skin takes, how hard and how long it burns, how well it keeps
itself alight, how it smokes and how much water it holds. `FireMatters` has
grass, timber, char, thatch, cloth and oil to start from; change them with
`with`. A slot without one does not burn, and only takes up heat.

`Chars` turns a voxel into `CharSlot` when half of it is gone, and `Remains` says
what it leaves in the end: nothing, itself, or `RemainsSlot`.

The burning times are for games. Timber as given burns away in two minutes; a
real beam of it takes an hour.

**Glass** does not burn. A matter with `Breaks` (`FireMatters.Glass`) cracks at the
warmth it would catch at and falls out in pieces of about 40 cm, one after another:
their warmths lie up to 45 % to both sides of the 120 kelvin given. A pane by a burning
room goes within half a minute to two, and the fire then has air. `ReadChanges` tells of
each voxel with `Broke`. What drops and tinkles is drawn by `BlastPresentation.Crack` and
heard through `MatterTable.Crack`.

A **cover** lies on what is solid and burns before it: oil, straw, a carpet
(`Cover`), and the grass of open ground. The session's voxels know nothing of it.

## What lights it and puts it out

- **Torches** (`SetTorches`, by id) burn whatever they are held to until they are
  moved or taken away. A torch gives 3,000 watts.
- **Flares** (`Flare`) fill a box with flames at once: a bottle that breaks, a bolt of
  lightning. A [charge](blast.md#what-goes-off) with a `Flame` brings its own fireball.
- **Splashes** (`Wet`) put out the flames in a box and leave millimetres of water
  on what is there, up to what it holds. That has to dry before it catches. What dries
  takes 2.6 megajoules a kilogram out of what is hot, flames and hot air on its way too,
  and goes off as [steam](smoke.md#steam). `ReadSteaming` says where and how much, for a
  hiss.
- **[Water](place-water.md) in a voxel place** does the same to whatever burns that it
  stands on or against, and a torch under it lights nothing.
- **Weather**: wind in the open, and rain on what lies open to the sky, however high
  the session's roof over it is. A fire has the [weather of the voxel
  place](voxel-places.md#the-weather-outside) it burns in, of the first of its places
  that was told any; without one it is calm and dry. `SetWeather` gives a fire its own
  instead, which it then keeps: one in the open that has no place, or one that is to
  have another weather.

## What the product does

`ReadChanges` tells of everything that caught, went out, charred, burnt away or lost
its cover, and of each once: a second read before anything new is empty. Changes to
voxels and solids that are gone by then are left out. The fire goes on by itself; **the product
makes its world so**.
[`VoxelUpkeep`](voxel-bodies.md#kept-up-with-fire-blasts-and-edits) does that for a
session and its bodies: it takes away what burnt, lets fall what that held up, and
keeps collision and drawing in step. For a product that does otherwise, `AddEdits`
turns the changes to voxels into edits, which leave all of the rest to it. A voxel
edited by the product, burning or not, is read again by itself: it is new and does not
burn, also where the product makes it what its matter chars to. Only one that
`ReadChanges` said had charred burns on as that is written down.

What fire does to anyone is the product's too. `Sample` says for points whether
what is there burns, the warmth of its skin, how much flame goes through, and the
glare: 1,000 watts a square metre is a hot day's sun, 2,500 hurts within a
minute, 10,000 at once. A point costs 1.3 µs on a Ryzen 7 3700X while 43,000
voxels burn and 2.5 µs while 107,000 do, most of it for the glare. A `FireSampleRequest` takes any number of points,
so ask in one call for all the cells of a walking map. `ReadBurning` lists everything on fire with its watts, for
flames, light and sound.

## Bodies

A voxel body burns like the ground it came from, wherever it lies or falls:

- one that is detached from the fire's session is in the fire by itself, as warm,
  wet and burnt as its voxels were, and so is every piece that comes off a body
  that is in it;
- `SetBodies` lets any other burn: a table, a cart. It also takes one out.

Its changes come with the others, with `Body` and `BodyCell` in place of an
address. `VoxelUpkeep` follows them too. Without it, `BurnBodies` makes them so, one
edit for each body, which breaks it where it burnt through:

```csharp
engine.Fire.SetBodies(fire, table);
...
ReadOnlyMemory<FireChange> changes = engine.Fire.ReadChanges(fire);
changes.AddEdits(edits);
changes.BurnBodies(engine.VoxelBodies, result =>
{
    foreach (VoxelBodyPiece piece in result.Pieces.ToArray()) mine.Add(engine.VoxelBodies.Take(piece.Body));
}, rubbleBelow: 8);
```

With a blast too, give the changes to its `BreakBodies` instead: a body that burnt through
is two, and what the blast broke of the second would be lost.

Each cell of a body counts as the voxel its middle is in. Where two share one, or
the ground is there, one of them waits its turn and does not burn meanwhile.

A body of smaller cells, such as furniture, burns by blocks of them about as large as a
voxel. A block is of what most of its cells that burn are, and lasts the shorter the less
of it they fill: a table's thin legs are gone before its top. All of those cells char and
go together, each with a change of its own; what catches or goes out is told once for the
block. `Size` says how wide what a change tells of is. Cells larger than the voxels are
refused.

## Saving a fire

`CaptureBodies` and `CaptureVoxels` give what a fire is at as bytes, for a save or for a
house that the game takes away and builds again later: of each cell its warmth, how far
it is in fire, its water and what is left of it and its cover. `RestoreBody` and
`RestoreVoxels` put them back into a fire, which then goes on much as it would have. Its
chances are new ones, so not the same cells catch.

```csharp
FireCaptureResult captured = engine.Fire.CaptureBodies(fire, house);
engine.Fire.ReadChanges(fire).BurnBodies(engine.VoxelBodies, …);   // belong to it
save.Fire = captured.BytesOf(captured.Parts.Span[0]).ToArray();
save.Cells = engine.VoxelBodies.ReadCells(house);
...
engine.Fire.SetBodies(fire, again);
FireRestoreResult back = engine.Fire.RestoreBody(fire, again, save.Fire);
```

- Capturing changes nothing in the fire. It takes effect with what was called before it,
  and the changes that `ReadChanges` gives after it are those up to then: a product makes
  them so in the cells it saves. The call waits for the worker, some milliseconds as a
  rule; `BeginCapture`, and `ReadCapture` in a later update, do not.
- A part says of a body how many cells there are, burn and are charred, and the joules
  they still give: enough to tell how a house that nobody looks at would end.
- A body is told of by its own cells, wherever it stands then. It needs as many along
  each side as it had; cells that are gone, or on which nothing burns any more, are left
  out and counted (`LeftOut`). What is there now counts: timber that has charred
  meanwhile goes on as char, half burnt, and oil burns on on whatever solid it lies on.
- A box of voxels may go to another corner. Ground the fire has not read yet gets its
  own back once it has.
- Flames in the air, torches, weather and open ground's grass are not in it. The product
  gives a torch and weather again; flames are there again within a second. Of a ball of
  fire that has lit nothing yet only the warmth is left.
- Bytes from an Engine that writes them otherwise are not understood (`Understood`), and
  nothing is put back. Later Engines read those of this one.

## Doors and other solids of a place

The solids set in a fire's places (`VoxelPlace.SetSolid`: a door, a shutter, a crate that
is a mesh) stop its flames and its light as they stop smoke, and burn if their slot has a
matter. The fire lays each out in cells of its own, so it catches at a corner and burns
where the fire is, and it takes its flames along as it swings. It is told of as a whole,
with `Panel` for its place and id:

| Event | When |
| --- | --- |
| `Caught`, `Out` | the first of it burns, and none of it any more |
| `Charred` | half of it has charred: show it so |
| `Burnt`, `Broke` | half of it is gone. Take it out of the place, or it stops smoke for ever |

Flames get through its first hole, which is sooner; smoke waits until it is out.

`VoxelUpkeep` takes it out and names it in `Solids`, with those that a blast broke. The
same id set again after that is a new one, whole and cold.

A solid as large as a building costs as many cells as one of voxels. Only those
near something hot are looked at.

## Open ground

With `OpenGround` the fire also burns on ground that is not voxels: a heightfield,
a field of grass. It asks for tiles of 16 by 16 columns as it comes near them
(`ReadWanted`) and waits at their edge until `SetGround` gives them: heights, what
the ground is of, and what grows on each column (`FireConvenience.Bare` for
nothing). Ground that changes is given again. A column's side is a voxel's, so a
session for a wide field has voxels of half a metre or a metre.

`Bared` with `Ground` set says that the grass of a column is burnt off: remove the
plants there and show the ash.

## In a voxel place

A fire takes part in the [places](voxel-places.md) it is given with `SetPlaces`:

- its heat and smoke go into the place's air and walls, and
  [`engine.Smoke`](smoke.md) carries, shows and reads them;
- the warm smoke under a ceiling warms what burns there until it goes up all at
  once;
- the draught bends its flames;
- it uses up the air. It burns lower from 15 % spent and is out at 40 %, and a
  door that opens lets it breathe.

Outside of them it burns in the open air and its smoke is not kept.

## How it looks

A `FirePresentation` draws it, and needs nothing from the game's content: flames,
sparks, coals, steam as it goes off, the smoke of a fire in the open and firelight.

```csharp
var flames = new FirePresentation(engine, fire, new FireLook { Session = session, VoxelSize = 0.125f });
flames.Update(seconds);          // once an update, with the game time it took
```

`FireLook` says how: `Open` for a field, where flames lean on each other and there is
smoke over them; the colours and amounts; how high flames stand; how many lamps, how
bright, how far they reach and which cast shadows. `Session` and `Blocks` are what
flames go round, so they run along under a ceiling. `Vary` has the last word on all
the particles, for a game's own sprites.
`Smoulder` lets ground glow that has just burnt off. A game with a look of its own
altogether makes it from `ReadBurning`.

It stays affordable however much burns: indoors at most 24 bursts of many flames
each at a step, in the open one emitter over a
[list of places](csharp-lifecycle.md#particle-bursts), and a lamp for each patch of
1.6 metres up to 8. A lamp stays where it is until the middle of its patch is a quarter
of a metre off, since a lamp that moves has its shadow maps drawn anew. What burns is read ten times a second in the open and at every
step indoors, and less often the more there is: a step passes for each 3,000 cells. In
the open at most 8,192 of them are places at once, and more take turns. A look of your
own wants the same: every living burst costs the renderer's thread time at each step,
and thousands of single sprites took a wide front to 20 frames a second.

The smoke in places is `engine.Smoke`'s, and so is the steam that hangs there after the
first second. What has charred looks as the material of its slot does. The [demo](demos.md) `fire`
([csharp-fire](../fixtures/csharp-fire/README.md)) has a house and a field.

## What it costs

A step, ten times a simulated second, costs by the cells that are warm, burn or have
flames in them, not by how large the place is. A fire at rest (`AtRest`) takes no time.
`Read` gives the worker's time for a step and its load: all that it works, seconds per
simulated second. A worker that cannot keep up drops time and counts it
(`DroppedSeconds`). It runs below the game's priority, so where processors are short
the fire gives way first. It then burns more slowly, but still step by step.

A [browser page](../web/README.md) has one thread, so there the update runs the fire,
step by step and with the same result. A step is not cut up, so the update it falls in
is that much longer. A fire gets at most a quarter of a page's time: one that needs more
drops the rest and burns more slowly. One that the game steps drops nothing, and the
read after a `Step` takes as long as that. Nothing of this holds where there are threads.
The demo's field on a page (Chromium at 1920 by 1080, a Core i7-12700K that had much else
to do, an RX 9070 XT) keeps 55 to 60 frames a second. All of its fire is on time with
1,200 columns alight; with 5,000 it had dropped 14 of 250 seconds.

A small fire is worked out by its worker alone. From two dozen chunks of 16 cells that
are awake on, a few hundred to a few thousand voxels on fire, helper threads of the
Engine's join in, up to three, for the flames, for what they reach and for the picture
of it all. The result is the same whoever worked on what. On a Ryzen 7 3700X, beside
games that draw 60 frames a second:

| On fire at once | In the [quarter](../fixtures/csharp-quarter/README.md)'s warehouse | In a street of wooden houses, in the open |
| --- | --- | --- |
| 3,600 to 5,000 voxels of 12.5 cm | 12 % | 10 to 16 % |
| 10,400 | 31 % | |
| 17,000 to 18,000 | | 26 to 56 % |
| 27,000 | 71 %, 51 ms a step | |
| 34,000 | | 48 to 72 % |
| 48,000 | | 74 to 113 % |
| 63,000 | | 94 to 132 % |
| 91,000 | | 116 to 264 % |

These are the load: seconds of work for a second of the fire. So such a PC carries about
35,000 voxels at once indoors and 50,000 in the open. Beyond that only the fire is
slower, half as fast at twice the load, and the game's frames and updates go on. Fewer
cells burn at once if the voxels are coarser, or if what burns is gone sooner
(`FireMatter.Seconds`).

The demo at 1920 by 1080. The steps are a Ryzen 7 3700X's:

| | On fire | A step | Load | GPU, whole frame: Radeon 8060S | RTX 3080 |
| --- | --- | --- | --- | --- | --- |
| The house, 12.5 cm voxels, at rest | nothing | 0 | 0 | 1.2 ms | 0.4 ms |
| a bookcase burns | 150 to 460 voxels | 1.4 ms | 2 % | 2.1 ms | 1.6 ms |
| at its height, after two and a half minutes | 4,000 voxels | 3.7 ms | 6 % | | |
| it has broken into a dozen pieces | 3,300 to 1,600 voxels | 4.3 ms | 8 % | | |
| The field, half-metre columns, at rest | nothing | 0 | 0 | 5.6 ms | 4.0 ms |
| a patch | 90 columns | 0.7 ms | 1 % | 7.0 ms | 5.9 ms |
| a wide front | 1,300 columns | 2.0 ms | 3 % | 7.9 ms | 8.4 ms |
| a front all round and the trees | 10,400 cells | 8.8 ms | 14 % | 9.0 ms | 9.8 ms |

The frame's part is the demo's own look: its particles, lamps and fog, and the
ground that is drawn again where it burnt. In the house it hardly depends on how much
burns: at its height a frame without the particles takes 0.2 ms longer on the Radeon
than with only the bookcase on fire. The field's rows count a frame that draws ground
again, and most don't: that is 3.3 ms of the RTX 3080's last two rows.
In a window of that size on a Ryzen 7 3700X and an RTX 3080 the field keeps 60 frames
a second with 10,400 cells on fire.
