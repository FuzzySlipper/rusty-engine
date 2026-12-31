using System.Numerics;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>A place to stand and the way to look there, by the Engine's yaw: 0 along -z, a quarter turn along +x.</summary>
internal readonly record struct Stance(Vector3 At, float Yaw)
{
    public Vector3 Ahead => Heading(Yaw);
    public static Vector3 Heading(float yaw) => new(MathF.Sin(yaw), 0, -MathF.Cos(yaw));
    public static float YawOf(Vector3 way) => MathF.Atan2(way.X, -way.Z);
    public static float Turn(float from, float to) => MathF.IEEERemainder(to - from, MathF.Tau);
}

/// <summary>Something that stands in the way: a barrel.</summary>
internal readonly record struct Barrel(Vector3 At, float Radius = Barrel.Usual)
{
    public const float Usual = 0.375f;
    public float Height => Radius * 2.4f;
}

/// <summary>
/// A level market square with barrels that come and go. Two grids lie over it: one for a body that walks, and a wider one
/// that says where somebody can stand with room for elbows. Barrels are solid areas of both.
/// </summary>
internal sealed class Square : IDisposable
{
    public const float HalfX = 5.6f, HalfZ = 3.8f, WalkRadius = 0.3f, StandRadius = 0.42f, Cell = 0.25f;
    public const ulong WalkGrid = 1, StandGrid = 2;
    /// <summary>A crowd takes over a changed grid after six steps; until then it goes by the old one.</summary>
    public const int CrowdTakesOver = 6;
    private const float Height = 1.8f, Deep = 0.5f;
    /// <summary>Two boxes, one turned by an eighth, make a barrel an octagon as wide as it is round.</summary>
    private static readonly float[] Turns = [0, MathF.PI / 4];

    private readonly IEngineContext engine;
    private readonly SortedDictionary<int, Barrel> barrels = [];

    public Square(IEngineContext engine)
    {
        this.engine = engine;
        Session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        Vector3[] corners = [new(-HalfX, 0, -HalfZ), new(HalfX, 0, -HalfZ), new(HalfX, 0, HalfZ), new(-HalfX, 0, HalfZ)];
        engine.Spatial.ApplyCollisionResidency(new(Session, new StaticMeshAsset[] { new(1, default, 0, 4, 0, 2) }, corners, new Triangle[] { new(0, 2, 1), new(0, 3, 2) },
            new StaticMeshInstance[] { new(1, 1, new(Vector3.Zero, Quaternion.Identity, Vector3.One)) }, ReadOnlyMemory<ulong>.Empty, ReadOnlyMemory<ulong>.Empty));
        Lay(StandGrid, StandRadius);
        Lay(WalkGrid, WalkRadius);
    }

    public SpatialSession Session { get; }
    public IReadOnlyDictionary<int, Barrel> Barrels => barrels;
    /// <summary>Goes up whenever a barrel comes or goes.</summary>
    public int Changes { get; private set; }

    public void Put(int id, Barrel barrel)
    {
        barrels[id] = barrel;
        float half = barrel.Radius;
        Vector3 low = barrel.At - new Vector3(half, 0, half), high = barrel.At + new Vector3(half, barrel.Height, half);
        NavigationArea[] areas = [.. Turns.Select((turn, index) => NavigationArea.Solid(Area(id, index), low, high, turn))];
        foreach (ulong grid in (ulong[])[WalkGrid, StandGrid])
            engine.Spatial.SetNavigationAreas(new(Session, areas, ReadOnlyMemory<ulong>.Empty, grid));
        Changes++;
    }

    public void Take(int id)
    {
        if (!barrels.Remove(id)) return;
        ulong[] areas = [.. Turns.Select((_, index) => Area(id, index))];
        foreach (ulong grid in (ulong[])[WalkGrid, StandGrid])
            engine.Spatial.RemoveNavigationAreas(Session, areas, grid);
        Changes++;
    }

    public void Clear()
    {
        foreach (int id in barrels.Keys.ToArray()) Take(id);
    }

    public void Dispose() => Session.Dispose();

    private static ulong Area(int id, int box) => (ulong)(1 + id * Turns.Length + box);

    private void Lay(ulong grid, float radius)
    {
        CharacterControllerConfig walker = engine.Spatial.DefaultCharacterControllerConfig();
        engine.Spatial.ReplaceCollisionNavigation(new(Session, new(-HalfX, -Deep, -HalfZ), new(HalfX, Height + 1, HalfZ), engine.Spatial.DefaultCollisionNavigationConfig() with
        {
            GridId = grid, CellSize = Cell, DiagonalNeighbors = true,
            Character = walker with { Shape = walker.Shape with { StandingHeight = Height, Radius = radius } },
        }, false));
    }
}
