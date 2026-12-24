using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeLook;

/// <summary>
/// The trees round the clearing: a few kinds, each a mesh of its cubes, that stand many times. Those the
/// clearing's baked light reaches stand one by one, for the bake sees no planted ones; the rest are planted. One
/// that is shot at goes from there and stands on as a body of the same cubes.
/// </summary>
internal sealed class Grove : IDisposable
{
    /// <summary>A cube of a tree is as large as one of the nearest ground beyond the clearing.</summary>
    public const float Cube = 1f / 8;
    private const int Kinds = 24, Buried = 6, HeldHigh = 4;
    private const float Tile = 64, Reach = 640, Band = 6;
    /// <summary>How far round the clearing's middle, in metres along x and z, trees stand one by one.</summary>
    private const float Middle = 24, Alone = 48;
    private const ulong FirstTree = 1000;
    /// <summary>The ground a felled tree falls on: how wide a cube of it is, how many of them it is across and how many thick.</summary>
    private const float Clod = 1f / 4;
    private const int Floor = 112, Thick = 4;
    /// <summary>From how far, in metres, 2, 4 and 8 cubes a side stand as one.</summary>
    private static readonly (uint Step, float From)[] Coarser = [(2, 34), (4, 72), (8, 170)];

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Kind[] kinds = new Kind[Kinds];
    private readonly Appearance[] looks = new Appearance[Kinds];
    private readonly List<Tree> standing = [];
    private readonly VegetationField field;
    private readonly Dictionary<(long, long), List<VegetationRecord>> records = [];
    /// <summary>Trees stand at heights of their own, so the ground the Engine samples may as well be level.</summary>
    private readonly float[] level = new float[4 * 4];

    /// <param name="spots">Where trees stand, on the ground, in metres.</param>
    public Grove(IEngineContext engine, Paints paints, Sway sway, IEnumerable<Vector3> spots)
    {
        this.engine = engine;
        long started = Stopwatch.GetTimestamp();
        Parallel.For(0, Kinds, index => kinds[index] = Kind.Grow((uint)index));
        GrowMilliseconds = Stopwatch.GetElapsedTime(started).TotalMilliseconds;

        started = Stopwatch.GetTimestamp();
        field = Keep(engine.Vegetation.Create(new(default, Tile, 1, VegetationFocus.At(24, 0, 24))));
        VoxelSceneMaterialBinding[] painted = paints.Swaying(sway, owned);
        for (int index = 0; index < Kinds; index++) Offer((uint)index, painted);
        MeshMilliseconds = Stopwatch.GetElapsedTime(started).TotalMilliseconds;

        foreach (Vector3 spot in spots)
        {
            // On the cubes' own grid and in quarter turns, so that a tree's cubes line up with the ground's.
            Vector3 at = new(MathF.Floor(spot.X / Cube) * Cube, MathF.Floor(spot.Y / Cube) * Cube, MathF.Floor(spot.Z / Cube) * Cube);
            uint chance = Chance.Mix((int)(spot.X * 8), 0, (int)(spot.Z * 8), 401);
            bool alone = MathF.Max(MathF.Abs(at.X - Middle), MathF.Abs(at.Z - Middle)) < Alone;
            Tree tree = new(FirstTree + (ulong)standing.Count, (int)(chance % Kinds), at, (int)(chance >> 8) % 4, alone);
            standing.Add(tree);
            if (alone) continue;
            (long X, long Z) tile = ((long)MathF.Floor(at.X / Tile), (long)MathF.Floor(at.Z / Tile));
            if (!records.TryGetValue(tile, out List<VegetationRecord>? list)) records[tile] = list = [];
            list.Add(new((uint)tree.Kind, new(at.X - tile.X * Tile, at.Y, at.Z - tile.Z * Tile), tree.Turned, 1));
        }
        Show();
    }

    /// <summary>Hands over the tiles the Engine asks for, which it does from the update after the field is made.</summary>
    public void Step()
    {
        if (engine.Vegetation.Read(field).PendingTiles == 0) return;
        foreach (VegetationTileRequest request in engine.Vegetation.ReadRequests(new(field, 1024)).ToArray())
            engine.Vegetation.CommitTile(new(field, request.X, request.Z, request.Revision, level, default, default,
                records.TryGetValue((request.X, request.Z), out List<VegetationRecord>? list) ? list.ToArray() : default));
    }

