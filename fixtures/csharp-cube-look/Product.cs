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
    /// <summary>Updates between saying that a scene is built anew and doing it: enough for the word to reach the screen.</summary>
    private const int UpdatesToSay = 8;
    /// <summary>Whoever is lower than this has walked off the scene's edge.</summary>
    private const float Lost = -8;

    private readonly IEngineContext engine;
    private readonly Paints paints;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Stage stage;
    private Walker walker;
    private LookState aim;
    private Relief relief = Relief.Rich;
    private bool planted = true;
    private Sway sway;
    private View? view;
    private Round? round;
    private uint step, readyAt;
    private (string Said, Action Build, int Updates)? wanted;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        paints = new(engine);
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
        // Building takes seconds, and nothing is shown meanwhile: the word about it goes out first.
        if (wanted is { } next && (wanted = next with { Updates = next.Updates - 1 }).Value.Updates == 0)
        {
            next.Build();
            wanted = null;
        }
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
        (view, round) = (null, null);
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

    [DebugCommand("cubes.cuts", Description = "Cuts half cubes from the hall's plates, girders and floors near the viewer (true, as at the start), or leaves the cubes whole (false).")]
    public string Cut(bool cut)
    {
        engine.RendererSettings.Set(engine.RendererSettings.Read().Requested with { SurfaceRelief = cut });
        return cut ? "cut in half cubes" : "whole cubes";
    }

    [DebugCommand("cubes.debris", Description = "How many cubes fly off of a hit, 1000 at the start and 0 for none, how many for each that went, 1 at the start, and from how many cubes a loose piece is a body, 14 at the start.")]
    public string Debris(uint most, float share, uint smallestBody)
    {
        stage.World.Fly(most, share, smallestBody);
        return $"up to {most} cubes fly, {share} for each that went, bodies from {smallestBody} cubes";
    }

    [DebugCommand("cubes.planted", Description = "Builds the cottage anew with the trees round it planted from a few kinds (true), or as cubes of the ground's own (false).")]
    public string Plant(bool trees)
    {
        planted = trees;
        return Scene("cottage");
    }

    [DebugCommand("cubes.wind", Description = "Plants the cottage's woods anew to lean by bend, flutter and bow in a wind of a strength and gusts.")]
    public string Blow(float bend, float flutter, float bow, float strength, float gust)
    {
        sway = new(bend, flutter, bow);
        engine.CameraView.SetWind(new(new(1, 0.35f), strength, gust));
        return Plant(true);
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

    [DebugCommand("cubes.round", Description = "Walks round the scene from where one comes in, shooting on the way; the same every time.")]
    public string GoRound()
    {
        View first = stage.Views[0];
        Place(first.Eye.X, first.Eye.Y, first.Eye.Z, first.Yaw, first.Pitch);
        round = new(stage.Round);
        return $"{stage.Round.Count} legs";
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

    [DebugCommand("cubes.hidden", Description = "Draws what other cubes hide too (true), or leaves it out as at the start (false), to compare their costs.")]
    internal string Hidden(bool drawn)
    {
        engine.RendererSettings.Set(engine.RendererSettings.Read().Requested with { OcclusionCulling = !drawn });
        return drawn ? "hidden parts drawn too" : "hidden parts left out";
    }

    [DebugCommand("cubes.report", Description = "Read-only: the scene, its cubes, what loading them took and where the walker's eye is.")]
    public string Report() => FormattableString.Invariant(
        $"{stage.Name}{(stage is HallStage hall ? $" {hall.Relief}" : "")}: worked out in {stage.BuildMilliseconds:0} ms; {stage.World.Describe()}; {(stage is CottageStage woods ? $"woods worked out in {woods.WoodsMilliseconds:0} ms, admitted in {woods.AdmitMilliseconds:0} ms; {stage.World.Grove?.Describe()}; " : "")}{(round is null ? "" : "on the round, ")}eye at {walker.Eye:0.00}");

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
            "cave" => new CaveStage(engine, paints),
            "cottage" => new CottageStage(engine, paints, planted, sway),
            _ => new HallStage(engine, paints, relief),
        };
        View first = raised.Views[0];
        aim = new(float.DegreesToRadians(first.Yaw), float.DegreesToRadians(first.Pitch));
        return (raised, new Walker(engine, raised.World, first.Eye));
    }

    private void Choose()
    {
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(KeyboardControl.Digit1)) Want("hall");
        if (keys.Pressed(KeyboardControl.Digit2)) Want("cave");
        if (keys.Pressed(KeyboardControl.Digit3)) Want("cottage");
        if (keys.Pressed(KeyboardControl.KeyR)) Want(stage.Name);
        if (keys.Pressed(KeyboardControl.KeyT) && stage is HallStage)
        {
            Relief after = (Relief)(((int)relief + 1) % 3);
            wanted = ($"the hall, {after} relief".ToLowerInvariant(), () => SetRelief($"{after}"), UpdatesToSay);
        }
        if (keys.Pressed(KeyboardControl.KeyC)) Cut(!engine.RendererSettings.Read().Requested.SurfaceRelief);
        if (keys.Pressed(KeyboardControl.KeyF)) walker.Flies = !walker.Flies;
        if (keys.Pressed(KeyboardControl.KeyG))
        {
            if (round is null) GoRound();
            else round = null;
        }
        if (keys.Pressed(KeyboardControl.KeyV))
        {
            int at = view is null ? -1 : stage.Views.ToList().FindIndex(other => other.Name == view.Name);
            view = at + 1 < stage.Views.Count ? stage.Views[at + 1] : null;
        }
    }

    private void Want(string name) => wanted = ($"the {name}", () => Scene(name), UpdatesToSay);

    private void Step(float seconds, FpsInputFrame frame, bool first)
    {
        step++;
        if (view is null)
        {
            (Vector2 planar, string fires) = (frame.Movement, "");
            if (round is not null) (planar, aim, fires) = round.Step(walker.Eye, aim, seconds);
            if (round is { Done: true }) round = null;
            LookReceipt facing = Facing(aim);
            walker.Step(stage.World.Session, planar, facing, aim.YawRadians, frame.SprintHeld, first && frame.JumpPressed, seconds);
            if (walker.Eye.Y < Lost) walker.PlaceEye(stage.World, stage.Views[0].Eye);
            PhysicalInputState held = input.Physical;
            if (fires != "") Fire(fires);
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
            ("building", hudValue.String(wanted?.Said ?? "")),
            ("pieces", hudValue.Number(stage.World.PieceCount)),
            ("gone", hudValue.Number(stage.World.Last.Gone)),
            ("hitMilliseconds", hudValue.Number(stage.World.Last.Milliseconds)));
        hudPublisher.Publish(hudValue, root);
    }
}
