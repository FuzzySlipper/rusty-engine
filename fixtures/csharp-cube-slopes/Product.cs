using System.Globalization;
using System.Numerics;
using CsharpCubeObjects;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpCubeSlopes;

/// <summary>How the cubes of a thing are drawn.</summary>
internal enum Way
{
    Cubes,
    MarchingCubes,
    DualContouring,
    Slopes,
}

/// <summary>
/// A trial (#13405): things of small cubes as plain cubes, as the smooth surfaces there are, and with the slopes their author
/// chose, side by side on a floor, to look at, to shoot at, and to time many of.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const float Floor = 0.125f, Tile = 0.0625f, ShotImpulse = 10, ShotEnergy = 350, Reach = 40, CornerShade = 0.55f;
    private const int Edge = 32, FloorChunks = 10;
    private const double Near = 0.04, Far = 200;
    private static readonly string[] Models = ["kennel", "chest", "barrel", "chair"];

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Paints paints, carved;
    private readonly SpatialSession session;
    private readonly Dictionary<Way, SpatialSession> smooth = [];
    private readonly VoxelBodyPresentation drawn;
    private bool relief;
    private readonly DynamicsWorld world;
    private readonly VoxelUpkeep kept;
    private readonly CubeObjects things;
    private readonly Dictionary<string, CubeObjectKind> kinds = [];
    private readonly List<VoxelBody> surfaces = [];
    private readonly Camera camera;
    private (Vector3 Eye, Vector3 Target, float FieldOfView) view = (new(0, 1, 3), new(0, 0.5f, 0), 40);

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        paints = Keep(new Paints(engine, cuts: false));
        carved = Keep(new Paints(engine));
        engine.RendererSettings.Set(engine.RendererSettings.Read().Requested with
        {
            Antialiasing = Antialiasing.Temporal,
            AmbientOcclusion = AmbientOcclusionMode.ScreenSpace,
            AmbientOcclusionStrength = 1,
            AmbientOcclusionRadius = 0.2f,
            OcclusionCulling = true,
            SteadySunShadows = true,
        });
        Shine();
        session = Keep(engine.Spatial.CreateSession(new(Tile, Edge, VoxelSurfaceMode.GreedyCubes)));
        engine.Voxel.ApplyResidency(Ground(session));
        foreach ((Way way, VoxelSurfaceMode mode) in new[] { (Way.MarchingCubes, VoxelSurfaceMode.MarchingCubes), (Way.DualContouring, VoxelSurfaceMode.DualContouring) })
            smooth[way] = Keep(engine.Spatial.CreateSession(new(Tile, Edge, mode)));
        VoxelScenePresentation scene = Keep(engine.VoxelScenePresentation.ProjectScene(new(session, paints.Bindings)));
        drawn = Keep(engine.VoxelBodies.CreatePresentation(Look()));
        world = Keep(engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0))));
        engine.Dynamics.BindWorldCollision(new(world, session));
        MatterTable matters = Palette.Matter();
        kept = Keep(new VoxelUpkeep(engine, session, world)
        {
            Scene = scene,
            Drawn = drawn,
            Rules = new() { Ground = new[] { VoxelBodySceneRegion.Below(1) }, Weights = matters.Weights, Knocks = matters.Knocks },
        });
        things = Keep(new CubeObjects(engine, session, world, kept));
        foreach (string name in Models.SelectMany(name => new[] { name, name + "_plain" }))
            kinds[name] = things.Open($"objects/{name}.cubeobject", Palette.Slot);
        camera = Keep(engine.CameraView.CreateCamera(Camera()));
        engine.CameraView.SetActiveCamera(camera);
        Compare("chair", "MarchingCubes");
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        kept.Follow();
        things.Follow();
        if (update.Facts.AdmittedStepCount > 0)
            engine.Dynamics.StepWithReactions(new(world, (float)update.Facts.FixedDeltaSeconds, update.Facts.AdmittedStepCount, default, default));
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        Clear();
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("slopes.compare", Description = "One model as plain cubes, as a smooth surface (MarchingCubes or DualContouring), and with its slopes, from left to right.")]
    public string Compare(string model, string smoothly)
    {
        Clear();
        float apart = model switch { "chair" => 0.72f, "barrel" => 0.8f, "kennel" => 0.95f, _ => 1.2f };
        Way[] ways = [Way.Cubes, Enum.Parse<Way>(smoothly), Way.Slopes];
        for (int at = 0; at < ways.Length; at++) Put(model, ways[at], new((at - 1) * apart, Floor, 0), Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.6f));
        return Inspect();
    }

    [DebugCommand("slopes.only", Description = "One model alone, drawn one way (Cubes, MarchingCubes, DualContouring or Slopes), turned by some radians.")]
    public string Only(string model, string way, float turn)
    {
        Clear();
        Put(model, Enum.Parse<Way>(way), new(0, Floor, 0), Quaternion.CreateFromAxisAngle(Vector3.UnitY, turn));
        return Inspect();
    }

    [DebugCommand("slopes.many", Description = "So many rows of so many of all the models, drawn one way, to time them.")]
    public string Many(string way, int rows, int each, float apart)
    {
        Clear();
        for (int z = 0; z < rows; z++)
            for (int x = 0; x < each; x++)
                Put(Models[(x + z) % Models.Length], Enum.Parse<Way>(way), new((x - (each - 1) / 2f) * apart, Floor, -z * apart), Quaternion.CreateFromAxisAngle(Vector3.UnitY, 0.6f + x + 2 * z));
        return Inspect();
    }

    [DebugCommand("slopes.view", Description = "Looks from a point at another, in metres, with a field of view in degrees.")]
    public string See(float x, float y, float z, float atX, float atY, float atZ, float fieldOfView)
    {
        view = (new(x, y, z), new(atX, atY, atZ), fieldOfView);
        return "";
    }

    [DebugCommand("slopes.shoot", Description = "Shoots from where one looks at a point in metres.")]
    public string Shoot(float x, float y, float z)
    {
        Vector3 along = Vector3.Normalize(new Vector3(x, y, z) - view.Eye);
        DynamicsRayHit hit = engine.Dynamics.CastRay(new(world, view.Eye, along, Reach));
        if (!hit.Hit || hit.VoxelBody == default) return "nothing";
        kept.Strike(hit, along * ShotImpulse, ShotEnergy);
        return things.Find(hit.VoxelBody)?.Kind.Name ?? "?";
    }

    [DebugCommand("slopes.relief", Description = "Whether the surfaces are cut (cube relief). A smooth surface has none.")]
    public string Relief(bool on)
    {
        relief = on;
        engine.VoxelBodies.UpdatePresentation(new(drawn, Look()));
        return Inspect();
    }

    [DebugCommand("slopes.inspect", Description = "Read-only: the bodies there are, and how they are drawn.")]
    public string Inspect()
    {
        VoxelBodyPresentationReadout read = engine.VoxelBodies.ReadPresentation(drawn);
        return string.Create(CultureInfo.InvariantCulture, $"{things.All.Count} things in {kept.Bodies.Count} bodies, {surfaces.Count} surfaces; {read.BodyCount} drawn, {read.MeshedCount} as meshes, {read.WaitingCount} waiting");
    }

    private VoxelBodyPresentationCreateRequest Look() =>
        new VoxelBodyPresentationCreateRequest((relief ? carved : paints).Bindings) with { Drawing = VoxelBodyDrawing.Meshes, CornerOcclusion = CornerShade };

    private void Put(string model, Way way, Vector3 at, Quaternion turn)
    {
        CubeObject placed = things.Place(kinds[way == Way.Slopes ? model : model + "_plain"], at, turn);
        if (!smooth.TryGetValue(way, out SpatialSession? with)) return;
        foreach (LooseVoxelBody body in placed.Bodies.ToArray())
        {
            VoxelBody surface = engine.VoxelBodies.Create(Padded(engine.VoxelBodies.Read(body.Body), engine.VoxelBodies.ReadCells(body.Body).ToArray(), with));
            engine.VoxelBodies.Show(new(drawn, surface));
            surfaces.Add(surface);
        }
        things.Remove(placed);
    }

    /// <summary>The body again with an empty cell around it, where its surface goes.</summary>
    private static VoxelBodyCreateRequest Padded(VoxelBodyReadout body, VoxelBodyCellValue[] cells, SpatialSession with)
    {
        (int wide, int high, int deep) = ((int)body.Size.X, (int)body.Size.Y, (int)body.Size.Z);
        (int across, int up) = (wide + 2, high + 2);
        uint[] slots = new uint[across * up * (deep + 2)], states = new uint[slots.Length];
        for (int z = 0; z < deep; z++)
            for (int y = 0; y < high; y++)
                for (int x = 0; x < wide; x++)
                {
                    int to = x + 1 + across * (y + 1 + up * (z + 1));
                    VoxelBodyCellValue cell = cells[x + wide * (y + high * z)];
                    (slots[to], states[to]) = (cell.MaterialSlot, cell.State);
                }
        Transform at = body.Transform;
        Vector3 corner = at.Translation - Vector3.Transform(new((float)body.CellSize), at.Rotation);
        return new(new((uint)across, (uint)up, (uint)deep + 2), body.CellSize, new(corner, at.Rotation, Vector3.One), slots, states, default, default, default, with, default, default);
    }

    private void Clear()
    {
        foreach (CubeObject placed in things.All.ToArray()) things.Remove(placed);
        foreach (LooseVoxelBody left in kept.Bodies.ToArray()) kept.Release(left.Body)?.Body.Dispose();
        foreach (VoxelBody surface in surfaces) surface.Dispose();
        surfaces.Clear();
    }

    /// <summary>A floor of plaster two voxels thick.</summary>
    private static VoxelResidencyTransaction Ground(SpatialSession session)
    {
        const int cells = Edge * Edge * Edge;
        uint[] slots = new uint[cells];
        Array.Fill(slots, 0u);
        for (int z = 0; z < Edge; z++)
            for (int y = 0; y < (int)(Floor / Tile); y++)
                for (int x = 0; x < Edge; x++) slots[x + Edge * (y + Edge * z)] = Palette.Slot("plaster");
        List<VoxelResidencyOperation> operations = [];
        for (int z = -2 * FloorChunks; z < FloorChunks; z++)
            for (int x = -FloorChunks; x < FloorChunks; x++) operations.Add(new(VoxelResidencyOperationKind.Admit, new(x, 0, z), 0, cells));
        return new(session, operations.ToArray(), slots);
    }

    private void Shine()
    {
        engine.CameraView.SetSkyBackground(Keep(engine.Graphics.OpenResource(new("dusk.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle));
        engine.CameraView.SetSkyLight(new(0.9f));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.2f));
        LightDescriptor sun = new LightDescriptor(LightKind.Directional, Paints.Linear(0xFFE2C0), 7, true, Vector3.Zero, -Vector3.Normalize(new(-0.62f, 0.75f, 0.5f)), true, 30, 2, 0, 0,
            LightShadowIntent.Requested) with { ShadowResolution = 4096, ShadowSoft = true };
        Keep(engine.Graphics.CreateLight(new(1, false, 0, sun)));
        Keep(engine.Graphics.CreateLight(new(2, false, 0, new(LightKind.Ambient, Paints.Linear(0xB8C0D8), 0.35f, true, Vector3.Zero, -Vector3.UnitY, false, 0, 0, 0, 0, LightShadowIntent.Disabled))));
    }

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(view.Eye, view.Target, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, view.FieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
