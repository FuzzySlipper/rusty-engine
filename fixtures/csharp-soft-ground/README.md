# C# soft ground

Ground that takes marks with [`engine.GroundMarks`](../../docs/ground-marks.md). A
man, and a horse with a cart, go through a snowfield, across a wet lane and over a
beach. Boots, hooves and wheels go in as deep as each ground lets them, the snow
fills their marks when it falls, crates thrown into it leave where they lay, and you
can walk after them.

```sh
rusty demo soft-ground
```

| Key | Does |
| --- | --- |
| 1 to 4 | behind the man, low beside his way, beside the cart, over both |
| WASD, Shift, mouse | fly, faster, look |
| E | on foot, or flying again |
| left button | throw a crate |
| F | snow falls, or stops |
| P | the walkers stand, or go on |
| R | untrodden ground |

`Tracks.cs` is what a product does to have marks: it says how the three grounds are,
presses each foot once as it comes down and each wheel from where it was, and throws
up as much snow and mud as the press says it moved. `Land.cs` says which layers of
the ground are soft. `Walkers.cs` says how far everyone sinks (`Sinks`), and lets
them stand that much lower. `Crates.cs` presses rigid bodies in where they touch
down. On foot, `Product.Stride` makes deep snow slow, and a trodden path fast again.

Live-debug commands: `soft.view <follow|low|cart|above>`, `soft.go <man metres>
<horse metres>`, `soft.walk <true|false>`, `soft.afoot <true|false>`,
`soft.snow <true|false>`, `soft.fill <ground> <metres>`, `soft.drop <x> <z>
<metres>`, `soft.save`, `soft.load`, `soft.reset` and the read-only `soft.inspect`.

`Grass.cs` grows the grass on both edges of the lane, which is trodden down with the
ground. `generate-textures.py` makes the pictures.
