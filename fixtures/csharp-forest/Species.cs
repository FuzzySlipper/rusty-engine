using System.Buffers.Binary;
using System.Numerics;
using System.Runtime.InteropServices;
using Rusty.Engine;

namespace CsharpForest;

/// <summary>
/// One of the four species of <c>generate-trees.py</c>: its own mesh, and what the Engine makes of it: a
/// lighter mesh for the middle distance and an opaque one to cast its shadow.
/// </summary>
internal sealed class Species
{
    private const uint Leaves = 1;
    private const int HeaderBytes = 12, VertexBytes = 36;
    private const float BarkRoughness = .95f, LeafRoughness = .75f, LeafCutoff = .5f;

    internal uint Key { get; }
    internal string Name { get; }
    /// <summary>The farthest the mesh reaches from its foot: what its size on screen is measured by.</summary>
    internal float Reach { get; private set; }
    internal Appearance Own { get; }
    internal Appearance Middle { get; }
    internal Appearance Shadow { get; }

    private Species(IEngineContext engine, uint key, string name, string leaves, string bark, bool normalMapped, float bend, float bow, float flutter,
        Vector3 transmission, float cover)
    {
        (Key, Name) = (key, name);
        Color white = new(1, 1, 1, 1);
        RenderResource Image(string file, TextureWrap wrap, TextureColorSpace space) =>
            engine.Graphics.OpenResource(new RenderResourceRequest($"{file}.png", TextureFilter.Linear, wrap) with { ColorSpace = space }).Handle;
        Material barkPaint = engine.Graphics.CreateMaterial(
            new MaterialRequest(white, Image(bark, TextureWrap.Repeat, TextureColorSpace.Srgb), BarkRoughness, white, Vector3.Zero, 0, false) with
            {
                NormalMap = Image($"{bark}-normal", TextureWrap.Repeat, TextureColorSpace.Linear),
                NormalScale = 1,
                WindBend = bend,
                WindBow = bow,
            });
        MaterialRequest leafPaint = new MaterialRequest(white, Image(leaves, TextureWrap.Clamp, TextureColorSpace.Srgb), LeafRoughness, white,
            Vector3.Zero, 0, true, MaterialAlphaMode.Mask, LeafCutoff) with
        {
            WindBend = bend,
            WindBow = bow,
            WindFlutter = flutter,
            Foliage = new(true, transmission),
        };
        if (normalMapped)
            leafPaint = leafPaint with { NormalMap = Image($"{leaves}-normal", TextureWrap.Clamp, TextureColorSpace.Linear), NormalScale = 1 };
        Material opaque = engine.Graphics.CreateMaterial(new MaterialRequest(white, default, 1, white, Vector3.Zero, 0, true) with { WindBend = bend, WindBow = bow });
        MeshResource own = engine.Graphics.CreateMeshResource(Read(engine, $"{name}.mesh", barkPaint, engine.Graphics.CreateMaterial(leafPaint)));
        Own = engine.Graphics.CreateMeshAppearance(own);
        Middle = engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateFoliageMesh(FoliageMeshRequest.Middle(own, Leaves)));
        Shadow = engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateFoliageMesh(FoliageMeshRequest.Shadow(own, Leaves, cover)));
        ShadowPaint = opaque;
    }

    internal Material ShadowPaint { get; }

    internal static Species[] All(IEngineContext engine) =>
    [
        new(engine, Land.Oak, "oak", "oak-leaves", "oak-bark", true, .024f, 15, .05f, new(.75f, .85f, .35f), .32f),
        new(engine, Land.Pine, "pine", "pine-needles", "pine-bark", false, .036f, 20, .03f, new(.3f, .4f, .2f), .44f),
        new(engine, Land.Birch, "birch", "birch-leaves", "birch-bark", false, .07f, 14, .07f, new(.95f, 1, .45f), .23f),
        new(engine, Land.Shrub, "shrub", "shrub-leaves", "oak-bark", false, .03f, 0, .03f, new(.5f, .6f, .35f), .39f),
    ];

    /// <summary>Its wood alone, for a tree without leaves.</summary>
    internal Appearance Bare(IEngineContext engine, Material bark) => engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(Read(engine, $"{Name}.mesh", bark, null)));

    /// <summary>A <c>.mesh</c> file: counts, vertices, then the bark's indices and the leaves'.</summary>
    private MeshResourceCreateRequest Read(IEngineContext engine, string file, Material bark, Material? leaves)
    {
        using ContentReference source = engine.Content.OpenReference(new(file));
        ulong length = engine.Content.ReadReferenceInfo(source).Span[0].ByteLength;
        ReadOnlySpan<byte> bytes = engine.Content.ReadBytes(new(source, 0, (uint)length)).Span;
        int count = (int)BinaryPrimitives.ReadUInt32LittleEndian(bytes);
        uint barkIndices = BinaryPrimitives.ReadUInt32LittleEndian(bytes[4..]), leafIndices = BinaryPrimitives.ReadUInt32LittleEndian(bytes[8..]);
        Vector3[] positions = new Vector3[count], normals = new Vector3[count];
        Vector2[] uvs = new Vector2[count];
        Color[] colors = new Color[count];
        for (int i = 0; i < count; i++)
        {
            ReadOnlySpan<byte> row = bytes.Slice(HeaderBytes + (i * VertexBytes), VertexBytes);
            ReadOnlySpan<float> values = MemoryMarshal.Cast<byte, float>(row[..32]);
            positions[i] = new(values[..3]);
            normals[i] = new(values[3..6]);
            uvs[i] = new(values[6..8]);
            colors[i] = new(row[32] / 255f, row[33] / 255f, row[34] / 255f, row[35] / 255f);
            Reach = MathF.Max(Reach, positions[i].Length());
        }

        if (leaves is null)
            return new(positions, normals, uvs, colors, MemoryMarshal.Cast<byte, uint>(bytes[(HeaderBytes + (count * VertexBytes))..])[..(int)barkIndices].ToArray(),
                new MeshGroup[] { new(0, 0, barkIndices) }, new MeshMaterialBinding[] { new(0, bark) });
        uint[] indices = MemoryMarshal.Cast<byte, uint>(bytes[(HeaderBytes + (count * VertexBytes))..]).ToArray();
        return new(positions, normals, uvs, colors, indices,
            new MeshGroup[] { new(0, 0, barkIndices), new(Leaves, barkIndices, leafIndices) },
            new MeshMaterialBinding[] { new(0, bark), new(Leaves, leaves) });
    }
}
