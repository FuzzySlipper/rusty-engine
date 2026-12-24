using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpCubeLook;

/// <summary>
/// Scenes in cubes of 6.25 cm on quiet pictures, to walk through and shoot at: a foundry hall with as much
/// of its detail standing out as one likes, a cave of pillars, and a cottage in the woods.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "cube-look", Contract = "cube-look.hud.v1";
    private const double WalkerFieldOfView = 70, Near = 0.05, Far = 600;
    private const float ShotRadius = 3.2f, ShotPower = 3, BlastRadius = 11, BlastPower = 6;
    private const uint ShotEvery = 7, BlastEvery = 40;
    /// <summary>Whoever is lower than this has walked off the scene's edge.</summary>
    private const float Lost = -8;

    private readonly IEngineContext engine;
    private readonly Paints paints;
    private readonly Dust dust;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Stage stage;
    private Walker walker;
    private LookState aim;
    private Relief relief = Relief.Rich;
    private View? view;
    private uint step, readyAt;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        paints = new(engine);
        dust = new(engine);
        engine.RendererSettings.Set(engine.RendererSettings.Read().Requested with
        {
            Antialiasing = Antialiasing.Temporal,
            AmbientOcclusion = AmbientOcclusionMode.ScreenSpace,
            AmbientOcclusionStrength = 1,
            AmbientOcclusionRadius = 0.45f,
            OcclusionCulling = true,
            SteadySunShadows = true,
        });
        (stage, walker) = Raise("hall");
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
        for (uint index = 0; index < update.Facts.AdmittedStepCount; index++) Step((float)update.Facts.FixedDeltaSeconds, frame, index == 0);
        Publish();
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("cubes.scene", Description = "Builds a scene anew: hall, cave or cottage.")]
    public string Scene(string name)
    {
        stage.Dispose();
        (stage, walker) = Raise(name);
        view = null;
        return Report();
    }

    [DebugCommand("cubes.relief", Description = "Builds the hall anew with its detail plain, light or rich.")]
    public string SetRelief(string name)
    {
        if (!Enum.TryParse(name, true, out Relief wanted)) return $"no relief {name}";
        View? from = view;
        relief = wanted;
        string report = Scene("hall");
        view = from is null ? null : stage.Views.FirstOrDefault(other => other.Name == from.Name);
        return report;
    }

    [DebugCommand("cubes.view", Description = "Looks from a named place of the scene, or from the walker's eyes (walker).")]
    public string Look(string name)
    {
        view = stage.Views.FirstOrDefault(other => other.Name == name);
        return view is null && name != "walker" ? $"walker; views: {string.Join(", ", stage.Views.Select(other => other.Name))}" : name;
    }

    [DebugCommand("cubes.place", Description = "Puts the walker's eye at x y z metres, turned by yaw and pitch degrees.")]
    public string Place(float x, float y, float z, float yaw, float pitch)
    {
        walker.PlaceEye(stage.World, new(x, y, z));
        aim = new(float.DegreesToRadians(yaw), float.DegreesToRadians(pitch));
        view = null;
        return $"{walker.Eye}";
    }

    [DebugCommand("cubes.fire", Description = "Fires from where the scene is seen: round or blast.")]
    public string Fire(string kind)
    {
        CameraPose pose = Pose();
        LookReceipt facing = Facing(new((float)double.DegreesToRadians(pose.YawDegrees), (float)double.DegreesToRadians(pose.PitchDegrees)));
        Damage damage = kind == "blast" ? stage.World.Fire(pose.Position, facing.Forward, BlastRadius, BlastPower) : stage.World.Fire(pose.Position, facing.Forward, ShotRadius, ShotPower);
        return $"{damage}";
    }

    [DebugCommand("cubes.fly", Description = "Lets the walker fly, or walk again.")]
    public string Fly(bool flies)
    {
        walker.Flies = flies;
        return flies ? "flies" : "walks";
    }

    [DebugCommand("cubes.report", Description = "Read-only: the scene, its cubes and what loading them took.")]
    public string Report() => FormattableString.Invariant(
        $"{stage.Name}{(stage is HallStage hall ? $" {hall.Relief}" : "")}: worked out in {stage.BuildMilliseconds:0} ms; {stage.World.Describe()}");

    [DebugCommand("cubes.faces", Description = "Read-only: the open sides of cubes in each part of the scene.")]
    public string Faces() => stage.Faces();

    public void Dispose()
    {
        hud.Dispose();
        camera.Dispose();
        stage.Dispose();
        paints.Dispose();
    }

    private (Stage, Walker) Raise(string name)
    {
        Stage raised = name switch
        {
            "cave" => new CaveStage(engine, paints, dust),
            "cottage" => new CottageStage(engine, paints, dust),
            _ => new HallStage(engine, paints, dust, relief),
        };
        View first = raised.Views[0];
        aim = new(float.DegreesToRadians(first.Yaw), float.DegreesToRadians(first.Pitch));
        return (raised, new Walker(engine, raised.World, first.Eye));
    }

    private void Choose()
    {
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(KeyboardControl.Digit1)) Scene("hall");
        if (keys.Pressed(KeyboardControl.Digit2)) Scene("cave");
        if (keys.Pressed(KeyboardControl.Digit3)) Scene("cottage");
        if (keys.Pressed(KeyboardControl.KeyT) && stage is HallStage) SetRelief($"{(Relief)(((int)relief + 1) % 3)}");
        if (keys.Pressed(KeyboardControl.KeyR)) Scene(stage.Name);
        if (keys.Pressed(KeyboardControl.KeyF)) walker.Flies = !walker.Flies;
        if (keys.Pressed(KeyboardControl.KeyV))
        {
            int at = view is null ? -1 : stage.Views.ToList().FindIndex(other => other.Name == view.Name);
            view = at + 1 < stage.Views.Count ? stage.Views[at + 1] : null;
        }
    }

    private void Step(float seconds, FpsInputFrame frame, bool first)
    {
        step++;
        if (view is null)
        {
            LookReceipt facing = Facing(aim);
            walker.Step(stage.World.Session, frame.Movement, facing, aim.YawRadians, frame.SprintHeld, first && frame.JumpPressed, seconds);
            if (walker.Eye.Y < Lost) walker.PlaceEye(stage.World, stage.Views[0].Eye);
            PhysicalInputState held = input.Physical;
            if (step >= readyAt && held.Held(PointerButton.Primary))
            {
                readyAt = step + ShotEvery;
                stage.World.Fire(walker.Eye, facing.Forward, ShotRadius, ShotPower);
            }
            else if (step >= readyAt && first && held.Pressed(PointerButton.Secondary))
            {
                readyAt = step + BlastEvery;
                stage.World.Fire(walker.Eye, facing.Forward, BlastRadius, BlastPower);
            }
        }
        stage.Step(seconds);
    }

    private static LookReceipt Facing(LookState at) => Rusty.Engine.Look.Rebase(new(at, at, FpsInputConfig.Standard.PointerLookConfig));

    private CameraPose Pose() => view is { } from
        ? new(from.Eye, from.Pitch, from.Yaw)
        : new(walker.Eye, float.RadiansToDegrees(aim.PitchRadians), float.RadiansToDegrees(aim.YawRadians));

    private CameraDescriptor CameraDescriptor() => new(Pose(), CameraBasisMode.Derived, default,
        new(CameraProjectionKind.Perspective, view?.FieldOfView ?? WalkerFieldOfView, 0, Near, Far), CameraViewports.Full);

    private void Publish()
    {
        engine.CameraView.UpdateCamera(new(camera, CameraDescriptor()));
        hudValue.Clear();
        uint root = hudValue.Object(
            ("scene", hudValue.String(stage.Name)),
            ("relief", hudValue.String(stage is HallStage hall ? $"{hall.Relief}".ToLowerInvariant() : "")),
            ("view", hudValue.String(view?.Name ?? "")),
            ("flies", hudValue.Boolean(walker.Flies)),
            ("pieces", hudValue.Number(stage.World.PieceCount)),
            ("gone", hudValue.Number(stage.World.Last.Gone)),
            ("hitMilliseconds", hudValue.Number(stage.World.Last.Milliseconds)));
        hudPublisher.Publish(hudValue, root);
    }
}
