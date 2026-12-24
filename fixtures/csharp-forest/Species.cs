using System.Buffers.Binary;
using System.Diagnostics;
using System.Numerics;
using System.Runtime.InteropServices;
using Rusty.Engine;

namespace CsharpForest;

/// <summary>The trees the woods are made of.</summary>
public enum TreeSet
{
    /// <summary>The four of <c>generate-trees.py</c>, 1,600 to 15,000 triangles each.</summary>
    Stylised,
    /// <summary>Film-quality ones of 2 to 4 million triangles (<c>fetch-trees.py</c>, <c>convert-trees.py</c>), not in the repository.</summary>
    Film,
}

/// <summary>
/// How a set's trees are lightened, as shares of their leaves and of their branches' triangles, and where each
/// way of drawing them starts, in pixels high in a 1080-line view. A set of very heavy trees has a mesh between
/// its own and the lighter one, <c>Close</c>, and one kind of cards for it: a layer has three levels at most.
/// A tree no more than <c>ShadowCardTexels</c> high in a shadow map casts as cards there. No tree farther than
/// <c>OwnMetres</c> draws as its own mesh, whatever the way of drawing: a forest of film trees would be hundreds of
/// billions of triangles.
/// </summary>
internal readonly record struct Lightness(float Leaves, float Branches, float ShadowLeaves, float ShadowBranches,
    float MiddlePixels, float CardPixels, float FarPixels, VegetationCards Card,
    float ShadowCardTexels = 48, float CloseLeaves = 1, float CloseBranches = 1, float ClosePixels = 0,
    float OwnMetres = float.PositiveInfinity);

/// <summary>
/// One of the woods' four species: its own mesh, and what the Engine makes of it: a lighter mesh for the
/// middle distance and an opaque one to cast its shadow.
/// </summary>
internal sealed class Species : IDisposable
{
    private const int VertexBytes = 36;
    private const float BarkRoughness = .95f, LeafRoughness = .75f, LeafCutoff = .5f;

    /// <summary>How a species looks: its mesh's file, its leaves, what it has under them, and how the wind and light take it.</summary>
    private sealed record Look(uint Key, string File, string Leaves, string[] Wood, bool NormalMapped, TextureWrap LeafWrap, float Bend, float Bow,
        float Flutter, Vector3 Transmission, float Cover);

    // The film firs' needles reach past their texture's edge, so they wrap; the shrub's place is taken by a sapling.
    private static readonly Dictionary<TreeSet, Look[]> Sets = new()
    {
        [TreeSet.Stylised] =
        [
            new(Land.Oak, "oak.mesh", "oak-leaves", ["oak-bark"], true, TextureWrap.Clamp, .024f, 15, .05f, new(.75f, .85f, .35f), .32f),
            new(Land.Pine, "pine.mesh", "pine-needles", ["pine-bark"], false, TextureWrap.Clamp, .036f, 20, .03f, new(.3f, .4f, .2f), .44f),
            new(Land.Birch, "birch.mesh", "birch-leaves", ["birch-bark"], false, TextureWrap.Clamp, .07f, 14, .07f, new(.95f, 1, .45f), .23f),
            new(Land.Shrub, "shrub.mesh", "shrub-leaves", ["oak-bark"], false, TextureWrap.Clamp, .03f, 0, .03f, new(.5f, .6f, .35f), .39f),
        ],
        [TreeSet.Film] =
        [
            new(Land.Oak, "film/jacaranda.film", "film/jacaranda-leaves", ["film/jacaranda-trunk", "film/jacaranda-bark"], true, TextureWrap.Repeat,
                .024f, 19, .03f, new(.75f, .85f, .35f), .4f),
            new(Land.Pine, "film/fir-tall.film", "film/fir-leaves", ["film/fir-tall-trunk", "film/fir-bark"], true, TextureWrap.Repeat,
                .036f, 19, .004f, new(.3f, .4f, .2f), .9f),
            new(Land.Birch, "film/fir.film", "film/fir-leaves", ["film/fir-trunk", "film/fir-bark"], true, TextureWrap.Repeat,
                .04f, 14, .004f, new(.3f, .4f, .2f), .9f),
            new(Land.Shrub, "film/sapling.film", "film/sapling-leaves", ["film/sapling-trunk", "film/sapling-bark"], true, TextureWrap.Repeat,
                .05f, 4.5f, .008f, new(.7f, .85f, .35f), .8f),
        ],
    };

