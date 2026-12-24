using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>What the house is of, by material slot.</summary>
internal enum Of : uint { Stone = 1, Timber = 2, Char = 3, Books = 4, Cloth = 5, Iron = 6, Oil = 7 }

/// <summary>Voxels from the first corner up to the second.</summary>
internal readonly record struct Box(int X0, int Y0, int Z0, int X1, int Y1, int Z1)
{
    public Vector3 Low => new Vector3(X0, Y0, Z0) * Plan.Voxel;
    public Vector3 High => new Vector3(X1, Y1, Z1) * Plan.Voxel;
    public Vector3 Middle => (Low + High) / 2;
    public Vector3 Half => (High - Low) / 2;

    public IEnumerable<VoxelAddress> Voxels()
    {
        for (int z = Z0; z < Z1; z++)
            for (int y = Y0; y < Y1; y++)
                for (int x = X0; x < X1; x++)
                    yield return new(x, y, z);
    }
}

/// <summary>
/// The house, in voxels of an eighth of a metre: a room full of books under a timber floor, and a bedroom with an
/// iron stove on that floor. The walls towards the viewer are glass that is in the place, which holds the smoke in by
/// them, and not drawn.
/// </summary>
internal static class Plan
{
    public const float Voxel = 0.125f;
    public const uint ChunkSize = 16;
    public const int Width = 56, Height = 48, Depth = 40;

    private const int Ground = 2, Joists = 20, Planks = 22, Upstairs = 23, Top = 46, Right = 54, Front = 38;
    private const int JoistEvery = 8, JoistWide = 2;

    /// <summary>Where the books begin, by the floor: a good place for a torch.</summary>
    public static readonly Vector3 Kindling = new Vector3(6.4f, 3.2f, 6.5f) * Voxel;
    public static readonly Box Stove = new(22, Upstairs, 14, 29, Upstairs + 8, 21);
    public static readonly Box Library = new(2, Ground, 2, Right, Joists, Front);
    public static readonly Box Bedroom = new(2, Upstairs, 2, Right, Top, Front);
    /// <summary>The way in, on the right, which is open.</summary>
    private static readonly Box Doorway = new(Right, Ground, 16, Width, 18, 26);
    /// <summary>A window upstairs without glass.</summary>
    private static readonly Box Window = new(34, 31, 0, 44, 41, 2);
    /// <summary>Where a ladder would go up.</summary>
    private static readonly Box Hatch = new(46, Joists, 2, Right, Upstairs, 11);

    private static readonly (Box Box, Of Of)[] Solid = [.. Shell(), .. Beams(), .. Shelves(), .. Furniture()];

    /// <summary>Whether the walls hold what touches them there: the floor's planks, joists and beam. Other things only lean on them.</summary>
    public static bool LetIn(VoxelAddress at) => at.Y is >= Joists - 2 and < Upstairs;

    public static bool Glass(Vector3 at) => Array.Exists(Panes, pane => Vector3.Clamp(at, pane.Low, pane.High) == at);

    /// <summary>What is not drawn: the roof, and the walls towards the viewer.</summary>
    public static readonly Box[] Panes =
    [
        new(0, Top, 0, Width, Height, Depth),
        new(0, Ground, Front, Width, Top, Depth),
        new(Right, Ground, 0, Width, Top, Doorway.Z0),
        new(Right, Ground, Doorway.Z1, Width, Top, Front),
        new(Right, Doorway.Y1, Doorway.Z0, Width, Top, Doorway.Z1),
    ];

    public static Dictionary<VoxelAddress, Of> Build()
    {
        Dictionary<VoxelAddress, Of> voxels = [];
        foreach ((Box box, Of of) in Solid)
            foreach (VoxelAddress at in box.Voxels()) voxels[at] = of;
        foreach (VoxelAddress at in Window.Voxels().Concat(Hatch.Voxels())) voxels.Remove(at);
        return voxels;
    }

    private static IEnumerable<(Box, Of)> Shell() =>
    [
        (new(0, 0, 0, Width, Ground, Depth), Of.Stone),
        (new(0, Ground, 0, 2, Top, Depth), Of.Stone),
        (new(2, Ground, 0, Width, Top, 2), Of.Stone),
    ];

    /// <summary>Planks over joists, whose front ends lie on a beam that three posts hold up.</summary>
    private static IEnumerable<(Box, Of)> Beams()
    {
        yield return (new(2, Planks, 2, Right, Upstairs, Front), Of.Timber);
        for (int x = JoistEvery - 1; x < Right; x += JoistEvery) yield return (new(x, Joists, 2, x + JoistWide, Planks, Front), Of.Timber);
        yield return (new(2, Joists - 2, Front - 3, Right, Joists, Front - 1), Of.Timber);
        foreach (int x in (int[])[3, 28, 51]) yield return (new(x, Ground, Front - 3, x + 2, Joists - 2, Front - 1), Of.Timber);
    }

    /// <summary>Two cases of books that meet in the corner.</summary>
    private static IEnumerable<(Box, Of)> Shelves()
    {
        const int high = 18, pitch = 4;
        (Box Back, Box Books)[] cases = [(new(2, Ground, 2, 3, high, 22), new(3, Ground, 3, 5, high, 21)), (new(5, Ground, 2, 26, high, 3), new(5, Ground, 3, 25, high, 5))];
        foreach ((Box back, Box books) in cases)
        {
            yield return (back, Of.Timber);
            yield return (books with { X1 = Math.Max(books.X1, back.X1), Z1 = Math.Max(books.Z1, back.Z1) }, Of.Books);
            for (int y = Ground; y <= high; y += pitch) yield return (books with { Y0 = y, Y1 = y + 1 }, Of.Timber);
        }
    }

    private static IEnumerable<(Box, Of)> Furniture()
    {
        // A table with its four legs, and a curtain.
        Box table = new(30, 7, 14, 44, 8, 24);
        yield return (table, Of.Timber);
        foreach ((int x, int z) in ((int, int)[])[(table.X0, table.Z0), (table.X1 - 1, table.Z0), (table.X0, table.Z1 - 1), (table.X1 - 1, table.Z1 - 1)])
            yield return (new(x, Ground, z, x + 1, table.Y0, z + 1), Of.Timber);
        yield return (new(33, 8, 16, 36, 10, 19), Of.Books);
        yield return (new(30, 5, 2, 42, Joists, 3), Of.Cloth);
        // Upstairs, the stove and a bed.
        yield return (Stove, Of.Iron);
        yield return (new(36, Upstairs, 20, 52, Upstairs + 3, 32), Of.Timber);
        yield return (new(36, Upstairs + 3, 20, 52, Upstairs + 5, 32), Of.Cloth);
        yield return (new(51, Upstairs, 20, 52, Upstairs + 8, 32), Of.Timber);
        yield return (new(6, Upstairs, 2, 16, Upstairs + 14, 6), Of.Timber);
    }

    /// <summary>What each does with the heat of the smoke.</summary>
    public static readonly SmokeMaterial[] Heat =
    [
        .. ((Of[])[Of.Timber, Of.Char, Of.Books, Of.Cloth]).Select(of => new SmokeMaterial((uint)of, Conductivity: 0.15f, HeatCapacity: 800_000)),
        new((uint)Of.Iron, Conductivity: 45, HeatCapacity: 3_500_000),
    ];
}
