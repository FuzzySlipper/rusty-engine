using System.Numerics;
using Rusty.Engine;

namespace CsharpFlood;

/// <summary>What the works look like: walls, water, crates, gate, lamps, and spray where water strikes.</summary>
internal sealed class Look : IDisposable
{
    private const ulong GateId = 1, ShutterId = 2, PipeId = 3, BodyId = 4, HeadId = 5, FirstCrate = 10, FirstLamp = 40, FirstGround = 50, SunId = 60, SkyId = 61, FirstLight = 70, WireLight = 80, CableId = 90, TipId = 91, FirstBar = 100, FirstArc = 200;
    private const int Lamps = 5;
    private const uint SunShadowResolution = 2048;
    private const float LampSize = 0.18f, LampRange = 9, Stands = 0.98f, SkyLight = 0.6f;
    private static readonly Color White = new(1, 1, 1, 1);
    private static readonly Vector3 LampColour = new(1, 0.84f, 0.62f), CaveColour = new(0.55f, 0.85f, 1), ArcColour = new(0.45f, 0.7f, 1);
    private const float ArcGlow = 14, WireLightRange = 5, WireLightMost = 5, BloomFrom = 1.2f, BloomStrength = 0.12f;
    /// <summary>Half of the way is gone after so many metres, red first.</summary>
    private const float ClearMetres = 2.2f, Bends = 0.35f, Ripples = 0.35f;
    private static readonly Color Through = new(0.32f, 0.66f, 0.68f, 1);
    /// <summary>What an eye under water sees everything fade into.</summary>
    private static readonly FogRequest Under = new(FogMode.Exponential, new(0.03f, 0.12f, 0.14f, 1), 0, 0, 0.28f);

    private static readonly (Stuff Stuff, string Picture, int Across, int Up, float Roughness, float Metalness)[] Made =
    [
        (Stuff.Concrete, "concrete", 10, 24, 0.85f, 0), (Stuff.Rock, "aggregate", 8, 8, 0.9f, 0), (Stuff.Hull, "hull", 8, 8, 0.55f, 0.55f),
        (Stuff.Tiles, "bright", 8, 8, 0.42f, 0), (Stuff.Plaster, "ceiling", 8, 8, 0.85f, 0), (Stuff.Hazard, "hazard", 8, 8, 0.85f, 0),
        (Stuff.Iron, "iron", 8, 8, 0.45f, 0.35f),
    ];

    /// <summary>Over the pump hall, the lower hall and the cave.</summary>
    private static readonly (Vector3 At, Vector3 Colour, float Intensity)[] Lit =
    [
        (new(2, 6.7f, 2), LampColour, 9), (new(6.3f, 6.7f, 3.2f), LampColour, 9), (new(10.2f, 6.7f, 2.4f), LampColour, 10),
        (new(13.6f, 6.7f, 2.8f), LampColour, 10), (new(17.6f, 5.2f, 3.2f), CaveColour, 9),
    ];

    /// <summary>The hill the works are cut into, about them: its middle and size.</summary>
    private static readonly (Vector3 At, Vector3 Size)[] Hill = Earth();

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Appearance gate, crate, box, pipe, lamp, earth, body, head, bar, cable, tip, arc;
    private readonly Light[] wireLights;
    private readonly RenderResource mist;
    private readonly Random flicker = new(1);
    private double sprayed;
    private ulong seed;

