using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpVoxelBodies;

/// <summary>
/// The voxel bodies corridor, to walk through and shoot to pieces. Each admitted step reads what is
/// fired, lands it on the bodies, and lets the world fall; drawing follows by itself, in whichever way
/// is chosen. The hero sequence fires the same shots at the same steps every time.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "voxel-bodies", Contract = "voxel-bodies.hud.v1";
    private const ulong CrateId = 1, DroneId = 2, FlashId = 1000;
    private const double WalkerFieldOfView = 70, Near = 0.05, Far = 120;
    private const uint FlashSteps = 3;
    private const float FlashIntensity = 9, FlashRange = 6;
    private static readonly Vector3 FlashColor = new(1, 0.72f, 0.38f);
    /// <summary>The muzzle flash from the eye, along the look's right, up and forward.</summary>
    private static readonly Vector3 Muzzle = new(0.12f, -0.14f, 0.45f);
    private static readonly KeyboardControl[] CameraKeys =
        [KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3, KeyboardControl.Digit4];

    private readonly IEngineContext engine;
    private readonly SceneFile scene;
    private readonly CellFiles cells;
    private readonly SceneLook look;
    private readonly Guns guns;
    private readonly Appearance crateLook, droneLook;
    private readonly Light flash;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);
    private readonly Measures measures = new();

    private Corridor corridor;
    private Walker walker;
    private LookState aim;
    private uint step, flashUntil;
    private bool flashing;
    private int drawing;
    /// <summary>The step of the hero sequence, or zero when it does not play.</summary>
    private uint hero;
    /// <summary>A view from outside the walker: a fixed one, or the step of the walk through the hall.</summary>
    private CameraFile? view;
    private int walk = -1;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        scene = SceneFile.Load(context.Content);
        cells = new(context.Content);
        look = new(engine, scene);
        guns = new(scene);
        crateLook = look.Prop(scene.Props.Single(prop => prop.Name == Corridor.CrateName));
        droneLook = look.Prop(scene.Props.Single(prop => prop.Name == Corridor.DroneName));
        flash = engine.Graphics.CreateLight(Flash(Vector3.Zero, false));
        Sounds.Set(engine.Impacts, scene);
        (corridor, walker) = Build();
        camera = engine.CameraView.CreateCamera(CameraDescriptor());
        engine.CameraView.SetActiveCamera(camera);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        Publish();
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        Choose();
        for (uint index = 0; index < update.Facts.AdmittedStepCount; index++)
            Step((float)update.Facts.FixedDeltaSeconds, frame, index == 0);
        if (update.Facts.AdmittedStepCount > 0) measures.Projection.Add(look.ProjectionMicroseconds / 1000);
        Publish();
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("bodies.reset", Description = "Puts the hall back as it was and the walker at its entrance.")]
    public string Reset()
    {
        guns.Reset();
        walker.Dispose();
        corridor.Dispose();
        (corridor, walker) = Build();
        hero = 0;
        walk = -1;
        view = null;
        measures.Clear();
        return "reset";
    }

    [DebugCommand("bodies.hero", Description = "Resets the hall and plays the hero sequence, seen from the wide view.")]
    public string Hero()
    {
        Reset();
        hero = 1;
        view = scene.Cameras[0];
        corridor.SendDrone();
        return $"{scene.DroneWay.Length} steps";
    }

    [DebugCommand("bodies.camera", Description = "Looks from a fixed view (wide, crater, fallen-door, wall), along the walk through the hall (walk), or from the walker's eyes (walker).")]
    public string Look(string name)
    {
        CameraFile? fixedView = scene.Cameras.FirstOrDefault(camera => camera.Name == name);
        if (fixedView is null && name is not ("walk" or "walker")) return $"no view {name}";
        view = fixedView;
        walk = name == "walk" ? 0 : -1;
        return name;
    }

    [DebugCommand("bodies.place", Description = "Puts the walker's eye at x y z metres, looking at x y z.")]
    public string Place(float x, float y, float z, float targetX, float targetY, float targetZ)
    {
        Vector3 eye = new(x, y, z), along = new Vector3(targetX, targetY, targetZ) - eye;
        walker.PlaceEye(eye);
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return Look("walker");
    }

    [DebugCommand("bodies.fire", Description = "Fires from the walker's eyes: round, spread or blast.")]
    public string Fire(string gun)
    {
        LookReceipt facing = Facing();
        Round[]? rounds = gun switch
        {
            "round" => guns.Fire(step, walker.Eye, facing),
            "spread" => guns.Spread(step, walker.Eye, facing),
            "blast" => guns.Blast(step, walker.Eye, facing),
            _ => null,
        };
        if (rounds is null) return $"no gun {gun}";
        Strike(rounds, []);
        Damage damage = corridor.LastDamage;
        return $"{damage.Destroyed} cells gone, {damage.Scorched} scorched, {damage.Pieces} pieces, {damage.Rubble} rubble";
    }

    [DebugCommand("bodies.crumble", Description = "Cuts a body, by its name in bodies.inspect, into blocks of so many cells an edge in one edit.")]
    public string Crumble(string name, uint edge) => corridor.Crumble(name, edge) is { } damage
        ? $"{damage.Destroyed} cells gone, {damage.Pieces} pieces, {damage.Rubble} rubble"
        : $"no body {name}";

    [DebugCommand("bodies.debris", Description = "How many cubes fly off of a body that is hit, 1500 after a reset and 0 for none, how many for each voxel that went, 1 after a reset, and of how many voxels a loose piece falls as a body, 8 after a reset.")]
    public string Debris(uint most, float share, uint smallestBody)
    {
        corridor.Debris = corridor.Debris with { Most = most, Share = share };
        corridor.RubbleBelow = smallestBody;
        return $"up to {most} cubes fly, {share} for each voxel that went, bodies from {smallestBody} voxels";
    }

    [DebugCommand("bodies.drone", Description = "Sends the drone along the hall, or back.")]
    public string Drone()
    {
        corridor.SendDrone();
        return "sent";
    }

    [DebugCommand("bodies.drawing", Description = "Draws the bodies another way: a name bodies.inspect lists, or next.")]
    public string Draw(string name)
    {
        int found = name == "next"
            ? (drawing + 1) % DrawingChoice.All.Length
            : Array.FindIndex(DrawingChoice.All, choice => choice.Name == name);
        if (found < 0) return $"no drawing {name}";
        drawing = found;
        corridor.Drawing = DrawingChoice.All[drawing];
        return corridor.Drawing.Name;
    }

    [DebugCommand("bodies.inspect", Description = "Read-only: every body, where it is and whether it moves, and the ways of drawing.")]
    public string Inspect() =>
        $"step {step}, hero {hero}, walker {walker.Eye}\n{corridor.Describe()}\ndrawing {corridor.Drawing.Name} of "
        + string.Join("; ", DrawingChoice.All.Select(choice => choice.Name)) + $"\n{look.Drawn()}";

    [DebugCommand("bodies.report", Description = "Read-only: what hits, the solver and the drawing work took since the last reset.")]
    public string Report() => measures.ToString();

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        hud.Dispose();
        camera.Dispose();
        flash.Dispose();
        walker.Dispose();
        corridor.Dispose();
        look.Dispose();
    }

    private (Corridor, Walker) Build()
    {
        Corridor built = new(engine, scene, cells, look, DrawingChoice.All[drawing]);
        CameraFile entrance = scene.Cameras[0];
        aim = new(float.DegreesToRadians(entrance.Yaw), float.DegreesToRadians(entrance.Pitch));
        Walker entering = new(engine.Dynamics, built.World, entrance.Position.Vector());
        Sounds.Listen(engine.Impacts, built.World, entering.Body, built.Drone);
        return (built, entering);
    }

    /// <summary>What a key press changes at once, whether or not the world steps.</summary>
    private void Choose()
    {
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(KeyboardControl.KeyR) || keys.Pressed(ControllerButton.Button8)) Reset();
        if (keys.Pressed(KeyboardControl.KeyH) || keys.Pressed(ControllerButton.Button9)) Hero();
        if (keys.Pressed(KeyboardControl.KeyV) || keys.Pressed(ControllerButton.Button3)) Draw("next");
        if (keys.Pressed(KeyboardControl.KeyF) || keys.Pressed(ControllerButton.Button2)) Drone();
        for (int index = 0; index < CameraKeys.Length; index++)
            if (keys.Pressed(CameraKeys[index])) Look(scene.Cameras[index].Name);
        if (keys.Pressed(KeyboardControl.Digit5)) Look("walk");
        if (keys.Pressed(KeyboardControl.KeyQ)) Look("walker");
    }

    private void Step(float seconds, FpsInputFrame frame, bool first)
    {
        step++;
        bool walking = view is null && walk < 0;
        LookReceipt facing = Facing();
        Vector3 ahead = Vector3.Cross(Vector3.UnitY, facing.Right);
        if (hero > 0) PlayHero();
        else if (walking) Shoot(facing, first);
        walker.Walk(ahead * frame.Movement.Y + facing.Right * frame.Movement.X, frame.SprintHeld, first && frame.JumpPressed, walking);
        long began = Stopwatch.GetTimestamp();
        corridor.Step(seconds);
        measures.Solver.Add(Stopwatch.GetElapsedTime(began).TotalMilliseconds);
        walker.Follow();
        if (walk >= 0 && walk < scene.Walk.Length - 1) walk++;
    }

    private void PlayHero()
    {
        List<Round> rounds = [];
        List<ChargeFile> charges = [];
        foreach (CueFile cue in scene.Hero)
        {
            if (cue.Tick != hero) continue;
            if (cue.Shot is { } shot)
                rounds.Add(new(shot.Origin.Vector(), shot.Direction.Vector(), shot.Radius, shot.Bite, shot.Power, 0));
            if (cue.Charge is { } charge) charges.Add(charge);
        }
        if (rounds.Count + charges.Count > 0) Strike([.. rounds], [.. charges]);
        hero = hero + 1 < scene.DroneWay.Length ? hero + 1 : 0;
    }

    private void Shoot(LookReceipt facing, bool first)
    {
        if (!guns.Ready(step)) return;
        PhysicalInputState held = input.Physical;
        if (held.Held(PointerButton.Primary) || held.Held(ControllerButton.Button7))
            Strike(guns.Fire(step, walker.Eye, facing), []);
        else if (first && (held.Pressed(PointerButton.Secondary) || held.Pressed(ControllerButton.Button6)))
            Strike(guns.Spread(step, walker.Eye, facing), []);
        else if (first && (held.Pressed(KeyboardControl.KeyE) || held.Pressed(ControllerButton.Button5)))
            Strike(guns.Blast(step, walker.Eye, facing), []);
    }

    private void Strike(Round[] rounds, ChargeFile[] charges)
    {
        long began = Stopwatch.GetTimestamp();
        corridor.Strike(rounds, charges, walker.Body);
        measures.Hits.Add(Stopwatch.GetElapsedTime(began).TotalMilliseconds);
        measures.Edits.Add((corridor.LastDamage.EditMicroseconds + corridor.LastDamage.PhysicsMicroseconds) / 1000);
        // The hero sequence keeps to the scene's own lights.
        if (hero > 0) return;
        LookReceipt facing = Facing();
        Vector3 from = walker.Eye + facing.Right * Muzzle.X + facing.Up * Muzzle.Y + facing.Forward * Muzzle.Z;
        flashUntil = step + FlashSteps;
        engine.Graphics.UpdateLight(new(flash, Flash(from, true)));
        flashing = true;
    }

    private LookReceipt Facing() => Rusty.Engine.Look.Rebase(new(aim, aim, FpsInputConfig.Standard.PointerLookConfig));

    private void Publish()
    {
        if (flashing && step >= flashUntil)
        {
            engine.Graphics.UpdateLight(new(flash, Flash(Vector3.Zero, false)));
            flashing = false;
        }
        engine.Graphics.PublishSnapshot([
            new(CrateId, false, 0, corridor.CrateTransform, crateLook, true, RenderLayer.Scene),
            new(DroneId, false, 0, corridor.DroneTransform, droneLook, true, RenderLayer.Scene),
        ]);
        engine.CameraView.UpdateCamera(new(camera, CameraDescriptor()));
        PublishHud();
    }

    private CameraDescriptor CameraDescriptor()
    {
        CameraFile? from = walk >= 0 ? scene.Walk[walk] : view;
        CameraPose pose = from is null
            ? new(walker.Eye, float.RadiansToDegrees(aim.PitchRadians), float.RadiansToDegrees(aim.YawRadians))
            : new(from.Position.Vector(), from.Pitch, from.Yaw);
        return new(pose, CameraBasisMode.Derived, default,
            new(CameraProjectionKind.Perspective, from?.FieldOfView ?? WalkerFieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private static LightRequest Flash(Vector3 at, bool lit) => new(FlashId, false, 0,
        new LightDescriptor(LightKind.Point, FlashColor, FlashIntensity, lit, at, -Vector3.UnitY, true, FlashRange, 2, 0, 0,
            LightShadowIntent.Disabled));

    private void PublishHud()
    {
        Damage damage = corridor.LastDamage;
        hudValue.Clear();
        uint root = hudValue.Object(
            ("drawing", hudValue.String(corridor.Drawing.Name)),
            ("view", hudValue.String(walk >= 0 ? "walk" : view?.Name ?? "walker")),
            ("hero", hudValue.Number(hero)),
            ("bodies", hudValue.Number(corridor.BodyCount)),
            ("loose", hudValue.Number(corridor.LooseCount)),
            ("destroyed", hudValue.Number(corridor.Destroyed)),
            ("lastDestroyed", hudValue.Number(damage.Destroyed)),
            ("lastPieces", hudValue.Number(damage.Pieces)),
            ("hitMilliseconds", hudValue.Number(measures.Hits.Last)),
            ("solverMilliseconds", hudValue.Number(measures.Solver.Last)),
            ("drawingMilliseconds", hudValue.Number(measures.Projection.Last)));
        hudPublisher.Publish(hudValue, root);
    }
}
