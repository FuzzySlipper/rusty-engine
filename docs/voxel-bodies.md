# Voxel bodies

`engine.VoxelBodies` holds destructible objects made of cells: a pillar that is
shot through and drops its top, a door that comes off its frame, a crate that
goes to pieces. The product creates a body and says what its materials resist.
The Engine keeps the cells, lands batches of hits on them, finds the pieces that
come loose and gives each its own identity.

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
where it lies.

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
   Every piece with a support cell stays in the body. Without any support left,
   the largest piece stays (of equal ones, the one with the first cell) and keeps
   the body's identity. The others become bodies, or rubble when they have fewer
   than `RubbleBelow` cells. With `Split` false, loose cells stay where they are
   until a batch that splits.

The result times the two parts of the work: `EditMicroseconds` for the cells and
`PhysicsMicroseconds` for the bodies in a Dynamics world.

Brushes are placed in the world unless `InBody()` says otherwise, so a hit found
on a body that has moved or turned needs no conversion.

The result says what happened to every cell: `After` counts what is left in the
body, `Pieces` lists the new bodies, `Rubble` the fragments with their materials
and middle, and `Destroyed` what was removed, by material. `Regions` are the
changed parts of the grid by 16-cell block. A batch that changes nothing returns
`Changed` false and raises no revision.

## In a Dynamics world

`Bind` puts a body into a Dynamics world where it stands. It collides as the
cells it has, so its holes let things through, and it weighs what its solid
cells do at `VoxelBodyProperties.Density` (kilograms per cubic metre of cell).

```csharp
DynamicsBody body = engine.VoxelBodies.Bind(new VoxelBodyBindRequest(pillar, world, density: 2000));

DynamicsRayHit aimed = engine.Dynamics.CastRay(new DynamicsRayCastRequest(world, muzzle, aim, 100));
if (aimed.VoxelBody != default)
    engine.VoxelBodies.Edit(new VoxelBodyEditRequest(aimed.VoxelBody, VoxelBodyBrush.Sphere(aimed.Point, 0.3f)) with
    {
        Impulses = new[] { new VoxelBodyImpulse(aimed.Point, aim * 400) },
    });
```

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

**Aiming.** `Dynamics.CastRay` meets every enabled body as it is now, cuts since
the last step included, and names the voxel body, the cell and the point in the
body's own frame. It does not meet the static environment: when a wall may be in
the way, compare `Distance` with a `Spatial.CastRay` along the same line.

`ContinuousCollision`, on in the short constructor, keeps a piece that is thrown
fast from passing through a thin wall.

Disposing the `DynamicsBody` takes the body out of the world and leaves it where
it last stood. Disposing the `VoxelBody`, or cutting its last cell, removes both.

## Handles

`VoxelBody` is owned: disposing it removes the body. `VoxelBodyReference` only
names one, and is what results carry; a `VoxelBody` converts to it. `Take` gives
the product the handle of a piece. Until then the Engine keeps the piece like any
other body.

A body whose last cell goes is gone, and its handle has nothing left to dispose.
Identities are never used again. A reference to a body that is gone reads as not
`Present`, and a hit on it changes nothing, so a shot may arrive after the one
that finished its target.
