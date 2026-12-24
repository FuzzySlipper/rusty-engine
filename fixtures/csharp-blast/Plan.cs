using System.Numerics;
using Rusty.Engine;

namespace CsharpBlast;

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

/// <summary>What the voxels are, by material slot. Nothing is drawn of the front.</summary>
internal enum Stuff : uint { Earth = 1, Stone, Brick, Boards, Roof, Glass, Straw, Front }

/// <summary>What is loose, by how it looks.</summary>
internal enum Kind { Crate, Cask, Book, Stool, Pot }

/// <summary>
/// A house of stone, boards and glass in voxels of an eighth of a metre. A store with a window on each side of its
/// corner, a hall behind a brick wall with a door in it, and a pantry behind boards with a way through at the back. A
/// pillar stands in the hall. The roof is of boards. The front is cut open: what closes it is there for the blast and
/// for what flies, and is not drawn.
/// </summary>
internal static class Plan
{
    public const float Voxel = 0.125f;
    public const uint ChunkSize = 16;
    public const int Width = 160, Height = 88, Depth = 64;

    /// <summary>Where the ground, the walls and the front end.</summary>
    public const int Floor = 8;
    private const int Left = 24, Right = 136, Back = 24, Front = 62, Ceiling = 32, Eaves = 34, Wall = 2;
    private const int BrickAt = 66, BoardsAt = 106, DoorTop = 25, Sill = 16, Lintel = 25;

    public static readonly Box Store = new(Left + Wall, Floor, Back + Wall, BrickAt, Ceiling, Front);
    public static readonly Box Hall = new(BrickAt + Wall, Floor, Back + Wall, BoardsAt, Ceiling, Front);
    public static readonly Box Pantry = new(BoardsAt + 1, Floor, Back + Wall, Right - Wall, Ceiling, Front);
    public static readonly Box Doorway = new(BrickAt, Floor, 44, BrickAt + Wall, DoorTop, 52);
    /// <summary>The door in it: a leaf of boards, thinner than a voxel.</summary>
    public static readonly (Vector3 Middle, Vector3 Half) Leaf = (Doorway.Middle, Doorway.Half with { X = 0.03f });
    public static readonly Box Straw = new(124, Floor, 32, 129, Floor + 3, 36);
    private static readonly Box Pillar = new(84, Floor, 30, 91, Ceiling, 40);

    /// <summary>Where the store's powder stands, on its floor.</summary>
    public static readonly Vector3 Powder = new Vector3(44, Floor + 2.5f, 48) * Voxel;

    /// <summary>Each window's hole: beside the store, and behind each room.</summary>
    private static readonly Box[] Windows =
    [
        new(Left, Sill, 36, Left + Wall, Lintel, 48), new(38, Sill, Back, 52, Lintel, Back + Wall),
        new(76, Sill, Back, 88, Lintel, Back + Wall), new(114, Sill, Back, 126, Lintel, Back + Wall),
    ];

    /// <summary>What each is to the blast, the smoke and the straw's fire. The walls and the ground stand, and only straw burns.</summary>
    public static readonly MatterTable Materials = new()
    {
        [(uint)Stuff.Glass] = Matters.Glass with { Breaks = Matters.Glass.Breaks with { Dust = 0 } },
        [(uint)Stuff.Boards] = Boards(), [(uint)Stuff.Roof] = Boards(),
        [(uint)Stuff.Brick] = Matters.Brick with { Breaks = Matters.Brick.Breaks with { Dust = 0.5f }, Splinters = Matters.Brick.Splinters with { Colour = new(0.36f, 0.14f, 0.09f, 1) } },
        [(uint)Stuff.Straw] = Matters.Thatch with { Burns = Matters.Thatch.Burns with { Seconds = 120 }, Breaks = default, Weighs = Matters.Thatch.Breaks.Density },
    };

    private static Matter Boards() => Matters.Boards(0) with { Burns = default, Breaks = Matters.Boards(0).Breaks with { Dust = 0.2f } };

