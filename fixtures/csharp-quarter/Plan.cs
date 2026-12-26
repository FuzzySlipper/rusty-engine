using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>Voxels from the first corner up to the second.</summary>
internal readonly record struct Box(int X0, int Y0, int Z0, int X1, int Y1, int Z1)
{
    /// <summary>The box between two corners given in metres.</summary>
    public static Box Of(float x0, float y0, float z0, float x1, float y1, float z1) =>
        new(Plan.Of(x0), Plan.Of(y0), Plan.Of(z0), Plan.Of(x1), Plan.Of(y1), Plan.Of(z1));

    public Vector3 Low => new Vector3(X0, Y0, Z0) * Plan.Voxel;
    public Vector3 High => new Vector3(X1, Y1, Z1) * Plan.Voxel;
    public Vector3 Middle => (Low + High) / 2;
    public Vector3 Half => (High - Low) / 2;

    public bool Holds(Vector3 at) => Vector3.Clamp(at, Low, High) == at;
    public Box In(int by) => new(X0 + by, Y0, Z0 + by, X1 - by, Y1, Z1 - by);
}

/// <summary>What the voxels are, by material slot.</summary>
internal enum Stuff : byte
{
    None, Earth, Cobble, Stone, Brick, Plaster, Ochre, Rose, Timber, Boards, Shingle, Thatch, Straw, Cloth, Red, Char, Glass, Iron,
    /// <summary>What is spilt: it lies on voxels and is none.</summary>
    Oil,
}

/// <summary>A door: what it shuts, and the edge it hangs on.</summary>
internal sealed record DoorPlan(string Name, Box Shut, bool AlongX, bool HingeLow, bool Open, bool OpensUp = false);

/// <summary>All voxels of the quarter.</summary>
internal sealed class Cells
{
    private readonly byte[] cells = new byte[Plan.Width * Plan.Height * Plan.Depth];

    public Stuff this[int x, int y, int z]
    {
        get => Inside(x, y, z) ? (Stuff)cells[x + Plan.Width * (y + Plan.Height * z)] : Stuff.None;
        set { if (Inside(x, y, z)) cells[x + Plan.Width * (y + Plan.Height * z)] = (byte)value; }
    }

    public Stuff this[VoxelAddress at]
    {
        get => this[(int)at.X, (int)at.Y, (int)at.Z];
        set => this[(int)at.X, (int)at.Y, (int)at.Z] = value;
    }

    public Stuff At(Vector3 at) => this[(int)MathF.Floor(at.X / Plan.Voxel), (int)MathF.Floor(at.Y / Plan.Voxel), (int)MathF.Floor(at.Z / Plan.Voxel)];

    public void Fill(Box box, Stuff stuff)
    {
        for (int z = box.Z0; z < box.Z1; z++)
            for (int y = box.Y0; y < box.Y1; y++)
                for (int x = box.X0; x < box.X1; x++)
                    this[x, y, z] = stuff;
    }

    private static bool Inside(int x, int y, int z) => (uint)x < Plan.Width && (uint)y < Plan.Height && (uint)z < Plan.Depth;
}

/// <summary>
/// A quarter of a town by its canal, 48 by 40 m, in voxels of an eighth of a metre, x to the east and z to the south. All of
/// it is one place, so that what happens in one house can come to the next. Going round from the north-west: the tower, the
/// row house, the thatched stable, the dry dock with its sluice, the timber warehouse, the lane to the bridge, the workshop
/// over its powder cellar, and the tavern over its own. The canal runs along the south, with a quay beyond it.
/// </summary>
internal static class Plan
{
    public const int PerMetre = 8;
    public const float Voxel = 1f / PerMetre;
    public const int ChunkSize = 16;
    public const int Width = 48 * PerMetre, Height = 16 * PerMetre, Depth = 40 * PerMetre;

    /// <summary>Metres: the streets, the water of the canal and its bed, and the floor of both cellars.</summary>
    public const float Street = 3, Water = 2.5f, Bed = 0.75f, Cellar = 0.5f;
    private const float CellarTop = 2.625f, Beam = 0.25f, CanalFrom = 31, CanalTo = 37;
    /// <summary>What nothing breaks, burns or lets go of: the ground under the cellars.</summary>
    public const int Foundation = 4;
    /// <summary>Metres: what goes over the edge of the quarter and is this far down is gone.</summary>
    public const float LostBelow = -10;

