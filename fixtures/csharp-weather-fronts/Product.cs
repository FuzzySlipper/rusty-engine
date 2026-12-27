using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Heightfields;
using Rusty.Engine.Input;
using Rusty.Engine.VegetationTiles;

namespace CsharpWeatherFronts;

/// <summary>A belt of rain comes over a ridge: watch the hills shape it, by day and at dawn, and read a forecast that asks the same weather.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "weather-fronts", Contract = "weather-fronts.hud.v1";
    private const double FieldOfView = 58, Near = 0.5, Far = 60_000;
    private const float FlySpeed = 60, FastSpeed = 900, LowestEye = 2;
    private const double Dawn = 6, DayLength = 24;
    /// <summary>Hours that pass in a second.</summary>
    private static readonly double[] Rates = [0, 1.0 / 3600, 0.02, 0.05, 0.2];
    private const int UsualRate = 3;
    private static readonly Vector3 GroundFog = new(0.6f, 0.65f, 0.7f);

    private const uint TileCells = 32, GroundIndex = 0, Wooded = 0, WoodsLayer = 1, WoodsSeed = 5, MaximumTrees = 400_000;
    private static readonly HeightfieldRing[] Rings = [new(12, 1_200), new(48, 7_000), new(192, 40_000)];
    private const double WoodsTile = 1536;
    private const int CommitsPerUpdate = 8;
    private const float WoodsDensity = 0.0016f, WoodsReach = 9_000, WoodsFade = 2_500;
    private static readonly Vector2 TreeSize = new(11, 21);

    /// <summary>A forecast asks this far ahead, so often; one hour of it is asked anew an update.</summary>
    private const int ForecastSteps = 48;
    private const double ForecastStep = 0.5;
    private const float RainBegins = 0.2f;

    private static readonly Dictionary<string, (Vector2 At, float Above, float Yaw, float Pitch)> Views = new()
    {
        ["front"] = (new(-15_500, 5_200), 420, 118, 1),
        ["crest"] = (new(-600, 3_000), 260, 262, -3),
        ["lee"] = (new(10_400, 900), 60, 300, 7),
        ["valley"] = (new(6_800, 9_500), 420, 165, -5),
        ["high"] = (new(-3_000, 16_000), 5_200, 25, -14),
        ["street"] = (new(8_640, -180), 3, 285, 6),
    };

    private static readonly (KeyboardControl Key, string View)[] ViewKeys =
        [(KeyboardControl.Digit1, "front"), (KeyboardControl.Digit2, "crest"), (KeyboardControl.Digit3, "lee"), (KeyboardControl.Digit4, "valley"), (KeyboardControl.Digit5, "high"), (KeyboardControl.Digit6, "street")];

    private readonly IEngineContext engine;
    private readonly Sky sky;
    private readonly Lightning lightning;
    private readonly Camera camera;
    private readonly Heightfield ground;
    private readonly HeightfieldStreamer groundStreamer;
    private readonly VegetationField woods;
    private readonly VegetationStreamer woodsStreamer;
    private readonly VegetationSprite tree;
    private readonly WeatherLandRequest land = Land.ForWeather();
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Vector3 eye;
    private LookState aim;
    private double hours = Dawn;
    private int rate = UsualRate;
    private double knownDay = double.NaN;
    private bool hills = true, shown = true;
    private float valleyFog = 1;
    private readonly float[,] forecast = new float[Land.Villages.Length, ForecastSteps];
    private int asked;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        sky = new(engine);
        lightning = new(engine);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        Color white = new(1, 1, 1, 1);
        Material paint = engine.Graphics.CreateMaterial(new(white, default, 0.95f, white, Vector3.Zero, 0, false));
        ground = engine.Heightfield.Create(new HeightfieldCreateRequest(TileCells, Rings, new[] { new HeightfieldMaterial(GroundIndex, paint) }, RenderLayer.Scene, Vector3.Zero, 1,
            HeightfieldFocus.Following(camera)));
        groundStreamer = new(engine.Heightfield, ground, new Ground(), CommitsPerUpdate);
        tree = new(engine.Graphics, engine.Graphics.OpenResource(new("conifer.png", TextureFilter.NearestMipmapped, TextureWrap.Clamp)).Handle, Vector2.Zero, Vector2.One, TreeSize, new(0.5f, 0),
            new SpriteMaterialDescriptor(SpriteLightingMode.Synthetic, default, default, 0.6f, 0, SpriteAlphaMode.Mask, 0.5f, SpriteShadowPolicy.None) with { WindBend = 0.02f, AuthoredFacing = 0.3f });
        woods = engine.Vegetation.Create(new VegetationFieldCreateRequest(default, WoodsTile, TileCells, VegetationFocus.Following(camera)));
        engine.Vegetation.SetLayer(new VegetationLayerRequest(woods, WoodsLayer, tree.Look, default(OptionalMaterial), WoodsDensity, WoodsReach) with
        {
            Grounds = VegetationLayerRequest.Ground(Wooded),
            Seed = WoodsSeed,
            Fade = WoodsFade,
            ScaleMin = 0.6f,
            ScaleMax = 1.25f,
            TintLow = new(0.55f, 0.65f, 0.55f),
            TintHigh = new(0.95f, 1, 0.8f),
            MaximumInstances = MaximumTrees,
        });
        woodsStreamer = new(engine.Vegetation, woods, new Woods());
        Material[] village = Village.Paint(engine);
        AppearanceFact[] villages = Land.Villages.Select((at, index) => new Village(engine, village, (ulong)index + 1, at.At).Fact).ToArray();
        engine.Graphics.PublishChanges(new(villages, default, ReadOnlyMemory<MeshJointAttachment>.Empty));
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);

        engine.Weather.SetLand(land);
        engine.Weather.SetFair(Fair);
        engine.Weather.Show(null, GroundFog);
        SetClock();
        View("front");
    }

    private WeatherFair Fair => WeatherFair.Mild with { Wind = new(4, 0.5f), ValleyFog = valleyFog };

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        PhysicalInputState keys = input.Physical;
        foreach ((KeyboardControl key, string view) in ViewKeys)
            if (keys.Pressed(key)) View(view);
        if (keys.Pressed(KeyboardControl.KeyT)) SetRate((rate + 1) % Rates.Length);
        if (keys.Pressed(KeyboardControl.KeyN)) Hour(Math.Floor(hours / DayLength) * DayLength + DayLength + Dawn);
        if (keys.Pressed(KeyboardControl.KeyJ)) Hour(hours + 1);
        if (keys.Pressed(KeyboardControl.KeyK)) Hour(hours - 1);
        if (keys.Pressed(KeyboardControl.KeyG)) Fog(valleyFog > 0 ? 0 : 1);
        if (keys.Pressed(KeyboardControl.KeyL)) Hills(!hills);
        if (keys.Pressed(KeyboardControl.KeyM)) Drawn(!shown);
        double seconds = update.Facts.FixedDeltaSeconds * update.Facts.AdmittedStepCount;
        hours += seconds * Rates[rate];
        float far = (keys.Held(KeyboardControl.ShiftLeft) ? FastSpeed : FlySpeed) * (float)seconds;
        eye += (Forward * frame.Movement.Y + Right * frame.Movement.X) * far;
        eye.Y = MathF.Max(eye.Y, Land.Height(eye.X, eye.Z) + LowestEye);

        double day = Math.Floor(hours / DayLength);
        if (day != knownDay)
        {
            knownDay = day;
            engine.Weather.SetFronts(Fronts.About(hours));
        }
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        sky.Show(hours, eye.Y, Here(), Rates[rate] * 3600);
        if (shown) lightning.Update(hours, seconds);
        groundStreamer.Update();
        woodsStreamer.Update();
        Foretell();
        PublishHud();
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        engine.Weather.Hide();
        hud.Dispose();
        groundStreamer.Dispose();
        ground.Dispose();
        woodsStreamer.Dispose();
        woods.Dispose();
        camera.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("fronts.view", Description = "Looks from a fixed place: front, crest, lee, valley, high or street.")]
    public string View(string name)
    {
        if (!Views.TryGetValue(name, out (Vector2 At, float Above, float Yaw, float Pitch) view)) return $"no view {name}";
        eye = Land.On(view.At, view.Above);
        aim = new(view.Yaw * MathF.PI / 180, view.Pitch * MathF.PI / 180);
        return $"view {name}";
    }

    [DebugCommand("fronts.look", Description = "Stands at x, z, so high over the ground, and looks along a bearing (0 to -z, 90 to +x) and a pitch in degrees.")]
    public string LookFrom(float x, float z, float above, float yaw, float pitch)
    {
        eye = Land.On(new(x, z), above);
        aim = new(yaw * MathF.PI / 180, pitch * MathF.PI / 180);
        return Inspect();
    }

    [DebugCommand("fronts.hour", Description = "Sets the clock, in hours from the first midnight: 6 is the first dawn, 13 has the first front over the ridge.")]
    public string Hour(double to)
    {
        hours = Math.Max(to, 0);
        SetClock();
        return Inspect();
    }

    [DebugCommand("fronts.rate", Description = "Hours that pass in a second: one of 0 (0), 1/3600 (1), 0.02 (2), 0.05 (3) and 0.2 (4).")]
    public string SetRate(int which)
    {
        rate = Math.Clamp(which, 0, Rates.Length - 1);
        SetClock();
        return Inspect();
    }

    [DebugCommand("fronts.fog", Description = "How thick the fog of a clear night grows in the valleys: 1 as it does, 0 none.")]
    public string Fog(float strength)
    {
        valleyFog = strength;
        engine.Weather.SetFair(Fair);
        engine.Weather.DrawAtOnce();
        return Inspect();
    }

    [DebugCommand("fronts.hills", Description = "Whether the weather goes over the land there is (true) or over a flat sea (false).")]
    public string Hills(bool on)
    {
        hills = on;
        engine.Weather.SetLand(hills ? land : new WeatherLandRequest(0, 0, 1, 0, 0, default));
        engine.Weather.DrawAtOnce();
        return Inspect();
    }

    [DebugCommand("fronts.drawn", Description = "Whether the scene shows the weather.")]
    public string Drawn(bool on)
    {
        shown = on;
        if (shown) engine.Weather.Show(null, GroundFog);
        else engine.Weather.Hide();
        return Inspect();
    }

    [DebugCommand("fronts.strike", Description = "Lightning in the cloud over a place now, metres from the middle.")]
    public string Strike(float x, float z)
    {
        lightning.Strike(new(x, z));
        return Inspect();
    }

    [DebugCommand("fronts.inspect", Description = "Read-only: the hour, the weather here and along a line from the plain over the ridge into its lee, the forecasts and what the weather costs.")]
    public string Inspect()
    {
        WeatherReadout read = engine.Weather.Read();
        string Line(string name, float x, float z)
        {
            WeatherAir air = engine.Weather.Ask(x, z, hours);
            return FormattableString.Invariant(
                $"{name}: rain {air.Rain:F2} mm/h ({air.RainShare:F2} of the front's), snow {air.Snow:F2}, cover {air.Cover:F2} from {air.Base:F0} to {air.Top:F0} m, fog {air.Fog:F4} to {air.FogTop:F0} m, ground {Land.Height(x, z):F0} m, wind {air.Wind.X:F1} {air.Wind.Y:F1}, {air.Temperature:F1} C, wet {air.Wet:F2}");
        }
        return string.Join('\n', new[] { FormattableString.Invariant($"hour {hours:F2}, {Rates[rate]:F4} a second, drawn {read.DrawnHours:F2} ({read.Drawn})"), Line("here", eye.X, eye.Z) }
            .Concat(Enumerable.Range(-3, 7).Select(step => Line(FormattableString.Invariant($"x {step * 3} km"), step * 3000, 0)))
            .Concat(Land.Villages.Select((village, index) => $"{village.Name}: {Said(index)}"))
            .Append(FormattableString.Invariant($"the land took {read.LandMs:F0} ms and {read.LandBytes / 1e6:F1} MB (ready: {read.LandReady}), the maps drawn {read.MapsMs:F1} ms of a worker")));
    }

    private void SetClock() => engine.Weather.SetClock(new(hours, Rates[rate]));

    private WeatherAir Here() => engine.Weather.Ask(eye.X, eye.Z, hours);

    /// <summary>One hour more of the forecast.</summary>
    private void Foretell()
    {
        asked = (asked + 1) % ForecastSteps;
        ReadOnlySpan<WeatherAir> air = engine.Weather.Ask(new(Land.Villages.Select(village => new WeatherPlace(village.At.X, village.At.Y)).ToArray(), hours + asked * ForecastStep)).Span;
        for (int village = 0; village < air.Length; village++) forecast[village, asked] = air[village].Rain;
    }

    /// <summary>When it next rains, or stops.</summary>
    private string Said(int village)
    {
        int Next(int from, bool rains)
        {
            while (from < ForecastSteps && forecast[village, from] > RainBegins != rains) from++;
            return from;
        }
        string At(int step)
        {
            double at = (hours + step * ForecastStep) % DayLength;
            return $"{(int)at:00}:{(int)(at % 1 * 60):00}";
        }
        int begins = Next(0, true), ends = Next(begins, false);
        if (begins == ForecastSteps) return "dry";
        float most = Enumerable.Range(begins, ends - begins).Max(step => forecast[village, step]);
        string until = ends == ForecastSteps ? "" : $" until {At(ends)}";
        return FormattableString.Invariant($"rain {(begins == 0 ? "now" : "from " + At(begins))}{until}, up to {most:F1} mm/h");
    }

    private Vector3 Forward => new(
        MathF.Sin(aim.YawRadians) * MathF.Cos(aim.PitchRadians), MathF.Sin(aim.PitchRadians), -MathF.Cos(aim.YawRadians) * MathF.Cos(aim.PitchRadians));

    private Vector3 Right => new(MathF.Cos(aim.YawRadians), 0, MathF.Sin(aim.YawRadians));

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(eye, eye + Forward, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, FieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private void PublishHud()
    {
        WeatherAir here = Here();
        WeatherReadout read = engine.Weather.Read();
        hudValue.Clear();
        uint root = hudValue.Object(
            ("hours", hudValue.Number(hours)),
            ("rate", hudValue.Number(Rates[rate])),
            ("rain", hudValue.Number(here.Rain)),
            ("snow", hudValue.Number(here.Snow)),
            ("share", hudValue.Number(here.RainShare)),
            ("cover", hudValue.Number(here.Cover)),
            ("base", hudValue.Number(here.Base)),
            ("fog", hudValue.Number(here.Fog)),
            ("wind", hudValue.Number(here.Wind.Length())),
            ("warm", hudValue.Number(here.Temperature)),
            ("wet", hudValue.Number(here.Wet)),
            ("maps", hudValue.Number(read.MapsMs)),
            ("said", hudValue.Array(Land.Villages.Select((village, index) => hudValue.String($"{village.Name}: {Said(index)}")).ToArray())));
        hudPublisher.Publish(hudValue, root);
    }
}
