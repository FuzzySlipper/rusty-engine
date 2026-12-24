# Vegetation fields

`engine.Vegetation` grows grass, plants and placed things such as trees over
ground the product samples, in square tiles about a camera. The product
decides what grows where: ground classes, cover, densities and its own
placement records. The Engine keeps the tiles resident about the focus,
places each layer's copies on worker threads within budgets, and draws them as
retained instanced scatter patches. Nothing here needs voxel or collision
residency: a field grows as far over distant heightfield ground as over
walking ground. A layer may still have its nearest copies collide
([Colliders](#colliders)).

```csharp
using Rusty.Engine.VegetationTiles;

VegetationField field = engine.Vegetation.Create(new VegetationFieldCreateRequest(
    default, TileSize: 32, TileCells: 16, VegetationFocus.Following(camera)));
engine.Vegetation.SetLayer(new VegetationLayerRequest(field, Layer: 1, grassLook, grassMaterial,
    Density: 2.5f, Reach: 256) with { Grounds = VegetationLayerRequest.Ground(0), Seed = 100 });
var streamer = new VegetationStreamer(engine.Vegetation, field, new MyGround(), beforeCommit: MaskEdits);
// Each update:
streamer.Update();
```

`fixtures/csharp-forest` grows a wooded valley of four species at every level
below, beside a plot that compares them. `fixtures/csharp-heightfield` grows grass and trees over its hills with two
fields that hand over to each other (`vegetation.inspect`,
`vegetation.tune <density> <reach>`, `vegetation.invalidate <metres>`).

## Fields and tiles

A field covers a spatial session's world (`default`: the scene's own space)
in square tiles of `TileSize` metres, each sampled `TileCells` cells a side
(1 to 256). With a session, the field's root stands at the world's origin in
that session's frame and follows every world-origin rebase. Tile x and z are
world metres, and a tile's first vertex stands at a multiple of `TileSize`.
(`Origin` moves the root from there, and `Scale` makes a field unit other
than a metre; both are for the backdrop, below.)

`VegetationFocus.Following(camera)` centres the tiles on where that camera
stands, measured as each call finishes; `VegetationFocus.At(x, y, z)` on a
world point, which `SetFocus` moves. A tile is wanted while its nearest point
lies within the farthest layer's reach of the focus, horizontally, widened by
a sixteenth of a tile (see "Choosing again" below), and kept to 1.1 times that,
so a focus wavering on the edge samples nothing twice.

A product may make several fields. One lattice rarely suits every distance:
a fine one near the walking ground and a coarse one matching a distant
heightfield ring are two fields, and their layers hand over (below). A layer
seen from much farther than the rest also belongs in a field of its own with
larger tiles: the farthest reach decides how many tiles a field holds, and each
change of the field chooses among all of them again. Trees at 1,500 m in a
grass field of 8 m tiles make it hold some 50,000, and an update that samples
a few of them again then takes tens of milliseconds. A field
can also grow in the backdrop, over a backdrop heightfield (below).

`SetVisible(new(field, false))` stops drawing a field, shadows included,
for instance while the player is away in a separate space whose world
should not show. A hidden field keeps its tiles and patches and holds its
focus where it was, asking for and placing nothing new as its camera moves;
`SetVisible(new(field, true))` draws them again at once. The readout's
`Visible` says which.

## In the backdrop

A field made with `Layer = RenderLayer.Backdrop` grows in the
[backdrop](skies.md#the-backdrop), standing as a
[backdrop heightfield](heightfield-terrain.md#drawing) does: its point
(0, 0, 0) at `Origin` in the backdrop, one of its units spanning `Scale`
backdrop units. Everything the field takes or reports is in its own units:
tile size, focus, records, reach, fades, level starts, thinning distances and
a sprite's size. Grown over ground sampled in metres at 1:1000, a field takes
`Scale` 0.001 and stays in metres, so its layers read as a scene field's
would.

```csharp
VegetationField far = engine.Vegetation.Create(new VegetationFieldCreateRequest(
    default, TileSize: 256, TileCells: 8, VegetationFocus.Following(camera))
    with { Layer = RenderLayer.Backdrop, Origin = farGroundOrigin, Scale = 0.001f });
engine.Vegetation.SetLayer(new VegetationLayerRequest(far, Layer: 3, tree.Look,
    default(OptionalMaterial), Density: 0.002f, Reach: 20_000)
    with { Near = 3_000, NearFade = 300, Fade = 2_000 });
```

- **Focus.** `VegetationFocus.Following(camera)` measures where the camera
  stands in the backdrop under its view's link, again every call, so the tiles
  follow a world-origin rebase and a link change as the backdrop does.
  `VegetationFocus.At` takes a point of the field.
- **Sampling.** Tiles are asked for in field units: sample the far ground the
  backdrop heightfield draws, at the same points, and copies stand on its
  triangles when the lattices match.
- **Drawing.** Copies draw in the backdrop's pass, depth-tested against the
  backdrop heightfield, so a ridge hides what stands behind it. Fog reaches
  them at their world-equivalent distance, and the world draws over them.
  Sprite layers (`VegetationSprite`, either `BillboardMode`, `AuthoredFacing`,
  `Mask`) work as in the scene. Wind leans a copy by its height as in the
  scene, and its flutter is world-sized.
- **Handover.** A scene field's layer fading out at the near ground's edge
  hands over one for one to a backdrop layer of the same key, seed and
  density, as between scene fields, when a field metre is a world metre:
  `Scale` times the link's `Scale` is 1, and `Origin` is where the world's
  origin stands in the backdrop.
- **Selection.** Backdrop copies are selected copy by copy as the scene's
  are, from the backdrop camera: levels, crossfades, thinning and its
  scale-up, fades and the view test all apply, measured in field units. The
  backdrop's selection takes the instance room the world's leaves and has a
  GPU pass of its own, `backdrop-scatter-select`; `gpu.scatterSelection`
  stays the world's.
- **What it leaves out.** Occlusion culling does not test backdrop copies,
  and shadows from them are not supported: leave `CastsShadows` off. A
  scene layer's copies cast as far as the shadow cascades reach
  ([casters](#levels-of-detail-and-thinning)), which is the light's own setting.

## Sampling

`ReadRequests` lists the wanted tiles without current samples, nearest the
focus first. A `VegetationTileRequest` gives the tile's column and row, its
first vertex (`OriginX`, `OriginZ`), `CellSize`, `TileCells` and a
`Revision`. `CommitTile` takes, as [heightfield tiles](heightfield-terrain.md#sampling)
are sampled:

- `Heights`: `(TileCells + 3)²` world heights from vertex (−1, −1), x
  fastest; NaN is no ground. The extra ring gives normals that match across
  tile edges.
- `Grounds`: a ground class (0 to 63) per vertex, `(TileCells + 1)²`; class 0
  when empty. A class past 63 is no layer's ground.
- `Cover`: a weight 0 to 1 per vertex, `(TileCells + 1)²`: the share of every
  layer's spots kept there (1 when empty). It thins a biome edge or a trodden
  yard without a hard line.
- `Records`: things the product places itself: a layer, x and z from the
  tile's origin, the world y, a yaw and a scale. Precomputed world-generation
  tiles stream through here, read when their tile is asked for and never all
  held at once.

Requests are trusted. A field's tiles and scale, a layer and a tile's samples
are refused (`CSHARP_VEGETATION`) only where placing them would not end, a
stream would be read past its end, or a copy would be drawn with a non-finite
value: a tile size that is not finite and above 0, a density above 64 copies
a square metre, an infinite reach, a fade, near band, level start, level band,
thinning distance or share, scale, tint or alignment that is not finite,
heights, grounds or cover of another count, an infinite height, or a record
that is not finite. Anything else out of range is drawn as given and warned
of once in the runtime diagnostics with the same code: a field scale not
above 0, a tile size past the largest f32 (its tiles and copies stand no
farther than that), a negative density, fades and near bands that do not
fit the reach, a reach past 128 tiles (tiles stand that far), a density
placing more than 1024 spots along a tile (its spots are spaced that wide),
a scale or tint out of order or not above 0, a slope or alignment out of
range, levels or thinning out of order or past their counts (the renderer
reads the first three and four), a collider that is not finite and above
0, and a record of no scale. A copy whose collider would have no size
(a zero or non-finite collider, copy or field scale) stands as no collider.

Samples for a revision that is no longer the tile's are ignored
(`Accepted: false`). `Invalidate(rectangle)` asks again for every held tile
overlapping it: an edit or a moved sink. Each keeps drawing
its copies until its new samples land, and only those tiles are placed again
(`InvalidatedTiles`, `ReplacedPatches`).

## Felling and clearing

`RemoveCopies(new VegetationCopiesRequest(field, layer, x, z, radius))` takes
away the layer's copies whose foot is within `radius` of the point, in the
field's metres, and gives those that stood there: position, turn, scale and
tint, for the falling tree, stump or cut stalk the product puts in their
place. A few centimetres about a copy's foot names one tree; a wider radius
clears a plot.

- They are gone from the frame the call draws, at every level of detail, with
  their shadows, whether or not workers are busy. The colliders go in a
  [deferred batch](#colliders): a body made in the old trunk's place before
  that installs is held by it. Create the falling tree's body on a later
  update, once `ReadCollisionResidency` has no `PendingBatches`, and call
  `BindWorldCollision` before it first steps. How many updates that takes
  depends on the machine: where a scene must play the same again, let the
  tree stand for a fixed game time first, longer than the batch takes
  ([csharp-coastline](../fixtures/csharp-coastline/README.md) waits 0.6 s).
- The field holds each removal. Its tiles may be sampled again, leave reach
  and come back, or the layer be set anew with other levels: nothing of that
  layer grows there. Other layers do.
- `RestoreCopies` with the same request undoes the removals made about points
  within its radius.
- Save the points with the product's own state and make the removals again on
  load, before the tiles are sampled or after.

A removal places the tile layer it touches again within the call and uploads
its patch: keep the tiles of a layer of a hundred thousand blades small if
they are cut by the stroke.

**`VegetationStreamer`** (`Rusty.Engine.VegetationTiles`) samples requested
tiles with an `IVegetationSampler` on the thread pool, at most twice the
processors at once, and commits at most `commitsPerUpdate` (16) finished ones
an update. The sampler runs on workers: it reads only product data nothing
changes under it and calls no Engine service ([call
affinity](world-streaming-contract.md#engine-call-affinity)). The
optional `beforeCommit` runs on the update's thread just before each commit,
where the product may read state its workers may not, such as player edits:
zero `Cover` where a pit was dug, set a class where a floor was built.

## Where copies stand

A layer's spots come from the absolute jittered grid voxel scatter uses
([scatter](smooth-voxel-surfaces.md#scatter)): one candidate a cell of
`1 / √Density` metres, drawn from the cell and the layer's key and seed. A spot
grows where its tile's surface is no steeper than `SlopeLimitDegrees`, the
nearest vertex's class has its bit in `Grounds`, and the nearest vertex's
cover keeps it. Its height is the surface a heightfield of the same lattice
draws, each cell split along the diagonal whose ends are nearer in height,
so copies on a lattice matching a heightfield ring stand exactly on its
triangles. A finer vegetation lattice than the drawn ground stands on the
sampled ground instead: sample what the product draws there.

Each copy is turned at random about the vertical, leaned `Align` of the way
onto the ground's normal, scaled between `ScaleMin` and `ScaleMax` and tinted
between `TintLow` and `TintHigh`. A record keeps its own yaw and scale.

## Sprites

A layer or a level can draw a sprite atlas frame as a billboard: a flat that
stands upright at its copy's origin and turns about the vertical to face the
camera, so it never goes edge-on as a mesh or an impostor would. It turns as an
[upright sprite](csharp-capabilities.md#upright-sprites) does: toward the
camera's position (`BillboardMode.Cylindrical`, the default), or against the
camera's heading (`BillboardMode.CylindricalView`), so walking past a copy
does not turn it.

```csharp
using VegetationSprite flower = new(engine, atlasTexture, frameUvMin, frameUvMax,
    size: new(1, 2), pivot: new(.5f, 0), material with { AuthoredFacing = .3f },
    BillboardMode.CylindricalView);
engine.Vegetation.SetLayer(new VegetationLayerRequest(field, Layer: 3, flower.Look,
    default(OptionalMaterial), Density: .3f, Reach: 3000) with { Fade = 400 });
```

- **Everything a mesh copy takes.** `Look` is an ordinary mesh appearance, so
  spots, `Records`, `Fade`, `Near`, thinning, handover between fields and levels,
  budgets and the renderer's per-copy selection work as above. `VegetationLod.Mesh(flower.Look,
  start)` makes it a farther level of a mesh, which is the way to go from a mesh
  tree to a flat. A copy's scale and tint apply; `Align` does not, since a
  billboard always stands upright. Its random yaw counts only by the material's
  `AuthoredFacing`, the share of it the copy keeps, so copies need not all
  share one facing.
- **Material.** `SpriteMaterialDescriptor` gives the lighting, alpha mode,
  emission and wind, in every mode a sprite has, and a copy lights as the same
  sprite does. `Mask` and `Opaque` copies write depth and draw in the world pass,
  so they hide what stands behind them and fog reaches them by their depth. A
  `Blend` copy writes no depth and draws through no per-copy selection (the
  selection's copies are opaque), so its thinning and level crossfades do not
  apply and a patch's copies are not sorted: keep it for a few, near. Additive
  blending, softness and a tint mask are refused. `WindBend` leans it as a
  sprite's does, and `WindWholeTexels` steps its rows in whole texels with the
  bottom row planted.
- **Size.** `size` and `pivot` place the quad about the copy's origin; keep the
  pivot on the frame's centre line so the quad turns about its middle, which the
  selection's bounds expect.
- **Shadows.** A billboard casts none, whatever `CastsShadows` says, so leave it
  off: asked for, it still counts as a caster and redraws the shadow maps while
  the eye moves. Ray-traced passes do not see it either.
- **At a distance.** A masked frame only a pixel or two wide shimmers: nearest
  sampling lands on different texels from frame to frame, and the copy pops
  between covering a pixel and not. Multisampling softens that but does not
  hold it. Two things do: open the atlas with mipmaps (`NearestMipmapped`), whose
  alpha averages down, and let a layer's thinning trade far copies for larger
  ones (`maxScale`), so fewer copies stay wider than a pixel or two.

## Layers, reach and handover

`SetLayer` names a layer within its field; setting the key again replaces it
and its copies are placed again as calls allow, drawing as they were until
then. Copies stand on tiles within `Reach` metres of the focus and shrink into
their spots over its last `Fade` metres. Nearer than `Near` they are not
drawn, growing back over the next `NearFade` metres; a tile wholly nearer than
`Near` is not placed at all. Distances are 3D from the camera to each copy.

The same spots grow wherever a layer of the same key, seed and density grows:
in another field, or as a voxel scene scatter of the same key. So a near
source fading out over a band and a farther layer whose near band is that band
hand their copies over one for one, with nothing doubled and no bare ring.
For a voxel scatter of radius `R` and fade `f`, set the layer's `Near` to
`R − f` and `NearFade` to `f`; for a nearer field's layer of reach `R` and
fade `f`, the same.

## Levels of detail and thinning

`SetLayerDetail(new VegetationLayerDetailRequest(field, layer, lods, lodBand,
thinning, maxScale))` gives a set layer up to three farther levels and its
thinning; setting the layer again keeps them.

- **Levels.** `VegetationLod.Mesh(appearance, start)`: from `start` metres a
  copy draws that mesh in place of the level before.
  `VegetationLod.MeshAt(appearance, size)` (and `ImpostorAt`) starts instead
  where a copy has shrunk to `size`, the share of the view's height that its
  reach from its foot fills: 0.06 is a tree 65 pixels high in a 1080-pixel
  view (`VegetationLod.Shown(65, 1080)`). It follows each copy's own scale and
  the camera's field of view, a zoom or a parallel view included, and not the
  output's resolution, so a change of resolution changes no level. A layer may
  mix both kinds, in the order they are reached. Within `lodBand` metres
  before the start (or the last `LodSizeBand` share of the size, a quarter
  unless set), it draws at both levels, which share each pixel's samples
  by an ordered dither (complementary, so no pixel is covered twice; under a
  temporal stage it turns from frame to frame, and the two levels blend). No
  level shrinks or fades into the ground. A level's appearance and material
  are held while the layer grows them. A `default` material (also the
  layer's own) draws each mesh slot with the mesh's own material, so a tree's
  bark and leaves keep theirs.
- **Cards.** `VegetationLod.ImpostorOf(appearance, start, cards)`: from
  `start`, a copy draws as its outline facing the camera, which shows the mesh
  from the views the renderer bakes of it. `VegetationCards` says how: `Views` a
  side of a grid of directions around the mesh, `Texels` a side of a view,
  and how many degrees below level the lowest views look up from
  (`LowestElevation`: a camera on a slope below a crown needs them). `Blend`
  mixes the three views around the eye's direction, each looked up where the
  mesh's baked depth puts it, so a copy turns smoothly as the camera moves;
  without it the nearest view alone is read, and a copy steps from view to
  view. `Depth` writes the mesh's depth instead of the card's, for cards near
  enough that where they meet the ground shows. `Standard` (12 views of 64
  texels), `Near` (16 of 96, with depth) and `Far` (8 of 64) are the measured
  choices; for the same memory more views do better than sharper ones.
  - *The leaves' texture.* Its smaller levels count colour by alpha, so what
    is behind the leaves does not tint a tree with distance. Close up a
    leaf's edge still blends with it: run the leaves' colour on past their
    edges, as `fixtures/csharp-forest/convert-trees.py` (`bled`) does.
    Needles modelled one by one and thinner than a pixel take the colour of
    whatever lies beside them in the map, so a conifer drawn small as its own
    mesh turns browner and thinner if that is its bark: give needles a map of
    their own, or leave a wide green border around them. Its cards keep the
    needles' colour either way.
  - *What is baked.* Colour and coverage, normals (normal maps included),
    how much light its leaves let through, roughness, occlusion and depth, so
    a card is lit as its mesh is, from behind too, and leans or bows in the
    wind with it; it does not flutter. Each view has its own smaller levels that keep
    its coverage, and shares no texel with its neighbours.
  - *Memory.* `Views` × `Texels`, squared, × 16 bytes, once for each
    distinct mesh and set of materials, however many copies draw it. The
    atlases are derived from the mesh and its materials alone and are not
    saved.
  - *Time.* A bake is spread over frames, a millisecond of GPU time each or a
    tenth of the frame before where that is more, the smallest cards first
    and one view a frame at least: a view costs what its mesh's triangles do.
    Until it is done, copies at the level draw the mesh level before
    it, up to a hundred million triangles over every patch, counted whether
    in view or not; the patches past that draw nothing there. After a mesh or
    material is defined anew, the cards baked before go on drawing until the
    new ones are ready, and a change during a bake starts it again. A capture or a snapshot's render waits for them.
    Releasing the mesh or a material releases them, and so does changing
    every layer that draws the mesh to other cards or to none, baked or not.
  - *Cost.* A card's pixels, not its corners: a wood seen from outside lies
    ten and more cards deep. A card is no rectangle but fits the mesh as it
    looks from where the eye is, for 24 sides and 8 heights: eight corners
    with `Depth`, four without. Slender trees so leave the least empty to look
    up, and a branch that stands far out widens the card only from the sides
    that show it. Without `Depth` a card draws its depth, then is lit where it
    is nearest. With it a card draws once, and the GPU leaves out what lies
    behind the trees drawn before it. On an RTX 3090 at 1080p, 125,000 cards of the forest demo's
    trees seen from outside take 2.0 to 4.2 ms with `Near` alone, and the
    same view from above 2.0 ms with `Standard` and `Far` against 4.2. Use
    `Near` where the ground under the trees shows, and `Far` past it.
  - *Readout.* `engine.renderer`'s `gpu.impostors` reports the cards and
    their bytes, the bakes pending, the peak bytes, and how long the last one
    took to be ready; the `impostor-bake` pass is timed with the others.
- **Casters.** Without any, a copy casts the shadow of the level it draws at,
  and of the last mesh level where that is cards. `Casters`, up to four
  `VegetationCaster`s in decreasing `Texels`, choose by the light instead: a
  copy casts into each shadow map as the last one whose `Texels` its reach does
  not pass in that map, whether it is in view or not, and the first takes any
  size. A copy past what one of the sun's cascades serves, whose shadow alone
  reaches in, counts fewer texels there the farther it stands.
  `VegetationCaster.Mesh(appearance, texels)` casts a mesh (an opaque
  [stand-in](#lighter-meshes) reads no texture), and `ImpostorOf(appearance,
  texels, cards)` cards facing the light at the mesh's depth, two triangles a
  copy. Cards of up to 128 texels shade as the mesh does and at 256 let light
  through, so the heavier a tree's stand-in, the nearer 128 its cards take
  over. A copy casts into a map once, as one of them, so no shadow doubles
  where a level or a caster changes. A layer in the backdrop casts into no
  shadow map.
- **Thinning.** Up to four `VegetationThinningPoint(distance, share)`, in
  increasing distance: the share of copies kept, linear between points and
  level beyond them. A copy is kept while its rank (drawn from its spot,
  the same for a voxel scatter's copy of the spot) is below the share. Kept
  copies grow by the inverse square root of the share, at most `maxScale`
  (1 to 4), so the ground stays as covered while the count falls. The
  product chooses the profile per layer: a prairie thins slowly to a far
  reach; a forest floor keeps everything to a short one.

### Lighter meshes

`Graphics.CreateFoliageMesh(request)` makes a lighter mesh of a plant's
`MeshResource`, given which material slots are its leaves:

| Request | Made for | Keeps |
| --- | --- | --- |
| `FoliageMeshRequest.Middle(tree, leaves)` | a level between the tree's own mesh and its cards | every leaf card, a fifth of the branches' triangles |
| `FoliageMeshRequest.Shadow(tree, leaves, cover)` | a caster, on one opaque double-sided material | a quarter of the leaf cards, a fifth of the branches' triangles, each card shrunk to the share `cover` of it that its leaves fill |

A card is the triangles that share vertices. Cards are thinned within cells a
few cards wide, each keeping one at least, and grow to cover for those
dropped around them, so a sparse crown keeps its outline. That is enough for
a shadow; as a level of detail a thinned crown changes shape where it takes
over, more than cards of the whole tree do. A plant of a hundred thousand
small leaves or more is the exception: its own mesh is finer than the pixels,
and in a 1080-line view a quarter of its leaves draw as true a picture from
about 900 pixels high down, a twelfth from about 500. Branches keep their
courses: joints and sides go first, never below three sides, then the
smallest twigs, and no surface strays more than about a five-hundredth of the
plant's height, so a trunk keeps its girth and more triangles than asked may
stay. `Leaves`, `Branches` and `Cover` can be set apart from these.

A conifer whose needles are modelled one by one changes hue a little where its
cards take over from a lighter mesh, and the card is the one that is right.
Needles thinner than a pixel take some of the colour beside them in the
leaves' texture, in a lighter mesh as in the plant's own; a card is baked from
many samples a texel and does not. The forest demo's fir, 200 pixels high in
sun and sky, is 0.3 bluer than the tree as its lighter mesh (OKLab b, times
100) and within 0.1 as its card, a step of 0.23. A card made to match the mesh
would be that far from the tree at every distance past the switch. The step
shrinks with fewer needles, which grow wider to cover for the rest: a twelfth
of them are 0.3 off, a quarter 0.6 and all of them 1.0. A map of the needles'
own, or a wide green border around them, takes away its cause. The Engine
could read the map finer than the pixels, which mends the hue, but a moving
mesh then shimmers.
Making one takes 0.1 to 0.5 ms for each thousand of the plant's triangles, most
where the branches have many: up to two seconds for a film tree of four
million. Making a lighter one still from the lighter mesh is several times as
quick as from the plant.
So a game never makes one in a call while it plays:

- **A plant the product ships** has its lighter meshes made with its content,
  and opens them as files
  ([static meshes](csharp-product-project.md#binary-static-meshes)):

  ```bash
  rusty asset lighten fir.rstatmsh --output fir-middle.rstatmsh --leaf-slot 2
  ```

  `--leaves`, `--branches` and `--cover` are the request's shares, by default
  those of `Middle`: 1, 0.2 and 0. The shadow of the table is `--leaves 0.25
  --cover` and the plant's own cover. The mesh is the same as the call makes.
- **A plant made while the game runs** sets `Deferred`:
  `FoliageMeshRequest.Middle(tree, leaves) with { Deferred = true }`. The mesh
  is made and uploaded on workers and joins the call's
  [preparation batch](csharp-product-project.md#deferred-textures-and-meshes);
  what draws it draws once it is in. `tree` may be disposed in the same call,
  and may itself still be on its way.

Without `Deferred` the mesh is made in the call, for tools and small plants.

### Trees of cubes

`Graphics.CreateCubeMesh(request)` makes one mesh of a box of cells, so a tree, a
rock or a hut made of cubes can stand a thousand times. A copy looks as the same
cells do in a scene of `GreedyCubes` or as a [voxel body](voxel-bodies.md): like
faces merged, one picture of its material a cell, corners shaded, a part for each
material, and [a product's shader](materials-and-shaders.md#product-shaders) told the
same cells.

```csharp
CubeMeshRequest tree = new CubeMeshRequest(size, CellSize: 0.125, foot, cells, materials)
    with { CornerOcclusion = 0.42f, Deferred = true };
MeshResource near = engine.Graphics.CreateCubeMesh(tree);
MeshResource middle = engine.Graphics.CreateCubeMesh(tree with { Step = 2 });
MeshResource far = engine.Graphics.CreateCubeMesh(tree with { Step = 4 });
// An appearance of each, then:
engine.Vegetation.SetLayer(new VegetationLayerRequest(field, Oak, nearLook, default(OptionalMaterial),
    Density: 0, Reach: 500) with { CastsShadows = true });
engine.Vegetation.SetLayerDetail(new(field, Oak,
    new[] { VegetationLod.Mesh(middleLook, 34), VegetationLod.Mesh(farLook, 72) }, LodBand: 6));
```

- **Cells.** A material slot each, x fastest, then y, then z, and 0 for none; at
  most 256 a side. `States`, `FaceMaterials`, `SeeThroughSlots`, `CornerOcclusion` and
  `TextureOrigin` mean what they do for a voxel body, and a body's own readout and
  cells make a request too. A slot shown by some cell needs a material.
- **`Foot`** is the grid point, counted in cells, where a copy's position is: the
  middle of the trunk at the ground. Cells below it stand in the earth.
- **`Step`** 2, 4 or 8 takes so many cells a side as one, solid where half of
  them are and in the material most of what shows of them has. Pictures keep their
  size. Every step's mesh stands on the same foot, where a wide cell has a corner, so
  a thin trunk stays whole when the foot is at a corner of it; with the foot in
  its middle each wide cell may hold too little of it, and the trunk vanishes. A wide
  cell should be a few pixels at the distance it takes over.
- **Cost.** A face that shows takes 8 bytes, once for all copies. So wider steps
  cost next to nothing, and for a few thousand trees they are the better far level:
  [cards](#levels-of-detail-and-thinning) of one kind take as much memory as
  the meshes of hundreds.
- **`Deferred`** copies the cells in the call and makes the mesh on a worker. It joins the
  call's [preparation batch](csharp-product-project.md#deferred-textures-and-meshes), and
  what draws it draws once it is in. A box without a solid cell, or a slot that shows
  without a material, is a warning then and draws nothing. Without `Deferred` the mesh is
  made in the call, which throws for these.
- **Wind.** Give bark and leaves the same `WindBend`, about 0.03, and neither bow nor
  flutter: the whole tree leans, its cubes stay square and nothing opens between them.
  Leaves that lean by themselves part from their branches. `WindFlutter` bends every
  cube, and with it or `WindBow` pixels show through where a long face meets short
  ones. Near the camera a leaning tree's shadow is drawn again every frame, 1.7 ms on a
  Radeon 8060S among 2,700 trees; a still one's is kept.
- **Baked light.** The [probe volume](lighting.md#indirect-light-the-probe-volume)
  sees planted trees of 1.5 m or more, in a layer that casts shadows, as it sees
  trees published one by one. So a body that takes the place of one leaves the
  light as it was.
- **Turns.** A record's yaw in quarter turns keeps a copy's cubes in line with the
  ground's, and four turns of two dozen kinds repeat too seldom to see.

**A tree that is hit** leaves the field and stands on as a voxel body of the
same cells, which breaks as any body does. The change does not show. Making the body of a tree of a million cells takes 24 to 36 ms:

```csharp
VegetationCopy hit = engine.Vegetation.RemoveCopies(new(field, Oak, x, z, 0.1)).Span[0];
Vector3 position = new((float)hit.X, (float)hit.Y, (float)hit.Z);
Vector3 foot = new Vector3(tree.Foot.X, tree.Foot.Y, tree.Foot.Z) * 0.125f;
VoxelBody body = engine.VoxelBodies.Create(new VoxelBodyCreateRequest(
    tree.Size, 0.125, tree.TextureOrigin, tree.MaterialSlots, held: new[] { rootCells }) with
{
    Transform = new(position - Vector3.Transform(foot, hit.Rotation), hit.Rotation, Vector3.One),
});
```

`held` pins it to the ground until the cut goes through. Which tree a shot hits the product
finds in its own records and cells, or by the layer's [colliders](#colliders).

### Choosing copies

The renderer selects copies one by one on the GPU each frame (with compute
and indirect draws): within the fade, past the near cut, kept by thinning,
inside the view, at the level their distance reaches. Copies outside the
view, past reach or thinned away cost no vertex work, and the CPU's draw
lists hold no copy at all. Every tile's copies of one mesh, material and
pipeline draw together, so the draws follow the layers' meshes and levels,
not the tiles. A draw holds its copies in a fixed order, tile by tile and
copy by copy, so where two copies meet at one depth the same one shows every
frame and every run. The meshes they draw share buffers with every other
([draw lists](performance.md)), so the draws of one pass, pipeline and
material (the variants of a species with the same bark and leaves) are one
multi-draw command.

Each shadow map that is drawn takes the casting copies the same way, for its
own view: those that stand in it, within the sun's reach (the light's `range`)
of the camera or a lamp's reach of the lamp. The sun's maps also take a tree
past its reach whose own shadow falls back into what the map serves, taken as
twice as long as the sun's height makes it over level ground. A map's shadows
so cost what stands in it, whatever else the field holds. A light's map that
sees no tile whose copies cast takes none, and is not drawn again for the wind
or a moving eye: each side of a lamp counts by itself.
Without compute, copies draw at their first level (the readout's
`scatterSelection.refused` says why).

Copies cut out by their texture (leaves, and cards that write no depth of
their own) draw their depth before their light, so a dense stand lights each
sample once however many leaves lie behind it; an open one gains less. Cards
that write their depth are drawn as near as their mesh can stand, so the GPU
drops them behind what is drawn already, and the nearest tiles draw first. A
material of a product's own shader, a blended one and a billboard mesh
draw once, as they did.

### Occlusion

With the renderer setting `OcclusionCulling` (`RendererSettings.Set(...
with { OcclusionCulling = true })`, or the player's video option *Occlusion
culling*), the camera's list drops every copy whose bounds lie wholly behind
the world view's farthest-depth pyramid, the one that also culls its opaque
parts ([occlusion culling](performance.md#occlusion-culling)). Scattered
copies never hide each other, and the shadow maps' lists are not tested.

A copy hidden behind terrain mostly costs vertex work only, since the depth
test already discards its pixels, so the gain follows the number of hidden
copies more than their area.

## Budgets and readout

- `MaximumInstances`: the layer's copies are given to its tiles nearest
  first; a tile that does not fit stays bare and is counted (`OverBudget`).
- `PlacementsPerCall` (64): the most tile layers of the field placed at once.
  Placing runs on the Engine's vegetation worker threads, off the update: a
  call hands tile layers to them, nearest first, and a later call takes each
  finished placement in whole, the same copies in the same order as placing
  in the call would make. Until then a tile layer draws what it had: nothing,
  or its copies from before its tile was sampled again or its layer changed.
  What is being placed or waits for room is counted (`Deferred`).
- Choosing again: a call chooses its tile layers again only when the field
  changed (a layer set or removed, a tile committed or invalidated), or the
  focus moved a sixteenth of a tile from where it last chose. Choosing, it
  widens every reach by that much, so what it keeps covers any focus within
  it; the copies' fades are drawn from the camera itself. A call that only
  takes in placements keeps that choice and changes what they touch: their
  tile layers, and the layers whose budgets they push past or that leave
  copies out. Otherwise a call costs nothing.
- Device ceiling: a scatter copy held is one 16-byte row (its place in its
  tile, turn, scale, tint and rank), whatever its levels, materials and
  casters. The rows are one buffer the renderer binds whole, so a device
  holds as many as its largest storage binding, at most 16.7 million (2^24,
  what a selection entry names): 8.4 million on a device binding 128 MiB
  (llvmpipe, and WebGPU's default), all 16.7 million on one binding 256 MiB
  or more. A place is held to a 65,535th of its patch's extent and a turn to
  about a fifth of a degree. A patch that would pass it is refused whole and draws nothing until it is
  made again; the selection leaves out a run whose entries (one for each
  level part's copies) would pass the same binding. The shadow maps drawn in
  one frame share a binding of their own, and past it the last of them go
  without. All count in `gpu.scatterSelection.overLimit`; keep layer budgets (`MaximumInstances`)
  under the ceiling of the devices a product supports.

`Read` (and every call) returns the field's readout: tiles held and waiting
(`Tiles`, `PendingTiles`), patches and copies drawn, `OverBudget`, `Deferred`,
the placements the last call took in (`Placed`, `PlacedInstances`) and the
workers' time placing them (`PlacementMicroseconds`), the call's own time
choosing what is drawn and turning that into renderer work
(`SelectionMicroseconds`, `PublicationMicroseconds`),
`InvalidatedTiles`, `ReplacedPatches`, `SampleBytes`, and the calls that
had nothing to choose again and those that chose again (`SettlesSkipped`,
`SettlesReselected`), and the copies standing as colliders (`Colliders`). The renderer's side
of the upload is `engine.renderer` statistics' `scatter`: patches and copies
taken in since it was made, the CPU time turning them into drawable parts and
the GPU row bytes they upload; read it twice and subtract for a span.
`engine.renderer`'s `gpu.scatterSelection` reports the last world view's
selection: runs, parts, draws and copies selected, the commands its draws
take (`commands`), the copies
left undrawn past the device ceiling (`overLimit`), and (a frame later) copies
tested, drawn (a crossfading copy twice), thinned away, outside the view and
hidden behind its depth (`occluded`), with draws at levels 1 to 3. Of the
frame that last drew copies into shadow maps it reports how many (`shadow`),
and in `shadowMaps` those of each light: a sun's cascades one by one
(`cascade`), another light's `maps` together, by where it stands (`at`). Its
GPU time is the `scatter-select` pass. `gpu.occlusion`
reports the occlusion test: on, its pyramid's size and levels, and its
depth's samples per pixel; its GPU time is the `occlusion` pass.

Copies are never nodes, entities or pickable, and they cast shadows only when
the layer asks.

## Colliders

A layer with a `ColliderRadius` above 0 has each copy stand in the field's
spatial session as an upright cylinder of that radius and `ColliderHeight`
from its foot, in field units and scaled with the copy, while the copy's tile
is within `ColliderReach` of the focus and the field is drawn. Size it to a
trunk or a rock, not a canopy, so bodies pass under branches. It stays upright
however the copy leans. Only a field in the scene over a spatial session
collides.

```csharp
engine.Vegetation.SetLayer(new VegetationLayerRequest(field, TreeLayer, treeLook, default, 0.02f, 400) with
{
    ColliderRadius = 0.25f, ColliderHeight = 4, ColliderReach = 120,
});
```

The colliders follow the copies placed, not the budget or the fades: a copy
the budget leaves undrawn still collides. Character steps, contacts, queries,
Dynamics and collision-derived navigation all meet them, and the session's
collision revision moves when they change. Each tile layer's copies ride a
deferred collision batch as they land or come within reach, and leave in one
as they go, so a placement shows in collision a call or more after it lands.
A hidden field takes its colliders out of the session.

Cost: one static mesh instance per copy within reach, baked on a worker. Keep
the reach to what bodies there need: a tile's colliders go in and out whole,
so a long reach on a dense layer makes large batches as the focus moves.
