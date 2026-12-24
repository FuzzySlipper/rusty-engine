using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Heightfields;
using Rusty.Engine.VegetationTiles;

namespace CsharpCoastline;

/// <summary>The land as it is drawn, or for a collider its heights alone.</summary>
internal sealed class Ground(bool painted) : IHeightfieldSampler
{
    private const int Sand = 0, Turf = 1, Litter = 2, Rock = 3, WetSand = 4;

    private static readonly Vector3 SandTint = new(0.92f, 0.88f, 0.80f), DrownedShade = new(0.46f, 0.42f, 0.37f), TurfTint = new(0.62f, 0.72f, 0.42f),
        LitterTint = new(0.40f, 0.33f, 0.21f), RockTint = new(0.98f, 0.92f, 0.84f), DarkRockTint = new(0.56f, 0.53f, 0.52f);
    private const float BedThickness = 10;
    private const uint PictureSize = 512, Version = 1;
    private const float Contrast = 1.5f, Dull = 0.95f;
    /// <summary>What water leaves on sand: it darkens it, half fills its ripples and shines.</summary>
    private const float WetSheen = 0.45f, WetRelief = 0.4f;
    private static readonly Color White = new(1, 1, 1, 1), Black = new(0, 0, 0, 1), WetTint = new(0.34f, 0.30f, 0.26f, 1);
    /// <summary>The pictures, and the SHA-256 the catalog knows each by.</summary>
    private static readonly (string File, string Hash)[] Pictures =
    [
        ("sand", "1cb6d78ac6c07b643d40d9ec9845b5e6a42e1db23ddb017fe8e0f09fd8be0e1f"),
        ("turf", "3635aa43420645175b4d0b9d28892cadc88c2659c570806a5fbb4829aacf4322"),
        ("ground", "60a2660e11e0447575511e10aec38794258674cb3d0ddd251a0c87271ccd6a15"),
        ("rock", "7e5b4114e43f067f172e0f03dc8831266f6e638640fed95a463cf2d52c1cc0e4"),
    ];
    /// <summary>The layers in their order: the picture each is made of, how many metres one covers, how deep its relief is, its colour over the picture and how rough it is.</summary>
    private static readonly (string Name, string File, float Metres, float Relief, Color Color, float Roughness)[] Layers =
    [
        ("sand", "sand", 2.6f, 0.7f, White, Dull),
        ("turf", "turf", 2.2f, 0.8f, White, Dull),
        ("litter", "ground", 4, 0, White, Dull),
        ("rock", "rock", 11, 1, White, Dull),
        ("wet-sand", "sand", 2.6f, WetRelief, WetTint, WetSheen),
    ];
    /// <summary>How soon a picture laid flat gives way to one laid against a cliff.</summary>
    private const float CliffSharpness = 4;

    /// <summary>What the sampler's weights choose among: sand, turf, the litter under trees, rock, and the sand the sea has wetted.</summary>
    internal static Material Paint(IEngineContext engine)
    {
        IGraphicsService graphics = engine.Graphics;
        string Texture(string file) => $"texture/{file}";
        string Name(string layer) => $"material/{layer}";
        string Hash(string file) => Pictures.First(picture => picture.File == file).Hash;
        AuthoredCatalog catalog = engine.AuthoredContent.AdmitCatalogPayload(new(
            Pictures.Select(picture => new AuthoredCatalogEntryInput(Texture(picture.File), Version, true, picture.Hash, true, $"{picture.File}.png", false, ""))
                .Concat(Layers.Select(layer => new AuthoredCatalogEntryInput(Name(layer.Name), Version, false, "", false, "", false, ""))).ToArray(),
            Layers.Select(layer => new AuthoredCatalogDependencyInput(Name(layer.Name), Texture(layer.File), AssetVersionRequirementKind.Exact, Version, true, Hash(layer.File))).ToArray(),
            Layers.Select(layer => new AuthoredMaterialInput(Name(layer.Name), true, true, true, AuthoredStructuralClass.Solid, layer.Color, true, Texture(layer.File),
                AssetVersionRequirementKind.Exact, Version, true, Hash(layer.File), layer.Roughness, White, Black, 0, AuthoredUvStrategy.Flat)).ToArray(),
            Pictures.Select(picture => new AuthoredTextureInput(Texture(picture.File), PictureSize, PictureSize, AuthoredTextureFilter.Linear, AuthoredTextureWrap.Repeat)).ToArray(),
            ReadOnlyMemory<AuthoredVoxelAtlasInput>.Empty,
            ReadOnlyMemory<AuthoredAtlasRegionInput>.Empty,
            Layers.Select(layer => new AuthoredVoxelSurfaceInput(Name(layer.Name), 1, AuthoredVoxelSurfaceMappingKind.Repeat, Texture(layer.File),
                AssetVersionRequirementKind.Exact, Version, true, Hash(layer.File), "", AssetVersionRequirementKind.Any, 0, false, "", "",
                layer.Metres, layer.Metres, 0, 0, AuthoredVoxelAlphaModeKind.Opaque, 0)).ToArray()));
        RenderResource Image(string file, TextureColorSpace space) =>
            graphics.OpenResource(new RenderResourceRequest($"{file}.png", TextureFilter.Linear, TextureWrap.Repeat) with { ColorSpace = space }).Handle;
        Material[] layers = Layers.Select(layer => graphics.CreateAuthoredMaterial(new(catalog, Name(layer.Name), Image(layer.File, TextureColorSpace.Srgb),
            layer.Relief > 0 ? Image($"{layer.File}-normal", TextureColorSpace.Linear) : default(RenderResourceReference), layer.Relief, CliffSharpness, default, default))).ToArray();
        return graphics.CreateTerrainLayerMaterial(new(layers[Sand], layers[1..], Contrast));
    }