    public static readonly Box Canal = Box.Of(0, Bed, CanalFrom, 48, Street, CanalTo);
    public static readonly Box TavernCellar = Box.Of(3.5f, Cellar, 20, 13.75f, CellarTop, 30.25f);
    public static readonly Box PowderCellar = Box.Of(14, Cellar, 21.5f, 22.5f, CellarTop, 30.75f);
    public static readonly Box Tavern = Box.Of(3, Street, 19, 14, 8.5f, 31);
    public static readonly Box Workshop = Box.Of(14, Street, 20, 23, 6, 31);
    public static readonly Box Warehouse = Box.Of(26, Street, 18, 36, 7.5f, 31);
    public static readonly Box Stable = Box.Of(36.5f, Street, 4, 47, 5.5f, 13);
    public static readonly Box Row = Box.Of(22.5f, Street, 0.5f, 34, 8.25f, 6.5f);
    public static readonly Box Tower = Box.Of(3, Street, 3, 9, 14, 9);
    public static readonly Box Dock = Box.Of(38.5f, Bed, 20, 46.5f, Street, 28.5f);
    public static readonly Box Passage = Box.Of(41, Bed, 28.5f, 44, Street, CanalFrom);
    public static readonly Box Gate = Box.Of(41, Bed, 29.5f, 44, 3.25f, 29.875f);
    public static readonly Box Yard = Box.Of(10.5f, Street, 5, 35, 5, 17);

    /// <summary>Where one gets out of the quarter: the north gate, both streets, and over the bridge.</summary>
    public static readonly (string Name, Vector3 At)[] Exits =
        [("north", new(19.25f, Street, 0.6f)), ("west", new(0.6f, Street, 14)), ("east", new(47.4f, Street, 15.8f)), ("quay", new(12, Street, 38.6f))];

    /// <summary>Where the powder stands in its cellar, and the kilograms of TNT it is worth.</summary>
    public static readonly Vector3 Powder = new(16.4f, Cellar + 0.5f, 29);
    public const float PowderKilograms = 24;

    /// <summary>The shelf of lamp oil in the workshop, and the lamp that falls in the warehouse.</summary>
    public static readonly Vector3 OilShelf = new(15.2f, Street, 28.5f), Lamp = new(28.25f, Street + 0.2f, 26.8f);

    private const float DoorTop = Street + 2.25f;

    public static readonly DoorPlan[] Doors =
    [
        new("tavern", Box.Of(8, Street, 19, 9.25f, DoorTop, 19.25f), true, true, true),
        new("tavern side", Box.Of(3, Street, 25, 3.25f, DoorTop, 26.25f), false, true, false),
        new("workshop", Box.Of(17.5f, Street, 20, 19, DoorTop, 20.25f), true, true, true),
        new("workshop side", Box.Of(22.75f, Street, 24, 23, DoorTop, 25.25f), false, true, true),
        new("warehouse left", Box.Of(26, Street, 21, 26.25f, Street + 2.75f, 22.5f), false, true, true),
        new("warehouse right", Box.Of(26, Street, 22.5f, 26.25f, Street + 2.75f, 24), false, false, true),
        new("warehouse yard", Box.Of(30, Street, 18, 31.5f, DoorTop, 18.25f), true, true, true),
        new("tower", Box.Of(5.5f, Street, 8.5f, 6.75f, DoorTop, 9), true, true, true),
        new("row", Box.Of(27, Street, 6.25f, 28.25f, DoorTop, 6.5f), true, true, true),
    ];

    /// <summary>What hangs outside and in, and gives light by night.</summary>
    public static readonly Vector3[] Lamps =
    [
        new(10.2f, 5.6f, 18.6f), new(20, 5.4f, 19.6f), new(25.6f, 5.9f, 20.4f), new(32.2f, 5.6f, 17.6f), new(35.4f, 4.9f, 5.6f), new(9.6f, 5.2f, 7.2f), new(23, 4.9f, 37.6f), new(37.4f, 4.9f, 19.4f),
        new(8.4f, 5.2f, 24), new(6.4f, 5.2f, 28), new(18.4f, 5.2f, 26), new(28.4f, 5.4f, 27.2f), new(8.5f, 2.3f, 25), new(30, 5.2f, 3.4f), new(41, 5, 8.4f),
    ];

    public static int Of(float metres) => (int)MathF.Round(metres * PerMetre);

    public static Cells Build()
    {
        Cells cells = new();
        Ground(cells);
        Tavern_(cells);
        Workshop_(cells);
        Warehouse_(cells);
        Row_(cells);
        Stable_(cells);
        Tower_(cells);
        Yard_(cells);
        return cells;
    }

