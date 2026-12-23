using Rusty.Engine;

namespace CsharpVoxelLandscape;

/// <summary>One material that blends the four grounds where they meet, as Rusty Wandering's TerrainGroundMaterials makes it (269733f0).</summary>
internal sealed class Soil : IDisposable
{
    private const uint Version = 1, TextureSize = 256, BlendCells = 2;
    private const float Roughness = 0.95f, Triplanar = 4, Contrast = 2;
    // Each ground, in the order of its layer, how many metres its texture covers, and the file's identity as generate-textures.py prints it.
    private static readonly (Ground Ground, string Name, float Metres, string Hash)[] Layers =
    [
        (Ground.Grass, "grass", 5, "8f2870e83b8ce39c38b052bab11b675ffa3e2c0929c364b9f8cc5cc2c24cab83"),
        (Ground.Dirt, "dirt", 4, "07d6a5f551cd08b9d0974620ec52b2b289522b8f763025d0dcac9a1a98242137"),
        (Ground.Rock, "rock", 10, "b885749dbd8c37054f1a8f4f3d46bfd47de7817a5f312703122a0c9d3dc3ca04"),
        (Ground.Scree, "scree", 6, "ecc5510c149b1b3bced4ebc1c45a48f7b2d7019634c1f3638e3b9247f7cdabea"),
    ];

    private readonly AuthoredCatalog catalog;
    private readonly List<RenderResource> textures = [];
    private readonly List<Material> plain = [];
    private readonly Material blended;

    public Soil(IEngineContext engine)
    {
        catalog = engine.AuthoredContent.AdmitCatalogPayload(Catalog());
        foreach ((_, string name, _, _) in Layers)
        {
            textures.Add(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);
            plain.Add(engine.Graphics.CreateAuthoredMaterial(new AuthoredMaterialAppearanceRequest(catalog, Material(name), textures[^1]) { TriplanarSharpness = Triplanar }));
        }
        blended = engine.Graphics.CreateTerrainLayerMaterial(new(plain[0], plain.Skip(1).ToArray(), Contrast));
    }

    public static void Configure(IEngineContext engine, SpatialSession session) =>
        engine.Voxel.ConfigureTerrainLayers(new(session, Layers.Select(layer => (uint)layer.Ground).ToArray(), BlendCells));

    public VoxelSceneMaterialBinding[] Bindings() => [.. Layers.Select(layer => new VoxelSceneMaterialBinding((uint)layer.Ground, blended))];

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
            Texture(layer.Name), AssetVersionRequirementKind.Exact, Version, true, layer.Hash, Roughness, new(1, 1, 1, 1), new(0, 0, 0, 1), 0, AuthoredUvStrategy.Planar)).ToArray(),
        Layers.Select(layer => new AuthoredTextureInput(Texture(layer.Name), TextureSize, TextureSize, AuthoredTextureFilter.Linear, AuthoredTextureWrap.Repeat)).ToArray(),
        ReadOnlyMemory<AuthoredVoxelAtlasInput>.Empty, ReadOnlyMemory<AuthoredAtlasRegionInput>.Empty,
        Layers.Select(layer => new AuthoredVoxelSurfaceInput(Material(layer.Name), Version, AuthoredVoxelSurfaceMappingKind.Repeat,
            Texture(layer.Name), AssetVersionRequirementKind.Exact, Version, true, layer.Hash, "", AssetVersionRequirementKind.Any, 0, false, "", "",
            layer.Metres, layer.Metres, 0, 0, AuthoredVoxelAlphaModeKind.Opaque, 0)).ToArray());
}
