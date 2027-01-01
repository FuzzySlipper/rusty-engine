using System.Numerics;

namespace CsharpCubeObjects;

/// <summary>
/// What stands, lies and hangs where in the house: a model's name, where its foot goes in metres, its turn in degrees, and what it
/// shows if not the picture that its model came with.
/// </summary>
internal readonly record struct Put(string Model, Vector3 At, float Turn = 0, string? Shows = null)
{
    public Quaternion Facing => Quaternion.CreateFromAxisAngle(Vector3.UnitY, float.DegreesToRadians(Turn));
}

internal static class Furniture
{
    /// <summary>What there is to stand on, in metres.</summary>
    private const float
        Floor = House.Floor * House.Voxel, Loft = House.Loft * House.Voxel, Shelf = House.Shelf * House.Voxel, Beam = House.Beams * House.Voxel,
        Table = 0.75f, Stool = 0.5f, Crate = 0.75f, Cupboard = 1.0625f;
    /// <summary>The faces of the walls: of their plaster, and of the posts and the plinth before it.</summary>
    private const float North = 0.25f, NorthPost = 0.3125f, West = 0.25f, WestPost = 0.3125f, East = 8.75f, EastPost = 8.6875f, SouthPost = 6.6875f;

    public static readonly IReadOnlyList<string> Models =
        ["table", "chair", "stool", "vase", "bowl", "bottle", "lamp", "sconce", "lantern", "barrel", "crate", "bookcase", "chest", "cupboard", "clock", "picture", "poster", "plant", "kennel"];

    /// <summary>Some are looked for by their number: see <see cref="Marked"/>.</summary>
    public static IReadOnlyList<Put> All { get; } =
    [
        // The table in the middle, laid.
        new("table", new(5.5f, Floor, 3.5f)),
        new("vase", new(5.5f, Floor + Table, 3.5f)),
        new("bowl", new(5.98f, Floor + Table, 3.36f)),
        new("bottle", new(5.02f, Floor + Table, 3.7f), 20),
        new("bottle", new(5.12f, Floor + Table, 3.26f), 70, "cider"),
        new("chair", new(5.2f, Floor, 2.86f)), new("chair", new(5.85f, Floor, 2.82f), -8),
        new("chair", new(5.16f, Floor, 4.16f), 180), new("chair", new(5.82f, Floor, 4.24f), 168),
        new("chair", new(6.62f, Floor, 3.5f), -90),

        // Along the north wall, to the shelf and what is under it.
        new("bookcase", new(3.62f, Floor, 0.52f)),
        new("clock", new(4.64f, Floor, 0.52f)),
        new("bookcase", new(5.54f, Floor, 0.52f)),
        new("chest", new(7.1f, Floor, 0.66f)),
        new("crate", new(8.2f, Floor, 0.74f), 6),
        new("vase", new(6.48f, Shelf, 0.45f)), new("bottle", new(6.8f, Shelf, 0.43f), 10), new("bottle", new(7.02f, Shelf, 0.46f), -14, "cider"),
        new("vase", new(7.32f, Shelf, 0.45f), 90), new("bottle", new(7.62f, Shelf, 0.44f)), new("bowl", new(7.92f, Shelf, 0.46f)), new("vase", new(8.28f, Shelf, 0.45f), 45),
        new("picture", new(5.1f, 3.05f, North)), new("poster", new(7.35f, 2.75f, North)),
        new("sconce", new(4.125f, 2.55f, NorthPost)), new("sconce", new(6.125f, 2.4f, NorthPost)),

        // The east wall and its window.
        new("plant", new(8.22f, Floor, 1.72f)),
        new("stool", new(8.3f, Floor, 2.6f), 12), new("vase", new(8.3f, Floor + Stool, 2.6f)),
        new("stool", new(7.7f, Floor, 3.7f), 30),
        new("cupboard", new(8.41f, Floor, 5.62f), -90),
        new("lamp", new(8.41f, Floor + Cupboard, 5.36f), -90), new("bottle", new(8.45f, Floor + Cupboard, 5.92f), 33), new("bottle", new(8.3f, Floor + Cupboard, 6.05f), -80, "cider"),
        new("picture", new(East, 2.35f, 1.0f), -90, "sea"),
        new("sconce", new(EastPost, 2.5f, 1.625f), -90), new("sconce", new(EastPost, 2.5f, 5.375f), -90),

        // Under the window to the south.
        new("table", new(6.4f, Floor, 6.2f)),
        new("lamp", new(5.95f, Floor + Table, 6.32f), 180), new("bowl", new(6.42f, Floor + Table, 6.12f), 40), new("bottle", new(6.86f, Floor + Table, 6.3f)),
        new("chair", new(6.35f, Floor, 5.6f), 8),
        new("plant", new(7.95f, Floor, 6.26f), 50),
        new("sconce", new(4.625f, 2.4f, SouthPost), 180),

        // Beside the door.
        new("barrel", new(2.72f, Floor, 6.28f)), new("barrel", new(1.96f, Floor, 6.3f), 25), new("barrel", new(2.3f, Floor, 5.58f), 50),
        new("crate", new(0.74f, Floor, 6.28f)), new("crate", new(0.76f, Floor, 5.46f), 4), new("crate", new(0.78f, Floor + Crate, 5.92f), -9),
        new("picture", new(West, 2.4f, 5.3f), 90, "sea"),
        new("sconce", new(WestPost, 2.3f, 4.5f), 90),

        // Under the loft: nothing high, for it to come down on.
        new("crate", new(1.3f, Floor, 0.76f)),
        new("barrel", new(0.82f, Floor, 1.72f)), new("barrel", new(0.8f, Floor, 2.5f), 30),

        // On it.
        new("bookcase", new(1.14f, Loft, 0.64f)),
        new("crate", new(2.3f, Loft, 0.88f), 3),
        new("table", new(1.55f, Loft, 2.25f), 90),
        new("lamp", new(1.55f, Loft + Table, 1.9f)), new("bowl", new(1.5f, Loft + Table, 2.36f)), new("bottle", new(1.62f, Loft + Table, 2.74f)),
        new("chair", new(0.86f, Loft, 2.2f), 90), new("chair", new(2.28f, Loft, 2.3f), -82),
        new("barrel", new(0.86f, Loft, 3.36f)),

        // From the beams.
        new("lantern", new(5.5f, Beam, 3.5f)), new("lantern", new(3.5f, Beam, 5.2f)), new("lantern", new(7.5f, Beam, 5.0f)),

        // By the west wall, for the dog.
        new("kennel", new(0.76f, Floor, 4.5f), 90),
    ];
}