    private static readonly Dictionary<TreeSet, Lightness> Shares = new()
    {
        [TreeSet.Stylised] = new(1, .2f, .25f, .2f, 420, 130, 40, VegetationCards.Standard),
        // Their own meshes alias: a twelfth of the leaves is as close to the truth from 480 pixels down, a quarter
        // nearly so from 900, and the sharper cards are closer from 200. Their shadows' cards look the same as the
        // meshes up to 128 texels, and let light through at 256.
        [TreeSet.Film] = new(.08f, .05f, .02f, .02f, 480, 200, 45, VegetationCards.Near, 128, .25f, .2f, 900, OwnMetres: 40),
    };

    private readonly IEngineContext engine;
    private readonly Look look;
    private readonly MeshResource own;
    /// <summary>What the lighter meshes are made from, and its shares of the tree's own.</summary>
    private readonly MeshResource closest;
    private readonly (float Leaves, float Branches) shares;
    private readonly List<IDisposable> held = [];

    internal uint Key { get; }
    internal string Name { get; }
    /// <summary>The farthest the mesh reaches from its foot: what its size on screen is measured by.</summary>
    internal float Reach { get; private set; }
    internal Appearance Own { get; }
    /// <summary>The mesh between its own and the lighter one; its own again where the set has none.</summary>
    internal Appearance Close { get; }
    internal Appearance Middle { get; private set; }
    internal Appearance Shadow { get; }
    internal Material ShadowPaint { get; }
    /// <summary>The slot of the leaves, the mesh's last.</summary>
    private uint Leaves { get; }
    /// <summary>Its own triangles, and how long each step of loading it took.</summary>
    internal string Cost { get; private set; } = "";

    private Species(IEngineContext engine, Look look, Lightness light)
    {
        (this.engine, this.look) = (engine, look);
        (Key, Name, Leaves) = (look.Key, Path.GetFileNameWithoutExtension(look.File), (uint)look.Wood.Length);
        Color white = new(1, 1, 1, 1);
        RenderResource Image(string file, TextureWrap wrap, TextureColorSpace space) =>
            Hold(engine.Graphics.OpenResource(new RenderResourceRequest($"{file}.png", TextureFilter.Linear, wrap) with { ColorSpace = space }).Handle);
        Material[] paints = new Material[look.Wood.Length + 1];
        for (int part = 0; part < look.Wood.Length; part++)
            paints[part] = Hold(engine.Graphics.CreateMaterial(
                new MaterialRequest(white, Image(look.Wood[part], TextureWrap.Repeat, TextureColorSpace.Srgb), BarkRoughness, white, Vector3.Zero, 0, false) with
                {
                    NormalMap = Image($"{look.Wood[part]}-normal", TextureWrap.Repeat, TextureColorSpace.Linear),
                    NormalScale = 1,
                    WindBend = look.Bend,
                    WindBow = look.Bow,
                }));
        MaterialRequest leafPaint = new MaterialRequest(white, Image(look.Leaves, look.LeafWrap, TextureColorSpace.Srgb), LeafRoughness, white,
            Vector3.Zero, 0, true, MaterialAlphaMode.Mask, LeafCutoff) with
        {
            WindBend = look.Bend,
            WindBow = look.Bow,
            WindFlutter = look.Flutter,
            Foliage = new(true, look.Transmission),
        };
        if (look.NormalMapped)
            leafPaint = leafPaint with { NormalMap = Image($"{look.Leaves}-normal", look.LeafWrap, TextureColorSpace.Linear), NormalScale = 1 };
        paints[^1] = Hold(engine.Graphics.CreateMaterial(leafPaint));
        ShadowPaint = Hold(engine.Graphics.CreateMaterial(new MaterialRequest(white, default, 1, white, Vector3.Zero, 0, true)
            with { WindBend = look.Bend, WindBow = look.Bow }));
        own = Timed("read", () => Hold(engine.Graphics.CreateMeshResource(Read(look.File, paints))));
        Own = Hold(engine.Graphics.CreateMeshAppearance(own));
        // The lighter ones are made from the closer one, which is several times as quick as from the tree itself.
        (Close, closest) = (Own, own);
        if (light.ClosePixels > 0)
        {
            closest = Timed("close", () => Lighter(own, light.CloseLeaves, light.CloseBranches));
            Close = Hold(engine.Graphics.CreateMeshAppearance(closest));
        }

        shares = (light.CloseLeaves, light.CloseBranches);
        Middle = Hold(engine.Graphics.CreateMeshAppearance(Timed("middle", () => Lighter(closest, light.Leaves / shares.Leaves, light.Branches / shares.Branches))));
        Shadow = Hold(engine.Graphics.CreateMeshAppearance(Timed("shadow", () => Hold(engine.Graphics.CreateFoliageMesh(
            FoliageMeshRequest.Shadow(closest, Leaves, look.Cover) with
            {
                Leaves = light.ShadowLeaves / shares.Leaves,
                Branches = light.ShadowBranches / shares.Branches,
            })))));
    }