    /// <summary>Later boxes are cut from, or built into, the earlier ones.</summary>
    private static readonly (Box Box, Stuff? Stuff)[] Built =
    [
        (new(0, 0, 0, Width, Floor, Depth), Stuff.Earth),
        (new(Left, Floor - 1, Back, Right, Eaves, Depth), Stuff.Stone),
        (new(Left + Wall, Floor, Back + Wall, Right - Wall, Eaves, Depth), null),
        (new(Left + Wall, Ceiling, Back + Wall, Right - Wall, Eaves, Depth), Stuff.Roof),
        (new(BrickAt, Floor, Back + Wall, BrickAt + Wall, Ceiling, Depth), Stuff.Brick),
        (Doorway, null),
        (new(BoardsAt, Floor, Back + Wall, BoardsAt + 1, Ceiling, Depth), Stuff.Boards),
        (new(BoardsAt, Floor, 30, BoardsAt + 1, DoorTop, 38), null),
        (Pillar, Stuff.Stone),
        (Straw, Stuff.Straw),
        // Their panes are on the outside.
        .. Windows.SelectMany(hole => ((Box, Stuff?)[])
            [(hole, null), (hole.X0 == Left ? hole with { X1 = Left + 1 } : hole with { Z1 = Back + 1 }, Stuff.Glass)]),
    ];

    /// <summary>What lies about: its middle, half its size, how it is turned, and its kilograms.</summary>
    public static readonly (Kind Kind, Vector3 At, Vector3 Half, float Turn, float Mass)[] Loose = [.. Things()];

    /// <summary>The dummies in the house: beside the powder, in line with the door, behind the pillar, and in the pantry.</summary>
    public static readonly (string Name, Vector3 Feet, float Turn)[] People =
    [
        ("in the store", new Vector3(57, Floor, 44) * Voxel, 1.6f),
        ("in the open", new Vector3(76, Floor, 48) * Voxel, -1.5f), ("behind the pillar", new Vector3(94.5f, Floor, 34) * Voxel, -1.7f),
        ("in the pantry", new Vector3(110, Floor, 36) * Voxel, -1.6f),
    ];

    public static Dictionary<VoxelAddress, Stuff> Build()
    {
        Dictionary<VoxelAddress, Stuff> voxels = [];
        foreach ((Box box, Stuff? stuff) in Built)
            foreach (VoxelAddress at in box.Voxels())
                if (stuff is { } made) voxels[at] = made;
                else voxels.Remove(at);
        // The front: the walls cut through, and between them what is not drawn. No brick or board there, so that it stays shut.
        for (int x = Left; x < Right; x++)
            for (int y = Floor; y < Eaves; y++)
                for (int z = Front; z < Depth; z++)
                    if (voxels.GetValueOrDefault(new(x, y, z)) is not Stuff.Stone) voxels[new(x, y, z)] = Stuff.Front;
        return voxels;
    }

    private static IEnumerable<(Kind, Vector3, Vector3, float, float)> Things()
    {
        static Vector3 On(float x, float up, float z) => new Vector3(x, Floor, z) * Voxel + new Vector3(0, up, 0);
        // The store: crates by the wall, casks, and a small one on a crate.
        yield return (Kind.Crate, On(32, 0.35f, 31), new(0.35f), 0.2f, 14);
        yield return (Kind.Crate, On(39, 0.3f, 30), new(0.3f), -0.3f, 10);
        yield return (Kind.Crate, On(32, 0.95f, 31), new(0.25f), 0.6f, 6);
        yield return (Kind.Cask, On(57, 0.4f, 31), new(0.28f, 0.4f, 0.28f), 0, 18);
        yield return (Kind.Cask, On(62, 0.4f, 33), new(0.28f, 0.4f, 0.28f), 0.5f, 18);
        yield return (Kind.Stool, On(56, 0.22f, 56), new(0.18f, 0.22f, 0.18f), 0.4f, 3);
        // The hall: stools before the door and by the pillar, books, pots.
        yield return (Kind.Stool, On(80, 0.22f, 43), new(0.18f, 0.22f, 0.18f), 0.9f, 3);
        yield return (Kind.Stool, On(74, 0.22f, 56), new(0.18f, 0.22f, 0.18f), 0.1f, 3);
        yield return (Kind.Crate, On(83, 0.3f, 56), new(0.3f), 0.5f, 9);
        for (int at = 0; at < 4; at++) yield return (Kind.Book, On(83, 0.63f + 0.06f * at, 56), new(0.14f, 0.03f, 0.1f), 0.5f + at, 0.7f);
        for (int at = 0; at < 3; at++) yield return (Kind.Pot, On(72, 0.09f, 33 + 4 * at), new(0.07f, 0.09f, 0.07f), at, 0.5f);
        // The pantry: a bench of crates with pots on it.
        for (int at = 0; at < 3; at++) yield return (Kind.Crate, On(130, 0.3f, 42 + 6 * at), new(0.3f), 0, 10);
        for (int at = 0; at < 6; at++) yield return (Kind.Pot, On(130, 0.69f, 41 + 3 * at), new(0.07f, 0.09f, 0.07f), at, 0.5f);
    }
}
