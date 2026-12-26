using Rusty.Engine;

namespace CsharpCubeObjects;

/// <summary>
/// The house in voxels of 6.25 cm: one high room of plaster between timbers, two windows, a doorway, a shelf, and a loft on four
/// posts that touches no wall. x goes east, y up and z south, all from 0.
/// </summary>
internal sealed class House
{
    public const int PerMetre = 16, Wide = 144, High = 80, Deep = 112;
    public const float Voxel = 1f / PerMetre;
    /// <summary>The first free voxel over the floor, over the loft, over the shelf, and the lowest of the beams.</summary>
    public const int Floor = 4, Loft = 40, Shelf = 26, Beams = 66;

    private const int Edge = 16, Ceiling = 72, Plinth = 13, East = Wide - 4, South = Deep - 4;
    private readonly uint[] voxels = new uint[Wide * High * Deep];

    public House()
    {
        Shell();
        Openings();
        Frame();
        Gallery();
        Box("timber", 100, Shelf - 2, 4, 136, Shelf, 10);
        foreach (int x in (int[])[104, 130]) Box("timber", x, Shelf - 6, 4, x + 2, Shelf - 2, 7);
    }

    public uint this[VoxelAddress at] => Inside(at) ? voxels[Index((int)at.X, (int)at.Y, (int)at.Z)] : 0;

    /// <summary>All of it, for a session that has none of it yet.</summary>
    public VoxelResidencyTransaction Admit(SpatialSession session)
    {
        const int cells = Edge * Edge * Edge;
        List<VoxelResidencyOperation> operations = [];
        List<uint> slots = [];
        for (int cz = 0; cz < Deep / Edge; cz++)
        for (int cy = 0; cy < High / Edge; cy++)
        for (int cx = 0; cx < Wide / Edge; cx++)
        {
            operations.Add(new(VoxelResidencyOperationKind.Admit, new(cx, cy, cz), (uint)slots.Count, cells));
            for (int z = 0; z < Edge; z++)
            for (int y = 0; y < Edge; y++)
            for (int x = 0; x < Edge; x++)
                slots.Add(voxels[Index(cx * Edge + x, cy * Edge + y, cz * Edge + z)]);
        }
        return new(session, operations.ToArray(), slots.ToArray());
    }

    /// <summary>Follows what the Engine's voxels became.</summary>
    public void Follow(ReadOnlySpan<VoxelEdit> edits)
    {
        foreach (VoxelEdit edit in edits)
            if (Inside(edit.Address))
                voxels[Index((int)edit.Address.X, (int)edit.Address.Y, (int)edit.Address.Z)] = edit.Kind == VoxelEditKind.Clear ? 0 : edit.MaterialSlot;
    }

    /// <summary>What of one kind hangs together with a voxel: the pane that a shot goes through.</summary>
    public List<VoxelAddress> Piece(VoxelAddress of, int most)
    {
        uint slot = this[of];
        List<VoxelAddress> found = [of];
        HashSet<VoxelAddress> seen = [of];
        for (int at = 0; at < found.Count && found.Count < most; at++)
            foreach ((int x, int y, int z) in (ReadOnlySpan<(int, int, int)>)[(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)])
            {
                VoxelAddress next = new(found[at].X + x, found[at].Y + y, found[at].Z + z);
                if (this[next] == slot && seen.Add(next)) found.Add(next);
            }
        return found;
    }

    /// <summary>Its voxels for a save, and back.</summary>
    public uint[] Save() => Runs.Of(voxels);

    public void Load(uint[] runs) => Runs.Fill(runs, voxels);

    private void Shell()
    {
        Box("stone", 0, 0, 0, Wide, Floor - 1, Deep);
        Box("floor", 0, Floor - 1, 0, Wide, Floor, Deep);
        Box("plaster", 0, Floor, 0, Wide, Ceiling, 4);
        Box("plaster", 0, Floor, South, Wide, Ceiling, Deep);
        Box("plaster", 0, Floor, 4, 4, Ceiling, South);
        Box("plaster", East, Floor, 4, Wide, Ceiling, South);
        Box("boards", 0, Ceiling, 0, Wide, Ceiling + 2, Deep);
        // A plinth of dressed stone that stands out by a voxel.
        Box("stone", 0, Floor, 0, Wide, Plinth, 5);
        Box("stone", 0, Floor, South - 1, Wide, Plinth, Deep);
        Box("stone", 0, Floor, 5, 5, Plinth, South - 1);
        Box("stone", East - 1, Floor, 5, Wide, Plinth, South - 1);
    }

