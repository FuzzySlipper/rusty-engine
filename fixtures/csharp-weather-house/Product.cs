using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpWeatherHouse;

/// <summary>A cottage in the weather: turn the wind on, open its doors, shoot its roof, let it rain, and see and read what comes in and goes out.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "weather-house", Contract = "weather-house.hud.v1";
    private const double FieldOfView = 50, Near = 0.05, Far = 3000;
    private const float FlySpeed = 4, FastSpeed = 12, FogReach = 40, Breeze = 5, Gale = 10, Cloudburst = 300, ColdNight = 20, GreenWood = 40;
    private static readonly Dictionary<string, (Vector3 Eye, Vector3 Target)> Views = new()
    {
        ["wide"] = (new(10, 3.3f, 16), new(9.6f, 3.1f, 4)),
        ["rooms"] = (new(7.2f, 2.1f, 11.6f), new(7, 1.5f, 4)),
        ["lee"] = (new(20, 4.6f, 12), new(8, 2.6f, 4)),
        ["roof"] = (new(9.5f, 2.5f, 6.1f), new(8.4f, 1.3f, 3.2f)),
    };

    /// <summary>What happens in the show, by the second it happens at.</summary>
    private static readonly (double At, Action<Product> Do)[] Show =
    [
        (0, it => it.house.Burn(true)),
        (15, it => it.house.Wind = Breeze),
        (29, it => it.house.Fill(GreenWood)),
        (34, it => it.OpenDoors(true)),
        (62, it => it.OpenDoors(false)),
        (64, it => it.house.Break(Plan.Aloft)),
        (66, it => it.house.Rain = Cloudburst),
        (70, it => it.View("roof")),
    ];

    private readonly IEngineContext engine;
    private readonly Look look;
    private readonly SmokePresentation drift;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private House house;
    private Vector3 eye;
    private LookState aim;
    private double time, showAt = -1;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.1f));
        // No mist but the smoke.
        engine.CameraView.SetVolumetricFog(new(0, new(0.6f), 0.2f, 0, 0, FogReach, 1));
        look = new(engine);
        house = new(engine, look);
        drift = new(engine, house.Place);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        View("wide");
        look.Publish(house, time);
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(PointerButton.Primary)) house.Shoot(eye, Forward);
        if (keys.Pressed(KeyboardControl.KeyF)) house.Burn(!house.Burning);
        if (keys.Pressed(KeyboardControl.KeyE)) house.Wanted[0] ^= true;
        if (keys.Pressed(KeyboardControl.KeyB)) house.Wanted[1] ^= true;
        if (keys.Pressed(KeyboardControl.KeyV)) house.Wind = house.Wind == 0 ? Breeze : house.Wind < Gale ? Gale : 0;
        if (keys.Pressed(KeyboardControl.KeyT)) house.Way += MathF.PI / 4;
        if (keys.Pressed(KeyboardControl.KeyN)) house.Warmth = house.Warmth > 0 ? 0 : ColdNight;
        if (keys.Pressed(KeyboardControl.KeyP)) house.Rain = house.Rain > 0 ? 0 : Cloudburst;
        if (keys.Pressed(KeyboardControl.KeyG)) house.Fill(GreenWood);
        if (keys.Pressed(KeyboardControl.KeyM)) house.Mend();
        if (keys.Pressed(KeyboardControl.KeyH)) Play();
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        foreach ((KeyboardControl key, string view) in ViewKeys)
            if (keys.Pressed(key)) View(view);
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++)
        {
            float seconds = (float)update.Facts.FixedDeltaSeconds;
            eye += (Forward * frame.Movement.Y + Right * frame.Movement.X) * (keys.Held(KeyboardControl.ShiftLeft) ? FastSpeed : FlySpeed) * seconds;
            time += seconds;
            Cue(seconds);
            house.Step(seconds);
            drift.Update(seconds, house.Blows);
        }
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        look.Publish(house, time);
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
        hud.Dispose();
        drift.Dispose();
        house.Dispose();
        look.Dispose();
        camera.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("weather.play", Description = "Starts over and plays the show: the hearth, a breeze, a house full of smoke, both doors, a hole in the roof and a cloudburst.")]
    public string Play()
    {
        Reset();
        showAt = 0;
        return View("wide");
    }

    [DebugCommand("weather.reset", Description = "Starts over: a whole house in still, dry air, the hearth cold.")]
    public string Reset()
    {
        house.Dispose();
        house = new(engine, look);
        drift.Place = house.Place;
        showAt = -1;
        return "reset";
    }

    [DebugCommand("weather.view", Description = "Looks from a fixed place: wide, rooms, lee or roof.")]
    public string View(string name)
    {
        if (!Views.TryGetValue(name, out (Vector3 Eye, Vector3 Target) view)) return $"no view {name}";
        eye = view.Eye;
        Vector3 along = view.Target - eye;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return $"view {name}";
    }

    [DebugCommand("weather.wind", Description = "Metres a second, and the way it goes in degrees: 0 from the front door to the back, 90 towards the viewer.")]
    public string Wind(float speed, float way)
    {
        (house.Wind, house.Way) = (speed, way * MathF.PI / 180);
        return Inspect();
    }

    [DebugCommand("weather.cold", Description = "Kelvin the house is kept warmer than outside.")]
    public string Cold(float warmth)
    {
        house.Warmth = warmth;
        return Inspect();
    }

    [DebugCommand("weather.rain", Description = "Millimetres an hour.")]
    public string Rain(float millimetres)
    {
        house.Rain = millimetres;
        return Inspect();
    }

    [DebugCommand("weather.fire", Description = "Lights the hearth (true) or puts it out (false).")]
    public string Fire(bool lit)
    {
        house.Burn(lit);
        return Inspect();
    }

    [DebugCommand("weather.door", Description = "Opens a door (true) or shuts it (false): front or back.")]
    public string Door(string name, bool open)
    {
        int door = name == "front" ? 0 : name == "back" ? 1 : -1;
        if (door < 0) return $"no door {name}";
        house.Wanted[door] = open;
        return Inspect();
    }

    [DebugCommand("weather.fill", Description = "Fills both rooms with so many grams of smoke at once.")]
    public string Fill(float grams)
    {
        house.Fill(grams);
        return Inspect();
    }

    [DebugCommand("weather.breach", Description = "Shoots a hole into the roof over the back room.")]
    public string Breach() => $"{house.Break(Plan.Aloft)} voxels";

    [DebugCommand("weather.mend", Description = "Closes every hole.")]
    public string Mend()
    {
        house.Mend();
        return "mended";
    }

    [DebugCommand("weather.inspect", Description = "Read-only: each room's smoke and draught, both doors' draught, what leaves and where, the water, and what it costs.")]
    public string Inspect()
    {
        SmokeReadout all = engine.Smoke.Read(house.Place);
        PlaceWaterReadout water = engine.PlaceWater.Read(house.Place);
        VoxelPlaceReadout place = engine.VoxelPlace.Read(house.Place);
        SmokeLeaving[] leaving = engine.Smoke.ReadLeaving(house.Place).ToArray();
        string Room(string name, Box box)
        {
            SmokeRoom room = engine.Smoke.ReadRoom(new(house.Place, box.Low, box.High));
            PlaceWaterRoom wet = engine.PlaceWater.ReadRoom(new(house.Place, box.Low, box.High));
            return $"{name}: {room.Smoke:F2} g in {room.Volume:F1} m3, {room.Warmth:F1} K warm, draught {room.Flow.Length():F2} m/s, {wet.Volume * 1000:F1} l of water";
        }
        return string.Join('\n',
            $"wind {house.Blows.Length():F1} m/s, {house.Warmth:F0} K colder outside, rain {house.Rain:F0} mm/h",
            Room("hall", Plan.Hall), Room("chamber", Plan.Chamber),
            $"doors: front {engine.Smoke.Sample(house.Place, Plan.AtFront).Flow}, back {engine.Smoke.Sample(house.Place, Plan.AtBack).Flow}",
            $"leaving: {leaving.Sum(spot => spot.Smoke):F3} g/s at {leaving.Length} spots, most at {leaving.OrderByDescending(spot => spot.Smoke).FirstOrDefault().At}",
            $"smoke: {all.Smoke:F2} g = {all.SmokeAdded:F2} given - {all.SmokeVented:F2} gone out - {all.SmokeRemoved:F2} settled",
            $"cost: {all.Cells} cells, a step {all.StepMicroseconds} us, a picture of {all.DrawnCells} cells {all.DrawMicroseconds} us, load {all.Load:P2}, at rest {all.AtRest}",
            $"water: {water.Volume * 1000:F1} l, {water.Given * 1000:F1} l given, {water.Moving} moving, a step {water.StepMicroseconds} us, load {water.Load:P2}",
            $"place: {place.Reads} readings, the last {place.CellsRead} cells in {place.ReadMicroseconds} us, load {place.Load:P2}");
    }

    private static readonly (KeyboardControl, string)[] ViewKeys =
        [(KeyboardControl.Digit1, "wide"), (KeyboardControl.Digit2, "rooms"), (KeyboardControl.Digit3, "lee"), (KeyboardControl.Digit4, "roof")];

    private void OpenDoors(bool open) => (house.Wanted[0], house.Wanted[1]) = (open, open);

    private void Cue(float seconds)
    {
        if (showAt < 0) return;
        double next = showAt + seconds;
        foreach ((double at, Action<Product> act) in Show)
            if (at >= showAt && at < next) act(this);
        showAt = next;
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
        SmokeReadout all = engine.Smoke.Read(house.Place);
        PlaceWaterReadout water = engine.PlaceWater.Read(house.Place);
        float leaving = 0;
        foreach (SmokeLeaving spot in engine.Smoke.ReadLeaving(house.Place).Span) leaving += spot.Smoke;
        hudValue.Clear();
        uint root = hudValue.Object(
            ("wind", hudValue.Number(house.Blows.Length())),
            ("cold", hudValue.Number(house.Warmth)),
            ("rain", hudValue.Number(house.Rain)),
            ("front", hudValue.Number(engine.Smoke.Sample(house.Place, Plan.AtFront).Flow.X)),
            ("back", hudValue.Number(engine.Smoke.Sample(house.Place, Plan.AtBack).Flow.X)),
            ("held", hudValue.Number(all.Smoke)),
            ("leaving", hudValue.Number(leaving)),
            ("water", hudValue.Number(water.Volume * 1000)),
            ("cells", hudValue.Number(all.Cells)),
            ("step", hudValue.Number(all.StepMicroseconds / 1000.0)),
            ("load", hudValue.Number(all.Load + water.Load)));
        hudPublisher.Publish(hudValue, root);
    }
}