    private static void Ground(Cells cells)
    {
        cells.Fill(Box.Of(0, 0, 0, 48, Street, 40), Stuff.Earth);
        cells.Fill(Box.Of(0, Street - Voxel, 0, 48, Street, 40), Stuff.Cobble);
        // Quay walls on both sides of the canal, and copings on them.
        cells.Fill(Box.Of(0, Bed - 0.25f, CanalFrom - 0.75f, 48, Street, CanalTo + 0.75f), Stuff.Stone);
        cells.Fill(Canal, Stuff.None);
        // The dock and its passage.
        cells.Fill(Dock with { X0 = Dock.X0 - 4, X1 = Dock.X1 + 4, Y0 = Dock.Y0 - 2, Z0 = Dock.Z0 - 4, Z1 = Of(CanalFrom) }, Stuff.Stone);
        cells.Fill(Dock, Stuff.None);
        cells.Fill(Passage, Stuff.None);
        Steps(cells, Box.Of(38.5f, Bed, 20, 39.5f, Street, 20), 18, 1, Stuff.Stone, false);
        // The bridge: boards on beams on posts.
        cells.Fill(Box.Of(23.25f, Street - Voxel, 30.75f, 25.75f, Street, 37.25f), Stuff.Boards);
        foreach (float x in (float[])[23.25f, 24.375f, 25.5f])
        {
            cells.Fill(Box.Of(x, Street - Voxel - Beam, 30.75f, x + Beam, Street - Voxel, 37.25f), Stuff.Timber);
            foreach (float z in (float[])[32.5f, 35.25f]) cells.Fill(Box.Of(x, Bed - 0.25f, z, x + Beam, Street - Voxel, z + Beam), Stuff.Timber);
        }
        foreach (float x in (float[])[23.25f, 25.625f])
        {
            cells.Fill(Box.Of(x, Street + 0.875f, 30.75f, x + Voxel, Street + 1, 37.25f), Stuff.Timber);
            for (float z = 30.75f; z < 37.25f; z += 1.0625f) cells.Fill(Box.Of(x, Street, z, x + Voxel, Street + 0.875f, z + Voxel), Stuff.Timber);
        }
        // A wall along the north with the gate in it.
        cells.Fill(Box.Of(0, Street, 0, 48, Street + 3, 0.5f), Stuff.Stone);
        cells.Fill(Box.Of(17.5f, Street, 0, 21, Street + 2.75f, 0.5f), Stuff.None);
        cells.Fill(Box.Of(17, Street + 3, 0, 21.5f, Street + 3.75f, 0.5f), Stuff.Stone);
    }

    private static void Tavern_(Cells cells)
    {
        Box house = Tavern;
        cells.Fill(TavernCellar, Stuff.None);
        // The cellar's own walls and pillars of stone.
        Around(cells, TavernCellar with { X0 = TavernCellar.X0 - 2, X1 = TavernCellar.X1 }, 2, Stuff.Stone);
        foreach (float x in (float[])[7, 10]) foreach (float z in (float[])[23, 27]) cells.Fill(Box.Of(x, Cellar, z, x + 0.375f, CellarTop, z + 0.375f), Stuff.Stone);
        Floor(cells, house.In(2), Of(CellarTop), true);
        Walls(cells, house with { Y1 = Of(6) }, Stuff.Stone, false);
        Walls(cells, house with { Y0 = Of(6) }, Stuff.Ochre, true);
        cells.Fill(house.In(2) with { Y0 = Of(Street), Y1 = house.Y1 }, Stuff.None);
        Floor(cells, house.In(2), Of(5.625f), true);
        Gable(cells, house, false, 0.8f, Stuff.Ochre, Stuff.Shingle);
        // Down to the cellar along the west wall, and up along the east wall.
        cells.Fill(Box.Of(3.5f, CellarTop, 22.5f, 4.5f, Street, 25.5f), Stuff.None);
        Steps(cells, Box.Of(3.5f, Cellar, 25, 4.5f, Street, 25), 20, -1, Stuff.Stone, true);
        cells.Fill(Box.Of(12.5f, 5.625f, 21.5f, 13.75f, 6, 24.5f), Stuff.None);
        Steps(cells, Box.Of(12.75f, Street, 21.5f, 13.75f, 6, 21.5f), 24, 1, Stuff.Boards, false);
        // Rooms upstairs.
        cells.Fill(Box.Of(3.25f, 6, 24.875f, 12.25f, 8.25f, 25), Stuff.Boards);
        cells.Fill(Box.Of(8, 6, 24.875f, 9, 8, 25), Stuff.None);
        foreach (float x in (float[])[4, 6.5f, 10]) cells.Fill(Box.Of(x, 6, 26.5f, x + 1.25f, 6.5f, 28.75f), Stuff.Cloth);
        // The bar, tables and benches, and the hearth with its chimney.
        cells.Fill(Box.Of(10.25f, Street, 27, 10.75f, Street + 1.125f, 30.5f), Stuff.Timber);
        foreach (float z in (float[])[21.5f, 26])
            foreach (float x in (float[])[5.75f, 9])
            {
                if (x > 8 && z < 22) continue;
                cells.Fill(Box.Of(x, Street + 0.75f, z, x + 0.875f, Street + 0.875f, z + 2.25f), Stuff.Boards);
                foreach (float leg in (float[])[0.25f, 1.875f]) cells.Fill(Box.Of(x + 0.375f, Street, z + leg, x + 0.5f, Street + 0.75f, z + leg + Voxel), Stuff.Timber);
                foreach (float side in (float[])[-0.5f, 1.125f]) cells.Fill(Box.Of(x + side, Street, z, x + side + 0.25f, Street + 0.5f, z + 2.25f), Stuff.Boards);
            }
        cells.Fill(Box.Of(3.25f, Street, 28, 4, 13, 30), Stuff.Brick);
        cells.Fill(Box.Of(3.375f, Street + 0.25f, 28.25f, 4, Street + 1.25f, 29.75f), Stuff.None);
        cells.Fill(Box.Of(3.375f, Street + 1.25f, 28.5f, 3.875f, 13, 29.5f), Stuff.None);
        Windows(cells, house, Street + 1, 1.25f, [(0, 1.5f), (0, 7.75f), (3, 1.75f), (3, 3.75f), (2, 1.75f), (2, 6)]);
        Windows(cells, house, 6.75f, 1.125f, [(0, 1.75f), (0, 4.75f), (0, 8), (1, 1.75f), (1, 4.75f), (1, 8), (2, 2), (2, 6), (3, 1.25f), (3, 4.5f)]);
        Cut(cells, "tavern", "tavern side");
    }