    private void Openings()
    {
        // To the east and to the south, each a frame, a cross of bars and the panes between them.
        Box("timber", East - 1, 16, 32, Wide, 54, 80);
        Box(null, East - 1, 18, 34, Wide, 52, 78);
        Box("window", East + 2, 18, 34, East + 3, 52, 78);
        Box("timber", East + 1, 18, 55, East + 4, 52, 57);
        Box("timber", East + 1, 36, 34, East + 4, 38, 78);
        Box("timber", East - 3, 15, 31, East, 17, 81);
        Box("timber", 82, 18, South - 1, 122, 50, Deep);
        Box(null, 84, 20, South - 1, 120, 48, Deep);
        Box("window", 84, 20, South + 2, 120, 48, South + 3);
        Box("timber", 101, 20, South + 1, 103, 48, Deep);
        Box("timber", 84, 36, South + 1, 120, 38, Deep);
        Box("timber", 81, 17, South - 3, 123, 19, South);
        // The doorway.
        Box("timber", 50, Floor, South - 1, 68, 46, Deep);
        Box(null, 52, Floor, South - 1, 66, 44, Deep);
    }

    private void Frame()
    {
        foreach (int x in (int[])[4, 36, 64, 96, 136]) Post(x, 4, x + 4, 5);
        foreach (int x in (int[])[4, 72, 126, 136]) Post(x, South - 1, x + 4, South);
        foreach (int z in (int[])[4, 36, 70, 104]) Post(4, z, 5, z + 4);
        foreach (int z in (int[])[4, 24, 84, 104]) Post(East - 1, z, East, z + 4);
        // The plate that the beams lie on, and the beams.
        Box("timber", 4, Beams - 3, 4, East, Beams, 6);
        Box("timber", 4, Beams - 3, South - 2, East, Beams, South);
        for (int x = 21; x < East; x += 32) Box("timber", x, Beams, 4, x + 6, Ceiling, South);

        void Post(int x0, int z0, int x1, int z1) => Box("timber", x0, Plinth, z0, x1, Ceiling, z1);
    }

    private void Gallery()
    {
        const int west = 6, east = 46, north = 7, south = 62, under = Loft - 1;
        foreach (int z in (int[])[9, 56])
        foreach (int x in (int[])[9, 40])
            Box("post", x, Floor, z, x + 3, under - 3, z + 3);
        foreach (int x in (int[])[9, 40]) Box("timber", x, under - 3, north, x + 3, under, south);
        for (int z = 9; z < south; z += 9) Box("timber", west, under - 2, z, east, under, z + 2);
        Box("boards", west, under, north, east, Loft, south);
        // A rail to the room, and one to the south that leaves a gap for the ladder.
        Rail(east - 1, north, east, south);
        Rail(west, south - 1, 28, south);
        // The ladder leans on nothing below: it hangs on the loft, a voxel over the floor.
        foreach (int x in (int[])[30, 38]) Box("timber", x, Floor + 1, south, x + 1, Loft + 14, south + 1);
        for (int y = Floor + 4; y < Loft + 12; y += 4) Box("timber", 31, y, south, 38, y + 1, south + 1);

        void Rail(int x0, int z0, int x1, int z1)
        {
            Box("timber", x0, Loft + 14, z0, x1, Loft + 16, z1);
            for (int x = x0; x < x1; x++)
            for (int z = z0; z < z1; z++)
                if ((x - x0 + z - z0) % 6 == 0) Box("timber", x, Loft, z, x + 1, Loft + 14, z + 1);
        }
    }

    private void Box(string? of, int x0, int y0, int z0, int x1, int y1, int z1)
    {
        uint slot = of is null ? 0 : Palette.Slot(of);
        for (int z = z0; z < z1; z++)
        for (int y = y0; y < y1; y++)
            voxels.AsSpan(Index(x0, y, z), x1 - x0).Fill(slot);
    }

    private static bool Inside(VoxelAddress at) => at is { X: >= 0 and < Wide, Y: >= 0 and < High, Z: >= 0 and < Deep };

    private static int Index(int x, int y, int z) => x + Wide * (y + High * z);
}
