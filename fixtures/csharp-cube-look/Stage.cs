using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeLook;

/// <summary>A place to look from: yaw 0 looks along -z and grows toward +x; angles in degrees.</summary>
internal sealed record View(string Name, Vector3 Eye, float Yaw, float Pitch, float FieldOfView);

/// <summary>One scene as it stands: its cubes, its lights and its air.</summary>
internal abstract class Stage : IDisposable
{
    private const ulong FirstLight = 1;

    private readonly List<IDisposable> owned = [];
    private readonly List<Action> undone = [];
    private readonly List<(string Name, Cubes Cubes)> parts = [];
    private const int FacesListed = 12;
    private ulong lights;

    protected Stage(IEngineContext engine) => Engine = engine;

    protected IEngineContext Engine { get; }

    public abstract string Name { get; }
    public abstract IReadOnlyList<View> Views { get; }
    public CubeWorld World { get; protected init; } = null!;
    /// <summary>What working the cubes out took, before the Engine had any of them.</summary>
    public double BuildMilliseconds { get; private set; }

    public virtual void Step(float seconds) => World.Step(seconds);

    public virtual void Dispose()
    {
        foreach (Action undo in undone) undo();
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
        World.Dispose();
    }

    /// <summary>What there is to draw, part by part, and what most of it is made of.</summary>
    public string Faces() => string.Join("\n", parts.Select(part =>
    {
        IReadOnlyList<(ushort Slot, long Sides)> sides = part.Cubes.OpenSides();
        return FormattableString.Invariant($"{part.Name}: {part.Cubes.Chunks.Count} chunks, {sides.Sum(entry => entry.Sides)} open sides: ")
            + string.Join(", ", sides.Take(FacesListed).Select(entry => FormattableString.Invariant($"{(Stuff)entry.Slot} {entry.Sides}")));
    }));

    /// <summary>What puts the view back as the next scene expects it.</summary>
    protected void AtEnd(Action undo) => undone.Add(undo);

    protected T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }

    protected Cubes Built(Action<Cubes> build)
    {
        long started = Stopwatch.GetTimestamp();
        Cubes cubes = new();
        build(cubes);
        BuildMilliseconds = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        parts.Add(("near", cubes));
        return cubes;
    }

    /// <summary>Ground too far off to walk on, in cubes of its own size.</summary>
    protected void Backdrop(Land land, Paints paints)
    {
        parts.Add(($"at {land.Size} m", land.Cubes));
        SpatialSession session = Keep(CubeWorld.Admit(Engine, land.Cubes, land.Size, collides: false));
        Keep(Engine.VoxelScenePresentation.ProjectScene(new(session, paints.Bindings)));
    }

    /// <summary>A sky, and the light it gives.</summary>
    protected void Sky(string picture, float light)
    {
        RenderResource sky = Keep(Engine.Graphics.OpenResource(new(picture, TextureFilter.Linear, TextureWrap.Clamp)).Handle);
        Engine.CameraView.SetSkyBackground(sky);
        Engine.CameraView.SetSkyLight(new(light));
        AtEnd(() => Engine.CameraView.SetSkyLight(new(0)));
        AtEnd(() => Engine.CameraView.ClearSkyBackground(default));
    }

    protected Light Lamp(LightDescriptor light) => Keep(Engine.Graphics.CreateLight(new(FirstLight + lights++, false, 0, light)));

    /// <summary>What light there is where no lamp and no sky reaches.</summary>
    protected Light Fill(uint color, float intensity) => Lamp(new LightDescriptor(LightKind.Ambient, Paints.Linear(color), intensity, true,
        Vector3.Zero, -Vector3.UnitY, false, 0, 0, 0, 0, LightShadowIntent.Disabled));

    protected Light Point(Vector3 at, uint color, float intensity, float range, bool shadows) =>
        Lamp(new LightDescriptor(LightKind.Point, Paints.Linear(color), intensity, true, at, -Vector3.UnitY, true, range, 2, 0, 0,
            shadows ? LightShadowIntent.Requested : LightShadowIntent.Disabled));

    protected Light Spot(Vector3 at, Vector3 toward, uint color, float intensity, float range, float angle, uint resolution) =>
        Lamp(new LightDescriptor(LightKind.Spot, Paints.Linear(color), intensity, true, at, Vector3.Normalize(toward), true, range, 2, angle, 0.8f,
            LightShadowIntent.Requested) with { ShadowResolution = resolution });

    protected Light Sun(Vector3 toward, uint color, float intensity, float range) =>
        Lamp(new LightDescriptor(LightKind.Directional, Paints.Linear(color), intensity, true, Vector3.Zero, -Vector3.Normalize(toward), true, range, 2, 0, 0,
            LightShadowIntent.Requested) with { ShadowResolution = 2048, ShadowSoft = true });
}

/// <summary>The foundry hall under its lamps.</summary>
internal sealed class HallStage : Stage
{
    private const int M = CubeWorld.PerMetre;

