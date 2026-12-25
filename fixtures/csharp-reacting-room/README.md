# C# reacting room

One room of brick, glass, wood and iron that burns, floods and blows up, with as little
game round it as will do. `Room.cs` is the example of
[a world that reacts](../../docs/reacting-worlds.md): it makes the voxels, the place, the
smoke, water, fire, blasts and sounds, tells each what the materials are, and makes the
room what they say it became. `Product.cs` has the camera, the keys and the pictures.

```sh
rusty demo reacting-room
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | fly; faster; look |
| O | spill oil ahead |
| left button | hold a flame to what is ahead |
| B | 300 g of TNT there |
| F | a burst main under the ceiling, on or off |
| E | the door |
| K | a storm outside |
| 1, 2, 3 | from the front, inside, from above |
| H | the show: a fire, a flood behind a shut door, a charge, and a storm |
| J | the same fire with the door shut |
| L | a flood with the door shut, until the window gives way to it |
| R | start over |

In the show, oil in the corner is lit and the fire climbs the panels and goes through
the roof. The door shuts and the main bursts: water puts out what it reaches, and the
table floats. The charge breaks the window and a part of the roof, smoke and water leave
by them, and then it rains in.

The pictures are copied from the [burning house](../csharp-fire/README.md), the
[city](../csharp-city/README.md) and the [river](../csharp-water-field/README.md) as the
demo is built.

Live-debug commands: `room.play`, `room.shut`, `room.flood`, `room.reset`, `room.view <front|inside|above>`,
`room.spill <x> <y> <z>`, `room.light <x> <y> <z>`, `room.douse`,
`room.charge <kilograms> <x> <y> <z>`, `room.main <bool>`, `room.door <bool>`,
`room.storm <bool>` and the read-only `room.inspect`, which gives what burns, smokes,
floods and flies, what someone in the middle feels, and what it costs.
