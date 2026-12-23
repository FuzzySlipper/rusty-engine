# C# forest

Package-consumer fixture for [vegetation fields](../../docs/vegetation-fields.md).
A wooded valley of four species (a broad oak, a tiered pine, a sparse birch and
a low shrub) standing on a [heightfield](../../docs/heightfield-terrain.md),
thousands of trees out to 2.5 km. Near trees draw as their own meshes, farther
ones as a lighter mesh, then as cards baked from them; their shadows come from
an opaque mesh and, far from the camera, cards facing the sun. Each tree can be
felled and stays felled. Every way of drawing them is behind the same views and
camera routes, so each can be held against the trees' own meshes.

```sh
RustyEngineFixtureSdkVersion=<version> RestoreAdditionalProjectSources=<feed> \
  rusty dev --project fixtures/csharp-forest/CsharpForest.csproj --live-debug --output window
```

| Key | Does |
| --- | --- |
| WASD, Shift, mouse | walk, run, look |
| 1 to 5 | hillside, stand, below, over, edge |
| 6 | the comparison plot |
| Q | walk from here |
| V | the next way of drawing: own meshes, the nearest baked view, by size |
| F | fell the tree ahead |

Live-debug commands:

- `forest.inspect` is read-only: the view, how trees are drawn, the field.
- `forest.view hillside|stand|below|over|edge|species|walker`.
- `forest.round <azimuth> <elevation> <metres>` looks at the comparison plot.
  Rows are the species; columns their own mesh, the lighter mesh, `Near`,
  `Standard` and `Far` cards and the nearest view alone.
- `forest.route pan|walk|fly|turn|approach|none` moves the camera, and
  `forest.at <seconds>` holds it at one moment of the route, the same place
  every time.
- `forest.detail Meshes|NearestView|Sizes`, `forest.sizes <lighter> <cards>
  <far cards> near|standard|far` (pixels high in a 1080-line view) and
  `forest.casting None|AsDrawn|BySize`.
- `forest.plant <metres between trees> <reach>`, `forest.show true|false`.
- `forest.sun <elevation> <azimuth>` and `forest.wind <strength>` (0 holds the
  trees still).
- `forest.smooth Off|Msaa2|Msaa4|Temporal|Dlss`.
- `forest.fell <metres ahead> <radius>` (radius 0: the tree nearest the middle
  of the view), and `forest.restore`.
- `forest.roots` measures the trees' feet against the drawn ground.

`content/` is written by `python3 generate-trees.py` (numpy and Pillow). The
renderer's `forest_cards` example measures the same meshes and cards against
each other without the product.
