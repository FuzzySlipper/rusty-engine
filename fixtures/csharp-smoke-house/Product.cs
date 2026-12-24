using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpSmokeHouse;

/// <summary>A house to fill with smoke: light the fire, open the door, shoot the wall, and see and read where it all goes.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "smoke-house", Contract = "smoke-house.hud.v1";
    private const double FieldOfView = 55, Near = 0.05, Far = 100;
    private const float FlySpeed = 3, FastSpeed = 9, FogReach = 30;
    private const uint EyeStirrer = 1;
    private const float EyeRadius = 0.45f, EyePush = 0.7f, EyeClear = 0.15f;
    private static readonly Dictionary<string, (Vector3 Eye, Vector3 Target)> Views = new()
    {
        ["wide"] = (new(9.4f, 7.2f, 11f), new(5.5f, 0.6f, 3.2f)),
        ["room"] = (new(0.7f, 1.7f, 3.7f), new(4.2f, 1.4f, 1.6f)),
        ["passage"] = (new(6.05f, 1.6f, 0.5f), new(4.5f, 1.45f, 3.6f)),
        ["exit"] = (new(11.2f, 1.6f, 5.5f), new(5.2f, 1.7f, 5.3f)),
    };

    /// <summary>What happens in the show, by the second it happens at.</summary>
    private static readonly (double At, Action<House> Do)[] Show =
    [
        (2, house => house.Burn(true)),
        (22, house => house.OpenDoor(true)),
        (36, house => house.OpenDoor(false)),
        (46, house => house.Shoot(new(6, 2.3f, 1.2f), -Vector3.UnitX)),
        (46.4, house => house.Shoot(new(6, 2.1f, 1.5f), -Vector3.UnitX)),
        (46.8, house => house.Shoot(new(6, 0.8f, 1.3f), -Vector3.UnitX)),
        (62, house => house.Burn(false)),
        (64, house => house.VentOpen = true),
        (64, house => house.OpenDoor(true)),
    ];

    private readonly IEngineContext engine;
    private readonly Look look;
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
        engine.CameraView.SetBackgroundColor(new(new Color(0.012f, 0.015f, 0.022f, 1)));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.1f));
        // No mist but the smoke.
        engine.CameraView.SetVolumetricFog(new(0, new(0.6f), 0.2f, 0, 0, FogReach, 1));
        look = new(engine);
        house = new(engine, look.Walls);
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
        if (keys.Pressed(KeyboardControl.KeyE)) house.OpenDoor(!house.DoorWanted);
        if (keys.Pressed(KeyboardControl.KeyV)) house.VentOpen = !house.VentOpen;
        if (keys.Pressed(KeyboardControl.KeyG)) Grenade();
        if (keys.Pressed(KeyboardControl.KeyM)) house.Mend();
        if (keys.Pressed(KeyboardControl.KeyH)) Play();
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        foreach ((KeyboardControl key, string view) in ViewKeys)
            if (keys.Pressed(key)) View(view);
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++)
        {
            float seconds = (float)update.Facts.FixedDeltaSeconds;
            float speed = keys.Held(KeyboardControl.ShiftLeft) ? FastSpeed : FlySpeed;
            Vector3 velocity = (Forward * frame.Movement.Y + Right * frame.Movement.X) * speed;
            eye += velocity * seconds;
            // Whoever goes through the smoke stirs what is seen of it.
            engine.CameraView.SetFogStirrer(new(EyeStirrer, eye, velocity, EyeRadius, EyePush, EyeClear, 0));
            time += seconds;
            Cue(seconds);
            house.Step(seconds);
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
        house.Dispose();
        look.Dispose();
        camera.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("smokehouse.play", Description = "Starts over and plays the show: the fire, the door, three shots through the metal wall, and airing.")]
    public string Play()
    {
        Reset();
        showAt = 0;
        return View("wide");
    }

    [DebugCommand("smokehouse.reset", Description = "Starts over: a whole house, clean air, the fire out.")]
    public string Reset()
    {
        house.Dispose();
        house = new(engine, look.Walls);
        showAt = -1;
        return "reset";
    }

    [DebugCommand("smokehouse.view", Description = "Looks from a fixed place: wide, room, passage or exit.")]
    public string View(string name)
    {
        if (!Views.TryGetValue(name, out (Vector3 Eye, Vector3 Target) view)) return $"no view {name}";
        eye = view.Eye;
        Vector3 along = view.Target - eye;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return $"view {name}";
    }

    [DebugCommand("smokehouse.fire", Description = "Lights the fire (true) or puts it out (false).")]
    public string Fire(bool lit)
    {
        house.Burn(lit);
        return Inspect();
    }

    [DebugCommand("smokehouse.door", Description = "Opens the door (true) or shuts it (false).")]
    public string Door(bool open)
    {
        house.OpenDoor(open);
        return Inspect();
    }

    [DebugCommand("smokehouse.vent", Description = "Opens the shutter high in the room's outer wall (true) or shuts it (false).")]
    public string Vent(bool open)
    {
        house.VentOpen = open;
        return Inspect();
    }

    [DebugCommand("smokehouse.shoot", Description = "Shoots a hole into the partition from the passage, at height y and depth z in metres.")]
    public string Shoot(float y, float z) => $"{house.Shoot(new(Plan.Passage.High.X - 0.2f, y, z), -Vector3.UnitX)} voxels";

    [DebugCommand("smokehouse.grenade", Description = "Puts 40 g of cold smoke into a cubic metre ahead of the eye.")]
    public string Grenade()
    {
        const float grams = 40, ahead = 1.5f, half = 0.5f;
        engine.Smoke.Puff(house.Place, new(eye + Forward * ahead, new(half), grams, 0));
        return Inspect();
    }

    [DebugCommand("smokehouse.inspect", Description = "Read-only: the smoke and heat of the room, the passage and the way to the lamp, both sides' warmth of the wall, the totals and what it costs.")]
    public string Inspect()
    {
        SmokeReadout all = engine.Smoke.Read(house.Place);
        VoxelPlaceReadout place = engine.VoxelPlace.Read(house.Place);
        string Room(string name, Box box)
        {
            SmokeRoom room = engine.Smoke.ReadRoom(new(house.Place, box.Low, box.High));
            return $"{name}: {room.Smoke:F2} g in {room.Volume:F1} m3, {room.Warmth:F1} K over the outside, {room.Warmest:F1} at most, draught {room.Flow.Length():F2} m/s, {room.Fastest:F2} at most";
        }
        float Wall(int z) => engine.Smoke.Sample(house.Place, Plan.Partition.Middle with { Y = 2.4f, Z = z * Plan.Voxel }).Warmth;
        return string.Join('\n',
            Room("room", Plan.Room), Room("passage", Plan.Passage), Room("bend", Plan.Bend),
            $"wall: metal {Wall(6):F1} K, board {Wall(32):F1} K",
            $"smoke: {all.Smoke:F3} g = {all.SmokeAdded:F3} given - {all.SmokeVented:F3} gone out - {all.SmokeRemoved:F3} settled",
            $"cost: {all.Cells} cells, a step {all.StepMicroseconds} us, a picture of {all.DrawnCells} cells {all.DrawMicroseconds} us, load {all.Load:P2}, at rest {all.AtRest}",
            $"place: {place.Reads} readings, the last {place.CellsRead} cells in {place.ReadMicroseconds} us, load {place.Load:P2}");
    }

    private static readonly (KeyboardControl, string)[] ViewKeys =
        [(KeyboardControl.Digit1, "wide"), (KeyboardControl.Digit2, "room"), (KeyboardControl.Digit3, "passage"), (KeyboardControl.Digit4, "exit")];

    private void Cue(float seconds)
    {
        if (showAt < 0) return;
        double next = showAt + seconds;
        foreach ((double at, Action<House> act) in Show)
            if (at >= showAt && at < next) act(house);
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
        SmokeSample here = engine.Smoke.Sample(house.Place, eye);
        SmokeLine toLamp = engine.Smoke.ReadAlong(new(house.Place, eye, Look.Lamp));
        hudValue.Clear();
        uint root = hudValue.Object(
            ("inside", hudValue.Boolean(here.Inside)),
            ("smoke", hudValue.Number(here.Smoke)),
            ("warmth", hudValue.Number(here.Warmth)),
            ("draught", hudValue.Number(here.Flow.Length())),
            ("lamp", hudValue.Number(toLamp.Seen)),
            ("held", hudValue.Number(all.Smoke)),
            ("given", hudValue.Number(all.SmokeAdded)),
            ("gone", hudValue.Number(all.SmokeVented)),
            ("cells", hudValue.Number(all.Cells)),
            ("step", hudValue.Number(all.StepMicroseconds / 1000.0)),
            ("load", hudValue.Number(all.Load)));
        hudPublisher.Publish(hudValue, root);
    }
}
