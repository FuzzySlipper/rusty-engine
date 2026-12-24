using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Heightfields;

namespace CsharpSoftGround;

/// <summary>
/// The field, one ground after another down −z: snow, a wet lane, a beach. It is a function of the place, and the soft ground
/// lies over it: what this says is where the hard ground is.
/// </summary>
internal static class Land
{
    public const uint Snow = 1, Mud = 2, Sand = 3;
    public const int Tile = 64;
    public const float Cell = 0.25f;

    /// <summary>The soft grounds, in the order of their layers.</summary>
    public static readonly SoftGround[] Soft = [SoftGrounds.Snow(Snow), SoftGrounds.Mud(Mud, 0.13f, 0.062f), SoftGrounds.Sand(Sand)];

    public static float Height(float x, float z)
    {
        float far = Ease(20, 120, new Vector2(x, z + 10).Length());
        float lane = Ease(7.5f, 4.5f, MathF.Abs(z + 7)) * 0.18f;
        return Noise(x * 0.09f, z * 0.09f, 1) * 0.7f + Noise(x * 0.31f, z * 0.31f, 2) * 0.12f + Noise(x * 0.018f + 7, z * 0.018f, 3) * 26 * far - lane;
    }

    public static Vector3 On(float x, float z, float above = 0) => new(x, Height(x, z) + above, z);

    /// <summary>The shares of snow, mud and sand at a place.</summary>
    public static Vector3 Shares(float x, float z)
    {
        float edge = z + (Noise(x * 0.13f, z * 0.13f, 9) - 0.5f) * 2.4f + (Noise(x * 0.6f, z * 0.6f, 10) - 0.5f) * 0.6f;
        float snow = Ease(-1.6f, 0.2f, edge), sand = Ease(-12.2f, -13.8f, edge);
        return new(snow, MathF.Max(1 - snow - sand, 0), sand);
    }

    /// <summary>0 to 1: things grow in patches.</summary>
    public static float Patches(float x, float z) => Ease(0.3f, 0.75f, Noise(x * 0.7f, z * 0.7f, 21));

    /// <summary>The soft ground there is most of.</summary>
    public static uint Softest(float x, float z)
    {
        Vector3 shares = Shares(x, z);
        return shares.X >= shares.Y && shares.X >= shares.Z ? Snow : shares.Y >= shares.Z ? Mud : Sand;
    }

    /// <summary>How deep the soft ground lies there, and how deep a mark in it can be.</summary>
    public static (float Depth, float Room) Lies(float x, float z)
    {
        Vector3 shares = Shares(x, z);
        float Of(Func<SoftGround, float> what) => Vector3.Dot(shares, new(what(Soft[0]), what(Soft[1]), what(Soft[2])));
        return (Of(soft => soft.Depth), Of(soft => soft.Depth * (1 - soft.Firm)));
    }

    public static float Ease(float from, float to, float value)
    {
        float t = Math.Clamp((value - from) / (to - from), 0, 1);
        return t * t * (3 - 2 * t);
    }

    /// <summary>Smooth value noise, 0 to 1.</summary>
    private static float Noise(float x, float z, uint seed)
    {
        int ix = (int)MathF.Floor(x), iz = (int)MathF.Floor(z);
        float u = Ease(0, 1, x - ix), v = Ease(0, 1, z - iz);
        return float.Lerp(float.Lerp(Unit(ix, iz, seed), Unit(ix + 1, iz, seed), u), float.Lerp(Unit(ix, iz + 1, seed), Unit(ix + 1, iz + 1, seed), u), v);
    }

    private static float Unit(int x, int z, uint seed)
    {
        uint hash = unchecked((uint)x * 0x9E3779B1 ^ (uint)z * 0x85EBCA77 ^ seed * 0xC2B2AE3D);
        hash = unchecked((hash ^ (hash >> 15)) * 0x2C1B3C6D);
        hash = unchecked((hash ^ (hash >> 12)) * 0x297A2D39);
        return (hash ^ (hash >> 15)) / (float)uint.MaxValue;
    }
}

