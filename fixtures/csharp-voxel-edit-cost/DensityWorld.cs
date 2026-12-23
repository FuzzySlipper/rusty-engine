using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpVoxelEditCost;

/// <summary>What one batch of density edits took, by the product's stopwatch and the Engine's readouts.</summary>
internal readonly record struct DensitySample(double ApplyMs, double RefreshMs, VoxelDensityReceipt Receipt, VoxelScenePresentationReadout Readout)
{
    public double WallMs => ApplyMs + RefreshMs;
}

/// <summary>
/// Rooms a shooter fights in: 12.5 cm voxels in chunks of 32³, dual contoured with Sharp
/// vertices and creases, triplanar textures and vertex occlusion. A shot subtracts a sphere
/// and paints one voxel farther out in one transaction, then refreshes the presentation once.
/// Its rooms and shots are those of the Engine's <c>density_edit_cost</c> example.
/// </summary>
internal sealed class DensityWorld : IDisposable
{
    public const float VoxelSize = .125f;
    private const int ChunkSize = 32, ChunkVolume = ChunkSize * ChunkSize * ChunkSize;
    private const float VertexOcclusion = .42f;
    private const uint FloorSlot = 1, PanelSlot = 2, RibSlot = 3, ConcreteSlot = 4, ScorchSlot = 5;
    private const float CreaseDegrees = 35, ScorchCreaseDegrees = 50, ScorchRoughness = .08f;
    // One room in voxels, and how many stand along x and z.
    private const int RoomWidth = 48, RoomHeight = 28, RoomDepth = 64, RoomsAcross = 3, RoomsDeep = 2;
    private const int FloorTop = 2, CeilingBottom = 26, WallInner = 4, WallOuter = 44, RibSpacing = 16, RibWidth = 3;
    // The surface reads half a voxel either side of a solid voxel's face.
    private const float HalfVoxel = .5f;
    /// <summary>The wall between the first two rooms, on the second one's side, well inside a chunk; in voxels.</summary>
    public static readonly Vector3 Wall = new(52, 14, 80);
    /// <summary>Where a corner of four chunks meets the barricade, and where it meets the floor.</summary>
    public static readonly Vector3 ChunkCorner = new(64, 12, 80), FloorSeam = new(64, 2, 64);

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation presentation;

    public DensityWorld(IEngineContext engine, DensityMaterials materials)
    {
        this.engine = engine;
        session = engine.Spatial.CreateSession(new(VoxelSize, ChunkSize, VoxelSurfaceMode.DualContouring));
        engine.Voxel.ConfigureMaterialSurfaces(new(session, VoxelSurfaceMode.DualContouring, new[]
        {
            Surface(FloorSlot), Surface(PanelSlot), Surface(RibSlot), Surface(ConcreteSlot),
            Surface(ScorchSlot, ScorchCreaseDegrees, ScorchRoughness),
        }));
        engine.Voxel.ConfigureVertexOcclusion(new(session, VertexOcclusion));
        Admit();
        presentation = engine.VoxelScenePresentation.ProjectScene(new(session, new VoxelSceneMaterialBinding[]
        {
            new(FloorSlot, materials.Floor), new(PanelSlot, materials.Panel), new(RibSlot, materials.Rib),
            new(ConcreteSlot, materials.Concrete), new(ScorchSlot, materials.Scorch),
        }));
    }

    private static VoxelMaterialSurface Surface(uint slot, float crease = CreaseDegrees, float roughness = 0) =>
        new(slot, VoxelSurfaceMode.DualContouring, new SurfaceCharacter(VertexPlacement.Sharp, crease, roughness));

    /// <summary>A shot: a crater <paramref name="radius"/> voxels wide about a point in voxels, scorched one voxel farther out.</summary>
    public static VoxelDensityEdit[] Shot(Vector3 center, float radius) =>
    [
        Sphere(center, radius, VoxelDensityOperation.Subtract, ScorchSlot),
        Sphere(center, radius + 1, VoxelDensityOperation.Paint, ScorchSlot),
    ];

    public static VoxelDensityEdit Fill(Vector3 center, float radius) => Sphere(center, radius, VoxelDensityOperation.Add, PanelSlot);

    /// <summary>Paint alone, between the wall's own material and scorch.</summary>
    public static VoxelDensityEdit Paint(Vector3 center, float radius, bool scorch) =>
        Sphere(center, radius, VoxelDensityOperation.Paint, scorch ? ScorchSlot : PanelSlot);

    private static VoxelDensityEdit Sphere(Vector3 center, float radius, VoxelDensityOperation operation, uint slot) =>
        VoxelDensityEdit.Sphere(center * VoxelSize, radius * VoxelSize, operation, slot);

