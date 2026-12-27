using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpVoxelLandscape;

/// <summary>A voxel landscape that streams in round a rider for as far as the track goes, the world's origin moving along.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    // Rusty Wandering's: the distance from the origin at which it moves (PlayerConstants.RebaseThreshold), and
    // how far the ground is drawn whole (TerrainPresentation.CoarseBeyondMetres).
    private const double OriginReach = 1024, CoarseBeyond = 48;
    // How far out the land reaches, in metres; the Engine keeps a chunk more of what is there.
    private const double LandReach = 192;
    private const double StartX = 300, EyeHeight = 2.5, LooksAhead = 16, WalkSpeed = 6, RunSpeed = 30, RideSpeed = 20;
    private const double FieldOfView = 68, Near = 0.1, Far = 900;
    private const ulong SunId = 1, SkyLightId = 2, RiderId = 3;
    private const float SunIntensity = 3.2f, SunReach = 130, SkyIntensity = 1.1f, Haze = 0.0062f;
    private static readonly Vector3 SunTravel = Vector3.Normalize(new(0.45f, -0.72f, 0.5f)), SunColour = new(1, 0.93f, 0.82f);
    private static readonly Vector3 Above = new(0.55f, 0.68f, 0.9f), Below = new(0.34f, 0.32f, 0.26f);
    private static readonly Color HazeColour = new(0.6f, 0.7f, 0.79f, 1);
    // The light volume's box and step; it moves by whole strides, so that riding on rebakes it now and then.
    private static readonly Vector3 LightReach = new(32, 16, 32);
    private const float LightSpacing = 2, LightStride = 16;
    private const uint LightBounces = 2;

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    private readonly Soil soil;
    private readonly RenderResource sky;
    private readonly Light sun, skyLight;
    private readonly Camera camera;
    private readonly Growth growth;
    private readonly VoxelStreamer stream;
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private VoxelScenePresentation? scene;
    private LookState look;
    private double x = StartX, z = Land.TrackZ(StartX), speed;
    private long originX, originZ;
    private int moves;
    private double lastMoveMs, slowestStreamMs;
    private bool riding, lit;
    private (long X, long Y, long Z) litAt;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        session = engine.Spatial.CreateSession(new(1, Land.ChunkSize, VoxelSurfaceMode.DualContouring));
        Soil.Configure(engine, session);
        soil = new(engine);
        sky = engine.Graphics.OpenResource(new("day.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        engine.CameraView.SetSkyBackground(sky);
        engine.CameraView.SetFog(new(FogMode.ExponentialSquared, HazeColour, 0, 0, Haze));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1));
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, SunColour, SunIntensity, true,
            Vector3.Zero, SunTravel, true, SunReach, 0, 0, 0, LightShadowIntent.Requested)));
        skyLight = engine.Graphics.CreateLight(new(SkyLightId, false, 0, LightDescriptor.Hemisphere(Above, Below, SkyIntensity)));
        growth = new(engine.Graphics);
        stream = new(engine.Voxel, session, new LandSampler());
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
    }

    public void Start()
    {
        FillLand();
        scene = engine.VoxelScenePresentation.ProjectScene(new(session, soil.Bindings()));
        engine.VoxelScenePresentation.SetLevelOfDetail(new(scene, CoarseBeyond));
        growth.Grow(engine.VoxelScenePresentation, scene);
        Plant(moved: false);
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        look = input.IntegrateLook(look, frame).After;
        double passed = update.Facts.FixedDeltaSeconds * update.Facts.AdmittedStepCount;
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(KeyboardControl.KeyP)) Ride(riding ? 0 : RideSpeed);
        if (keys.Pressed(KeyboardControl.Digit1)) Go(StartX);
        if (keys.Pressed(KeyboardControl.Digit2)) Go(Land.GorgeAt - 60);
        if (keys.Pressed(KeyboardControl.Digit3)) Go(Land.HillAt - 140);
        if (keys.Pressed(KeyboardControl.KeyL)) Light(!lit);
        if (frame.Movement.LengthSquared() > 0) riding = false;
        Move(frame.Movement, keys.Held(KeyboardControl.ShiftLeft) ? RunSpeed : WalkSpeed, passed);

        bool moved = MoveOrigin();
        long started = Stopwatch.GetTimestamp();
        stream.SetCentres([Rider()]);
        if (stream.Update() || moved) engine.VoxelScenePresentation.RefreshScene(scene!);
        slowestStreamMs = Math.Max(slowestStreamMs, Stopwatch.GetElapsedTime(started).TotalMilliseconds);
        Plant(moved);
        if (lit) FollowLight(moved);
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        return ProductUpdateResult.None;
    }

    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        stream.Dispose();
        scene?.Dispose();
        growth.Dispose();
        engine.CameraView.ClearSkyBackground(default);
        camera.Dispose();
        sun.Dispose();
        skyLight.Dispose();
        soil.Dispose();
        sky.Dispose();
        session.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("land.inspect", Description = "Read-only: where the rider and the origin are, what is resident, and what the last origin move and the slowest stream update took.")]
    public string Inspect() => FormattableString.Invariant(
        $"x={x:0.0} z={z:0.0} speed={(riding ? speed : 0)} settled={stream.AllIsIn} resident={stream.Resident} made={stream.Committed} dropped={stream.Dropped} trees={growth.Trees} ")
        + FormattableString.Invariant($"origin={originX},{originZ} moves={moves} lastMoveMs={lastMoveMs:0.0} slowestStreamMs={slowestStreamMs:0.0} light={lit}");

    [DebugCommand("land.ride", Description = "Rides on along the track at this many metres a second; 0 stops, with everything round the rider there at once.")]
    public string Ride(double metresPerSecond)
    {
        (riding, speed) = (metresPerSecond > 0, metresPerSecond);
        if (riding) look = default;
        else Arrive(moved: false);
        return Inspect();
    }

    [DebugCommand("land.go", Description = "Stands on the track at this x, with everything round it there at once.")]
    public string Go(double at)
    {
        (x, z, riding, look) = (at, Land.TrackZ(at), false, default);
        Arrive(MoveOrigin());
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        (moves, lastMoveMs, slowestStreamMs) = (0, 0, 0);
        return Inspect();
    }

    [DebugCommand("land.light", Description = "Bakes bounced light from the ground round the rider, again at every 16 metres, or leaves it off.")]
    public string Light(bool on)
    {
        lit = on;
        if (on) FollowLight(moved: true);
        else engine.CameraView.SetIndirectLight(default);
        return Inspect();
    }

    private void Move(Vector2 stick, double walk, double passed)
    {
        if (riding)
        {
            x += speed * passed;
            z = Land.TrackZ(x);
            return;
        }
        (double aheadX, double aheadZ) = Ahead();
        x += (aheadX * stick.Y - aheadZ * stick.X) * walk * passed;
        z += (aheadZ * stick.Y + aheadX * stick.X) * walk * passed;
    }

    /// <summary>Moves the origin under the rider once they are too far from it, as Wandering's WorldOriginRebaser does (269733f0).</summary>
    private bool MoveOrigin()
    {
        if (Math.Abs(x - originX) < OriginReach && Math.Abs(z - originZ) < OriginReach) return false;
        long started = Stopwatch.GetTimestamp();
        long cellX = (long)Math.Floor(x), cellZ = (long)Math.Floor(z);
        WorldOriginEntityRow rider = new(RiderId, new Transform(Local(new((float)x, 0, (float)z)), Quaternion.Identity, Vector3.One),
            new WorldOriginGlobalPosition(cellX, 0, cellZ, x - cellX, 0, z - cellZ));
        using (WorldOriginPrepared prepared = engine.WorldOrigin.Prepare(new(session, cellX, 0, cellZ, new[] { rider })))
            engine.WorldOrigin.Commit(new(prepared));
        (originX, originZ) = (cellX, cellZ);
        moves++;
        lastMoveMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        return true;
    }

    private VoxelStreamCentre Rider() => new(x, 0, z, LandReach);

    private void FillLand()
    {
        stream.SetCentres([Rider()]);
        stream.FillNow();
    }

    private void Arrive(bool moved)
    {
        FillLand();
        engine.VoxelScenePresentation.RefreshScene(scene!);
        Plant(moved);
    }

    private void Plant(bool moved)
    {
        growth.Follow(stream.Came, stream.Went, Local, moved);
    }

    private void FollowLight(bool moved)
    {
        (long X, long Y, long Z) at = ((long)Math.Round(x / LightStride), (long)Math.Round(Land.Floor(x, z) / LightStride), (long)Math.Round(z / LightStride));
        if (!moved && at == litAt) return;
        litAt = at;
        engine.CameraView.SetIndirectLight(new(Local(new Vector3(at.X, at.Y, at.Z) * LightStride), LightReach, LightSpacing, LightBounces, IndirectAmbient.Sky, session));
    }

    /// <summary>A place in the world, seen from the origin as it is now.</summary>
    private Vector3 Local(Vector3 world) => new((float)(world.X - (double)originX), world.Y, (float)(world.Z - (double)originZ));

    private (double X, double Z) Ahead()
    {
        double turn = Math.Atan2(Land.TrackZ(x + LooksAhead) - Land.TrackZ(x), LooksAhead) + look.YawRadians;
        return (Math.Cos(turn), Math.Sin(turn));
    }

    private CameraDescriptor Camera()
    {
        (double aheadX, double aheadZ) = Ahead();
        double floor = Land.Floor(x, z), rise = (Land.TrackY(x + LooksAhead) - Land.TrackY(x)) / LooksAhead * 0.7;
        double up = Math.Clamp(Math.Atan(rise) + look.PitchRadians, -1.5, 1.5);
        Vector3 eye = new((float)(x - originX), (float)(floor + EyeHeight), (float)(z - originZ));
        Vector3 forward = new((float)(aheadX * Math.Cos(up)), (float)Math.Sin(up), (float)(aheadZ * Math.Cos(up)));
        CameraQueries.TryLookAtPose(eye, eye + forward, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, FieldOfView, 0, Near, Far), CameraViewports.Full);
    }
}
