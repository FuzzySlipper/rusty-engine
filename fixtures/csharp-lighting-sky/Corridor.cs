using System.Numerics;
using Rusty.Engine;

namespace CsharpLightingSky;

/// <summary>
/// A brick corridor 64 m long under two rows of 25 hanging lanterns, each a ranged point light that
/// asks for shadows, with crates, alcoves and three figures held mid-run between them. Nothing in it
/// moves, so every capture of it is the same scene, until its lamps are told to flicker. The GPU
/// lane draws it for the many-light (clustered) path, the shadow budget, and textured voxels with a
/// skinned mesh and sprites.
/// </summary>
internal sealed class Corridor : IDisposable
{
    private const uint ChunkEdge = 8;
    private const int Width = 8, Height = 6, Length = 64;
    // The corridor stands beside the room, from x 64.
    private const long FirstChunkX = 8;
    private const uint Brick = 1, Boards = 2, Panel = 3, Crate = 4;
    // Alcoves a cell deep and two wide open in both walls every five metres.
    private const int AlcovePeriod = 5, AlcoveFrom = 3, AlcoveHeight = 3;

    private const int LanternsPerRow = 25;
    private const float LanternSpacing = 2.5f, LanternFrom = 1.75f, LanternHeight = 4.35f, LanternSize = .9f;
    private const float LeftRow = 2.6f, RightRow = 5.4f;
    private const float LampIntensity = 6, LampRange = 5, LampBelowLantern = .35f;
    private const ulong FirstLampId = 100, LanternsId = 90, FirstFigureId = 91;
    private static readonly Vector3 Origin = new(FirstChunkX * ChunkEdge, 0, 0);
    private static readonly Vector3 LanternGlow = new(1, .62f, .28f);
    private const float LanternGlowIntensity = 2.5f;
    // Most lamps burn warm; every fourth pair is coloured, so a light in the wrong cluster shows.
    private static readonly Vector3 WarmLamp = new(1, .68f, .36f);
    private static readonly Vector3[] ColouredLamps = [new(.3f, .55f, 1), new(1, .22f, .16f), new(.3f, 1, .4f)];
    private const int ColouredEvery = 4;

    // Lamps flicker as flames do, sent this often: ported from Rusty Dagger's town and tavern lamps
    // (DaggerfallSiteLighting.Flicker and Flickering, 497c3b9c408331766f6739941e0ce3d1c0169be8).
    private const double FlickerRate = 7, FlickerStep = 1 / 20d;
    // Neighbouring lamps lie far apart in the cycle.
    private const double PhaseStep = .618;
    private static readonly IndirectLightRequest Bounce = new(Origin + new Vector3(Width, Height, Length) / 2,
        new Vector3(Width, Height, Length) / 2, .5f, 2, IndirectAmbient.Floor, default);

    // Where each figure stands, which way it faces and how far through its run it is held.
    private const string FigureClip = "run";
    private const float FigureScale = .8f;
    private static readonly (Vector3 At, float Yaw, float Pose)[] Figures =
        [(new(3.3f, 1, 6.6f), 3.5f, .1f), (new(5f, 1, 12.5f), 2.7f, .45f), (new(3.4f, 1, 19), 3.3f, .8f)];
    private static readonly (int X, int Y, int Z)[] Crates =
        [(5, 1, 5), (5, 1, 6), (5, 2, 6), (2, 1, 9), (2, 1, 14), (2, 1, 24), (2, 2, 24), (5, 1, 30), (2, 1, 40), (5, 1, 48)];

    private readonly IEngineContext engine;
    private readonly SpatialSession scene;
    private readonly VoxelScenePresentation presentation;
    private readonly List<IDisposable> owned = [];
    private readonly (Light Light, LightRequest Steady)[] lamps = new (Light, LightRequest)[LanternsPerRow * 2];
    private float flicker;
    private double burnt, sent;

    internal static readonly Vector3 Eye = Origin + new Vector3(4.6f, 2.7f, 1.4f), Target = Origin + new Vector3(3.7f, 2.1f, 20);

    internal Corridor(IEngineContext engine)
    {
        this.engine = engine;
        scene = engine.Spatial.CreateSession(new(1, ChunkEdge, VoxelSurfaceMode.GreedyCubes));
        Build();
        presentation = engine.VoxelScenePresentation.ProjectScene(new(scene, new VoxelSceneMaterialBinding[]
        {
            new(Brick, Textured("brick.png")), new(Boards, Textured("boards.png")), new(Panel, Textured("panel.png")), new(Crate, Textured("crate.png")),
        }));

        SpriteBatchInstance[] lanterns = new SpriteBatchInstance[LanternsPerRow * 2];
        for (int pair = 0; pair < LanternsPerRow; pair++)
        {
            Vector3 colour = pair % ColouredEvery == ColouredEvery - 1 ? ColouredLamps[pair / ColouredEvery % ColouredLamps.Length] : WarmLamp;
            for (int side = 0; side < 2; side++)
            {
                Vector3 at = Origin + new Vector3(side == 0 ? LeftRow : RightRow, LanternHeight, LanternFrom + pair * LanternSpacing);
                int lamp = pair * 2 + side;
                lanterns[lamp] = new(at, 1, (uint)(lamp % 2));
                LightRequest steady = new(FirstLampId + (ulong)lamp, false, 0, new(LightKind.Point, colour, LampIntensity, true,
                    at - new Vector3(0, LampBelowLantern, 0), Vector3.UnitY, true, LampRange, 2, 0, 0, LightShadowIntent.Requested));
                lamps[lamp] = (Keep(engine.Graphics.CreateLight(steady)), steady);
            }
        }

        List<AppearanceFact> facts = [Fact(LanternsId, Lanterns(lanterns), Vector3.Zero, 0, 1)];
        using ContentReference body = engine.Content.OpenReference(new("body.glb"));
        RenderResource figure = Keep(engine.Animation.OpenAnimatedMeshFromContent(new(body)));
        Appearance[] looks = [.. Figures.Select(_ => Keep(engine.Animation.CreateAnimatedMeshAppearance(new(figure))))];
        for (int index = 0; index < Figures.Length; index++)
            facts.Add(Fact(FirstFigureId + (ulong)index, looks[index], Origin + Figures[index].At, Figures[index].Yaw, FigureScale));
        engine.Graphics.PublishSnapshot(facts.ToArray());
        for (int index = 0; index < Figures.Length; index++)
        {
            AnimationInstance instance = Keep(engine.Animation.CreateInstance(new(looks[index], FirstFigureId + (ulong)index)));
            engine.Animation.SetPlayback(new(instance, AnimationPlaybackKind.Sample, FigureClip, AnimationLoopMode.Repeat, 1, 1, true, 0, false, Figures[index].Pose));
        }
    }

