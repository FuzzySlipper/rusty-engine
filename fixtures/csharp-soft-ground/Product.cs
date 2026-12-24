using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Heightfields;
using Rusty.Engine.Input;

namespace CsharpSoftGround;

/// <summary>Ground that takes marks: a man, and a horse with a cart, go through snow, a wet lane and over a beach, and you after them.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "soft-ground", Contract = "soft-ground.hud.v1", FirstView = "follow";
    private const double FieldOfView = 55, Near = 0.05, Far = 900;
    private const float ManSpeed = 1.4f, HorseSpeed = 1.5f, WayLength = 46, EyeHeight = 1.7f, OwnStep = 0.68f, Snowing = 0.012f;
    private const uint Flakes = 60_000;
    private const ulong Sun = 1;
    private static readonly Path ManWay = new(0, 16, 0.7f), HorseWay = new(2.6f, 22, 0.9f);
    private static readonly HeightfieldRing[] Rings = [new(Land.Cell, 60), new(1, 240), new(4, 800)];
    private static readonly KeyboardControl[] ViewKeys = [KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3, KeyboardControl.Digit4];

    private readonly IEngineContext engine;
    private readonly Paint paint;
    private readonly RenderResource sky;
    private readonly Light sun;
    private readonly Camera camera;
    private readonly Heightfield ground;
    private readonly HeightfieldStreamer groundStreamer;
    private readonly Grass grass;
    private readonly Figures figures;
    private readonly Tracks tracks;
    private readonly Crates crates;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private string view = FirstView;
    private float manAlong = 4, horseAlong = 2, stepped;
    private bool walks = true, afoot, snows, leftFoot;
    private int dropped;
    private byte[] saved = [];
    private Vector3 eye;
    private LookState aim;
    private Man man;
    private Horse horse;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.05f));
        sky = engine.Graphics.OpenResource(new("sky.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle;
        engine.CameraView.SetSkyBackground(sky);
        engine.CameraView.SetSkyLight(new(0.8f));
        sun = engine.Graphics.CreateLight(new(Sun, false, 0, new(LightKind.Directional, new(1, 0.87f, 0.7f), 4.2f, true, Vector3.Zero,
            Vector3.Normalize(new(-0.8f, -0.36f, 0.42f)), false, 0, 0, 0, 0, LightShadowIntent.Requested) { ShadowResolution = 2048 }));
        paint = new(engine);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        ground = engine.Heightfield.Create(new HeightfieldCreateRequest(Land.Tile, Rings, new HeightfieldMaterial[] { new(0, paint.Blended) },
            RenderLayer.Scene, Vector3.Zero, 1, HeightfieldFocus.Following(camera)));
        groundStreamer = new(engine.Heightfield, ground, new LandSampler(0));
        grass = new(engine, camera);
        figures = new(engine);
        tracks = new(engine, paint);
        crates = new(engine, figures.Wood);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        (man, horse) = (Man.At(ManWay, manAlong, ManSpeed), Horse.At(HorseWay, horseAlong, HorseSpeed));
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        PhysicalInputState keys = input.Physical;
        for (int index = 0; index < ViewKeys.Length; index++)
            if (keys.Pressed(ViewKeys[index])) View(Views[index]);
        if (keys.Pressed(KeyboardControl.KeyE)) Afoot(!afoot);
        if (keys.Pressed(KeyboardControl.KeyP)) Walk(!walks);
        if (keys.Pressed(KeyboardControl.KeyF)) Snow(!snows);
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        if (keys.Pressed(PointerButton.Primary)) Throw();
        if (view.Length > 0 && frame.Movement != Vector2.Zero) view = "";
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++) Step((float)update.Facts.FixedDeltaSeconds, frame.Movement, keys.Held(KeyboardControl.ShiftLeft));
        if (view.Length > 0) Follow();
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        groundStreamer.Update();
        grass.Update();
        crates.Update();
        engine.Graphics.PublishSnapshot([.. figures.Draw(man, horse), .. crates.Facts]);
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
        tracks.Dispose();
        figures.Dispose();
        grass.Dispose();
        groundStreamer.Dispose();
        ground.Dispose();
        camera.Dispose();
        paint.Dispose();
        sun.Dispose();
        engine.CameraView.ClearSkyBackground(default);
        sky.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("soft.view", Description = "Looks as one of the fixed views does: follow, low, cart or above.")]
    public string View(string name)
    {
        if (!Views.Contains(name)) return string.Join(' ', Views);
        (view, afoot) = (name, false);
        return name;
    }

    [DebugCommand("soft.go", Description = "Puts the man and the horse so far along their ways, metres.")]
    public string Go(float manMetres, float horseMetres)
    {
        (manAlong, horseAlong) = (manMetres, horseMetres);
        tracks.Lift();
        return Inspect();
    }

    [DebugCommand("soft.walk", Description = "The walkers go on, or stand.")]
    public string Walk(bool on)
    {
        walks = on;
        return Inspect();
    }

    [DebugCommand("soft.afoot", Description = "Puts you on your own feet, or lets you fly.")]
    public string Afoot(bool on)
    {
        afoot = on;
        if (on) view = "";
        return Inspect();
    }

    [DebugCommand("soft.snow", Description = "Snow falls into the marks in the snow, or stops.")]
    public string Snow(bool on)
    {
        snows = on;
        engine.CameraView.SetPrecipitation(on
            ? new(Flakes, PrecipitationShape.Flake, new(0.5f, -1.3f, 0.2f), 0.012f, 0, new(0.9f, 0.93f, 1, 0.85f), false, 14, 8, 0)
            : default);
        return Inspect();
    }

    [DebugCommand("soft.fill", Description = "Lays metres back into the marks of a soft ground: 1 snow, 2 mud, 3 sand.")]
    public string Fill(uint ground, float metres)
    {
        tracks.Fill(ground, metres);
        return Inspect();
    }

    [DebugCommand("soft.drop", Description = "Drops a crate at a place, from metres above the ground.")]
    public string Drop(float x, float z, float metres)
    {
        crates.Drop(Land.On(x, z, metres), Vector3.Zero, 0.6f + dropped++);
        return Inspect();
    }

    [DebugCommand("soft.save", Description = "Keeps the marks as they are, for soft.load.")]
    public string Save()
    {
        saved = tracks.Save();
        return $"{saved.Length} bytes";
    }

    [DebugCommand("soft.load", Description = "Puts back the marks that soft.save kept.")]
    public string Load()
    {
        if (saved.Length > 0) tracks.Load(saved);
        return Inspect();
    }

    [DebugCommand("soft.reset", Description = "Untrodden ground, and the walkers at the start of their ways.")]
    public string Reset()
    {
        tracks.Clear();
        crates.Clear();
        return Go(4, 2);
    }

    [DebugCommand("soft.inspect", Description = "Read-only: how far the walkers are and what the marks take.")]
    public string Inspect()
    {
        GroundMarksReadout held = tracks.Count();
        return $"man {manAlong:F1} m, horse {horseAlong:F1} m along; {held.Tiles} tiles of marks, {held.Bytes / 1024} KiB; {(snows ? "snowing" : "clear")}";
    }

    private static readonly string[] Views = ["follow", "low", "cart", "above"];

    private void Step(float seconds, Vector2 move, bool runs)
    {
        if (walks)
        {
            manAlong += ManSpeed * seconds;
            horseAlong += HorseSpeed * seconds;
            if (manAlong > WayLength) manAlong = 0;
            if (horseAlong > WayLength)
            {
                horseAlong = 0;
                tracks.Lift();
            }
            (man, horse) = (Man.At(ManWay, manAlong, ManSpeed), Horse.At(HorseWay, horseAlong, HorseSpeed));
            tracks.Step(man);
            tracks.Step(horse);
        }
        if (snows) tracks.Fill(Land.Snow, Snowing * seconds);
        crates.Step(seconds, tracks);
        if (afoot) Stride(seconds, move, runs);
        else eye += (Forward * move.Y + Right * move.X) * (runs ? 9 : 3) * seconds;
    }

    /// <summary>Your own steps: slower the deeper you sink, and nearly as fast on a path that is trodden already.</summary>
    private void Stride(float seconds, Vector2 move, bool runs)
    {
        Vector3 over = Vector3.Normalize(Forward with { Y = 0 }) * move.Y + Right * move.X;
        (float sink, float stands) = Sinks.Man.At(eye.X, eye.Z);
        float wades = MathF.Max(sink - tracks.Read(eye).Pressed, 0);
        float gone = (runs ? 3.4f : 1.5f) / (1 + wades * 6) * seconds * MathF.Min(over.Length(), 1);
        if (gone > 0) eye += Vector3.Normalize(over) * gone;
        eye.Y = float.Lerp(eye.Y, Land.Height(eye.X, eye.Z) + stands + EyeHeight, MathF.Min(seconds * 10, 1));
        stepped += gone;
        if (stepped < OwnStep) return;
        (stepped, leftFoot) = (0, !leftFoot);
        Vector3 toward = Vector3.Normalize(over), foot = eye + Vector3.Cross(toward, Vector3.UnitY) * (leftFoot ? -Man.HalfFeet : Man.HalfFeet) + toward * OwnStep / 2;
        tracks.Tread(foot, toward, 1);
    }

    private void Throw() => crates.Drop(eye + Forward * 1.2f, Forward * 6, 0.6f + dropped++);

    private void Follow()
    {
        Vector3 atMan = ManWay.At(manAlong), atHorse = HorseWay.At(horseAlong);
        (Vector3 from, Vector3 at) = view switch
        {
            "low" => (Land.On(-1.9f, 4.8f, 0.75f), Land.On(0.3f, 6.9f, 0.32f)),
            "cart" => (Land.On(atHorse.X + 3.4f, atHorse.Z + 1.5f, 1.5f), atHorse + new Vector3(-0.4f, 0.7f, 2.4f)),
            "above" => (Land.On(-6, atMan.Z + 7, 5.5f), Land.On(1.4f, atMan.Z + 1, 0)),
            _ => (Land.On(atMan.X + 1.5f, atMan.Z + 3.6f, 1.75f), atMan + new Vector3(-0.2f, 0.55f, -0.6f)),
        };
        eye = from;
        Vector3 along = at - from;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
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
        GroundMarksReadout held = tracks.Count();
        GroundMark here = tracks.Read(eye);
        hudValue.Clear();
        uint root = hudValue.Object(
            ("tiles", hudValue.Number(held.Tiles)),
            ("kilobytes", hudValue.Number(held.Bytes / 1024.0)),
            ("pressed", hudValue.Number(here.Pressed)),
            ("afoot", hudValue.Number(afoot ? 1 : 0)),
            ("snows", hudValue.Number(snows ? 1 : 0)));
        hudPublisher.Publish(hudValue, root);
    }
}
