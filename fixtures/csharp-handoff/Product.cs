using System.Diagnostics;
using System.Globalization;
using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpHandoff;

/// <summary>Two villagers of one crowd who meet where both can stand, hand over a cup and go on.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const ulong SunId = 1, SkyLightId = 2;
    private const string Stream = "handoff", Contract = "handoff.hud.v1";
    private const float HudSeconds = 0.2f, ChestHeight = 1.18f, BodyHeight = 0.95f, PutsAhead = 1.3f, NearView = 3.4f;
    private const double Near = 0.05, Far = 200;
    /// <summary>Fine enough for a collar's shadow on a shoulder a metre from the eye, and as far as the houses.</summary>
    private const float SunShadowRange = 20;
    private const uint SunShadowTexels = 2048;
    private static readonly Vector3 SunTravel = Vector3.Normalize(new(-0.45f, -0.8f, -0.5f));
    private static readonly string[] Views = ["square", "near", "left", "right", "feet", "giver", "receiver"];

    private readonly IEngineContext engine;
    private readonly RenderResource sky;
    private readonly Camera camera;
    private readonly Light sun, skyLight;
    private readonly Yard yard;
    private readonly Cast cast;
    private readonly List<IDisposable> owned = [];
    private readonly Dictionary<string, (Body Body, RenderResource Mesh, Appearance Look)> bodies = [];
    private readonly PhysicalInputState keys = new();
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;

    private Company company = null!;
    private Play play = null!;
    private int scene, pair, view, put;
    private float sinceHud, longestStep, watched;
    private Vector3 watches, watchedFrom;
    private double updateMs, worstUpdateMs;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        cast = Cast.Read(engine.Content);
        sky = engine.Graphics.OpenResource(new("day.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, new(1, 0.94f, 0.84f), 3, true, Vector3.Zero, SunTravel, true, SunShadowRange, 0, 0, 0, LightShadowIntent.Requested) with { ShadowResolution = SunShadowTexels, ShadowSoft = true }));
        skyLight = engine.Graphics.CreateLight(new(SkyLightId, false, 0, LightDescriptor.Hemisphere(new(0.6f, 0.7f, 0.9f), new(0.4f, 0.36f, 0.32f), 1.5f)));
        yard = new(engine, cast.CupRadius, cast.CupHeight);
        foreach (Body body in cast.Bodies) bodies[body.Name] = Load(body);
        Begin();
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        engine.CameraView.SetSkyBackground(sky);
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1));
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        PublishHud();
    }

    public void Start() { }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        long began = Stopwatch.GetTimestamp();
        keys.Consume(update.Input);
        if (keys.Pressed(KeyboardControl.KeyN)) Turn(1);
        if (keys.Pressed(KeyboardControl.KeyP)) Turn(-1);
        if (keys.Pressed(KeyboardControl.KeyR)) Begin();
        if (keys.Pressed(KeyboardControl.KeyG)) Pair((pair + 1) % cast.Pairs.Length);
        if (keys.Pressed(KeyboardControl.KeyV)) view = (view + 1) % Views.Length;
        if (keys.Pressed(KeyboardControl.KeyB)) Block();
        if (keys.Pressed(KeyboardControl.KeyC)) Clear();
        if (keys.Pressed(KeyboardControl.KeyX)) CallOff();
        float passed = 0;
        for (uint step = 0; step < update.Facts.AdmittedStepCount; step++)
        {
            long stepBegan = Stopwatch.GetTimestamp();
            play.Advance();
            longestStep = MathF.Max(longestStep, (float)Stopwatch.GetElapsedTime(stepBegan).TotalMilliseconds);
            passed += Play.Step;
        }
        if (passed > 0)
        {
            yard.Show(play.Square.Barrels);
            company.Show(play.Handoff, passed);
            Watch(passed);
        }
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        updateMs = Stopwatch.GetElapsedTime(began).TotalMilliseconds;
        worstUpdateMs = Math.Max(worstUpdateMs, updateMs);
        if ((sinceHud += passed) >= HudSeconds) PublishHud();
        return ProductUpdateResult.None;
    }

    public void Pause() => keys.Clear();
    public void Resume() { }
    public void Restart() => Begin();
    public void Shutdown() { }

    public void Dispose()
    {
        hud.Dispose();
        play.Dispose();
        company.Dispose();
        engine.Graphics.PublishSnapshot([]);
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
        yard.Dispose();
        engine.CameraView.ClearSkyBackground(default);
        camera.Dispose();
        sun.Dispose();
        skyLight.Dispose();
        sky.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("handoff.scenes", Description = "Read-only: the scenes by number.")]
    public string ScenesByNumber() => string.Join("\n", Scenes.All.Select((one, index) => $"{index} {one.Name}"));

    [DebugCommand("handoff.scene", Description = "Begins a scene anew, by its number.")]
    public string Scene(int number)
    {
        if (number < 0 || number >= Scenes.All.Length) return ScenesByNumber();
        scene = number;
        Begin();
        return Scenes.All[scene].Name;
    }

    [DebugCommand("handoff.pair", Description = "Has another two of the cast do it, by number: each pair was fitted to one another.")]
    public string Pair(int number)
    {
        pair = Math.Clamp(number, 0, cast.Pairs.Length - 1);
        Begin();
        return $"{cast.Pairs[pair].Giver.Body} gives, {cast.Pairs[pair].Receiver.Body} takes";
    }

    [DebugCommand("handoff.view", Description = "Looks from square or near, at the hands from left or right, low at the feet, or goes beside giver or receiver.")]
    public string View(string name)
    {
        int found = Array.IndexOf(Views, name);
        if (found < 0) return string.Join(", ", Views);
        view = found;
        return name;
    }

    [DebugCommand("handoff.put", Description = "Puts a barrel down at x, z in metres. The same number moves it.")]
    public string Put(int number, float x, float z)
    {
        play.Square.Put(number, new(new(x, 0, z)));
        return $"barrel {number} at {x:0.00}, {z:0.00}";
    }

    [DebugCommand("handoff.take", Description = "Takes a barrel away.")]
    public string Take(int number)
    {
        play.Square.Take(number);
        return $"barrel {number} is gone";
    }

    [DebugCommand("handoff.off", Description = "Calls it off, as long as the cup has not changed hands.")]
    public string CallOff()
    {
        play.Handoff.CallOff();
        return play.Handoff.Phase.ToString();
    }

    [DebugCommand("handoff.inspect", Description = "Read-only: how far it is, where both are, whose the cup is, and what was seen and spent.")]
    public string Inspect()
    {
        Handoff now = play.Handoff;
        Seen seen = company.Seen;
        PlanEffort effort = play.Planner.Effort;
        return string.Create(CultureInfo.InvariantCulture, $"{play.Scene.Name} after {play.Seconds:0.00} s: {now.Phase}, {now.Outcome}, the cup is the {now.Carrier}'s, hands at {now.Clock:0.000} s, held {now.Held:0.00} s\n"
            + $"giver {At(Role.Giver)}\nreceiver {At(Role.Receiver)}\n"
            + $"cup {company.Cup.At.X:0.0000} {company.Cup.At.Y:0.0000} {company.Cup.At.Z:0.0000}; worst apart in both hands {seen.Apart * 1000:0.000} mm; at the change it moved {seen.Jump * 1000:0.000} mm and its speed by {seen.SpeedChange * 1000:0.0} mm/s; sampled and drawn {seen.Sampled * 1000:0.000} mm\n"
            + $"feet: flat ones slid {seen.Slid * 1000:0.000} mm, over the ball {seen.SlidOverBall * 1000:0.000} mm, ankles drawn {seen.Missed * 1000:0.000} mm from where they were put\n"
            + $"last search {effort.Microseconds:0} us, {effort.Places} places, {effort.Queries} queries; longest step {longestStep:0.00} ms; update {updateMs:0.00} ms, worst {worstUpdateMs:0.00} ms");

        string At(Role role)
        {
            CrowdWalker one = now.Of(role).Now;
            return string.Create(CultureInfo.InvariantCulture, $"{one.Position.X:0.0000} {one.Position.Z:0.0000} yaw {one.YawRadians:0.0000} at {one.Velocity.Length():0.00} m/s, {now.Of(role).Going}");
        }
    }

    [DebugCommand("handoff.log", Description = "Read-only: what happened in this scene, by the step it happened in.")]
    public string Log() => string.Join("\n", play.Handoff.Happenings);

    private void Turn(int by)
    {
        scene = (scene + by + Scenes.All.Length) % Scenes.All.Length;
        Begin();
    }

    private void Begin()
    {
        play?.Dispose();
        company?.Dispose();
        Pair two = cast.Pairs[pair];
        company = new(engine, two, name => bodies[name], yard.Cup);
        play = new(engine, Scenes.All[scene], two.Formation, two.Times, new(), company, company.Of(Role.Giver).Gait, company.Of(Role.Receiver).Gait);
        (put, longestStep, worstUpdateMs, watched) = (play.Scene.Barrels.Length + play.Scene.Edits.Length, 0, 0, 0);
        yard.Show(play.Square.Barrels);
    }

    /// <summary>Puts a barrel in the way of whoever still walks.</summary>
    private void Block()
    {
        Walker walker = play.Handoff.Of(play.Handoff.Of(Role.Giver).Going == Going.Walks ? Role.Giver : Role.Receiver);
        play.Square.Put(put++, new(walker.Now.Position + walker.Stance.Ahead * PutsAhead));
    }

    private void Clear() => play.Square.Clear();

    private (Body, RenderResource, Appearance) Load(Body body)
    {
        RenderResource mesh = Keep(engine.Animation.OpenAnimatedMesh(new($"people/{body.Name}.glb")));
        foreach (string pack in (string[])[body.Motions, .. cast.Pairs.SelectMany(two => (Fitted[])[two.Giver, two.Receiver]).Where(one => one.Body == body.Name).Select(one => one.Clips), cast.Refusal])
            Villager.Associate(engine.Animation, mesh, Keep(engine.Animation.OpenAnimationClipPack(new(pack))));
        return (body, mesh, Keep(engine.Animation.CreateAnimatedMeshAppearance(new(mesh))));
    }

    /// <summary>The near views stay where the two are to meet, and glide there when that changes.</summary>
    private void Watch(float passed)
    {
        if (play.Handoff.Meeting is not Meeting meeting) return;
        Vector3 across = Vector3.Normalize(meeting.Receiver.At - meeting.Giver.At), side = new(-across.Z, 0, across.X);
        // From the side no barrel stands on.
        if (Free(-side) > Free(side)) side = -side;
        watched = watched == 0 ? 1 : MathF.Min(1, passed * 3);
        watches = Vector3.Lerp(watches, meeting.Middle, watched);
        watchedFrom = Vector3.Lerp(watchedFrom, side, watched);

        float Free(Vector3 way) => play.Square.Barrels.Values.Select(one => Vector3.Distance(one.At, meeting.Middle + way * NearView / 2)).DefaultIfEmpty(float.PositiveInfinity).Min();
    }

    private CameraDescriptor Camera()
    {
        Vector3 side = watchedFrom == Vector3.Zero ? Vector3.UnitZ : watchedFrom;
        (Vector3 eye, Vector3 at, double field) = Views[view] switch
        {
            "near" => (watches + side * NearView + Vector3.UnitY * 1.5f, watches + Vector3.UnitY * BodyHeight, 38d),
            "left" => (watches + side * 1.15f + Vector3.UnitY * 1.45f, watches + Vector3.UnitY * ChestHeight, 36d),
            "right" => (watches - side * 1.15f + Vector3.UnitY * 1.45f, watches + Vector3.UnitY * ChestHeight, 36d),
            "feet" => (watches + side * NearView * 0.6f + Vector3.UnitY * 0.4f, watches + Vector3.UnitY * 0.3f, 32d),
            "giver" => Beside(Role.Giver),
            "receiver" => Beside(Role.Receiver),
            _ => (new Vector3(0, 3.4f, 7.4f), new Vector3(0, 0.55f, 0), 46d),
        };
        CameraQueries.TryLookAtPose(eye, at, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, field, 0, Near, Far), CameraViewports.Full);

        (Vector3, Vector3, double) Beside(Role role)
        {
            Vector3 stands = play.Handoff.Of(role).Now.Position;
            return (stands + new Vector3(0, 0.9f, 3.4f), stands + Vector3.UnitY * 0.8f, 36d);
        }
    }

    private void PublishHud()
    {
        sinceHud = 0;
        Handoff now = play.Handoff;
        Pair two = cast.Pairs[pair];
        UiValueBuilder value = new();
        hudPublisher.Publish(value, value.Object(
            ("scene", value.String(play.Scene.Name)), ("giver", value.String(two.Giver.Body)), ("receiver", value.String(two.Receiver.Body)),
            ("phase", value.String(now.Phase.ToString())), ("outcome", value.String(now.Outcome.ToString())), ("carrier", value.String(now.Carrier == Role.Giver ? two.Giver.Body : two.Receiver.Body)),
            ("last", value.String(now.Happenings.Count > 0 ? now.Happenings[^1].What : string.Empty)), ("search", value.Number(play.Planner.Effort.Microseconds / 1000))));
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
