# Voxel bodies

`engine.VoxelBodies` holds destructible objects made of voxels: a pillar that is
shot through and drops its top, a door that comes off its frame, a crate that
goes to pieces. The C# API calls these voxels cells, and so does this page. The
product creates a body and says what its materials resist. The Engine keeps the
cells, lands batches of hits on them, finds the pieces that come loose and gives
each its own identity.

What fire, water and blasts do to bodies is in [a world that reacts](reacting-worlds.md).

```csharp
VoxelBodyRegion foot = new(default, size with { Y = 1 });
VoxelBody pillar = engine.VoxelBodies.Create(
    new VoxelBodyCreateRequest(size, cellSize: 0.125, corner, materialSlots, new[] { foot }));

VoxelBodyEditResult hit = engine.VoxelBodies.Edit(
    new VoxelBodyEditRequest(pillar, VoxelBodyBrush.Sphere(impact, radius: 0.3f, power: 2, scorch: 0.1f)) with
    {
        Resistances = resistances,   // what each material slot withstands
        Scorches = scorches,         // how each looks burnt
        RubbleBelow = 12,            // smaller pieces come back as rubble
    });
foreach (VoxelBodyPiece piece in hit.Pieces.Span)
    fragments.Add(engine.VoxelBodies.Take(piece.Body));
```

[`csharp/Rusty.Engine.VoxelBodies.Example`](../csharp/Rusty.Engine.VoxelBodies.Example/Program.cs)
runs the service through the Engine's real services without a window: it cuts a
pillar, follows its top as it falls onto a box and the ground, and shoots it again
where it lies. It also shows a wall while it is shot through, and fells a tree of a
voxel scene and puts it back as voxels where its halves came to rest.

## The grid

A body is a box of cells, `CellSize` metres along each edge. Its position is the
box's minimum corner, right-handed with y up, and the middle of cell
`(x, y, z)` is `(x + 0.5, y + 0.5, z + 0.5) * CellSize` from there before the
body is turned. Arrays of cells go x fastest, then y, then z.

Each cell has a material slot and a cell state (`VoxelCellState`: a quarter turn
and a variant), the same as a voxel scene's. Slot 0 is empty.

**A body's cells keep their addresses for its whole life.** Its grid is never
cropped, so a hit, a drawing and a saved note about a cell stay right after any
number of cuts. A piece that comes loose has a grid of its own, cropped to its
cells: its cell `c` was its parent's cell `c + Offset`, and it starts out exactly
where those cells were.

## Support

The cells in `SupportCells` hold the body in place. It is fixed while one of them
is left, and free to move once the last has gone. The product chooses them: the
foot of a pillar, the hinges of a door. `ProtectedCells` survive every brush.
Both stay with their cells when a piece comes loose.

