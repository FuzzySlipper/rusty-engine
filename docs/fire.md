# Fire that spreads

`engine.Fire` burns a session's voxels, and open ground beside them. Flames rise,
lean with the wind and lick along what they meet, their light crosses gaps, and
what gets hot enough catches, chars, burns down and goes out. The product says
what burns and lights it. How it spreads follows from that: a wall in a corner
goes up where a flat one goes out, a field burns with the wind and stops at a
path, and a shut room starves its fire.

```csharp
Fire fire = engine.Fire.Create(new FireCreateRequest(session));
engine.Fire.SetMatters(fire,
    FireMatters.Timber(WoodSlot, charSlot: CharSlot), FireMatters.Char(CharSlot),
    FireMatters.Cloth(CurtainSlot));
engine.Fire.SetPlaces(fire, house);                 // its heat and smoke go to engine.Smoke
engine.Fire.SetTorch(fire, TorchId, handPosition);  // each update it is held to something

// Each update: make the world what the fire says it is.
var edits = new List<VoxelEdit>();
engine.Fire.ReadChanges(fire).AddEdits(edits);
engine.Voxel.ApplyEdits(new(session, edits.ToArray()));
```

Time is the simulation's admitted time, run on a worker of the fire's own, so it
stops with the game. A call reads what the worker last finished. In the open, the
same seed, world and calls burn the same way. In a voxel place they burn nearly so:
the fire and the place's air run on two workers, and each reads what the other last
finished. A [replayed session](replay.md) burns exactly as the recorded one.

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

A **cover** lies on what is solid and burns before it: oil, straw, a carpet
(`Cover`), and the grass of open ground. The session's voxels know nothing of it.

## What lights it and puts it out

- **Torches** (`SetTorches`, by id) burn whatever they are held to until they are
  moved or taken away. A torch gives 3,000 watts.
- **Flares** (`Flare`) fill a box with flames at once: a fireball, a bottle that
  breaks.
- **Splashes** (`Wet`) put out the flames in a box and leave millimetres of water
  on what is there, up to what it holds. That has to dry before it catches.
- **Weather** (`SetWeather`): wind in the open, and rain on what lies open to the
  sky. Give a [voxel place](voxel-places.md#the-weather-outside) it burns in the
  same, for the draught in its rooms and what becomes of its smoke.

## What the product does

`ReadChanges` tells once of everything that caught, went out, charred, burnt away
or lost its cover. The fire goes on by itself; **the product makes its world so**.
`AddEdits` turns the changes to voxels into the edits. What those voxels held up is
the product's to let go of: find what hangs on nothing, take it out with
[`VoxelBodies.Detach`](voxel-bodies.md#out-of-a-scene-and-back) and it falls. A
voxel edited by the product, burning or not, is read again by itself.

What fire does to anyone is the product's too. `Sample` says for points whether
what is there burns, the warmth of its skin, how much flame goes through, and the
glare: 1,000 watts a square metre is a hot day's sun, 2,500 hurts within a
minute, 10,000 at once. `ReadBurning` lists everything on fire with its watts, for
flames, light and sound.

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

The Engine draws nothing of a fire by itself but the smoke in places. The
[demo](demos.md) `fire` ([csharp-fire](../fixtures/csharp-fire/README.md)) has a
house and a field, and shows one way to do the rest from `ReadBurning`: flames,
embers and smoke in the open from [particles](csharp-lifecycle.md#particle-bursts),
a light where most of the flames are, and charred looks for what is left.

## What it costs

Only chunks of 16 by 16 by 16 cells where something happens are stepped, ten times
a simulated second. A fire at rest (`AtRest`) takes no time. `Read` gives the
worker's time for a step and its load, seconds of work per simulated second. A
worker that cannot keep up drops time and counts it.

The demo at 1920 by 1080. The steps are a Ryzen AI Max+ 395's:

| | On fire | A step | Load | GPU, whole frame: Radeon 8060S | RTX 3080 |
| --- | --- | --- | --- | --- | --- |
| The house, 12.5 cm voxels, at rest | nothing | 0 | 0 | 1.2 ms | 0.4 ms |
| a bookcase burns | 200 voxels | 1.4 ms | 1 % | 2.1 ms | 1.6 ms |
| both floors burn | 2,000 voxels | 4.3 ms | 4 % | 1.8 ms | 1.4 ms |
| the floor has come down | 1,200 voxels | 3.9 ms | 4 % | 2.4 ms | 1.8 ms |
| The field, half-metre columns, at rest | nothing | 0 | 0 | 5.6 ms | 4.0 ms |
| a patch | 140 columns | 2.2 ms | 2 % | 7.0 ms | 5.9 ms |
| a wide front | 1,200 columns | 6.7 ms | 7 % | 7.9 ms | 8.4 ms |
| a front all round and the trees | 13,100 cells | 36 ms | 36 % | 9.0 ms | 9.8 ms |

The frame's part is the demo's own look: its particles, lamps and fog, and the
ground that is drawn again where it burnt. The table counts a frame that draws
ground again, and most don't: that is 3.3 ms of the RTX 3080's last two rows.
In a window of that size on a Ryzen 7 3700X and an RTX 3080 the field keeps 60 frames
a second with 4,300 cells on fire.

Give the flames of a wide fire one emitter over a
[list of places](csharp-lifecycle.md#particle-bursts), as the demo's field does:
`ReadBurning` is the list, and each place says how high its flames are. Every
living burst costs the renderer's thread time at each step, and thousands of single
sprites took a wide front to 20 frames a second.
