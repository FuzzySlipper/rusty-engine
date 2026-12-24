using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpImpacts;

/// <summary>
/// A yard to knock things over in, heard through <c>engine.Impacts</c>: the yard has no clip of its own. The product says what
/// its seven materials sound like, which voxels and bodies are made of them, and that its world is heard.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "impacts", Contract = "impacts.hud.v1";
    private const double FieldOfView = 70, Near = 0.05, Far = 120;
    private const float ThrowSpeed = 9, RamSpeed = 14, RamRise = 2.4f, RamApart = 1, PushSpeed = 4, MostPush = 900, PushReach = 3;
    private const int ThrowEverySteps = 12;
    private static readonly Vector3 Gravity = new(0, -9.81f, 0), Spawn = new(0, 1.7f, 4), RamFrom = new(0, 0.8f, -1);
    private const int Rams = 5;
    private const ulong SunId = 1, SkyId = 2;
    private static readonly KeyboardControl[] ThingKeys =
    [
        KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3, KeyboardControl.Digit4, KeyboardControl.Digit5,
        KeyboardControl.Digit6, KeyboardControl.Digit7, KeyboardControl.Digit8, KeyboardControl.Digit9, KeyboardControl.Digit0,
    ];

    private readonly IEngineContext engine;
    private readonly Yard yard;
    private readonly DynamicsWorld world;
    private readonly Things things;
    private readonly Walker walker;
    private readonly ImpactMaterial[] materials;
    private readonly Camera camera;
    private readonly Light sun, sky;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private LookState aim;
    private int chosen;
    private uint step, thrown;
    private bool heard = true;
    private string last = "nothing yet";
    private uint contacts, mostContacts;
    private int blows, mostBlows;
    private double solver, mostSolver;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        yard = new(engine);
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(Gravity));
        engine.Dynamics.BindWorldCollision(new(world, yard.Session));
        engine.Audio.SetAcousticSpace(yard.Session);
        materials = Yard.All.Select(stuff => new ImpactMaterial((uint)stuff, Sound(stuff))).ToArray();
        SetSounds();
        engine.Impacts.Listen(world);
        things = new(engine, world);
        walker = new(engine.Dynamics, world, Spawn);
        engine.Impacts.Silence(walker.Body);
        camera = engine.CameraView.CreateCamera(CameraDescriptor());
        engine.CameraView.SetActiveCamera(camera);
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new(LightKind.Directional, new(1, 0.95f, 0.85f), 1.5f, true, Vector3.Zero,
            Vector3.Normalize(new(0.5f, -1, -0.6f)), false, 0, 0, 0, 0, LightShadowIntent.Requested)));
        sky = engine.Graphics.CreateLight(new(SkyId, false, 0, LightDescriptor.Hemisphere(new(0.55f, 0.7f, 1), new(0.3f, 0.3f, 0.25f), 0.4f)));
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        Publish();
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        PhysicalInputState keys = input.Physical;
        for (int index = 0; index < ThingKeys.Length; index++)
            if (keys.Pressed(ThingKeys[index])) chosen = index;
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        if (keys.Pressed(KeyboardControl.KeyE)) Ram();
        if (keys.Pressed(KeyboardControl.KeyM)) Hear(!heard);
        if (keys.Pressed(PointerButton.Secondary)) Push();
        for (uint index = 0; index < update.Facts.AdmittedStepCount; index++)
            Step((float)update.Facts.FixedDeltaSeconds, frame, index == 0);
        Publish();
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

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

    [DebugCommand("impacts.drop", Description = "Drops a thing (crate, barrel, pebble, boulder, brick, drum, pipe, bottle, bone or clod) from a height over a strip (wood, stone, brick, metal, glass, bone or earth), 3 m from the middle.")]
    public string Drop(string thing, string strip, float height)
    {
        if (Thing.All.FirstOrDefault(each => each.Name == thing) is not { } found) return $"no thing {thing}";
        if (!Enum.TryParse(strip, true, out Stuff stuff)) return $"no strip {strip}";
        things.Throw(found, new(Yard.Middle(stuff), height, 3), Vector3.Zero, new(1, 0.5f, 2));
        return $"{found.Mass:F2} kg onto {stuff}";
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

    [DebugCommand("impacts.tune", Description = "How a material (wood, stone, brick, metal, glass, bone or earth) sounds: how much higher, longer, brighter and louder than as made, and how much louder the recorded hits in it are. 1 1 1 1 1 is as made.")]
    public string Tune(string material, float pitch, float ring, float brightness, float volume, float recorded)
    {
        if (!Enum.TryParse(material, true, out Stuff stuff)) return $"no material {material}";
        int at = Array.FindIndex(materials, each => each.Id == (uint)stuff);
        materials[at] = materials[at] with { Pitch = pitch, Ring = ring, Brightness = brightness, Volume = volume, Recorded = recorded };
        SetSounds();
        return $"{stuff}: pitch {pitch}, ring {ring}, brightness {brightness}, volume {volume}, recorded {recorded}";
    }

    [DebugCommand("impacts.inspect", Description = "Read-only: what was last heard, and the contacts, blows and solver time of a step at most since the last reset.")]
    public string Inspect() => FormattableString.Invariant(
        $"step {step}, {things.Count} bodies, {contacts} contacts (at most {mostContacts}), {blows} touches (at most {mostBlows}), stepping {solver:F2} ms (at most {mostSolver:F2}); last {last}");

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        hud.Dispose();
        sky.Dispose();
        sun.Dispose();
        camera.Dispose();
        walker.Dispose();
        things.Dispose();
        world.Dispose();
        yard.Dispose();
    }

    private void SetSounds() => engine.Impacts.SetSounds(new ImpactSoundsRequest(
        materials.ToArray(), Yard.All.Select(stuff => new ImpactVoxel((uint)stuff, (uint)stuff)).ToArray()));

    private static ImpactSound Sound(Stuff stuff) => stuff switch
    {
        Stuff.Wood => ImpactSound.Wood,
        Stuff.Stone => ImpactSound.Stone,
        Stuff.Brick => ImpactSound.Brick,
        Stuff.Metal => ImpactSound.Metal,
        Stuff.Glass => ImpactSound.Glass,
        Stuff.Bone => ImpactSound.Bone,
        _ => ImpactSound.Earth,
    };

    private void Step(float seconds, FpsInputFrame frame, bool first)
    {
        step++;
        LookReceipt facing = Facing();
        Vector3 ahead = Vector3.Cross(Vector3.UnitY, facing.Right), from = walker.Center;
        if (input.Physical.Held(PointerButton.Primary) && step - thrown >= ThrowEverySteps)
        {
            thrown = step;
            things.Throw(Thing.All[chosen], walker.Eye + facing.Forward * 0.9f, facing.Forward * ThrowSpeed, facing.Right * -4);
        }
        walker.Walk(ahead * frame.Movement.Y + facing.Right * frame.Movement.X, frame.SprintHeld, first && frame.JumpPressed, true);
        long began = Stopwatch.GetTimestamp();
        contacts = things.Step(seconds);
        solver = Stopwatch.GetElapsedTime(began).TotalMilliseconds;
        walker.Follow();
        if (heard && walker.Footfall(from, frame.SprintHeld) is { } foot)
            engine.Impacts.Strike(foot.At, (uint)Stuff.Earth, foot.Mass, foot.Speed, (uint)Yard.Ground(foot.At.X));
        Listen();
    }

    /// <summary>What a game reads of the same contacts: here the loudest, for the screen.</summary>
    private void Listen()
    {
        ReadOnlySpan<Impact> impacts = heard ? engine.Impacts.Read(world).Span : [];
        blows = impacts.Length;
        (mostContacts, mostBlows, mostSolver) = (Math.Max(mostContacts, contacts), Math.Max(mostBlows, blows), Math.Max(mostSolver, solver));
        if (blows == 0) return;
        Impact loudest = impacts[0];
        last = FormattableString.Invariant(
            $"{loudest.Kind} of {things.Name(loudest.First)} ({(Stuff)loudest.FirstMaterial}) and {things.Name(loudest.Second)} ({(Stuff)loudest.SecondMaterial}) at {loudest.Speed:F1} m/s, {loudest.Energy:F1} J");
    }

    private void Push()
    {
        LookReceipt facing = Facing();
        DynamicsRayHit hit = engine.Dynamics.CastRay(
            new DynamicsRayCastRequest(world, walker.Eye, facing.Forward, PushReach) with { Ignore = walker.Body });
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

    private CameraDescriptor CameraDescriptor() => new(
        new(walker.Eye, float.RadiansToDegrees(aim.PitchRadians), float.RadiansToDegrees(aim.YawRadians)), CameraBasisMode.Derived, default,
        new(CameraProjectionKind.Perspective, FieldOfView, 0, Near, Far), CameraViewports.Full);
}
