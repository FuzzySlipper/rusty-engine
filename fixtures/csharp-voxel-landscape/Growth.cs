using System.Numerics;
using Rusty.Engine;

namespace CsharpVoxelLandscape;

/// <summary>What grows: the Engine's grass scattered over the voxels near the eye, and the product's own firs, one fact each.</summary>
internal sealed class Growth : IDisposable
{
    private const ulong FirstTree = 1000;
    private const int TreesPerColumn = 3;
    private const double TreeShare = 0.62, WoodReach = 90;
    private const float GrassDensity = 2.4f, GrassRadius = 44, GrassSlope = 38, BladeHeight = 0.55f, BladeWide = 0.05f;
    private const uint MostGrass = 24_000;
    private static readonly (float Radius, float Height)[] Trunk = [(0.22f, -0.5f), (0.16f, 2.2f)];
    private static readonly (float Radius, float Height)[][] Boughs = [[(1.9f, 1.3f), (0, 4.2f)], [(1.5f, 2.9f), (0, 5.6f)], [(1, 4.5f), (0, 7)]];

    private readonly IGraphicsService graphics;
    private readonly Material grass, bark, needles;
    private readonly MeshResource blades, fir;
    private readonly Appearance clump, tree;
    private readonly Dictionary<(long X, long Z), (int Chunks, (ulong Id, Vector3 At, float Turn, float Size)[] Trees)> trees = [];
    private ulong next = FirstTree;

    public Growth(IGraphicsService graphics)
    {
        this.graphics = graphics;
        grass = Plain(new(0.36f, 0.5f, 0.17f, 1));
        bark = Plain(new(0.3f, 0.22f, 0.16f, 1));
        needles = Plain(new(0.12f, 0.24f, 0.13f, 1));
        blades = graphics.CreateMeshResource(Clump());
        fir = graphics.CreateMeshResource(Fir());
        clump = graphics.CreateMeshAppearance(blades);
        tree = graphics.CreateMeshAppearance(fir);
    }

    public int Trees => trees.Values.Sum(column => column.Trees.Length);

    public void Grow(IVoxelScenePresentationService scenes, VoxelScenePresentation scene) => scenes.SetScatter(
        new VoxelSceneScatterRequest(scene, 0, clump, grass, new[] { (uint)Ground.Grass }, GrassDensity, GrassRadius) with
        {
            ScaleMin = 0.7f, ScaleMax = 1.3f, TintLow = new(0.75f, 0.8f, 0.6f), TintHigh = new(1.15f, 1.1f, 0.9f),
            SlopeLimitDegrees = GrassSlope, Align = 0.4f, MaximumInstances = MostGrass,
        });

    /// <summary>Plants a column with the first of its chunks and fells it with the last; all of them are told again once the origin moved.</summary>
    public void Follow(IReadOnlyList<VoxelChunkIdentity> came, IReadOnlyList<VoxelChunkIdentity> went, Func<Vector3, Vector3> local, bool moved)
    {
        List<AppearanceFact> facts = [];
        List<ulong> gone = [];
        foreach (VoxelChunkIdentity chunk in came)
        {
            bool stands = trees.TryGetValue((chunk.X, chunk.Z), out var column);
            if (!stands) column.Trees = Plant(chunk.X, chunk.Z);
            trees[(chunk.X, chunk.Z)] = (column.Chunks + 1, column.Trees);
            if (!stands && !moved) facts.AddRange(column.Trees.Select(Fact));
        }
        foreach (VoxelChunkIdentity chunk in went)
        {
            var column = trees[(chunk.X, chunk.Z)];
            if (column.Chunks > 1) trees[(chunk.X, chunk.Z)] = (column.Chunks - 1, column.Trees);
            else if (trees.Remove((chunk.X, chunk.Z))) gone.AddRange(column.Trees.Select(one => one.Id));
        }
        if (moved) facts.AddRange(trees.Values.SelectMany(column => column.Trees).Select(Fact));
        if (facts.Count + gone.Count > 0) graphics.PublishChanges(new(facts.ToArray(), gone.ToArray(), ReadOnlyMemory<MeshJointAttachment>.Empty));

        AppearanceFact Fact((ulong Id, Vector3 At, float Turn, float Size) one) => new(one.Id, false, 0,
            new Transform(local(one.At), Quaternion.CreateFromAxisAngle(Vector3.UnitY, one.Turn), new(one.Size)), tree, true, RenderLayer.Scene);
    }

