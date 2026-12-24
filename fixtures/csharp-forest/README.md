# C# forest

Package-consumer fixture for [vegetation fields](../../docs/vegetation-fields.md).
A wooded valley of four species (a broad oak, a tiered pine, a sparse birch and
a low shrub) standing on a [heightfield](../../docs/heightfield-terrain.md),
thousands of trees out to 2.5 km. Near trees draw as their own meshes, farther
ones as a lighter mesh, then as cards baked from them; their shadows come from
an opaque mesh and, far from the camera, cards facing the sun. Each tree can be
felled and stays felled. Every way of drawing them is behind the same views and
camera routes, so each can be held against the trees' own meshes.

```bash
rusty demo forest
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
- `forest.view hillside|stand|below|over|edge|glade|species|walker`.
- `forest.round <azimuth> <elevation> <metres>` looks at the comparison plot.
  Rows are the species; columns their own mesh, the lighter mesh, `Near`,
  `Standard` and `Far` cards and the nearest view alone.
- `forest.route pan|walk|fly|turn|approach|none` moves the camera, and
  `forest.at <seconds>` holds it at one moment of the route, the same place
  every time.
- `forest.tree <row> <column> <height> <azimuth> <elevation> <metres>` looks at
  one tree of the plot.
- `forest.trees Stylised|Film` changes what the woods are made of (below), and
  `forest.lighten <row> <leaves> <branches>` makes one species' lighter mesh
  again, of those shares of its triangles (a film tree has its own).
- `forest.detail Meshes|NearestView|Sizes`, `forest.sizes <closer lighter>
  <lighter> <cards> <far cards> near|standard|far` (pixels high in a 1080-line
  view) and `forest.casting None|AsDrawn|BySize <texels>` (a tree of no more texels
  high in a shadow map than that casts as cards). The film trees have a closer
  lighter mesh, a quarter of their leaves, in the place of the far cards, since
  a layer has three levels at most; it is 0, none, for the stylised ones.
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

## Film trees

`forest.trees Film` plants the same woods with trees modelled for films: a tall
fir (4.2 million triangles), a fir (2.3), a jacaranda (3.7) and a
sapling (2.1). They are there to find where a forest breaks down when its trees
are far heavier than a game's. No way of drawing shows one farther than 40 m
as its own mesh (`Meshes` and `NearestView` go on with cards there), since the
whole forest as meshes would be hundreds of billions of triangles. They need files that git does not hold: about
1 GB of sources from [Poly Haven](https://polyhaven.com), which publishes them
under CC0, turned into about 1.3 GB of the fixture's own: each tree as a
[binary static mesh](../../docs/csharp-product-project.md#binary-static-meshes)
and, beside it, the lighter ones the woods draw of it.

```bash
python3 fixtures/csharp-forest/fetch-trees.py ~/film-trees
python3 fixtures/csharp-forest/convert-trees.py ~/film-trees
```

The second needs numpy, scipy and Pillow, and the `rusty` command, whose
`asset lighten` makes the lighter meshes. The game opens them all deferred, so
none of them holds an update. The renderer's `forest_cards` example
reads the results too, when a species is named: `--species fir`.
