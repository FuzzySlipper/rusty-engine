using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>The materials of the house, and the light it stands in before anything burns.</summary>
internal sealed class HouseLook : IDisposable
{
    private const ulong Sky = 1, Lantern = 2;
    /// <summary>Voxels to a texture's edge.</summary>
    private const float Tile = 16;

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];

    public HouseLook(IEngineContext engine)
    {
        this.engine = engine;
        Materials =
        [
            Surface(Of.Stone, "stone", 0.95f), Surface(Of.Timber, "boards", 0.75f), Surface(Of.Char, "charred", 0.9f),
            Surface(Of.Books, "books", 0.85f), Surface(Of.Cloth, "cloth", 1), Surface(Of.Iron, "iron", 0.5f, 0.8f),
        ];
        Keep(engine.Graphics.CreateLight(new(Sky, false, 0, LightDescriptor.Hemisphere(new(0.42f, 0.5f, 0.68f), new(0.2f, 0.18f, 0.17f), 0.75f))));
        Keep(engine.Graphics.CreateLight(new(Lantern, false, 0, new(LightKind.Point, new(1, 0.86f, 0.66f), 2.2f, true, new(5.6f, 2.1f, 6.4f), -Vector3.UnitY,
            true, 8, 2, 0, 0, LightShadowIntent.Requested))));
    }

    public VoxelSceneMaterialBinding[] Materials { get; }

    public void Dispose()
    {
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    private VoxelSceneMaterialBinding Surface(Of of, string picture, float roughness, float metalness = 0)
    {
        Color white = new(1, 1, 1, 1);
        RenderResource texture = Keep(engine.Graphics.OpenResource(new(picture + ".png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);
        return new((uint)of, Keep(engine.Graphics.CreateMaterial(new MaterialRequest(white, texture, roughness, white, default, 0, false) with
        {
            Metalness = metalness, TextureScale = new(1 / Tile),
        })));
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
