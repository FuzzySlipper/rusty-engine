using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Input;

namespace CsharpReactingRoom;

/// <summary>A camera, some keys and the pictures round <see cref="Room"/>, which is what this is about.</summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "room", Contract = "room.hud.v1";
    private const double FieldOfView = 60, Near = 0.05, Far = 400;
    private const float FogReach = 25, WalkSpeed = 3, RunSpeed = 9, Charge = 0.3f, StormWind = 8, StormRain = 60;
    private static readonly Vector3 Middle = new(3.2f, 1.2f, 3.6f), Corner = new(1.7f, 0.55f, 1.7f);

    private static readonly Dictionary<string, (Vector3 Eye, Vector3 Target)> Views = new()
    {
        ["front"] = (new(4.6f, 2.3f, 9.6f), new(4.2f, 1.9f, 4)),
        ["inside"] = (new(6.7f, 2.1f, 5.1f), new(2.4f, 1.3f, 2.6f)),
        ["above"] = (new(10.4f, 7.2f, 10.2f), new(4.2f, 1.8f, 3.6f)),
    };
    private static readonly KeyboardControl[] ViewKeys = [KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3];

    /// <summary>What happens in the show, by the second it happens at.</summary>
    private static readonly (double At, Action<Product> Do)[] Show =
    [
        (1, show => show.room.Spill(Corner)),
        (2, show => show.room.Light(Corner)),
        (6, show => show.room.Light(null)),
        (50, show => show.room.Flood(true)),
        (52, show => show.room.SetDoor(open: false)),
        (82, show => show.room.Flood(false)),
        (88, show => show.room.Explode(Middle, Charge)),
        (100, show => show.Storm(true)),
    ];

    /// <summary>The other show: the same fire in the shut room.</summary>
    private static readonly (double At, Action<Product> Do)[] ShutShow =
    [
        (0, show => show.room.SetDoor(open: false)),
        (1, show => show.room.Spill(Corner)),
        (2, show => show.room.Light(Corner)),
        (6, show => show.room.Light(null)),
    ];

    /// <summary>And a flood in it, until the window gives way to the weight of the water.</summary>
    private static readonly (double At, Action<Product> Do)[] FloodShow =
    [
        (0, show => show.room.SetDoor(open: false)),
        (1, show => show.room.Flood(true)),
        (70, show => show.room.Flood(false)),
    ];

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly VoxelSceneMaterialBinding[] looks;
    private readonly Material water, falls;
    private readonly Appearance leaf, charred, ground;
    private readonly Camera camera;
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly FpsInput input = new(FpsInputConfig.Standard);

    private Room room;
    private Vector3 eye;
    private LookState aim;
    private (double At, Action<Product> Do)[] show = Show;
    private double showAt = -1;
    private bool isLit, storms;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        Color white = new(1, 1, 1, 1);
        VoxelSceneMaterialBinding Surface(Stuff stuff, string picture, float roughness, float metalness = 0, Color? tint = null) => new((uint)stuff, Keep(engine.Graphics.CreateMaterial(
            new MaterialRequest(tint ?? white, Picture(picture), roughness, white, default, 0, false) with { Metalness = metalness, TextureScale = new(1 / 16f) })));
        looks =
        [
            Surface(Stuff.Wood, "boards", 0.75f), Surface(Stuff.Char, "charred", 0.9f), Surface(Stuff.Brick, "brick", 0.9f, tint: new(0.62f, 0.3f, 0.2f, 1)), Surface(Stuff.Iron, "iron", 0.5f, 0.8f),
            new((uint)Stuff.Glass, Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0.55f, 0.72f, 0.7f, 0.25f), default(RenderResourceReference), 0.08f, white, default, 0, false, MaterialAlphaMode.Blend, 0)))),
        ];
        RenderResource ripples = Data("ripples"), foam = Data("foam");
        MaterialWater wet = new(new(0.1f, 0.3f, 0.3f, 1), new(0.02f, 0.1f, 0.11f, 1), 2, 0.1f, 0.7f, new(0.03f, 0.02f), new(0.05f, 0.03f), new(-0.02f, 0.04f), 2, foam, ripples, new(0.32f, 0.66f, 0.68f, 1), 2.2f, 0.35f);
        Material Clear(float roughness, float alpha, bool bothSides) => Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(1, 1, 1, alpha), default(RenderResourceReference),
            roughness, white, default, 0, bothSides, MaterialAlphaMode.Blend, 0) with { NormalMap = ripples, NormalScale = 0.35f, Water = wet }));
        (water, falls) = (Clear(0.06f, 0.5f, true), Clear(0.3f, 0.8f, false));
        leaf = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.2f, 0.1f, 0.04f, 1))));
        charred = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.02f, 0.017f, 0.015f, 1))));
        ground = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.05f, 0.07f, 0.03f, 1))));

        engine.CameraView.SetSkyBackground(Picture("dusk"));
        engine.CameraView.SetSkyLight(new(0.6f));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1));
        engine.CameraView.SetVolumetricFog(new(0, new(0.6f), 0.2f, 0, 0, FogReach, 1));
        Keep(engine.Graphics.CreateLight(new(1, false, 0, new(LightKind.Directional, new(1, 0.7f, 0.45f), 1.6f, true, Vector3.Zero,
            Vector3.Normalize(new(-0.6f, -0.45f, -0.75f)), true, 0, 2, 0, 0, LightShadowIntent.Requested))));

        room = new(engine, looks, water, falls);
        camera = engine.CameraView.CreateCamera(Camera());
        engine.CameraView.SetActiveCamera(camera);
        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        View("front");
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        aim = input.IntegrateLook(aim, frame).After;
        float seconds = (float)update.Facts.FixedDeltaSeconds, passed = seconds * update.Facts.AdmittedStepCount;
        PhysicalInputState keys = input.Physical;
        eye += (Forward * frame.Movement.Y + Right * frame.Movement.X) * (keys.Held(KeyboardControl.ShiftLeft) ? RunSpeed : WalkSpeed) * passed;
        Choose(keys);
        Prompt(passed);
        room.Update(update.Facts.AdmittedStepCount, seconds);
        engine.CameraView.UpdateCamera(new(camera, Camera()));
        AppearanceFact earth = new(1, false, 0, new(new(4.5f, -0.3f, 3.75f), Quaternion.Identity, new(300, 0.5f, 300)), ground, true, RenderLayer.Scene);
        AppearanceFact door = new(2, false, 0, new(room.Leaf.Center, room.Leaf.Rotation, room.Leaf.HalfExtents * 2), room.DoorCharred ? charred : leaf, room.DoorStands, RenderLayer.Scene);
        engine.Graphics.PublishSnapshot([earth, door]);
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

    [DebugCommand("room.play", Description = "Starts over and plays the show: a fire, a flood behind a shut door, a charge, and a storm.")]
    public string Play() => Play(Show);

    [DebugCommand("room.shut", Description = "Starts over and burns the room with its door shut: the window falls out, and the fire breathes.")]
    public string PlayShut() => Play(ShutShow);

    [DebugCommand("room.flood", Description = "Starts over and floods the room with its door shut, until the window gives way.")]
    public string PlayFlood() => Play(FloodShow);

    private string Play((double At, Action<Product> Do)[] chosen)
    {
        Reset();
        (show, showAt) = (chosen, 0);
        return View("front");
    }

    [DebugCommand("room.reset", Description = "Starts over with a whole, dry, unburnt room.")]
    public string Reset()
    {
        room.Dispose();
        room = new(engine, looks, water, falls);
        (showAt, isLit, storms) = (-1, false, false);
        return "reset";
    }

    [DebugCommand("room.view", Description = "Looks from a fixed place: front, inside or above.")]
    public string View(string name)
    {
        if (!Views.TryGetValue(name, out (Vector3 Eye, Vector3 Target) view)) return $"no view {name}";
        eye = view.Eye;
        Vector3 along = view.Target - view.Eye;
        aim = new(MathF.Atan2(along.X, -along.Z), MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()));
        return name;
    }

    [DebugCommand("room.light", Description = "Holds a flame to a point in metres.")]
    public string Light(float x, float y, float z)
    {
        room.Light(new(x, y, z));
        return Inspect();
    }

    [DebugCommand("room.spill", Description = "Spills oil about a point in metres.")]
    public string Spill(float x, float y, float z)
    {
        room.Spill(new(x, y, z));
        return Inspect();
    }

    [DebugCommand("room.douse", Description = "Takes the flame away.")]
    public string Douse()
    {
        room.Light(null);
        return Inspect();
    }

    [DebugCommand("room.charge", Description = "Sets off so many kilograms of TNT at a point in metres.")]
    public string Explode(float kilograms, float x, float y, float z)
    {
        room.Explode(new(x, y, z), kilograms);
        return Inspect();
    }

    [DebugCommand("room.main", Description = "Bursts the main under the ceiling (true) or shuts it off (false).")]
    public string Flood(bool on)
    {
        room.Flood(on);
        return Inspect();
    }

    [DebugCommand("room.door", Description = "Opens the door (true) or shuts it (false).")]
    public string Door(bool open)
    {
        room.SetDoor(open);
        return Inspect();
    }

    [DebugCommand("room.storm", Description = "Wind and rain outside (true) or none (false).")]
    public string Storm(bool on)
    {
        storms = on;
        room.Weather(on ? new(StormWind, 0, -StormWind / 2) : default, on ? StormRain : 0);
        return Inspect();
    }

    [DebugCommand("room.inspect", Description = "Read-only: what burns, smokes, floods and flies, what someone in the middle feels, and what it costs.")]
    public string Inspect()
    {
        (FireReadout fire, SmokeReadout smoke, PlaceWaterReadout water, BlastReadout blast, VoxelPlaceReadout place, int bodies) = room.Read();
        (SmokeSample air, FireSample heat, PlaceWaterSample wet, BlastSample push) = room.Feel(Middle);
        return string.Join('\n',
            $"fire: {fire.Burning} burning, {fire.Watts / 1e6:F2} MW; {fire.Burnt} burnt; {fire.StepMicroseconds} us a step, load {fire.Load:P1}",
            $"door: {(room.DoorStands ? room.DoorCharred ? "charred" : "stands" : "gone")}; {room.Cracked} voxels of glass cracked",
            $"smoke: {smoke.Smoke:F0} g; {smoke.StepMicroseconds} us a step, load {smoke.Load:P1}",
            $"water: {water.Volume:F2} m3, {water.Left:F2} gone out, {water.Broken} voxels and doors gave way to it; {water.StepMicroseconds} us a step, load {water.Load:P1}",
            $"blast: at rest {blast.AtRest}, {blast.PendingSeconds:F2} s behind",
            $"place: {place.Reads} readings, the last {place.CellsRead} cells in {place.ReadMicroseconds} us; {bodies} bodies",
            $"in the middle: {air.Smoke:F2} g/m3, {air.Warmth:F0} K warmer, {heat.Glare:F0} W/m2, {(wet.Wet ? $"{wet.Depth:F2} m under water" : "dry")}, {push.Front.Peak / 1000:F1} kPa at most");
    }

    private void Choose(PhysicalInputState keys)
    {
        // Held to whatever is ahead while the button is down.
        Vector3? held = keys.Held(PointerButton.Primary) ? room.Aim(eye, Forward) : null;
        if (held is not null || isLit) room.Light(held);
        isLit = held is not null;
        if (keys.Pressed(KeyboardControl.KeyB) && room.Aim(eye, Forward) is { } at) room.Explode(at - Forward * 0.3f, Charge);
        if (keys.Pressed(KeyboardControl.KeyO) && room.Aim(eye, Forward) is { } oil) room.Spill(oil);
        if (keys.Pressed(KeyboardControl.KeyF)) room.Flood(!room.Flows);
        if (keys.Pressed(KeyboardControl.KeyE)) room.SetDoor(!room.DoorOpen);
        if (keys.Pressed(KeyboardControl.KeyK)) Storm(!storms);
        if (keys.Pressed(KeyboardControl.KeyH)) Play();
        if (keys.Pressed(KeyboardControl.KeyJ)) PlayShut();
        if (keys.Pressed(KeyboardControl.KeyL)) PlayFlood();
        if (keys.Pressed(KeyboardControl.KeyR)) Reset();
        for (int view = 0; view < ViewKeys.Length; view++)
            if (keys.Pressed(ViewKeys[view])) View(Views.Keys.ElementAt(view));
    }

    private void Prompt(float seconds)
    {
        if (showAt < 0) return;
        double next = showAt + seconds;
        foreach ((double at, Action<Product> act) in show)
            if (at >= showAt && at < next) act(this);
        if (showAt >= 0) showAt = next;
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
        (FireReadout fire, SmokeReadout smoke, PlaceWaterReadout water, _, _, _) = room.Read();
        (SmokeSample air, FireSample heat, PlaceWaterSample wet, _) = room.Feel(eye);
        hudValue.Clear();
        uint root = hudValue.Object(
            ("burning", hudValue.Number(fire.Burning)), ("watts", hudValue.Number(fire.Watts)), ("smoke", hudValue.Number(smoke.Smoke)), ("water", hudValue.Number(water.Volume)),
            ("breathes", hudValue.Number(air.Smoke)), ("warmth", hudValue.Number(air.Warmth)), ("glare", hudValue.Number(heat.Glare)), ("under", hudValue.Number(wet.Wet ? wet.Depth : 0)),
            ("load", hudValue.Number(fire.Load + smoke.Load + water.Load)));
        hudPublisher.Publish(hudValue, root);
    }

    private RenderResource Picture(string name) => Keep(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);

    private RenderResource Data(string name) => Keep(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, TextureWrap.Repeat, TextureColorSpace.Linear)).Handle);

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