    private static void Workshop_(Cells cells)
    {
        Box house = Workshop;
        // Brick to the canal, two voxels of it, and to the tavern's cellar.
        cells.Fill(PowderCellar with { X0 = PowderCellar.X0 - 2, Z1 = Of(CanalFrom), X1 = PowderCellar.X1 + 2, Z0 = PowderCellar.Z0 - 2 }, Stuff.Brick);
        cells.Fill(PowderCellar, Stuff.None);
        // An arch led through to the tavern's cellar once, and is shut with bricks one deep.
        Box arch = Box.Of(13.25f, Cellar, 26.5f, 14, 2.25f, 29);
        cells.Fill(arch, Stuff.None);
        cells.Fill(arch with { X0 = arch.X1 - 1 }, Stuff.Brick);
        Floor(cells, house.In(2), Of(CellarTop), true);
        // The tavern's wall is its own on that side.
        Walls(cells, house with { X0 = house.X0 - 2 }, Stuff.Plaster, true);
        Walls(cells, Tavern with { Y1 = Of(6) }, Stuff.Stone, false, side: 1);
        cells.Fill(house.In(2) with { X0 = house.X0 }, Stuff.None);
        Gable(cells, house, false, 0.75f, Stuff.Plaster, Stuff.Shingle, 0);
        cells.Fill(Box.Of(21.25f, CellarTop, 23, 22.375f, Street, 25.5f), Stuff.None);
        Steps(cells, Box.Of(21.25f, Cellar, 23, 22.375f, Street, 23), 20, 1, Stuff.Stone, false);
        // Shelves of oil along the tavern's wall, benches, and the forge.
        for (float z = 26.5f; z < 30.5f; z += 1.875f) cells.Fill(Box.Of(14, Street, z, 14.625f, Street + 2, z + Voxel), Stuff.Timber);
        foreach (float y in (float[])[0.5f, 1.125f, 1.75f]) cells.Fill(Box.Of(14, Street + y, 26.5f, 14.625f, Street + y + Voxel, 30.375f), Stuff.Boards);
        cells.Fill(Box.Of(17, Street + 0.75f, 24, 20, Street + 0.875f, 25), Stuff.Boards);
        foreach (float x in (float[])[17.125f, 19.75f]) cells.Fill(Box.Of(x, Street, 24.375f, x + Voxel, Street + 0.75f, 24.625f), Stuff.Timber);
        cells.Fill(Box.Of(20.5f, Street, 29.25f, 22.5f, Street + 0.875f, 30.5f), Stuff.Brick);
        cells.Fill(Box.Of(21, Street + 0.875f, 29.75f, 22.25f, 10.5f, 30.625f), Stuff.Brick);
        cells.Fill(Box.Of(21.25f, Street + 1, 29.5f, 22, Street + 1.75f, 30.375f), Stuff.None);
        cells.Fill(Box.Of(21.25f, Street + 1, 30, 22, 10.5f, 30.375f), Stuff.None);
        Windows(cells, house, Street + 1, 1.125f, [(0, 1.25f), (0, 6.5f), (1, 1.75f), (1, 6.5f), (2, 1.5f), (2, 4)]);
        Cut(cells, "workshop", "workshop side");
    }

