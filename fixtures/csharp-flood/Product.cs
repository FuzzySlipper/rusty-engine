using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpFlood;

/// <summary>Waterworks to flood: shoot the tank open, raise the gate, swim through the tunnel, and see and read where the water goes.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "flood", Contract = "flood.hud.v1";
    private const double FieldOfView = 70, OutsideFieldOfView = 46, Near = 0.05, Far = 200;
    private const float FlySpeed = 4, FastSpeed = 10;
    /// <summary>Nearer than this to the eye the person is not drawn.</summary>
    private const float Close = 1.5f;
    private static readonly (Vector3 Feet, Vector3 Target) Entrance = (new(1.2f, 4.3f, 3.6f), new(6, 5.6f, 2));

    private static readonly Dictionary<string, (Vector3 Eye, Vector3 Target)> Views = new()
    {
        ["wide"] = (new(11.4f, 7.2f, 19.5f), new(10.9f, 5.0f, 3)),
        ["hall"] = (new(1.1f, 5.7f, 4.3f), new(6.4f, 5.2f, 1.2f)),
        ["low"] = (new(14.4f, 5.2f, 4.2f), new(8.6f, 4.2f, 1)),
        ["cave"] = (new(17, 4.9f, 4.4f), new(19.8f, 3.2f, 2.8f)),
        ["wire"] = (new(12, 4.6f, 12.5f), new(12, 3.2f, 2.5f)),
    };
    private static readonly (KeyboardControl, string)[] ViewKeys =
        [(KeyboardControl.Digit1, "wide"), (KeyboardControl.Digit2, "hall"), (KeyboardControl.Digit3, "low"), (KeyboardControl.Digit4, "cave"), (KeyboardControl.Digit5, "wire")];

    /// <summary>What happens in the show, by the second it happens at.</summary>
    private static readonly (double At, Action<Product> Do)[] Show =
    [
        (2, flood => flood.works.Break(new(3.1f, 7.25f, 2.6f))),
        (5, flood => flood.works.Break(new(5.6f, 7.25f, 1.9f))),
        (13, flood => flood.works.Break(new(8, 4.9f, 3))),
        (13, flood => flood.goes = 0),
        (22, flood => flood.works.GateWanted = true),
        (50, flood => flood.works.OutletOpen = true),
    ];

    /// <summary>The other show: the wire over the iron, the grate laid into it and lifted, and then the hall floods.</summary>
    private static readonly (double At, Action<Product> Do)[] WireShow =
    [
        (0.5, flood => flood.works.Break(new(3.1f, 7.25f, 2.6f))),
        (1, flood => flood.works.Break(new(5.6f, 7.25f, 1.9f))),
        (2, flood => flood.wire.Live = true),
        (6, flood => flood.works.GrateLaid = true),
        (11, flood => flood.works.GrateLaid = false),
        (14, flood => flood.works.Break(new(8, 4.9f, 3))),
        (40, flood => flood.wire.Live = false),
    ];

    /// <summary>Where the person waits in the show, and how they then go: down the pit, through the tunnel, up into the cave.</summary>
    private static readonly Vector3 Waits = new(12.4f, 2.8f, 1.6f), BesideTheIron = new(9.95f, 2.8f, 3.2f);
    private static readonly Vector3[] Way = [new(14.3f, 2.7f, 3.2f), new(14.4f, 0.35f, 3.6f), new(16.6f, 0.35f, 3.6f), new(16.8f, 1.5f, 3.6f), new(19.4f, 2.8f, 3.2f)];

    private readonly IEngineContext engine;
    private readonly Look look;
    private readonly WaterPresentation spray;
    private readonly Sounds sounds;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Works works;
    private Crates crates;
    private Person person;
    private Wire wire;
    private Works.Saved? saved;
    /// <summary>A fixed view to fly about from, or none while one looks from the person's eyes.</summary>
    private Vector3? outside;
    private LookState aim;
    /// <summary>Which way the person seen from outside faces.</summary>
    private float faces;
    private (double At, Action<Product> Do)[] show = Show;
    private double showAt = -1;
    /// <summary>What part of their way the person goes in the show.</summary>
    private int goes = Way.Length;
    /// <summary>Where someone sent the person, and what they look at there.</summary>
    private (Vector3 Feet, Vector3 Target)? sent;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        look = new(engine);
        (works, crates, person, wire) = Build(null);
        spray = new(engine, works.Place);
        sounds = new(engine);
        sounds.Enter(works.Session);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        look.Publish(works, crates, person, wire);
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        Choose();
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++)
        {
            float seconds = (float)update.Facts.FixedDeltaSeconds;
            Cue(seconds);
            works.Step(seconds);
            crates.Step(works, seconds);
            Move(frame, step == 0, seconds);
            wire.Step(works, person, seconds);
            spray.Update(seconds);
            sounds.Step(works.Place, seconds);
        }
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        bool under = engine.PlaceWater.Sample(works.Place, Eye).Wet;
        look.See(under);
        sounds.Hear(under);
        look.Publish(works, crates, outside is { } eye && Vector3.Distance(eye, person.Eye) > Close ? person : null, wire);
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
        crates.Dispose();
        spray.Dispose();
        sounds.Dispose();
        works.Dispose();
        look.Dispose();
        camera.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("flood.play", Description = "Starts over and plays the show from outside: the tank shot open, the wall, the gate, the tunnel, and the outlet.")]
    public string Play() => Play(Show, Waits, "wide");

    [DebugCommand("flood.play-wire", Description = "Starts over and plays the show of the live wire: iron, the grate laid and lifted, and the hall flooding about someone.")]
    public string PlayWire() => Play(WireShow, BesideTheIron, "wire");

    [DebugCommand("flood.reset", Description = "Starts over: a whole tank, dry halls, everything shut, the person at the entrance.")]
    public string Reset()
    {
        Rebuild(null);
        showAt = -1;
        (sent, goes) = (null, Way.Length);
        return "reset";
    }

    [DebugCommand("flood.view", Description = "Looks from a fixed place (wide, hall, low, cave, wire) or from the person's eyes (person).")]
    public string View(string name)
    {
        if (name == "person")
        {
            outside = null;
            return name;
        }
        if (!Views.TryGetValue(name, out (Vector3 Eye, Vector3 Target) view)) return $"no view {name}";
        outside = view.Eye;
        Face(view.Target - view.Eye);
        return name;
    }

    [DebugCommand("flood.place", Description = "Puts the person's feet at x y z metres, looking at x y z.")]
    public string Place(float x, float y, float z, float targetX, float targetY, float targetZ)
    {
        (outside, sent) = (null, null);
        person.PutAt(new(x, y, z));
        Face(new Vector3(targetX, targetY, targetZ) - person.Eye);
        return Inspect();
    }

    [DebugCommand("flood.go", Description = "Sends the person to feet at x y z metres, on foot or swimming, to stay there, also under water, and look at x y z. Walking on takes over.")]
    public string Send(float x, float y, float z, float targetX, float targetY, float targetZ)
    {
        outside = null;
        sent = (new(x, y, z), new(targetX, targetY, targetZ));
        return Inspect();
    }

    [DebugCommand("flood.break", Description = "Breaks a hole into the concrete about x y z metres, as a shot does.")]
    public string Break(float x, float y, float z) => $"{works.Break(new(x, y, z))} voxels";

    [DebugCommand("flood.gate", Description = "Raises the sluice gate (true) or lowers it (false).")]
    public string Gate(bool open)
    {
        works.GateWanted = open;
        return Inspect();
    }

    [DebugCommand("flood.outlet", Description = "Opens the outlet in the cave's far wall (true) or shuts it (false).")]
    public string Outlet(bool open)
    {
        works.OutletOpen = open;
        return Inspect();
    }

    [DebugCommand("flood.main", Description = "Bursts the main under the pump hall's ceiling (true) or shuts it off (false).")]
    public string Main(bool open)
    {
        works.MainOpen = open;
        return Inspect();
    }

    [DebugCommand("flood.wire", Description = "Turns the torn cable in the lower hall on (true) or off (false).")]
    public string Wired(bool live)
    {
        wire.Live = live;
        return Inspect();
    }

    [DebugCommand("flood.grate", Description = "Lays the grate into the iron rail in the lower hall (true) or lifts it (false).")]
    public string Grate(bool laid)
    {
        works.GrateLaid = laid;
        return Inspect();
    }

    [DebugCommand("flood.save", Description = "Keeps the works as they are: holes, gate, outlet, main and all their water.")]
    public string Save()
    {
        saved = works.Save();
        return $"{saved.Holes.Length} voxels gone, water in {saved.Water.Length} cells";
    }

    [DebugCommand("flood.load", Description = "Takes the works down and builds what was kept again.")]
    public string Load()
    {
        if (saved is null) return "nothing kept";
        Rebuild(saved);
        return Inspect();
    }

    [DebugCommand("flood.inspect", Description = "Read-only: the water of each room, what falls, the person, the crates, the account and what it costs.")]
    public string Inspect()
    {
        PlaceWaterReadout all = engine.PlaceWater.Read(works.Place);
        VoxelPlaceReadout place = engine.VoxelPlace.Read(works.Place);
        PlaceWaterSample here = engine.PlaceWater.Sample(works.Place, Eye);
        string Room(string name, Box box)
        {
            PlaceWaterRoom room = ReadRoom(box);
            return $"{name}: {room.Volume:F2} m3" + (room.Stands ? $", stands at {room.Surface:F2} m" : "");
        }
        string streams = string.Join("; ", engine.PlaceWater.ReadStreams(works.Place).ToArray()
            .Select(stream => $"{stream.Flow:F2} m3/s from {stream.From:F1} to {stream.To:F1} at {stream.Speed:F1} m/s{(stream.Strikes ? "" : ", in the air")}"));
        string floats = string.Join("; ", crates.Read().Select(crate => $"{crate.At.Translation:F2} {crate.Moves.Water.SubmergedFraction:P0} under"));
        return string.Join('\n',
            Room("tank", Plan.Tank), Room("pump hall", Plan.PumpHall), Room("lower hall", Plan.LowHall), Room("tunnel", Plan.Under), Room("cave", Plan.Cave),
            $"falls: {streams}",
            $"person: feet {person.Feet:F2}, {(person.Swims ? "swims" : "walks")}, eye {(here.Wet ? $"{here.Depth:F2} m under" : "in air")}",
            $"crates: {floats}",
            Reaches(),
            $"water: {all.Volume:F3} m3 = {all.Given:F3} given - {all.Taken:F3} taken - {all.Left:F3} gone out - {all.Lost:F3} shut in",
            $"cost: {all.Moving} cells move, a step {all.StepMicroseconds} us, a surface of {all.Triangles} triangles {all.SurfaceMicroseconds} us, load {all.Load:P2}, at rest {all.AtRest}, behind {all.PendingSeconds:F2} s",
            $"place: {place.Reads} readings, the last {place.CellsRead} cells in {place.ReadMicroseconds} us, load {place.Load:P2}");
    }

    private string Play((double At, Action<Product> Do)[] acts, Vector3 stands, string view)
    {
        Reset();
        (show, showAt) = (acts, 0);
        person.PutAt(stands);
        return View(view);
    }

    private string Reaches()
    {
        if (!wire.Live) return "wire: off";
        ReadOnlySpan<VoxelPlaceShocked> places = wire.Reached;
        string to = places.Length > 0 ? $"{places.Length} places as far as {places[^1].Distance:F1} m off" : "nothing";
        string who = wire.Person is { } far ? $"the person after {far:F1} m" : "not the person";
        return $"wire: live, reaches {to}, {who}, found in {wire.Took.TotalMicroseconds:F0} us";
    }

    private (Works, Crates, Person, Wire) Build(Works.Saved? from)
    {
        Works built = new(engine, look, from);
        Person fresh = new(engine);
        fresh.PutAt(Entrance.Feet);
        outside = null;
        Face(Entrance.Target - fresh.Eye);
        return (built, new(engine, built), fresh, new(engine));
    }

    private void Rebuild(Works.Saved? from)
    {
        crates.Dispose();
        works.Dispose();
        (works, crates, person, wire) = Build(from);
        spray.Place = works.Place;
        sounds.Enter(works.Session);
    }

    /// <summary>What a key press changes at once, whether or not the world steps.</summary>
    private void Choose()
    {
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(PointerButton.Primary)) Shoot();
        if (keys.Pressed(KeyboardControl.KeyE)) works.GateWanted = !works.GateWanted;
        if (keys.Pressed(KeyboardControl.KeyO)) works.OutletOpen = !works.OutletOpen;
        if (keys.Pressed(KeyboardControl.KeyF)) works.MainOpen = !works.MainOpen;
        if (keys.Pressed(KeyboardControl.KeyT)) wire.Live = !wire.Live;
        if (keys.Pressed(KeyboardControl.KeyG)) works.GrateLaid = !works.GrateLaid;
        if (keys.Pressed(KeyboardControl.KeyM)) works.Mend();
        if (keys.Pressed(KeyboardControl.KeyK)) Save();
        if (keys.Pressed(KeyboardControl.KeyL)) Load();
        if (keys.Pressed(KeyboardControl.KeyH)) Play();
        if (keys.Pressed(KeyboardControl.KeyJ)) PlayWire();
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        if (keys.Pressed(KeyboardControl.KeyQ)) View("person");
        foreach ((KeyboardControl key, string view) in ViewKeys)
            if (keys.Pressed(key)) View(view);
    }

    /// <summary>A shot breaks concrete, or knocks the crate before it. Glass stops it.</summary>
    private void Shoot()
    {
        SpatialHit wall = works.Aim(Eye, Forward);
        float reach = wall.Present ? (float)wall.Distance : float.PositiveInfinity;
        if (!crates.Knock(Eye, Forward, reach) && wall.Present) works.Break(Eye + Forward * reach);
    }

    private void Move(FpsInputFrame frame, bool first, float seconds)
    {
        PhysicalInputState keys = input.Physical;
        if (outside is { } eye)
        {
            outside = eye + (Forward * frame.Movement.Y + Right * frame.Movement.X) * (frame.SprintHeld ? FastSpeed : FlySpeed) * seconds;
            Go(seconds);
            return;
        }
        if ((sent is not null || goes < Way.Length) && frame.Movement == Vector2.Zero)
        {
            Go(seconds);
            Turn(sent is { } to ? to.Target - person.Eye : goes < Way.Length ? Way[goes] - person.Feet : Forward, seconds);
            return;
        }
        (sent, goes) = (null, Way.Length);
        // One swims where one looks, and up or down by the keys.
        float rise = (frame.JumpHeld ? 1 : 0) - (keys.Held(KeyboardControl.KeyC) ? 1 : 0) + MathF.Sin(aim.PitchRadians) * frame.Movement.Y;
        person.Step(works, crates, frame.Movement, Math.Clamp(rise, -1, 1), aim.YawRadians, frame.SprintHeld, first && frame.JumpPressed, seconds);
    }

    /// <summary>The person seen from outside goes on along their way, or stands.</summary>
    private void Go(float seconds)
    {
        const float near = 0.35f, slows = 0.5f, climbs = 2;
        if (goes < Way.Length && Vector3.Distance(Way[goes], person.Feet) < near) goes++;
        Vector3 along = (sent?.Feet ?? (goes < Way.Length ? Way[goes] : person.Feet)) - person.Feet;
        float ahead = MathF.Min(new Vector2(along.X, along.Z).Length() / slows, 1);
        if (ahead > 0) faces = MathF.Atan2(along.X, -along.Z);
        person.Step(works, crates, new(0, ahead), Math.Clamp(along.Y * climbs, -1, 1), faces, false, false, seconds);
    }

    /// <summary>Turns their eyes along something, not at once.</summary>
    private void Turn(Vector3 along, float seconds)
    {
        const float turns = 2.5f, steepest = 0.5f;
        float yaw = MathF.Atan2(along.X, -along.Z), pitch = MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length());
        float part = Math.Min(1, turns * seconds);
        aim = new(aim.YawRadians + MathF.IEEERemainder(yaw - aim.YawRadians, MathF.Tau) * part,
            aim.PitchRadians + (Math.Clamp(pitch, -steepest, steepest) - aim.PitchRadians) * part);
    }

    private void Cue(float seconds)
    {
        if (showAt < 0) return;
        double next = showAt + seconds;
        foreach ((double at, Action<Product> act) in show)
            if (at >= showAt && at < next) act(this);
        showAt = next;
    }

    private void Face(Vector3 along) =>
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));

    private Vector3 Eye => outside ?? person.Eye;

    private Vector3 Forward => new(
        MathF.Sin(aim.YawRadians) * MathF.Cos(aim.PitchRadians), MathF.Sin(aim.PitchRadians), -MathF.Cos(aim.YawRadians) * MathF.Cos(aim.PitchRadians));

    private Vector3 Right => new(MathF.Cos(aim.YawRadians), 0, MathF.Sin(aim.YawRadians));

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(Eye, Eye + Forward, 0, out CameraPose pose);
        bool isFar = Eye.Z > Plan.Depth * Plan.Voxel;
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, isFar ? OutsideFieldOfView : FieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private PlaceWaterRoom ReadRoom(Box box) => engine.PlaceWater.ReadRoom(new(works.Place, box.Low, box.High));

    private void PublishHud()
    {
        PlaceWaterReadout all = engine.PlaceWater.Read(works.Place);
        PlaceWaterSample eye = engine.PlaceWater.Sample(works.Place, Eye);
        uint Room(string name, Box box)
        {
            PlaceWaterRoom room = ReadRoom(box);
            float deep = room.Stands ? MathF.Max(room.Surface - box.Low.Y, 0) : 0;
            return hudValue.Object(("name", hudValue.String(name)), ("volume", hudValue.Number(room.Volume)), ("deep", hudValue.Number(deep)));
        }
        hudValue.Clear();
        uint root = hudValue.Object(
            ("rooms", hudValue.Array(Room("tank", Plan.Tank), Room("pump hall", Plan.PumpHall), Room("lower hall", Plan.LowHall), Room("tunnel", Plan.Under), Room("cave", Plan.Cave))),
            ("live", hudValue.Boolean(wire.Live)),
            ("reaches", hudValue.Number(wire.Reached.Length > 0 ? wire.Reached[^1].Distance : 0)),
            ("shock", hudValue.Number(wire.Person is { } far ? 1 - far / Wire.Reach : 0)),
            ("under", hudValue.Number(eye.Wet ? eye.Depth : 0)),
            ("current", hudValue.Number(eye.Wet ? eye.Velocity.Length() : 0)),
            ("volume", hudValue.Number(all.Volume)),
            ("gone", hudValue.Number(all.Left)),
            ("rest", hudValue.Boolean(all.AtRest)),
            ("moving", hudValue.Number(all.Moving)),
            ("step", hudValue.Number(all.StepMicroseconds / 1000.0)),
            ("surface", hudValue.Number(all.SurfaceMicroseconds / 1000.0)),
            ("load", hudValue.Number(all.Load)));
        hudPublisher.Publish(hudValue, root);
    }
}
