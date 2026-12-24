using System.Numerics;
using CsharpCity;
using Rusty.Engine;

namespace CsharpCrowds;

/// <summary>
/// A walled market square with stalls and a well; north of it a hall with one door, west of it a terrace up a stair,
/// south of it a field behind a gate. What can be bumped into is boxes, which are drawn, collided with and what the
/// navigation grid is derived from.
/// </summary>
internal sealed class Town : IDisposable
{
    public const float Radius = 0.3f, Height = 1.8f, Cell = 0.25f;
    public const float SquareX = 22, SquareZ = 16, HallDepth = 24, HallX = 12, DoorWidth = 1.4f;
    public const float TerraceHeight = 1.5f, TerraceWest = -36, FieldEnd = 62, GateWidth = 4, LaneWidth = 3;
    private const float Wall = 0.5f, WallHeight = 2.2f, HallHeight = 3.4f, Step = 0.3f, StepRun = 0.4f;
    private const ulong Grid = 1, FirstFact = 1_000, DoorFact = 900;
    private const int Seed = 12375;

    private readonly IEngineContext engine;
    private readonly Palette palette;
    private readonly Random random = new(Seed);
    private readonly List<IDisposable> owned = [];
    private readonly List<AppearanceFact> still = [];
    private readonly List<(Vector3 Center, Vector3 Size)> blocks = [];
    private readonly Appearance doorLook;

    public Town(IEngineContext engine)
    {
        this.engine = engine;
        palette = new(engine.Graphics);
        Pave();
        Shapes walls = new();
        Walls(walls);
        Hall(walls);
        Terrace(walls);
        Place(Make(walls), Vector3.Zero, 0);
        Houses();
        Market();
        Shapes door = new();
        door.Box(Surface.Door, new(0, 1.2f, 0), new(DoorWidth, 2.4f, 0.14f));
        doorLook = Make(door);
        Session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        Collide();
        Navigation = Derive();
    }

    public SpatialSession Session { get; }

    public CollisionNavigationReplaceReceipt Navigation { get; }

    /// <summary>The middles of the hall's doors: the one to the square, and one to the lane beside it.</summary>
    public static readonly Vector3[] Doors = [new(0, 0, -SquareZ - Wall / 2), new(HallX + Wall / 2, 0, -SquareZ - HallDepth / 2)];

    /// <summary>Where people look at a stall: before its counter, and which way.</summary>
    public List<(Vector3 At, float Yaw)> Stands { get; } = [];

    public AppearanceFact[] Still => [.. still];

    /// <summary>Both doors, each closed or swung open.</summary>
    public IEnumerable<AppearanceFact> DoorFacts(bool[] shut)
    {
        for (int index = 0; index < Doors.Length; index++)
        {
            // It hangs on one side of its frame.
            float turn = index * MathF.PI / 2 + (shut[index] ? 0 : MathF.PI / 2);
            Vector3 across = index == 0 ? Vector3.UnitX : Vector3.UnitZ, open = index == 0 ? Vector3.UnitZ : Vector3.UnitX;
            Vector3 at = shut[index] ? Doors[index] : Doors[index] - across * (DoorWidth / 2 + 0.1f) + open * (DoorWidth / 2 + Wall / 2);
            yield return new(DoorFact + (ulong)index, false, 0, new Transform(at, Quaternion.CreateFromAxisAngle(Vector3.UnitY, turn), Vector3.One), doorLook, true, RenderLayer.Scene);
        }
    }

    /// <summary>Nobody's middle goes through a shut door: the cells under it are closed on the grid.</summary>
    public void Shut(bool[] shut)
    {
        List<NavigationTraversalCell> closed = [];
        for (int index = 0; index < Doors.Length; index++)
        {
            if (!shut[index]) continue;
            Vector3 half = index == 0 ? new(DoorWidth / 2, 0, Wall / 2) : new(Wall / 2, 0, DoorWidth / 2);
            for (float x = Doors[index].X - half.X + Cell / 2; x < Doors[index].X + half.X; x += Cell)
            for (float z = Doors[index].Z - half.Z + Cell / 2; z < Doors[index].Z + half.Z; z += Cell)
            for (int y = -1; y <= 1; y++)
                closed.Add(new(new((long)MathF.Floor(x / Cell), y, (long)MathF.Floor(z / Cell)), false, 1));
        }
        engine.Spatial.ReplaceNavigationTraversal(new(Session, closed.ToArray(), Grid));
    }