    public HallStage(IEngineContext engine, Paints paints, Dust dust, Relief relief) : base(engine)
    {
        Relief = relief;
        World = new(engine, Built(cubes => new Hall(cubes, relief).Build()), paints, dust, foundation: -1);
        if (relief == Relief.Rich) Debris();

        Fill(0xB4C2DC, 0.45f);
        foreach (float z in (float[])[18, 21, 24])
        foreach (float x in (float[])[14.5f, 17.5f, 20.5f])
            Spot(new(x, 3.42f, z), -Vector3.UnitY, 0xFFEBCF, 11, 7.5f, 1.35f, 1024);
        Point(new(17.5f, relief == Relief.Rich ? -0.2f : 0.3f, 21.5f), 0x6CFF3C, relief == Relief.Rich ? 1.3f : 0.9f, 4.5f, relief == Relief.Rich);
        foreach ((float x, float z) in ((float, float)[])[(17.5f, 16.7f), (17.5f, 26.3f)]) Point(new(x, 2.8f, z < 20 ? z + 0.7f : z - 0.7f), 0xFFA030, 0.9f, 2.5f, false);
        foreach ((float x, float z) in ((float, float)[])[(12.7f, 21.5f), (22.3f, 21.5f)]) Point(new(x < 15 ? x + 0.7f : x - 0.7f, 2.8f, z), 0xFFA030, 0.9f, 2.5f, false);
        // The rooms beyond, dimmer.
        foreach ((float x, float z) in ((float, float)[])[(17.5f, 13), (8.5f, 21), (26, 21), (17.5f, 30)])
            Spot(new(x, 3.42f, z), -Vector3.UnitY, 0xE8E4D8, 9, 7, 1.35f, 512);

        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.6f));
        engine.CameraView.SetBloom(new(1.8f, 0.12f));
        engine.CameraView.SetIndirectLight(new(new(17.5f, 1.4f, 21.5f), new(9, 2.4f, 10), 0.5f, 3, IndirectAmbient.Floor, default));
        AtEnd(() => engine.CameraView.SetIndirectLight(default));
    }

    public Relief Relief { get; }

    public override string Name => "hall";

    /// <summary>The first ones serve to compare it with Tales Doom's own hall, whose places these are.</summary>
    public override IReadOnlyList<View> Views { get; } =
    [
        new("middle", new(17.5f, 1.65f, 25.3f), 0, -8, 70),
        new("room", new(21.2f, 1.6f, 24.5f), -50, -6, 65),
        new("across", new(14.6f, 1.6f, 17.7f), 142, -8, 65),
        new("pillar", new(17.4f, 1.35f, 21.4f), -42, -6, 50),
        new("wall", new(17.5f, 1.5f, 20.6f), 58, -3, 60),
        new("floor", new(14.2f, 1.7f, 22.6f), 62, -32, 60),
    ];

    /// <summary>What has come off, lying as it fell.</summary>
    private void Debris()
    {
        Cubes plate = new();
        Side flat = new(plate, (0, 0, 0), (1, 0), (0, 1));
        flat.Put(0, 0, 0, 15, 20, 1, Stuff.Panel);
        flat.Rim(0, 0, 1, 15, 20, 1, 1, Stuff.Dark);
        foreach ((int u, int v) in ((int, int)[])[(2, 2), (12, 2), (2, 17), (12, 17)]) flat.Put(u, v, 1, 1, 1, 1, Stuff.Dark);
        World.Lay(plate, (15, 20, 2), new(13.75f, 0.02f, 19.05f),
            Quaternion.CreateFromAxisAngle(Vector3.UnitY, 1.35f) * Quaternion.CreateFromAxisAngle(Vector3.UnitX, -0.32f));
        Cubes pipe = new();
        new Side(pipe, (0, 0, 0), (1, 0), (0, 1)).Pipe(0, 0, 0, 34, false, 4, Stuff.Pipe);
        new Side(pipe, (0, 0, 0), (1, 0), (0, 1)).Pipe(0, 0, 0, 2, false, 5, Stuff.Rust);
        World.Lay(pipe, (34, 5, 5), new(19.0f, 0.0f, 25.2f), Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.35f));
        World.Lay(pipe, (34, 5, 5), new(19.3f, 0.0f, 25.7f), Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.12f));
    }
}

