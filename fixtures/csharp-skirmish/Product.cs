using System.Globalization;
using System.Numerics;
using CsharpForest;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpSkirmish;

/// <summary>Two lines, a battery and a camp behind them: powder smoke as it hangs over a field, and each common particle effect with what causes it.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "skirmish", Contract = "skirmish.hud.v1";
    private const double Near = 0.05, Far = 6_000;
    private const float WideView = 55, FarView = 26, RiderView = 42, WalkSpeed = 3.5f, RunSpeed = 14, EyeHeight = 1.65f;
    private const uint EyeStirrer = 1, RunnerStirrer = 2;
    private const float StormSeconds = 4, StormDeep = 7;
    private const float BodyRadius = 0.5f, BodyPush = 0.8f, BodyClear = 0.9f;
    private const ulong SunId = 1, CampLights = 10, FlashLights = 20, CampEmitters = 100, StormEmitter = 110;
    private const ulong RedIds = 1_000, BlueIds = 2_000, GunIds = 3_000, CampIds = 4_000, RunnerId = 5_000;
    private const int Files = 120;
    private const string RiderName = "rider";
    private const float BlueZ = -95, RunnerPace = 5, RunnerHalfWay = 34, RunnerZ = -3.4f, DefaultWind = 1.3f, DefaultToward = 60;
    private static readonly Dictionary<string, (Func<Vector3> Eye, Func<Vector3> Target, float View)> Views = new()
    {
        ["behind"] = (() => Land.Point(-9, 8, 2.6), () => Land.Point(2, -40, 2.5), WideView),
        ["ranks"] = (() => Land.Point(3.2, 2.1, EyeHeight), () => Land.Point(9, -30, 1.8), WideView),
        ["flank"] = (() => Land.Point(-52, -11, 2.3), () => Land.Point(0, -2, 3), WideView),
        ["front"] = (() => Land.Point(-26, -42, 2.1), () => Land.Point(2, 0, 3), WideView),
        ["within"] = (() => Land.Point(4, -2.6, EyeHeight), () => Land.Point(30, -9, 1.8), WideView),
        ["battery"] = (() => Land.Point(36, 24, 5), () => Land.Point(78, -4, 3), WideView),
        ["gun"] = (() => Land.Point(42, 5.5, 1.7), () => Land.Point(51.5, -5, 2.2), WideView),
        ["far"] = (() => Land.Point(-600, -780, 60), () => Land.Point(30, -30, 6), FarView),
        ["above"] = (() => Land.Point(-70, 62, 48), () => Land.Point(20, -25, 0), WideView),
        ["smithy"] = (() => Camp.Forge + new Vector3(2.6f, 1.6f, -4.2f), () => Camp.Forge + new Vector3(0, 1, 0), WideView),
        ["wall"] = (() => Camp.Wall + new Vector3(-3.4f, 1.6f, 3.6f), () => Camp.Wall + new Vector3(0, 0.8f, 0), WideView),
        ["trough"] = (() => Camp.Trough + new Vector3(-1.4f, 1.45f, 2.5f), () => Camp.Trough + new Vector3(0, 0.7f, 0), WideView),
        ["oak"] = (() => Camp.Oak + new Vector3(13.5f, 1.3f, -3.5f), () => Camp.Oak + new Vector3(3, 2, -2), WideView),
        [RiderName] = (() => Land.Point(Camp.RideCentre.X, Camp.RideCentre.Y, 1.7f), () => Land.Point(Camp.RideCentre.X, Camp.RideCentre.Y - 5, 1.2f), RiderView),
        ["run"] = (() => Land.Point(-6, -13, 3.4), () => Land.Point(0, -3, 1.2), WideView),
    };
    private static readonly (KeyboardControl Key, string View)[] ViewKeys =
    [
        (KeyboardControl.Digit1, "behind"), (KeyboardControl.Digit2, "ranks"), (KeyboardControl.Digit3, "flank"), (KeyboardControl.Digit4, "battery"),
        (KeyboardControl.Digit5, "far"), (KeyboardControl.Digit6, "smithy"), (KeyboardControl.Digit7, "wall"), (KeyboardControl.Digit8, "oak"), (KeyboardControl.Digit9, RiderName),
    ];

    private readonly IEngineContext engine;
    private readonly Camera camera;
    private readonly Scenery scenery;
    private readonly Look look;
    private readonly Powder powder;
    private readonly Line red, blue;
    private readonly Battery battery;
    private readonly Camp camp;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Vector3 eye, walked;
    private LookState aim;
    private float field = WideView, wind, toward;
    private double time, run;
    private bool runs, follows;
    private ulong seed = 9_000_000;
    private ReadOnlyMemory<PowderSmokeCloud> kept;
    private PresentationEmitter? storm;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        View("behind");
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        engine.RendererSettings.Set(engine.RendererSettings.Read().Requested with { Antialiasing = Antialiasing.Temporal });
        scenery = new(engine, camera, SunId);
        look = new(engine);
        powder = new(engine, FlashLights);
        red = new(look, powder, Stuff.Red, RedIds, Files, 0, 0, false, BlueZ);
        blue = new(look, powder, Stuff.Blue, BlueIds, Files, 6, BlueZ, true, 0);
        battery = new(look, powder, GunIds, BlueZ);
        camp = new(engine, look, CampIds, CampLights, CampEmitters);
        Wind(DefaultWind, DefaultToward);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        look.Publish();
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        Choose();
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++)
        {
            float seconds = (float)update.Facts.FixedDeltaSeconds;
            time += seconds;
            Walk(frame, seconds);
            red.Step(time);
            blue.Step(time);
            battery.Step(time);
            camp.Step(seconds);
            Run(seconds);
            powder.Step(seconds);
        }
        if (follows) Look(eye, camp.Rider + Vector3.UnitY);
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        scenery.Update();
        look.Publish();
        PublishHud();
        return ProductUpdateResult.None;
    }

    private void Choose()
    {
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(KeyboardControl.KeyF)) Volley();
        if (keys.Pressed(KeyboardControl.KeyG)) Guns();
        if (keys.Pressed(KeyboardControl.KeyB)) Battle(true);
        if (keys.Pressed(KeyboardControl.KeyC)) Battle(false);
        if (keys.Pressed(KeyboardControl.KeyR)) Runner(!runs);
        if (keys.Pressed(KeyboardControl.KeyX)) Clear();
        if (keys.Pressed(PointerButton.Primary)) Shoot();
        if (keys.Pressed(KeyboardControl.ArrowDown)) Wind(MathF.Max(wind - 0.5f, 0), toward);
        if (keys.Pressed(KeyboardControl.ArrowUp)) Wind(wind + 0.5f, toward);
        foreach ((KeyboardControl key, string view) in ViewKeys)
            if (keys.Pressed(key)) View(view);
    }

    private void Walk(FpsInputFrame frame, float seconds)
    {
        Vector3 ahead = Vector3.Normalize(new(Forward.X, 0, Forward.Z)), right = new(-ahead.Z, 0, ahead.X);
        Vector3 velocity = (ahead * frame.Movement.Y + right * frame.Movement.X) * (frame.SprintHeld ? RunSpeed : WalkSpeed);
        if (velocity != Vector3.Zero)
        {
            // A place to look from may be off the ground; who walks is on it.
            eye += velocity * seconds;
            eye = Land.Point(eye.X, eye.Z, EyeHeight);
            field = WideView;
            follows = false;
        }
        walked = velocity;
        engine.CameraView.SetFogStirrer(new(EyeStirrer, eye, velocity, BodyRadius, BodyPush, BodyClear * 0.3f, 0));
    }

    /// <summary>Somebody runs along the front of the line and back, through its smoke.</summary>
    private void Run(float seconds)
    {
        if (!runs) return;
        double before = run;
        run += RunnerPace * seconds;
        double along = run % (4 * RunnerHalfWay);
        bool back = along >= 2 * RunnerHalfWay;
        float x = (float)(back ? 3 * RunnerHalfWay - along : along - RunnerHalfWay);
        Vector3 at = Land.Point(x, RunnerZ);
        look.Put(RunnerId, look.Man(Stuff.White, Math.Floor(run / 0.95) % 2 == 0 ? Pose.StridesLeft : Pose.StridesRight), at, back ? MathF.PI / 2 : -MathF.PI / 2);
        engine.CameraView.SetFogStirrer(new(RunnerStirrer, at + Vector3.UnitY, new Vector3(back ? -RunnerPace : RunnerPace, 0, 0), BodyRadius + 0.2f, BodyPush, BodyClear, 0));
        if (Camp.Steps(before, run)) engine.Presentation.EmitParticles(ParticleEffects.Footfall(at, ++seed));
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        storm?.Dispose();
        hud.Dispose();
        camp.Dispose();
        powder.Dispose();
        scenery.Dispose();
        camera.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("skirmish.view", Description = "Looks from a fixed place: behind, ranks, flank, front, within, battery, gun, far, above, run, smithy, wall, trough, oak or rider.")]
    public string View(string name)
    {
        if (!Views.TryGetValue(name, out (Func<Vector3> Eye, Func<Vector3> Target, float View) view)) return $"the views are {string.Join(", ", Views.Keys)}";
        Look(view.Eye(), view.Target());
        field = view.View;
        follows = name == RiderName;
        return $"view {name}";
    }

    [DebugCommand("skirmish.place", Description = "Puts the eye at x y z metres, looking at x y z.")]
    public string Place(float x, float y, float z, float targetX, float targetY, float targetZ)
    {
        Look(new(x, y, z), new(targetX, targetY, targetZ));
        follows = false;
        field = WideView;
        return $"eye {eye}";
    }

    [DebugCommand("skirmish.volley", Description = "The red line fires one volley from each rank, the first in two and a half seconds.")]
    public string Volley()
    {
        red.Begin(time, 2.5, false);
        return "make ready";
    }

    [DebugCommand("skirmish.guns", Description = "The battery fires once, gun after gun.")]
    public string Guns()
    {
        battery.Begin(time, 1, false);
        return "guns";
    }

    [DebugCommand("skirmish.battle", Description = "Both lines and the battery fire on and on (true) or cease (false).")]
    public string Battle(bool on)
    {
        if (on)
        {
            red.Begin(time, 2.5, true);
            blue.Begin(time, 6.5, true);
            battery.Begin(time, 4, true);
        }
        else
        {
            red.Cease();
            blue.Cease();
            battery.Cease();
        }
        return on ? "fire at will" : "cease fire";
    }

    [DebugCommand("skirmish.runner", Description = "Somebody runs along the front of the red line, through the smoke (true), or not (false).")]
    public string Runner(bool on)
    {
        if (runs && !on)
        {
            engine.CameraView.RemoveFogStirrer(new(RunnerStirrer));
            look.Take(RunnerId);
        }
        runs = on;
        return on ? "running" : "standing";
    }

    [DebugCommand("skirmish.shoot", Description = "One musket shot from the eye the way it looks.")]
    public string Shoot()
    {
        Vector3 right = Vector3.Normalize(Vector3.Cross(Forward, Vector3.UnitY));
        powder.Fire(eye + Forward * 1.3f + right * 0.18f - Vector3.UnitY * 0.12f, Forward, Powder.MusketGrams, 0.85f, true);
        return "shot";
    }

    [DebugCommand("skirmish.wind", Description = "The wind in metres per second at two metres, and the way it blows in degrees clockwise from north.")]
    public string Wind(float metresPerSecond, float towardDegrees)
    {
        (wind, toward) = (metresPerSecond, towardDegrees);
        (float east, float north) = MathF.SinCos(toward * MathF.PI / 180);
        engine.CameraView.SetWind(new(new Vector2(east, -north), wind / 3, 0.35f));
        return $"wind {wind} m/s toward {toward}";
    }

    [DebugCommand("skirmish.sun", Description = "Degrees of the sun over the horizon and clockwise from north.")]
    public string Sun(float height, float azimuth)
    {
        scenery.SetSun(height, azimuth);
        return $"sun {height} {azimuth}";
    }

    [DebugCommand("skirmish.look", Description = "How the smoke looks: billows 0 to 1 (0: plain, below 0: none), and whether it is drawn at all.")]
    public string Smoke(float billows, bool drawn)
    {
        engine.PowderSmoke.SetLook(new PowderSmokeLook(default, 0, billows, !drawn));
        return $"billows {billows} drawn {drawn}";
    }

    [DebugCommand("skirmish.clear", Description = "Takes all smoke away.")]
    public string Clear()
    {
        engine.PowderSmoke.Clear();
        return "clear";
    }

    [DebugCommand("skirmish.keep", Description = "Keeps the smoke as it is, as a save would, for skirmish.put.")]
    public string Keep()
    {
        kept = engine.PowderSmoke.Read();
        return $"{kept.Length} clouds";
    }

    [DebugCommand("skirmish.put", Description = "Puts the smoke that was kept in place of all there is.")]
    public string Put()
    {
        engine.PowderSmoke.Restore(new PowderSmokeCloudsRequest(kept));
        return $"{kept.Length} clouds";
    }

    [DebugCommand("skirmish.storm", Description = "Keeps so many puffs of dust in the air before the eye, each so many metres across: what particles cost where they fill the view. 0 ends it.")]
    public string Storm(uint puffs, float metres)
    {
        storm?.Dispose();
        storm = null;
        if (puffs == 0) return "over";
        PresentationAnchor ahead = new() { Kind = PresentationAnchorKind.World, Position = eye + Forward * StormDeep };
        PresentationParticleDescriptor dust = ParticleEffects.Trail(ahead, ++seed, metres, puffs / StormSeconds);
        storm = engine.Presentation.CreateEmitter(dust with
        {
            LogicalId = StormEmitter,
            MaxParticles = puffs + puffs / 4,
            LifetimeMinSeconds = StormSeconds,
            LifetimeMaxSeconds = StormSeconds,
            Motion = dust.Motion with { SpawnHalfExtents = new(StormDeep, StormDeep / 3, StormDeep), SpawnBall = false },
        });
        return $"{puffs} puffs of {metres} m";
    }

    [DebugCommand("skirmish.inspect", Description = "Read-only: the smoke's clouds, the powder burnt, and how much is seen of the other line from the eye and from the red line.")]
    public string Inspect()
    {
        ReadOnlySpan<PowderSmokeCloud> clouds = engine.PowderSmoke.Read().Span;
        float hides = 0;
        foreach (PowderSmokeCloud cloud in clouds) hides += cloud.Hides;
        return string.Create(CultureInfo.InvariantCulture,
            $"time={time:F1} clouds={clouds.Length} hides={hides:F0}m2 burnt={powder.Burnt / 1000:F2}kg wind={wind:F1}@{toward:F0} eyeSees={Sees(eye):P1} lineSees={Sees(Land.Point(0, 0, EyeHeight)):P1} walked={walked.Length():F1}");
    }

    /// <summary>The share of the other line's light that gets here through the smoke.</summary>
    private float Sees(Vector3 from) => engine.PowderSmoke.ReadAlong(from, Land.Point(6, BlueZ, EyeHeight));

    private void Look(Vector3 from, Vector3 to)
    {
        eye = from;
        Vector3 along = to - from;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
    }

    private Vector3 Forward => new(
        MathF.Sin(aim.YawRadians) * MathF.Cos(aim.PitchRadians), MathF.Sin(aim.PitchRadians), -MathF.Cos(aim.YawRadians) * MathF.Cos(aim.PitchRadians));

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(eye, eye + Forward, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, field, 0, Near, Far), CameraViewports.Full);
    }

    private void PublishHud()
    {
        hudValue.Clear();
        uint root = hudValue.Object(
            ("clouds", hudValue.Number(engine.PowderSmoke.Read().Length)),
            ("burnt", hudValue.Number(powder.Burnt / 1000)),
            ("wind", hudValue.Number(wind)),
            ("eye", hudValue.Number(Sees(eye))),
            ("line", hudValue.Number(Sees(Land.Point(0, 0, EyeHeight)))));
        hudPublisher.Publish(hudValue, root);
    }
}