A body that stands still is solid to the smoke, heat and water of a
[voxel place](voxel-places.md#edits-doors-and-what-lets-things-through).

## An edit

`Edit` takes every hit that lands on one body in the same moment. Landing them
together costs less than one at a time, and gives the same result in any order:

1. **Cut.** A brush is a sphere or a turned box and covers the cells whose middle
   is inside it. It removes those whose resistance is at most its `Power`, judged
   by what they were before the batch. A slot without a resistance gives way to
   any brush that cuts. A negative `Power` removes nothing.
2. **Scorch.** The cells left within `Scorch` metres of the brush's shape take
   the look their material's `VoxelBodyScorch` rule names, once each. A rule that
   keeps the slot only changes the variant: the cell looks burnt and resists as
   before. A rule can also name another slot, which changes the material.
3. **Split.** Cells hold together by their faces, not their edges or corners.
   Every piece with a support cell stays in the body, and a piece without one
   comes free, however firmly the rest still stands. Without any support left,
   the largest piece stays (of equal ones, the one with the first cell) and keeps
   the body's identity. The pieces that come free become bodies, or rubble when
   they have fewer than `RubbleBelow` cells. With `Split` false, loose cells stay
   where they are until a batch that splits.

`Cells` says what single cells become, for a product that knows: a slot, or nothing
with slot 0. Resistance and protection have no say in it, and the batch's brushes
leave those cells as said. [Fire](fire.md#bodies) burns bodies this way.

**Coming apart.** `Shatters` names brittle materials. What is left of them within `Reach`
of a brush cracks into shards some `Shard` metres wide, each a piece like others, and no
cell is lost by it, whether or not the brush cuts. `Jolts` are blows to the glue of a
[cube object](cube-objects.md): parts whose joint is weaker than what comes to it come off
whole. `Burst` is how fast all of that leaves the blow.

The result times the two parts of the work: `EditMicroseconds` for the cells and
`PhysicsMicroseconds` for the bodies in a Dynamics world, zero for a body in none.

Brushes are placed in the world unless `InBody()` says otherwise, so a hit found
on a body that has moved or turned needs no conversion.

The result says what happened to every cell: `After` counts what is left in the
body, `Pieces` lists the new bodies, `Rubble` the fragments with their materials
and middle, and `Destroyed` what was removed, by material. `Regions` are the
changed parts of the grid by 16-cell block. A batch that changes nothing returns
`Changed` false and raises no revision.

### What goes flies off

With `Debris` an edit has the voxels it takes away fly off as the cubes they were. It is
one option of `VoxelBodyEditRequest`, of `VoxelEditTransaction` for a session's voxels,
and of the rules of [`VoxelUpkeep`](#kept-up-with-fire-blasts-and-edits), and a game
writes nothing else for it.

```csharp
bodies.Edit(new VoxelBodyEditRequest(wall, hit) with { Debris = new(400), DebrisMatters = matters.Debris });
engine.Voxel.ApplyEdits(new VoxelEditTransaction(session, hole) with { Debris = new(400) });
```

- **What flies** is each voxel that was destroyed or came off as rubble, as many as
  [the amount](#how-much-of-it) says. A cube is born where its voxel was, as large, turned as
  its body was and with the voxel's own faces: their materials, tone and glow, and the corner
  shade gone. Of a material with [relief](smooth-voxel-surfaces.md#relief-of-half-cubes) some
  are half cubes. A piece that becomes a body flies as that body and throws nothing, and a body
  that no presentation shows throws nothing either.
- **How** is in `VoxelDebris`: `Speed` along the way that is open to it, out of the hole,
  `Spread` away from that, a `Push` for all, `Gravity`, `Seconds` and `Tumble`.
  `new VoxelDebris(most)` has numbers to start from. What it broke out of gives it its own
  speed on top.
- **By material**, `DebrisMatters` say how many of its voxels fly, how fast and how long, how
  they bounce and slide, and how many are half cubes. A `MatterTable` has rows for glass,
  wood, stone, metal and earth (`Debris`).
- **By hit**, `DebrisHits` give the debris of each edit, or of each of a body's `Cells` and
  then `Brushes`, a push, a share and a speed of its own: `new(push)` for a blast's wind,
  `Drops` for what crumbles, `Burnt` for what the fire ate, `None` for what is taken away
  with care. `AddDebris` makes them of what a blast broke and a fire took, beside `AddEdits`.
- **It meets the world.** Cubes bounce off the voxels of the session and of the bodies
  around them, seen or not, as those are now: a hole lets them through and a door that swings
  sweeps them. Meshes, terrain and characters stop them where the camera sees those. They do not meet
  each other, cast no shadow, and one that is faster than about ten cells in a frame may
  pass through a wall of one voxel.
- **It is gone by itself.** Each goes in its own time in the second half of `Seconds`, as it
  gets smaller. Nothing of it is state of the game: no save, receipt or snapshot of the
  bodies has it, and sounds stay with [impact sounds](impact-sounds.md).

### How much of it

Two numbers of `VoxelDebris` say how much debris an edit makes, and two of the game as a
whole go over them:

- **`Share`** is how many cubes fly for each voxel that went. 1 is one for one. 0.5 has every
  other voxel fly, picked evenly over the hole. With more than 1, voxels come apart into
  half cubes: up to 4 some do, in four each, and the rest stay whole; at 8 all are in eight.
  The share of the material's row (`DebrisMatters`) and of the hit (`DebrisHits`) are times
  this one, so that glass can fly in splinters where stone stays whole.
- **`Most`** is how many cubes one edit throws. Where the shares would have more, they are
  less for all of its voxels alike: a hole of a thousand voxels with a share of 4 and 1,500 at
  the most throws 1.5 for each.
- **`Voxel.ConfigureDebris`** says both for the whole game: a share that goes on top of every
  edit's, and how many cubes there are at once. It is what a video option of the game would
  set. A game that says nothing has `VoxelDebrisSettings.Default`: 1, and 4,096 at once.
  There are never more. One edit throws at most half of what is free of it, and once more
  than half are there, the cubes nearest their end shrink away early. So there is room
  again within a second, and nothing vanishes at a stroke.

```csharp
kept.Rules = kept.Rules with { Debris = new(1_500) with { Share = 0.5f }, DebrisMatters = matters.Debris };
// Glass comes apart, whatever the rest does.
matters[glass] = Matters.Glass with { Debris = Matters.Glass.Debris with { Share = 3 } };
// On a weak machine half of all that, and no more than 2,000 at once.
engine.Voxel.ConfigureDebris(new(0.5f, 2_000));
```

To find what suits a game while it runs, `engine.debris 0.5 2000` in the live-debug console
sets the game's two numbers, and `engine.debris` alone tells them and how many cubes there
are just then. A renderer has room for 16,384, and 2,048 on a software adapter; past that
the oldest make way.

**A cube or a body?** Up to about 27 cells a loose piece can go as cubes: give that number
as `RubbleBelow`, or as `SmallestBody` of the upkeep. In a cloud of debris nobody misses
such pieces, and as bodies they cost the solver for as long as they move. A pillar cut into
45 blocks of 27 cells took up to 2.9 ms of a physics step as bodies, and 0.6 as cubes. But
cubes are gone in a second or two: where what comes down is to lie there as a heap, keep the
number low.

**What it costs** the graphics card at 1920 x 1080 in the hall of `rusty demo cubes`,
in the quarter second it costs most, right after the hit, and half a second later:

| | RTX 3080 | Radeon 8060S |
| --- | --- | --- |
| a shot, 20 voxels: a `Share` of 0.5, 1 or 4 | 0.07 ms, then 0.05 | 0.06 ms, then 0.04 |
| eight shots, one after another | 0.13 ms, then 0.08 | 0.12 ms, then 0.06 |
| a blast, 1,800 voxels: a `Share` of 0.5 | 0.32 ms, then 0.16 | 0.32 ms, then 0.16 |
| the same, 1 | 0.46 ms, then 0.22 | 0.44 ms, then 0.22 |
| the same, 4: 7,200 cubes | 0.60 ms, then 0.29 | 0.61 ms, then 0.28 |

Moving them is up to 0.1 ms of that however many fly, since the card moves them side by
side; the rest is drawing, by how much of the picture they cover. The moving comes first in
a frame, so on a card that sleeps between frames, as in a game that leaves it little to do,
it reads up to four times as long. With nothing in the air there is no cost.

On the processor (Ryzen AI Max+ 395) the call that throws takes 0.4 ms more for a shot and
1 ms for the blast, whatever the share: most of it is to find what the cubes bounce off.
Each call while they fly takes 0.1 more.

## In a Dynamics world

`Bind` puts a body into a Dynamics world where it stands. It collides as the
cells it has, so its holes let things through, and it weighs what its solid
cells do.

```csharp
DynamicsBody body = engine.VoxelBodies.Bind(new VoxelBodyBindRequest(pillar, world, density: 2000));

DynamicsRayHit aimed = engine.Dynamics.CastRay(new DynamicsRayCastRequest(world, muzzle, aim, 100));
if (aimed.VoxelBody != default)
    engine.VoxelBodies.Edit(new VoxelBodyEditRequest(aimed.VoxelBody, VoxelBodyBrush.Sphere(aimed.Point, 0.3f)) with
    {
        Impulses = new[] { new VoxelBodyImpulse(aimed.Point, aim * 400) },
    });
```

**What it weighs.** `VoxelBodyProperties.Density` is in kilograms per cubic metre
of cell and counts for the cells of every material without a weight of its own.
`Weights` gives those:

```csharp
DynamicsBody body = engine.VoxelBodies.Bind(new VoxelBodyBindRequest(wall, world, density: 500) with
{
    Weights = new VoxelBodyWeight[] { new(brick, 1_800), new(iron, 7_800), new(charred, 200) },
});
```

A wall with a door in it then balances where its bricks are, and floats, tips and
is pushed by that. A cell painted with another material, as when it chars, weighs
what that does, which wakes the body. Its pieces weigh by the same table for as
long as they are in the world, and `SetProperties` leaves it alone.
`Dynamics.Read` has the mass and its centre. A product that names its materials in a
[`MatterTable`](reacting-worlds.md) has the weights there, as `matters.Weights`.

It is an ordinary `DynamicsBody` from there: `Dynamics.Read` and `ReadWorld` tell
its motion and contacts, and joints, ropes, water and `MoveBodyKinematic` work on
it. Its Dynamics position is the grid's corner, as the body's own is. Only
`UpdateBody` does not apply, since the mass is the cells'; `SetProperties` changes
the rest. A body that support holds does not move, whatever pushes it, until its
last support cell goes.

**Following it.** `Read` gives the place the solver has now, and an edit starts
from there, so nothing has to be copied across. `SetPose` moves the body that
collides and keeps its velocity.

**Cutting it.** An edit changes the shape, mass and balance at once, without a
step. Each piece is a body in the same world from the moment it comes loose, with
the parent's properties and moving as its cells were: `VoxelBodyPiece.DynamicsBody`
names it in contacts, and `TakeDynamicsBody` gives the product its handle. Rubble
says how fast it was moving, for debris to go on from. A joint or rope stays with
the body that keeps the identity, even when the cell it was fixed to left with a
piece.

**Pushing it.** `Impulses` go in once the cut is made. Each goes to the body or
piece with a cell nearest its point, and between a stump and what was cut off it,
to the loose one. Without a Dynamics world they do nothing.

**Breaking as it falls.** `ListenForBlows` says how fast a blow each material stands, and
`ReadBlows` tells those that were harder: where, on which cell, how fast and with how many
joules. What only rests on a body, or meets it as it is put there, is no blow.
[`VoxelUpkeepRules.Knocks`](cube-objects.md#breaking) turns them into edits.

**At rest.** `ReadRests` tells which bodies came to rest and which were stirred since it was
last read, at a cost by what is awake.

**Aiming.** `Dynamics.CastRay` meets every enabled body as it is now, cuts since
the last step included, and names the voxel body, the cell and the point in the
body's own frame. It does not meet the static environment: when a wall may be in
the way, compare `Distance` with a `Spatial.CastRay` along the same line.

`ContinuousCollision`, on in the short constructor, keeps a piece that is thrown
fast from passing through a thin wall, and one that falls a few metres from ending
inside the piece it lands on. A slow piece pays nothing for it, and pieces blown
apart next to nothing. Many sent into each other at once do: 400 of 4 by 4 by 4
cells at 15 m/s, every way, take 8 ms in the first tick and 5 ms without it.

A crowded world is stepped on up to eight threads, half of what the machine has. A
crowd is 256 awake bodies, where a voxel body counts as four and one more for each 64
cells: 37 pieces of 6 by 6 by 6, or four of 16 by 16 by 16. Fewer are done sooner on
the update's own thread. Beside programs that keep every processor busy a crowd's step
takes up to 1.6 times as long on Windows, and three to five times on Linux, where a
game may not go before them. In a browser there is only the one thread, and a crowd
takes several times as long.

Disposing the `DynamicsBody` takes the body out of the world and leaves it where
it last stood; destroying the world does so to every body in it. Disposing the
`VoxelBody`, or cutting its last cell, removes both.

## On the screen

A presentation holds materials and a way of drawing. Any number of bodies are
shown in one, and the product shows each body once:

```csharp
VoxelBodyPresentation debris = engine.VoxelBodies.CreatePresentation(
    new VoxelBodyPresentationCreateRequest(materials) with { FaceMaterials = faceMaterials });
engine.VoxelBodies.Show(new(debris, pillar));
```

From then on the drawing follows by itself. A cut, a scorch, a step of the
Dynamics world the body is in and `SetPose` all show in the frame of the call that
made them, however many there were. A piece that comes off is shown as its parent
is, whether or not the product took its handle, and a body whose last cell went is
gone from the screen. `Show` with `Visible` false hides one body; disposing the
presentation takes away the drawing of all of them and leaves the bodies.

The bindings are those of `VoxelScenePresentation`, by slot and by slot, variant
and face, so a section detached from a scene keeps its look with the same tables.
The presentation holds its materials while it lives, and a change to one shows on
every body. A slot without a material draws in the fallback colour and is warned
about once.

Create the presentations while the level loads. Each has the shaders of its
materials made as it is created, which takes some 75 ms on other threads, and is
part of what `Graphics.ReadResourcePreparation` counts. A new body shown before
they are ready is not on the screen until they are. One that takes the place of
something on the screen is never missing: a piece that breaks off, a section taken
out of a scene, a body whose presentation changes. If its shaders are not ready,
that frame waits for them.

`Drawing` is how the bodies are drawn, and `UpdatePresentation` changes it on a
running game. A [piece of a smooth scene](#pieces-of-a-smooth-scene) is meshes with
any of them. `Volume` and `Meshes` show the same cells with the same materials,
cast and receive shadows and take decals. `Automatic` gives each body the one that
is cheaper for what it is doing:

- **`Volume`** puts the cells themselves on the GPU and walks rays through them.
  An edit uploads the cells it changed and builds no mesh. A body of more than 1024
  cells along an edge, or with a cube that has a [slope](cube-objects.md#slopes), is
  meshes all the same.
- **`Meshes`** merges the cells' faces into one mesh for each block of 16 cells a
  side, or one for all of a body of 32 or fewer a side. An edit meshes the blocks
  it reached, once for a whole call.
- **`Automatic`** draws what stands as meshes and what moves as volumes, and
  changes a body over [as it comes to rest or is hit](#automatic).

Ray-traced shadows, occlusion and global illumination meet a body either way, and
so does the [probe volume](lighting.md#indirect-light-the-probe-volume)'s bake:
a room of either is as dark, and a breach lights it. The bake follows a cut of a
volume by the cells it changed, and one of a mesh by the block it is in.

Choose `Automatic` for anything that stands and comes down. Where a product knows
better, choose `Meshes` for what stands still or fills the view: walls, cover, a
heap that has come to rest. It costs the GPU least there, but the CPU by the mesh in
every frame that shadow casters move. Choose `Volume` where pieces are many or hits
come fast: from a hundred or two pieces in the air at once it is cheaper, near or far,
and an edit costs it a fraction of the CPU time and almost no upload. It costs the
GPU by the pixels its bodies cover, once in the view and again in every shadow map
redrawn for them, so a body that is edited all the time wants few shadowed lights
around it. A lamp with a cell within half a metre of it draws that body twice.
The scene's own voxels are always meshes, and [small
cubes](voxel-budgets.md#small-cubes) do not make tracing them cheaper.

`CornerOcclusion` darkens the corners between the cells, either way. With the
strength the scene has from `Voxel.ConfigureVertexOcclusion`, a section taken out
of it keeps its shade. The cells of a body shade each other, not the scene around
them: where the section met the rest, the shade goes with the contact.

MSAA smooths the edges of a volume's cells and panes as it does a mesh's: a pixel
that sees one face is lit once, and one on an edge follows a ray for each sample
and is lit once for each face they meet.
The edges of the holes in a grate are smoothed too, which a mesh's are not, and
the line where two volumes stand on or cut into each other. Where a volume and a
mesh do, that line stays stepped: a volume's face has one depth in a pixel. At 1920×1080
on a Radeon 8060S, 4× MSAA adds 0.8 ms to the 1.7 ms the fixture's corridor takes,
and 0.3 ms to the 0.7 ms of its meshes; the temporal modes smooth both for 0.6 ms.

Cubes whose material has [relief](smooth-voxel-surfaces.md#relief-of-half-cubes) show it
near the viewer, either way. A piece that breaks off has it in its first frame. When
many break at once, or a large one does, some have it a few frames later. A body of
more than 512 cells along an edge or two million in all shows none while it is a volume.

`SeeThroughSlots` names the materials that do not hide the cell behind them, such
as glass or a grate: those a scene has from `Voxel.ConfigureMaterialOcclusion`.
Two cells of one such slot still hide their shared face. A material that blends or
has holes needs its slot there, or the cells behind it are missing where it is
looked through. [Windows and grates](#windows-and-grates) says how each drawing
shows them.

### Without volumes

An older GPU walks rays slowly. The fixture's corridor at 1920×1080, in milliseconds
a frame intact, in a firefight and in sustained fire:

| GPU | Volumes | Meshes |
| --- | --- | --- |
| GeForce GTX 1050 | 38 / 49 / 49 | 13 / 15 / 12 |
| Intel HD 630 | 113 / 181 / 176 | 56 / 67 / 60 |

So the `voxelVolumes` [renderer setting](renderer-settings.md#video-options) turns
volumes off, and the player's Low preset does: every body is then meshes, whatever
`Drawing` its presentation has. A product looks for no GPU itself. One that wants to
start that way sets `RustyEngineProductVoxelVolumes` to `disabled`. A change on a
running game reaches each body as there is time for it, in the frame that has all of
its meshes. A software adapter refuses the setting and draws meshes: they cost it less
than half as much. `RendererSettings.Read().Effective.VoxelVolumes` says which it is,
and `ReadPresentation` counts the bodies that are meshes.

### Windows and grates

A cell of a material with holes (`Mask`) or one that blends (`Blend`) looks the
same in a mesh and a volume, and light, rays and the probe volume's bake pass both
alike. Where they differ, the volume is the more exact:

- **Panes behind panes.** A volume blends the faces a ray meets from far to near. A
  mesh blends them in the order they lie in it, which is wrong from some sides.
- **The shadow of a one-sided grate.** A mesh's shadow map draws only the faces
  turned away from the light, and a grate that lies against a wall has none there, so
  it casts nothing on it. A volume's casts its bars.

A blended cell casts no shadow unless its material has `TranslucentShadow`
(dark opaque shadow) or `ShadowTransmission` (tinted directional sun shadow;
[glass](materials-and-shaders.md#glass-refraction-and-tinted-sun-shadows)).
Thin glass refraction (`MaterialRequest.Refraction`) also draws on blended
volume cells as on meshes.

Windows cost a volume more than walls: each pixel of glass is one more lit surface.
In the fixture's corridor at 1920×1080 on a Radeon 8060S, panes along both walls and
grates in the ceiling add 1.5 ms to the 1.7 ms its volumes take, and 0.1 ms to the
0.7 ms of its meshes. A pane that covers little of the view adds little.

### Leaves and laid maps

`Foliage`, `Triplanar` and `StochasticTiling` look the same in a mesh and a volume. A
triplanar map lies in the body, whichever way its cells turn. Leaves let light through
and keep their cover where a leaf is smaller than a pixel, though not in the same
pixels. A material with terrain layers shows its first in both: cells have no weights.

### Polished cells

A cell of a material with a [`ScreenReflection`](materials-and-shaders.md#screen-reflections)
limit reflects in a volume as in a mesh — opaque or blended glass alike,
including under [ray-traced reflections](lighting.md#ray-traced-reflections)
and the offline reference. The one difference is
what hides behind a polished cell: a mesh is left out of the picture it reflects, so
other polished cells see past it, and a volume keeps only the first cell in a pixel,
so they see the sky there.

At 1920×1080 on a Radeon 8060S, polishing the floor of the fixture's corridor adds
0.1 ms to the 1.7 ms its volumes take. A volume with nothing polished pays nothing.

### Cells with a product's shader

A [product shader](materials-and-shaders.md#product-shaders) that lights what it is
handed looks the same on a volume's cells as on their mesh: its maps and parameters,
its lines by screen derivatives, `standard_shade` and all, blended or reflecting. It
needs nothing written for volumes.

A volume has no triangles to move and finds what lies behind a hole before the shader
runs, so a few shaders are for meshes alone: those that define `cast_shadow`,
`displace` or `displace_normal`, those that `discard`, and any on a `Mask` material,
whose holes the shader's alpha cuts. `Automatic` draws a body with a cell of one as
meshes. `Volume` draws the cell all the same, with the material's own mask, no
displacement, and the standard shading where the shader discards.

Each such material is a draw of its own over the volume's box. The fixture's corridor
draws in 1.7 ms as volumes and in 0.7 ms as meshes, at 1920×1080 on a Radeon 8060S. As
volumes it takes under 0.1 ms more with its floor shaded, 0.2 ms more with its floor,
wall panels and concrete shaded, and 1.4 ms more with all of its 21 materials. As
meshes it stays under 0.9 ms whichever are. A body covered in many shaded materials that stands
still is one for meshes, which is what `Automatic` makes it.

A device that binds fewer than 24 sampled textures per shader stage says
`TooFewTextureBindings` for `voxelVolumeShaders` in its
[settings readout](renderer-settings.md#renderer-settings). `Automatic` draws such
bodies as meshes there, and `Volume` with the standard shading.

### Automatic

The product shows a structure once and the Engine does the rest:

- **What its support holds is meshes.** A piece that breaks off is a volume from
  its first frame, and so is a body that loses its last support cell. No mesh is
  made for either.
- **A loose body that comes to rest is given meshes** where that saves work. It is
  at rest when the solver has it asleep, or when it is in no Dynamics world and
  nothing moves it. The wait is half a second or so, and then the bodies with the
  most to gain go first: those that cover the most of the primary view. A small or
  distant piece stays a volume, which is cheaper there.
- **One that is hit is a volume again** in that frame, and so is one that leaves the
  place where it lay, unless many do at once. A shot at the floor or a wall wakes
  what rests there and changes nothing. The first of a run that is moved keeps its
  meshes until the shaders of its volume are made.
- **What only meshes show as it is, is always meshes**, moving or not: a body with a
  cube that has a [slope](cube-objects.md#slopes), a body with a cell of a material that
  is water, sways in the wind or has
  [a shader for meshes alone](#cells-with-a-products-shader), or a
  [piece of a smooth scene](#pieces-of-a-smooth-scene). One that comes to have such a
  cell as it moves, scorched say, is meshes in that frame.

The other changes are spread over updates, about half a millisecond of work in each,
so a roomful of debris that falls asleep together is not meshed in one. A body stays
on the screen as it was until the last of its meshes is made, and the two change
places in one frame. Bodies that are ready within a quarter of a second do so
together: the shadow maps around them are drawn again once, and not for each. A cut,
a move or a disposal in the meantime is drawn at once. A heap that is knocked over is
given more than that half millisecond, as its meshes cost more to draw in every frame
they move than to replace.

**Only the drawing changes.** The body, its cells, its place and its Dynamics body
are what they were, asleep or awake. `Settle` is something else: it ends the body and
makes voxels of it.

`ReadPresentation` counts the bodies drawn as meshes and those that wait. To have a
body drawn one way whatever it does, show it in a presentation of that `Drawing`.
The probe volume meets a body as it did before, and bakes the light around one that
changes over again, on its worker.

## Out of a scene and back

`Detach` takes voxels out of a Spatial session's scene as one body: a felled
tree, a wall's chunk, a load whose support burnt through. They leave the scene in
the same call, as `Voxel.ApplyEdits` would clear them, and the body stands where
they stood.

```csharp
VoxelBodyDetachReceipt felled = engine.VoxelBodies.Detach(
    new VoxelBodyDetachRequest(session, region) with { MaterialSlots = woodSlots });
engine.Dynamics.BindWorldCollision(new(world, session));   // the world stops colliding with the voxels that left
VoxelBody trunk = engine.VoxelBodies.Take(felled.Body);
DynamicsBody body = engine.VoxelBodies.Bind(new(trunk, world, density: 600));
// Once it sleeps:
VoxelBodySettleResult back = engine.VoxelBodies.Settle(new(trunk, session));
```

The product says which voxels: an address list, or regions with a list of
materials. What lost its support to a cut comes from
[`Voxel.FindLoose`](#what-a-cut-leaves-loose). After either call the scene is one edit further, so what follows
an edit follows here: `BindWorldCollision` before the world's next step, and
`RefreshScene` for the scene's drawing.

A tree or a rock of cubes that stands in many places need be no body until something
hits it: `Graphics.CreateCubeMesh` makes one mesh of its cells for all of them, and the
one that is hit becomes a body in its place
([trees of cubes](vegetation-fields.md#trees-of-cubes)).

### What a cut leaves loose

`Voxel.FindLoose` says which pieces beside a cut no longer reach the ground. Voxels
hold together by their faces, as in a body's split. The product keeps no copy of the
scene for it and says only what was cut and what holds:

```csharp
VoxelLooseResult loose = engine.Voxel.FindLoose(
    new VoxelLooseRequest(session, shot, VoxelBodySceneRegion.Below(foundation)) with { MostVoxels = 300_000 });
foreach (VoxelLoosePiece piece in loose.Pieces.Span)
{
    if (piece.Count < dustBelow) gone.AddRange(loose.VoxelsOf(piece).Span);
    else falling.Add(loose.VoxelsOf(piece).ToArray());   // for Detach, once the edit is made
}
```

- **The cut** is a list of addresses, which count as gone whether or not they are yet:
  ask first, and what is too small to fall goes in the same `ApplyEdits`. After a
  brush or a density edit it is the box that changed, `VoxelBodySceneRegion.Between`
  of the receipt's corners.
- **Ground** is whatever holds: regions, and materials with `GroundSlots`. In a
  scene that streams, name the edge of what is resident too, as a chunk that is not
  there is empty. Every chunk the search comes to looks at every region, so a map of
  floor heights goes in as the rectangles of one height and not cell by cell.
- **Left out** are `IgnoredRegions` and `IgnoredSlots`, such as water: they neither
  hold nor fall. What is ground as well is ground.
- **`MostVoxels`** ends the search of a piece that large. It counts as standing, and
  `TooLargeCount` says that it happened. Without a limit an island as large as the
  level is gone over whole.

[`VoxelUpkeep`](#kept-up-with-fire-blasts-and-edits) does all of this, and what has to follow it.

The search looks down first and stops where a side is known to stand, so its cost
follows how far the ground is and not how large the scene is: 0.5 ms for a loose piece
of 50,000 voxels, less for most cuts. It works in smooth scenes alike. The
result is the caller's until its next `Voxel` call. The runtime compiles the call when it
is first made, which takes longer than a search: a product that calls it by itself asks
once with nothing cut as it loads, as `VoxelUpkeep` does, and that waits for nothing.

### Kept up with fire, blasts and edits

Where voxels burn, break or are shot at, each change has the same consequences, in an
order that shows when it is wrong: a wall one walks through, a roof that hangs in the
air, a piece that is there twice for a frame. `VoxelUpkeep` has them in one call.

```csharp
house = new VoxelUpkeep(engine, session, world)
{
    Scene = scene, Drawn = debris, Place = place, Fire = fire, Blast = blast,   // each may be left out
    Rules = new()
    {
        Ground = new[] { VoxelBodySceneRegion.Below(floor) }, SmallestBody = 12, Weights = matters.Weights,
        Debris = new(400), DebrisMatters = matters.Debris,      // what goes flies off
    },
};
house.Keep(table);                                 // a body of the product's joins in

// Each update, before the world's step:
VoxelUpkeepResult done = house.Follow();
if (done.Changed) waysAreOld = true;               // done.Region says where
blasts.Break(done.Broken.Span);                    // a BlastPresentation: dust, and splinters where nothing flies
// And whenever the product changes something itself:
house.Edit(hole);
```

- **`Follow`** reads the fire's changes, the blast's breaks and what [gave way to the place's
  water](place-water.md#what-gives-way), burns and breaks the bodies,
  takes solids that burnt through or broke out of the place (`Solids` names them) and what
  burnt or broke out of the session. What comes
  loose of it falls in the next call: crumbs go, and the rest are bodies. That call still
  tells what burnt and broke, and leaves the session's other edits to the one after, so that
  no update has both to pay for. Each binds the world's collision and refreshes the scene.
  With nothing to do it costs a call to each.
- **`Edit`** makes the product's own edits, and what they leave loose falls at once, so that
  a shot can push it. One post can go and another come in the same call: what hangs on what
  is set stays. **`Changed`** does the same after a change that was made in another way: a
  density edit, a brush, a body that `Settle` put back.
- **`Strike`** is a shot or a kick at a body that a ray met, and `Rules.Knocks` breaks bodies
  that [fall hard or are run into](cube-objects.md#breaking). `Rules.Obstructs` has what lies
  still [in a crowd's way](cube-objects.md#who-walks-in-the-room).
- **`Take`** has the pieces of a body the product cut with `VoxelBodies.Edit`.
- **The result** has what burnt and broke, the bodies that `Came`, each with its
  `DynamicsBody` to push or to float, those that `Went`, and every voxel that is another now
  (`Edits`), for a product that keeps a copy. `Times` says what each part took.
- **`Rules`** say what holds, from how many voxels a piece is a body, up to how many it
  stays up as part of the building, how it falls (`Body`) and what each material
  weighs (`Weights`). With no ground named nothing falls. With `Debris`, what goes [flies
  off](#what-goes-flies-off): what a blast or water broke as it was blown, what cracked in the
  heat and crumbs dropping, a little of what burnt, and what `Edit` cleared, with a push of
  its own if the shot gives one (`Edit(hole, new(push))`).
  `Loosens` is the product's own rule instead, such as beams that carry only so far
  ([the burning house](../fixtures/csharp-fire/House.cs)).
  Bodies below `LostBelow`, -1000 m by default, have fallen out of the world: they go, and
  `Went` names them. A game with an open edge sets it some way under its lowest ground, where
  nobody sees them go; one that builds further down than that sets it lower. It counts from
  the world's origin as it is now, also after `RebaseWorldOrigin`. What the game has made for
  itself in the Dynamics world, such as boxes and ragdolls, it takes away itself.

It keeps the bodies until it is disposed, or until `Release` gives one back. What the
product makes of voxels stays its own: ways to walk, sounds, a breath of dust.

A body need not be shown. A product whose tree is a mesh of its own, with voxels
only to collide with, puts the mesh where `Read` says the body is. In a world whose
origin moves, `Dynamics.RebaseWorldOrigin` takes the body along like any other, and
its voxels go in and out by the same addresses.

`Settle` puts the cells into the scene as voxels and ends the body. A body
of cubes is turned to the nearest of the 24 ways its cells fit the grid, and moved to the
nearest place by the middle of its cells, half a voxel along each axis at most.
A log that came to rest at a slant is laid straight. `Placed` lists every voxel
it wrote, for a product that saves its own edits. **A voxel already in the scene
is never overwritten.** The cells in whose way one is come back in `Blocked` and
the body stays a body, unless `DropBlocked` has the rest go in without them.

What this keeps and what it does not:

- **Voxels drawn as cubes** (`GreedyCubes`, or dual contouring's exact blocks)
  go out and back without loss: slot, state and texture place.
- **A reconstructed surface** (`DualContouring`, `MarchingCubes`) goes along,
  as [below](#pieces-of-a-smooth-scene). `ReconstructedCount` says how many of
  the voxels taken have one.
- **A cell's quarter turns** follow a body that stands upright. A cell state
  cannot say that a voxel lies on its side, so the cells of a log that fell keep
  the state they had: a material with end grain on top shows it upwards again. A
  product with a variant for lying wood can write it with the addresses in
  `Placed`; `Transform` says which way the body lay.
- **The scene's voxels and the body's cells are of one size.**
- **There is no count to stay under, but the call does the work.** Taking a
  section out or putting it back costs what `ApplyEdits` does on as many voxels:
  well under a millisecond for a few thousand, a few milliseconds for tens of
  thousands. A body is a box of cells around the section, empty ones included, so
  a long diagonal branch costs more than its voxels do.

### Pieces of a smooth scene

A piece taken out of a [smooth surface](smooth-voxel-surfaces.md) keeps it. The
body carries the voxels' densities and crossing normals and draws them as the
session does: the same corners, creases, textures and layers. In the frame it
comes loose nothing moves on its old outside but the rim, one voxel wide, where
the break comes out.

- **The break.** Where it was held, the piece and the hole it leaves get one rough
  face of fresh break, and the two fit. The Engine makes it, and a brush, a split
  or a second `Detach` breaks the piece the same way. Its roughness goes by the
  voxels' addresses, so the same break always looks the same.
- **How it is drawn.** As meshes, whatever the presentation's `Drawing`, and
  `Automatic` counts it as something only meshes show. The materials are the
  presentation's. An edit meshes the blocks it reached.
- **What it touches.** In a Dynamics world the piece collides as its drawn
  surface, in blocks of 8 cells that each fill their dents: it lies on the ground
  without a gap, and a dent smaller than a block does not catch on anything. Its
  mass is that of its cells. It lies still in the hole it broke from. Pushed faster
  than 1 m/s it comes out, over lips of the break up to a voxel high: a product that
  wants its boulders to fall gives them an impulse. `CastRay` meets the drawn surface
  itself and names the cell under it.
- **Back into the scene.** `Settle` leaves the piece as it lies: the scene's voxels
  take its surface there, and where it meets the scene's the two become one. A piece
  put back where it was heals the break. At a slant, detail smaller than a voxel is
  lost, and a thin edge draws back by up to one. A material's `Roughness` goes by the
  voxels' addresses, so elsewhere it is that of the new place. `Placed` lists the
  voxels it fills now, about as many as it had cells. Only a piece that also has cells
  drawn as cubes is turned to the grid.
- **What it costs** beyond a body of cubes is its meshes. The time goes by the area
  of its surface: see the [fixture](../fixtures/csharp-rockfall/README.md).

`Create` makes a body with such a surface too, given a `SurfaceSession` to draw it as:
its materials' modes and characters are read once, as the body is made, so configure
them first. `Densities` are one for each cell, as `Voxel.ReadDensities` gives them; without
them the surface lies on the cells' faces. The cells on the six sides of its grid stay
empty.

## Saving

A product saves a body by what it reads of it, and makes it again from that:

```csharp
VoxelBodyReadout stands = bodies.Read(piece);                        // size, place, texture origin
ReadOnlyMemory<VoxelBodyCellValue> cells = bodies.ReadCells(piece);  // slots and states
VoxelBodySurfaceResult surface = bodies.ReadSurface(piece);          // empty for a body of cubes
ReadOnlyMemory<VoxelBodyRegion> held = bodies.ReadSupport(piece);    // empty for a free body
// Later, with the scene loaded:
VoxelBody again = bodies.Create(new VoxelBodyCreateRequest(stands, cells, surface, session) with { SupportCells = held });
```

The new body is drawn, collides, breaks and settles as the one that was read, a
[surface](#pieces-of-a-smooth-scene) and its breaks included. It has an identity of its
own. `ReadSupport` tells what cuts and `LetGo` have left of the cells that hold it. What only
the product knows is for it to keep: which cells were protected, the presentation it was
shown in, and for a body in a Dynamics world its properties and the velocities
`Dynamics.Read` gives.

The hole it left is saved with the scene. A
[scene's crossings](smooth-voxel-surfaces.md#densities) go with its densities, so
the break fits the piece as it did.

## Handles

`VoxelBody` is owned: disposing it removes the body. `VoxelBodyReference` only
names one, and is what results carry; a `VoxelBody` converts to it. `Take` gives
the product the handle of a piece. Until then the Engine keeps the piece like any
other body.

A body whose last cell goes is gone, and its handle has nothing left to dispose.
Identities are never used again. A reference to a body that is gone reads as not
`Present`, and a hit on it changes nothing, so a shot may arrive after the one
that finished its target.

## The fixture

[`csharp-voxel-bodies`](../fixtures/csharp-voxel-bodies/README.md) is a hall to walk
through and shoot to pieces, with every way of drawing behind the same calls.
