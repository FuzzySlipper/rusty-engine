using System.Diagnostics;
using System.Numerics;
using System.Text.Json;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Heightfields;
using Rusty.Engine.Input;

namespace CsharpVoyage;

/// <summary>
/// A coaster to sail out of a cove and into weather. The sea it floats on, the sea the camera and the
/// buoys read and the sea that is drawn are one ocean. Two routes sail by themselves, the same way each
/// time, and the hands take over whenever they touch the helm.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "voyage", Contract = "voyage.hud.v1";
    private const ulong Seed = 1190;
    private const float Gravity = 9.81f;
    private const ulong FirstShipId = 10, LanternLightId = 5;
    private const float KnotsPerMetre = 1.943844f;
    // The land: metre cells about the camera, then coarser ones out to the hills.
    private const uint TileCells = 32;
    private static readonly HeightfieldRing[] Rings = [new(1, 60), new(4, 340), new(16, 1400)];
    private const float GroundTileMetres = 1 / 6f;
    private const double GroundReach = 48;
    private const int CommitsPerUpdate = 8;
    // The sheltered berth, and where the fleet lies when there is one: line abreast, outside.
    private static readonly Berth Quay = new(new(2, 232), MathF.PI);
    private static readonly Vector2 Formation = new(38, 0);
    private const int MostShips = 16;
    private static readonly Vector3 LanternColor = new(1, 0.62f, 0.28f);
    private const float LanternIntensity = 14, LanternRange = 11;
    private const float SeaChangeSeconds = 30, DaySpeed = 0.12f, StormSpeed = 0.12f;
    /// <summary>How far the stick must be over before the hands have the helm again.</summary>
    private const float HandsOn = 0.2f;
    private static readonly View[] Views = [View.Helm, View.Chase, View.Bow, View.Deck, View.Hold, View.Circle, View.Waterline, View.Under, View.Shore];
    private static readonly KeyboardControl[] ViewKeys =
        [KeyboardControl.Digit1, KeyboardControl.Digit2, KeyboardControl.Digit3, KeyboardControl.Digit4, KeyboardControl.Digit5,
            KeyboardControl.Digit6, KeyboardControl.Digit7, KeyboardControl.Digit8, KeyboardControl.Digit9];

    private readonly IEngineContext engine;
    private readonly Camera camera;
    private readonly Ocean ocean;
    private readonly Heightfield land;
    private readonly HeightfieldStreamer landStreamer;
    private readonly SpatialSession session;
    private readonly HeightfieldCollider shoal;
    private readonly HeightfieldColliderStreamer shoalStreamer;
    private readonly CoasterLook shipLook;
    private readonly Sky sky;
    private readonly Light lantern;
    private readonly Lookout lookout;
    private readonly FpsInput input = new(FpsInputConfig.Standard);
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();

    private DynamicsWorld? world;
    private ChannelBuoys? buoys;
    private Coaster[] ships = [];
    private DynamicsBody[] floating = [];
    /// <summary>What floats, and after it what is loose aboard each ship.</summary>
    private DynamicsBody[] read = [];
    private readonly HashSet<ulong> shown = [];
    private LookState look;
    private View view = View.Helm;
    private float viewSeconds;
    private float throttle;
    private float day, storm, dayTo, stormTo;
    private OceanPreset sea = OceanPreset.OpenSwell;
    private OceanWater water = OceanWater.Temperate;
    private Route? route;
    private int leg;
    private float routeSeconds;
    private float waterAhead;
    private OceanSample underEye;
    private readonly double[] stepMilliseconds = new double[512];
    private long steps;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        sky = new(engine);
        RenderResource planks = engine.Graphics.OpenResource(new("planks.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle;
        shipLook = new(engine.Graphics, planks);
        lantern = engine.Graphics.CreateLight(Lantern(Vector3.Zero, false));

        ocean = engine.Ocean.Create(new OceanCreateRequest(Seed, Coastline.OpenDepth, engine.Ocean.PresetConditions(sea)));
        (float[] bed, float[] shelter) = Coastline.Grid();
        engine.Ocean.SetCoast(new OceanCoastRequest(ocean, Coastline.Corner, Coastline.Spacing, Coastline.Samples, Coastline.Samples, bed, shelter));
        engine.Ocean.Show(ocean, engine.Ocean.PresetLook(water));

        lookout = new(place => engine.Ocean.Sample(ocean, place).Surface);
        camera = engine.CameraView.CreateCamera(lookout.Watch(View.Shore, null, 0, 0, 0, 0));
        engine.CameraView.SetActiveCamera(camera);
        RenderResource grain = engine.Graphics.OpenResource(new("ground.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle;
        Color white = new(1, 1, 1, 1);
        Material ground = engine.Graphics.CreateMaterial(new MaterialRequest(white, grain, 0.92f, white, Vector3.Zero, 0, false) with
        {
            TextureScale = new(GroundTileMetres),
        });
        land = engine.Heightfield.Create(new HeightfieldCreateRequest(TileCells, Rings, new HeightfieldMaterial[] { new(0, ground) }, RenderLayer.Scene,
            Vector3.Zero, 1, new HeightfieldFocus(new(camera), 0, 0)));
        landStreamer = new(engine.Heightfield, land, new Coastline(painted: true), CommitsPerUpdate);
        session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        shoal = engine.Spatial.CreateHeightfieldCollider(new(session, TileCells, 2, GroundReach, default));
        shoalStreamer = new(engine.Spatial, shoal, new Coastline(painted: false));

        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        Muster(1);
        Publish(0);
    }

    private Coaster? Mine => ships.Length > 0 ? ships[0] : null;

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        look = input.IntegrateLook(look, frame).After;
        Choose(frame);
        float step = (float)update.Facts.FixedDeltaSeconds, passed = step * update.Facts.AdmittedStepCount;
        for (uint index = 0; index < update.Facts.AdmittedStepCount; index++) Step(step, frame);
        landStreamer.Update();
        FocusShoal();
        shoalStreamer.Update();
        Publish(passed);
        return ProductUpdateResult.None;
    }

    public void Start() { }
    public void Pause() => input.Physical.Clear();
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        landStreamer.Dispose();
        shoalStreamer.Dispose();
        Disband();
        shoal.Dispose();
        session.Dispose();
        land.Dispose();
        ocean.Dispose();
    }

    /// <summary>What a key press changes at once, whether or not the world steps.</summary>
    private void Choose(FpsInputFrame frame)
    {
        PhysicalInputState keys = input.Physical;
        for (int index = 0; index < ViewKeys.Length; index++)
            if (keys.Pressed(ViewKeys[index])) See(Views[index]);
        if (keys.Pressed(KeyboardControl.KeyC) || keys.Pressed(ControllerButton.Button3)) See(Views[(Array.IndexOf(Views, view) + 1) % Views.Length]);
        if (keys.Pressed(KeyboardControl.KeyP)) Play("passage");
        if (keys.Pressed(KeyboardControl.KeyO)) Play("ship");
        if (keys.Pressed(KeyboardControl.KeyR)) Berth();
        if (keys.Pressed(KeyboardControl.KeyF)) Weather(sea switch { OceanPreset.ShelteredBay => OceanPreset.OpenSwell, OceanPreset.OpenSwell => OceanPreset.RoughSea, _ => OceanPreset.ShelteredBay });
        if (keys.Pressed(KeyboardControl.KeyT)) dayTo = dayTo < 0.5f ? 1 : 0;
        if (route is not null && frame.Movement.Length() > HandsOn) route = null;
    }

    private void Step(float seconds, FpsInputFrame frame)
    {
        viewSeconds += seconds;
        Leg? sailed = Follow(seconds);
        day = Toward(day, dayTo, DaySpeed * seconds);
        storm = Toward(storm, stormTo, StormSpeed * seconds);
        if (world is null) return;
        if (sailed is not null)
        {
            Vector2 way = sailed.Toward - Flat(Mine!.Pose.Translation);
            foreach (Coaster ship in ships) ship.Steer(MathF.Atan2(way.X, way.Y), sailed.Throttle, seconds);
        }
        else
        {
            // The telegraph stays where it is put; the rudder comes back.
            throttle = float.Clamp(throttle + frame.Movement.Y * seconds, -1, 1);
            foreach (Coaster ship in ships) ship.Handle(throttle, -frame.Movement.X, seconds);
        }
        long started = Stopwatch.GetTimestamp();
        // The shoal under the keels comes and goes as they sail.
        engine.Dynamics.BindWorldCollision(new(world, session));
        DynamicsAction[] drives = new DynamicsAction[ships.Length];
        for (int i = 0; i < ships.Length; i++) drives[i] = ships[i].Drive();
        DynamicsStepAndReadResult stepped = engine.Dynamics.StepAndRead(new(world, seconds, 1, drives, read));
        waterAhead = stepped.WaterAhead;
        ReadOnlySpan<DynamicsBodyFact> bodies = stepped.Bodies.Span;
        ReadOnlySpan<DynamicsBodyFact> cargo = bodies[floating.Length..];
        for (int i = 0; i < ships.Length; i++) ships[i].Follow(bodies[i].Readout, cargo.Slice(i * Barrels.Count, Barrels.Count), seconds);
        stepMilliseconds[steps++ % stepMilliseconds.Length] = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        buoys?.Follow();
    }

    /// <summary>Carries the route on by a step, and says what it wants of the ship.</summary>
    private Leg? Follow(float seconds)
    {
        if (route is null) return null;
        routeSeconds += seconds;
        if (route.At(routeSeconds) is not { } now)
        {
            throttle = route.Legs[^1].Throttle;
            route = null;
            return null;
        }
        if (now.Index != leg)
        {
            leg = now.Index;
            See(now.Leg.View);
            if (now.Leg.Sea is { } next) Sea(next, now.Leg.SeaSeconds);
        }
        (day, dayTo, storm, stormTo) = (now.Day, now.Day, now.Storm, now.Storm);
        return now.Leg;
    }

    private void Publish(float passed)
    {
        CameraDescriptor from = lookout.Watch(view, Mine, look.YawRadians, look.PitchRadians, viewSeconds, passed);
        engine.CameraView.UpdateCamera(new(camera, from));
        underEye = engine.Ocean.Sample(ocean, lookout.Eye);
        sky.Show(day, storm, engine.Ocean.PresetConditions(sea).Wind, lookout.Eye);
        List<AppearanceFact> facts = [];
        foreach (Coaster ship in ships) facts.AddRange(ship.Facts(shipLook));
        if (buoys is not null) facts.AddRange(buoys.Facts());
        ulong[] gone = shown.Except(facts.Select(fact => fact.ObjectId)).ToArray();
        engine.Graphics.PublishChanges(new(facts.ToArray(), gone, ReadOnlyMemory<MeshJointAttachment>.Empty));
        shown.Clear();
        shown.UnionWith(facts.Select(fact => fact.ObjectId));
        engine.Graphics.UpdateLight(new(lantern, Lantern(Mine?.LanternFlame ?? Vector3.Zero, Mine is not null)));
        PublishHud();
    }

    private static LightRequest Lantern(Vector3 at, bool lit) => new(LanternLightId, false, 0, new LightDescriptor(LightKind.Point, LanternColor,
        LanternIntensity, lit, at, -Vector3.UnitY, true, LanternRange, 2, 0, 0, LightShadowIntent.Requested));

    private void PublishHud()
    {
        hudValue.Clear();
        uint root = hudValue.Object(
            ("route", hudValue.String(route?.Name ?? "")),
            ("leg", hudValue.String(route is null ? "" : route.Legs[Math.Max(leg, 0)].Name)),
            ("view", hudValue.String(view.ToString())),
            ("sea", hudValue.String(sea.ToString())),
            ("waves", hudValue.Number(engine.Ocean.Read(ocean).SignificantHeight)),
            ("knots", hudValue.Number((Mine?.Speed ?? 0) * KnotsPerMetre)),
            ("throttle", hudValue.Number(Mine?.Throttle ?? 0)),
            ("rudder", hudValue.Number(Mine?.Rudder ?? 0)),
            ("roll", hudValue.Number(float.RadiansToDegrees(Mine?.Roll ?? 0))),
            ("under", hudValue.Boolean(underEye.Submerged)));
        hudPublisher.Publish(hudValue, root);
    }

    /// <summary>Puts out so many ships, the first at the quay and the rest outside; none is a coast with no physics at all.</summary>
    private void Muster(int count)
    {
        Disband();
        route = null;
        steps = 0;
        waterAhead = 0;
        if (count == 0) return;
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -Gravity, 0)));
        buoys = new(engine, world);
        ships = Enumerable.Range(0, count).Select(index => new Coaster(engine, world, FirstShipId + (ulong)index * Coaster.Ids, shipLook, BerthOf(index, Quay))).ToArray();
        floating = [.. ships.Select(ship => ship.Body), .. buoys.Bodies];
        read = [.. floating, .. ships.SelectMany(ship => ship.Cargo)];
        engine.Dynamics.SetWater(new DynamicsWaterRequest(world, ocean, floating) with { Oceans = new[] { ChannelBuoys.Water(ocean) } });
        throttle = 0;
    }

    /// <summary>The first ship has the berth; the others lie line abreast in the open sea.</summary>
    private static Berth BerthOf(int index, Berth first)
    {
        if (index == 0) return first;
        int out_ = (index + 1) / 2 * (index % 2 == 0 ? -1 : 1);
        return new(new(first.Place.X + Formation.X * out_, MathF.Min(first.Place.Y, -400) - 12 * MathF.Abs(out_)), first.Course);
    }

    private void Disband()
    {
        foreach (Coaster ship in ships) ship.Dispose();
        ships = [];
        floating = read = [];
        buoys?.Dispose();
        buoys = null;
        world?.Dispose();
        world = null;
    }

    /// <summary>What a keel could touch: the ground under each ship.</summary>
    private void FocusShoal() => engine.Spatial.SetHeightfieldColliderFocuses(new(shoal,
        ships.Select(ship => new HeightfieldColliderFocus(ship.Pose.Translation.X, ship.Pose.Translation.Z)).ToArray()));

    private void See(View next)
    {
        view = next;
        viewSeconds = 0;
        look = default;
        lookout.Cut();
    }

    private void Sea(OceanPreset next, float seconds)
    {
        sea = next;
        engine.Ocean.SetConditions(ocean, engine.Ocean.PresetConditions(next), seconds);
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("voyage.inspect", Description = "Read-only: the ship, the sea at the camera, the ocean's costs and the last 512 Dynamics steps' milliseconds.")]
    public string Inspect()
    {
        OceanReadout now = engine.Ocean.Read(ocean);
        double[] taken = stepMilliseconds.Take((int)Math.Min(steps, stepMilliseconds.Length)).Order().ToArray();
        double At(double share) => taken.Length == 0 ? 0 : taken[(int)(share * (taken.Length - 1))];
        Coaster? ship = Mine;
        return JsonSerializer.Serialize(new
        {
            route = route?.Name,
            routeSeconds,
            view = view.ToString(),
            ships = ships.Length,
            bodies = floating.Length,
            ship = ship is null ? null : new
            {
                x = ship.Pose.Translation.X, y = ship.Pose.Translation.Y, z = ship.Pose.Translation.Z,
                knots = ship.Speed * KnotsPerMetre, course = float.RadiansToDegrees(ship.Course),
                roll = float.RadiansToDegrees(ship.Roll), pitch = float.RadiansToDegrees(ship.Pitch), ship.Submerged,
                barrels = ship.CargoAboard.Select(at => new { x = MathF.Round(at.X, 2), y = MathF.Round(at.Y, 2), z = MathF.Round(at.Z, 2) }),
            },
            waterAhead,
            eye = new { underEye.Surface, underEye.Submerged, underEye.Dry, underEye.Depth, height = lookout.Eye.Y },
            sea = new { name = sea.ToString(), now.SignificantHeight, now.Change, now.Keyframes, now.KeyframeMicroseconds, now.WaitedKeyframes, now.WaitedMicroseconds, now.ResidentBytes },
            dynamicsStep = new { median = At(0.5), p99 = At(0.99), most = At(1) },
        });
    }

    [DebugCommand("voyage.play", Description = "Sails a route by itself: passage (the cove, a noon swell, a storm at sunset) or ship (round it, aboard, in the hold, through the waterline, under it).")]
    public string Play(string name)
    {
        Route? next = name switch { "passage" => Route.Passage, "ship" => Route.Ship, _ => null };
        if (next is null) return "the routes are passage and ship";
        if (ships.Length == 0) Muster(1);
        for (int i = 0; i < ships.Length; i++) ships[i].PutAt(BerthOf(i, next.Start), next.StartSpeed);
        (day, dayTo, storm, stormTo) = (next.Day, next.Day, next.Storm, next.Storm);
        Sea(next.Sea, 0);
        (route, routeSeconds, leg) = (next, 0, -1);
        return $"{next.Name}, {next.Seconds} seconds";
    }

    [DebugCommand("voyage.view", Description = "Watches from Helm, Chase, Bow, Deck, Hold, Circle, Waterline, Under or Shore.")]
    public string Look(View from)
    {
        See(from);
        return from.ToString();
    }

    [DebugCommand("voyage.weather", Description = "Brings up a sea and its sky over half a minute: ShelteredBay, OpenSwell or RoughSea.")]
    public string Weather(OceanPreset next)
    {
        Sea(next, SeaChangeSeconds);
        stormTo = next switch { OceanPreset.RoughSea => 0.85f, OceanPreset.OpenSwell => 0.15f, _ => 0 };
        return next.ToString();
    }

    [DebugCommand("voyage.day", Description = "Moves the sun from noon (0) toward sunset (1).")]
    public string Day(float share)
    {
        dayTo = float.Clamp(share, 0, 1);
        return $"{dayTo}";
    }

    [DebugCommand("voyage.helm", Description = "Sets the telegraph from -1 (astern) to 1 (ahead).")]
    public string Helm(float ahead)
    {
        route = null;
        throttle = float.Clamp(ahead, -1, 1);
        return $"{throttle}";
    }

    [DebugCommand("voyage.ships", Description = "Puts out 0 to 16 coasters. With 0 the coast uses the ocean without a Dynamics world.")]
    public string Ships(int count)
    {
        Muster(Math.Clamp(count, 0, MostShips));
        return $"{ships.Length} ships, {floating.Length} floating bodies";
    }

    [DebugCommand("voyage.berth", Description = "Puts the ship back at its berth in the cove.")]
    public string Berth()
    {
        route = null;
        throttle = 0;
        for (int i = 0; i < ships.Length; i++) ships[i].PutAt(BerthOf(i, Quay));
        See(View.Helm);
        return "in the cove";
    }

    [DebugCommand("voyage.sea", Description = "Draws the sea (true) or hides it (false); ships float on either way.")]
    public string Show(bool drawn)
    {
        if (drawn) engine.Ocean.Show(ocean, engine.Ocean.PresetLook(water));
        else engine.Ocean.Hide(ocean);
        return drawn ? "shown" : "hidden";
    }

    private static Vector2 Flat(Vector3 place) => new(place.X, place.Z);
    private static float Toward(float from, float to, float most) => from + float.Clamp(to - from, -most, most);
}