    public double GrowMilliseconds { get; }
    public double MeshMilliseconds { get; }

    public string Describe() => FormattableString.Invariant(
        $"{standing.Count} trees of {Kinds} kinds, {standing.Count(tree => tree.Alone)} by themselves, grown in {GrowMilliseconds:0} ms, made meshes in {MeshMilliseconds:0} ms; {engine.Vegetation.Read(field)}");

    /// <summary>The nearest tree a ray strikes, and how far off it does.</summary>
    public (int Tree, float Distance)? Struck(Vector3 from, Vector3 way, float reach)
    {
        (int, float)? nearest = null;
        for (int index = 0; index < standing.Count; index++)
            if (kinds[standing[index].Kind].Struck(standing[index].Into(from) / Cube, standing[index].Along(way), reach / Cube) is { } cubes)
                (nearest, reach) = ((index, cubes * Cube), cubes * Cube);
        return nearest;
    }

    /// <summary>Takes a tree out of the planting and gives a body of the same cubes in its place, held at its foot.</summary>
    /// <param name="ground">What it may fall on: the woods' ground is only drawn, so there is a body of it, which nobody sees.</param>
    public VoxelBody Fell(int index, out VoxelBody ground)
    {
        Tree tree = standing[index];
        ground = GroundUnder(tree.At);
        Kind kind = kinds[tree.Kind];
        standing.RemoveAt(index);
        if (tree.Alone) Show();
        else engine.Vegetation.RemoveCopies(new(field, (uint)tree.Kind, tree.At.X, tree.At.Z, Cube));
        VoxelBodyRegion held = new(new(0, 0, 0), kind.Size with { Y = HeldHigh });
        return engine.VoxelBodies.Create(new VoxelBodyCreateRequest(kind.Size, Cube, default, kind.Slots, new[] { held }) with
        {
            Transform = new(tree.At - Vector3.Transform(kind.Middle * Cube, tree.Turn), tree.Turn, Vector3.One),
        });
    }