    public DensitySample Apply(params VoxelDensityEdit[] edits)
    {
        VoxelDensityTransaction transaction = new(session, edits);
        long started = Stopwatch.GetTimestamp();
        VoxelDensityReceipt receipt = engine.Voxel.ApplyDensityEdits(transaction);
        double applyMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        started = Stopwatch.GetTimestamp();
        VoxelScenePresentationReadout readout = engine.VoxelScenePresentation.RefreshScene(presentation);
        return new(applyMs, Stopwatch.GetElapsedTime(started).TotalMilliseconds, receipt, readout);
    }

    /// <summary>A room's material at a voxel: floor, ceiling, ribbed side walls, two pillars and a low barricade.</summary>
    private static uint Material(long x, long y, long z)
    {
        if (x < 0 || y < 0 || z < 0 || x >= RoomWidth * RoomsAcross || y >= RoomHeight || z >= RoomDepth * RoomsDeep) return 0;
        long roomX = x % RoomWidth, roomZ = z % RoomDepth;
        if (y < FloorTop) return FloorSlot;
        if (y >= CeilingBottom) return ConcreteSlot;
        if (roomX is < WallInner or >= WallOuter) return roomZ % RibSpacing < RibWidth ? RibSlot : PanelSlot;
        bool pillar = roomX is >= 6 and < 16 && roomZ is >= 24 and < 34 || roomX is >= 33 and < 43 && roomZ is >= 34 and < 44;
        if (pillar) return ConcreteSlot;
        bool barricade = roomX is >= 16 and < 34 && y < 12 && roomZ is >= 16 and < 22;
        return barricade ? RibSlot : 0;
    }

    private void Admit()
    {
        int across = ChunksOver(RoomWidth * RoomsAcross), high = ChunksOver(RoomHeight), deep = ChunksOver(RoomDepth * RoomsDeep);
        List<VoxelResidencyOperation> operations = [];
        uint[] slots = new uint[across * high * deep * ChunkVolume];
        float[] densities = new float[slots.Length];
        int next = 0;
        for (long cz = 0; cz < deep; cz++)
        for (long cy = 0; cy < high; cy++)
        for (long cx = 0; cx < across; cx++)
        {
            uint offset = (uint)next;
            // X-fastest, then Y, then Z: the Engine's dense payload order.
            for (long z = 0; z < ChunkSize; z++)
            for (long y = 0; y < ChunkSize; y++)
            for (long x = 0; x < ChunkSize; x++)
            {
                uint slot = Material(cx * ChunkSize + x, cy * ChunkSize + y, cz * ChunkSize + z);
                slots[next] = slot;
                densities[next++] = slot == 0 ? HalfVoxel : -HalfVoxel;
            }
            operations.Add(new(VoxelResidencyOperationKind.Admit, new(cx, cy, cz), offset, ChunkVolume, offset, ChunkVolume));
        }
        engine.Voxel.ApplyResidency(new(ReadOnlyMemory<uint>.Empty, session, operations.ToArray(), slots, densities));

        static int ChunksOver(int voxels) => (voxels + ChunkSize - 1) / ChunkSize;
    }

    public void Dispose()
    {
        presentation.Dispose();
        session.Dispose();
    }
}

/// <summary>The rooms' materials: one brick texture projected from three planes, tinted.</summary>
internal sealed class DensityMaterials : IDisposable
{
    private const string BrickTexture = "textures/bricks.png";
    private const float TriplanarSharpness = 4, RepeatsPerVoxel = .125f, Roughness = .85f;
    private readonly RenderResource bricks;

    public DensityMaterials(IEngineContext engine)
    {
        bricks = engine.Graphics.OpenResource(new(BrickTexture, TextureFilter.Linear, TextureWrap.Repeat)).Handle;
        Floor = Create(new(.55f, .57f, .60f, 1));
        Panel = Create(new(.75f, .60f, .46f, 1));
        Rib = Create(new(.42f, .48f, .56f, 1));
        Concrete = Create(new(.78f, .76f, .71f, 1));
        Scorch = Create(new(.12f, .10f, .09f, 1));

        Material Create(Color tint) => engine.Graphics.CreateMaterial(
            new MaterialRequest(new(1, 1, 1, 1), bricks, Roughness, tint, Vector3.Zero, 0, false) with
            {
                TriplanarSharpness = TriplanarSharpness,
                TextureScale = new(RepeatsPerVoxel, RepeatsPerVoxel),
            });
    }

    public Material Floor { get; }
    public Material Panel { get; }
    public Material Rib { get; }
    public Material Concrete { get; }
    public Material Scorch { get; }

    public void Dispose()
    {
        foreach (Material material in new[] { Floor, Panel, Rib, Concrete, Scorch }) material.Dispose();
        bricks.Dispose();
    }
}
