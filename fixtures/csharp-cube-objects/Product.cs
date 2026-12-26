using System.Numerics;
using System.Text.Json;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpCubeObjects;

/// <summary>A place to look from, and where the eye goes from there within some seconds.</summary>
internal readonly record struct View(Vector3 Eye, Vector3 Target, float FieldOfView, Vector3 ToEye, Vector3 ToTarget, float Seconds)
{
    public View(Vector3 eye, Vector3 target, float fieldOfView) : this(eye, target, fieldOfView, eye, target, 1) { }

    public (Vector3 Eye, Vector3 Target) At(float seconds)
    {
        float part = Math.Clamp(seconds / Seconds, 0, 1), eased = part * part * (3 - 2 * part);
        return (Vector3.Lerp(Eye, ToEye, eased), Vector3.Lerp(Target, ToTarget, eased));
    }
}

/// <summary>A walker, some keys, the lights and the show about <see cref="Room"/>, which is what this is about.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "objects", Contract = "objects.hud.v1", Store = "house", Slot = "house";
    private const float WalkerFieldOfView = 70, Charge = 0.35f, PostCharge = 0.25f, CutCharge = 0.05f, TurnEase = 0.25f, MeadowDeep = 0.5f;
    private const double Near = 0.04, Far = 400;
    private const uint ShotEvery = 9, KickEvery = 30;
    private static readonly Vector3 Doorway = new(3.7f, 0.25f, 5.9f), Inward = new(5.4f, 1.2f, 3.2f), Middle = new(4.5f, 2.3f, 3.5f), Half = new(4.7f, 2.4f, 3.7f);

    private static readonly Dictionary<string, View> Views = new()
    {
        ["room"] = new(new(3.3f, 2.1f, 6.45f), new(5.9f, 1.15f, 2.6f), 72),
        ["table"] = new(new(7.1f, 1.75f, 5.0f), new(5.4f, 0.95f, 3.4f), 58),
        ["shelf"] = new(new(6.6f, 1.75f, 2.9f), new(7.2f, 1.45f, 0.4f), 55),
        ["loft"] = new(new(6.6f, 2.0f, 5.9f), new(1.8f, 1.9f, 1.9f), 62),
        ["corner"] = new(new(6.2f, 1.7f, 3.4f), new(8.3f, 1.3f, 5.9f), 60),
        ["above"] = new(new(8.3f, 3.7f, 6.3f), new(3.9f, 0.6f, 2.4f), 74),
        ["pictures"] = new(new(6.35f, 2.5f, 2.5f), new(6.2f, 2.85f, 0.3f), 50),
    };
    private static readonly KeyboardControl[] ViewKeys =
        [KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3, KeyboardControl.Digit4, KeyboardControl.Digit5, KeyboardControl.Digit6, KeyboardControl.Digit7];

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Paints paints;
    private readonly Appearance ground;
    private readonly PersistenceStore store;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Room room;
    private Walker walker;
    private LookState aim;
    /// <summary>None while one looks through the walker's eyes.</summary>
    private View? view;
    private float viewed;
    /// <summary>What the walker turns to in the show.</summary>
    private Vector3? looksAt;
    private (float At, Action<Product> Do)[] show = [];
    private double showAt = -1;
    private uint step, readyAt;
    private bool isLit, awake;
    private string said = "";

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        paints = Keep(new Paints(engine));
        ground = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.05f, 0.075f, 0.025f, 1))));
        store = Keep(engine.Persistence.OpenStore(new PersistenceOpenRequest(Store)));
        engine.RendererSettings.Set(engine.RendererSettings.Read().Requested with
        {
            Antialiasing = Antialiasing.Temporal,
            AmbientOcclusion = AmbientOcclusionMode.ScreenSpace,
            AmbientOcclusionStrength = 1,
            AmbientOcclusionRadius = 0.35f,
            OcclusionCulling = true,
            SteadySunShadows = true,
        });
        Shine();
        (room, walker) = Raise(null);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        float seconds = (float)update.Facts.FixedDeltaSeconds;
        uint steps = update.Facts.AdmittedStepCount;
        Choose(input.Physical);
        Prompt(steps * seconds);
        if (awake) room.Wake();
        room.Update(steps, seconds, walker.Pushes);
        for (uint each = 0; each < steps; each++, step++)
            walker.Step(room.Session, room.World, view is null ? frame.Movement : default, aim.YawRadians, frame.SprintHeld, each == 0 && frame.JumpPressed && view is null, seconds);
        viewed += steps * seconds;
        if (looksAt is { } there) aim = Turned(aim, Toward(there, walker.Eye), 1 - MathF.Exp(-steps * seconds / TurnEase));
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        engine.Graphics.PublishSnapshot([new AppearanceFact(1, false, 0, new(new(0, Room.MeadowTop - MeadowDeep / 2, 0), Quaternion.Identity, new(2 * Room.Meadow, MeadowDeep, 2 * Room.Meadow)), ground, true, RenderLayer.Scene)]);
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
        room.Dispose();
        engine.Graphics.PublishSnapshot([]);
        camera.Dispose();
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("objects.play", Description = "Starts over and plays the show: shots, a table that tips, a walk among chairs, doors, the loft that comes down, and a fire.")]
    public string Play()
    {
        Reset();
        (show, showAt) = (Show, 0);
        return $"{Show[^1].At} seconds";
    }

    [DebugCommand("objects.reset", Description = "Starts over with everything whole and in its place.")]
    public string Reset() => Begin(null);

    [DebugCommand("objects.view", Description = "Looks from a fixed place (room, table, shelf, loft, corner or above), or from the walker's eyes (walker).")]
    public string Look(string name)
    {
        if (Views.TryGetValue(name, out View chosen)) (view, viewed) = (chosen, 0);
        else view = null;
        return view is null && name != "walker" ? $"walker; views: {string.Join(", ", Views.Keys)}" : name;
    }

    [DebugCommand("objects.stand", Description = "Puts the walker at x z metres on the floor, looking at a point.")]
    public string Stand(float x, float z, float atX, float atY, float atZ)
    {
        walker.Stand(new(x, Doorway.Y, z));
        Face(new(atX, atY, atZ));
        view = null;
        return $"{walker.Eye}";
    }

    [DebugCommand("objects.shoot", Description = "Shoots from where one looks at a point in metres.")]
    public string Shoot(float x, float y, float z)
    {
        Vector3 from = Eye;
        return said = $"shot {room.Shoot(from, Vector3.Normalize(new Vector3(x, y, z) - from))}";
    }

    [DebugCommand("objects.light", Description = "Spills oil about a point in metres and holds a flame to it.")]
    public string Light(float x, float y, float z)
    {
        room.Spill(new(x, y, z));
        room.Light(new(x, y, z));
        isLit = true;
        return Inspect();
    }

    [DebugCommand("objects.douse", Description = "Takes the flame away.")]
    public string Douse()
    {
        room.Light(null);
        isLit = false;
        return Inspect();
    }

    [DebugCommand("objects.charge", Description = "Sets off so many kilograms of TNT at a point in metres.")]
    public string Explode(float kilograms, float x, float y, float z)
    {
        room.Explode(new(x, y, z), kilograms);
        return Inspect();
    }

    [DebugCommand("objects.awake", Description = "Keeps everything awake (true) or lets it sleep (false), to compare what a step costs.")]
    public string Awake(bool on)
    {
        awake = on;
        return Inspect();
    }

    [DebugCommand("objects.clear", Description = "Takes all the furniture out, to compare what it costs.")]
    public string Clear()
    {
        room.Clear();
        return Inspect();
    }

    [DebugCommand("objects.save", Description = "Saves the house and everything in it as they are.")]
    public string Save()
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(room.Save(), SavedJson.Default.Saved);
        engine.Persistence.Save(new PersistenceSaveRequest(store, Slot, PersistenceRevisionGuard.Any, 0, bytes));
        return said = FormattableString.Invariant($"saved {bytes.Length / 1024} KB");
    }

    [DebugCommand("objects.load", Description = "Puts back what was saved.")]
    public string Load()
    {
        using PersistenceBlob blob = engine.Persistence.Load(new PersistenceLoadRequest(store, Slot));
        if (!engine.Persistence.DescribeBlob(blob).Present) return said = "nothing saved";
        Saved saved = JsonSerializer.Deserialize(engine.Persistence.ReadBlobBytes(blob).Span, SavedJson.Default.Saved)!;
        return Begin(saved);
    }

    [DebugCommand("objects.inspect", Description = "Read-only: what there is, what of it moves, burns and shines, and what it costs.")]
    public string Inspect()
    {
        var now = room.Read();
        return string.Join('\n',
            $"{now.Things} things, {now.Untouched} whole, in {now.Bodies} bodies, {now.Awake} awake; {now.Lit} lamps lit",
            $"awake: {room.Awake()}",
            FormattableString.Invariant($"cost: {room.Cost().Follow:F3} ms to keep in step, {room.Cost().Step:F3} ms a step of the world"),
            FormattableString.Invariant($"fire: {now.Fire.Burning} burning, {now.Fire.Watts / 1e6:F2} MW, {now.Fire.Burnt} burnt, {now.Fire.StepMicroseconds} us a step"),
            $"blast: at rest {now.Blast.AtRest}",
            $"drawn without a picture: {now.Drawn.BodyCount} bodies, {now.Drawn.MeshedCount} as meshes, {now.Drawn.WaitingCount} waiting, {now.Drawn.ProjectionMicroseconds:F0} us");
    }

    /// <summary>What happens in the show, by the second it happens at.</summary>
    private static readonly (float At, Action<Product> Do)[] Show =
    [
        (0, show => show.See(new(new(3.35f, 1.95f, 6.4f), new(5.7f, 1.25f, 2.6f), 70, new(4.0f, 1.8f, 5.6f), new(6.2f, 1.2f, 2.2f), 5))),

        // The shelf.
        (5.0f, show => show.See(new(new(6.55f, 1.8f, 2.95f), new(7.25f, 1.55f, 0.4f), 52, new(6.9f, 1.75f, 2.75f), new(7.45f, 1.45f, 0.4f), 5))),
        (5.8f, show => show.Shoot(6.48f, 1.9f, 0.45f)),
        (6.3f, show => show.Shoot(6.8f, 1.8f, 0.43f)),
        (6.8f, show => show.Shoot(7.32f, 1.9f, 0.45f)),
        (7.2f, show => show.Shoot(7.62f, 1.8f, 0.44f)),
        (7.7f, show => show.Shoot(7.92f, 1.72f, 0.46f)),
        (8.3f, show => show.Shoot(8.28f, 1.9f, 0.45f)),

        // What hangs over it.
        (9.6f, show => show.See(new(new(6.3f, 2.35f, 3.2f), new(6.2f, 2.8f, 0.3f), 50, new(6.35f, 2.5f, 2.5f), new(6.2f, 2.85f, 0.3f), 5))),
        (11.0f, show => show.Shoot(7.42f, 2.86f, 0.26f)),
        (11.5f, show => show.Shoot(7.22f, 2.62f, 0.26f)),
        (12.3f, show => show.Shoot(5.24f, 3.12f, 0.3f)),
        (12.8f, show => show.Shoot(4.94f, 2.96f, 0.3f)),

        // The laid table: a lamp over it goes out, a leg goes, and it tips with all that is on it.
        (15.0f, show => show.See(new(new(7.5f, 1.9f, 5.3f), new(5.5f, 1.5f, 3.4f), 58, new(7.15f, 1.35f, 4.95f), new(5.5f, 0.85f, 3.4f), 7))),
        (16.0f, show => show.Shoot(5.5f, 3.35f, 3.5f)),
        (17.6f, show => show.Shoot(6.1f, 0.55f, 3.8f)),
        (18.6f, show => show.Shoot(6.1f, 0.55f, 3.2f)),
        (20.4f, show => show.Shoot(4.9f, 0.55f, 3.8f)),

        // On foot: a chair is kicked to pieces, and a stool from under a vase.
        (23.0f, show => { show.walker.Stand(new(4.4f, Doorway.Y, 5.9f)); show.view = null; show.Face(new(6.35f, 0.7f, 5.6f)); show.walker.Goes = new(5.3f, 5.45f); }),
        (23.9f, show => show.Kick(new(6.35f, 0.62f, 5.6f))),
        (25.6f, show => { show.looksAt = new(8.3f, 0.95f, 2.6f); show.walker.Goes = new(6.9f, 4.5f); }),
        (26.6f, show => show.walker.Goes = new(7.45f, 2.6f)),
        (27.9f, show => show.Kick(new(8.3f, 0.5f, 2.6f))),

        // The cupboard's doors open to a hand, and a shot puts its lamp out.
        (30.5f, show => show.See(new(new(6.7f, 1.5f, 4.3f), new(8.4f, 0.95f, 5.6f), 52, new(6.9f, 1.45f, 4.6f), new(8.4f, 0.85f, 5.6f), 4))),
        (31.1f, show => show.room.Move(new(7.4f, 0.8f, 5.3f), Vector3.UnitX, -Vector3.UnitX)),
        (31.7f, show => show.room.Move(new(7.4f, 0.8f, 5.95f), Vector3.UnitX, -Vector3.UnitX)),
        (33.8f, show => show.Shoot(8.4f, 1.72f, 5.36f)),

        // Charges at the loft's ladder and posts, close against them: those by the wall are cut, those to the room go whole, and it swings
        // down with its furniture.
        (35.5f, show => show.See(new(new(6.9f, 2.0f, 6.1f), new(1.7f, 1.9f, 2.0f), 60, new(6.5f, 1.8f, 5.6f), new(1.9f, 1.3f, 2.2f), 9))),
        (36.7f, show => show.Explode(CutCharge, 2.16f, 1.2f, 3.97f)),
        (37.0f, show => show.Explode(CutCharge, 0.78f, 1.9f, 3.59f)),
        (37.3f, show => show.Explode(CutCharge, 0.78f, 1.9f, 0.66f)),
        (37.8f, show => show.Explode(PostCharge, 2.76f, 0.75f, 0.84f)),
        (37.95f, show => show.Explode(PostCharge, 2.76f, 1.65f, 0.84f)),
        // The top of the last one first: what is left of a post under the loft would hold it up.
        (38.2f, show => show.Explode(PostCharge, 2.76f, 1.65f, 3.76f)),
        (38.35f, show => show.Explode(PostCharge, 2.76f, 0.75f, 3.76f)),
        (44.0f, show => show.See(new(new(8.3f, 3.5f, 6.2f), new(4.0f, 0.7f, 2.6f), 72, new(7.6f, 2.6f, 5.9f), new(3.6f, 0.8f, 2.4f), 5))),

        // A fire takes a bookcase and what is in it.
        (49.0f, show => show.See(new(new(6.9f, 1.55f, 3.5f), new(5.3f, 1.2f, 0.5f), 56, new(6.3f, 1.4f, 2.9f), new(5.0f, 1.2f, 0.6f), 20))),
        (49.5f, show => show.Light(5.5f, 0.55f, 0.75f)),
        (53.5f, show => show.Douse()),
        (71.0f, show => show.showAt = -1),
    ];

    private void Choose(PhysicalInputState keys)
    {
        if (view is null && step >= readyAt)
        {
            if (keys.Held(PointerButton.Primary)) { readyAt = step + ShotEvery; said = $"shot {room.Shoot(walker.Eye, Forward)}"; }
            else if (keys.Pressed(PointerButton.Secondary)) { readyAt = step + KickEvery; said = $"kicked {room.Kick(walker.Eye, Forward)}"; }
        }
        if (keys.Pressed(KeyboardControl.KeyE)) said = $"moved {room.Move(Eye, Forward, -Forward)}";
        // Held to whatever is ahead while the key is down.
        DynamicsRayHit ahead = keys.Held(KeyboardControl.KeyF) || keys.Pressed(KeyboardControl.KeyO) || keys.Pressed(KeyboardControl.KeyB) ? room.Aim(Eye, Forward) : default;
        bool holds = keys.Held(KeyboardControl.KeyF) && ahead.Hit;
        if (holds) room.Light(ahead.Point);
        else if (isLit && showAt < 0) room.Light(null);
        isLit = holds || (isLit && showAt >= 0);
        if (keys.Pressed(KeyboardControl.KeyO) && ahead.Hit) room.Spill(ahead.Point);
        if (keys.Pressed(KeyboardControl.KeyB) && ahead.Hit) room.Explode(ahead.Point - Forward * 0.25f, Charge);
        if (keys.Pressed(KeyboardControl.KeyK)) Save();
        if (keys.Pressed(KeyboardControl.KeyL)) Load();
        if (keys.Pressed(KeyboardControl.KeyH)) Play();
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        for (int at = 0; at < ViewKeys.Length; at++)
            if (keys.Pressed(ViewKeys[at])) Look(Views.Keys.ElementAt(at));
        if (keys.Pressed(KeyboardControl.Digit0)) view = null;
    }

    private void Prompt(float seconds)
    {
        if (showAt < 0) return;
        double next = showAt + seconds;
        foreach ((float at, Action<Product> act) in show)
            if (at >= showAt && at < next) act(this);
        if (showAt >= 0) showAt = next;
    }

    private string Begin(Saved? saved)
    {
        room.Dispose();
        (room, walker) = Raise(saved);
        (view, showAt, isLit, awake) = (null, -1, false, false);
        return Inspect();
    }

    private (Room, Walker) Raise(Saved? saved)
    {
        (aim, looksAt) = (Toward(Inward, Doorway + new Vector3(0, 1.6f, 0)), null);
        return (new(engine, paints, saved), new(engine, Doorway));
    }

    private void See(View chosen) => (view, viewed) = (chosen, 0);

    private void Kick(Vector3 at) => room.Kick(walker.Eye, Vector3.Normalize(at - walker.Eye));

    private void Face(Vector3 target) => (aim, looksAt) = (Toward(target, walker.Eye), null);

    private static LookState Toward(Vector3 target, Vector3 eye)
    {
        Vector3 along = target - eye;
        return new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
    }

    private static LookState Turned(LookState from, LookState to, float part) => new(
        from.YawRadians + part * MathF.IEEERemainder(to.YawRadians - from.YawRadians, MathF.Tau), float.Lerp(from.PitchRadians, to.PitchRadians, part));

    /// <summary>The evening outside and what it does inside. The lamps are the furniture's own.</summary>
    private void Shine()
    {
        RenderResource sky = Keep(engine.Graphics.OpenResource(new("dusk.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);
        engine.CameraView.SetSkyBackground(sky);
        engine.CameraView.SetSkyLight(new(0.9f));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.3f));
        engine.CameraView.SetBloom(new(1.8f, 0.1f));
        engine.CameraView.SetVolumetricFog(new(0.004f, new(0.9f, 0.86f, 0.8f), 0.4f, 0, 0, 20, 0.6f));
        engine.CameraView.SetIndirectLight(new(Middle, Half, 0.6f, 3, IndirectAmbient.Floor, default));
        ulong id = 1;
        LightDescriptor sun = new LightDescriptor(LightKind.Directional, Paints.Linear(0xFFCE98), 11, true, Vector3.Zero, -Vector3.Normalize(new(0.74f, 0.42f, 0.52f)), true, 30, 2, 0, 0,
            LightShadowIntent.Requested) with { ShadowResolution = 2048, ShadowSoft = true };
        Keep(engine.Graphics.CreateLight(new(id++, false, 0, sun)));
        Keep(engine.Graphics.CreateLight(new(id, false, 0, new(LightKind.Ambient, Paints.Linear(0xB8C0D8), 0.25f, true, Vector3.Zero, -Vector3.UnitY, false, 0, 0, 0, 0, LightShadowIntent.Disabled))));
    }

    private Vector3 Eye => view is { } from ? from.At(viewed).Eye : walker.Eye;

    private Vector3 Forward => new(
        MathF.Sin(aim.YawRadians) * MathF.Cos(aim.PitchRadians), MathF.Sin(aim.PitchRadians), -MathF.Cos(aim.YawRadians) * MathF.Cos(aim.PitchRadians));

    private CameraDescriptor Camera()
    {
        (Vector3 eye, Vector3 target) = view is { } from ? from.At(viewed) : (walker.Eye, walker.Eye + Forward);
        CameraQueries.TryLookAtPose(eye, target, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, view?.FieldOfView ?? WalkerFieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private void PublishHud()
    {
        var now = room.Read();
        hudValue.Clear();
        uint root = hudValue.Object(
            ("things", hudValue.Number(now.Things)), ("whole", hudValue.Number(now.Untouched)), ("bodies", hudValue.Number(now.Bodies)), ("awake", hudValue.Number(now.Awake)),
            ("lit", hudValue.Number(now.Lit)), ("burning", hudValue.Number(now.Fire.Burning)), ("said", hudValue.String(said)), ("walks", hudValue.Boolean(view is null && showAt < 0)));
        hudPublisher.Publish(hudValue, root);
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
