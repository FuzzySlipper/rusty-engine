using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpCity;

/// <summary>A dense town under a sun that turns, to walk through by day or by lamplight.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const ulong SunId = 1, SkyLightId = 2, RigId = 10;
    private const float WalkSpeed = 4, RunSpeed = 14, SkyWalkHeight = 1.7f;
    private const double FieldOfView = 68, Near = 0.1, Far = 1500;
    // The sun crosses the southern sky from six to eighteen, and turns as Dagger's does: by steps of a
    // twentieth of a degree (DaggerfallSiteLighting.Moved), one a second at this clock.
    private const float Dawn = 6, Dusk = 18, SunTilt = 0.6f, SunStepDegrees = 0.05f, DegreesPerHour = 15, DefaultClock = 12;
    private const float SunIntensity = 3.6f, SunShadowRange = 160, DaySky = 1.5f, NightSky = 0.35f;
    private const float LampsBelow = 0.12f, NoonExposure = 1, NightExposure = 1.5f;
    private static readonly Vector3 HighSun = new(1, 0.95f, 0.87f), LowSun = new(1, 0.55f, 0.28f);
    private static readonly Vector3 DayAbove = new(0.55f, 0.68f, 0.9f), DayBelow = new(0.36f, 0.33f, 0.29f);
    private static readonly Vector3 NightAbove = new(0.32f, 0.42f, 0.8f), NightBelow = new(0.12f, 0.12f, 0.18f);

    private readonly IEngineContext engine;
    private readonly RenderResource day, night;
    private readonly Camera camera;
    private readonly Light sun, skyLight;
    private readonly Town town;
    private readonly Appearance rig;
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private LookState look;
    private Vector3 eye;
    private float heading, rise;
    private double seconds, strolled;
    private bool strolling, rigShown, signsSwing = true;
    private float hour = 12, clock = DefaultClock, litHour = float.NaN;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        day = engine.Graphics.OpenResource(new("day.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        night = engine.Graphics.OpenResource(new("night.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sun = engine.Graphics.CreateLight(Sun(hour));
        skyLight = engine.Graphics.CreateLight(SkyLight(1));
        engine.CameraView.SetBloom(new(1, 0.3f));
        town = new(engine.Graphics);
        rig = town.Rig();
        engine.Graphics.PublishSnapshot(town.Still);
        See("street");
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        Light();
        Publish();
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        look = input.IntegrateLook(look, frame).After;
        float passed = (float)update.Facts.FixedDeltaSeconds * update.Facts.AdmittedStepCount;
        seconds += passed;
        hour = (hour + passed * clock / 3600) % 24;
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(KeyboardControl.Digit1)) See("street");
        if (keys.Pressed(KeyboardControl.Digit2)) See("market");
        if (keys.Pressed(KeyboardControl.Digit3)) See("roofs");
        if (keys.Pressed(KeyboardControl.KeyP)) Walk();
        if (keys.Pressed(KeyboardControl.KeyT)) Hour(LampsLit ? 12 : 22);
        if (keys.Pressed(KeyboardControl.KeyL)) Rig(!rigShown);
        if (frame.Movement.LengthSquared() > 0) strolling = false;
        Move(frame.Movement, keys.Held(KeyboardControl.ShiftLeft) ? RunSpeed : WalkSpeed, passed);
        Light();
        Publish();
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        engine.CameraView.ClearSkyBackground(default);
        town.Dispose();
        camera.Dispose();
        sun.Dispose();
        skyLight.Dispose();
        day.Dispose();
        night.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("city.inspect", Description = "Read-only: what the town is made of, the hour and where the eye is.")]
    public string Inspect() =>
        $"{town.Parts} parts in {town.Placements} placements of {town.Meshes} meshes and {town.Materials} materials, {town.Lamps} lamps, {town.SignCount} signs; "
        + $"{hour:0.00} o'clock, eye {eye}, {(strolling ? $"{strolled:0.0} of {Stroll.Seconds:0.0} s walked" : "standing")}";

    [DebugCommand("city.walk", Description = "Walks from a street through the market into a lane by itself, the same way each time.")]
    public string Walk()
    {
        (strolling, strolled, look) = (true, 0, default);
        Follow();
        return $"{Stroll.Seconds:0.0} seconds";
    }

    [DebugCommand("city.view", Description = "Stands at street, market or roofs.")]
    public string See(string place)
    {
        strolling = false;
        look = default;
        (Vector3 at, Vector3 target) = place switch
        {
            "market" => (new Vector3(-13, 2.2f, 36), new Vector3(4, 2, 0)),
            "roofs" => (new Vector3(-60, 34, 190), new Vector3(0, 0, 20)),
            _ => (new Vector3(Town.StreetX(10) - 1, SkyWalkHeight, 176), new Vector3(Town.StreetX(10), 3, 120)),
        };
        Face(at, target);
        return Inspect();
    }

    [DebugCommand("city.hour", Description = "Sets the hour, 0 to 24. The lamps are lit while the sun is low or down.")]
    public string Hour(float next)
    {
        hour = float.Clamp(next, 0, 24) % 24;
        return Inspect();
    }

    [DebugCommand("city.clock", Description = "How many times faster than a clock the day goes; 0 stops the sun.")]
    public string Clock(float rate)
    {
        clock = MathF.Max(rate, 0);
        return Inspect();
    }

    [DebugCommand("city.rig", Description = "Shows the walker's lantern, or puts it away. It is posed every update either way.")]
    public string Rig(bool shown)
    {
        rigShown = shown;
        return shown ? "shown" : "put away";
    }

    [DebugCommand("city.signs", Description = "Lets the shop signs swing, or holds them still.")]
    public string Signs(bool swing)
    {
        signsSwing = swing;
        return swing ? "swinging" : "still";
    }

    private bool LampsLit => MathF.Sin(Phase(hour) * MathF.PI) < LampsBelow || hour is < Dawn or > Dusk;

    private void Move(Vector2 stick, float speed, float passed)
    {
        if (strolling)
        {
            strolled += passed;
            Follow();
            if (strolled >= Stroll.Seconds) strolling = false;
            return;
        }
        Vector3 ahead = Along(heading + look.YawRadians), right = new(-ahead.Z, 0, ahead.X);
        eye += (ahead * stick.Y + right * stick.X) * speed * passed;
    }

    private void Follow()
    {
        (Vector3 at, Vector3 target) = Stroll.At(strolled);
        Face(at, target);
    }

    private void Face(Vector3 at, Vector3 target)
    {
        Vector3 along = target - at;
        (eye, heading, rise) = (at, MathF.Atan2(along.X, along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
    }

    /// <summary>
    /// The signs, and the lantern in the walker's hand, which is posed though it is put away, as Dagger's
    /// held weapon is (DaggerfallHeldViewmodel.AppendFacts, 0ae7711cad61e1d9e77c8d48fa83547c99e1281e).
    /// </summary>
    private void Publish()
    {
        float bob = MathF.Sin((float)(seconds % 1) * MathF.Tau) * 0.01f;
        List<AppearanceFact> moving = [.. signsSwing || litHour is float.NaN ? town.Signs(seconds) : [],
            new(RigId, false, 0, new Transform(new(0.28f, -0.2f + bob, -0.6f), Quaternion.Identity, Vector3.One), rig, rigShown, RenderLayer.Viewmodel)];
        engine.Graphics.PublishChanges(new(moving.ToArray(), ReadOnlyMemory<ulong>.Empty, ReadOnlyMemory<MeshJointAttachment>.Empty));
    }

    private void Light()
    {
        if (MathF.Abs(hour - litHour) * DegreesPerHour < SunStepDegrees) return;
        litHour = hour;
        float height = hour is < Dawn or > Dusk ? 0 : MathF.Sin(Phase(hour) * MathF.PI), bright = float.Clamp(height * 4, 0, 1);
        engine.Graphics.UpdateLight(new(sun, Sun(hour)));
        engine.Graphics.UpdateLight(new(skyLight, SkyLight(bright)));
        engine.CameraView.SetSkyBackgroundBlend(new(day, night, 1 - bright));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, float.Lerp(NightExposure, NoonExposure, bright)));
        town.Light(LampsLit);
    }

    private static float Phase(float hour) => (hour - Dawn) / (Dusk - Dawn);

    private static LightRequest Sun(float hour)
    {
        float turn = Phase(hour) * MathF.PI, height = MathF.Sin(turn);
        bool up = hour is > Dawn and < Dusk && height > 0.01f;
        Vector3 toward = up ? Vector3.Normalize(new(MathF.Cos(turn), height * MathF.Cos(SunTilt), height * MathF.Sin(SunTilt))) : Vector3.UnitY;
        return new(SunId, false, 0, new LightDescriptor(LightKind.Directional, Vector3.Lerp(LowSun, HighSun, float.Clamp(height * 3, 0, 1)),
            SunIntensity * float.Clamp(height * 5, 0, 1), up, Vector3.Zero, -toward, true, SunShadowRange, 0, 0, 0, LightShadowIntent.Requested));
    }

    private static LightRequest SkyLight(float bright) => new(SkyLightId, false, 0,
        LightDescriptor.Hemisphere(Vector3.Lerp(NightAbove, DayAbove, bright), Vector3.Lerp(NightBelow, DayBelow, bright), float.Lerp(NightSky, DaySky, bright)));

    private CameraDescriptor Camera()
    {
        float up = float.Clamp(rise + look.PitchRadians, -1.5f, 1.5f);
        Vector3 forward = Along(heading + look.YawRadians) * MathF.Cos(up) + Vector3.UnitY * MathF.Sin(up);
        CameraQueries.TryLookAtPose(eye, eye + forward, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, FieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    /// <summary>The level way a heading points: from +z toward +x.</summary>
    private static Vector3 Along(float heading) => new(MathF.Sin(heading), 0, MathF.Cos(heading));
}
