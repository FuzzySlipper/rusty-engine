# C# blast

A house of stone, brick, boards and glass to set [charges](../../docs/blast.md)
off in. A store with crates and casks, behind a brick wall with a door in it a
hall with a pillar, and behind boards a pantry where straw burns. Four dummies
stand in it: beside the powder, in the open before the door, behind the pillar,
and in the pantry.
The front is cut open; what closes it is not drawn.

```sh
rusty demo blast
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | walk or run, or fly about from a fixed view |
| left button, G | throw a grenade: 200 g of TNT and a fuse |
| E | a kilogram of TNT where one looks |
| B, N | one kilogram, or six, where the store's powder stands |
| T | the world's time: whole, a tenth, a thirtieth |
| P | the pressure at chest height as colours, with the roof off |
| 1 to 6, Q | the front, the store, the hall, outside at the back, above, along the rooms; a person's eyes |
| H | the show: one kilogram from the front, from outside and from above, then six |
| R | start over |

The front is the Engine's (`engine.Blast` over an `engine.VoxelPlace`, in `House.cs`):
how it runs from room to room, what gives way and how fast that flies, and what it does
by itself to the loose things, to the smoke and to the burning straw. The bang is the
Engine's too, muffled behind walls and slowed down with the world's time. The product
says what glass, boards and brick stand, and does with what broke what a game would:
throws planks and bricks as bodies. The SDK's
[`VoxelUpkeep`](../../docs/voxel-bodies.md#kept-up-with-fire-blasts-and-edits) takes it
out of the walls, has the voxels fly off as cubes (`Debris`), in the dust of a
`BlastPresentation`, and lets fall what hangs on nothing any more. `Throws` is 3, so that
things fly as one is used to from films; at 1 they go as they really would. A house
built while the pressure is shown has its air in cells of 0.25 m, half the Engine's:
they show the front better, and keep up only when time goes slowly.

What a blast does to the dummies is the product's too: `Someone` in `Things.cs`
judges by the highest pressure and by the wind, which a `BlastExposure` keeps for
each. The person who walks about is pushed by one too, in `Person.cs`, and sees
white for a while. The lamps go out where the wind was strong enough (`Sample`).

The readout gives what came to each person, the pressure in the rooms, and what
the blast costs. The pictures are copied from the [burning
house](../csharp-fire/README.md), the [city](../csharp-city/README.md) and the
[voyage](../csharp-voyage/README.md) as the demo is built.

Live-debug commands: `blast.play`, `blast.reset`, `blast.powder <kilograms>`,
`blast.at <kilograms> <x> <y> <z>`, `blast.grenade`,
`blast.view <front|store|hall|outside|above|rooms|person>`, `blast.map <bool>`,
`blast.rate <0 to 1>` and the read-only `blast.inspect`, which gives what came to
each person and room, what broke, the smoke, and what it costs.
