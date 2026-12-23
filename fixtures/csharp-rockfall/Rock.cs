using Rusty.Engine;

namespace CsharpRockfall;

/// <summary>What the cliff is made of, by material slot.</summary>
internal enum Stone : uint { Weathered = 1, Fresh = 2, Turf = 3 }

/// <summary>One material that blends the three where they meet, for the cliff and for what falls off it.</summary>
internal sealed class Rock : IDisposable
{
    public const float CreaseDegrees = 42, Roughness = 0.12f, Occlusion = 0.8f;
    private const uint Version = 1, TextureSize = 512, BlendCells = 1;
    private const float Gloss = 0.92f, Triplanar = 6, Contrast = 3;
    // In the order of the layers: how many metres each texture covers, and the file's identity as generate-textures.py prints it.
    private static readonly (Stone Stone, string Name, float Metres, string Hash)[] Layers =
    [
        (Stone.Weathered, "weathered", 5, "40bf9c1bd2fc7767caf9a9b45aa1377d00ad444ce2e25fe0d5ba58b534e30ed6"),
        (Stone.Fresh, "fresh", 3, "a3cbc7c9db2f870a077dd1d6bedbd771548c94bb53fc5212fc4b01a2a5e00557"),
        (Stone.Turf, "turf", 3, "320c8b625bb1945c3cce58b2b288afec688109e98bed426890b57c1b8584f5a2"),
    ];

    private readonly AuthoredCatalog catalog;
    private readonly List<RenderResource> textures = [];
    private readonly List<Material> plain = [];
    private readonly Material blended;

    public Rock(IEngineContext engine)
    {
        catalog = engine.AuthoredContent.AdmitCatalogPayload(Catalog());
        foreach ((_, string name, _, _) in Layers)
        {
            textures.Add(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);
            plain.Add(engine.Graphics.CreateAuthoredMaterial(new AuthoredMaterialAppearanceRequest(catalog, Material(name), textures[^1]) { TriplanarSharpness = Triplanar }));
        }
        blended = engine.Graphics.CreateTerrainLayerMaterial(new(plain[0], plain.Skip(1).ToArray(), Contrast));
    }

    public static void Configure(IEngineContext engine, SpatialSession session)
    {
        SurfaceCharacter character = new(VertexPlacement.Sharp, CreaseDegrees, Roughness);
        engine.Voxel.ConfigureMaterialSurfaces(new(session, VoxelSurfaceMode.DualContouring,
            Layers.Select(layer => new VoxelMaterialSurface((uint)layer.Stone, VoxelSurfaceMode.DualContouring, character)).ToArray()));
        engine.Voxel.ConfigureTerrainLayers(new(session, Layers.Select(layer => (uint)layer.Stone).ToArray(), BlendCells));
        engine.Voxel.ConfigureVertexOcclusion(new(session, Occlusion));
    }

    public VoxelSceneMaterialBinding[] Bindings() => [.. Layers.Select(layer => new VoxelSceneMaterialBinding((uint)layer.Stone, blended))];

    public void Dispose()
    {
        blended.Dispose();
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
            Texture(layer.Name), AssetVersionRequirementKind.Exact, Version, true, layer.Hash, Gloss, new(1, 1, 1, 1), new(0, 0, 0, 1), 0, AuthoredUvStrategy.Planar)).ToArray(),
        Layers.Select(layer => new AuthoredTextureInput(Texture(layer.Name), TextureSize, TextureSize, AuthoredTextureFilter.Linear, AuthoredTextureWrap.Repeat)).ToArray(),
        ReadOnlyMemory<AuthoredVoxelAtlasInput>.Empty, ReadOnlyMemory<AuthoredAtlasRegionInput>.Empty,
        Layers.Select(layer => new AuthoredVoxelSurfaceInput(Material(layer.Name), Version, AuthoredVoxelSurfaceMappingKind.Repeat,
            Texture(layer.Name), AssetVersionRequirementKind.Exact, Version, true, layer.Hash, "", AssetVersionRequirementKind.Any, 0, false, "", "",
            layer.Metres, layer.Metres, 0, 0, AuthoredVoxelAlphaModeKind.Opaque, 0)).ToArray());
}