/// <summary>The field as the heightfield draws it, and, <paramref name="left"/> over it, as what falls on it lands.</summary>
internal sealed class LandSampler(float left) : IHeightfieldSampler
{
    public void Sample(HeightfieldTileRequest tile, HeightfieldTileSamples samples)
    {
        for (int j = -1; j <= (int)tile.TileCells + 1; j++)
            for (int i = -1; i <= (int)tile.TileCells + 1; i++)
            {
                (float x, float z) = ((float)tile.SampleX(i), (float)tile.SampleZ(j));
                samples.SetHeight(i, j, Land.Height(x, z) + (left > 0 ? Land.Lies(x, z).Depth * left : 0));
            }
        if (left > 0) return;
        for (int j = 0; j <= tile.TileCells; j++)
            for (int i = 0; i <= tile.TileCells; i++)
                samples.SetLayerWeights(i, j, new(Land.Shares((float)tile.SampleX(i), (float)tile.SampleZ(j)), 0));
    }
}

/// <summary>One material that blends the three grounds where they meet.</summary>
internal sealed class Paint : IDisposable
{
    private const uint Version = 1, TextureSize = 512;
    private const float Contrast = 1, Metres = 2.6f;
    // Each ground in the order of its layer, how rough it is, and its file's identity as generate-textures.py prints it.
    private static readonly (string Name, float Roughness, string Hash)[] Layers =
    [
        ("snow", 0.85f, "87712b87a3e212ec6c401cc2490ade286129870f93f9cacee80357a73d623aca"),
        ("mud", 0.7f, "d2aab3b8fd11e342a45a36277e646ed6c51502ab388582bff08187186e76d806"),
        ("sand", 0.95f, "aa47f8758fe83a8c2eeffd51baf305f458ed56d0b7682af7587f8eec4db7a243"),
    ];

    private readonly AuthoredCatalog catalog;
    private readonly RenderResource[] textures;
    private readonly Material[] plain;

    public Paint(IEngineContext engine)
    {
        catalog = engine.AuthoredContent.AdmitCatalogPayload(Catalog());
        textures = [.. Layers.Select(layer => engine.Graphics.OpenResource(new(layer.Name + ".png", TextureFilter.Linear, TextureWrap.Repeat)).Handle)];
        plain = [.. Layers.Select((layer, at) => engine.Graphics.CreateAuthoredMaterial(new(catalog, Material(layer.Name), textures[at])))];
        Blended = engine.Graphics.CreateTerrainLayerMaterial(new(plain[0], plain[1..], Contrast));
    }

    public Material Blended { get; }

    /// <summary>Which layers are soft, for the marks: each its own ground.</summary>
    public SoftSurface[] Surfaces => [.. Land.Soft.Select((soft, layer) => new SoftSurface(Blended, (uint)layer, soft.Id))];

    public void Dispose()
    {
        Blended.Dispose();
        foreach (Material material in plain) material.Dispose();
        foreach (RenderResource texture in textures) texture.Dispose();
        catalog.Dispose();
    }

    private static string Texture(string name) => "texture/" + name;

    private static string Material(string name) => "material/" + name;

    private static AuthoredCatalogPayloadAdmitRequest Catalog() => new(
        Layers.SelectMany(layer => new AuthoredCatalogEntryInput[]
        {
            new(Texture(layer.Name), Version, true, layer.Hash, true, layer.Name + ".png", false, ""),
            new(Material(layer.Name), Version, false, "", false, "", false, ""),
        }).ToArray(),
        Layers.Select(layer => new AuthoredCatalogDependencyInput(Material(layer.Name), Texture(layer.Name), AssetVersionRequirementKind.Exact, Version, true, layer.Hash)).ToArray(),
        Layers.Select(layer => new AuthoredMaterialInput(Material(layer.Name), true, true, true, AuthoredStructuralClass.Solid, new(1, 1, 1, 1), true,
            Texture(layer.Name), AssetVersionRequirementKind.Exact, Version, true, layer.Hash, layer.Roughness, new(1, 1, 1, 1), new(0, 0, 0, 1), 0, AuthoredUvStrategy.Planar)).ToArray(),
        Layers.Select(layer => new AuthoredTextureInput(Texture(layer.Name), TextureSize, TextureSize, AuthoredTextureFilter.Linear, AuthoredTextureWrap.Repeat)).ToArray(),
        ReadOnlyMemory<AuthoredVoxelAtlasInput>.Empty, ReadOnlyMemory<AuthoredAtlasRegionInput>.Empty,
        Layers.Select(layer => new AuthoredVoxelSurfaceInput(Material(layer.Name), Version, AuthoredVoxelSurfaceMappingKind.Repeat,
            Texture(layer.Name), AssetVersionRequirementKind.Exact, Version, true, layer.Hash, "", AssetVersionRequirementKind.Any, 0, false, "", "",
            Metres, Metres, 0, 0, AuthoredVoxelAlphaModeKind.Opaque, 0)).ToArray());
}