    private VoxelBody GroundUnder(Vector3 at)
    {
        (int x0, int z0) = ((int)(at.X / Clod) - Floor / 2, (int)(at.Z / Clod) - Floor / 2);
        int[] tops = new int[Floor * Floor];
        for (int z = 0; z < Floor; z++)
        for (int x = 0; x < Floor; x++)
            tops[x + Floor * z] = (int)MathF.Floor(Cottage.Rise((x0 + x + 0.5f) * Clod, (z0 + z + 0.5f) * Clod) / Clod);
        int low = tops.Min() - Thick, tall = tops.Max() - low;
        uint[] slots = new uint[Floor * tall * Floor];
        for (int z = 0; z < Floor; z++)
        for (int x = 0; x < Floor; x++)
            // The clearing has solid ground of its own.
            if (!Cottage.Clearing((x0 + x) * Clod, (z0 + z) * Clod))
                for (int y = 0; y < tops[x + Floor * z] - low; y++) slots[x + Floor * (y + tall * z)] = (uint)Stuff.Earth;
        VoxelBodyCell size = new(Floor, (uint)tall, Floor);
        return engine.VoxelBodies.Create(new VoxelBodyCreateRequest(size, Clod, default, slots, new VoxelBodyRegion[] { new(new(0, 0, 0), size) }) with
        {
            Transform = new(new Vector3(x0, low, z0) * Clod, Quaternion.Identity, Vector3.One),
        });
    }

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
    }

    private void Show() => engine.Graphics.PublishSnapshot(standing.Where(tree => tree.Alone).Select(tree => new AppearanceFact(
        tree.Id, false, 0, new(tree.At, tree.Turn, Vector3.One), looks[tree.Kind], true, RenderLayer.Scene)).ToArray());

    private void Offer(uint index, VoxelSceneMaterialBinding[] painted)
    {
        Kind kind = kinds[index];
        CubeMeshRequest near = new CubeMeshRequest(kind.Size, Cube, kind.Foot, kind.Slots, painted) with { CornerOcclusion = CubeWorld.CornerShade };
        Appearance Look(uint step) => Keep(engine.Graphics.CreateMeshAppearance(Keep(engine.Graphics.CreateCubeMesh(near with { Step = step }))));
        engine.Vegetation.SetLayer(new VegetationLayerRequest(field, index, looks[index] = Look(1), default(OptionalMaterial), 0, Reach) with { Fade = 1, CastsShadows = true });
        engine.Vegetation.SetLayerDetail(new(field, index, Coarser.Select(level => VegetationLod.Mesh(Look(level.Step), level.From)).ToArray(), Band));
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }

    /// <summary>One tree: its kind, where its foot is, how many quarter turns it has made, and whether it stands by itself or is planted.</summary>
    private readonly record struct Tree(ulong Id, int Kind, Vector3 At, int Quarters, bool Alone)
    {
        public float Turned => Quarters * MathF.PI / 2;
        public Quaternion Turn => Quaternion.CreateFromAxisAngle(Vector3.UnitY, Turned);
        public Vector3 Into(Vector3 place) => Along(place - At);
        public Vector3 Along(Vector3 way) => Vector3.Transform(way, Quaternion.Conjugate(Turn));
    }

    /// <summary>One kind of tree: a box of cubes, x fastest, then y, then z, and which of them stands on the ground in its trunk.</summary>
    private sealed record Kind(VoxelBodyCell Size, VoxelBodyCell Foot, byte[] Cells)
    {
        /// <summary>The cubes as the Engine takes them.</summary>
        public uint[] Slots => Array.ConvertAll(Cells, cell => (uint)cell);
        public Vector3 Middle => new(Foot.X, Foot.Y, Foot.Z);

        public static Kind Grow(uint seed)
        {
            Cubes cubes = new();
            float high = (7.4f + 4.2f * seed / (Kinds - 1)) / Cube;
            Growth.Tree(cubes, 0, 0, 0, high, high * 0.47f, Growth.Wood.Oak, 1 + seed * 1009);
            (int x0, int x1, int y1, int z0, int z1) = (0, 0, 0, 0, 0);
            foreach (((int X, int Y, int Z) at, ushort[] chunk) in cubes.Chunks)
                for (int cube = 0; cube < Cubes.Volume; cube++)
                {
                    if (chunk[cube] == 0) continue;
                    (int x, int y, int z) = (at.X * Cubes.Edge + cube % Cubes.Edge, at.Y * Cubes.Edge + cube / Cubes.Edge % Cubes.Edge, at.Z * Cubes.Edge + cube / Cubes.Edge / Cubes.Edge);
                    (x0, x1, y1, z0, z1) = (Math.Min(x0, x), Math.Max(x1, x), Math.Max(y1, y), Math.Min(z0, z), Math.Max(z1, z));
                }
            (int wide, int tall, int deep) = (x1 - x0 + 1, y1 + Buried + 1, z1 - z0 + 1);
            byte[] cells = new byte[wide * tall * deep];
            for (int z = 0; z < deep; z++)
            for (int y = 0; y < tall; y++)
            for (int x = 0; x < wide; x++)
                cells[x + wide * (y + tall * z)] = (byte)cubes[x + x0, y - Buried, z + z0];
            return new(new((uint)wide, (uint)tall, (uint)deep), new((uint)-x0, Buried, (uint)-z0), cells);
        }

        /// <summary>How many cubes along <paramref name="way"/> from a place measured from the foot the first cube of the tree lies, if within <paramref name="reach"/>.</summary>
        public float? Struck(Vector3 from, Vector3 way, float reach)
        {
            from += Middle;
            Vector3 size = new(Size.X, Size.Y, Size.Z), back = Vector3.One / way, a = -from * back, b = (size - from) * back;
            Vector3 low = Vector3.Min(a, b), high = Vector3.Max(a, b);
            float at = Math.Max(0, Math.Max(low.X, Math.Max(low.Y, low.Z))), until = Math.Min(reach, Math.Min(high.X, Math.Min(high.Y, high.Z)));
            const float stride = 0.25f;
            for (; at < until; at += stride)
            {
                Vector3 place = from + way * at;
                (int x, int y, int z) = ((int)place.X, (int)place.Y, (int)place.Z);
                if (x >= 0 && y >= 0 && z >= 0 && x < Size.X && y < Size.Y && z < Size.Z && Cells[x + Size.X * (y + Size.Y * z)] != 0) return at;
            }
            return null;
        }
    }
}
