using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpBlast;

/// <summary>A house to set charges off in: see the front run through it, slowed down if one likes, and what it breaks, throws and spares.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "blast", Contract = "blast.hud.v1";
    private const double FieldOfView = 70, OutsideFieldOfView = 38, Near = 0.05, Far = 300;
    private const float FlySpeed = 4, FastSpeed = 10, RingsSeconds = 2.5f;
    /// <summary>Kilograms of TNT, and grams of smoke for each.</summary>
    private const float Grenade = 0.2f, Small = 1, Large = 6, SmokePerKilogram = 90;
    /// <summary>A wind that blows a lamp out, m/s.</summary>
    private const float Blows = 8;
    private const double Slow = 0.1, Slowest = 0.03, LongestStep = 1 / 120.0;
    private static readonly Vector3 Entrance = new Vector3(111, Plan.Floor, 56) * Plan.Voxel;

    private static readonly Dictionary<string, (Vector3 Eye, Vector3 Target)> Views = new()
    {
        ["front"] = (new(9.95f, 3.1f, 19.2f), new(9.95f, 4.3f, 5)),
        ["rooms"] = (new(8.2f, 3.1f, 15), new(8.2f, 2.75f, 5)),
        ["store"] = (new(8.05f, 2.7f, 7.5f), new(5.2f, 1.9f, 4.6f)),
        ["hall"] = (new(13, 2.8f, 7.5f), new(9.4f, 1.9f, 5.2f)),
        ["outside"] = (new(-0.8f, 3.4f, -4.6f), new(7.6f, 2.1f, 3.4f)),
        ["above"] = (new(10, 19, 5.2f), new(10, 1, 4.6f)),
    };
    private static readonly (KeyboardControl, string)[] ViewKeys =
        [(KeyboardControl.Digit1, "front"), (KeyboardControl.Digit2, "store"), (KeyboardControl.Digit3, "hall"), (KeyboardControl.Digit4, "outside"), (KeyboardControl.Digit5, "above"), (KeyboardControl.Digit6, "rooms")];

    /// <summary>What happens in the show, by the second of the world's time it happens at: slow while the front runs.</summary>
    private static readonly (double At, Action<Product> Do)[] Show =
    [
        // A small charge, from the cut front.
        .. Act(0, "front", Small, false), .. Act(9, "outside", Small, false), .. Act(16, "above", Small, true),
        // And one that is too much for the house.
        .. Act(21, "front", Large, false), (32, product => product.Rate(1)),
    ];

    private readonly IEngineContext engine;
    private readonly Look look;
    private readonly BlastPresentation blasts;
    private readonly PressureMap map;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);
    private readonly bool[] lit = new bool[Look.Lamps.Length];

    private House house;
    private Things things;
    private Person person;
    /// <summary>A fixed view to fly about from, or none while one looks from the person's eyes.</summary>
    private Vector3? outside;
    private LookState aim;
    private double rate = 1;
    private bool mapped;
    /// <summary>How far the show is, or below 0.</summary>
    private double showAt = -1;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        look = new(engine);
        blasts = new(engine, new BlastLook { Splinters = Splinters });
        map = new(engine);
        (house, things, person) = Build();
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        View("front");
        look.Publish(house, things, person, lit, null);
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        Choose();
        ReadOnlyMemory<BlastBreak> breaks = house.Follow();
        if (!breaks.IsEmpty)
        {
            things.Scatter(breaks.Span);
            blasts.Break(breaks.Span);
        }
        // The world's steps are fine for its slow motion. At full speed several are taken as one.
        double passed = update.Facts.FixedDeltaSeconds * update.Facts.AdmittedStepCount;
        int steps = (int)Math.Ceiling(passed / LongestStep);
        for (int step = 0; step < steps; step++)
        {
            float seconds = (float)(passed / steps);
            Follow(seconds);
            foreach (Vector3 at in things.Step(seconds)) SetOff(at, Grenade);
            if (outside is null) person.Step(house, frame.Movement, aim.YawRadians, frame.SprintHeld, step == 0 && frame.JumpPressed, seconds);
        }
        if (steps > 0)
        {
            house.Burn((float)passed);
            blasts.Update((float)passed);
        }
        // To look about in while the house stands nearly still.
        if (outside is { } eye)
            outside = eye + (Forward * frame.Movement.Y + Right * frame.Movement.X) * (frame.SprintHeld ? FastSpeed : FlySpeed) * (float)update.Facts.HostElapsedSeconds;
        ReadOnlySpan<BlastSample> air = engine.Blast.Sample(new(house.Blast, Look.Lamps)).Span;
        for (int at = 0; at < lit.Length; at++) lit[at] &= air[at].Gust < Blows;
        if (mapped) map.Read(house.Blast);
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        look.Publish(house, things, outside is null ? null : person, lit, mapped ? map : null);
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
        things.Dispose();
        house.Dispose();
        map.Dispose();
        blasts.Dispose();
        look.Dispose();
        camera.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("blast.play", Description = "Plays the show: a kilogram in the store from the front, from outside and as pressure from above, and then six.")]
    public string Play()
    {
        showAt = 0;
        return $"{Show[^1].At} s of the world's time";
    }

    [DebugCommand("blast.reset", Description = "Starts over: a whole house, everyone on their feet.")]
    public string Reset()
    {
        things.Dispose();
        house.Dispose();
        (house, things, person) = Build();
        return "reset";
    }

    [DebugCommand("blast.powder", Description = "Sets off so many kilograms of TNT where the store's powder stands.")]
    public string Powder(float kilograms)
    {
        SetOff(Plan.Powder, kilograms);
        return $"{kilograms} kg";
    }

    [DebugCommand("blast.at", Description = "Sets off so many kilograms of TNT at x y z metres.")]
    public string At(float kilograms, float x, float y, float z)
    {
        SetOff(new(x, y, z), kilograms);
        return $"{kilograms} kg";
    }

    [DebugCommand("blast.grenade", Description = "Throws a grenade from where one looks from, the way one looks.")]
    public string ThrowGrenade()
    {
        things.ThrowGrenade(Eye, Forward);
        return "thrown";
    }

    [DebugCommand("blast.view", Description = "Looks from a fixed place (front, store, hall, outside, above, rooms) or from the person's eyes (person).")]
    public string View(string name)
    {
        if (name == "person")
        {
            outside = null;
            aim = aim with { PitchRadians = 0 };
            return name;
        }
        if (!Views.TryGetValue(name, out (Vector3 Eye, Vector3 Target) view)) return $"no view {name}";
        outside = view.Eye;
        Vector3 along = view.Target - view.Eye;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return name;
    }

    [DebugCommand("blast.map", Description = "Shows the pressure through the house as colours, without its roof (true), or the house as it is (false).")]
    public string Map(bool shown)
    {
        house.Roofless = mapped = shown;
        return $"map {shown}";
    }

    [DebugCommand("blast.rate", Description = "Runs the world at a rate from 0 (held) to 1.")]
    public string Rate(double wanted)
    {
        rate = Math.Clamp(wanted, 0, 1);
        engine.GameplayTime.SetRate(rate);
        return $"rate {rate}";
    }

    [DebugCommand("blast.inspect", Description = "Read-only: what a blast did to each person, what broke, the air, the smoke and what it costs.")]
    public string Inspect()
    {
        BlastReadout all = engine.Blast.Read(house.Blast);
        SmokeReadout smoke = engine.Smoke.Read(house.Place);
        string Pressure(string name, Box box)
        {
            BlastSample sample = engine.Blast.Sample(house.Blast, box.Middle);
            return $"{name}: {sample.Pressure:F0} Pa now, {sample.Peak:F0} at most, {sample.Impulse:F0} Pa s, gust {sample.Gust:F0} m/s";
        }
        return string.Join('\n',
        [
            .. things.People.Select(someone => $"{someone.Name}: {someone.Harm}, {someone.Worst.Peak:F0} Pa, {someone.Worst.Impulse:F0} Pa s, from {-someone.Worst.Direction:F1}, gust {someone.Worst.Gust:F0} m/s, at {engine.Dynamics.Read(new(someone.Body)).Transform.Translation:F1}"),
            Pressure("store", Plan.Store), Pressure("hall", Plan.Hall), Pressure("pantry", Plan.Pantry),
            $"broke: {house.Broken}, {things.PieceCount} pieces, {house.Fallen} fell, door {(house.DoorStands ? "stands" : "gone")} at {things.Door.Translation:F1}, lamps {string.Join(' ', lit.Select(on => on ? "lit" : "out"))}, {engine.Fire.ReadBurning(house.Fire).Length} voxels of straw burn",
            $"smoke: {smoke.Smoke:F0} g, {smoke.SmokeVented:F0} gone out, {smoke.DrawnCells} cells drawn",
            $"blast: {all.Charges} charges, {all.Duds} duds, {all.Awake} cells of {all.CellSize:F2} m awake of {all.Cells}, {all.WorkMicroseconds / 1000.0:F0} ms in all, behind {all.PendingSeconds:F2} s, dropped {all.DroppedSeconds:F2} s, at rest {all.AtRest}, rate {rate}",
        ]);
    }

    /// <summary>One turn of the show: a whole house, and once its straw burns the charge.</summary>
    private static (double At, Action<Product> Do)[] Act(double at, string view, float kilograms, bool map)
    {
        const double burns = 3.5, front = 0.06, flies = 0.6, falls = 1.4;
        // As colours one sees it come back from the walls, too.
        double off = at + (map ? 1 : burns), runs = map ? 0.25 : 0.09;
        return
        [
            (at, product =>
            {
                product.Rate(1);
                product.Map(map);
                product.Reset();
                product.View(view);
            }),
            (off - front, product => product.Rate(Slowest)), (off, product => product.Powder(kilograms)),
            (off + runs, product => product.Rate(Slow)), (off + flies, product => product.Rate(3 * Slow)), (off + falls, product => product.Rate(1)),
        ];
    }

    private void Follow(double seconds)
    {
        if (showAt < 0) return;
        double next = showAt + seconds;
        foreach ((double at, Action<Product> act) in Show)
            if (at >= showAt && at < next) act(this);
        showAt = next < Show[^1].At + 1 ? next : -1;
    }

    private (House, Things, Person) Build()
    {
        House built = new(engine, look.Walls, mapped);
        Array.Fill(lit, true);
        return (built, new(engine, built), new(engine, Entrance));
    }

    private static BlastSplinters Splinters(uint slot) => (Stuff)slot switch
    {
        Stuff.Glass => BlastSplinters.Glass,
        Stuff.Brick => BlastSplinters.Masonry with { Colour = new(0.36f, 0.14f, 0.09f, 1) },
        _ => BlastSplinters.Timber,
    };

    private void SetOff(Vector3 at, float kilograms)
    {
        engine.Blast.Detonate(house.Blast, at, kilograms, SmokePerKilogram * kilograms);
        blasts.GoesOff(at, kilograms);
    }

    /// <summary>What a key press changes at once, whether or not the world steps.</summary>
    private void Choose()
    {
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(PointerButton.Primary) || keys.Pressed(KeyboardControl.KeyG)) ThrowGrenade();
        if (keys.Pressed(KeyboardControl.KeyE) && house.Aim(Eye, Forward) is { } wall) SetOff(wall - Forward * Plan.Voxel, Small);
        if (keys.Pressed(KeyboardControl.KeyB)) Powder(Small);
        if (keys.Pressed(KeyboardControl.KeyN)) Powder(Large);
        if (keys.Pressed(KeyboardControl.KeyP)) Map(!mapped);
        if (keys.Pressed(KeyboardControl.KeyT)) Rate(rate switch { > Slow => Slow, > Slowest => Slowest, _ => 1 });
        if (keys.Pressed(KeyboardControl.KeyR))
        {
            showAt = -1;
            Reset();
        }
        if (keys.Pressed(KeyboardControl.KeyH)) Play();
        if (keys.Pressed(KeyboardControl.KeyQ)) View("person");
        foreach ((KeyboardControl key, string view) in ViewKeys)
            if (keys.Pressed(key)) View(view);
    }

    private Vector3 Eye => outside ?? person.Eye;

    private Vector3 Forward => new(
        MathF.Sin(aim.YawRadians) * MathF.Cos(aim.PitchRadians), MathF.Sin(aim.PitchRadians), -MathF.Cos(aim.YawRadians) * MathF.Cos(aim.PitchRadians));

    private Vector3 Right => new(MathF.Cos(aim.YawRadians), 0, MathF.Sin(aim.YawRadians));

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(Eye, Eye + Forward, 0, out CameraPose pose);
        bool isInside = Eye.Z > 0 && Eye.Z < Plan.Depth * Plan.Voxel && Eye.Y < Plan.Height * Plan.Voxel;
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, isInside ? FieldOfView : OutsideFieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private void PublishHud()
    {
        BlastReadout all = engine.Blast.Read(house.Blast);
        uint Room(string name, Box box) => hudValue.Object(("name", hudValue.String(name)), ("pressure", hudValue.Number(engine.Blast.Sample(house.Blast, box.Middle).Pressure)));
        hudValue.Clear();
        float rings = outside is null && person.Struck.Hit.Peak > 0 ? MathF.Max(1 - person.Struck.Since / RingsSeconds, 0) * MathF.Min(person.Struck.Hit.Peak / 20_000, 1) : 0;
        uint root = hudValue.Object(
            ("people", hudValue.Array([.. things.People.Select(someone => hudValue.Object(("name", hudValue.String(someone.Name)), ("harm", hudValue.String(someone.Harm)),
                ("peak", hudValue.Number(someone.Worst.Peak)), ("impulse", hudValue.Number(someone.Worst.Impulse))))])),
            ("rooms", hudValue.Array(Room("store", Plan.Store), Room("hall", Plan.Hall), Room("pantry", Plan.Pantry))),
            ("broken", hudValue.Number(house.Broken)),
            ("rate", hudValue.Number(rate)),
            ("rings", hudValue.Number(rings)),
            ("rest", hudValue.Boolean(all.AtRest)),
            ("awake", hudValue.Number(all.Awake)),
            ("work", hudValue.Number(all.WorkMicroseconds / 1000.0)),
            ("behind", hudValue.Number(all.PendingSeconds)));
        hudPublisher.Publish(hudValue, root);
    }
}