    /// <summary>
    /// An indirect light volume over the corridor, whose lamps rise and fall by a share of their level
    /// (0 holds them steady).
    /// </summary>
    internal void Flicker(float share)
    {
        flicker = share;
        engine.CameraView.SetIndirectLight(Bounce);
        Send();
    }

    internal void Update(double seconds)
    {
        burnt += seconds;
        if (flicker == 0 || burnt - sent < FlickerStep) return;
        Send();
    }

    private void Send()
    {
        sent = burnt;
        for (int lamp = 0; lamp < lamps.Length; lamp++)
        {
            (Light light, LightRequest steady) = lamps[lamp];
            float level = LampIntensity * (1 + flicker * Flame(burnt * FlickerRate + lamp * PhaseStep));
            engine.Graphics.UpdateLight(new(light, steady with { Descriptor = steady.Descriptor with { Intensity = level } }));
        }
    }

    // Three waves that don't repeat together, from -1 to 1.
    private static float Flame(double cycles)
    {
        double t = cycles * 2 * Math.PI;
        return (float)((Math.Sin(t) + .6 * Math.Sin(2.3 * t + 1.7) + .3 * Math.Sin(5.1 * t + .4)) / 1.9);
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }

    private Material Textured(string path)
    {
        RenderResource texture = Keep(engine.Graphics.OpenResource(new(path, TextureFilter.NearestMipmapped, TextureWrap.Repeat)).Handle);
        Color white = new(1, 1, 1, 1);
        return Keep(engine.Graphics.CreateMaterial(new(white, texture, .85f, white, Vector3.Zero, 0, false)));
    }

    private Appearance Lanterns(SpriteBatchInstance[] lanterns)
    {
        RenderResource texture = Keep(engine.Graphics.OpenResource(new("lantern.png", TextureFilter.Nearest, TextureWrap.Clamp)).Handle);
        RenderResource glow = Keep(engine.Graphics.OpenResource(new("lantern-glow.png", TextureFilter.Nearest, TextureWrap.Clamp)).Handle);
        SpriteAtlas atlas = Keep(engine.Graphics.CreateSpriteAtlas(new(texture, new SpriteAtlasFrame[]
            { new(0, Vector2.Zero, new(.5f, 1), false, default), new(1, new(.5f, 0), Vector2.One, false, default) })));
        SpriteMaterialDescriptor material = new(SpriteLightingMode.Synthetic, default, default, 1, 0, SpriteAlphaMode.Mask, .5f,
            SpriteShadowPolicy.None, SpriteBlendMode.Alpha, 0, default, LanternGlow, LanternGlowIntensity, glow);
        return Keep(engine.Graphics.CreateSpriteBatch(new(atlas, lanterns, new(.5f, .5f), new(LanternSize, LanternSize),
            BillboardMode.Spherical, 0, SpriteDepthPolicy.Default, new Color(1, 1, 1, 1), material)));
    }

    private static AppearanceFact Fact(ulong id, Appearance look, Vector3 at, float yaw, float scale) =>
        new(id, false, 0, new Transform(at, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw), new Vector3(scale)), look, true, RenderLayer.Scene);

    private void Build()
    {
        const int volume = (int)(ChunkEdge * ChunkEdge * ChunkEdge);
        uint[] slots = new uint[Length / (int)ChunkEdge * volume];
        for (int z = 0; z < Length; z++)
        for (int y = 0; y < Height; y++)
        for (int x = 0; x < Width; x++)
            slots[z / (int)ChunkEdge * volume + x + (int)ChunkEdge * (y + (int)ChunkEdge * (z % (int)ChunkEdge))] = Slot(x, y, z);
        VoxelResidencyOperation[] operations = [.. Enumerable.Range(0, Length / (int)ChunkEdge).Select(chunk =>
            new VoxelResidencyOperation(VoxelResidencyOperationKind.Admit, new(FirstChunkX, 0, chunk), (uint)(chunk * volume), volume))];
        engine.Voxel.ApplyResidency(new(scene, operations, slots));
    }

    private static uint Slot(int x, int y, int z)
    {
        if (y == 0) return Boards;
        if (y == Height - 1) return Panel;
        if (x is 0 or Width - 1 || z is 0 or Length - 1) return Brick;
        bool alcove = z % AlcovePeriod >= AlcoveFrom && y <= AlcoveHeight;
        if (x is 1 or Width - 2 && !alcove) return Brick;
        return Crates.Contains((x, y, z)) ? Crate : 0;
    }

    public void Dispose()
    {
        engine.CameraView.SetIndirectLight(default);
        engine.Graphics.PublishSnapshot([]);
        presentation.Dispose();
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
        scene.Dispose();
    }
}
