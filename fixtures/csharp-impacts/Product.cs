using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.FirstPerson;
using Rusty.Engine.Input;
using Rusty.Engine.Options;

namespace CsharpImpacts;

/// <summary>
/// A yard to knock things over in, heard through <c>engine.Impacts</c>: the yard has no clip of its own. The product says what
/// its materials sound like, which voxels and bodies are made of them, and that its world is heard.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "impacts", Contract = "impacts.hud.v1";
    private const double Near = 0.05, Far = 120;
    private const float FieldOfView = 70;
    private const float RamSpeed = 14, RamRise = 2.4f, RamApart = 1, PushSpeed = 4, MostPush = 900, PushReach = 3;
    private const int ThrowEverySteps = 12, SampleAfterSteps = 24, StepsASecond = 60;
    /// <summary>A hammer, and how fast it comes down; and what lets one hear a material that was tuned.</summary>
    private const float HammerMass = 1.5f, HammerSpeed = 7, SampleMass = 12, SampleSpeed = 4, SampleAhead = 2;
    private static readonly Vector3 Gravity = new(0, -9.81f, 0), Spawn = new(0, 1.7f, 4), RamFrom = new(0, 0.8f, -1);
    private const int Rams = 5;
    private const ulong SunId = 1, SkyId = 2;

    private readonly IEngineContext engine;
    private readonly Yard yard;
    private readonly DynamicsWorld world;
    private readonly Things things;
    private readonly Walker walker;
    private readonly Sounds sounds;
    private readonly Camera camera;
    private readonly Light sun, sky;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input;
    private readonly PlayerOptions options;
    private readonly HeadBob bob = new(Player.Bob);

    private LookState aim;
    private int chosen;
    private uint step, thrown;
    private uint sampleAt, walksUntil;
    private uint sampled;
    private bool heard = true;
    private string last = "nothing yet";
    private uint contacts, mostContacts;
    private int blows, mostBlows;
    private double solver, mostSolver;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        input = new(engine, FpsInputConfig.Standard with { FieldOfViewDegrees = FieldOfView, MovesCamera = true }, Player.Actions);
        options = new(engine, Player.ThrowSpeed, Player.Breaks);
        options.Use(PlayerOptionPart.InterfaceSize);
        options.Use(PlayerOptionPart.TextSize);
        options.Use(PlayerOptionPart.StrongerContrast);
        yard = new(engine);
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(Gravity));
        engine.Dynamics.BindWorldCollision(new(world, yard.Session));
        engine.Audio.SetAcousticSpace(yard.Session);
        sounds = new(engine, context.Content);
        engine.Impacts.Listen(world);
        things = new(engine, world);
        walker = new(engine.Dynamics, world, yard, Spawn);
        engine.Impacts.Silence(walker.Body);
        camera = engine.CameraView.CreateCamera(CameraDescriptor());
        engine.CameraView.SetActiveCamera(camera);
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new(LightKind.Directional, new(1, 0.95f, 0.85f), 0.8f, true, Vector3.Zero,
            Vector3.Normalize(new(0.5f, -1, -0.6f)), false, 0, 0, 0, 0, LightShadowIntent.Requested)));
        sky = engine.Graphics.CreateLight(new(SkyId, false, 0, LightDescriptor.Hemisphere(new(0.55f, 0.7f, 1), new(0.3f, 0.3f, 0.25f), 0.3f)));
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        Publish();
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        foreach (ContentChange change in update.ContentChanges)
            if (change.Path == Sounds.TuningPath) sounds.Read();
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        PlayerControls keys = input.Controls;
        if (keys.Pressed(Player.Next)) chosen = (chosen + 1) % Thing.All.Length;
        if (keys.Pressed(Player.Previous)) chosen = (chosen + Thing.All.Length - 1) % Thing.All.Length;
        if (keys.Pressed(Player.WallWhole)) Reset();
        if (keys.Pressed(Player.IronBalls)) Ram();
        if (keys.Pressed(Player.Push)) Push();
        if (keys.Pressed(Player.Hammer)) Hammer();
        Vector3 from = walker.Center;
        for (uint index = 0; index < update.Facts.AdmittedStepCount; index++)
            Step((float)update.Facts.FixedDeltaSeconds, frame, index == 0);
        Bob(update.Facts.HostElapsedSeconds, walker.Center - from);
        Publish();
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Controls.DropAll();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar)
    {
        registrar.Register(this);
        registrar.Register(new TunablesDebugModule(engine.ContentSource, sounds.Page));
    }

    [DebugCommand("impacts.reset", Description = "Builds the wall again and takes away what was thrown.")]
    public string Reset()
    {
        things.Reset();
        (contacts, mostContacts, blows, mostBlows, solver, mostSolver) = (0, 0, 0, 0, 0, 0);
        last = "nothing yet";
        return "reset";
    }

    [DebugCommand("impacts.ram", Description = "Throws a row of iron balls at the foot of the brick wall, which comes down.")]
    public string Ram()
    {
        for (int index = 0; index < Rams; index++)
            things.Throw(Thing.Ram, RamFrom + (index - (Rams - 1) / 2f) * RamApart * Vector3.UnitX, new(0, RamRise, -RamSpeed), Vector3.Zero);
        return $"{Rams} of {Thing.Ram.Mass:F0} kg at {RamSpeed} m/s";
    }

    [DebugCommand("impacts.drop", Description = "Drops a thing (crate, barrel, pebble, boulder, brick, drum, pipe, bottle, bone, clod or crystal) from a height over a strip (wood, stone, brick, metal, glass, bone, earth or crystal), 3 m from the middle.")]
    public string Drop(string thing, string strip, float height)
    {
        if (Thing.All.FirstOrDefault(each => each.Name == thing) is not { } found) return $"no thing {thing}";
        if (!Enum.TryParse(strip, true, out Stuff stuff)) return $"no strip {strip}";
        things.Throw(found, new(Yard.Middle(stuff), height, 3), Vector3.Zero, new(1, 0.5f, 2));
        return $"{found.Mass:F2} kg onto {stuff}";
    }

    [DebugCommand("impacts.throw", Description = "Throws a thing from the walker's eye the way it looks, in metres a second.")]
    public string Throw(string thing, float speed)
    {
        if (Thing.All.FirstOrDefault(each => each.Name == thing) is not { } found) return $"no thing {thing}";
        Throw(found, Facing(), speed);
        return $"{found.Mass:F2} kg at {speed} m/s";
    }

    [DebugCommand("impacts.hammer", Description = "Strikes what the walker looks at within reach, which may break.")]
    public string Hammer()
    {
        LookReceipt facing = Facing();
        DynamicsRayHit hit = Reach(facing);
        if (yard.Along(walker.Eye, facing.Forward, PushReach) is { } away && !(hit.Hit && hit.Distance < away))
        {
            Vector3 at = walker.Eye + away * facing.Forward;
            Stuff ground = yard.At(at + 0.05f * facing.Forward);
            engine.Impacts.Strike(at, (uint)Stuff.Metal, HammerMass, HammerSpeed, (uint)ground);
            return $"{ground}";
        }
        if (things.Find(hit.Body).Thing is not { Stuff: Stuff struck }) return "nothing in reach";
        engine.Impacts.Strike(hit.Point, (uint)Stuff.Metal, HammerMass, HammerSpeed, (uint)struck);
        things.Push(hit, facing.Forward, PushSpeed, HammerMass * HammerSpeed);
        things.Break(hit.Body, HammerSpeed);
        return $"{struck}";
    }

    [DebugCommand("impacts.walk", Description = "Walks the way the walker looks for so many seconds, which its footsteps sound of.")]
    public string Walk(float seconds)
    {
        walksUntil = step + (uint)(seconds * StepsASecond);
        return "walking";
    }

    [DebugCommand("impacts.place", Description = "Puts the walker's eye at x y z metres, looking at x y z.")]
    public string Place(float x, float y, float z, float targetX, float targetY, float targetZ)
    {
        Vector3 eye = new(x, y, z), along = new Vector3(targetX, targetY, targetZ) - eye;
        walker.PlaceEye(eye);
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return "placed";
    }

    [DebugCommand("impacts.hear", Description = "Hears the world's contacts, or none of them.")]
    public string Hear(bool on)
    {
        heard = on;
        if (on) engine.Impacts.Listen(world);
        else engine.Impacts.Ignore(world);
        return on ? "heard" : "silent";
    }

    [DebugCommand("impacts.inspect", Description = "Read-only: what was last heard, and the contacts, blows and solver time of a step at most since the last reset.")]
    public string Inspect() => FormattableString.Invariant(
        $"step {step}, {things.Count} bodies, {contacts} contacts (at most {mostContacts}), {blows} touches (at most {mostBlows}), stepping {solver:F2} ms (at most {mostSolver:F2}); last {last}");

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        options.Dispose();
        input.Dispose();
        hud.Dispose();
        sky.Dispose();
        sun.Dispose();
        camera.Dispose();
        walker.Dispose();
        things.Dispose();
        world.Dispose();
        sounds.Dispose();
        yard.Dispose();
    }

    private void Step(float seconds, FpsInputFrame frame, bool first)
    {
        step++;
        LookReceipt facing = Facing();
        Vector3 ahead = Vector3.Cross(Vector3.UnitY, facing.Right), from = walker.Center;
        if (input.Controls.Held(Player.Throw) && step - thrown >= ThrowEverySteps)
        {
            thrown = step;
            Throw(Thing.All[chosen], facing, options.Get(Player.ThrowSpeed));
        }
        walker.Walk(ahead * (step < walksUntil ? 1 : frame.Movement.Y) + facing.Right * frame.Movement.X, frame.SprintHeld, first && frame.JumpPressed, true);
        long began = Stopwatch.GetTimestamp();
        contacts = things.Step(seconds);
        solver = Stopwatch.GetElapsedTime(began).TotalMilliseconds;
        walker.Follow();
        if (heard && walker.Footfall(from, frame.SprintHeld) is { } foot)
            engine.Impacts.Strike(foot.At, (uint)Stuff.Earth, foot.Mass, foot.Speed, (uint)Yard.Ground(foot.At.X));
        Listen();
        Sample(facing);
    }

    /// <summary>A blow on what was just tuned, once its sounds are made.</summary>
    private void Sample(LookReceipt facing)
    {
        if (sounds.Tuned is { } tuned) (sampled, sampleAt, sounds.Tuned) = (tuned, step + SampleAfterSteps, null);
        if (step == sampleAt)
            engine.Impacts.Strike(walker.Eye + facing.Forward * SampleAhead, sampled, SampleMass, SampleSpeed);
    }

    private void Throw(Thing thing, LookReceipt facing, float speed) =>
        things.Throw(thing, walker.Eye + facing.Forward * 0.9f, facing.Forward * speed, facing.Right * -4);

    /// <summary>What a game reads of the same contacts: here the loudest, for the screen, and what breaks.</summary>
    private void Listen()
    {
        ReadOnlySpan<Impact> impacts = heard ? engine.Impacts.Read(world).Span : [];
        blows = impacts.Length;
        (mostContacts, mostBlows, mostSolver) = (Math.Max(mostContacts, contacts), Math.Max(mostBlows, blows), Math.Max(mostSolver, solver));
        if (blows == 0) return;
        Impact loudest = impacts[0];
        last = FormattableString.Invariant(
            $"{loudest.Kind} of {things.Name(loudest.First)} ({Sounds.Named(loudest.FirstMaterial)}) and {things.Name(loudest.Second)} ({Sounds.Named(loudest.SecondMaterial)}) at {loudest.Speed:F1} m/s, {loudest.Energy:F1} J");
        List<Impact>? broken = null;
        foreach (Impact impact in impacts)
            if (impact.Kind == ImpactKind.Blow && (impact.Speed >= Breaks(impact.First) || impact.Speed >= Breaks(impact.Second)))
                (broken ??= []).Add(impact);
        foreach (Impact impact in broken ?? [])
        {
            if (impact.Speed >= Breaks(impact.First)) things.Break(impact.First, impact.Speed);
            if (impact.Speed >= Breaks(impact.Second)) things.Break(impact.Second, impact.Speed);
        }
    }

    private float Breaks(DynamicsBodyReference body) => !options.Get(Player.Breaks) ? float.PositiveInfinity : things.Find(body).Thing?.Breaks ?? float.PositiveInfinity;

    private DynamicsRayHit Reach(LookReceipt facing) => engine.Dynamics.CastRay(
        new DynamicsRayCastRequest(world, walker.Eye, facing.Forward, PushReach) with { Ignore = walker.Body });

    private void Push()
    {
        LookReceipt facing = Facing();
        DynamicsRayHit hit = Reach(facing);
        if (hit.Hit) things.Push(hit, facing.Forward, PushSpeed, MostPush);
    }

    private LookReceipt Facing() => Look.Rebase(new(aim, aim, FpsInputConfig.Standard.PointerLookConfig));

    private void Publish()
    {
        engine.Graphics.PublishSnapshot(things.Facts.ToArray());
        engine.CameraView.UpdateCamera(new(camera, CameraDescriptor()));
        hudValue.Clear();
        uint root = hudValue.Object(
            ("thing", hudValue.String(Thing.All[chosen].Name)),
            ("heard", hudValue.Boolean(heard)),
            ("contacts", hudValue.Number(contacts)),
            ("blows", hudValue.Number(blows)),
            ("mostBlows", hudValue.Number(mostBlows)),
            ("stepMilliseconds", hudValue.Number(solver)),
            ("last", hudValue.String(last)));
        hudPublisher.Publish(hudValue, root);
    }

    /// <summary>The eye bobs as it walks, as much as the player wants; what it aims at does not.</summary>
    private void Bob(double seconds, Vector3 moved)
    {
        float walked = new Vector2(moved.X, moved.Z).Length();
        float speed = seconds > 0 ? walked / (float)seconds : 0;
        bob.Advance(seconds, walked, speed, true, Walker.WalkSpeed, Walker.RunSpeed, null);
        bob.Amount = input.CameraMotion;
    }

    private CameraDescriptor CameraDescriptor()
    {
        (Vector3 eye, CameraBasis basis) = bob.Apply(walker.Eye, Facing().Forward);
        return new(new(eye, float.RadiansToDegrees(aim.PitchRadians), float.RadiansToDegrees(aim.YawRadians)), CameraBasisMode.Explicit, basis,
            new(CameraProjectionKind.Perspective, input.FieldOfView(FieldOfView), 0, Near, Far), CameraViewports.Full);
    }
}