    public void Sample(HeightfieldTileRequest tile, HeightfieldTileSamples samples)
    {
        int cells = (int)tile.TileCells;
        for (int j = -1; j <= cells + 1; j++)
        for (int i = -1; i <= cells + 1; i++)
            samples.SetHeight(i, j, Land.Height((float)tile.SampleX(i), (float)tile.SampleZ(j)));
        if (!painted) return;
        for (int j = 0; j <= cells; j++)
        for (int i = 0; i <= cells; i++)
        {
            float x = (float)tile.SampleX(i), z = (float)tile.SampleZ(j), height = samples.Height(i, j);
            Cover cover = Cover.At(x, z, height);
            samples.SetLayerWeight(i, j, Sand, cover.Sand * (1 - cover.Wet * cover.Bared));
            samples.SetLayerWeight(i, j, WetSand, cover.Sand * cover.Wet * cover.Bared);
            samples.SetLayerWeight(i, j, Turf, cover.Turf);
            samples.SetLayerWeight(i, j, Litter, cover.Litter);
            samples.SetLayerWeight(i, j, Rock, cover.Rock);
            float shade = 0.88f + 0.12f * Land.Noise(x / 70, z / 70, 3);
            // Weed and depth darken the bed.
            shade *= 1 - 0.45f * Land.Smooth(-2, -8, height);
            Vector3 tint = (cover.Sand * Vector3.Lerp(SandTint, SandTint * DrownedShade, cover.Wet * (1 - cover.Bared)) + cover.Turf * TurfTint + cover.Litter * LitterTint + cover.Rock * Strata(x, z, height)) * shade;
            samples.SetColor(i, j, new(tint.X, tint.Y, tint.Z, 1));
        }
    }

    /// <summary>The rock's beds, as thick as a house and dipping to the south, each its own shade.</summary>
    private static Vector3 Strata(float x, float z, float height)
    {
        float bed = (height + 0.12f * z + 0.05f * x + 2.2f * Land.Noise(x / 26, z / 26, 2)) / BedThickness;
        return Vector3.Lerp(DarkRockTint, RockTint, 0.5f + 0.5f * Land.Noise(bed, 0.37f, 2));
    }
}

/// <summary>What the ground is made of at a place, the shares adding up to one, how wet its sand is, and how much of that the waves lay bare: only sand with air over it shines.</summary>
internal readonly record struct Cover(float Sand, float Turf, float Litter, float Rock, float Wet, float Bared)
{
    private const float SwashHeight = 0.5f, SwashFoot = -0.9f, SwashBared = -0.3f, TurfFrom = 1.9f, TurfFull = 3.3f, WoodsFrom = 34, WoodsFull = 60, RockFrom = 0.62f, RockFull = 0.95f;

    internal static Cover At(float x, float z, float height)
    {
        float patch = Land.Noise(x / 14, z / 14, 3), shore = Land.Shore(x, z);
        float rock = Land.Smooth(RockFrom, RockFull, Land.Steepness(x, z) + 0.12f * patch), soft = 1 - rock;
        float turf = Land.Smooth(TurfFrom, TurfFull, height + 0.7f * patch), wet = Land.Smooth(SwashHeight + 0.25f, SwashHeight - 0.25f, height + 0.15f * patch);
        float litter = Land.Smooth(WoodsFrom, WoodsFull, shore + 14 * patch) * Land.Smooth(0.75f, 0.35f, 0.5f + 0.5f * Land.Noise(x / 30 + 5, z / 30, 2)) * turf;
        return new(soft * (1 - turf), soft * (turf - litter), soft * litter, rock, wet, Land.Smooth(SwashFoot, SwashBared, height));
    }
}

/// <summary>The trees of a tile, their feet a little under the ground the heightfield draws.</summary>
internal sealed class Woods(float spacing) : IVegetationSampler
{
    internal const float Sink = 0.12f;

    public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
    {
        for (int j = -1; j <= (int)tile.TileCells + 1; j++)
        for (int i = -1; i <= (int)tile.TileCells + 1; i++)
            samples.SetHeight(i, j, Land.Height((float)tile.SampleX(i), (float)tile.SampleZ(j)));
        foreach (Standing tree in Land.Trees((float)tile.OriginX, (float)tile.OriginZ, (float)(tile.TileCells * tile.CellSize), spacing))
        {
            Vector3 foot = new((float)(tree.X - tile.OriginX), Land.Height(tree.X, tree.Z) - Sink, (float)(tree.Z - tile.OriginZ));
            samples.Records.Add(new VegetationRecord(tree.Species, foot, tree.Yaw, tree.Scale));
        }
    }
}

/// <summary>The bed and the shelter as the ocean takes them: the drawn ground's own heights.</summary>
internal static class SeaBed
{
    internal const uint Samples = 601;
    internal const float Spacing = 2;
    internal static readonly Vector2 Corner = new(-620, -900);

    internal static OceanCoastRequest Of(Ocean ocean)
    {
        float[] bed = new float[Samples * Samples], shelter = new float[Samples * Samples];
        Parallel.For(0, (int)Samples, row =>
        {
            for (int column = 0; column < Samples; column++)
            {
                float x = Corner.X + column * Spacing, z = Corner.Y + row * Spacing;
                bed[row * Samples + column] = Land.Height(x, z);
                shelter[row * Samples + column] = Land.Shelter(x, z);
            }
        });
        return new(ocean, Corner, Spacing, Samples, Samples, bed, shelter);
    }
}