/// <summary>The pillar cave in the morning, with the sun under its roof.</summary>
internal sealed class CaveStage : Stage
{
    public CaveStage(IEngineContext engine, Paints paints, Dust dust) : base(engine)
    {
        World = new(engine, Built(cubes => new Cave(cubes).Build()), paints, dust, Cave.Foundation);
        Valley near = null!, far = null!;
        Parallel.Invoke(() => near = Valley.Near(), () => far = Valley.Far());
        Backdrop(near, paints);
        Backdrop(far, paints);

        Lamp(LightDescriptor.Hemisphere(Paints.Linear(0x8CB6F4), Paints.Linear(0xB08860), 1.7f));
        Fill(0x7F9AD4, 0.34f);
        Sun(new(0.74f, 0.46f, 0.44f), 0xFFE2B4, 6.6f, 110);
        Sky("skies/morning.png", 1.5f);
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.15f));
        engine.CameraView.SetBloom(new(1.6f, 0.10f));
        engine.CameraView.SetFog(new(FogMode.ExponentialSquared, new(0.50f, 0.64f, 0.86f, 1), 0, 0, 0.0042f));
        engine.CameraView.SetIndirectLight(new(new(20, 8, 20), new(22, 8.5f, 22), 1, 4, IndirectAmbient.Floor, default));
        AtEnd(() => engine.CameraView.SetFog(new(FogMode.Off, default, 0, 0, 0)));
        AtEnd(() => engine.CameraView.SetIndirectLight(default));
    }

    public override string Name => "cave";

    public override IReadOnlyList<View> Views { get; } =
    [
        new("shelter", new(15.0f, 6.4f, 34.0f), 20, -4, 62),
        new("sand", new(22.5f, 3.2f, 31.0f), 2, 6, 65),
        new("left", new(25.5f, 5.0f, 29.5f), -52, 2, 62),
        new("out", new(19.5f, 5.5f, 9.0f), 14, -3, 60),
    ];
}

/// <summary>The cottage on a summer afternoon.</summary>
internal sealed class CottageStage : Stage
{
    private const int PuffEvery = 14;
    private static readonly Color Smoke = new(0.62f, 0.64f, 0.68f, 0.16f);

    private readonly Vector3 chimney;
    private int steps;

    public CottageStage(IEngineContext engine, Paints paints, Dust dust) : base(engine)
    {
        House house = null!;
        World = new(engine, Built(cubes =>
        {
            Cottage cottage = new(cubes);
            cottage.Build();
            house = cottage.House;
        }), paints, dust, Cottage.Foundation);
        chimney = house.Smoke * CubeWorld.Size;
        Woods near = null!, far = null!;
        Parallel.Invoke(() => near = Woods.Near(), () => far = Woods.Far());
        Backdrop(near, paints);
        Backdrop(far, paints);

        Lamp(LightDescriptor.Hemisphere(Paints.Linear(0xACC8EC), Paints.Linear(0x8C8E54), 1.5f));
        Fill(0xA8B4A8, 0.14f);
        Sun(new(-0.62f, 0.62f, 0.52f), 0xFFE8BC, 5.2f, 120);
        Point(house.Lantern * CubeWorld.Size + new Vector3(0, 0, 0.35f), 0xFFB060, 2.2f, 5, false);
        Point(house.Hearth * CubeWorld.Size + new Vector3(-0.9f, 0.3f, 0), 0xFFA050, 9, 9, true);
        Point(house.Table * CubeWorld.Size, 0xFFC070, 3, 6, true);
        Sky("skies/summer.png", 1.2f);
        engine.CameraView.SetClouds(new CloudsRequest(0.44f, new Vector2(4, 2), 700, 420, Vector3.One) with { PixelMetres = 16, ShadeSteps = 6 });
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.1f));
        engine.CameraView.SetBloom(new(1.6f, 0.10f));
        engine.CameraView.SetFog(new(FogMode.ExponentialSquared, new(0.50f, 0.64f, 0.80f, 1), 0, 0, 0.0038f));
        engine.CameraView.SetIndirectLight(new(new(24, 6, 24), new(25, 7, 25), 1, 3, IndirectAmbient.Floor, default));
        AtEnd(() => engine.CameraView.SetFog(new(FogMode.Off, default, 0, 0, 0)));
        AtEnd(() => engine.CameraView.SetIndirectLight(default));
        AtEnd(() => engine.CameraView.SetClouds(new(0, default, 700, 420, Vector3.One)));
    }

    public override string Name => "cottage";

    public override IReadOnlyList<View> Views { get; } =
    [
        new("path", new(27.2f, 3.3f, 42.5f), -12, 7, 62),
        new("door", new(24.6f, 3.2f, 31.0f), -10, 10, 65),
        new("garden", new(10.4f, 4.6f, 33.0f), 48, 2, 62),
        new("inside", new(21.6f, 3.2f, 22.4f), 72, -6, 72),
    ];

    public override void Step(float seconds)
    {
        base.Step(seconds);
        if (steps++ % PuffEvery != 0) return;
        Engine.Presentation.EmitParticles(new PresentationParticleDescriptor
        {
            SignalId = "cube-look.smoke",
            Visible = true,
            Anchor = new() { Kind = PresentationAnchorKind.World, Position = chimney },
            Visual = PresentationParticleVisual.Cube,
            SizeMode = PresentationParticleSizeMode.World,
            BurstCount = 1,
            MaxParticles = 1,
            LifetimeMinSeconds = 5,
            LifetimeMaxSeconds = 8,
            VelocityMin = new(0.25f, 0.7f, -0.15f),
            VelocityMax = new(0.6f, 1.0f, 0.15f),
            Seed = (ulong)steps,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.18f), new(1, 0.9f) },
            ColorCurve = new PresentationParticleColorKey[] { new(0, Smoke), new(1, Smoke with { A = 0 }) },
        });
    }
}