    private static void Warehouse_(Cells cells)
    {
        Box house = Warehouse;
        Walls(cells, house, Stuff.Boards, true, 1);
        cells.Fill(house.In(2) with { Y0 = Of(Street) }, Stuff.None);
        Gable(cells, house, false, 0.9f, Stuff.Boards, Stuff.Shingle);
        // Posts that carry a loft over the canal's half.
        foreach (float x in (float[])[29, 32.75f])
            foreach (float z in (float[])[20.5f, 24.5f, 28])
                cells.Fill(Box.Of(x, Street, z, x + Beam, 7.5f, z + Beam), Stuff.Timber);
        foreach (float z in (float[])[20.5f, 24.5f, 28]) cells.Fill(Box.Of(26.25f, 7.25f, z, 35.75f, 7.5f, z + Beam), Stuff.Timber);
        Box loft = Box.Of(26.25f, 5.625f, 24.5f, 35.75f, 6, 30.75f);
        Floor(cells, loft, loft.Y0, false);
        Steps(cells, Box.Of(30.25f, Street, 21, 31.25f, 6, 21), 28, 1, Stuff.Boards, false);
        // Bales of cloth and straw, stacked as they came.
        (float X, float Z, int High, Stuff Of)[] bales =
        [
            (26.75f, 26, 2, Stuff.Straw), (26.75f, 27.75f, 2, Stuff.Straw), (28.5f, 29, 2, Stuff.Straw), (30.25f, 29, 2, Stuff.Straw), (33.25f, 28.75f, 3, Stuff.Cloth), (34.25f, 26.75f, 3, Stuff.Cloth),
            (34.25f, 24.75f, 2, Stuff.Red), (34.25f, 22.5f, 3, Stuff.Cloth), (34.25f, 20.5f, 2, Stuff.Red), (33.25f, 18.75f, 2, Stuff.Straw), (27, 18.75f, 2, Stuff.Straw), (30.25f, 25.5f, 2, Stuff.Red),
        ];
        foreach ((float x, float z, int high, Stuff stuff) in bales)
            for (int at = 0; at < high; at++)
                cells.Fill(Box.Of(x + (at % 2) * Voxel, Street + at * 0.75f, z, x + 1.375f, Street + at * 0.75f + 0.625f, z + 1.25f - (at % 2) * Voxel), stuff);
        foreach ((float x, float z) in ((float, float)[])[(27, 28.5f), (29, 28.75f), (32.5f, 28.5f), (34, 26)])
            for (int at = 0; at < 2; at++) cells.Fill(Box.Of(x, 6 + at * 0.75f, z, x + 1.375f, 6.625f + at * 0.75f, z + 1.25f), x < 30 ? Stuff.Straw : Stuff.Cloth);
        // A hoist over the canal's side.
        cells.Fill(Box.Of(30.875f, 10.25f, 30.5f, 31.125f, 10.5f, 32.25f), Stuff.Timber);
        cells.Fill(Box.Of(30, 6, 30.75f, 32, 8, 31), Stuff.None);
        Windows(cells, house, Street + 1.25f, 1, [(1, 2.5f), (1, 6), (1, 9.5f), (0, 7.5f)]);
        Cut(cells, "warehouse left", "warehouse right", "warehouse yard");
    }

