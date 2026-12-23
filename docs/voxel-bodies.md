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
runs the service through the Engine's real services without a window.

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

Brushes are placed in the world unless `InBody()` says otherwise, so a hit found
on a body that has moved or turned needs no conversion.

The result says what happened to every cell: `After` counts what is left in the
body, `Pieces` lists the new bodies, `Rubble` the fragments with their materials
and middle, and `Destroyed` what was removed, by material. `Regions` are the
changed parts of the grid by 16-cell block. A batch that changes nothing returns
`Changed` false and raises no revision.

## Handles

`VoxelBody` is owned: disposing it removes the body. `VoxelBodyReference` only
names one, and is what results carry; a `VoxelBody` converts to it. `Take` gives
the product the handle of a piece. Until then the Engine keeps the piece like any
other body.

A body whose last cell goes is gone, and its handle has nothing left to dispose.
Identities are never used again. A reference to a body that is gone reads as not
`Present`, and a hit on it changes nothing, so a shot may arrive after the one
that finished its target.