    public void Dispose()
    {
        graphics.PublishSnapshot([]);
        clump.Dispose();
        tree.Dispose();
        blades.Dispose();
        fir.Dispose();
        grass.Dispose();
        bark.Dispose();
        needles.Dispose();
    }

    private (ulong, Vector3, float, float)[] Plant(long columnX, long columnZ)
    {
        List<(ulong, Vector3, float, float)> planted = [];
        for (int index = 0; index < TreesPerColumn; index++)
        {
            double Draw(int what) => Noise.Share(columnX * 31 + index * 7 + what, columnZ * 17 + what * 101);
            double x = (columnX + Draw(1)) * Land.ChunkSize, z = (columnZ + Draw(2)) * Land.ChunkSize;
            if (Draw(3) * 0.8 > TreeShare + Noise.At(x / WoodReach, z / WoodReach) - 0.35 || !Land.Fertile(x, z)) continue;
            planted.Add((next++, new((float)x, (float)Land.Height(x, z) - 0.2f, (float)z), (float)Draw(4) * MathF.Tau, 0.8f + (float)Draw(5) * 0.9f));
        }
        return [.. planted];
    }

    private Material Plain(Color colour) => graphics.CreateMaterial(new MaterialRequest(colour, default(RenderResourceReference), 0.95f,
        new Color(1, 1, 1, 1), Vector3.Zero, 0, false) with { FlatShading = true });

    private MeshResourceCreateRequest Clump()
    {
        List<Vector3> positions = [], normals = [];
        List<uint> indices = [];
        for (int blade = 0; blade < 7; blade++)
        {
            float turn = blade * 2.4f, away = 0.05f + 0.035f * blade;
            Vector3 out_ = new(MathF.Cos(turn), 0, MathF.Sin(turn)), across = new Vector3(-out_.Z, 0, out_.X) * BladeWide;
            Vector3 root = out_ * away, tip = root + out_ * 0.16f + Vector3.UnitY * BladeHeight * (0.7f + 0.05f * blade);
            uint first = (uint)positions.Count;
            // Both sides, lit as the ground they stand on.
            positions.AddRange([root - across, root + across, tip]);
            normals.AddRange([Vector3.UnitY, Vector3.UnitY, Vector3.UnitY]);
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 1]);
        }
        return Mesh(positions, normals, indices, [new(0, 0, (uint)indices.Count)], [new(0, grass)]);
    }

    private MeshResourceCreateRequest Fir()
    {
        List<Vector3> positions = [], normals = [];
        List<uint> indices = [];
        Turned(Trunk, 5);
        uint trunk = (uint)indices.Count;
        foreach ((float, float)[] bough in Boughs) Turned(bough, 8);
        return Mesh(positions, normals, indices, [new(0, 0, trunk), new(1, trunk, (uint)indices.Count - trunk)], [new(0, bark), new(1, needles)]);

        void Turned((float Radius, float Height)[] rings, int sides)
        {
            for (int side = 0; side < sides; side++)
            {
                Vector3 On(int ring, int corner) => new(rings[ring].Radius * MathF.Cos(MathF.Tau * corner / sides), rings[ring].Height, rings[ring].Radius * MathF.Sin(MathF.Tau * corner / sides));
                Vector3 a = On(0, side), b = On(0, side + 1), c = On(1, side + 1), d = On(1, side);
                Vector3 normal = Vector3.Normalize(Vector3.Cross(d - a, b - a));
                uint first = (uint)positions.Count;
                positions.AddRange([a, b, c, d]);
                normals.AddRange([normal, normal, normal, normal]);
                indices.AddRange([first, first + 2, first + 1, first, first + 3, first + 2]);
                // The cone's underside, seen from below.
                if (rings[1].Radius == 0)
                {
                    positions.AddRange([a, b, new(0, a.Y + 0.3f, 0)]);
                    normals.AddRange([-Vector3.UnitY, -Vector3.UnitY, -Vector3.UnitY]);
                    indices.AddRange([first + 4, first + 5, first + 6]);
                }
            }
        }
    }

    private static MeshResourceCreateRequest Mesh(List<Vector3> positions, List<Vector3> normals, List<uint> indices, MeshGroup[] groups, MeshMaterialBinding[] materials) =>
        new(positions.ToArray(), normals.ToArray(), new Vector2[positions.Count], ReadOnlyMemory<Color>.Empty, indices.ToArray(), groups, materials);
}
