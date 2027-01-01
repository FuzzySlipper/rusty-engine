# C# cube objects

A timbered house of 6.25 cm voxels with sixty-eight things in it of nineteen kinds:
tables, chairs, vases, lamps, bookcases, barrels, crates, a clock, a kennel. Most were drawn for the
Voxel Lab, and all are of cubes of their own size, 2.5 or 3 cm wide. They are
[cube objects](../../docs/cube-objects.md): they lie asleep until something touches them,
and then tip, break, burn and fall. The kennel's roof, the lid of the chest and the seats of
the chairs have [slopes](../../docs/cube-objects.md#slopes).

```sh
rusty demo objects
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | walk; faster; look. Walking into things pushes them |
| left button | shoot |
| right button | kick |
| E | a hand: it pulls a door or a lid open |
| O, F | spill oil ahead; hold a flame there |
| B | 350 g of TNT ahead |
| K, L | save the house and everything in it; put it back |
| 1 to 7, 0 | views; the walker's eyes |
| H | the show |
| R | start over |

In the show the things on a shelf are shot, and the poster and the painting over it. A
table loses its legs and tips with all that is on it, a walker kicks a chair to pieces and
runs into a stool with a vase on it, a cupboard opens, charges at the posts bring down the
loft and its furniture, and a bookcase burns with its books.

| File | Has |
| --- | --- |
| `Room.cs` | what this is about: the world, the upkeep, the cube objects, shots, kicks, fire and saves |
| `Furniture.cs` | which thing stands where |
| `House.cs` | the voxels of the house and what changed of them, for a save |
| `Palette.cs` | what each material is: its picture, relief, weight, fuel, sound and what breaks it |
| `Walker.cs` | someone on foot who pushes what they walk into |
| `Product.cs` | keys, views, lights and the show |
| `models/` | the drawings, as the Voxel Lab opens them |
| `content/pictures/` | the paintings, the poster, the labels and the clock's dial, made for this |

The packed models in `content/objects/` are made from the drawings:

```sh
rusty asset cube-objects models/furniture.json --output content/objects
```

The surfaces' textures are copied from the [cube world](../csharp-cube-look/README.md) and
the sky from the [burning house](../csharp-fire/README.md) as the demo is built.

Live-debug commands: `objects.play`, `objects.reset`,
`objects.view <room|table|shelf|loft|corner|above|pictures|walker>`,
`objects.stand <x> <z> <atX> <atY> <atZ>`, `objects.shoot <x> <y> <z>`,
`objects.light <x> <y> <z>`, `objects.douse`, `objects.charge <kilograms> <x> <y> <z>`,
`objects.awake <bool>`, `objects.clear`, `objects.save`, `objects.load` and the read-only `objects.inspect`,
which gives how many things are whole, what is awake, and what it costs.
