using System.Numerics;
using Rusty.Engine;

namespace CsharpImpacts;

/// <summary>The materials of the yard: the product's numbers for how they sound, and their voxel slots.</summary>
internal enum Stuff : uint
{
    Wood = 1, Stone, Brick, Metal, Glass, Bone, Earth, Crystal,
}

/// <summary>
/// The ground: a strip of each material side by side, and a stone house with a doorway, to stand in while something falls
/// outside. All of it is voxels, which say themselves what they sound as.
/// </summary>
internal sealed class Yard : IDisposable
{
    private const float Cell = 0.5f;
    /// <summary>Cells of a strip across, and of the ground each way from the middle along it.</summary>
    private const int StripWidth = 8, HalfLength = 28;
    private const int HouseFrom = 14, HouseTo = 26, HouseHalfWidth = 7, HouseHeight = 6, DoorHalfWidth = 1, DoorHeight = 5;
    private static readonly Color[] Colors =
    [
        new(0.42f, 0.27f, 0.14f, 1), new(0.42f, 0.42f, 0.43f, 1), new(0.5f, 0.2f, 0.13f, 1), new(0.32f, 0.36f, 0.42f, 1),
        new(0.45f, 0.65f, 0.62f, 1), new(0.75f, 0.71f, 0.6f, 1), new(0.2f, 0.15f, 0.09f, 1),
        new(0.5f, 0.35f, 0.7f, 1),
    ];
    public static readonly Stuff[] All = Enum.GetValues<Stuff>();

    private readonly IEngineContext engine;
    private readonly VoxelScenePresentation presentation;
    private readonly Material[] materials;

    public Yard(IEngineContext engine)
    {
        this.engine = engine;
        Session = engine.Spatial.CreateSession(new(Cell, 16, VoxelSurfaceMode.GreedyCubes));
        List<VoxelEdit> edits = [];
        void Set(int x, int y, int z, Stuff stuff) => edits.Add(new(0, VoxelEditKind.Set, new(x, y, z), (uint)stuff));
        int half = All.Length * StripWidth / 2;
        for (int x = -half; x < half; x++)
        for (int z = -HalfLength; z < HalfLength; z++)
            Set(x, -1, z, All[(x + half) / StripWidth]);
        for (int x = -HouseHalfWidth; x < HouseHalfWidth; x++)
        for (int z = HouseFrom; z < HouseTo; z++)
        for (int y = 0; y <= HouseHeight; y++)
        {
            bool shell = y == HouseHeight || x == -HouseHalfWidth || x == HouseHalfWidth - 1 || z == HouseFrom || z == HouseTo - 1;
            bool door = z == HouseFrom && y < DoorHeight && x >= -DoorHalfWidth && x < DoorHalfWidth;
            if (shell && !door) Set(x, y, z, Stuff.Stone);
        }
        engine.Voxel.ApplyEdits(new(Session, edits.ToArray()));
        materials = [.. Colors.Select(color => engine.Graphics.CreateMaterial(new MaterialRequest(color, default, 0.85f, new(1, 1, 1, 1), default, 0, false)))];
        presentation = engine.VoxelScenePresentation.ProjectScene(new(Session,
            All.Select((stuff, index) => new VoxelSceneMaterialBinding((uint)stuff, materials[index])).ToArray()));
    }

    public SpatialSession Session { get; }

    /// <summary>How far away the ground or the house is along a ray, if within <paramref name="reach"/>.</summary>
    public float? Along(Vector3 from, Vector3 direction, float reach)
    {
        SpatialHit hit = engine.Spatial.CastRay(new(Session, from, direction, reach, new(uint.MaxValue, uint.MaxValue),
            ReadOnlyMemory<SpatialEntityCollider>.Empty, ReadOnlyMemory<ulong>.Empty, ReadOnlyMemory<SpatialEntityCollider>.Empty));
        return hit.Present ? (float)hit.Distance : null;
    }

    /// <summary>The middle of a material's strip.</summary>
    public static float Middle(Stuff stuff) => (((uint)stuff - 1 + 0.5f) * StripWidth - All.Length * StripWidth / 2) * Cell;

    /// <summary>What the ground or the house is made of at a place.</summary>
    public Stuff At(Vector3 place) => place.Y < 0 ? Ground(place.X) : Stuff.Stone;

    /// <summary>What the ground is made of at a place.</summary>
    public static Stuff Ground(float x) => All[Math.Clamp((int)MathF.Floor(x / Cell / StripWidth + All.Length / 2f), 0, All.Length - 1)];

    public static Color Paint(Stuff stuff) => Colors[(uint)stuff - 1];

    public void Dispose()
    {
        presentation.Dispose();
        foreach (Material material in materials) material.Dispose();
        Session.Dispose();
    }
}
