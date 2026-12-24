using System.Diagnostics;
using System.Globalization;
using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpQuarter;

/// <summary>A quarter by a canal where fire, smoke, water, blasts, weather, loose things and a hundred people run at once and act on each other.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "quarter", Contract = "quarter.hud.v1";
    private const double FieldOfView = 62, Near = 0.06, Far = 400;
    private const float FlySpeed = 6, FastSpeed = 18, HudSeconds = 0.2f, SmokePerKilogram = 50, TorchReach = 3, TorchWatts = 25_000, HoleRadius = 0.2f, OilAmount = 1, BoltJoules = 6_000_000, LampJoules = 3_000_000, BoltKilograms = 0.12f, ShockReach = 9;
    private const float Breeze = 4, Gale = 11, Shower = 25, Cloudburst = 90;
    private const int Population = 100;
    private const ulong HeldTorch = 1, FallenLamp = 2, FirstFixed = 1, FirstDoorFact = 20, LampFact = 100, FuseFact = 200, BoltFact = 300;
    private static readonly Vector3 Entrance = new(19.2f, Plan.Street, 3);
    private static readonly Vector3 Breezy = Vector3.Normalize(new(-1, 0, 0.12f));

    private static readonly Dictionary<string, (Vector3 Eye, Vector3 Target)> Views = new()
    {
        ["wide"] = (new(43, 15.5f, 45), new(21, 3.5f, 20)),
        ["canal"] = (new(22, 4.9f, 38.8f), new(20, 4.6f, 28)),
        ["yard"] = (new(11.4f, 6.4f, 5.6f), new(25, 3.6f, 17)),
        ["lane"] = (new(24.5f, 4.9f, 13), new(24.5f, 4.2f, 30)),
        ["tavern"] = (new(12.6f, 5, 20.4f), new(5.5f, 3.8f, 28)),
        ["cellar"] = (new(12.6f, 2.2f, 21), new(7, 1, 29)),
        ["powder"] = (new(15, 2.2f, 22.4f), new(20.4f, 1, 29)),
        ["warehouse"] = (new(35, 5, 19), new(28, 4, 28)),
        ["dock"] = (new(47, 7, 17.5f), new(42, 1.6f, 27)),
        ["tower"] = (new(8.4f, 15.6f, 9.6f), new(28, 4, 24)),
        ["above"] = (new(24, 44, 27), new(24, 0, 20)),
    };
    private static readonly (KeyboardControl, string)[] ViewKeys =
    [
        (KeyboardControl.Digit1, "wide"), (KeyboardControl.Digit2, "canal"), (KeyboardControl.Digit3, "yard"), (KeyboardControl.Digit4, "lane"), (KeyboardControl.Digit5, "tavern"),
        (KeyboardControl.Digit6, "cellar"), (KeyboardControl.Digit7, "warehouse"), (KeyboardControl.Digit8, "dock"), (KeyboardControl.Digit9, "tower"), (KeyboardControl.Digit0, "above"),
    ];

    private readonly IEngineContext engine;
    private readonly Clock clock = new();
    private readonly Look look;
    private readonly Shown shown;
    private readonly Sky sky;
    private readonly BlastPresentation blasts;
    private readonly WaterPresentation spray;
    private readonly SmokePresentation drift;
    private readonly Sounds sounds;
    private readonly Appearance waterBeyond;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);
    private readonly List<(Vector3 At, float Watts)> burning = [];
    private readonly Random chance = new(12502);

    private Quarter quarter;
    private Things things;
    private Folk folk;
    private Visitor visitor;
    private Vector3? outside;
    private Show? show;
    private Without without;
    private LookState aim;
    private bool torch, torchWas;
    private float time, sinceHud, updateMs, worstMs, sinceWorst;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        look = new(engine);
        shown = new(engine);
        sky = new(engine, look);
        blasts = new(engine, new BlastLook { Splinters = Splinters });
        sounds = new(engine);
        waterBeyond = look.WaterBeyond();
        (quarter, things, folk, visitor) = Build();
        spray = new(engine, quarter.Place);
        drift = new(engine, quarter.Place);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        View("wide");
        Show();
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        long began = Stopwatch.GetTimestamp();
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        PhysicalInputState keys = input.Physical;
        Choose(keys);
        float step = (float)update.Facts.FixedDeltaSeconds, passed = step * update.Facts.AdmittedStepCount;
        if (passed > 0)
        {
            time += passed;
            ulong fell = quarter.Fell;
            ReadOnlyMemory<BlastBreak> breaks = clock.Time("follow", quarter.Follow);
            if (!breaks.IsEmpty)
                clock.Time("scatter", () =>
                {
                    things.Scatter(breaks.Span);
                    blasts.Break(breaks.Span);
                });
            if (quarter.Fell != fell) things.Refloat();
            clock.Time("quarter", () => quarter.Step(passed));
            uint steps = update.Facts.AdmittedStepCount;
            clock.Time("things", () => SetOff(things.Step(step, steps)));
            Carry();
            if (outside is null)
                for (int at = 0; at < update.Facts.AdmittedStepCount; at++)
                    visitor.Step(quarter, things, frame.Movement, keys.Held(KeyboardControl.Space) ? 1 : 0, aim.YawRadians, frame.SprintHeld, at == 0 && frame.JumpPressed, step);
            clock.Time("folk", () =>
            {
                folk.Meet(outside is null ? visitor.Feet : null, aim.YawRadians);
                folk.Step(passed);
            });
            burning.Clear();
            clock.Time("gather", () => quarter.Gather(burning));
            clock.Time("flames", () => quarter.Flames.Update(passed));
            clock.Time("sounds", () => sounds.Step(burning, quarter.Rain, passed));
            clock.Time("effects", () =>
            {
                blasts.Update(passed);
                spray.Update(passed);
                drift.Update(passed);
            });
            clock.Time("sky", () => sky.Step(quarter, passed));
        }
        if (show is not null && passed > 0)
        {
            (Vector3 from, Vector3 to) = show.Step(this, passed);
            Eye(from.X, from.Y, from.Z, to.X, to.Y, to.Z);
            if (show.Over) show = null;
        }
        else if (show is null && outside is { } eye)
            outside = eye + (Forward * frame.Movement.Y + Right * frame.Movement.X) * (frame.SprintHeld ? FastSpeed : FlySpeed) * (float)update.Facts.HostElapsedSeconds;
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        clock.Time("show", Show);
        if ((sinceHud += (float)update.Facts.HostElapsedSeconds) >= HudSeconds)
        {
            sinceHud = 0;
            clock.Time("hud", PublishHud);
        }
        updateMs = (float)Stopwatch.GetElapsedTime(began).TotalMilliseconds;
        clock.Tick(updateMs);
        if (updateMs > worstMs || (sinceWorst += (float)update.Facts.HostElapsedSeconds) > 1) (worstMs, sinceWorst) = (updateMs, 0);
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
        engine.Graphics.PublishSnapshot([]);
        folk.Dispose();
        things.Dispose();
        quarter.Dispose();
        drift.Dispose();
        spray.Dispose();
        blasts.Dispose();
        sounds.Dispose();
        sky.Dispose();
        camera.Dispose();
        look.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("quarter.reset", Description = "Starts over: everything whole, everybody at home.")]
    public string Reset()
    {
        folk.Dispose();
        things.Dispose();
        quarter.Dispose();
        shown.Send();
        (quarter, things, folk, visitor) = Build();
        spray.Place = drift.Place = quarter.Place;
        torch = torchWas = false;
        show = null;
        Array.Fill(sky.Lit, true);
        return Inspect();
    }

    /// <summary>Whether the trail to the powder burns, and whether the powder has gone off.</summary>
    internal bool TrailBurns => things.Burnt >= 0;
    internal bool PowderGone => things.KegsLeft == 0;
    internal float? FuseSeconds => things.FuseSeconds;

    [DebugCommand("quarter.show", Description = "Starts over and plays the evening by itself (true), or gives the eyes back (false).")]
    public string PlayShow(bool play)
    {
        show = null;
        if (!play) return "over";
        sky.Night = false;
        Weather(Breeze, 173, 0);
        Reset();
        show = new();
        return show.Name;
    }

    [DebugCommand("quarter.view", Description = "Looks from a fixed place (wide, canal, yard, lane, tavern, cellar, powder, warehouse, dock, tower, above) or from the visitor's eyes (visitor).")]
    public string View(string name)
    {
        if (name == "visitor")
        {
            outside = null;
            aim = aim with { PitchRadians = 0 };
            return name;
        }
        if (!Views.TryGetValue(name, out (Vector3 Eye, Vector3 Target) view)) return $"one of {string.Join(", ", Views.Keys)}, visitor";
        return Eye(view.Eye.X, view.Eye.Y, view.Eye.Z, view.Target.X, view.Target.Y, view.Target.Z);
    }

    [DebugCommand("quarter.eye", Description = "Looks from one point at another.")]
    public string Eye(float x, float y, float z, float toX, float toY, float toZ)
    {
        outside = new(x, y, z);
        Vector3 along = new Vector3(toX, toY, toZ) - outside.Value;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return $"eye {outside}";
    }

    [DebugCommand("quarter.stand", Description = "Puts the visitor's feet somewhere and looks from their eyes.")]
    public string Stand(float x, float y, float z)
    {
        visitor.PutAt(new(x, y, z));
        return View("visitor");
    }

    [DebugCommand("quarter.night", Description = "Night (true) or evening (false).")]
    public string Night(bool night)
    {
        sky.Night = night;
        return $"night {night}";
    }

    [DebugCommand("quarter.weather", Description = "Metres a second of wind and where it goes in degrees (0 east, 90 south, 180 west), and millimetres of rain an hour.")]
    public string Weather(float wind, float way, float rain)
    {
        float turn = way * MathF.PI / 180;
        quarter.Wind = new Vector3(MathF.Cos(turn), 0, MathF.Sin(turn)) * wind;
        quarter.Rain = rain;
        sky.Storm = Math.Clamp(rain / Shower, wind > Breeze ? 0.6f : 0, 1);
        return $"wind {quarter.Wind}, {rain} mm/h";
    }

    [DebugCommand("quarter.lamp", Description = "The lamp in the warehouse falls among the bales.")]
    public string DropLamp()
    {
        const int warehouse = 11;
        sky.Lit[warehouse] = false;
        engine.Fire.Cover(quarter.Fire, Plan.Lamp, new(0.7f, 0.3f, 0.7f), (uint)Stuff.Oil, OilAmount);
        engine.Fire.Flare(quarter.Fire, Plan.Lamp, new(0.5f), LampJoules);
        return "fell";
    }

    [DebugCommand("quarter.torch", Description = "Holds a torch of so many watts to a point, or takes it away with none.")]
    public string Torch(float x, float y, float z, float watts)
    {
        if (watts <= 0) engine.Fire.RemoveTorch(quarter.Fire, FallenLamp);
        else engine.Fire.SetTorch(quarter.Fire, FallenLamp, new(x, y, z), watts);
        return $"{watts} W";
    }

    [DebugCommand("quarter.blast", Description = "Sets off so many kilograms of TNT at x y z metres.")]
    public string BlastAt(float kilograms, float x, float y, float z)
    {
        SetOff(new(x, y, z), kilograms);
        return $"{kilograms} kg";
    }

    [DebugCommand("quarter.fuse", Description = "Lights the trail of powder to the kegs.")]
    public string Fuse()
    {
        things.LightTrail();
        return "lit";
    }

    [DebugCommand("quarter.alarm", Description = "The bell: everybody runs, dropping off ledges (true) or not (false).")]
    public string Alarm(bool drops)
    {
        folk.Drops = drops;
        folk.Alarm();
        return "rings";
    }

    [DebugCommand("quarter.sluice", Description = "Opens the sluice to the dock (true) or shuts it (false).")]
    public string Sluice(bool open)
    {
        quarter.GateWanted = open;
        return open ? "opens" : "shuts";
    }

    [DebugCommand("quarter.door", Description = "Opens a door (true) or shuts it (false), by its name.")]
    public string Door(string name, bool open)
    {
        int door = Array.FindIndex(Plan.Doors, plan => plan.Name == name);
        if (door < 0) return $"one of {string.Join(", ", Plan.Doors.Select(plan => plan.Name))}";
        quarter.Wanted[door] = open;
        return open ? "opens" : "shuts";
    }

    [DebugCommand("quarter.lightning", Description = "Lightning strikes at x z metres, on whatever is highest there.")]
    public string Lightning(float x, float z)
    {
        int vx = Plan.Of(x), vz = Plan.Of(z), y = Plan.Height - 1;
        while (y > 0 && quarter.Cells[vx, y, vz] == Stuff.None) y--;
        Vector3 at = new((vx + 0.5f) * Plan.Voxel, (y + 1) * Plan.Voxel, (vz + 0.5f) * Plan.Voxel);
        // A strike on water is on its surface.
        PlaceWaterSample water = engine.PlaceWater.Sample(quarter.Place, at + new Vector3(0, 0.02f, 0));
        if (water.Wet) at.Y = water.Surface;
        sky.Strike(at);
        SetOff(at + new Vector3(0, 0.2f, 0), BoltKilograms);
        engine.Fire.Flare(quarter.Fire, at, new(0.4f), BoltJoules);
        VoxelPlaceShockResult shock = engine.VoxelPlace.TraceShock(new VoxelPlaceShockRequest(quarter.Place, at, ShockReach, new[] { (uint)Stuff.Iron }));
        foreach (VoxelPlaceShocked piece in shock.Shocked.Span)
            if (chance.Next(4) == 0) engine.Presentation.EmitParticles(ParticleEffects.Sparks(piece.At, Vector3.UnitY, (ulong)chance.Next(), 12, 3));
        return string.Create(CultureInfo.InvariantCulture, $"struck {at}, {shock.Shocked.Length} pieces of water carry it");
    }

    [DebugCommand("quarter.inspect", Description = "Read-only: what stands, burns, drifts, flows and flees, and what each system costs.")]
    public string Inspect()
    {
        FireReadout fire = engine.Fire.Read(quarter.Fire);
        SmokeReadout smoke = engine.Smoke.Read(quarter.Place);
        PlaceWaterReadout water = engine.PlaceWater.Read(quarter.Place);
        BlastReadout blast = engine.Blast.Read(quarter.Blast);
        VoxelPlaceReadout place = engine.VoxelPlace.Read(quarter.Place);
        CrowdReadout crowd = folk.Readout;
        CollisionNavigationReplaceReceipt ways = folk.Navigation;
        PlaceWaterRoom Room(Box box) => engine.PlaceWater.ReadRoom(new(quarter.Place, box.Low, box.High));
        return string.Create(CultureInfo.InvariantCulture, $"""
            time {time:0.0} s, update {updateMs:0.00} ms, worst of the last second {worstMs:0.00}, built in {quarter.BuiltMilliseconds:0} ms
            place: {place.CellsX}x{place.CellsY}x{place.CellsZ} cells, {place.Pockets} pockets, {place.Openings} openings, {place.Reads} readings, last {place.CellsRead} cells in {place.ReadMicroseconds / 1000.0:0.0} ms, pending {place.Pending}
            fire: {fire.Burning} burn, {fire.Watts / 1e6:0.0} MW, step {fire.StepMicroseconds / 1000.0:0.0} ms, load {fire.Load:P1}, behind {fire.PendingSeconds:0.00} s, dropped {fire.DroppedSeconds:0.00}, burnt {quarter.Burnt}
            smoke: {smoke.Smoke:0} g, {smoke.SmokeVented:0} vented, {smoke.Cells} cells, step {smoke.StepMicroseconds / 1000.0:0.0} ms, picture {smoke.DrawMicroseconds / 1000.0:0.0} ms, load {smoke.Load:P1}, behind {smoke.PendingSeconds:0.00} s, dropped {smoke.DroppedSeconds:0.00}
            water: {water.Volume:0.0} m3, given {water.Given:0.0}, {water.Moving} cells move, {water.Streams} streams, step {water.StepMicroseconds / 1000.0:0.0} ms, surface {water.SurfaceMicroseconds / 1000.0:0.0} ms, load {water.Load:P1}, dropped {water.DroppedSeconds:0.00}
            tavern cellar {Room(Plan.TavernCellar).Volume:0.0} m3, powder cellar {Room(Plan.PowderCellar).Volume:0.0} m3, dock {Room(Plan.Dock).Volume:0.0} m3
            blast: {blast.Charges} charges, {quarter.Broken} broke, {blast.Awake} cells awake, behind {blast.PendingSeconds:0.00} s, dropped {blast.DroppedSeconds:0.00}, work {blast.WorkMicroseconds / 1000.0:0} ms
            things: {things.Count}, {things.KegsLeft} kegs, {quarter.FallenCount} pieces fell, barge {things.BargeAt?.ToString() ?? "gone"}
            people: {folk.How(Mood.Calm)} calm, {folk.How(Mood.Flees)} flee, {folk.How(Mood.Thrown) + folk.How(Mood.Lies)} down, {folk.How(Mood.Swims)} swim, {folk.How(Mood.Out)} out ({string.Join(", ", Plan.Exits.Select((exit, at) => $"{exit.Name} {folk.By[at]}"))}), {crowd.NoWay} no way, step {crowd.StepMicroseconds / 1000.0:0.00} ms, {folk.Danger.Cells} cells dear
            show: {show?.Name ?? "none"}
            ways: {ways.WalkableCellCount} cells in {ways.DerivationMicroseconds / 1000.0:0} ms
            """);
    }

    [DebugCommand("quarter.without", Description = "Leaves out some of nothing, people, water, smoke and flames, to see what each costs. Of the last two only the drawing goes, at once; the others start over.")]
    public string Leave(string parts)
    {
        if (!Enum.TryParse(parts, true, out Without left)) return "a list of nothing, people, water, smoke, flames";
        bool over = ((left ^ without) & (Without.People | Without.Water)) != 0;
        without = left;
        if (over) Reset();
        else quarter.Draw(without);
        return $"without {without}";
    }

    [DebugCommand("quarter.parts", Description = "What the update spent on each part since this was last asked.")]
    public string Parts() => clock.Read();

    [DebugCommand("quarter.people", Description = "Read-only: so many of those who have not got out: how they are, where, and which way they want.")]
    public string People(int most) => folk.Left(most);

    [DebugCommand("quarter.ways", Description = "Read-only: the floors one can stand on in the columns from x z to x z.")]
    public string Ways(float x0, float z0, float x1, float z1) => folk.Ways(new(x0, 0, z0), new(x1, 0, z1));

    [DebugCommand("quarter.count", Description = "Read-only: how many voxels of what stand between two corners.")]
    public string Count(float x0, float y0, float z0, float x1, float y1, float z1)
    {
        Box box = Box.Of(x0, y0, z0, x1, y1, z1);
        Dictionary<Stuff, int> found = [];
        for (int z = box.Z0; z < box.Z1; z++)
            for (int y = box.Y0; y < box.Y1; y++)
                for (int x = box.X0; x < box.X1; x++) found[quarter.Cells[x, y, z]] = found.GetValueOrDefault(quarter.Cells[x, y, z]) + 1;
        return string.Join(", ", found.OrderBy(kind => kind.Key).Select(kind => $"{kind.Key} {kind.Value}"));
    }

    private (Quarter, Things, Folk, Visitor) Build()
    {
        Quarter built = new(engine, look, clock, without) { Wind = Breezy * Breeze };
        Things lying = new(engine, built);
        return (built, lying, new(engine, built, shown, clock, without.HasFlag(Without.People) ? 0 : Population), new(engine, Entrance));
    }

    /// <summary>What flies of what a blast or a shot breaks.</summary>
    private static BlastSplinters Splinters(uint slot) => (Stuff)slot switch
    {
        Stuff.Glass => BlastSplinters.Glass,
        Stuff.Boards or Stuff.Timber or Stuff.Shingle or Stuff.Char => BlastSplinters.Timber,
        _ => BlastSplinters.Masonry,
    };

    private void SetOff(Vector3 at, float kilograms) => SetOff([(at, kilograms)]);

    /// <summary>What goes off in one moment is one flash.</summary>
    private void SetOff(List<(Vector3 At, float Kilograms)> charges)
    {
        if (charges.Count == 0) return;
        engine.Blast.Detonate(new(quarter.Blast, charges.Select(charge => new BlastCharge(charge.At, charge.Kilograms * BlastConvenience.TntJoules, SmokePerKilogram * charge.Kilograms)).ToArray()));
        float all = charges.Sum(charge => charge.Kilograms);
        Vector3 middle = charges.Aggregate(Vector3.Zero, (sum, charge) => sum + charge.At * charge.Kilograms) / all;
        blasts.GoesOff(middle, all);
        folk.Hear(middle, all);
        sounds.Bang(middle, all, EyeAt);
    }

    /// <summary>The torch in the visitor's hand is held to what is ahead of it.</summary>
    private void Carry()
    {
        if (torch)
        {
            SpatialHit hit = quarter.Aim(EyeAt, Forward);
            float far = hit.Present ? Math.Min((float)hit.Distance - Plan.Voxel / 2, TorchReach) : TorchReach / 2;
            engine.Fire.SetTorch(quarter.Fire, HeldTorch, EyeAt + Forward * far, TorchWatts);
        }
        else if (torchWas) engine.Fire.RemoveTorch(quarter.Fire, HeldTorch);
        torchWas = torch;
    }

    private void Choose(PhysicalInputState keys)
    {
        if (keys.Pressed(PointerButton.Primary)) ShootHole();
        torch = keys.Held(PointerButton.Secondary);
        if (keys.Pressed(KeyboardControl.KeyG)) things.Throw(EyeAt, Forward);
        if (keys.Pressed(KeyboardControl.KeyO) && quarter.Aim(EyeAt, Forward) is { Present: true } spill)
            engine.Fire.Cover(quarter.Fire, EyeAt + Forward * (float)spill.Distance, new(0.6f, 0.3f, 0.6f), (uint)Stuff.Oil, OilAmount);
        if (keys.Pressed(KeyboardControl.KeyF)) Fuse();
        if (keys.Pressed(KeyboardControl.KeyB)) Alarm(true);
        if (keys.Pressed(KeyboardControl.KeyU)) quarter.GateWanted ^= true;
        if (keys.Pressed(KeyboardControl.KeyE)) Nearest();
        if (keys.Pressed(KeyboardControl.KeyL) && quarter.Aim(EyeAt, Forward) is { Present: true } struck)
        {
            Vector3 at = EyeAt + Forward * (float)struck.Distance;
            Lightning(at.X, at.Z);
        }
        if (keys.Pressed(KeyboardControl.KeyK)) DropLamp();
        if (keys.Pressed(KeyboardControl.KeyN)) sky.Night ^= true;
        if (keys.Pressed(KeyboardControl.KeyP)) Weather(quarter.Wind.Length(), MathF.Atan2(quarter.Wind.Z, quarter.Wind.X) * 180 / MathF.PI, quarter.Rain switch { 0 => Shower, Shower => Cloudburst, _ => 0 });
        if (keys.Pressed(KeyboardControl.KeyV)) Weather(quarter.Wind.Length() switch { 0 => Breeze, < Gale => Gale, _ => 0 }, 173, quarter.Rain);
        if (keys.Pressed(KeyboardControl.KeyH)) PlayShow(show is null);
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        if (keys.Pressed(KeyboardControl.KeyQ))
        {
            show = null;
            View("visitor");
        }
        foreach ((KeyboardControl key, string view) in ViewKeys)
            if (keys.Pressed(key))
            {
                show = null;
                View(view);
            }
    }

    private void ShootHole()
    {
        SpatialHit hit = quarter.Aim(EyeAt, Forward);
        float reach = hit.Present ? (float)hit.Distance : 60;
        if (things.Knock(EyeAt, Forward, reach) || !hit.Present) return;
        Vector3 at = EyeAt + Forward * (reach + Plan.Voxel / 2);
        (int count, Stuff of) = quarter.Shoot(at, HoleRadius);
        if (count > 0) blasts.Break(at - Forward * Plan.Voxel, -Forward * 4, (uint)of, count, new(0.1f));
        things.Refloat();
    }

    /// <summary>Opens or shuts the door that is nearest to what one looks at.</summary>
    private void Nearest()
    {
        const float reach = 4;
        SpatialHit hit = quarter.Aim(EyeAt, Forward);
        Vector3 at = EyeAt + Forward * (hit.Present ? Math.Min((float)hit.Distance, reach) : 1.5f);
        int door = Enumerable.Range(0, Plan.Doors.Length).MinBy(door => Vector3.Distance(Plan.Doors[door].Shut.Middle, at));
        if (Vector3.Distance(Plan.Doors[door].Shut.Middle, at) < reach) quarter.Wanted[door] ^= true;
    }

    private Vector3 EyeAt => outside ?? visitor.Eye;

    private Vector3 Forward => new(MathF.Sin(aim.YawRadians) * MathF.Cos(aim.PitchRadians), MathF.Sin(aim.PitchRadians), -MathF.Cos(aim.YawRadians) * MathF.Cos(aim.PitchRadians));

    private Vector3 Right => new(MathF.Cos(aim.YawRadians), 0, MathF.Sin(aim.YawRadians));

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(EyeAt, EyeAt + Forward, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, FieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private void Show()
    {
        ulong id = FirstFixed;
        foreach ((Appearance around, bool casts) in look.Around) shown.Put(id++, around, Vector3.Zero, Vector3.One, casts);
        shown.Put(id++, waterBeyond, Vector3.Zero, Vector3.One, false);
        VoxelPlaceSolid gate = quarter.Gate;
        shown.Put(id++, look[Kind.Door], gate.Center, gate.HalfExtents * 1.98f);
        for (int door = 0; door < Plan.Doors.Length; door++)
        {
            if (quarter.Gone[door]) continue;
            VoxelPlaceSolid leaf = quarter.Leaf(door);
            shown.Put(FirstDoorFact + (ulong)door, look[Kind.Door], new Transform(leaf.Center, leaf.Rotation, leaf.HalfExtents * 2));
        }
        const float lampWide = 0.16f, lampTall = 0.24f, fuseThick = 0.025f;
        for (int at = 0; at < Plan.Lamps.Length; at++)
        {
            shown.Put(LampFact + (ulong)at * 2, look[Kind.Lamp], Plan.Lamps[at] + new Vector3(0, lampTall / 2 + 0.03f, 0), new(lampWide * 1.3f, 0.06f, lampWide * 1.3f), false);
            if (sky.Lit[at]) shown.Put(LampFact + (ulong)at * 2 + 1, look[Kind.LampLit], Plan.Lamps[at], new(lampWide, lampTall, lampWide), false);
        }
        float gone = things.Burnt;
        for (int at = 1; at < Things.Trail.Length; at++)
        {
            Vector3 from = Things.Trail[at - 1], along = Things.Trail[at] - from;
            gone -= along.Length();
            if (gone > -along.Length())
            {
                if (gone >= 0) continue;
                from = things.Spark ?? from;
                along = Things.Trail[at] - from;
            }
            Quaternion turn = Quaternion.CreateFromYawPitchRoll(MathF.Atan2(along.X, along.Z), -MathF.Asin(along.Y / along.Length()), 0);
            shown.Put(FuseFact + (ulong)at, look[Kind.Fuse], new Transform(from + along / 2, turn, new(fuseThick, fuseThick, along.Length())), false);
        }
        if (things.Spark is { } spark) shown.Put(FuseFact, look[Kind.FuseBurnt], spark + new Vector3(0, 0.03f, 0), new(0.06f), false);
        if (sky.Flashes) Bolt();
        things.Show(shown, look);
        folk.Show(shown);
        shown.Send();
    }

    /// <summary>A crooked line of light from the clouds to where it struck.</summary>
    private void Bolt()
    {
        const int parts = 14;
        const float from = 60, wide = 3, thick = 0.09f;
        Random crooked = new((int)(sky.BoltAt.X * 1_000));
        Vector3 at = sky.BoltAt;
        for (int part = 0; part < parts; part++)
        {
            Vector3 next = at + new Vector3((crooked.NextSingle() - 0.5f) * wide, from / parts, (crooked.NextSingle() - 0.5f) * wide), along = next - at;
            Quaternion turn = Quaternion.CreateFromYawPitchRoll(MathF.Atan2(along.X, along.Z), -MathF.Asin(along.Y / along.Length()), 0);
            shown.Put(BoltFact + (ulong)part, look[Kind.Bolt], new Transform(at + along / 2, turn, new(thick, thick, along.Length() * 1.02f)), false);
            at = next;
        }
    }

    private void PublishHud()
    {
        FireReadout fire = engine.Fire.Read(quarter.Fire);
        SmokeReadout smoke = engine.Smoke.Read(quarter.Place);
        BlastReadout blast = engine.Blast.Read(quarter.Blast);
        hudValue.Clear();
        uint root = hudValue.Object(
            ("calm", hudValue.Number(folk.How(Mood.Calm))), ("flee", hudValue.Number(folk.How(Mood.Flees))), ("down", hudValue.Number(folk.How(Mood.Thrown) + folk.How(Mood.Lies))),
            ("out", hudValue.Number(folk.How(Mood.Out))), ("burning", hudValue.Number(burning.Count)), ("megawatts", hudValue.Number(burning.Sum(one => one.Watts) / 1e6)), ("smoke", hudValue.Number(smoke.Smoke)),
            ("cellar", hudValue.Number(engine.PlaceWater.ReadRoom(new(quarter.Place, Plan.TavernCellar.Low, Plan.TavernCellar.High)).Volume)), ("kegs", hudValue.Number(things.KegsLeft)),
            ("rain", hudValue.Number(quarter.Rain)), ("wind", hudValue.Number(quarter.Wind.Length())), ("behind", hudValue.Number(Math.Max(blast.PendingSeconds, Math.Max(fire.PendingSeconds, smoke.PendingSeconds)))),
            ("update", hudValue.Number(updateMs)));
        hudPublisher.Publish(hudValue, root);
    }
}
