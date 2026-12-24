using System.Diagnostics;
using System.Globalization;
using System.Numerics;
using System.Text;
using CsharpCity;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpCrowds;

/// <summary>Hundreds of people in one town: a market, a jam at a door, a panic and a company on the march.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const ulong SunId = 1, SkyLightId = 2, CartFact = 910, BeastFact = 911;
    private const float WalkSpeed = 3, RunSpeed = 6, FlySpeed = 9, EyeHeight = 1.62f, OverFloor = 0.05f;
    private const double FieldOfView = 60, Near = 0.1, Far = 500;
    private const float NearFocus = 18, FarFocus = 45, HudSeconds = 0.25f;
    private const string Stream = "crowds", Contract = "crowds.hud.v1";
    private static readonly Vector3 SunTravel = Vector3.Normalize(new(-0.5f, -0.8f, -0.42f));
    private static readonly KeyboardControl[] SceneKeys = [KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3, KeyboardControl.Digit4];

    private readonly IEngineContext engine;
    private readonly RenderResource sky;
    private readonly Camera camera;
    private readonly Light sun, skyLight;
    private readonly Town town;
    private readonly Figures figures;
    private readonly Scenes scenes;
    private readonly List<IDisposable> looks = [];
    private readonly Appearance cart, beast;
    private readonly FpsInput input = new(FpsInputConfig.Standard);
    private readonly CharacterControllerConfig walker;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;

    private LookState look;
    private Vector3 eye, middle;
    private CharacterMotion motion;
    private ulong sequence;
    private bool onFoot, drawn = true, focused = true;
    private double updateMs;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        sky = engine.Graphics.OpenResource(new("day.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, new(1, 0.94f, 0.84f), 3.2f, true, Vector3.Zero, SunTravel, true, 90, 0, 0, 0, LightShadowIntent.Requested)));
        skyLight = engine.Graphics.CreateLight(new(SkyLightId, false, 0, LightDescriptor.Hemisphere(new(0.55f, 0.68f, 0.9f), new(0.36f, 0.33f, 0.29f), 1.3f)));
        town = new(engine);
        engine.Graphics.PublishSnapshot(town.Still);
        figures = new(engine);
        scenes = new(engine, town);
        cart = Shape(CartShape());
        beast = Shape(BeastShape());
        CharacterControllerConfig standard = engine.Spatial.DefaultCharacterControllerConfig();
        walker = standard with { Ground = standard.Ground with { ForwardSpeed = RunSpeed, BackwardSpeed = RunSpeed, StrafeSpeed = RunSpeed } };
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        engine.CameraView.SetSkyBackground(sky);
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1));
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        Scene("market", 0);
    }

    public void Start() => Publish(0);

    public ProductUpdateResult Update(ProductUpdate update)
    {
        long began = Stopwatch.GetTimestamp();
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        look = input.IntegrateLook(look, frame).After;
        float passed = (float)update.Facts.FixedDeltaSeconds * update.Facts.AdmittedStepCount;
        PhysicalInputState keys = input.Physical;
        for (int index = 0; index < Scenes.Names.Length; index++)
            if (keys.Pressed(SceneKeys[index])) Scene(Scenes.Names[index], Usual(Scenes.Names[index]));
        if (keys.Pressed(KeyboardControl.KeyO)) Door("side", scenes.Shut[1]);
        if (keys.Pressed(KeyboardControl.KeyL)) Door("front", scenes.Shut[0]);
        if (keys.Pressed(KeyboardControl.KeyH)) scenes.Halt(!scenes.Halted);
        if (keys.Pressed(KeyboardControl.KeyC)) Scene(scenes.Scene, scenes.Asked >= 1600 ? 100 : scenes.Asked * 2);
        if (keys.Pressed(KeyboardControl.KeyF)) Foot(!onFoot);
        Move(frame, keys, passed);
        if (passed > 0)
        {
            scenes.Look(eye, focused ? NearFocus : 0, focused ? FarFocus : 0);
            scenes.Update(passed);
        }
        Publish(passed);
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        updateMs = Stopwatch.GetElapsedTime(began).TotalMilliseconds;
        return ProductUpdateResult.None;
    }

    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        hud.Dispose();
        engine.Graphics.PublishSnapshot([]);
        scenes.Dispose();
        figures.Dispose();
        for (int index = looks.Count - 1; index >= 0; index--) looks[index].Dispose();
        town.Dispose();
        engine.CameraView.ClearSkyBackground(default);
        camera.Dispose();
        sun.Dispose();
        skyLight.Dispose();
        sky.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("crowds.scene", Description = "Begins market, door, panic or company anew with so many people. 0 is the usual number.")]
    public string Scene(string name, int count)
    {
        if (!Scenes.Names.Contains(name)) return $"one of {string.Join(", ", Scenes.Names)}";
        scenes.Begin(name, count > 0 ? Math.Min(count, 4000) : Usual(name));
        if (!onFoot) View(name);
        return Inspect();
    }

    [DebugCommand("crowds.inspect", Description = "Read-only: the scene, who walks, waits or stands, what the last step cost, and how many came out of the hall.")]
    public string Inspect()
    {
        CrowdReadout read = scenes.Readout;
        string came = scenes.Scene == "door" ? $", {scenes.CameOut} came out" : "";
        return string.Create(CultureInfo.InvariantCulture, $"{scenes.Scene} after {scenes.Seconds:0.0} s: {read.Bodies} bodies, {read.Walking} walk, {read.Waiting} wait, {read.NoWay} have no way, {read.Thought} thought{came}; "
            + $"step {read.StepMicroseconds / 1000f:0.00} ms, waited {read.WaitedMicroseconds / 1000f:0.00} ms, {read.Ways} ways, {read.WaysCells} cells, {read.NarrowPlaces} narrow places; update {updateMs:0.00} ms; "
            + $"{figures.Count} figures; grid of {town.Navigation.WalkableCellCount} cells in {town.Navigation.DerivationMicroseconds / 1000} ms; eye {eye}");
    }

    [DebugCommand("crowds.where", Description = "Read-only: every body's id, place, speed, state and seconds held, one a line.")]
    public string Where()
    {
        StringBuilder all = new();
        foreach (CrowdWalker one in scenes.Walkers.Span)
            all.AppendLine(string.Create(CultureInfo.InvariantCulture, $"{one.Id} {one.Position.X:0.00} {one.Position.Y:0.00} {one.Position.Z:0.00} {one.Velocity.Length():0.00} {one.State} {one.HeldSeconds:0.0} {one.Sideways:0.0}"));
        return all.ToString();
    }

    [DebugCommand("crowds.door", Description = "Opens (true) or shuts the hall's front or side door.")]
    public string Door(string which, bool open)
    {
        scenes.OpenDoor(which == "side" ? 1 : 0, open);
        return $"{which} {(open ? "open" : "shut")}";
    }

    [DebugCommand("crowds.halt", Description = "Halts the company, or marches on.")]
    public string Halt(bool halt)
    {
        scenes.Halt(halt);
        return halt ? "halted" : "marching";
    }

    [DebugCommand("crowds.draw", Description = "Draws the people, or only has them walk: to tell the cost of the two apart.")]
    public string Draw(bool on)
    {
        drawn = on;
        return on ? "drawn" : "not drawn";
    }

    [DebugCommand("crowds.focus", Description = "Whether those far from the eye think less often.")]
    public string Focus(bool on)
    {
        focused = on;
        return on ? "by distance" : "everybody each step";
    }

    [DebugCommand("crowds.view", Description = "Looks at market, door, panic, company, stair, gate or above.")]
    public string View(string place)
    {
        Foot(false);
        (Vector3 at, Vector3 target) = place switch
        {
            "door" => (new Vector3(9.5f, 8.5f, -6.5f), new Vector3(0, 0, -20)),
            "panic" => (new Vector3(21, 9.5f, 15), new Vector3(-3, 0, -3)),
            "company" => (new Vector3(9, 4.2f, 9.5f), new Vector3(0, 1, 22)),
            "stair" => (new Vector3(-13, 3.2f, 3.5f), new Vector3(-21, 1, 9)),
            "gate" => (new Vector3(-6, 2.4f, 8), new Vector3(1, 1, 18)),
            "above" => (new Vector3(0, 46, 16), new Vector3(0, 0, -4)),
            _ => (new Vector3(15, 6.5f, 14.5f), new Vector3(-2, 0.5f, -1)),
        };
        return Eye(at.X, at.Y, at.Z, target.X, target.Y, target.Z);
    }

    [DebugCommand("crowds.eye", Description = "Looks from one point at another.")]
    public string Eye(float x, float y, float z, float toX, float toY, float toZ)
    {
        eye = new(x, y, z);
        Vector3 along = new Vector3(toX, toY, toZ) - eye;
        look = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return $"eye {eye}";
    }

    [DebugCommand("crowds.foot", Description = "Goes on foot among them, or flies. On foot they go round the player.")]
    public string Foot(bool on)
    {
        if (on && !onFoot)
        {
            middle = new Vector3(Math.Clamp(eye.X, -18, 18), walker.Shape.StandingHeight / 2 + OverFloor, Math.Clamp(eye.Z, -14, 14));
            motion = new(Vector3.Zero, Vector3.Zero, false, CharacterStance.Standing, 0, 0, 0, false, 0, Vector3.Zero, Vector3.Zero, Quaternion.Identity, Vector3.Zero, middle.Y, middle.Y, 0, 0);
        }
        onFoot = on;
        if (!on) scenes.Meet(null, default, 0);
        return on ? "on foot" : "flying";
    }

    private static int Usual(string scene) => scene switch { "door" => 120, "company" => 40, _ => 240 };

    private Vector3 Forward => new(MathF.Sin(look.YawRadians) * MathF.Cos(look.PitchRadians), MathF.Sin(look.PitchRadians), -MathF.Cos(look.YawRadians) * MathF.Cos(look.PitchRadians));

    private Vector3 Right => new(MathF.Cos(look.YawRadians), 0, MathF.Sin(look.YawRadians));

    private void Move(FpsInputFrame frame, PhysicalInputState keys, float passed)
    {
        if (!onFoot)
        {
            eye += (Forward * frame.Movement.Y + Right * frame.Movement.X) * (frame.SprintHeld ? 3 : 1) * FlySpeed * passed;
            return;
        }
        if (passed <= 0) return;
        Vector3 before = middle;
        CharacterControllerCommand command = new(default, frame.Movement * (frame.SprintHeld ? 1 : WalkSpeed / RunSpeed), look.YawRadians, false, false, false, Vector3.Zero, Vector3.Zero, passed, ++sequence);
        // The people are bodies to bump into as well.
        List<CharacterObstacle> met = [];
        foreach (CrowdWalker one in scenes.Walkers.Span)
            if (one.Id != Scenes.Player && Vector3.DistanceSquared(one.Position, middle) < 4)
                met.Add(new(one.Id, new(one.Position + Vector3.UnitY * 0.9f, Quaternion.Identity, Vector3.One), new(-0.17f, -0.9f, -0.17f), new(0.17f, 0.9f, 0.17f), true, one.Velocity, default));
        CharacterStepReceipt step = engine.Spatial.ProposeCharacterStep(new(default, town.Session, middle, motion, default, met.ToArray(), ReadOnlyMemory<CharacterMeshInstance>.Empty, walker, command));
        (middle, motion) = (step.Transform.Translation, step.Motion);
        Vector3 feet = middle - Vector3.UnitY * (walker.Shape.StandingHeight / 2 + OverFloor);
        eye = feet + Vector3.UnitY * EyeHeight;
        scenes.Meet(feet, (middle - before) / passed, look.YawRadians);
    }

    private void Publish(float passed)
    {
        List<AppearanceFact> facts = [.. town.DoorFacts(scenes.Shut)];
        List<ulong> gone = [];
        Show(CartFact, cart, scenes.CartPlace, 0);
        // It runs in bounds.
        Show(BeastFact, beast, scenes.BeastPlace, MathF.Abs(MathF.Sin(scenes.Seconds * 7)) * 0.22f);
        engine.Graphics.PublishChanges(new(facts.ToArray(), gone.ToArray(), ReadOnlyMemory<MeshJointAttachment>.Empty));
        figures.Show(drawn ? scenes.Walkers.Span : default, scenes.Roles, passed);
        // The numbers change too fast to read otherwise.
        if (scenes.Seconds % HudSeconds <= passed) PublishHud();

        void Show(ulong id, Appearance look, (Vector3 At, float Yaw)? place, float lift)
        {
            if (place is (Vector3 at, float yaw))
                facts.Add(new(id, false, 0, new Transform(at + Vector3.UnitY * lift, Quaternion.CreateFromAxisAngle(Vector3.UnitY, -yaw), Vector3.One), look, true, RenderLayer.Scene));
            else gone.Add(id);
        }
    }

    private void PublishHud()
    {
        CrowdReadout read = scenes.Readout;
        UiValueBuilder value = new();
        uint root = value.Object(
            ("scene", value.String(scenes.Scene)), ("bodies", value.Number(read.Bodies)), ("walking", value.Number(read.Walking)),
            ("waiting", value.Number(read.Waiting)), ("cameOut", value.Number(scenes.CameOut)), ("step", value.Number(read.StepMicroseconds / 1000f)));
        hudPublisher.Publish(value, root);
    }

    private CameraDescriptor Camera()
    {
        CameraQueries.TryLookAtPose(eye, eye + Forward, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, FieldOfView, 0, Near, Far), CameraViewports.Full);
    }

    private Appearance Shape(Shapes shapes)
    {
        Palette palette = Keep(new Palette(engine.Graphics));
        return Keep(engine.Graphics.CreateMeshAppearance(Keep(engine.Graphics.CreateMeshResource(shapes.Mesh(palette.Choose(new(3))).Mesh))));
    }

    /// <summary>A wagon with sacks on it behind an ox, 4.7 m long together, that goes along -z.</summary>
    private static Shapes CartShape()
    {
        const float ox = -0.95f, wagon = 1.2f;
        Shapes cart = new();
        cart.Box(Surface.Upper, new(0, 1, ox + 0.15f), new(0.7f, 0.7f, 1.6f));
        cart.Box(Surface.Upper, new(0, 1.12f, ox - 0.5f), new(0.78f, 0.75f, 0.65f));
        cart.Box(Surface.Upper, new(0, 1.05f, ox - 1.05f), new(0.42f, 0.46f, 0.6f));
        cart.Box(Surface.Timber, new(0, 1.55f, ox - 0.55f), new(1.15f, 0.12f, 0.14f));
        foreach (int side in (int[])[-1, 1])
        foreach (float z in (float[])[-0.5f, 0.75f])
            cart.Box(Surface.Upper, new(side * 0.24f, 0.33f, ox + z), new(0.2f, 0.66f, 0.22f));
        cart.Box(Surface.Timber, new(0, 0.62f, wagon), new(1.1f, 0.12f, 1.9f));
        foreach (int side in (int[])[-1, 1])
        {
            cart.Box(Surface.Timber, new(side * 0.55f, 0.85f, wagon), new(0.07f, 0.4f, 1.9f));
            cart.Box(Surface.Timber, new(side * 0.68f, 0.45f, wagon + 0.1f), new(0.1f, 0.9f, 0.34f));
            cart.Box(Surface.Timber, new(side * 0.68f, 0.45f, wagon + 0.1f), new(0.1f, 0.34f, 0.9f));
            cart.Box(Surface.Timber, new(side * 0.68f, 0.45f, wagon + 0.1f), new(0.1f, 0.68f, 0.68f));
            cart.Box(Surface.Timber, new(side * 0.52f, 0.95f, -0.6f), new(0.07f, 0.07f, 1.9f));
        }
        foreach ((float x, float z, float h) in ((float, float, float)[])[(-0.25f, -0.4f, 0.55f), (0.25f, 0, 0.7f), (-0.2f, 0.5f, 0.6f), (0.27f, 0.7f, 0.45f)])
            cart.Box(Surface.Upper, new(x, 0.68f + h / 2, wagon - 0.1f + z), new(0.46f, h, 0.5f));
        return cart;
    }

    /// <summary>A bull that got loose, all of it boxes.</summary>
    private static Shapes BeastShape()
    {
        Shapes bull = new();
        bull.Box(Surface.Timber, new(0, 1, 0.15f), new(0.75f, 0.75f, 1.6f));
        bull.Box(Surface.Timber, new(0, 1.2f, -0.55f), new(0.85f, 0.8f, 0.7f));
        bull.Box(Surface.Timber, new(0, 1.2f, -1.1f), new(0.45f, 0.5f, 0.6f));
        foreach (int side in (int[])[-1, 1])
        {
            bull.Box(Surface.Upper, new(side * 0.36f, 1.5f, -1.15f), new(0.35f, 0.09f, 0.09f));
            bull.Box(Surface.Upper, new(side * 0.52f, 1.62f, -1.2f), new(0.08f, 0.26f, 0.08f));
            foreach (float z in (float[])[-0.55f, 0.75f]) bull.Box(Surface.Timber, new(side * 0.26f, 0.33f, z), new(0.2f, 0.66f, 0.22f));
        }
        bull.Box(Surface.Timber, new(0, 0.95f, 1), new(0.08f, 0.7f, 0.08f));
        return bull;
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        looks.Add(resource);
        return resource;
    }
}