    /// <summary>Whether anything but the ground is within so many metres of a point.</summary>
    public bool Blocked(Vector2 at, float room)
    {
        foreach ((Vector3 center, Vector3 size) in blocks)
        {
            if (center.Y < 0) continue;
            Vector2 off = Vector2.Abs(at - new Vector2(center.X, center.Z)) - new Vector2(size.X, size.Z) / 2;
            if (off.X < room && off.Y < room) return true;
        }
        return false;
    }

    public void Dispose()
    {
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
        palette.Dispose();
        Session.Dispose();
    }

    private void Solid(Shapes shapes, Surface surface, Vector3 center, Vector3 size)
    {
        shapes.Box(surface, center, size);
        blocks.Add((center, size));
    }

    /// <summary>A wall from one point to another along an axis, on the ground.</summary>
    private void Run(Shapes shapes, Surface surface, float height, Vector2 from, Vector2 to, float thick = Wall)
    {
        Vector2 size = Vector2.Abs(to - from) + new Vector2(thick), middle = (from + to) / 2;
        Solid(shapes, surface, new(middle.X, height / 2, middle.Y), new(size.X, height, size.Y));
    }

    private void Walls(Shapes walls)
    {
        float x = SquareX + Wall / 2, z = SquareZ + Wall / 2;
        Run(walls, Surface.Stone, WallHeight, new(x, -z), new(x, z));
        // The lane beside the hall comes out here.
        float middle = (HallX + x) / 2, half = LaneWidth / 2;
        Run(walls, Surface.Stone, WallHeight, new(HallX, -z), new(middle - half, -z));
        Run(walls, Surface.Stone, WallHeight, new(middle + half, -z), new(x, -z));
        Run(walls, Surface.Stone, WallHeight, new(-x, -z), new(-HallX, -z));
        // To the field through a gate between two posts.
        foreach (int side in (int[])[-1, 1])
        {
            Run(walls, Surface.Stone, WallHeight, new(side * (GateWidth / 2 + Wall / 2), z), new(side * x, z));
            Run(walls, Surface.Stone, WallHeight + 1.2f, new(side * (GateWidth / 2 + 0.4f), z), new(side * (GateWidth / 2 + 0.4f), z), 0.8f);
            Run(walls, Surface.Timber, 1.1f, new(side * x, z), new(side * x, FieldEnd), 0.15f);
        }
        Run(walls, Surface.Timber, 1.1f, new(-x, FieldEnd), new(x, FieldEnd), 0.15f);
    }

    private void Hall(Shapes walls)
    {
        float front = -SquareZ - Wall / 2, back = front - HallDepth, x = HallX + Wall / 2, half = (DoorWidth + Wall) / 2;
        Run(walls, Surface.Lower, HallHeight, new(-x, front), new(-half, front));
        Run(walls, Surface.Lower, HallHeight, new(half, front), new(x, front));
        Run(walls, Surface.Lower, HallHeight, new(-x, front), new(-x, back));
        Run(walls, Surface.Lower, HallHeight, new(-x, back), new(x, back));
        Run(walls, Surface.Lower, HallHeight, new(x, front), new(x, Doors[1].Z + half));
        Run(walls, Surface.Lower, HallHeight, new(x, Doors[1].Z - half), new(x, back));
        // The lintels, over everybody's head.
        walls.Box(Surface.Timber, new(0, 2.6f, front), new(DoorWidth + 0.5f, 0.3f, Wall + 0.1f));
        walls.Box(Surface.Timber, new(x, 2.6f, Doors[1].Z), new(Wall + 0.1f, 0.3f, DoorWidth + 0.5f));
        // A lane from the side door back to the square.
        float lane = SquareX + Wall / 2;
        Run(walls, Surface.Stone, WallHeight, new(lane, front), new(lane, back));
        Run(walls, Surface.Stone, WallHeight, new(x, back), new(lane, back));
        foreach (float table in (float[])[-6.5f, 6.5f])
        foreach (float row in (float[])[-10, -16])
            Solid(walls, Surface.Timber, new(table, 0.4f, front + row), new(5, 0.8f, 1));
    }

