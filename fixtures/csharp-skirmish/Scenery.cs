using System.Numerics;
using CsharpForest;
using Rusty.Engine;
using Rusty.Engine.Heightfields;
using Rusty.Engine.VegetationTiles;

namespace CsharpSkirmish;

/// <summary>The sky, the sun, the ground and the woods, drawn as the forest demo draws them.</summary>
internal sealed class Scenery : IDisposable
{
    private const uint GroundCells = 32, GroundIndex = 0, MaximumCopies = 200_000;
    private static readonly HeightfieldRing[] Rings = [new(1, 90), new(4, 520), new(16, 3_000)];
    private const float GroundMetres = 4, GroundRoughness = 0.95f, TileMetres = 128, Reach = 1_700, ViewHeight = 1080, NoBand = 10;
    private const float MiddlePixels = 420, CardPixels = 130, FarPixels = 40, AnyTexels = 1_000_000, CardTexels = 48;
    private const float SunIntensity = 3.3f, SunReach = 260, Exposure = 1.1f, HazeDensity = 1f / 4_500, BloomIntensity = 0.3f, BloomThreshold = 1.2f;
    private static readonly Color White = new(1, 1, 1, 1), Haze = new(0.6f, 0.7f, 0.8f, 1);
    private static readonly Vector3 SunColour = new(1, 0.93f, 0.82f);

    private readonly IEngineContext engine;
    private readonly Light sun;
    private readonly Heightfield ground;
    private readonly HeightfieldStreamer groundStreamer;
    private readonly VegetationField woods;
    private readonly VegetationStreamer woodsStreamer;

    internal Scenery(IEngineContext engine, Camera camera, ulong sunId)
    {
        this.engine = engine;
        this.sunId = sunId;
        engine.CameraView.SetSkyBackground(engine.Graphics.OpenResource(new("sky.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle);
        engine.CameraView.SetSkyLight(new(1));
        engine.CameraView.SetAtmosphere(new(0, 0, Haze, 0, 0.5f, 0.5f) { SunRadiance = 60 });
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, Exposure));
        engine.CameraView.SetFog(new(FogMode.Exponential, Haze, 0, 0, HazeDensity));
        engine.CameraView.SetBloom(new(BloomThreshold, BloomIntensity));
        sun = engine.Graphics.CreateLight(Sun());

        RenderResource litter = engine.Graphics.OpenResource(new("ground.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle;
        Material earth = engine.Graphics.CreateMaterial(new MaterialRequest(White, litter, GroundRoughness, White, Vector3.Zero, 0, false)
            with { TextureScale = new(1 / GroundMetres), StochasticTiling = 1 });
        ground = engine.Heightfield.Create(new HeightfieldCreateRequest(GroundCells, Rings, new HeightfieldMaterial[] { new(GroundIndex, earth) },
            RenderLayer.Scene, Vector3.Zero, 1, HeightfieldFocus.Following(camera)));
        groundStreamer = new(engine.Heightfield, ground, new DrawnLand());

        woods = engine.Vegetation.Create(new VegetationFieldCreateRequest(default, TileMetres, GroundCells, VegetationFocus.Following(camera)));
        woodsStreamer = new(engine.Vegetation, woods, new Woods());
        foreach (Species kind in Species.All(engine))
        {
            engine.Vegetation.SetLayer(new VegetationLayerRequest(woods, kind.Key, kind.Own, default(OptionalMaterial), 0, Reach) with
            {
                Fade = Reach * 0.1f, TintLow = new(0.82f, 0.86f, 0.8f), TintHigh = new(1.12f, 1.08f, 1), MaximumInstances = MaximumCopies, CastsShadows = true,
            });
            VegetationLod[] levels =
            [
                VegetationLod.MeshAt(kind.Middle, VegetationLod.Shown(MiddlePixels, ViewHeight)),
                VegetationLod.ImpostorAt(kind.Own, VegetationLod.Shown(CardPixels, ViewHeight), VegetationCards.Standard),
                VegetationLod.ImpostorAt(kind.Own, VegetationLod.Shown(FarPixels, ViewHeight), VegetationCards.Far),
            ];
            VegetationCaster[] casters =
            [
                VegetationCaster.Mesh(kind.Shadow, AnyTexels) with { Material = kind.ShadowPaint },
                VegetationCaster.ImpostorOf(kind.Own, CardTexels, VegetationCards.Far),
            ];
            engine.Vegetation.SetLayerDetail(new VegetationLayerDetailRequest(woods, kind.Key, levels, NoBand) with { Casters = casters });
        }
    }

    private readonly ulong sunId;

    /// <summary>Degrees over the horizon, and clockwise from north.</summary>
    internal (float Height, float Azimuth) SunAt { get; private set; } = (28, 235);

    internal void SetSun(float height, float azimuth)
    {
        SunAt = (height, azimuth);
        engine.Graphics.UpdateLight(new(sun, Sun()));
    }

    internal void Update()
    {
        groundStreamer.Update();
        woodsStreamer.Update();
    }

    private LightRequest Sun()
    {
        (float rise, float level) = MathF.SinCos(SunAt.Height * MathF.PI / 180);
        (float east, float north) = MathF.SinCos(SunAt.Azimuth * MathF.PI / 180);
        Vector3 travel = -new Vector3(east * level, rise, -north * level);
        return new(sunId, false, 0, new LightDescriptor(LightKind.Directional, SunColour, SunIntensity, true, Vector3.Zero, travel,
            true, SunReach, 0, 0, 0, LightShadowIntent.Requested));
    }

    public void Dispose()
    {
        woodsStreamer.Dispose();
        woods.Dispose();
        groundStreamer.Dispose();
        ground.Dispose();
        sun.Dispose();
    }
}