    private static void Row_(Cells cells)
    {
        Box house = Row;
        Walls(cells, house with { Y1 = Of(5.75f) }, Stuff.Rose, true);
        Walls(cells, house with { Y0 = Of(5.75f) }, Stuff.Plaster, true);
        cells.Fill(house.In(2) with { Y0 = Of(Street) }, Stuff.None);
        Floor(cells, house.In(2), Of(5.5f), true);
        cells.Fill(Box.Of(28.25f, Street, 0.75f, 28.375f, 8.25f, 6.25f), Stuff.Plaster);
        cells.Fill(Box.Of(28.25f, Street, 3, 28.375f, Street + 2, 4), Stuff.None);
        Gable(cells, house, true, 0.85f, Stuff.Plaster, Stuff.Shingle);
        cells.Fill(Box.Of(23.5f, Street + 0.75f, 2, 25.5f, Street + 0.875f, 3), Stuff.Boards);
        cells.Fill(Box.Of(24.25f, Street, 2.25f, 24.5f, Street + 0.75f, 2.75f), Stuff.Timber);
        foreach (float x in (float[])[23.25f, 30, 32]) cells.Fill(Box.Of(x, 5.875f, 1.25f, x + 1.25f, 6.375f, 3.25f), Stuff.Red);
        Windows(cells, house, Street + 1, 1.125f, [(2, 1.5f), (2, 7.5f), (2, 9.5f), (3, 2.25f)]);
        Windows(cells, house, 6.375f, 1.125f, [(2, 1.5f), (2, 4.5f), (2, 7), (2, 9.5f), (1, 2.25f), (3, 2.25f)]);
        Cut(cells, "row");
    }

    private static void Stable_(Cells cells)
    {
        Box house = Stable;
        // Open to the south: posts there, boards behind and beside.
        Walls(cells, house, Stuff.Boards, true, 1);
        cells.Fill(house.In(2) with { Y0 = Of(Street) }, Stuff.None);
        cells.Fill(Box.Of(37, Street, 12.5f, 46.5f, 5.25f, 13), Stuff.None);
        foreach (float x in (float[])[39.75f, 43.25f]) cells.Fill(Box.Of(x, Street, 12.75f, x + Beam, 5.5f, 13), Stuff.Timber);
        Gable(cells, house, true, 0.8f, Stuff.Boards, Stuff.Thatch);
        foreach (float x in (float[])[39.75f, 43.25f]) cells.Fill(Box.Of(x, Street, 5, x + Voxel, Street + 1.25f, 9.5f), Stuff.Boards);
        cells.Fill(Box.Of(37, Street, 4.5f, 46.5f, Street + 0.125f, 8.5f), Stuff.Straw);
        cells.Fill(Box.Of(44.25f, Street, 9.75f, 46.25f, Street + 1.5f, 11.75f), Stuff.Straw);
    }

    private static void Tower_(Cells cells)
    {
        Box house = Tower;
        cells.Fill(house, Stuff.Stone);
        Box room = house.In(4);
        cells.Fill(room, Stuff.None);
        // Its battlements stand out a little.
        Around(cells, new(house.X0 - 2, house.Y1 - 10, house.Z0 - 2, house.X1 + 2, house.Y1, house.Z1 + 2), 3, Stuff.Stone);
        for (int at = 0; at < house.X1 - house.X0; at += 10)
        {
            cells.Fill(new(house.X0 + at, house.Y1 - 4, house.Z0 - 2, house.X0 + at + 5, house.Y1, house.Z1 + 2), Stuff.None);
            cells.Fill(new(house.X0 - 2, house.Y1 - 4, house.Z0 + at, house.X1 + 2, house.Y1, house.Z0 + at + 5), Stuff.None);
        }
        // Three flights of boards round the inside, a landing in each corner, and a floor on every one.
        const int flight = 24, landing = 8;
        for (int up = 0; up < 3; up++)
        {
            int from = Of(Street) + up * flight, top = from + flight;
            Floor(cells, room, top - 3, true);
            bool west = up % 2 == 0;
            int x = west ? room.X0 : room.X1 - landing;
            int start = west ? room.Z0 + landing : room.Z1 - landing;
            cells.Fill(new(x, top - 3, west ? start - 2 : start - flight, x + landing, top, west ? start + flight : start + 2), Stuff.None);
            Steps(cells, new(x, from, start, x + landing, top, start), flight, west ? 1 : -1, Stuff.Boards, false);
        }
        foreach (float y in (float[])[7, 10])
        {
            cells.Fill(Box.Of(5.75f, y, 8, 6.25f, y + 1.25f, 9), Stuff.None);
            cells.Fill(Box.Of(8, y, 5.75f, 9, y + 1.25f, 6.25f), Stuff.None);
        }
        Cut(cells, "tower");
    }

