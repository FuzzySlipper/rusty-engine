using System.Numerics;
using CsharpCity;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpTownsfolk;

/// <summary>A town full of people drawn as Gaussian splats, by day or by lamplight.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const ulong SunId = 1, SkyLightId = 2;
    private const float WalkSpeed = 4, RunSpeed = 14;
    private const double FieldOfView = 60, Near = 0.1, Far = 900;
    private const float SunReach = 120, NightExposure = 1.5f;
    private static readonly Vector3 SunTravel = Vector3.Normalize(new(-0.5f, -0.75f, -0.45f));
    private static readonly (Vector3 Colour, float Sun, Vector3 Above, Vector3 Below, float Sky) Day = (new(1, 0.94f, 0.84f), 3.2f, new(0.55f, 0.68f, 0.9f), new(0.36f, 0.33f, 0.29f), 1.3f);
    private static readonly (Vector3 Colour, float Sun, Vector3 Above, Vector3 Below, float Sky) Night = (new(0.5f, 0.6f, 1), 0, new(0.32f, 0.42f, 0.8f), new(0.12f, 0.12f, 0.18f), 0.4f);

    private readonly IEngineContext engine;
    private readonly RenderResource day, night;
    private readonly Camera camera;
    private readonly Light sun, skyLight;
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Town town;
    private Crowd crowd;
    private LookState look;
    private Vector3 eye;
    private float heading, rise;
    private double seconds, strolled;
    private bool strolling, row, dark, away;
    /// <summary>The preparation batch that the town, entered again, is shown after.</summary>
    private ulong? opening;
    private int visits = 1;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        day = engine.Graphics.OpenResource(new("day.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        night = engine.Graphics.OpenResource(new("night.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sun = engine.Graphics.CreateLight(Sun());
        skyLight = engine.Graphics.CreateLight(SkyLight());
        (town, crowd) = Open(false);
        engine.Graphics.PublishSnapshot(town.Still);
        See("market");
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        Dark(false);
    }

    public void Start() => Publish();

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        look = input.IntegrateLook(look, frame).After;
        float passed = (float)update.Facts.FixedDeltaSeconds * update.Facts.AdmittedStepCount;
        seconds += passed;
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(KeyboardControl.Digit1)) See("market");
        if (keys.Pressed(KeyboardControl.Digit2)) See("row");
        if (keys.Pressed(KeyboardControl.Digit3)) See("far");
        if (keys.Pressed(KeyboardControl.KeyP)) Walk();
        if (keys.Pressed(KeyboardControl.KeyT)) Dark(!dark);
        if (keys.Pressed(KeyboardControl.KeyL)) _ = away ? Enter() : Leave();
        if (away) return ProductUpdateResult.None;
        if (keys.Pressed(KeyboardControl.KeyG)) Finish((crowd.Finish.Grid + 2) % 6);
        if (keys.Pressed(KeyboardControl.KeyC)) People(crowd.Count >= Crowd.Most ? 16 : crowd.Count * 2);
        if (frame.Movement.LengthSquared() > 0) strolling = false;
        Move(frame.Movement, keys.Held(KeyboardControl.ShiftLeft) ? RunSpeed : WalkSpeed, passed);
        if (opening <= engine.Graphics.ReadResourcePreparation().CompletedBatch) Show();
        Publish();
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        return ProductUpdateResult.None;
    }

    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        Leave();
        engine.CameraView.ClearSkyBackground(default);
        camera.Dispose();
        sun.Dispose();
        skyLight.Dispose();
        day.Dispose();
        night.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("folk.inspect", Description = "Read-only: how many people there are, how many are near enough to exist, how often one arrived, and how they are drawn.")]
    public string Inspect() =>
        $"{crowd.Here} of {crowd.Count} people here, {crowd.Arrived} arrivals; {crowd.Finish}; {(dark ? "night" : "day")}, {(away ? "away" : opening is not null ? "opening" : $"visit {visits}")}, eye {eye}, "
        + (strolling ? $"{strolled:0.0} of {Stroll.Seconds:0.0} s walked" : "standing");

    [DebugCommand("folk.leave", Description = "Leaves the town: its people, houses, lamps and textures are all let go.")]
    public string Leave()
    {
        if (away) return "already away";
        (away, opening) = (true, null);
        engine.Graphics.PublishSnapshot([]);
        crowd.Dispose();
        town.Dispose();
        return $"left after {visits} visits";
    }

    [DebugCommand("folk.enter", Description = "Comes back to the town: all of it is opened again off the update, and shown once it is ready.")]
    public string Enter()
    {
        if (!away) return "already here";
        int count = crowd.Count;
        Finish finish = crowd.Finish;
        (town, crowd) = Open(true);
        crowd.Resize(count);
        crowd.Look(finish);
        town.Light(dark);
        (away, opening) = (false, engine.Graphics.ReadResourcePreparation().LastBatch);
        return $"opening for visit {visits + 1}";
    }

    [DebugCommand("folk.count", Description = "How many people the town has, up to 256. Half of them stand in the market, half walk.")]
    public string People(int count)
    {
        if (away) return "away";
        crowd.Resize(count);
        return Inspect();
    }

    [DebugCommand("folk.grid", Description = "Draws the people on blocks of this many pixels, 0 to 16; 0 is smooth.")]
    public string Finish(uint pixels)
    {
        if (away) return "away";
        crowd.Look(crowd.Finish with { Grid = Math.Min(pixels, 16) });
        return Inspect();
    }

    [DebugCommand("folk.lit", Description = "Lights the people by the world's lights, or draws them as they were painted.")]
    public string Lit(bool lit)
    {
        if (away) return "away";
        crowd.Look(crowd.Finish with { Lit = lit });
        return Inspect();
    }

    [DebugCommand("folk.night", Description = "Night under the lamps, or day.")]
    public string Dark(bool next)
    {
        dark = next;
        engine.Graphics.UpdateLight(new(sun, Sun()));
        engine.Graphics.UpdateLight(new(skyLight, SkyLight()));
        engine.CameraView.SetSkyBackground(dark ? night : day);
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, dark ? NightExposure : 1));
        if (!away) town.Light(dark);
        return Inspect();
    }

    [DebugCommand("folk.view", Description = "Stands at market, far, or row: the six figures side by side.")]
    public string See(string place)
    {
        (strolling, row, look) = (false, place == "row", default);
        (Vector3 at, Vector3 target) = place switch
        {
            "row" => (new Vector3(Town.StreetX(10), 1.35f, Crowd.RowZ + 4.2f), new Vector3(Town.StreetX(10), 0.95f, Crowd.RowZ)),
            "far" => (new Vector3(6, 9, 42), new Vector3(1, 0, 0)),
            _ => (new Vector3(4, 1.7f, 32), new Vector3(2, 1.4f, 10)),
        };
        Face(at, target);
        return place;
    }

    [DebugCommand("folk.walk", Description = "Walks through the town and away from the market by itself, the same way each time.")]
    public string Walk()
    {
        (strolling, strolled, row, look) = (true, 0, false, default);
        Follow();
        return $"{Stroll.Seconds:0.0} seconds";
    }

    private (Town, Crowd) Open(bool deferred) => (new(engine.Graphics, deferred), new(engine, deferred));

    private void Show()
    {
        (opening, visits) = (null, visits + 1);
        engine.Graphics.PublishSnapshot(town.Still);
    }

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

    private void Publish()
    {
        if (away || opening is not null) return;
        List<AppearanceFact> facts = [.. town.Signs(seconds)];
        List<ulong> gone = [];
        crowd.Follow(seconds, eye, row, facts, gone);
        if (facts.Count + gone.Count > 0) engine.Graphics.PublishChanges(new(facts.ToArray(), gone.ToArray(), ReadOnlyMemory<MeshJointAttachment>.Empty));
    }

    private LightRequest Sun() => new(SunId, false, 0, new LightDescriptor(LightKind.Directional, dark ? Night.Colour : Day.Colour, dark ? Night.Sun : Day.Sun, !dark,
        Vector3.Zero, SunTravel, true, SunReach, 0, 0, 0, LightShadowIntent.Requested));

    private LightRequest SkyLight()
    {
        var sky = dark ? Night : Day;
        return new(SkyLightId, false, 0, LightDescriptor.Hemisphere(sky.Above, sky.Below, sky.Sky));
    }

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
