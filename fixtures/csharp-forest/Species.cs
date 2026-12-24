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
/// Where each way of drawing a set's trees starts, in pixels high in a 1080-line view. A set of very heavy trees has
/// a mesh between its own and the lighter one, <c>Close</c>, and one kind of cards for it: a layer has three levels
/// at most. A tree no more than <c>ShadowCardTexels</c> high in a shadow map casts as cards there. No tree farther
/// than <c>OwnMetres</c> draws as its own mesh, whatever the way of drawing: a forest of film trees would be hundreds
/// of billions of triangles.
/// </summary>
internal readonly record struct Lightness(float MiddlePixels, float CardPixels, float FarPixels, VegetationCards Card,
    float ShadowCardTexels = 48, float ClosePixels = 0, float OwnMetres = float.PositiveInfinity);

/// <summary>
/// One of the woods' four species: its own mesh, and what is made of it: a lighter mesh for the middle distance and
/// an opaque one to cast its shadow. The Engine makes the stylised trees' beside the game, on a worker; the film
/// trees' come as files.
/// </summary>
internal sealed class Species : IDisposable
{
    private const int VertexBytes = 36;
    private const string StaticMeshExtension = ".rstatmsh";
    private const float BarkRoughness = .95f, LeafRoughness = .75f, LeafCutoff = .5f;

    /// <summary>
    /// How a species looks: its mesh's file, its leaves, what it has under them, and how the wind and light take it.
    /// A static mesh's lighter ones lie beside it, made with it (<c>convert-trees.py</c>), and nothing here reads its
    /// vertices, so its <c>Reach</c> is written down.
    /// </summary>
    private sealed record Look(uint Key, string File, string Leaves, string[] Wood, bool NormalMapped, TextureWrap LeafWrap, float Bend, float Bow,
        float Flutter, Vector3 Transmission, float Cover, float Reach = 0);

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
            new(Land.Oak, "film/jacaranda.rstatmsh", "film/jacaranda-leaves", ["film/jacaranda-trunk", "film/jacaranda-bark"], true, TextureWrap.Repeat,
                .024f, 19, .03f, new(.75f, .85f, .35f), .4f, 20.04f),
            new(Land.Pine, "film/fir-tall.rstatmsh", "film/fir-leaves", ["film/fir-tall-trunk", "film/fir-bark"], true, TextureWrap.Repeat,
                .036f, 19, .004f, new(.3f, .4f, .2f), .9f, 18.87f),
            new(Land.Birch, "film/fir.rstatmsh", "film/fir-leaves", ["film/fir-trunk", "film/fir-bark"], true, TextureWrap.Repeat,
                .04f, 14, .004f, new(.3f, .4f, .2f), .9f, 14),
            new(Land.Shrub, "film/sapling.rstatmsh", "film/sapling-leaves", ["film/sapling-trunk", "film/sapling-bark"], true, TextureWrap.Repeat,
                .05f, 4.5f, .008f, new(.7f, .85f, .35f), .8f, 4.89f),
        ],
    };

    private static readonly Dictionary<TreeSet, Lightness> Starts = new()
    {
        [TreeSet.Stylised] = new(420, 130, 40, VegetationCards.Standard),
        // The sharper cards are closer to the truth from 200 pixels down (convert-trees.py has the meshes). Their
        // shadows' cards look the same as the meshes up to 128 texels, and let light through at 256.
        [TreeSet.Film] = new(480, 200, 45, VegetationCards.Near, 128, 900, OwnMetres: 40),
    };

    private readonly IEngineContext engine;
    private readonly Look look;
    /// <summary>What its lighter mesh is made from; none of a tree that comes with its own.</summary>
    private readonly MeshResource? own;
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
    /// <summary>How long each step of loading it took the call.</summary>
    internal string Cost { get; private set; } = "";

    private Species(IEngineContext engine, Look look)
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
        if (look.File.EndsWith(StaticMeshExtension, StringComparison.Ordinal))
        {
            // Read, uploaded and drawn once they are ready, off the update: hundreds of megabytes.
            Reach = look.Reach;
            Own = Open("own", "", paints);
            Close = Open("close", "-close", paints);
            Middle = Open("middle", "-middle", paints);
            Shadow = Open("shadow", "-shadow", paints);
            return;
        }

        own = Timed("read", () => Hold(engine.Graphics.CreateMeshResource(Read(look.File, paints))));
        Own = Close = Hold(engine.Graphics.CreateMeshAppearance(own));
        Middle = Lighter(FoliageMeshRequest.Middle(own, Leaves));
        Shadow = Lighter(FoliageMeshRequest.Shadow(own, Leaves, look.Cover));
    }

    /// <summary>One of a tree's static meshes, its slots painted in their order.</summary>
    private Appearance Open(string step, string way, Material[] paints) => Timed(step, () =>
    {
        using ContentReference file = engine.Content.OpenReference(new(look.File.Replace(StaticMeshExtension, way + StaticMeshExtension, StringComparison.Ordinal)));
        Appearance mesh = Hold(engine.Graphics.CreateStaticMeshFromContentReference(new(file, new(1, 1, 1, 1)) { Deferred = true }));
        engine.Graphics.UpdateStaticMeshMaterials(new(mesh, paints.Select((paint, slot) => new MeshMaterialBinding((uint)slot, paint)).ToArray()));
        return mesh;
    });

    internal static Lightness Levels(TreeSet set) => Starts[set];

    internal static Species[] All(IEngineContext engine, TreeSet set = TreeSet.Stylised) => [.. Sets[set].Select(look => new Species(engine, look))];

    /// <summary>A stylised tree's wood alone, for one without leaves (the fire demo's).</summary>
    internal Appearance Bare(IEngineContext engine, Material bark) =>
        engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(Read(look.File, [.. look.Wood.Select(_ => bark)])));

    /// <summary>
    /// Makes the lighter mesh again, of these shares of the leaves and of the branches' triangles; it draws once it is
    /// made. False for a tree that comes with its own, lightened with its files.
    /// </summary>
    internal bool Lighten(float leaves, float branches)
    {
        if (own is null) return false;
        Middle = Lighter(FoliageMeshRequest.Middle(own, Leaves) with { Leaves = leaves, Branches = branches });
        return true;
    }

    private Appearance Lighter(FoliageMeshRequest request) => Timed("lighter", () =>
        Hold(engine.Graphics.CreateMeshAppearance(Hold(engine.Graphics.CreateFoliageMesh(request with { Deferred = true })))));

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
    /// A mesh file (<c>generate-trees.py</c>): its vertices' count, each part's count of indices, the vertices, then
    /// the parts' indices. The leaves are the last part, left out where there is no paint for them.
    /// </summary>
    private MeshResourceCreateRequest Read(string file, Material[] paints)
    {
        using ContentReference source = engine.Content.OpenReference(new(file));
        ulong length = engine.Content.ReadReferenceInfo(source).Span[0].ByteLength;
        ReadOnlySpan<byte> bytes = engine.Content.ReadBytes(new(source, 0, (uint)length)).Span;
        int count = (int)BinaryPrimitives.ReadUInt32LittleEndian(bytes);
        ReadOnlySpan<uint> parts = MemoryMarshal.Cast<byte, uint>(bytes.Slice(sizeof(uint), (look.Wood.Length + 1) * sizeof(uint)));
        int header = sizeof(uint) + (parts.Length * sizeof(uint));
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
        return new(positions, normals, uvs, colors, indices, groups, bindings);
    }

    public void Dispose()
    {
        for (int index = held.Count - 1; index >= 0; index--) held[index].Dispose();
    }
}