    private static void Yard_(Cells cells)
    {
        // A well, two stalls with awnings, stacked wood, and a low wall on the far quay.
        Box well = Box.Of(19, Street, 9.5f, 20.75f, Street + 0.75f, 11.25f);
        cells.Fill(well, Stuff.Stone);
        cells.Fill(well.In(3) with { Y0 = Of(Bed) }, Stuff.None);
        foreach (float x in (float[])[11.5f, 14.75f])
        {
            foreach (float px in (float[])[0, 2.125f]) foreach (float pz in (float[])[0, 1.625f]) cells.Fill(Box.Of(x + px, Street, 8 + pz, x + px + Voxel, Street + 2.25f, 8 + pz + Voxel), Stuff.Timber);
            cells.Fill(Box.Of(x, Street + 0.75f, 9, x + 2.25f, Street + 0.875f, 9.75f), Stuff.Boards);
            for (int at = 0; at < 7; at++) cells.Fill(Box.Of(x - 0.125f, Street + 2.25f + (6 - at) * Voxel / 2, 7.875f + at * 0.3f, x + 2.375f, Street + 2.375f + (6 - at) * Voxel / 2, 8.25f + at * 0.3f), x < 12 ? Stuff.Red : Stuff.Cloth);
        }
        cells.Fill(Box.Of(33.75f, Street, 8, 35.5f, Street + 1.25f, 11), Stuff.Timber);
        cells.Fill(Box.Of(0, Street, 39.625f, 48, Street + 0.75f, 40), Stuff.Stone);
    }

    /// <summary>Boards on beams that go across, with their top <paramref name="y"/> and three voxels up.</summary>
    private static void Floor(Cells cells, Box over, int y, bool alongX)
    {
        const int every = 10;
        if (alongX)
            for (int z = over.Z0 + 4; z < over.Z1; z += every) cells.Fill(new(over.X0, y, z, over.X1, y + 2, z + 2), Stuff.Timber);
        else
            for (int x = over.X0 + 4; x < over.X1; x += every) cells.Fill(new(x, y, over.Z0, x + 2, y + 2, over.Z1), Stuff.Timber);
        for (int z = over.Z0; z < over.Z1; z++)
            for (int x = over.X0; x < over.X1; x++)
            {
                if (cells[x, y, z] != Stuff.Timber) cells[x, y, z] = Stuff.None;
                if (cells[x, y + 1, z] != Stuff.Timber) cells[x, y + 1, z] = Stuff.None;
                cells[x, y + 2, z] = Stuff.Boards;
            }
    }

    private static void Around(Cells cells, Box box, int thick, Stuff stuff)
    {
        cells.Fill(box with { X1 = box.X0 + thick }, stuff);
        cells.Fill(box with { X0 = box.X1 - thick }, stuff);
        cells.Fill(box with { Z1 = box.Z0 + thick }, stuff);
        cells.Fill(box with { Z0 = box.Z1 - thick }, stuff);
    }

    /// <summary>Four walls two voxels thick, or of boards one thick before their posts, with a frame of timber in them.</summary>
    private static void Walls(Cells cells, Box box, Stuff stuff, bool framed, int thick = 2, int? side = null)
    {
        const int bay = 13;
        if (side == 1) cells.Fill(box with { X0 = box.X1 - thick }, stuff);
        else Around(cells, box, thick, stuff);
        if (!framed) return;
        for (int at = 0; at < 4; at++) Frame(cells, box, at, stuff, bay);
    }

    private static void Frame(Cells cells, Box box, int side, Stuff stuff, int bay)
    {
        int length = side % 2 == 0 ? box.X1 - box.X0 : box.Z1 - box.Z0, high = box.Y1 - box.Y0;
        for (int along = 0; along < length; along++)
        {
            int at = along % bay;
            bool post = at < 2 || along >= length - 2;
            bool brace = (along / bay == 0 || along / bay == (length - 1) / bay) && stuff != Stuff.Boards;
            for (int up = 0; up < high; up++)
            {
                bool beam = up < 1 || up >= high - 2;
                bool slant = brace && Math.Abs((along / bay == 0 ? at : bay - at) * high / bay - up) < 2;
                if (!post && !beam && !slant) continue;
                // Boards hang before the frame, and the frame shows in what else there is.
                int first = stuff == Stuff.Boards && !post ? 1 : 0;
                for (int deep = first; deep < 2; deep++) Put(cells, box, side, along, up, deep, Stuff.Timber);
            }
        }
    }

    /// <summary>North, east, south or west side: how far along it, up and into the house.</summary>
    private static void Put(Cells cells, Box box, int side, int along, int up, int deep, Stuff stuff)
    {
        (int x, int z) = Side(box, side, along, deep);
        cells[x, box.Y0 + up, z] = stuff;
    }

    private static (int X, int Z) Side(Box box, int side, int along, int deep) => side switch
    {
        0 => (box.X0 + along, box.Z0 + deep),
        1 => (box.X1 - 1 - deep, box.Z0 + along),
        2 => (box.X0 + along, box.Z1 - 1 - deep),
        _ => (box.X0 + deep, box.Z0 + along),
    };

