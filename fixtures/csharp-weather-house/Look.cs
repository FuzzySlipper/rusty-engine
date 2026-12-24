using System.Numerics;
using Rusty.Engine;

namespace CsharpWeatherHouse;

/// <summary>What is drawn beside the voxels, the smoke in the place and its water: doors, flames, the light, the rain, and the smoke that has left the place.</summary>
internal sealed class Look : IDisposable
{
    private const ulong FirstDoor = 1, FirstFlame = 10, FillId = 20, SunId = 21, FireLightId = 22, OverheadId = 23, FieldsId = 30;
    private const int Flames = 4;
    private const float OverheadReach = 12, OverheadLight = 0.25f, FireRange = 7, FireIntensity = 5;
    private const float ClearMetres = 2, Bends = 0.3f, Ripples = 0.25f;
    private static readonly Color White = new(1, 1, 1, 1);
    private static readonly Vector3 FireColour = new(1, 0.5f, 0.18f);

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Appearance door, flame, fields;
    private readonly Light fireLight;
    private readonly RenderResource billow;
    private readonly Random chance = new(12357);
    private float owed;
    private ulong seed;

    public Look(IEngineContext engine)
    {
        this.engine = engine;
        Material turf = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0.09f, 0.13f, 0.05f, 1), default(RenderResourceReference), 1, White, Vector3.Zero, 0, false)));
        Walls =
        [
            new((uint)Of.Stone, Surface("stone", new(0.75f, 0.74f, 0.72f, 1))),
            new((uint)Of.Boards, Surface("boards", new(0.62f, 0.55f, 0.5f, 1))),
            new((uint)Of.Turf, turf),
            // Glass is there for the smoke and the rain, and nothing of it is drawn.
            new((uint)Of.Glass, Keep(engine.Graphics.CreateMaterial(
                new MaterialRequest(new(0, 0, 0, 0), default(RenderResourceReference), 1, White, Vector3.Zero, 0, false, MaterialAlphaMode.Mask, 0.5f)))),
        ];
        RenderResource ripples = Data("ripples");
        MaterialWater water = new(new(0.1f, 0.22f, 0.24f, 1), new(0.02f, 0.07f, 0.08f, 1), 2, 0, 1,
            new(0.02f, 0.015f), new(0.03f, 0.02f), new(-0.02f, 0.03f), 2, default, ripples, new(0.5f, 0.7f, 0.72f, 1), ClearMetres, Bends);
        Water = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(1, 1, 1, 0.5f), default(RenderResourceReference), 0.05f, White, Vector3.Zero, 0,
            true, MaterialAlphaMode.Blend, 0) with { NormalMap = ripples, NormalScale = Ripples, Water = water }));
        door = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.22f, 0.07f, 0.04f, 1))));
        flame = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Sphere, false, new Color(1, 0.42f, 0.08f, 1))));
        fields = Fields(turf);
        billow = Keep(engine.Graphics.OpenResource(new("smoke.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle);
        engine.CameraView.SetSkyBackground(Keep(engine.Graphics.OpenResource(new("dusk.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle));
        Keep(engine.Graphics.CreateLight(new(FillId, false, 0, LightDescriptor.Hemisphere(new(0.5f, 0.58f, 0.72f), new(0.3f, 0.28f, 0.25f), 0.55f))));
        Keep(engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, new(1, 0.82f, 0.62f), 1.6f, true, Vector3.Zero,
            Vector3.Normalize(new(0.5f, -0.75f, -0.6f)), true, 0, 2, 0, 0, LightShadowIntent.Requested))));
        // The square of sky looked down over: no rain is drawn under the roof.
        Keep(engine.Graphics.CreateLight(new(OverheadId, false, 0, new LightDescriptor(LightKind.Ambient, Vector3.One, OverheadLight, true,
            new Vector3(Plan.Width, 0, Plan.Depth) * Plan.Voxel / 2, Vector3.UnitY, true, OverheadReach, 0, 0, 0, LightShadowIntent.Requested))));
        fireLight = Keep(engine.Graphics.CreateLight(new(FireLightId, false, 0, FireLight(0))));
    }

    public VoxelSceneMaterialBinding[] Walls { get; }
    public Material Water { get; }

    public void Publish(House house, double time)
    {
        List<AppearanceFact> facts = [];
        foreach (VoxelPlaceSolid leaf in house.Doors)
            facts.Add(new(leaf.Id - 1 + FirstDoor, false, 0, new Transform(leaf.Center, leaf.Rotation, leaf.HalfExtents * 2), door, true, RenderLayer.Scene));
        for (int at = 0; house.Burning && at < Flames; at++)
        {
            float round = at * MathF.Tau / Flames, height = 0.3f + 0.1f * Flicker(time * 2 + at * 1.7);
            Vector3 foot = Plan.Fire.Middle with { Y = Plan.Fire.Low.Y } + new Vector3(MathF.Cos(round), 0, MathF.Sin(round)) * 0.1f;
            facts.Add(new(FirstFlame + (ulong)at, false, 0, new Transform(foot + new Vector3(0, height / 2, 0), Quaternion.Identity, new(0.16f, height, 0.16f)), flame, true, RenderLayer.Scene)
                { ShadowCasting = ShadowCasting.None });
        }
        facts.Add(new(FieldsId, false, 0, new Transform(Vector3.Zero, Quaternion.Identity, Vector3.One), fields, true, RenderLayer.Scene) { ShadowCasting = ShadowCasting.None });
        engine.Graphics.PublishSnapshot(facts.ToArray());
        engine.Graphics.UpdateLight(new(fireLight, new(FireLightId, false, 0, FireLight(house.Burning ? 1 + 0.2f * Flicker(time) : 0))));
        const float drops = 90, fall = 9;
        engine.CameraView.SetPrecipitation(house.Rain <= 0 ? default : new((uint)(house.Rain * drops), PrecipitationShape.Streak,
            house.Blows + new Vector3(0, -fall, 0), 0.012f, 0.035f, new(0.6f, 0.65f, 0.75f, 0.35f), false, 14, 9));
    }

    /// <summary>
    /// Puffs that go with the wind from where smoke leaves the place: from every spot as many as the grams that go there.
    /// The place's own smoke thins out over the last metre before its edge, where these come in.
    /// </summary>
    public void Drift(House house, float seconds)
    {
        const float puffsPerGram = 16, most = 8, upwind = 0.3f;
        const uint together = 2;
        SmokeLeaving[] leaving = engine.Smoke.ReadLeaving(house.Place).ToArray();
        float all = leaving.Sum(spot => spot.Smoke);
        owed = Math.Min(owed + all * puffsPerGram * seconds / together, most);
        while (owed >= 1)
        {
            owed--;
            float left = chance.NextSingle() * all;
            SmokeLeaving from = leaving.FirstOrDefault(spot => (left -= spot.Smoke) <= 0, leaving[^1]);
            Vector3 along = house.Blows;
            Color thin = new(0.3f, 0.3f, 0.32f, 0.3f);
            engine.Presentation.EmitParticles(new PresentationParticleDescriptor
            {
                SignalId = "weather-house.drift",
                Visible = true,
                Anchor = new() { Kind = PresentationAnchorKind.World, Position = from.At - along * upwind },
                Visual = PresentationParticleVisual.Billboard,
                Sprite = billow,
                SpriteFrameCount = 1,
                SizeMode = PresentationParticleSizeMode.World,
                BurstCount = together,
                MaxParticles = together,
                LifetimeMinSeconds = 5,
                LifetimeMaxSeconds = 9,
                VelocityMin = along * 0.9f + new Vector3(-0.1f, 0.05f, -0.1f),
                VelocityMax = along * 1.1f + new Vector3(0.1f, 0.35f, 0.1f),
                SoftnessMetres = 0.8f,
                Lit = true,
                Seed = seed++,
                SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.6f), new(0.3f, 1.8f), new(1, 4) },
                ColorCurve = new PresentationParticleColorKey[] { new(0, thin with { A = 0 }), new(0.04f, thin), new(0.4f, thin with { A = thin.A / 2 }), new(1, thin with { A = 0 }) },
                Motion = new() { SpawnHalfExtents = new(0.25f), Turbulence = 0.25f, TurbulenceMetres = 2, Turned = true, SpinMinDegreesPerSecond = -12, SpinMaxDegreesPerSecond = 12, SizeSpread = 0.3f },
            });
        }
    }

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    /// <summary>The fields around the place's own lawn.</summary>
    private Appearance Fields(Material turf)
    {
        const float far = 2000;
        float wide = Plan.Width * Plan.Voxel, along = Plan.Depth * Plan.Voxel, top = Plan.Lawn * Plan.Voxel;
        List<Vector3> positions = [];
        List<uint> indices = [];
        foreach ((float x0, float z0, float x1, float z1) in ((float, float, float, float)[])[(-far, -far, 0, far), (wide, -far, far, far), (0, -far, wide, 0), (0, along, wide, far)])
        {
            uint first = (uint)positions.Count;
            positions.AddRange([new(x0, top, z0), new(x0, top, z1), new(x1, top, z1), new(x1, top, z0)]);
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
        MeshResource mesh = Keep(engine.Graphics.CreateMeshResource(new(positions.ToArray(), positions.Select(_ => Vector3.UnitY).ToArray(), positions.Select(_ => Vector2.Zero).ToArray(),
            indices.ToArray(), new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, turf) })));
        return Keep(engine.Graphics.CreateMeshAppearance(mesh));
    }

    /// <summary>Between -1 and 1, never twice the same.</summary>
    private static float Flicker(double time) => (float)(Math.Sin(time * 9) + 0.6 * Math.Sin(time * 23 + 1)) / 1.6f;

    private static LightDescriptor FireLight(float share) => new(LightKind.Point, FireColour, FireIntensity * share, share > 0,
        Plan.Fire.Middle + new Vector3(0, 0.3f, 0.5f), -Vector3.UnitY, true, FireRange, 2, 0, 0, LightShadowIntent.Requested);

    /// <summary>A voxel face's coordinates run in voxels, so a picture that spans several is scaled down to them.</summary>
    private Material Surface(string picture, Color colour)
    {
        const float across = 1f / 12;
        RenderResource read = Keep(engine.Graphics.OpenResource(new(picture + ".png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);
        return Keep(engine.Graphics.CreateMaterial(new MaterialRequest(colour, read, 0.9f, White, Vector3.Zero, 0, false) with { TextureScale = new(across) }));
    }

    private RenderResource Data(string name) =>
        Keep(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, TextureWrap.Repeat, TextureColorSpace.Linear)).Handle);

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