    private void Terrace(Shapes walls)
    {
        float x = -SquareX, west = TerraceWest;
        Solid(walls, Surface.Stone, new((x + west) / 2, TerraceHeight / 2, 0), new(x - west, TerraceHeight, 2 * SquareZ));
        int steps = (int)MathF.Round(TerraceHeight / Step) - 1;
        foreach (float stair in (float[])[-9, 9])
            for (int step = 0; step < steps; step++)
            {
                float height = (step + 1) * Step;
                Solid(walls, Surface.Stone, new(x + (steps - step - 0.5f) * StepRun, height / 2, stair), new(StepRun, height, 1.8f));
            }
        // A rail beyond the stairs; between them the edge is open, where wares are let down to the square.
        foreach ((float from, float to) in ((float, float)[])[(-SquareZ, -9.9f), (9.9f, SquareZ)])
            Solid(walls, Surface.Timber, new(x - 0.1f, TerraceHeight + 0.5f, (from + to) / 2), new(0.12f, 1, to - from));
        Run(walls, Surface.Stone, TerraceHeight + 1, new(west, -SquareZ), new(west, SquareZ));
        foreach (int side in (int[])[-1, 1]) Run(walls, Surface.Stone, TerraceHeight + 1, new(west, side * (SquareZ + Wall / 2)), new(x, side * (SquareZ + Wall / 2)));
    }

    /// <summary>Behind the walls, where nobody goes.</summary>
    private void Houses()
    {
        for (int index = 0; index < 5; index++) House(new(SquareX + 6.2f, 0, -36 + index * 12), -MathF.PI / 2);
        for (int index = 0; index < 3; index++) House(new(TerraceWest - 6, 0, -12 + index * 12), MathF.PI / 2);
        for (int index = 0; index < 4; index++) House(new(-18 + index * 12, 0, -SquareZ - HallDepth - 7), 0);
        House(new(-19, 0, -SquareZ - 6.2f), 0);
        House(new(-31, 0, -SquareZ - 6.2f), 0);
        foreach (int side in (int[])[-1, 1])
        for (int index = 0; index < 3; index++)
            House(new(side * (SquareX + 7), 0, 26 + index * 14), -side * MathF.PI / 2);
    }

    private void House(Vector3 at, float turn) => Place(Make(Buildings.House(random)), at, turn);

    private void Market()
    {
        Place(Make(Buildings.Well()), new(0, 0, 0), 0);
        blocks.Add((new(0, 1, 0), new(2.4f, 2, 2.4f)));
        Appearance stall = Make(Buildings.Stall());
        for (int column = 0; column < 4; column++)
        for (int row = 0; row < 2; row++)
        {
            float x = -13.5f + column * 9, z = row == 0 ? -6.5f : 6.5f;
            // Back to back: one faces the wall, one the well.
            foreach (int side in (int[])[-1, 1])
            {
                Vector3 at = new(x, 0, z + side * 0.9f);
                Place(stall, at, side > 0 ? 0 : MathF.PI);
                blocks.Add((at + new Vector3(0, 0.5f, 0), new(2.8f, 1, 1.5f)));
                for (int place = -1; place <= 1; place++)
                    Stands.Add((at + new Vector3(place * 0.95f, 0, side * 1.45f), side > 0 ? 0 : MathF.PI));
            }
        }
        for (int index = 0; index < 14; index++)
        {
            Vector3 at = new(index % 2 == 0 ? SquareX - 0.7f : -SquareX + 0.7f, 0, -14 + index * 2.1f);
            // The foot of the terrace stays free, by the stairs and where one can drop down.
            if (index % 2 == 1 && MathF.Abs(at.Z) < 11.4f) continue;
            Place(Make(Buildings.Prop(index % 3, random)), at, MathF.PI / 2);
            blocks.Add((at + new Vector3(0, 0.4f, 0), new(0.9f, 0.8f, 0.9f)));
        }
    }

    private void Pave()
    {
        Ground("stone.png", 0xa8a196, new(-SquareX - 20, -60), new(SquareX + 20, SquareZ + Wall));
        Ground("plaster.png", 0x7d9455, new(-SquareX - 20, SquareZ + Wall), new(SquareX + 20, FieldEnd + 14));
    }