    /// <summary>Holes a metre wide with a pane in each and a cross of lead: by side, and metres along it.</summary>
    private static void Windows(Cells cells, Box house, float y, float high, (int Side, float Along)[] windows)
    {
        const int wide = 8, trim = 1;
        int low = Of(y) - house.Y0, tall = Of(high);
        foreach ((int side, float along) in windows)
            for (int at = -trim; at < wide + trim; at++)
                for (int up = -trim; up < tall + trim; up++)
                {
                    bool frame = at < 0 || at >= wide || up < 0 || up >= tall;
                    if (frame) Put(cells, house, side, Of(along) + at, low + up, 0, Stuff.Timber);
                    else
                    {
                        Put(cells, house, side, Of(along) + at, low + up, 0, Stuff.None);
                        Put(cells, house, side, Of(along) + at, low + up, 1, Stuff.Glass);
                    }
                }
    }

    /// <summary>A roof of two slopes with its ridge along x or z, its gables filled, and rafters under it.</summary>
    private static void Gable(Cells cells, Box house, bool alongX, float slope, Stuff wall, Stuff cover, int west = 4)
    {
        const int eaves = 4, over = 3, rafter = 13;
        int thick = cover == Stuff.Thatch ? 3 : 2;
        (int across, int length) = alongX ? (house.Z1 - house.Z0, house.X1 - house.X0) : (house.X1 - house.X0, house.Z1 - house.Z0);
        for (int c = -west; c < across + eaves; c++)
        {
            int rise = (int)MathF.Floor(Math.Min(c, across - 1 - c) * slope);
            for (int l = -over; l < length + over; l++)
            {
                (int x, int z) = alongX ? (house.X0 + l, house.Z0 + c) : (house.X0 + c, house.Z0 + l);
                for (int y = 0; y < thick; y++) cells[x, house.Y1 + rise + y, z] = cover;
                if (c < 0 || c >= across || l < 0 || l >= length) continue;
                bool gable = l < 2 || l >= length - 2;
                bool face = l == 0 || l == length - 1;
                if (gable && (wall != Stuff.Boards || face))
                    for (int y = 0; y < rise; y++) cells[x, house.Y1 + y, z] = c % rafter < 2 || y == rise - 1 ? Stuff.Timber : wall;
                else if ((l % rafter < 2 || gable) && rise > 1)
                    for (int y = Math.Max(0, rise - 2); y < rise; y++) cells[x, house.Y1 + y, z] = Stuff.Timber;
            }
        }
        // The ridge's beam.
        int top = (int)MathF.Floor((across / 2 - 1) * slope) - 2, middle = across / 2 - 1;
        for (int l = 0; l < length; l++)
            for (int c = middle; c < middle + 2; c++)
                for (int y = 0; y < 2; y++)
                    if (alongX) cells[house.X0 + l, house.Y1 + top + y, house.Z0 + c] = Stuff.Timber;
                    else cells[house.X0 + c, house.Y1 + top + y, house.Z0 + l] = Stuff.Timber;
    }

    /// <summary>
    /// Steps from the foot of <paramref name="flight"/> up, two voxels high and as deep as they fit into <paramref name="run"/>
    /// voxels, going north or south from where the flight begins.
    /// </summary>
    private static void Steps(Cells cells, Box flight, int run, int way, Stuff stuff, bool fill)
    {
        const int rise = 2;
        int steps = (flight.Y1 - flight.Y0) / rise;
        for (int step = 0; step < steps; step++)
        {
            int from = step * run / steps, to = (step + 1) * run / steps, top = flight.Y0 + (step + 1) * rise;
            (int z0, int z1) = way > 0 ? (flight.Z0 + from, flight.Z0 + to) : (flight.Z0 - to, flight.Z0 - from);
            cells.Fill(new(flight.X0, stuff == Stuff.Stone || fill ? flight.Y0 : top - rise - 1, z0, flight.X1, top, z1), stuff);
        }
    }

    private static void Cut(Cells cells, params string[] doors)
    {
        foreach (DoorPlan door in Doors.Where(door => doors.Contains(door.Name)))
            cells.Fill(door.AlongX ? door.Shut with { Z0 = door.Shut.Z0 - 1, Z1 = door.Shut.Z1 + 1 } : door.Shut with { X0 = door.Shut.X0 - 1, X1 = door.Shut.X1 + 1 }, Stuff.None);
    }
}
