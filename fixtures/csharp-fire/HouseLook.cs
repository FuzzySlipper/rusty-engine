using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>The materials of the house, and the light it stands in before anything burns.</summary>
internal sealed class HouseLook : IDisposable
{
    private const ulong Sky = 1, Lantern = 2;
    /// <summary>Voxels to a texture's edge.</summary>
    private const float Tile = 16;
    private const float Far = 80;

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
        Keep(engine.Graphics.CreateLight(new(Sky, false, 0, LightDescriptor.Hemisphere(new(0.42f, 0.5f, 0.68f), new(0.2f, 0.18f, 0.17f), 1.4f))));
        Keep(engine.Graphics.CreateLight(new(Lantern, false, 0, new(LightKind.Point, new(1, 0.86f, 0.66f), 6, true, new(5.6f, 2.1f, 6.4f), -Vector3.UnitY,
            true, 8, 2, 0, 0, LightShadowIntent.Requested))));
        // Night is a thing that stands there: smoke hides flames as it hides what is behind them, and before nothing not at all.
        Appearance earth = Shape(new(0.012f, 0.014f, 0.01f, 1)), night = Shape(new(0.012f, 0.018f, 0.032f, 1));
        engine.Graphics.PublishSnapshot(
        [
            Thing(1, earth, new(0, -0.05f, 0), new(2 * Far, 0.1f, 2 * Far)), Thing(2, night, new(0, Far, 0), new(2 * Far, 1, 2 * Far)),
            Thing(3, night, new(0, 0, -Far), new(2 * Far, 2 * Far, 1)), Thing(4, night, new(0, 0, Far), new(2 * Far, 2 * Far, 1)),
            Thing(5, night, new(-Far, 0, 0), new(1, 2 * Far, 2 * Far)), Thing(6, night, new(Far, 0, 0), new(1, 2 * Far, 2 * Far)),
        ]);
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

    private Appearance Shape(Color colour) => Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, colour)));

    private static AppearanceFact Thing(ulong id, Appearance look, Vector3 at, Vector3 size) =>
        new(id, false, 0, new(at, Quaternion.Identity, size), look, true, RenderLayer.Scene) { ShadowCasting = ShadowCasting.None };

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