    public Look(IEngineContext engine)
    {
        this.engine = engine;
        List<VoxelSceneMaterialBinding> walls = [];
        foreach ((Stuff stuff, string picture, int across, int up, float roughness, float metalness) in Made)
            walls.Add(new((uint)stuff, Surface(picture, roughness, metalness, new(1f / across, 1f / up))));
        // Glass is there for the water, the crates and whoever walks into it, and nothing of it is drawn.
        walls.Add(new((uint)Stuff.Glass, Keep(engine.Graphics.CreateMaterial(
            new MaterialRequest(new(0, 0, 0, 0), default(RenderResourceReference), 1, White, Vector3.Zero, 0, false, MaterialAlphaMode.Mask, 0.5f)))));
        Walls = [.. walls];

        RenderResource foam = Data("foam"), ripples = Data("ripples");
        MaterialWater water = new(new(0.1f, 0.3f, 0.3f, 1), new(0.02f, 0.1f, 0.11f, 1), 2, 0.1f, 0.7f,
            new(0.03f, 0.02f), new(0.05f, 0.03f), new(-0.02f, 0.04f), 2, foam, ripples, Through, ClearMetres, Bends);
        Water = Clear(0.06f, 0.5f, true, water, Ripples);
        Side = Clear(0.06f, 0.5f, false, water, Ripples / 4);
        // A fall is closed all round: drawn from both sides its back would show through its front.
        Falls = Clear(0.3f, 0.8f, false, new MaterialWater(new(0.32f, 0.5f, 0.5f, 1), new(0.05f, 0.16f, 0.17f, 1), 2, 0, 1,
            default, new(0, 0.9f), new(0, 0.6f), 2, default, ripples, Through, ClearMetres, Bends), Ripples);

        gate = Block(Surface("door", 0.6f, 0.55f, Vector2.One));
        crate = Block(Surface("stripe", 0.85f, 0, Vector2.One));
        box = Block(Surface("panel", 0.85f, 0, Vector2.One));
        earth = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.13f, 0.1f, 0.075f, 1))));
        pipe = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.5f, 0.05f, 0.03f, 1))));
        body = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Sphere, false, new Color(0.9f, 0.32f, 0.03f, 1))));
        head = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Sphere, false, new Color(0.75f, 0.5f, 0.36f, 1))));
        lamp = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(1, 0.93f, 0.8f, 1))));
        bar = Block(Surface("iron", 0.45f, 0.35f, Vector2.One));
        cable = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.02f, 0.02f, 0.02f, 1))));
        tip = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.75f, 0.3f, 0.12f, 1))));
        arc = Block(Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0, 0, 0, 1), default(RenderResourceReference), 1, White, ArcColour, ArcGlow, false))));
        mist = Keep(engine.Graphics.OpenResource(new("dust.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle);

        engine.CameraView.SetSkyBackground(Keep(engine.Graphics.OpenResource(new("noon.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle));
        engine.CameraView.SetSkyLight(new(SkyLight));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1));
        engine.CameraView.SetBloom(new(BloomFrom, BloomStrength));
        // At the cable's end, and over some place it reaches.
        wireLights = [.. Enumerable.Range(0, 2).Select(at => Keep(engine.Graphics.CreateLight(WireGlow(at, Wire.End, 0))))];
        Keep(engine.Graphics.CreateLight(new(SkyId, false, 0, LightDescriptor.Hemisphere(new(0.55f, 0.65f, 0.8f), new(0.3f, 0.29f, 0.27f), 0.35f))));
        Keep(engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, new(1, 0.95f, 0.85f), 2.6f, true, Vector3.Zero,
            Vector3.Normalize(new(-0.35f, -1, -0.55f)), true, 0, 2, 0, 0, LightShadowIntent.Requested) with { ShadowResolution = SunShadowResolution })));
        for (int at = 0; at < Lit.Length; at++)
            Keep(engine.Graphics.CreateLight(new(FirstLight + (ulong)at, false, 0, new(LightKind.Point, Lit[at].Colour, Lit[at].Intensity, true,
                Lit[at].At - new Vector3(0, LampSize, 0), -Vector3.UnitY, true, LampRange, 2, 0, 0, LightShadowIntent.Requested))));
    }

    public VoxelSceneMaterialBinding[] Walls { get; }

    /// <summary>The surface of what stands or runs.</summary>
    public Material Water { get; }

    /// <summary>Its side behind the glass, seen from outside alone.</summary>
    public Material Side { get; }

    /// <summary>What falls: rougher, and its ripples run down with it.</summary>
    public Material Falls { get; }

    /// <param name="person">Whoever is seen, not looked from.</param>
    public void Publish(Works works, Crates crates, Person? person, Wire wire)
    {
        const float neck = 0.7f, crown = 0.27f;
        List<AppearanceFact> facts = [];
        VoxelPlaceSolid leaf = works.Gate;
        facts.Add(Fact(GateId, gate, leaf.Center, leaf.HalfExtents * 2 * Stands));
        if (!works.OutletOpen) facts.Add(Fact(ShutterId, gate, Plan.Outlet.Middle, Plan.Outlet.Half * 2 * Stands));
        facts.Add(Fact(PipeId, pipe, Works.MainMouth + new Vector3(0, 0.3f, 0), new(0.3f, 0.5f, 0.3f)));
        if (person?.Pose is ({ } middle, { } turn))
        {
            facts.Add(new(BodyId, false, 0, new Transform(middle, turn, new(0.44f, 1.35f, 0.34f)), body, true, RenderLayer.Scene));
            facts.Add(new(HeadId, false, 0, new Transform(middle + Vector3.Transform(new(0, neck, 0), turn), turn, new(crown)), head, true, RenderLayer.Scene));
        }
        for (int at = 0; at < Lamps; at++)
            facts.Add(Fact(FirstLamp + (ulong)at, lamp, Lit[at].At, new(LampSize * 2, LampSize / 2, LampSize * 2)) with { ShadowCasting = ShadowCasting.None });
        for (int at = 0; at < Hill.Length; at++)
            facts.Add(Fact(FirstGround + (ulong)at, earth, Hill[at].At, Hill[at].Size) with { ShadowCasting = ShadowCasting.None });
        Hang(works, wire, facts);
        ulong id = FirstCrate;
        foreach ((Transform at, _) in crates.Read())
            facts.Add(new(id, false, 0, at, id++ % 2 == 0 ? crate : box, true, RenderLayer.Scene));
        engine.Graphics.PublishSnapshot(facts.ToArray());
    }

    /// <summary>The cable, the grate's bars, and the arcs.</summary>
    private void Hang(Works works, Wire wire, List<AppearanceFact> facts)
    {
        const float thick = 0.05f, bare = 0.18f, bars = 7, barThick = 0.035f;
        float top = Plan.LowHall.Y1 * Plan.Voxel;
        facts.Add(Fact(CableId, cable, new(Wire.End.X, (top + Wire.End.Y + bare) / 2, Wire.End.Z), new(thick, top - Wire.End.Y - bare, thick)));
        facts.Add(Fact(TipId, tip, Wire.End + new Vector3(0, bare / 2, 0), new(thick / 2, bare, thick / 2)));
        VoxelPlaceSolid grate = works.Grate;
        ulong id = FirstBar;
        void Bar(Vector3 from, Vector3 size) => facts.Add(new(id++, false, 0,
            new Transform(grate.Center + Vector3.Transform(from, grate.Rotation), grate.Rotation, size), bar, true, RenderLayer.Scene));
        Vector3 half = grate.HalfExtents;
        float up = half.Y - barThick / 2;
        for (int at = 0; at < bars; at++)
            Bar(new(0, up, (at / (bars - 1) * 2 - 1) * (half.Z - barThick)), new(half.X * 2, barThick, barThick));
        foreach (float side in (float[])[-1, 1])
            Bar(new(side * (half.X - barThick), up - barThick / 2, 0), new(barThick, barThick, half.Z * 2));
        id = FirstArc;
        foreach (Transform piece in wire.Arcs)
            facts.Add(new(id++, false, 0, piece, arc, true, RenderLayer.Scene) { ShadowCasting = ShadowCasting.None });
        bool shines = wire.Glows is not null;
        engine.Graphics.UpdateLight(new(wireLights[0], WireGlow(0, Wire.End + new Vector3(0, 0.15f, 0), shines ? Flicker() : 0)));
        engine.Graphics.UpdateLight(new(wireLights[1], WireGlow(1, wire.Glows ?? Wire.End, shines ? Flicker() : 0)));
    }

    private float Flicker() => WireLightMost * (0.3f + 0.7f * flicker.NextSingle());

    private static LightRequest WireGlow(int at, Vector3 where, float intensity) => new(WireLight + (ulong)at, false, 0,
        new(LightKind.Point, ArcColour, intensity, true, where, -Vector3.UnitY, true, WireLightRange, 2, 0, 0, LightShadowIntent.Disabled));

    /// <summary>What an eye sees through: air, or water.</summary>
    public void See(bool under) => engine.CameraView.SetFog(under ? Under : default);

    /// <summary>Spray where falling water strikes, as much as there is of it and as fast as it comes.</summary>
    public void Spray(Works works, float seconds)
    {
        const double every = 1.0 / 15;
        const float leastFlow = 0.02f, dropsPerFlow = 5, mostDrops = 9, bounce = 0.22f, life = 0.7f, small = 0.05f, grown = 0.34f, over = 0.05f;
        sprayed += seconds;
        if (sprayed < every) return;
        sprayed = 0;
        foreach (PlaceWaterStream stream in engine.PlaceWater.ReadStreams(works.Place).Span)
        {
            if (!stream.Strikes || stream.Flow < leastFlow) continue;
            uint drops = (uint)Math.Clamp(1 + stream.Flow * dropsPerFlow, 1, mostDrops);
            float up = stream.Speed * bounce;
            Color white = new(0.75f, 0.85f, 0.88f, 0.4f);
            engine.Presentation.EmitParticles(new PresentationParticleDescriptor
            {
                SignalId = "flood.spray",
                Visible = true,
                Anchor = new() { Kind = PresentationAnchorKind.World, Position = stream.To + new Vector3(0, over, 0) },
                Visual = PresentationParticleVisual.Billboard,
                Sprite = mist,
                SpriteFrameCount = 1,
                SizeMode = PresentationParticleSizeMode.World,
                BurstCount = drops,
                MaxParticles = drops,
                LifetimeMinSeconds = life / 2,
                LifetimeMaxSeconds = life,
                VelocityMin = new(-up, up / 2, -up),
                VelocityMax = new(up, up * 1.5f, up),
                Acceleration = new(0, -4, 0),
                SoftnessMetres = grown / 2,
                Lit = true,
                Seed = seed++,
                SizeCurve = new PresentationParticleScalarKey[] { new(0, small), new(1, grown) },
                ColorCurve = new PresentationParticleColorKey[] { new(0, white), new(1, white with { A = 0 }) },
            });
        }
    }

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    private Material Clear(float roughness, float alpha, bool bothSides, MaterialWater water, float ripples) =>
        Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(1, 1, 1, alpha), default(RenderResourceReference), roughness, White, Vector3.Zero, 0,
            bothSides, MaterialAlphaMode.Blend, 0) with { NormalMap = water.RippleTexture, NormalScale = ripples, Water = water }));

    private static (Vector3, Vector3)[] Earth()
    {
        const float wide = 30, deep = 14, far = 40, sunk = 0.02f;
        float end = Plan.End * Plan.Voxel, right = Plan.Width * Plan.Voxel, front = Plan.Depth * Plan.Voxel;
        float top = Plan.Tank.Y0 * Plan.Voxel - sunk, yard = Plan.Yard * Plan.Voxel - sunk;
        static (Vector3, Vector3) From(Vector3 low, Vector3 high) => ((low + high) / 2, high - low);
        return
        [
            From(new(-wide, -deep, -far), new(0, top, front)), From(new(0, -deep, -far), new(end, top, 0)), From(new(0, -deep, 0), new(end, 0, front)),
            From(new(end, -deep, -far), new(right, yard, 0)), From(new(end, -deep, 0), new(right, 0, front)), From(new(right, -deep, -far), new(right + wide, yard, front)),
        ];
    }

    /// <summary>A voxel face's coordinates run in voxels, so a picture that spans several is scaled down to them.</summary>
    private Material Surface(string picture, float roughness, float metalness, Vector2 scale) =>
        Keep(engine.Graphics.CreateMaterial(new MaterialRequest(White, Picture(picture), roughness, White, Vector3.Zero, 0, false) with { Metalness = metalness, TextureScale = scale }));

    private RenderResource Picture(string name) => Keep(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);

    private RenderResource Data(string name) =>
        Keep(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, TextureWrap.Repeat, TextureColorSpace.Linear)).Handle);

    /// <summary>A cube a metre large with the whole picture on each side.</summary>
    private Appearance Block(Material material)
    {
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<uint> indices = [];
        foreach (Vector3 normal in (Vector3[])[Vector3.UnitX, -Vector3.UnitX, Vector3.UnitY, -Vector3.UnitY, Vector3.UnitZ, -Vector3.UnitZ])
        {
            uint first = (uint)positions.Count;
            Vector3 up = normal.Y != 0 ? Vector3.UnitZ : Vector3.UnitY, right = Vector3.Cross(up, normal);
            foreach (Vector2 corner in (Vector2[])[new(-1, -1), new(1, -1), new(1, 1), new(-1, 1)])
            {
                positions.Add((normal + right * corner.X + up * corner.Y) / 2);
                normals.Add(normal);
                uvs.Add(new((corner.X + 1) / 2, (1 - corner.Y) / 2));
            }
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
        MeshResource mesh = Keep(engine.Graphics.CreateMeshResource(new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), indices.ToArray(),
            new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) })));
        return Keep(engine.Graphics.CreateMeshAppearance(mesh));
    }

    private static AppearanceFact Fact(ulong id, Appearance look, Vector3 at, Vector3 size) =>
        new(id, false, 0, new Transform(at, Quaternion.Identity, size), look, true, RenderLayer.Scene);

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