    internal static Lightness Levels(TreeSet set) => Shares[set];

    internal static Species[] All(IEngineContext engine, TreeSet set = TreeSet.Stylised) => [.. Sets[set].Select(look => new Species(engine, look, Shares[set]))];

    /// <summary>Its wood alone, for a tree without leaves.</summary>
    internal Appearance Bare(IEngineContext engine, Material bark) =>
        engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(Read(look.File, [.. look.Wood.Select(_ => bark)])));

    /// <summary>Makes the middle mesh again, of these shares of the leaves and of the branches' triangles.</summary>
    internal void Lighten(float leaves, float branches) =>
        Middle = Hold(engine.Graphics.CreateMeshAppearance(Timed("middle",
            () => Lighter(closest, MathF.Min(1, leaves / shares.Leaves), MathF.Min(1, branches / shares.Branches)))));

    private MeshResource Lighter(MeshResource from, float leaves, float branches) =>
        Hold(engine.Graphics.CreateFoliageMesh(FoliageMeshRequest.Middle(from, Leaves) with { Leaves = leaves, Branches = branches }));

    private T Timed<T>(string step, Func<T> make)
    {
        long began = Stopwatch.GetTimestamp();
        T made = make();
        Cost += FormattableString.Invariant($" {step}={Stopwatch.GetElapsedTime(began).TotalMilliseconds:F0}ms");
        return made;
    }

    private T Hold<T>(T resource) where T : IDisposable
    {
        held.Add(resource);
        return resource;
    }

    /// <summary>
    /// A mesh file (<c>generate-trees.py</c>, <c>convert-trees.py</c>): its vertices' count, for a film one its parts',
    /// each part's count of indices, the vertices, then the parts' indices. The leaves are the last part, left out
    /// where there is no paint for them.
    /// </summary>
    private MeshResourceCreateRequest Read(string file, Material[] paints)
    {
        using ContentReference source = engine.Content.OpenReference(new(file));
        ulong length = engine.Content.ReadReferenceInfo(source).Span[0].ByteLength;
        ReadOnlySpan<byte> bytes = engine.Content.ReadBytes(new(source, 0, (uint)length)).Span;
        int count = (int)BinaryPrimitives.ReadUInt32LittleEndian(bytes);
        int partsAt = file.EndsWith(".film", StringComparison.Ordinal) ? 2 * sizeof(uint) : sizeof(uint);
        ReadOnlySpan<uint> parts = MemoryMarshal.Cast<byte, uint>(bytes.Slice(partsAt, (look.Wood.Length + 1) * sizeof(uint)));
        int header = partsAt + (parts.Length * sizeof(uint));
        Vector3[] positions = new Vector3[count], normals = new Vector3[count];
        Vector2[] uvs = new Vector2[count];
        Color[] colors = new Color[count];
        for (int i = 0; i < count; i++)
        {
            ReadOnlySpan<byte> row = bytes.Slice(header + (i * VertexBytes), VertexBytes);
            ReadOnlySpan<float> values = MemoryMarshal.Cast<byte, float>(row[..32]);
            positions[i] = new(values[..3]);
            normals[i] = new(values[3..6]);
            uvs[i] = new(values[6..8]);
            colors[i] = new(row[32] / 255f, row[33] / 255f, row[34] / 255f, row[35] / 255f);
            Reach = MathF.Max(Reach, positions[i].Length());
        }

        MeshGroup[] groups = new MeshGroup[paints.Length];
        MeshMaterialBinding[] bindings = new MeshMaterialBinding[paints.Length];
        uint start = 0;
        for (int part = 0; part < paints.Length; part++)
        {
            (groups[part], bindings[part]) = (new((uint)part, start, parts[part]), new((uint)part, paints[part]));
            start += parts[part];
        }

        uint[] indices = MemoryMarshal.Cast<byte, uint>(bytes[(header + (count * VertexBytes))..])[..(int)start].ToArray();
        if (paints.Length == parts.Length) Cost += FormattableString.Invariant($"triangles={indices.Length / 3} vertices={count}");
        return new(positions, normals, uvs, colors, indices, groups, bindings);
    }

    public void Dispose()
    {
        for (int index = held.Count - 1; index >= 0; index--) held[index].Dispose();
    }
}
