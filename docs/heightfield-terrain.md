# Heightfield terrain

`engine.Heightfield` draws a product's 2.5D ground (distant ranges, a world
map, an open far field) as rings of grid tiles about a focus. The product owns
the height function and the world map and samples tiles when the Engine asks;
the Engine owns residency, GPU resources, level of detail and the geomorph
that hides it, and picks the drawn surface. A drawn
heightfield does not collide; a [heightfield collider](#collision) gives the
same height function to Spatial.

```csharp
using Rusty.Engine.Heightfields;

HeightfieldRing[] rings = [new(1, 48), new(4, 400), new(32, 4000)];
Heightfield ground = engine.Heightfield.Create(new HeightfieldCreateRequest(
    TileCells: 32, rings,
    Materials: new HeightfieldMaterial[] { new(0, groundMaterial) },
    RenderLayer.Scene, Origin: Vector3.Zero, Scale: 1, HeightfieldFocus.Following(camera))
    { Water = waterMaterial });
var streamer = new HeightfieldStreamer(engine.Heightfield, ground, new MySampler());
// Each update:
streamer.Update();
```

`fixtures/csharp-heightfield` flies a camera over hills, ranges and a lake
drawn as a [water channel](#water-channel) in three rings, in either colour
mode.

## Rings

A ring is a cell width and a reach, in heightfield units, finest first; every
tile is `TileCells` cells a side (1 to 256), so each ring's tile is
`CellSize × TileCells`. Up to eight rings.

- **Nesting.** Each ring's tile must be a whole number (2 or more) of the
  finer ring's tile; the cell widths need not divide (31.25 m inside 250 m
  works with the same `TileCells`). A ring covers a square of its coarser
  ring's tiles about the focus (the coarsest, a square of its own), out to
  its reach rounded up to whole tiles.
- **Geomorph.** Every vertex of a ring that has a coarser one also carries
  the coarser ring's drawn surface where it stands (its height and normal).
  The renderer moves it there with distance from the focus (the larger of the
  x and z distances): whole within the morph's start, wholly the coarser
  surface from its end. The end is as far as the ring reaches from whichever
  tile the focus stands in; the band is the coarser ring's tile, or less
  where that would reach the finer ring. So tiles that join or leave a ring as
  the focus moves are drawn exactly as the coarser surface they replace, the
  finer ring's edge lies on the coarser ring's grid lines, and the coarser
  ring is unmorphed wherever a finer ring ends. Nothing pops and the product
  sinks nothing.
- **Where the coarser tile will do.** A coarser tile gives way to the finer
  ones within it only where they would show: not where the eye stands as high
  over them as the ring's morph ends, nor where the coarser surface parts
  from theirs by less than half a pixel of a 1080-line, 60° picture (a plain,
  however steep). Holes, water, several materials, and colours or layers that
  differ always show. Each reason eases in as a floor under the finer tiles'
  morph, so nothing pops and tiles still meet along their edges.
- **One answer.** Which tiles draw and how far each has morphed is a function
  of the focus, the eye's height and the tiles held, worked out on the CPU
  (`svc_mesh::heightfield_tiles`) and told to the renderer
  (`RenderDiff::SetMorphFocus`, `SetMorphFloors`). A pick, every view and
  every reading of the scene see the same ground; another view changes none
  of it.
- **Refusals.** A ring whose tile is not a whole number of the finer ring's,
  or that does not reach far enough past the finer ring to morph onto it, is
  refused with `CSHARP_HEIGHTFIELD` and names the ring. A ring must reach
  (in whole tiles of the ring above it) farther than the finer ring reaches
  (in whole tiles of its own) plus one of its own tiles.

## Sampling

`ReadRequests` lists the tiles the rings want that have no current samples:
coarsest ring first (so the ground is covered soonest), nearest the focus
first within a ring. A `HeightfieldTileRequest` gives the tile's ring and
index, its first vertex's place (`OriginX`, `OriginZ`), `CellSize`,
`TileCells` and a `Revision`. `CommitTile` takes:

- `Heights`: `(TileCells + 3)²` heights in heightfield units, from vertex
  (−1, −1), x fastest: the tile's vertices and one more each side, for normals
  that match across tile edges. NaN is no surface: cells touching it are not
  drawn (the map's edge).
- `Colors` (linear RGBA, multiplying the material's colour, a tint over
  layers too): `(TileCells + 1)²`, from vertex (0, 0). Every colour the
  heightfield takes is linear: decode a palette's sRGB colours with
  `Color.FromSrgb` ([colours](csharp-lifecycle.md#colours)).
- `LayerWeights`: 32 weights, 0 to 1, for each of those vertices, one for
  each layer of a terrain layer material in order, as on
  [voxel ground](smooth-voxel-surfaces.md#blending-terrain-layers).
  `HeightfieldTileSamples.SetLayerWeight(i, j, layer, weight)` sets one;
  `SetLayerWeights(i, j, Vector4)` sets layers 0 to 3. See
  [layers across tiles](#layers-across-tiles).
- `Materials`: a material index per vertex, `(TileCells + 1)²`; 0 when
  empty. Every index used must be bound when the heightfield is made. A
  triangle draws with the index most of its corners have, or the highest of
  three different ones, so the product decides which wins where three meet.
  Each index draws whole with its own material: a road or a glacier is a
  hard edge. Only terrain layer materials blend, and only their layers.
- `WaterHeights` and `WaterData`, on a heightfield with a
  [water channel](#water-channel).

Samples whose revision is no longer the tile's are ignored and the receipt
says `Accepted: false`: the tile was invalidated since, or it left the rings
and came back (revisions are unique to the heightfield). `Invalidate` asks
again for every held tile overlapping a rectangle; each keeps drawing until
its new samples land. A wrong count, a colour outside 0 to 1, an unbound
index, or water heights on a heightfield made without `Water` is refused.

### Layers across tiles

A tile keeps the 16 layers its vertices weigh most as its palette, and each
pixel draws the four it weighs most among them, so a material of up to 32
layers draws across any number of tiles with no palette for the product to
choose. Neighbouring tiles and rings draw alike where they meet when their
weights agree there: sample weights from the same function at every ring. A
morph moves a vertex's height and normal, not its weights or colours, so
where a blend bends between a coarser ring's vertices a tile changes a little
as it changes ring. Keep a blend a few of the coarser ring's cells wide and
that stays faint.

A coarser tile covers more ground, so it is likelier to weigh more than 16
layers; past 16 it keeps the 16 it weighs most and shares the rest's weight
among them. That coarser tile then draws different ground from the finer
tiles within it, which shows as a change where it gives way to them, so keep
each layer's ground wide against a coarse ring's tile, or give distant rings
fewer layers.

**`HeightfieldStreamer`** (`Rusty.Engine.Heightfields`) does this for a
product: each `Update` commits at most `commitsPerUpdate` finished tiles (8
by default), then starts sampling new requests on the thread pool, at most
twice the processors at once. On Windows each sample runs below normal
priority, so a start that fills every core with tiles leaves the update and
the window their cores; the pool thread's priority is restored after it.
Its `IHeightfieldSampler.Sample` runs on workers, several at a time: it reads only product data the product does not
change under it and calls no Engine service ([call
affinity](world-streaming-contract.md#engine-call-affinity)). Every
Engine call stays in `Update`. A sampler that throws rethrows from the next
`Update`, and its tile is asked for again. `Committed`, `Ignored`, `InFlight`
and `SampleMilliseconds` report its work.

## Drawing

- **Pages.** A tile committed during a call becomes a page as it finishes:
  its samples, shared rather than copied, and the coarser ring's beneath it.
  The renderer has the surface from them (`svc_heightfield`): a vertex per
  sample, normals from the heights about it, each cell split along the
  diagonal whose ends are nearer in height before any morph (a ridge or a
  gully is not cut across), and a skirt hanging below each edge (as deep as
  the coarser ring's cell) to cover what a tile waiting for its samples would
  leave open. A tile below the coarsest ring has a page once its coarser tile
  has samples; new samples renew the page of the tile and of the finer tiles
  within it, and the old ones draw until then.
- **On the GPU.** The renderer uploads a page's samples and derives its
  vertices there, in one compute pass a frame ahead of whatever draws
  (`terrain_derive.wgsl`); every tile of a size draws one shared grid of
  indices, whose vertices read the page (`rusty::terrain`), and so does each
  pass: world, depth, casters, motion and water. The Engine makes no
  triangles of a tile on the CPU, but for a baked probe volume: the bake's
  worker makes them from the page the first time (10 to 14 ms for the 500,000
  of a whole field, on 32 threads). `rusty-scene-render
  --heightfield-triangles` draws a
  [scene snapshot](presentation-capture.md#scene-snapshots) from triangles
  throughout, to compare the two on one adapter.
- **Rays.** Ray-traced shadows, direct light, reflections, occlusion and global
  illumination meet the ground in the pages too (`rusty::terrain_ray`), where it draws, morph
  and a masked material's cut-outs included. Glowing ground gives its light
  through the bounced rays that hit it alone, as it isn't sampled as a light:
  a small bright patch is noisy. The
  [ray scene](lighting.md#ray-traced-sun-shadows) holds a tile as boxes, one
  for each block of its cells, and a ray that reaches a box walks the block's
  triangles in its shader. Boxes take a thirty-fifth of the triangles' memory
  and nothing expands them on the CPU, but they cost more to trace, as GPUs
  meet triangles in hardware. 783 tiles at 1920×1080:

  | | Radeon 8060S, boxes / triangles | RTX 3080, boxes / triangles |
  | --- | --- | --- |
  | Ray scene | 8 / 286 MB | 3 / 129 MB |
  | Traced sun shadows | 2.2 / 1.65 ms | 1.1 / 0.7 ms |
  | Traced occlusion | 0.35 / 0.32 ms | 0.2 / 0.1 ms |
  | Global illumination's paths | 6.2 / 5.5 ms | not timed |

  `rusty-scene-render --ray-terrain-triangles` has rays meet the triangles
  instead, without their morph, to compare.
- **What draws.** A ring draws the tiles of its region; a coarser tile keeps
  drawing until every finer tile within it has a page, then gives way to them
  all at once where they [would show](#rings), and a finer tile draws only
  where every coarser tile above it has given way. So the ground has no holes
  while a ring loads (after a teleport the coarsest ring covers everything
  first) and nothing overlaps, whatever order tiles land in. Tiles are kept a
  region tile beyond the region, so a focus wavering on a boundary samples
  nothing twice; beyond that they are let go.
- **Textures.** A tile's uvs are the heightfield's own x and z, which a voxel
  surface material reads as tile coordinates (`TileScale` cells a repeat),
  and triplanar materials project the heightfield's own positions: textures
  run on across tiles and rings, and keep their precision far from the
  world origin ([how](smooth-voxel-surfaces.md#textures-on-reconstructed-surfaces)).
- **Placement.** A heightfield draws in `RenderLayer.Scene` or
  `RenderLayer.Backdrop`. Its point (0, 0, 0) stands at `Origin`, one of its
  units spanning `Scale` layer units, never turned. With a `Session`, it
  stands at the world point `Anchor` resolved into that session's frame, again
  after every world-origin rebase, as a [backdrop link](skies.md#the-backdrop)
  does. A backdrop heightfield sampled in metres at 1:1000 takes `Scale`
  0.001; fog and shadows treat it as the backdrop does.
- **Shadows.** It casts unless made with `ShadowCasting.None`; it always
  receives. A [sun low over the horizon](#long-shadows) can shade it for
  kilometres.
- **Hiding.** `SetVisible(new(heightfield, false))` stops drawing it, its
  shadows included, for instance while the player is away in a separate
  space whose world should not show. A hidden heightfield keeps its tiles and
  a camera focus holds where it was, so `SetVisible(new(heightfield, true))`
  draws it again at once. It is still picked. The readout's `Visible` says
  which.

## Long shadows

The sun's cascades reach a hundred metres or so ([shadows](lighting.md#shadows)),
and a low sun throws a ridge's shadow over kilometres. With
`RustyEngineProductHeightfieldShadows` set to `enabled` (the
`heightfieldShadows` [setting](renderer-settings.md), off by default, which
needs shadows), scene heightfields shade everything past the cascades:

```xml
<RustyEngineProductSceneShadows>enabled</RustyEngineProductSceneShadows>
<RustyEngineProductHeightfieldShadows>enabled</RustyEngineProductHeightfieldShadows>
```

- **How.** Up to eight square maps about the camera, 512 texels a side and
  each twice as wide as the last, hold how high the ground's shadow stands
  over each place: the drawn triangles, cut along lines a texel apart that run
  toward the sun, and spread away from it by the slope of its rays. A crest
  across such a line is found however narrow it is. A fragment under that
  height is shaded, whatever it belongs to: ground, a tree, a tower whose top
  is still in the light. The finest map lies over the cascades, and shadows
  blend from one to the other over the cascades' end.
- **Within the cascades** a ridge farther toward the sun than their casters
  reach shades too, from a map of its own.
- **What casts.** Heightfields of the scene layer made to cast, where their
  tiles are resident, as they draw: morph included, skirts left out. Nothing
  else casts past the cascades. Ground with no tile, and holes, cast nothing,
  so a ridge shades only once the coarsest ring reaches it: give that ring the
  reach of the longest shadow, the tallest relief over the tangent of the
  sun's height. The readout's `ground` says how far the resident ground
  reaches.
- **Which light.** The brightest directional light that casts, as for
  ray-traced shadows. Traced sun rays (`RayTracedShadows`) cross the whole
  scene already and need no maps, and a backdrop's cascades span its depth.
- **When they redraw.** A map redraws when a tile comes, goes or changes, a
  tile has gone a sixty-fourth of its morph, the camera has moved a sixteenth
  of the map's width, or the sun has turned, one map a frame; a cut to another
  place, or a sun that jumped, redraws all of them at once.
  `engine.renderer`'s `gpu.terrainShadows` gives the maps, their reach and how
  many have been drawn, and `gpu.passes` times them as `terrain-shadows`.
- **Cost.** At 1920×1080 the world pass reads them in 0.15 ms on an RTX 3080
  and 0.04 to 0.14 ms on a Radeon 8060S. Flying at 60 m/s redraws a map a
  frame, 0.17 ms on the Radeon, and standing still redraws none; all of them
  at once take 0.8 ms. The maps are 22 MB.
- **Soft edges** are a map's texel wide: 0.4 m by the cascades and tens of
  metres kilometres off. A peak narrower than that, seen from the sun, may
  fall between two lines and cast nothing.

`fixtures/csharp-heightfield` turns them on; `heightfield.sun 6 240` lowers
its sun.

## Water channel

A heightfield made with `Water` (a blended material with
[`MaterialRequest.Water`](materials-and-shaders.md#water), which may carry a
product shader) draws lakes, rivers and marsh pools as a second surface on
each tile, cut at the bank by the ground itself, so a channel narrower than a
distant ring's cell still draws where it runs.

- **Samples.** `HeightfieldTileSamples.SetWaterHeight(i, j, level)` sets the
  water's level over vertex (i, j), −1 to `TileCells + 1` as the heights
  (`WaterHeights`, `(TileCells + 3)²`); NaN or unset is dry, and a tile with
  none is dry. A cell draws water where all four of its corners have a level,
  so carry the level one vertex over the bank: the ground rising through the
  water cuts the waterline. `SetWaterData(i, j, Vector4)` (`WaterData`,
  `(TileCells + 1)²`) gives each vertex four values a product shader reads
  as `Surface.product_data` (a flow, a murk, a tide).
- **The cut.** The water lies on the ground's grid and its diagonals, so
  water and ground are linear on the same triangles. Each vertex carries its
  bed depth, the water over the drawn ground, and each pixel with none is
  discarded: the waterline follows the ground between vertices, not the
  cells. Water heights are not checked: a level is the product's to give.
- **The look.** The depth tint, foam and absorption read the bed depth
  (through the water along the view, at the bed's depth straight down)
  rather than the opaque scene's depth, so a distant shallow pond keeps its
  colour where the depth copy is too coarse to see it. It reads the depth in
  the layer's units, as the depth copy would: a heightfield drawn at `Scale`
  2 shades as one drawn at 1 with twice the depth.
- **Level of detail.** The water draws, morphs onto the coarser ring's
  water (or stays put where that has none), shows, hides and goes with its
  ground tile, with the ground's morph carried into the bed. It has no
  skirts, casts no shadow and is not picked.
- **Depth.** The bed decides the waterline, not the depth test.
- **Displacement.** A product shader's displace stage moves the drawn
  surface, but the cut and the depth read the rest heights. Keep
  displacement out of the variants a far channel draws: a distant ring's
  water is too coarse for waves, and a displaced surface slides over its cut.
  Put a far channel's waves in the shade stage instead, as a slope per pixel
  (a Gerstner wave's normal).
- **Frozen water** stays a ground material or terrain layer, drawn and
  picked as ground.

## Focus

`HeightfieldFocus.Following(camera)` centres the rings on where that camera
stands, measured as each call finishes (so the requests of a heightfield made
during a call come with the next one); a backdrop heightfield measures where
the camera stands in the backdrop under its view's link. The camera's height
over the heightfield's zero is the eye's, so a climb draws the ground below
it coarser. `HeightfieldFocus.At(x, z)` centres them on a point of the
heightfield, which `SetFocus` moves; a point has no height, and distance over
the ground alone decides. Both the tiles drawn and the geomorph follow the
same focus.

## Pick

`Pick` meets a ray in the heightfield's layer with the surface as drawn now,
morph included: the hit in the layer, its normal, its distance in layer units,
and where it is in the heightfield (`X`, `Z`, `Height`) and on which ring.
`MaxDistance` 0 reaches as far as the heightfield does. It reads the samples,
in only the cells the ray crosses of the tiles its bounds meet; no mesh of
them need exist.

## Collision

A heightfield collider puts a height function into a Spatial session as static
collision, so a product needs no second copy of its ground. Its reach is its
own, unrelated to any drawn ring, and it needs no drawn heightfield at all.

```csharp
HeightfieldCollider collider = engine.Spatial.CreateHeightfieldCollider(
    new(session, TileCells: 32, CellSize: 1, Reach: 96, Anchor: default));
var ground = new HeightfieldColliderStreamer(engine.Spatial, collider, new MySampler());
// Each update:
engine.Spatial.SetHeightfieldColliderFocuses(new(collider, focuses));
ground.Update();
```

- **Sampling.** Requests, revisions and heights work as a drawn tile's do, and
  `HeightfieldColliderStreamer` drives an `IHeightfieldSampler` as
  `HeightfieldStreamer` does. A collider asks for heights alone, and a sampler
  shared with a drawn heightfield serves both. `CellSize` is the product's to
  state, one size for the whole collider.
- **Focuses.** `SetHeightfieldColliderFocuses` names one or more points in the
  collider's own units, each holding the tiles within `Reach` of it, rounded out
  to whole tiles. A tile stays one tile past that, so a focus wavering on a
  boundary samples nothing twice; beyond that its collision leaves the scene.
- **The surface.** It is the true surface, never the geomorphed one: each cell
  split along the diagonal the finest drawn ring chooses from the same heights.
  With the same `TileCells` and `CellSize` as the finest ring, and the ring
  unmorphed near its focus, feet and the drawn ground agree to within 0.01 units
  (`spatial/tests/heightfield_collider.rs`). Past the morph's start the drawn
  ground moves toward its coarser ring and the collider does not.
- **What reads it.** It joins the session's static collision, so character
  movement, spatial queries, contacts, Dynamics and collision navigation all
  read it. Navigation derives from what is resident when it is asked for. A
  Dynamics world holds the ground it was last bound to, so call
  `BindWorldCollision` before each step while the focuses move; with nothing
  changed it returns at once.
- **A grid that follows somebody.** Publish a
  [collision-derived grid](csharp-lifecycle.md#spatial-navigation) over a box
  around the player, inside `Reach`, with its corners snapped to a step of a few
  units and a vertical range that never changes. Publish it again when the box has
  moved or tiles have become `Ready` in it: only the columns new to the box and
  those by the tiles that came or went are derived, and the grid is the one a
  whole derivation gives (`spatial/tests/heightfield_collider.rs`). Where no
  ground stands yet the grid has no cells. A box of 64 by 64 units moved on by
  2 costs about 3 ms of one core with cells of 1 unit and 9 ms with cells of a
  half, spread over the cores: 1.1 ms and 2.7 ms on 16 cores.
- **Off the update.** The product samples on its workers. Committed tiles leave
  together as a [deferred collision batch](csharp-lifecycle.md#deferred-collision-residency)
  as the next call begins, and are live in a call after that.
- **Waiting for ground.** `ReadHeightfieldCollider` takes a point and a reach, and
  `Ready` says whether the ground stands on every tile there, so a product can
  hold an arrival until there is something to stand on. Sampled is not ready;
  installed is. `PendingTiles` counts what a focus still waits for, and
  `RefusedTiles` what collision refused, which the host log explains.
- **Invalidation.** `InvalidateHeightfieldCollider` asks again for every tile
  overlapping a rectangle. Each keeps its old ground until its new heights
  install.
- **Rebasing.** `Anchor` is a world point, and a rebase moves the tiles with the
  session's other collision. Tiles and focuses are in the collider's own units,
  so a product changes nothing, though a focus it works out from a session's
  local position needs the anchor taken away.
- **Holes.** NaN is no surface, as when drawing: cells touching it do not collide,
  and a tile that is all holes counts as ready.
- **Limits.** One unit is one session unit, and a collider is never turned. Tile
  collision takes ids from 2⁶³ up, so a product's own static collision ids stay
  below that.

## Readout and cost

`Read` (and `SetFocus`, `Invalidate`) return the focus, the tiles held, drawn
and waiting, whether every tile the rings want is drawn (`Settled`), the
drawn geometry, the samples held in bytes (`SampleBytes`) and what the pages
hold beside them (`MeshBytes`), the last call's page making (`MeshMicroseconds`,
`MeshedTiles`), and how many drawn tiles draw water (`WaterTiles`).

- **Page making.** Pages are made in parallel as a call finishes, and `Read`
  reports the last call's, summed over the workers: 1 to 12 µs a committed
  tile on a Ryzen 7 3700X, the most where many rings halve, since new samples
  renew the finer tiles' pages too. Sampling is the product's own cost, on its
  workers.
- **Memory.** A page costs 16 bytes a vertex on the GPU, 16 more on a
  heightfield with colours or several materials and 16 more with layer
  weights; a water page 16 for its surface, 16 for its bed and 16 with water
  data. The pages lie in textures of 64 MB, of which there are more as they come
  and fewer a few seconds after they went
  ([`gpu.terrainPages`](performance.md)). The Engine also keeps each tile's
  samples on the CPU (4 bytes a height or water height, 16 a colour, a set of
  layer weights or a water data value), for the finer tiles' morph and for
  picking. A tile draws a skirt of `4 × TileCells` quads: small tiles pay
  proportionally more for it.
- **Tile size.** Rings are counted in their coarser ring's tiles, so a ring
  holds more than its reach where the coarser tile is large. Larger tiles
  mean fewer draws and fewer skirts but coarser rounding of every ring.
- **Measuring.** `Read`'s tiles, vertices and bytes, the passes that draw
  the tiles in `engine.renderer`'s `gpu.passes`, and the time until
  `Settled` after a jump give a ring layout's cost on a product's own ground
  and sampler.
