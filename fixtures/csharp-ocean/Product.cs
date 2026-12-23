using System.Numerics;
using System.Text.Json;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpOcean;

/// <summary>
/// A sea off a beach, with a ship on it whose open hold lies below the waterline. Buoys stand on the heights gameplay samples, white above their waterline and red
/// below it, so the drawn sea shows at once whether it is the one the product was told about.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const ulong Seed = 12;
    private const float OpenDepth = 40;
    private const float ChangeSeconds = 20;
    // The beach: ground that rises along z from the open bed to a dune, over this many samples.
    private const uint Samples = 65;
    private const float Spacing = 8;
    private const float DuneHeight = 4;
    private const float CalmAtShore = 0.5f;
    private static readonly Vector2 Corner = new(-Spacing * (Samples - 1) / 2, 0);
    private const float SandTileMetres = 4;
    // The buoys, out to sea and into the shallows.
    private static readonly Vector2[] Buoys =
        [new(-9, -40), new(4, -52), new(18, -80), new(-30, -100), new(8, 60), new(-14, 200), new(10, 330), new(-6, 410)];
    private const float BuoyWidth = 1.1f, BuoyAbove = 1.6f, BuoyBelow = 0.9f;
    // The sun, low enough for a path of light on the water.
    private static readonly Vector3 SunTravel = Vector3.Normalize(new(0.45f, -0.42f, 0.8f));
    private static readonly Vector3 SunColor = new(1, 0.93f, 0.82f);
    private const float SunIntensity = 3.2f, SkyIntensity = 1, Exposure = 1.25f;
    private static readonly AtmosphereRequest Air =
        new(0, 0, default, 0, 0.6f, 0.5f) { SunRadiance = 60 };
    private const float FieldOfView = 60, EyeHeight = 2.6f, LensHeight = 0.05f;
    private const ulong SunId = 1, GroundId = 2, ShipId = 3, FirstBuoyId = 10;
    // The ship, across the swell off the deck camera, and the eyes that look at it and out of its hold.
    private static readonly Vector3 Mooring = new(26, 0, -62), Alongside = new(-14, 5, 13), InTheHold = new(0, -0.85f, -5.5f), OverTheBow = new(0, 0.35f, 9);
    private const float ShipHeading = 2.2f;

    private readonly IEngineContext engine;
    private readonly Camera camera;
    private readonly Appearance ground;
    private readonly Appearance[] buoys;
    private readonly Ocean ocean;
    private readonly Ship ship;
    private OceanPreset sea = OceanPreset.OpenSwell;
    private OceanLook look;
    private string view = "deck";
    private bool shown = true;
    private OceanSample underEye;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        Color white = new(1, 1, 1, 1);
        RenderResource sky = engine.Graphics.OpenResource(new("sky.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        RenderResource sandTexture = engine.Graphics.OpenResource(new("sand.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle;
        engine.CameraView.SetSkyBackground(sky);
        engine.CameraView.SetSkyLight(new(SkyIntensity));
        engine.CameraView.SetAtmosphere(Air);
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, Exposure));
        engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, SunColor, SunIntensity, true,
            Vector3.Zero, SunTravel, false, 0, 0, 0, 0, LightShadowIntent.Requested)));

        Material sand = engine.Graphics.CreateMaterial(new(white, sandTexture, 0.95f, white, Vector3.Zero, 0, false));
        Material topside = engine.Graphics.CreateMaterial(new(new Color(0.85f, 0.85f, 0.82f, 1), default, 0.5f, white, Vector3.Zero, 0, false));
        Material antifouling = engine.Graphics.CreateMaterial(new(new Color(0.6f, 0.05f, 0.03f, 1), default, 0.6f, white, Vector3.Zero, 0, false));
        float[] bed = Beach();
        ground = engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(Ground(bed, sand)));
        MeshResource buoy = engine.Graphics.CreateMeshResource(Buoy(topside, antifouling));
        buoys = Buoys.Select(_ => engine.Graphics.CreateMeshAppearance(buoy)).ToArray();

        ocean = engine.Ocean.Create(new OceanCreateRequest(Seed, OpenDepth, engine.Ocean.PresetConditions(sea)));
        engine.Ocean.SetCoast(new OceanCoastRequest(ocean, Corner, Spacing, Samples, Samples, bed, Shelter()));
        look = engine.Ocean.PresetLook(OceanWater.Temperate);
        engine.Ocean.Show(ocean, look);

        Material wood = engine.Graphics.CreateMaterial(new(new Color(0.36f, 0.2f, 0.1f, 1), default, 0.75f, white, Vector3.Zero, 0, false));
        ship = new Ship(engine, ocean, ShipId, Mooring, Quaternion.CreateFromAxisAngle(Vector3.UnitY, ShipHeading), wood);

        camera = engine.CameraView.CreateCamera(Look(new(0, EyeHeight, 0), new(0, 0, -50)));
        engine.CameraView.SetActiveCamera(camera);
        engine.Graphics.PublishChanges(new(new[] { Fact(GroundId, ground, Vector3.Zero) }, ReadOnlyMemory<ulong>.Empty,
            ReadOnlyMemory<MeshJointAttachment>.Empty));
    }

    public void Start() { }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        AppearanceFact hull = ship.Sail((float)update.Facts.FixedDeltaSeconds, update.Facts.AdmittedStepCount);
        (Vector3 eye, Vector3 target, bool rides) = view switch
        {
            "ship" => (ship.Transform.Translation + Alongside, ship.Transform.Translation, false),
            "hold" => (ship.Place(InTheHold), ship.Place(OverTheBow), false),
            "high" => (new Vector3(0, 28, 20), new Vector3(0, 0, -120), false),
            "shore" => (new Vector3(-46, 7, 432), new Vector3(20, 0, 350), false),
            "lens" => (new Vector3(0, LensHeight, 0), new Vector3(-3, 0.2f, -50), false),
            "under" => (new Vector3(0, -5, -30), new Vector3(3, -2, -52), false),
            _ => (new Vector3(0, EyeHeight, 0), new Vector3(0, 0.6f, -50), true),
        };
        // One batch: the water at every buoy, and under the camera.
        Vector3[] points = [.. Buoys.Select(at => new Vector3(at.X, 0, at.Y)), eye];
        ReadOnlySpan<OceanSample> water = engine.Ocean.Sample(new OceanSampleRequest(ocean, points, 0)).Span;
        AppearanceFact[] facts = new AppearanceFact[Buoys.Length + 1];
        facts[^1] = hull;
        for (int i = 0; i < Buoys.Length; i++)
        {
            facts[i] = Fact(FirstBuoyId + (ulong)i, buoys[i], points[i] with { Y = MathF.Max(water[i].Surface, water[i].Bed + BuoyBelow) });
        }
        underEye = water[^1];
        if (rides) eye.Y += underEye.Surface;
        engine.Graphics.PublishChanges(new(facts, ReadOnlyMemory<ulong>.Empty, ReadOnlyMemory<MeshJointAttachment>.Empty));
        engine.CameraView.UpdateCamera(new(camera, Look(eye, target)));
        return ProductUpdateResult.None;
    }

    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }
    public void Dispose()
    {
        ship.Dispose();
        ocean.Dispose();
    }

    private static CameraDescriptor Look(Vector3 eye, Vector3 target)
    {
        CameraQueries.TryLookAtPose(eye, target, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, FieldOfView, 0, 0.1, 20_000), CameraViewports.Full);
    }

    private static AppearanceFact Fact(ulong id, Appearance appearance, Vector3 position) =>
        new(id, false, 0, new Transform(position, Quaternion.Identity, Vector3.One), appearance, true, RenderLayer.Scene);

    /// <summary>The ground: the open bed at z 0, rising ever more gently to the shallows and then to the dune.</summary>
    private static float[] Beach()
    {
        float[] bed = new float[Samples * Samples];
        for (uint z = 0; z < Samples; z++)
        {
            float inshore = z / (float)(Samples - 1);
            for (uint x = 0; x < Samples; x++)
            {
                float bar = 0.6f * MathF.Sin(x * 0.35f) * inshore;
                bed[z * Samples + x] = float.Lerp(-OpenDepth, DuneHeight, MathF.Sqrt(inshore)) + bar;
            }
        }
        return bed;
    }

    private static float[] Shelter()
    {
        float[] shelter = new float[Samples * Samples];
        for (uint i = 0; i < shelter.Length; i++) shelter[i] = CalmAtShore * (i / Samples) / (Samples - 1);
        return shelter;
    }

    private static MeshResourceCreateRequest Ground(float[] bed, Material sand)
    {
        Vector3[] positions = new Vector3[bed.Length], normals = new Vector3[bed.Length];
        Vector2[] uvs = new Vector2[bed.Length];
        List<uint> indices = [];
        float At(uint x, uint z) => bed[Math.Min(z, Samples - 1) * Samples + Math.Min(x, Samples - 1)];
        for (uint z = 0; z < Samples; z++)
        for (uint x = 0; x < Samples; x++)
        {
            uint i = z * Samples + x;
            positions[i] = new(Corner.X + x * Spacing, bed[i], Corner.Y + z * Spacing);
            uvs[i] = new Vector2(x, z) * Spacing / SandTileMetres;
            normals[i] = Vector3.Normalize(new(At(x == 0 ? 0 : x - 1, z) - At(x + 1, z), 2 * Spacing, At(x, z == 0 ? 0 : z - 1) - At(x, z + 1)));
            if (x + 1 < Samples && z + 1 < Samples) indices.AddRange([i, i + Samples, i + 1, i + 1, i + Samples, i + Samples + 1]);
        }
        return new(positions, normals, uvs, indices.ToArray(), new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, sand) });
    }

    /// <summary>A post with its waterline at y 0: one material above it and one below.</summary>
    private static MeshResourceCreateRequest Buoy(Material above, Material below)
    {
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<uint> indices = [];
        void Face(Vector3 normal, Vector3 a, Vector3 b, Vector3 c, Vector3 d)
        {
            uint first = (uint)positions.Count;
            positions.AddRange([a, b, c, d]);
            normals.AddRange([normal, normal, normal, normal]);
            uvs.AddRange([new(0, 1), new(1, 1), new(1, 0), new(0, 0)]);
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
        const float w = BuoyWidth / 2;
        void Sides(float low, float high)
        {
            foreach (Vector3 n in (Vector3[])[Vector3.UnitX, -Vector3.UnitX, Vector3.UnitZ, -Vector3.UnitZ])
            {
                Vector3 right = Vector3.Cross(Vector3.UnitY, n) * w, face = n * w;
                Face(n, face - right + new Vector3(0, low, 0), face + right + new Vector3(0, low, 0),
                    face + right + new Vector3(0, high, 0), face - right + new Vector3(0, high, 0));
            }
        }
        Sides(0, BuoyAbove);
        Face(Vector3.UnitY, new(-w, BuoyAbove, w), new(w, BuoyAbove, w), new(w, BuoyAbove, -w), new(-w, BuoyAbove, -w));
        uint split = (uint)indices.Count;
        Sides(-BuoyBelow, 0);
        Face(-Vector3.UnitY, new(-w, -BuoyBelow, -w), new(w, -BuoyBelow, -w), new(w, -BuoyBelow, w), new(-w, -BuoyBelow, w));
        return new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), indices.ToArray(),
            new MeshGroup[] { new(0, 0, split), new(1, split, (uint)indices.Count - split) },
            new MeshMaterialBinding[] { new(0, above), new(1, below) });
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("ocean.inspect", Description = "Read-only: the sea's state, the water under the camera, the view, and why the renderer draws no sea if it does not.")]
    public string Inspect()
    {
        OceanReadout now = engine.Ocean.Read(ocean);
        return JsonSerializer.Serialize(new
        {
            sea = sea.ToString(),
            view,
            shown,
            now.SignificantHeight,
            now.Change,
            underEye = new { underEye.Surface, underEye.Submerged, underEye.Dry, underEye.Time },
        });
    }

    [DebugCommand("ocean.view", Description = "Where the camera stands: deck (riding the waves), high, shore, lens (half under), under, ship or hold (in the ship, below the sea).")]
    public string View(string next)
    {
        if (next is not ("deck" or "high" or "shore" or "lens" or "under" or "ship" or "hold")) return "the view is deck, high, shore, lens, under, ship or hold";
        view = next;
        return Inspect();
    }

    [DebugCommand("ocean.sea", Description = "Brings up another sea over 20 seconds: ShelteredBay, OpenSwell or RoughSea.")]
    public string Sea(OceanPreset next)
    {
        sea = next;
        engine.Ocean.SetConditions(ocean, engine.Ocean.PresetConditions(next), ChangeSeconds);
        return Inspect();
    }

    [DebugCommand("ocean.water", Description = "The water's look: Temperate, Tropical or Silty, with foam at 0 (none), 1 (a real sea's) or more.")]
    public string Water(OceanWater water, float foam)
    {
        look = engine.Ocean.PresetLook(water) with { Foam = foam };
        if (shown) engine.Ocean.Show(ocean, look);
        return Inspect();
    }

    [DebugCommand("ocean.show", Description = "Draws the sea (true) or hides it (false); the buoys float on either way.")]
    public string Show(bool show)
    {
        shown = show;
        if (show) engine.Ocean.Show(ocean, look);
        else engine.Ocean.Hide(ocean);
        return Inspect();
    }
}
