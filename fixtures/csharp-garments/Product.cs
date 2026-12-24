using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpGarments;

/// <summary>Someone in a skirt and a cloak the renderer solves as cloth, on a walk with turns, a run, a seat and stairs.
/// A friend in the same clothes stands by: one character at a time is solved, the nearest, so the friend's follow the pose.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const ulong SunId = 1, SkyLightId = 2, WearerId = 10, FriendId = 11, StageId = 100;
    private const float SunIntensity = 3.2f, SunReach = 24, SkyIntensity = 1.3f;
    private const float Away = 3.4f, EyeHeight = 1.35f, LookHeight = .9f, EaseSeconds = .15f;
    private static readonly Vector3 SunTravel = Vector3.Normalize(new(.55f, -.8f, .35f)), SunColour = new(1, .95f, .86f);
    private static readonly Vector3 FriendAt = new(-8, 0, 1), Elsewhere = new(4, 0, 0);
    private static readonly Color Backdrop = new(.32f, .40f, .50f, 1);
    private static readonly Dictionary<string, float> Views = new()
    {
        ["back"] = MathF.PI, ["side"] = MathF.PI / 2, ["front"] = 0, ["quarter"] = .75f * MathF.PI,
    };
    private static readonly (KeyboardControl Key, string View)[] ViewKeys =
    [
        (KeyboardControl.Digit1, "back"), (KeyboardControl.Digit2, "side"), (KeyboardControl.Digit3, "front"), (KeyboardControl.Digit4, "quarter"),
    ];

    private readonly IEngineContext engine;
    private readonly PhysicalInputState keys = new();
    private readonly RenderResource mesh;
    private readonly Wearer wearer, friend;
    private readonly Stage stage;
    private readonly Light sun, skyLight;
    private readonly Camera camera;
    private Walker walker = new();
    private Vector3 looksAt;
    private string view = "quarter";
    private float angle = Views["quarter"], friendTime;
    private bool friendShown = true;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        using ContentReference source = engine.Content.OpenReference(new("wearer.glb"));
        mesh = engine.Animation.OpenAnimatedMeshFromContent(new(source));
        wearer = new(engine, mesh, WearerId);
        friend = new(engine, mesh, FriendId);
        stage = new(engine.Graphics);
        engine.CameraView.SetBackgroundColor(new(Backdrop));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1));
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, SunColour, SunIntensity, true,
            Vector3.Zero, SunTravel, true, SunReach, 0, 0, 0, LightShadowIntent.Requested)));
        skyLight = engine.Graphics.CreateLight(new(SkyLightId, false, 0, LightDescriptor.Hemisphere(new(.6f, .72f, .9f), new(.34f, .32f, .3f), SkyIntensity)));
        looksAt = walker.Root;
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        Publish();
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        keys.Consume(update.Input);
        foreach ((KeyboardControl key, string name) in ViewKeys)
            if (keys.Pressed(key)) View(name);
        if (keys.Pressed(KeyboardControl.KeyH)) Play();
        if (keys.Pressed(KeyboardControl.KeyT)) Teleport();
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++)
        {
            float seconds = (float)update.Facts.FixedDeltaSeconds;
            if (!walker.Advance(seconds)) walker = new();
            friendTime += seconds;
            float ease = 1 - MathF.Exp(-seconds / EaseSeconds);
            looksAt = Vector3.DistanceSquared(looksAt, walker.Root) > 4 ? walker.Root : Vector3.Lerp(looksAt, walker.Root, ease);
            angle += MathF.IEEERemainder(walker.Yaw + Views[view] - angle, MathF.Tau) * ease / 2;
        }
        Publish();
        return ProductUpdateResult.None;
    }

    private void Publish()
    {
        float fading = 1 - Math.Clamp(walker.Faded / Route.Fade, 0, 1);
        wearer.Pose(walker.Now, walker.Before, fading * fading * (3 - 2 * fading));
        friend.Pose((Route.Idle, friendTime), default, 0);
        List<AppearanceFact> facts = [new(StageId, false, 0, new Transform(Vector3.Zero, Quaternion.Identity, Vector3.One), stage.Look, true, RenderLayer.Scene), wearer.At(walker.Root, walker.Facing)];
        if (friendShown) facts.Add(friend.At(FriendAt, Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI / 2)));
        engine.Graphics.PublishSnapshot(facts.ToArray());
        engine.CameraView.UpdateCamera(new(camera, Camera()));
    }

    private CameraDescriptor Camera()
    {
        Vector3 eye = looksAt + new Vector3(MathF.Sin(angle), 0, MathF.Cos(angle)) * Away + Vector3.UnitY * EyeHeight;
        CameraQueries.TryLookAtPose(eye, looksAt + Vector3.UnitY * LookHeight, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, 45, 0, .05f, 200), CameraViewports.Full);
    }

    [DebugCommand("garments.play", Description = "Starts the walk again: walk, turn, run, wheel about, stop, sit, stairs.")]
    public string Play()
    {
        walker = new();
        friendTime = 0;
        return Inspect();
    }

    [DebugCommand("garments.view", Description = "Watches her from behind (back), the side, the front or a quarter.")]
    public string View(string name)
    {
        if (!Views.ContainsKey(name)) return $"no view {name}";
        view = name;
        return Inspect();
    }

    [DebugCommand("garments.teleport", Description = "Puts her four metres to the side at once: her clothes go with her.")]
    public string Teleport()
    {
        walker.Move(Elsewhere);
        return Inspect();
    }

    [DebugCommand("garments.friend", Description = "Shows or hides the friend, whose clothes follow the pose: one character at a time is solved.")]
    public string Friend(bool shown)
    {
        friendShown = shown;
        return Inspect();
    }

    [DebugCommand("garments.inspect", Description = "Read-only: where on the walk she is. engine.renderer says whose garments are solved, and their time.")]
    public string Inspect() => $"{walker.Leg.Name} at {walker.Seconds:F2} of {Route.Duration:F1} s; view {view}; friend {(friendShown ? "shown" : "hidden")}";

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    public void Start() { }
    public void Pause() => keys.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        foreach (IDisposable owner in new IDisposable[] { wearer, friend, mesh, stage, camera, sun, skyLight }) owner.Dispose();
    }
}