    private void Ground(string texture, uint tint, Vector2 from, Vector2 to)
    {
        static float Linear(uint channel) => MathF.Pow((channel & 0xff) / 255f, 2.2f);
        RenderResource picture = Keep(engine.Graphics.OpenResource(new(texture, TextureFilter.NearestMipmapped, TextureWrap.Repeat)).Handle);
        Material material = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(Linear(tint >> 16), Linear(tint >> 8), Linear(tint), 1), picture, 0.95f, new(1, 1, 1, 1), Vector3.Zero, 0, false)));
        Shapes sheet = new();
        sheet.Face(Surface.Stone, new(from.X, 0, to.Y), new(to.X, 0, to.Y), new(to.X, 0, from.Y), new(from.X, 0, from.Y));
        Place(Keep(engine.Graphics.CreateMeshAppearance(Keep(engine.Graphics.CreateMeshResource(sheet.Mesh(_ => material).Mesh)))), Vector3.Zero, 0);
        blocks.Add((new((from.X + to.X) / 2, -0.5f, (from.Y + to.Y) / 2), new(to.X - from.X, 1, to.Y - from.Y)));
    }

    private Appearance Make(Shapes shapes) =>
        Keep(engine.Graphics.CreateMeshAppearance(Keep(engine.Graphics.CreateMeshResource(shapes.Mesh(palette.Choose(random)).Mesh))));

    private void Place(Appearance look, Vector3 at, float turn) =>
        still.Add(new(FirstFact + (ulong)still.Count, false, 0, new Transform(at, Quaternion.CreateFromAxisAngle(Vector3.UnitY, turn), Vector3.One), look, true, RenderLayer.Scene));

    private void Collide()
    {
        Vector3[] corners = new Vector3[blocks.Count * 8];
        Triangle[] faces = new Triangle[blocks.Count * 12];
        ReadOnlySpan<Triangle> box =
        [
            new(0, 2, 1), new(0, 3, 2), new(4, 5, 6), new(4, 6, 7), new(0, 1, 5), new(0, 5, 4),
            new(1, 2, 6), new(1, 6, 5), new(2, 3, 7), new(2, 7, 6), new(3, 0, 4), new(3, 4, 7),
        ];
        for (int index = 0; index < blocks.Count; index++)
        {
            (Vector3 center, Vector3 size) = blocks[index];
            for (int corner = 0; corner < 8; corner++)
                corners[index * 8 + corner] = center + size / 2 * new Vector3(corner % 4 is 1 or 2 ? 1 : -1, corner > 3 ? 1 : -1, corner % 4 > 1 ? 1 : -1);
            uint first = (uint)index * 8;
            for (int face = 0; face < box.Length; face++)
                faces[index * 12 + face] = new(box[face].A + first, box[face].B + first, box[face].C + first);
        }
        engine.Spatial.ApplyCollisionResidency(new(Session, new StaticMeshAsset[] { new(1, default, 0, (uint)corners.Length, 0, (uint)faces.Length) }, corners, faces,
            new StaticMeshInstance[] { new(1, 1, new(Vector3.Zero, Quaternion.Identity, Vector3.One)) }, ReadOnlyMemory<ulong>.Empty, ReadOnlyMemory<ulong>.Empty));
    }

    private CollisionNavigationReplaceReceipt Derive()
    {
        CharacterControllerConfig walker = engine.Spatial.DefaultCharacterControllerConfig();
        walker = walker with
        {
            Shape = walker.Shape with { StandingHeight = Height, Radius = Radius },
            Surface = walker.Surface with { MaximumStepHeight = Step + 0.05f },
        };
        Vector3 low = new(TerraceWest - 1, -1, -SquareZ - HallDepth - 2), high = new(SquareX + 1, TerraceHeight + 3, FieldEnd + 1);
        return engine.Spatial.ReplaceCollisionNavigation(new(Session, low, high, engine.Spatial.DefaultCollisionNavigationConfig() with
        {
            GridId = Grid, CellSize = Cell, MaximumCells = 200_000, Character = walker, DiagonalNeighbors = true,
            // Down from the terrace, for those in a hurry.
            MaximumDrop = TerraceHeight + 0.1, VerticalSearchCells = (uint)MathF.Ceiling(TerraceHeight / Cell) + 1,
        }, false));
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
