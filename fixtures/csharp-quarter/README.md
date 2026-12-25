# C# quarter

A quarter of a town by its canal, 48 by 40 m in voxels of an eighth of a metre, in
which the Engine's systems run at once and act on each other:
[fire](../../docs/fire.md), [smoke](../../docs/voxel-places.md), [blasts](../../docs/blast.md) and
[water](../../docs/place-water.md) in one place that covers all of it,
[voxel bodies](../../docs/voxel-bodies.md) and loose things, rain, wind and storm,
and a [crowd](../../docs/crowds.md) of a hundred people who live there and flee.

```sh
rusty demo quarter
```

A workshop keeps lamp oil on its shelves and five kegs of powder in its cellar. The
tavern beside it has a cellar below the canal's water, with an arch between the two
that was once bricked up. There are a timber warehouse, a tower, a dry dock behind a
sluice, and a trail of powder that a leaking keg left behind it.

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | fly, or walk as the visitor; faster; look |
| Q, 1 to 0 | the visitor's eyes, and fixed views |
| left button | shoot a hole |
| right button | hold a torch to what is ahead |
| G | throw a grenade |
| O | spill lamp oil |
| E | open or shut the door ahead |
| F | light the trail of powder |
| U | open or shut the sluice |
| B | ring the bell |
| K | the lamp in the warehouse falls |
| L | lightning strikes ahead |
| P, V, N | rain, wind, night |
| H | the show |
| R | start over |

In the show a lamp falls and later the weather turns. Everything between comes of
that, and the camera waits for it.

## What is the product's to do

The place's own systems act on each other by themselves: a fire heats the air and
smokes, and smoke chokes it; a blast throws smoke, water, bodies and voxels, and a
gust of it blows flames out; wind carries smoke, and water floats what is loose. What
the product passes on is in these files:

- `Quarter.cs`: burnt and broken voxels out of the session and what hangs on nothing
  into bodies, which the SDK's
  [`VoxelUpkeep`](../../docs/voxel-bodies.md#kept-up-with-fire-blasts-and-edits) does,
  the doors as solids of the place, and the wind and rain to the place, which its fire
  takes them from.
- `Materials.cs`: what each material is to the fire, the blasts, the heat, the ear and the shocks, in one table.
- `Things.cs`: powder that goes off by fire or by a blast, and not once it has been under water.
- `Folk.cs`: what people notice (smoke, glare, water, a bang as loud as it gets to
  them) and do about it: running for the ways out, being thrown, swimming. The crowd
  finds them the way that does not burn.
- `Sky.cs`: rain, wetness and clouds.
- `Sounds.cs`: which voxels sound as what, and then `engine.Impacts` makes the sound of
  all that falls and breaks, as `engine.Blast` does of what goes off. The fire and the
  rain are clips of its own (`generate-sounds.py` computes them).

`Clock.cs` times those parts of the update.

The SDK draws the fire (`FirePresentation`), the flash and dust of a blast
(`BlastPresentation`), spray (`WaterPresentation`) and smoke that has left the place
(`SmokePresentation`).

Live-debug commands: `quarter.show <true|false>`, `quarter.reset`,
`quarter.view <name>`, `quarter.eye <x y z> <x y z>`, `quarter.stand <x> <y> <z>`,
`quarter.night <true|false>`, `quarter.weather <m/s> <degrees> <mm/h>`,
`quarter.lamp`, `quarter.fuse`, `quarter.torch <x> <y> <z> <watts>`,
`quarter.blast <kg> <x> <y> <z>`, `quarter.sluice <true|false>`,
`quarter.door <name> <true|false>`, `quarter.lightning <x> <z>`,
`quarter.alarm <true|false>`, `quarter.without <parts>` to see what one costs, and the
read-only `quarter.inspect`, `quarter.parts`, `quarter.people <n>`, `quarter.ways` and
`quarter.count`.
