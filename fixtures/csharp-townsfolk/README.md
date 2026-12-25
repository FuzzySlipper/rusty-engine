# C# townsfolk

The town of [the city demo](../csharp-city/README.md) with people in it: they
walk its streets and talk in its market, six figures between them, each a cloud
of Gaussian splats over a skinned mesh
([splat characters](../../docs/splat-characters.md)).

It stands in for the townspeople of Rusty Dagger. The shape of the crowd is
Dagger's (the code names the source); the figures are this repository's own,
made by `generate-people.py`: no character of any game is here.

```bash
rusty demo townsfolk
```

| Key | Does |
| --- | --- |
| W, A, S, D, shift, mouse | walk, run, look; nothing stops you |
| 1, 2, 3 | the market, the six close up, the market from above |
| P | walk through the town, 98 seconds |
| T | day or night |
| G | the people on pixel blocks of 2 or 4, or smooth |
| C | twice as many people: 64, 128, 256, then 16 |
| L | leave the town, or come back |

What costs what:

- **A figure** is 7,500 Gaussians and a mesh of some 1,500 triangles, posed on
  the GPU from 17 joints. The mesh fills what the splats leave open and casts
  the shadow.
- **The pixel grid** gives every group of figures that overlap on the screen a
  layer of its own. Before `b6a881fa7` (#11253) every such layer had the size of
  the view, and the market's crowd hung a card of 16 GB: play only
  `townsfolk/six` on a pair older than that.
- **Coming and going** (`Crowd.Follow`). Only people within 120 m exist, so a
  walk makes and drops their instances.
- **Leaving and entering** lets everything go and opens it again. Entering
  opens it [deferred](../../docs/csharp-product-project.md#deferred-textures-and-meshes)
  (`Product.Enter`) and shows the town in the first update in which all of it
  is ready (`Product.Show`). The play
  `townsfolk/trips` does it for sixteen visits, and its
  [report](../../docs/demos.md#comparing-two-engine-versions) gives the memory
  held at each. It grows over the first ten or so and should then stay: a town
  that kept its houses held 1.3 GiB more of the card by the last.

Live-debug commands:

- `folk.inspect` is read-only: how many people there are and how many are near,
  how often one arrived, and how they are drawn.
- `folk.view market|row|far`, `folk.walk`, `folk.night true|false`.
- `folk.leave` and `folk.enter`.
- `folk.count <0 to 256>`, `folk.grid <0 to 16>` (0 is smooth) and
  `folk.lit true|false`.

`generate-people.py` writes the figures and the clips they walk, stand and talk
with. The town's code and textures are the city's, taken at the build.
