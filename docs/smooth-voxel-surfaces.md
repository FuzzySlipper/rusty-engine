# Smooth voxel surfaces and densities

Entry page: [C# SDK guide](csharp-sdk.md).

A Spatial session draws its voxels as cubes (`GreedyCubes`) or as a surface
reconstructed from them (`MarchingCubes`, `DualContouring`). The product picks
the session's mode, the mode and character of each material, and may give
voxels a density that places the surface between voxel centres. Collision,
raycasts, character movement and collision navigation follow what is drawn.

Three routes reach a smooth, editable world, and they can be mixed:

- **Per-material surfaces** in a voxel session: ground materials dual
  contoured, building materials as cubes or as crisp dual-contoured blocks.
  Edits stay ordinary voxel edits.
- **Densities** in the same voxel session: each voxel may carry a float that
  moves the surface between voxel centres, written by region or blended with
  sphere and box brushes (blasts, fills, smoothing). Chunks stream, rebase and
  rebuild incrementally like any voxel chunk.
- **Sampled volumes** (`ImplicitSurfaces`): a dense scalar lattice with a
  material per sample, meshed whole or in blocks into ordinary `MeshResource`s
  that the product draws and admits as static-mesh collision. See
  [implicit surfaces](csharp-implicit-surfaces.md#retained-sampled-densities).

## Surface modes and characters

`SpatialSessionConfig.VoxelSurfaceMode` is the mode of every material without
its own surface. `Voxel.ConfigureMaterialSurfaces(new(session, mode,
materials))` replaces the session's mode and each listed slot's
`VoxelMaterialSurface(slot, mode, character)` at any time: every chunk is
remeshed, its collision rebuilt, and the next collision-navigation publication
derives everything. The returned `VoxelSceneReadout` reports the rebuild. A
slot listed more than once takes its last surface.

A `SurfaceCharacter(placement, creaseAngleDegrees, roughness)` shapes a
reconstructed material:

- `VertexPlacement.Sharp` (default) minimizes the error to the crossing planes,
  keeping corners and edges at any angle. `Smooth` uses the mean of the
  crossings: rounded, blob-like surfaces. `Blocky` keeps the material on the
  voxel grid: its crossings sit on voxel faces whatever the densities, and the
  normals of a cell it wins snap to the axes, so a cube of material meshes as
  an exact cube and a neighbouring material meets its planes. Use Sharp to
  shape sharp features with densities instead. Dual-contoured Blocky faces
  without roughness that lie in one plane are merged into rectangles, as
  cube faces are, wherever every corner they use belongs only to such faces
  and lies inside the chunk: faces beside another surface or at the chunk's
  border keep the corners they share, so nothing meets a T-junction.
- `CreaseAngleDegrees` shades a vertex smooth where the facet bends less than
  this from the vertex's interpolated normal, and flat beyond it: 0 is every
  facet flat, 180 everything smooth. `SurfaceCharacter.Default` is Sharp,
  180, no roughness.
- `Roughness` (0 to 0.5 of a cell) displaces each vertex by a deterministic
  amount chosen by its cell, so independently meshed chunks agree.

A crease angle or roughness outside its range is clamped into it; a
non-finite one is refused.

Where materials meet in one cell, the sharper placement (Smooth, Sharp,
Blocky, then a cube material) and the smaller roughness place the shared
vertex. A cube material beside a reconstructed one keeps all its faces that
are not against another cube, since the smooth surface need not cover them,
and the smooth surface meets the cube on its face planes. A cube with a
[slope](cube-objects.md#slopes) that is open toward a smooth voxel is drawn whole.
Marching-cubes and
dual-contoured materials are each closed against empty space and cubes but
are not stitched to each other.

Cubes and smooth ground may share a session at little cost: without [terrain
layers](#blending-terrain-layers) the two are drawn as meshes of their own. So cubes
have their [relief](#relief-of-half-cubes) down to the ground they stand in and, clear
of it, their [levels](#scenes-of-cubes), and a chunk that no smooth surface reaches
costs what it does in a session of cubes ([costs](#cost)).

Voxel cell states (orientation and variant) are cube-face facts and are
refused on reconstructed materials.

## Textures on reconstructed surfaces

Reconstructed surfaces carry tile coordinates like cube faces, projected along
the dominant axis of each polygon in the same absolute cell space and face
basis as a cube face of that direction. Groups are split per material and
face, so textured, atlas-tiled and direction-specific materials (a grass top
over dirt sides) draw on smooth surfaces with the same bindings as on cubes;
neighbouring face groups that resolve to one material are drawn as one. A
Blocky material's planar faces texture exactly like cubes. On curved surfaces
the chart changes where the dominant axis does, which shows as a texture seam
on slopes near 45°.

For rock and other curved ground, give the material a nonzero
`TriplanarSharpness` (`AuthoredMaterialAppearanceRequest`, or
`MaterialRequest` for a mesh). The shader then samples the texture, and its
normal map, from three axis planes in each face direction's texture basis,
over absolute cells, and blends them by
the surface normal: weights are |normal| to the sharpness, so 1 blends widely
and larger values keep each plane longer, nearer box projection; 4 is a
reasonable start. There is no seam, at the price of three samples per map, in
a shader variant only triplanar materials compile. An axis-aligned face takes
its one plane whole, so cubes and Blocky faces keep their tiles exactly. The
planes follow the voxel grid, not a block's orientation state, and a
direction-specific material on a smooth surface is chosen by the polygon's
dominant axis as before, then blended across its planes. On a retained mesh
the planes run over its object-space positions in metres, repeating once per
metre unless `MaterialRequest.TextureScale` sets another repeat.

Absolute cells far from the world origin are too large for the shader's f32
to place a texel: at 110 km they step 0.0078 cells, two thirds of a texel on a
6-cell, 512-texel tile. So each chunk's and heightfield tile's texture
coordinates start from its origin moved back by whole repeats of every tile
its material reads, the least common multiple of their `TileScale`s (24 for
tiles of 6, 8 and 12 cells; for a `MaterialRequest` material, of its maps'
repeats): its triplanar cells, its cube faces' and smooth surfaces' tile
coordinates, and a heightfield tile's uvs alike. The pattern is unchanged and
runs on across chunks, and ground 100 km out resolves as finely as at the
origin. A material with no such repeat below 2²⁴ cells (stochastic tiling, a
clamped texture, a `TextureScale` like 1/3 that no whole number of cells
repeats exactly) keeps absolute cells, as does a chunk's `MaterialRequest`
material without `TriplanarSharpness`, since chunks are projected without
knowing whether its textures repeat.

## Blending terrain layers

Where two materials meet on a reconstructed surface their textures change at
a polygon edge. To blend them instead, name their material slots as terrain
layers and draw them with one terrain layer material:

```csharp
engine.Voxel.ConfigureTerrainLayers(new VoxelTerrainLayerRequest(
    session, new uint[] { SandSlot, RockSlot }, TransitionCells: 2));
Material terrain = engine.Graphics.CreateTerrainLayerMaterial(
    new TerrainLayerMaterialRequest(sand, new[] { rock }, Contrast: 2));
// Bind `terrain` to both SandSlot and RockSlot in the voxel scene presentation.
```

Several physical slots can draw as one layer, so grass and the dirt under it
keep their own identities and still blend as one texture. `Layers` gives the
layer (0 to 31) of each slot at the same index, for up to 64 distinct slots
on up to 32 layers:

```csharp
engine.Voxel.ConfigureTerrainLayers(new VoxelTerrainLayerRequest(
    session,
    Slots: new uint[] { GrassSlot, DirtSlot, StoneSlot, SandSlot, SnowSlot, GravelSlot },
    TransitionCells: 2,
    Layers: new uint[] { 0, 0, 1, 2, 3, 3 }));
// Bind the four-layer material to all six slots.
```

Or give each its own layer: each pixel then draws the four it weighs most.

```csharp
engine.Voxel.ConfigureTerrainLayers(new VoxelTerrainLayerRequest(
    session,
    Slots: new uint[] { MeadowSlot, EarthSlot, RockSlot, GravelSlot, SandSlot, SnowSlot },
    TransitionCells: 2));
Material ground = engine.Graphics.CreateTerrainLayerMaterial(new TerrainLayerMaterialRequest(
    meadow, new[] { earth, rock, gravel, sand, snow }, Contrast: 2));
// Bind `ground` to all six slots.
```

The product still decides which material each voxel is (biome, slope, height
or noise); the Engine only blends what it chose:

- **Weights.** Each reconstructed vertex weighs the solid voxels of the layer
  slots within `TransitionCells` voxels of it (1 to 4, and less than the chunk
  size less one), nearer ones more. The weights come from absolute voxel
  positions and the voxels on both sides of a chunk seam, so a seam vertex has
  the same weights in both chunks, and a world-origin rebase changes none. An
  edit within reach of a chunk border remeshes the neighbour as well. A vertex
  with no layer voxel in reach, and every cube face, takes its own slot's
  layer whole. Without `Layers`, 1 to 32 slots are layers 0 to 31 in order. A
  duplicate slot, a layer past 31, or `Layers` of another length than `Slots`
  is refused and the previous layers stay. No slots removes the weights.
- **Material.** `CreateTerrainLayerMaterial` takes the base material as layer 0
  and 1 to 31 more (`Layers`), all voxel surface materials. Each layer keeps
  its own texture, repeat or atlas tiling, normal map, colour and roughness, as
  they are when the material is made, so wet sand can be the sand's own picture,
  darker and shining, on a layer beside the dry. The base gives the rest,
  triplanar sharpness and emission included. An instance's own colour takes the
  base's place, and the other layers' colours change by as much. The
  material keeps copies of those textures while it lives, all at the largest
  one's size (a texture array each for the base textures and, if any layer
  has one, the normal maps), so give its layers textures of one size. `Contrast` (1 or more) raises
  the weights to that power before normalizing them: 1 blends them as they
  are, higher narrows each transition toward the dominant layer. Width comes
  from `TransitionCells`, sharpness from `Contrast`, and texture scale and
  triplanar sharpness from the layer materials, each independently.
- **Many layers.** Each chunk keeps the weights of the up to 16 layers its
  vertices weigh most, its palette, and each pixel draws the four it weighs
  most among them. A seam vertex weighs the same voxels in both chunks, so it
  blends alike on both sides. Where more than 16 layers reach one chunk, it
  keeps the 16 with the most weight, a vertex's share of the others goes to
  those, and its seams can then show. A vertex of a slot outside the set
  takes the chunk's first layer. Colours a mesh has besides its weights tint
  the layers.
- **Product meshes.** A mesh made with `Graphics.CreateMeshResource` blends
  the same materials by the weights it gives each vertex (its `LayerWeights`
  stream, [runtime-generated
  geometry](csharp-lifecycle.md#runtime-generated-geometry)): layers 0 to 3,
  or, with a `LayerPalette`, the one to four of the material's 32 layers its
  weights stand for, in their order. A mesh per cell picks the layers its cell
  touches. Neighbouring meshes match along a shared edge only where their
  weights give the same layers there, so give a shared vertex the same layers
  on both sides; that is the product's to arrange. A palette applies to the
  whole mesh, and an instance's override of a terrain layer material draws by
  it too. A scattered copy of such a mesh ([scatter](#scatter), vegetation
  fields) draws without its weights: the material's base, layer 0, alone,
  and the scene readout lists no `TERRAIN_LAYERS` for the scatter.
- **Heightfields.** A [heightfield tile](heightfield-terrain.md#layers-across-tiles)
  gives every vertex a weight for each of the 32 layers and keeps its 16
  heaviest as a chunk does.
- **What stays.** Geometry, groups, material slots, collision, navigation and
  voxel readouts are unchanged: blending is drawn only. A slot outside the layers, bound to an
  ordinary material, draws as it would without layers.
- **Cost.** Meshing reads up to (2 × `TransitionCells`)³ voxels per vertex
  and looks each voxel's slot up in the set, keeping a weight per layer for
  each vertex until it chooses the chunk's 16; a chunk's weights are 16 bytes
  a vertex. A pixel picks its four heaviest of the 16 and samples those
  layers' textures and normal maps (up to 4× the samples, 12× with triplanar
  planes; a layer without weight there is skipped), in a shader variant only
  terrain layer materials compile. Layer materials are opaque. A material of
  32 layers costs a pixel the same as one of four; it costs memory for its
  copies of the layers' textures.

## Vertex occlusion

Corners, the foot of a wall and the inside of a crevice read deeper when the
ambient light there is less. `engine.Voxel.ConfigureVertexOcclusion(new(session,
Strength: 1))` darkens every vertex of the session's surfaces by the solid
voxels around it at mesh time, with no screen-space pass: a reconstructed
vertex looks out along a fan of directions over its normal (straight out,
and two rings at 45 and 75 degrees from it) at three quarters of a voxel and
one and three quarters, and counts the solid voxels it meets, nearer ones
weighing more; a cube face's corner takes the classic voxel rule from the
two voxels beside it across the face's plane and the one diagonal, and
greedy faces merge only with equal corners, so a merged quad keeps each
corner's own value. `Strength` scales the darkening (0, the default, turns it
off and costs nothing; 1 applies it fully; values outside clamp, and NaN is 0). The value rides the chunk's
vertex colour alpha and scales the ambient, hemisphere, sky and probe light
the standard shader gives the surface, as the occlusion map and
[screen-space occlusion](lighting.md#contact-darkening-screen-space-ambient-occlusion)
do; the sun and lamps are unchanged. Values come from absolute voxel
positions and the same voxels on both sides of a chunk seam, so neighbouring
chunks give a shared vertex the same value and a world-origin rebase changes
none; an edit within three voxels of a neighbouring chunk remeshes it, as a
terrain transition does (in a scene drawn all as cubes, an edit on the border
itself, across the chunk's edges and corners too). Geometry, material slots and collision are
unchanged. With terrain layers, the fourth layer's weight becomes the
remainder of the first three, so the alpha can carry the occlusion. Coarse
(distant) chunks draw without it. It adds meshing time to dual contoured
and marched chunks (`MeshMicroseconds` reports it), and cube chunks mesh into
more quads where corners differ.

## Densities

A density is signed, negative inside, in voxel units. A voxel without one
reads -0.5 when solid and 0.5 when empty, which puts the surface on the cube
face between them, so a session that writes no densities draws as its surface mode does on
plain solidity.
Solidity is authoritative: a density's magnitude places the surface, and its
sign follows whether the voxel is solid.

`Voxel.ApplyDensityEdits(new VoxelDensityTransaction(session, edits,
densities, materials))` applies edits in order:

- `VoxelDensityEdit.Region(min, size, densityOffset, densityCount,
  materialOffset, materialCount)` replaces a box of densities (x-fastest) with
  a range of the transaction's densities. A negative density makes its voxel
  solid with the matching material, or keeps the voxel's own material when no
  materials are given; an empty voxel turning solid needs one.
- `VoxelDensityEdit.Sphere(center, radius, operation, materialSlot, strength)`
  and `Box(min, max, ...)` blend a brush in the scene's local frame. `Add`
  takes the union (newly solid voxels take the material), `Subtract` carves,
  `Smooth` moves densities inside the brush toward their neighbours' mean by
  `strength`, and `Paint` changes the material of solid voxels inside it.
  Add and Subtract also update voxels within two voxels of the brush so the
  surface beside it is placed exactly.

`Voxel.StampImplicit(new VoxelImplicitStampRequest(session, field, node,
boundsMin, boundsMax, operation, strength, materialSlot))` stamps any shape an
implicit field can describe (`ImplicitRecipe`: capsules, smooth unions,
offsets, placed and wave-roughened shapes) as one of these brushes. The Engine
samples the node at the centre of every voxel whose centre lies within the
bounds (grown by the two-voxel margin for Add and Subtract), divides each value
by the field's gradient so it reads as a distance in voxels even where the
field grows faster or slower than distance (a scaled or wave-displaced shape),
clamps it to four voxels either side of the surface, and applies it as a brush
of that shape: an implicit sphere stamps exactly what the sphere brush does.
The bounds must enclose the shape; anything outside them is untouched. The
field stays owned by ImplicitSurfaces and is only read during the call, so a
recipe can be disposed right after. `fixtures/csharp-voxel-stamp` carves a
smooth union of three capsules.

Brushes and stamps also keep the exact shape of what they cut (Hermite
crossings). On every edge between two voxels where an Add or Subtract
brush, or a stamp, made the voxel on its own side of the surface (the empty
one it carved or the solid one it added), the chunk stores where the shape
crosses the edge and the shape's normal there: a brush finds them on its own
analytic shape, a stamp from its field's gradient. Sharp placement solves each
cell's vertex from the stored crossings when every crossing of that cell has
one, so a box cut's edges and corners and a sphere's facets land where the
shape puts them rather than rounded at the cell scale. A cell where the edit's surface meets
ground it did not make mixes stored and estimated crossings, and is placed from
the densities alone, as a cell no brush cut is. Smooth placement keeps its
mass point but shades from the stored normals. Anything else that changes a voxel's shape, whether it is solid or its density
(a voxel edit, a region write, a smoothing brush, another brush over it), clears
the crossings of its six edges. Another material or state alone keeps them: a
scorch painted over a crater leaves its edges as they were cut.
The density receipt's `HermiteNormals` counts the crossings a batch stored.
They cost about 20 bytes per crossing and nothing to mesh. `fixtures/csharp-voxel-sharp` cuts a box and adds
a sphere at Sharp placement with the brushes alone.

An edit costs what it reaches, not the chunk it lands in. The Engine works out
which voxels' triangles a change can move: one voxel around it for the surface
itself, three for vertex occlusion, and the transition and one more for terrain
layers. It reconstructs those voxels' surface and splices it into the chunk's
last mesh, and it rebuilds the 8-voxel cubes of the chunk's surface collider
that hold them. The result is bit for bit the mesh and collider a full
reconstruction of the same voxels gives, so nothing drifts over repeated edits.
Voxel edits (`Voxel.ApplyEdits`) go the same way in a session with a
reconstructed material. The chunk's mesh is still sent to the renderer whole.

A chunk an edit reaches is reconstructed whole when it

- is reached from one side to the other along all three axes, where little
  of its mesh would be kept;
- draws a Blocky material without roughness, whose faces merge across the chunk;
- gains or loses a terrain layer, or weighs more than 16 of them;
- mixes cube materials with terrain layers;
- is waiting for a deferred residency change to install.

A failed rebuild restores the scene. Put the edits that belong together, such
as a crater and its scorch, or a tick's shots, in one transaction and refresh
once: each transaction gathers and sends the chunk again. The receipt reports
changed voxels, solidity changes, rebuilt chunks and meshing time.
`Voxel.ReadDensities(new(session, min, sizeX, sizeY, sizeZ))` reads densities
and materials back (borrowed until the next Voxel call). Residency operations
may carry a chunk's densities through `DensityOffset`/`DensityCount` into the
transaction's `Densities`, one density per slot; as everywhere, the slots
decide the sign. A classic voxel edit keeps the edited voxel's density
magnitude.

To save a scene that was cut, or a chunk before it streams out, read its
crossings too, and give them back with it:

```csharp
VoxelDensityReadRequest box = new(session, new(chunk.X * size, chunk.Y * size, chunk.Z * size), size, size, size);
VoxelDensitySample[] samples = voxel.ReadDensities(box).ToArray();
VoxelBodyCrossing[] crossings = voxel.ReadCrossings(box).ToArray();
// Later:
voxel.ApplyResidency(new(default, session,
    new[] { new VoxelResidencyOperation(VoxelResidencyOperationKind.Admit, chunk, 0, volume, 0, volume, 0, (uint)crossings.Length) },
    samples.Select(sample => sample.MaterialSlot).ToArray(),
    samples.Select(sample => sample.Density).ToArray(), false, crossings));
```

The chunk then has the mesh it had. Without its crossings it is drawn from its
densities: a cut's straight edges come out bevelled and its curves faceted. A
crossing is between a voxel and the next one along an axis, and belongs to the
first, so a cut at a chunk's low side is in the chunk before it: save every
chunk whose crossings changed, not only those with changed voxels. Cell states
are not in either read; `Voxel.Read` gives them.

## Collision follows the drawn surface

A chunk that a reconstructed surface is in collides with what it
draws: a cuboid for every cube-material voxel and for every reconstructed
voxel that no surface passes through (all 26 neighbours solid, or beside a
non-collidable solid), plus the chunk's reconstructed triangles. Each
triangle belongs to a voxel (the solid end of its dual-contoured edge, or the
first solid corner of its marched cell), so `CastRay` and picking still name
a voxel, a face (the axis nearest the surface normal) and the normal itself.
Cuboids are merged into boxes, and a merged Blocky rectangle is owned by the
voxels under it; a ray into either names the voxel under the impact. Character casts, overlaps, Dynamics and collision navigation use the
same shapes. Point and box queries in the shell between the surface and the
interior cuboids classify by the side of the nearest surface triangle.
Non-collidable materials contribute neither cuboids nor triangles. A chunk's
parts are kept when unchanged, and an edit rebuilds the triangles of the
8-voxel cubes it reaches.

Collision navigation samples a support's height and slope from the hit normal,
and where a curved or filleted floor (the rounded foot of a dual-contoured
riser) rises under the standing capsule's rim it rests the capsule on the
surface, within one step height. A stair of one-voxel risers drawn by dual
contouring is a run of rounded steps: its cell-centre heights vary by a few
centimetres, so a step height tuned to exactly one voxel can refuse an edge.

The character controller steps up a reconstructed ledge within its maximum
step height as it does a cube ledge. A dual-contoured riser leans a little, so
the capsule's sweep down meets the riser below its edge; the step takes the
tread above that contact. A ledge above the step height stays a wall.

Voxels taken out of the scene as a body keep this surface, to be drawn and to
collide: see [pieces of a smooth scene](voxel-bodies.md#pieces-of-a-smooth-scene).

## Distance level of detail

`VoxelScenePresentation.SetLevelOfDetail(new(presentation, coarseDistance))`
draws the smooth surfaces of a presentation's distant chunks from coarse meshes;
[cubes](#scenes-of-cubes) have levels of their own. Each update, the
Engine measures every chunk's cube from the camera of the lowest-ordered
primary view; a chunk farther than `coarseDistance` metres (by 10% more when it
switches, so a camera at the boundary does not flip it) is drawn coarse. A
presentation in the backdrop (`SetLayer`, `RenderLayer.Backdrop`) measures from
where that camera stands in the backdrop under its view's `SetBackdrop` link,
in backdrop units, and draws at full resolution without a link
([the backdrop](skies.md#the-backdrop)). Zero
draws every chunk at full resolution. Set the distance whenever the view calls
for another (a map view, open ground, caves): a call projects only the chunks
that change level, and repeating a distance costs nothing. Only the drawing
changes: collision, raycasts, picking and navigation keep every chunk's full
mesh.

- A coarse mesh is the chunk's reconstructed materials meshed from a lattice
  twice as coarse. Each sample stands for a 2 × 2 × 2 block of voxels, solid
  only where the whole block is, with its majority material and smallest
  density, so the coarse surface lies on or inside the fine one. Tile
  coordinates, triplanar textures and terrain layer weights stay in voxel units
  and match the fine mesh. In a session with terrain layers the chunk's cube
  materials are in it with their full-resolution faces; in another a chunk where
  [cubes touch](#scenes-of-cubes) the smooth voxels has none and stays fine.
- Coarse chunks meet each other without seams, as fine chunks do. Against a
  fine neighbour every open edge of a coarse mesh carries a skirt reaching one
  coarse cell into the solid and as far toward the neighbour, which closes both
  the step and the gap where the two surfaces stop short of each other.
- While a presentation of a session draws coarse, the session keeps every
  meshed chunk's coarse mesh beside its full mesh, so a chunk the camera
  leaves behind turns coarse with no meshing, and a refresh or a camera move
  never meshes. Setting a distance on a session without them builds them all
  once, in parallel; setting zero on the last such presentation drops them.
- A coarse mesh reads two voxels into each neighbour, so a change to the
  voxels of a chunk rebuilds the coarse meshes of it and its 26 neighbours,
  off the update; an eviction rebuilds none. A deferred residency transaction builds them on its worker
  with its meshes, and they install together. A synchronous change (an edit,
  a transaction without `Deferred`) drops them and builds them on a worker
  afterwards, installing like a deferred transaction, usually by the next
  update; until then those chunks are drawn from their full meshes. Their
  meshing time is counted in the transaction's `MeshMicroseconds` when it is
  synchronous.
- Chunks with an odd edge are always drawn at full resolution.
  `VoxelScenePresentationReadout.CoarseChunkCount` reports how many coarse
  meshes are drawn.

### Scenes of cubes

Materials drawn as cubes have five levels instead, with cubes 2, 4, 8, 16 and 32 times
as wide, in every session without terrain layers, also beside smooth ground. Where
cubes would be smaller on the screen than two pixels they are drawn twice as wide,
twice as far away twice as wide again, and so on, each level in sections as many cubes
wide as a chunk: 32 times as far costs no more meshes than near by. Only the meshes drawn are on the GPU.
`SetLevelOfDetail` does nothing to them, as this does nothing to smooth surfaces: where
far ground and far walls are to grow coarse together, set its distance to where the
cubes do.

A game asks for another size with `RendererSettingsRequest.SmallestCube` or
`RustyEngineProductSmallestCube`, in whole pixels; zero draws every cube. Its
players have the same as "Distant cubes" among the
[video options](renderer-settings.md#video-options), which a game that has shown
no scene of cubes leaves out. A change shows while playing.

- The size is in pixels of the surface, so a larger window or a 4K screen shows
  more of the small cubes. At a render scale under 1 no cube is drawn smaller
  than a pixel drawn. Cubes of 6.25 cm take a pixel 58 m away at 1080p and 60
  degrees, and two at 29 m.
- A view narrower than 50 degrees is a zoom: only what it sees is drawn from
  smaller cubes, sharpening over a few frames, and that is kept for 150 updates
  after it, so looking through a scope again costs nothing more.
- Where cubes touch smooth voxels both are drawn fine, however far, in the whole chunk and
  in no wide section over it: the smooth surface ends at the cubes as they stand, so a wide
  cube a little higher, lower or not there at all would leave a hole. What stands
  clear of the ground has its levels: a house's upper floors, a bridge, a tower. Water and
  other see-through cubes do not count, as the ground goes on beneath them.
- A wide cube stands where at least four of the eight under it do, so walls
  and floors one cube thick stay, and posts and blades of grass go. It also
  closes a gap one cube wide in a sheet one cube thick, such as the joints of
  a wall whose stones stand out. It has the material that shows the most of
  its open sides, the upper ones first; where those are of several, the sides
  beside them count too.
- So a line one cube wide, a glazing bar or a joint, goes whole where cubes
  are drawn wider, and leaves no dots where two cross. Lines two wide and
  signs of two by two stay one level longer.
- A material that glows (emission above 0) counts four times, so a line of
  light one cube wide stays: a narrow lit window or a lantern is seen from far
  away. It can grow by a cube at each edge. A single glowing cube goes. A slot
  counts while one of the session's presentations binds it to a glowing
  material: binding it to another makes the far cubes of the chunks that show it
  again on a worker, as an edit there does, and once it is dark they look as if
  it had never been lit.
- Where two levels meet, a small mesh of the faces neither has closes the step.
- Another level comes in over a fifth of a second, face by face, and only then
  do the faces before it go. Both are drawn meanwhile; shadows, rays and the
  baked light have the new one from the start.
- Pictures are as large on wide cubes as on narrow ones. Tone and relief drawn
  by a product's shader from tile coordinates carry on through a change of
  level: a wide cube shows the tones of the small ones it stands for, which
  flicker far away. For one tone a cube, take it from
  `floor(surface.uv / surface.cube_width) * surface.cube_width`, and let it
  fade as `fwidth(surface.uv) / surface.cube_width` nears 1, a cube a pixel.
- Levels take in a change on a worker thread, one batch at a time and at most
  four a second. What is near shows it at once, and what is far when its level
  has it. Ground that streams in is drawn by its small cubes until then.
- A change of level is no change to the baked indirect light. What was baked
  from cubes wider than a fifth of the probes' spacing bakes again when smaller
  ones take their place: light leaks through walls that wide.
- Until a camera is seen, a scene of more than 64 chunks is drawn from its
  widest level, so one made before its first view does not send all its chunks
  first.

### Relief of half cubes

Walls that break in cubes of 6.25 cm can have rivets, seams and grooves of 3 cm.
A game draws a small picture for a material, and near the viewer the Engine cuts
it, one half cube deep, into the sides that show:

```csharp
engine.Graphics.SetCubeRelief(new(plate, Picture: """
    ############
    #..........#
    #.#......#.#
    #..........#
    #..........#
    #.#......#.#
    #..........#
    ############
    """, Border: 4, Wear: 0.2f));
```

- **The picture** is rows of text, the top one first. A character is a half cube:
  a dot is cut, anything else stays. Rivets are what stays in a field that is cut.
- **It is laid like the frame of a window** on each flat patch of the material:
  `Border` half cubes at each side (8 at most) keep to the patch's edges, and what
  is between them is repeated. So a plate of any size has its rim and its rivets in
  the corners, and a hole that is shot has the rim around it too. With a border of
  0 the picture repeats through the world, for tread plates and planks.
- A cube stays whole where the patch's edge turns beside it, so a line of cubes laid
  diagonally is not cut to pieces.
- **`Wear`** is the share of outer edges that is chipped, 0 to 1.
- Materials with equal requests share their patches, such as a plate and its worn
  cubes. A material without a picture stays as it is and costs nothing.

**Only the drawing is cut.** What stands, collides, breaks, is picked, saved and sent
to other players is the whole cubes. A thing one cube thick that shows on both sides
is not cut, so nothing gets holes.

The cubes of a scene have it, and [voxel bodies](voxel-bodies.md#on-the-screen): a piece
shot out of a wall keeps its relief as it falls and lies, and some of the
[cubes that fly off](voxel-bodies.md#what-goes-flies-off) are half cubes. A presentation
takes the pictures of its materials when it next takes the materials, so state them
before it is made. A mesh of `CreateCubeMesh` has it with `Relief`, for the nearest of a
field's meshes: the planted tree that is hit is then the same as the body it becomes.
In a scene with smooth ground its cubes have it down to the ground: of a cube with
smooth ground against it, the halves on that side stay whole. Smooth materials have
none, and neither has a scene with terrain layers.

Relief is drawn as far away as a half cube is as wide on the screen as `SmallestCube`,
and at least two pixels: 14.5 m for cubes of 6.25 cm at 1080p and 60 degrees. So it
goes before cubes grow wider, and what it costs follows what is near, not the size of
a level. Threads make it. A hole that is shot shows in the same frame, and its relief
with it, unless that would hold the update for more than 4 ms; then the relief comes
some frames later, and the 2 m blocks the hole is in are whole cubes until then.

Shadows and rays meet it where it is drawn. Baked indirect light does not follow it:
the light around a wall stays when its relief comes or goes.

Players switch it off with "Surface relief" among the
[video options](renderer-settings.md#video-options), which a game that has shown none
leaves out. A game does with `RendererSettingsRequest.SurfaceRelief` or
`RustyEngineProductSurfaceRelief`.

## Scatter

Grass, bushes, stones and flowers grow on a presentation's ground through
`engine.VoxelScenePresentation.SetScatter(new VoxelSceneScatterRequest(
presentation, scatter, appearance, material, slots, density, radius))`. The
product names what grows (a static-mesh `Appearance` drawn with a
`Material`), on which material slots (all when none are named), how densely
(copies per square metre of ground) and how far from the camera of the
lowest-ordered primary view (for a backdrop presentation, from where that
camera stands in the backdrop, in backdrop units, as the level of detail
measures); `with` sets the rest: `Fade` (the last metres of
the radius over which copies shrink into the ground, a quarter of it by
default), `ScaleMin` and `ScaleMax`, `TintLow` and `TintHigh` (linear colours
each copy's colour is drawn between), `SlopeLimitDegrees` (35 by default),
`Align` (0 stands copies upright, 1 along the ground's normal),
`CastsShadows` (off by default), `MaximumInstances` and `Seed`. `scatter` is the
product's key: setting it again replaces that scatter, and
`RemoveScatter(new(presentation, scatter))` removes its copies.
`SetScatter` refuses (`CSHARP_VOXEL_SCENE_SCATTER`) only a finite density
above 64 copies a square metre and a radius, fade, scale, tint or alignment
that is not finite; anything else out of range grows as given and is warned
of once in the runtime diagnostics with the same code (an infinite density,
like one not above 0, grows nothing), and a slot past 65535 is no
material's. The Engine owns the rest:

- **Where.** On every full-resolution chunk within the radius, the Engine
  samples the chunk's drawn triangles: a jittered grid over the ground in
  absolute coordinates gives each grid cell one candidate spot, kept on every
  upward triangle of a named slot, within the slope limit, whose footprint
  holds it (`svc_mesh::scatter`). So the same ground grows the same copies
  whichever chunk meshed it and every time it comes back into reach, ground is
  covered evenly whatever its triangles' sizes, and a ledge over the ground
  grows its own. Each copy's scale, tint and turn about its up axis come from
  a hash of its spot.
- **Drawing.** A chunk's copies of one scatter are one scatter patch, a child
  of the chunk's node: one instanced draw per mesh group, culled by the
  patch's bounds. Each copy is a 64-byte row of one renderer buffer (its
  place, turn, scale, tint and rank), up to the device's ceiling ([budgets
  and readout](vegetation-fields.md#budgets-and-readout)), and with compute the renderer selects
  copies one by one on the GPU ([levels of detail and
  thinning](vegetation-fields.md#levels-of-detail-and-thinning)), so draw
  lists, culling and shadow casters hold no copy at all. Copies are never
  nodes, entities, colliders or pickable, and the indirect light volume does
  not see them. They shrink toward their origin over the
  fade distance from the camera, in the vertex stage and the shadow pass
  alike, so nothing pops at the edge of the radius. The material's wind
  sways them: bend grows with height above each copy's own origin. A
  [terrain layer material](#blending-terrain-layers) draws its base, layer
  0, alone on copies, whatever weights the mesh has.
- **Following the ground.** A patch is placed when its chunk comes within
  the radius and removed when the chunk is 10% farther (so a camera at the
  boundary does not rebuild it), when the chunk is drawn coarse (distant
  chunks grow nothing), or when the scatter changes; an edit or remesh places
  the chunk's patches again, and a world-origin rebase moves them with their
  chunk. Nearer chunks come first within `MaximumInstances`, and the budget
  follows the camera: a step that makes another chunk nearest moves the
  copies to it. A chunk the budget leaves bare is counted once and not
  sampled again until it remeshes. Beyond full-resolution chunks, a
  [vegetation field](vegetation-fields.md) layer of the same key, seed and
  density grows the same spots over product-sampled ground, so the scatter
  can hand its copies over at its fade.
- **Keeping out.** `SetScatterExclusions(new(presentation, boxes))` replaces
  the presentation's exclusion boxes (`VoxelSceneScatterExclusion(min, max)`,
  axis-aligned in the scene's space), such as the ground under built floors
  and stairs and inside walls and posts. No scatter places a copy whose base
  falls inside a box; the ground itself is not edited. The chunks a box added
  or removed touches are placed again, and the others keep their patches. A
  box stays where it is when the world origin rebases, as collision meshes
  do. A box under a floor needs to reach a little below the floor's base to
  cover ground that dips under it.
- **Lifetime.** The scatter keeps a copy of the material from when it was
  set, and holds the appearance: disposing the appearance while a scatter
  grows it is refused. Every mesh slot draws with the scatter's material.

`VoxelScenePresentationReadout.ScatterPatchCount`, `ScatterInstanceCount` and
`ScatterOverBudgetCount` report the patches, the copies they hold and the
chunks a budget left bare. Sampling runs only for chunks coming into reach,
not at mesh time: the samples are not stored with the chunk, so
ground that leaves reach and comes back is sampled again, into the same
copies.
Drawing is the cost that matters: masked grass cards are overdraw.
`fixtures/csharp-voxel-scatter` grows grass clumps and bushes on a dual
contoured hill.

## Cost

Reconstructed chunks mesh from the chunk and a one-voxel halo of its
neighbours. A change builds each rebuilt chunk's mesh and collider together, in
parallel when it rebuilds several chunks. A cube chunk's face tests read its
26 neighbours through references resolved once per chunk. One residency, edit
or density call meshes each chunk it touches once, after all its writes. A
chunk's surface depends on all 26 neighbours, though, so each later call
remeshes the resident neighbours of what it admits, replaces or edits; an
eviction leaves them as they were. A product filling a
space behind a loading wait trades the longest call against the total through
its slice size; larger, contiguous slices leave fewer resident neighbours to
remesh. Reconstructed vertices are split per texture face and crease, so a
smooth chunk draws more vertices than its cell count suggests. A coarse mesh
draws a fraction of its fine mesh's triangles, skirts included.

A chunk of cubes that no reconstructed surface is in costs the same in a scene with
smooth ground as in one without: 0.12 ms on one thread and 9 kB for 32³ cells of halls with
doors (a Ryzen AI Max+ 395). In a wooded valley of 32³ chunks whose soil is dual contoured, a chunk
with both took 1.9 ms on average and 75 kB, and one of soil alone 1.7 ms and 71 kB.

`VoxelSceneReadout.MeshMicroseconds`, and the same field on edit, residency
and density receipts, report the meshing time of the chunks the last change
rebuilt, summed over chunks. The `svc-mesh` example `smooth_chunk_meshing`
times each mode per chunk on a 180-chunk dungeon of 16³ one-metre chunks, and
the `engine-spatial` example `smooth_residency_load` admits that dungeon in
one call and in slices, collision included (release builds).
`VoxelSceneReadout.MultiLoopCells` counts the dual-contoured cells of the
resident meshes that the surface passes through more than once (a sheet thinner
than a voxel, two surfaces meeting in one cell): each has one vertex, which
pinches its sheets together.
