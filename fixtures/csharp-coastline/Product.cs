using System.Diagnostics;
using System.Numerics;
using System.Text.Json;
using CsharpVoyage;
using Rusty.Engine;
using Rusty.Engine.Application;
using Rusty.Engine.Debugging;
using Rusty.Engine.Heightfields;
using Rusty.Engine.Input;

namespace CsharpCoastline;

/// <summary>What can be switched off to see and to time the rest without it.</summary>
public enum Feature { Sea, Ground, Trees, Ship, Tower, Flags, Rain, Clouds, Mist, Shadows, Reflections, Occlusion, Rays, Mirrors, Bounces }

/// <summary>
/// A coast to come home to: a ship runs into a cove before a storm, and whoever is aboard goes ashore, up
/// the beach and through the woods to a bluff over it all. One sea, one land, one wind and one Dynamics
/// world carry the ship, the trees, the flags and whatever is felled into the water.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string Stream = "coastline", Contract = "coastline.hud.v1";
    private const ulong Seed = 12253, ShipId = 10, LanternLightId = 5, ShipFlagId = 71, TowerFlagId = 72, CableId = 100;
    private const int CableLinks = 24;
    private const float Gravity = 9.81f;
    // The land: metre cells about the camera, then coarser ones out to the ranges.
    private const uint TileCells = 32;
    private static readonly HeightfieldRing[] Rings = [new(1, 80), new(4, 480), new(16, 2_000), new(64, 8_000)];
    private const double WalkedReach = 40, ShoalReach = 56;
    private const int CommitsPerUpdate = 8;
    private static readonly Vector3 LanternColor = new(1, 0.62f, 0.28f);
    /// <summary>How long a cut tree stands before it goes, in seconds.</summary>
    private const float CutStands = 0.6f;
    private const float LanternIntensity = 14, LanternRange = 11, CableRadius = 0.05f, FlagOverLamp = 3.2f;
    private const float FellReach = 4.5f, WheelReach = 0.8f;
    /// <summary>The ship and the raft come first of what floats.</summary>
    private const int Afloat = 2;
    /// <summary>How far the stick must be over before the hands have things again.</summary>
    private const float HandsOn = 0.2f;

    private readonly IEngineContext engine;
    private readonly Camera camera;
    private readonly Heightfield land;
    private readonly HeightfieldStreamer landStreamer;
    private readonly SpatialSession session;
    private readonly HeightfieldCollider shoal;
    private readonly HeightfieldColliderStreamer shoalStreamer;
    private readonly CoasterLook shipLook;
    private readonly Appearance cable;
    private readonly Material dye;
    private readonly Woodland woods;
    private readonly Undergrowth undergrowth;
    private readonly Light lantern;
    private readonly FpsInput input = new(FpsInputConfig.Standard);
    private readonly UiStream hud;
    private readonly UiProjectionPublisher hudPublisher;
    private readonly UiValueBuilder hudValue = new();
    private readonly HashSet<ulong> shown = [];
    private readonly HashSet<Feature> off = [];
    private readonly Journey journey;

    private DynamicsWorld world = null!;
    private Banner[] flags = [];
    private DynamicsBody[] floating = [];
    /// <summary>What floats, and after it what is loose in the hold.</summary>
    private DynamicsBody[] read = [];
    /// <summary>A tree cut through, the way it was pushed, and the seconds it still stands.</summary>
    private (Appearance Look, Bole Bole, VegetationCopy Tree, Vector2 Toward, float Stands)? cut;
    private Vector2? walksTo;
    private Place? goesTo;
    private LookState look;
    private bool wheel = true;
    private float throttle;
    private double time;
    private Sight? fixedSight;
    private OceanSample underEye;
    private readonly Raft.RaftLook raftLook;
    private Ladder[] ladders = [];
    private readonly double[] stepMilliseconds = new double[512], footMilliseconds = new double[512];
    private long steps;
    private uint shipContacts;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        RendererSettingsRequest staged = engine.RendererSettings.Read().Requested;
        if (staged.AmbientOcclusion == AmbientOcclusionMode.Disabled) off.Add(Feature.Occlusion);
        if (!staged.RayTracedDirectLight) off.Add(Feature.Rays);
        if (!staged.RayTracedReflections) off.Add(Feature.Mirrors);
        if (staged.GlobalIllumination == GlobalIllumination.Off) off.Add(Feature.Bounces);
        engine.RendererSettings.Set(staged with
        {
            Antialiasing = Smoothing(staged.GlobalIllumination != GlobalIllumination.Off), VolumetricFog = VolumetricFogQuality.Low, VolumetricClouds = VolumetricCloudsQuality.Low, ScreenReflections = ScreenReflectionsQuality.Low,
        });
        Weather = new(engine, Journey.StartDay, Journey.StartStorm, Journey.StormWind);
        shipLook = new(engine.Graphics, engine.Graphics.OpenResource(new("planks.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);
        raftLook = new(engine.Graphics, engine.Graphics.OpenResource(new("planks.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);
        dye = Banner.Dye(engine.Graphics);
        lantern = engine.Graphics.CreateLight(Lantern(Vector3.Zero, false));

        Ocean = engine.Ocean.Create(new OceanCreateRequest(Seed, Land.OpenDepth, Weather.Sea));
        engine.Ocean.SetCoast(SeaBed.Of(Ocean));
        engine.Ocean.Show(Ocean, engine.Ocean.PresetLook(OceanWater.Temperate));

        session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        shoal = engine.Spatial.CreateHeightfieldCollider(new(session, TileCells, 1, WalkedReach, default));
        shoalStreamer = new(engine.Spatial, shoal, new Ground(painted: false));
        Watcher = new(engine, session, at => engine.Spatial.ReadHeightfieldCollider(new(shoal, at.X, at.Z, TileCells / 2)).Ready, PoseOf);
        camera = engine.CameraView.CreateCamera(new(default, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, 60, 0, 0.1, 20_000), CameraViewports.Full));
        engine.CameraView.SetActiveCamera(camera);
        land = engine.Heightfield.Create(new HeightfieldCreateRequest(TileCells, Rings, new HeightfieldMaterial[] { new(0, Ground.Paint(engine)) }, RenderLayer.Scene,
            Vector3.Zero, 1, HeightfieldFocus.Following(camera)));
        landStreamer = new(engine.Heightfield, land, new Ground(painted: true), CommitsPerUpdate);
        woods = new(engine, session, camera);
        undergrowth = new(engine, camera);
        Tower = new(engine);
        Shapes link = new();
        link.Post(0, Vector3.Zero, 1, CableRadius, CableRadius, 8);
        cable = engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(link.Mesh(
            engine.Graphics.CreateMaterial(new(Color.FromSrgb(0.16f, 0.15f, 0.14f), default, 0.6f, new(1, 1, 1, 1), Vector3.Zero, 0, false)))));

        hud = engine.Ui.OpenStream(new UiStreamRequest(Stream, Contract));
        hudPublisher = new(engine.Ui, hud);
        journey = new(this);
        PutToSea();
        Publish(0);
    }

    internal Ocean Ocean { get; }
    internal Weather Weather { get; }
    internal Watcher Watcher { get; }
    internal Tower Tower { get; }
    internal Coaster Ship { get; private set; } = null!;
    internal Helm Helm { get; private set; } = null!;
    internal Timber Timber { get; private set; } = null!;
    internal Raft Raft { get; private set; } = null!;
    internal Gangway Gangway { get; private set; } = null!;

    /// <summary>Where the bodies are that someone can ride.</summary>
    private Transform? PoseOf(DynamicsBodyReference body) => body == default ? null : body == Ship.Body ? Ship.Pose : body == Raft.Body ? Raft.Pose : null;

    /// <summary>Whether what was felled last touches something that floats, and lies against the ship.</summary>
    internal bool LogMeetsHull => Timber.Last is { FirstContact: { Present: true, Environment: false } } && Timber.LastLies(9).Any(place =>
    {
        const float by = 0.7f;
        Vector3 at = Vector3.Abs(Ship.Within(place));
        return at.X < CoasterLook.Beam / 2 + by && at.Z < CoasterLook.Length / 2 + by;
    });

    public ProductUpdateResult Update(ProductUpdate update)
    {
        FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
        LookState before = look;
        look = input.IntegrateLook(look, frame).After;
        Watcher.Turn(look.YawRadians - before.YawRadians, look.PitchRadians - before.PitchRadians);
        Choose(frame);
        float step = (float)update.Facts.FixedDeltaSeconds, passed = step * update.Facts.AdmittedStepCount;
        for (uint index = 0; index < update.Facts.AdmittedStepCount; index++) Step(step, frame);
        landStreamer.Update();
        woods.Update();
        undergrowth.Update();
        Stand();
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
        ComeIn();
        undergrowth.Dispose();
        woods.Dispose();
        shoal.Dispose();
        session.Dispose();
        land.Dispose();
        Ocean.Dispose();
    }

    /// <summary>What a key press changes at once, whether or not the world steps.</summary>
    private void Choose(FpsInputFrame frame)
    {
        PhysicalInputState keys = input.Physical;
        if (keys.Pressed(KeyboardControl.KeyJ)) Play();
        if (keys.Pressed(KeyboardControl.KeyR)) Restart(true);
        if (journey.Runs && frame.Movement.Length() > HandsOn) journey.End();
        if (journey.Runs) return;
        if (keys.Pressed(KeyboardControl.KeyE)) Grip();
        if (keys.Pressed(KeyboardControl.KeyG))
        {
            if (Helm.Anchored) Helm.Weigh();
            else Helm.LetGo();
        }
        if (keys.Pressed(KeyboardControl.KeyF) && !wheel && !Watcher.On(Ship.Body)) Fell();
        if (keys.Pressed(KeyboardControl.KeyT)) Weather.Head(Weather.Day < 0.5f ? 1 : 0, Weather.Storm > 0.5f ? 0.12f : 1, Weather.Storm > 0.5f ? Journey.LandWind : Journey.StormWind);
    }

    /// <summary>What hands do by themselves: hold a ladder or let it go, take the wheel or leave it.</summary>
    private void Grip()
    {
        if (Watcher.Climbs) Watcher.LetGo();
        else if (wheel) wheel = false;
        else if (Watcher.On(Ship.Body) && Vector3.Distance(Watcher.Feet, Gangway.Of(Place.Helm)) < WheelReach) wheel = true;
        else Watcher.TakeHold(ladders);
    }

    private void Step(float seconds, FpsInputFrame frame)
    {
        time += seconds;
        LetFall(seconds);
        Weather.Step(seconds, Ocean);
        if (journey.Runs) journey.Step(seconds);
        else Hands(seconds, frame);
        if (journey.Runs || !wheel) Helm.Steer(seconds);
        long started = Stopwatch.GetTimestamp();
        // The ground and the trunks near them come and go as they move.
        engine.Dynamics.BindWorldCollision(new(world, session));
        Vector2 wind = Weather.Wind;
        foreach (Banner flag in flags) flag.Blow(wind);
        DynamicsAction[] drives = [Ship.Drive(), Helm.Blow(wind), Helm.Hold(), .. Timber.Blow(wind)];
        DynamicsStepAndReadResult stepped = engine.Dynamics.StepAndRead(new(world, seconds, 1, drives, read, Watcher.Gives));
        ReadOnlySpan<DynamicsBodyFact> bodies = stepped.Bodies.Span;
        Ship.Follow(bodies[0].Readout, bodies[floating.Length..], seconds);
        Raft.Follow(bodies[1].Readout);
        shipContacts = bodies[0].Readout.ContactCount;
        bool parted = Timber.Follow(bodies[Afloat..floating.Length]);
        long walked = Stopwatch.GetTimestamp();
        Watcher.Step(world, Ocean, stepped.WaterAhead, seconds);
        footMilliseconds[steps % footMilliseconds.Length] = Stopwatch.GetElapsedTime(walked).TotalMilliseconds;
        stepMilliseconds[steps++ % stepMilliseconds.Length] = Stopwatch.GetElapsedTime(started, walked).TotalMilliseconds;
        if (parted) Float();
    }

    private void Hands(float seconds, FpsInputFrame frame)
    {
        PhysicalInputState keys = input.Physical;
        if (wheel)
        {
            // The telegraph stays where it is put; the rudder comes back.
            throttle = float.Clamp(throttle + frame.Movement.Y * seconds, -1, 1);
            Ship.Handle(throttle, -frame.Movement.X, seconds);
            return;
        }
        if (frame.Movement.Length() > HandsOn) (walksTo, goesTo) = (null, null);
        if (walksTo is { } place)
        {
            if (Watcher.WalkTo(place, 1)) walksTo = null;
        }
        else if (goesTo is { } aboard)
        {
            if (Gangway.GoTo(aboard)) goesTo = null;
        }
        else
        {
            float rise = (keys.Held(KeyboardControl.Space) ? 1 : 0) - (keys.Held(KeyboardControl.KeyC) ? 1 : 0);
            Watcher.Go(frame.Movement, Watcher.Climbs ? frame.Movement.Y : rise, keys.Pressed(KeyboardControl.Space));
        }
    }

    private void Publish(float passed)
    {
        CameraDescriptor from = Watcher.See(Ship, passed);
        if (fixedSight is { } sight) from = sight.Camera();
        engine.CameraView.UpdateCamera(new(camera, from));
        Vector3 eye = from.Pose.Position;
        underEye = engine.Ocean.Sample(Ocean, eye);
        Weather.Show(eye);
        Tower.Show(time);
        List<AppearanceFact> facts = [];
        if (!off.Contains(Feature.Ship)) facts.AddRange(Ship.Facts(shipLook));
        if (!off.Contains(Feature.Tower)) facts.Add(Tower.Fact());
        facts.AddRange(flags.Select(flag => flag.Fact()));
        facts.AddRange(Timber.Facts());
        facts.AddRange(Raft.Facts());
        if (cut is { } standing) facts.Add(Timber.Stands(standing.Look, standing.Tree));
        if (Helm.Anchored && !off.Contains(Feature.Ship)) facts.AddRange(Cable());
        ulong[] gone = shown.Except(facts.Select(fact => fact.ObjectId)).ToArray();
        engine.Graphics.PublishChanges(new(facts.ToArray(), gone, ReadOnlyMemory<MeshJointAttachment>.Empty));
        shown.Clear();
        shown.UnionWith(facts.Select(fact => fact.ObjectId));
        engine.Graphics.UpdateLight(new(lantern, Lantern(Ship.LanternFlame, !off.Contains(Feature.Ship))));
        PublishHud();
    }

    private IEnumerable<AppearanceFact> Cable()
    {
        Vector3[] points = Helm.Lies(CableLinks).ToArray();
        for (int link = 0; link < CableLinks; link++)
        {
            Vector3 along = points[link + 1] - points[link], way = Vector3.Normalize(along);
            Quaternion turn = Quaternion.Normalize(new Quaternion(Vector3.Cross(Vector3.UnitY, way), 1 + way.Y));
            yield return new(CableId + (ulong)link, false, 0, new(points[link], turn, new(1, along.Length(), 1)), cable, true, RenderLayer.Scene, ShadowCasting.Cast);
        }
    }

    private static LightRequest Lantern(Vector3 at, bool lit) => new(LanternLightId, false, 0, new LightDescriptor(LightKind.Point, LanternColor,
        LanternIntensity, lit, at, -Vector3.UnitY, true, LanternRange, 2, 0, 0, LightShadowIntent.Requested));

    private void PublishHud()
    {
        string does = wheel ? "steers" : Watcher.Climbs ? "climbs" : Watcher.Moves == CharacterMovementMode.Swimming ? "swims" : Watcher.On(Ship.Body) ? "aboard" : "walks";
        hudValue.Clear();
        uint root = hudValue.Object(
            ("leg", hudValue.String(journey.Leg)),
            ("does", hudValue.String(does)),
            ("knots", hudValue.Number(Ship.Speed * 1.943844f)),
            ("throttle", hudValue.Number(Ship.Throttle)),
            ("anchored", hudValue.Boolean(Helm.Anchored)),
            ("wind", hudValue.Number(Weather.Wind.Length())),
            ("waves", hudValue.Number(engine.Ocean.Read(Ocean).SignificantHeight)));
        hudPublisher.Publish(hudValue, root);
    }

    /// <summary>A world with the ship in it, at the start of the trip.</summary>
    private void PutToSea()
    {
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -Gravity, 0)));
        Ship = new(engine, world, ShipId, shipLook, Journey.Start);
        Ship.PutAt(Journey.Start, Journey.StartSpeed);
        Helm = new(Ship);
        Timber = new(engine, world, woods.Snag);
        Raft = new(engine, world, raftLook);
        ladders = [new(Ship.Body, CoasterLook.HoldWay), new(Ship.Body, CoasterLook.SideWay), .. Raft.Sides];
        Gangway = new(Watcher, Ship);
        Watcher.PutAt(Gangway.Of(Place.Helm), Ship.Course, Ship.Velocity, Ship.Body);
        Fly(!off.Contains(Feature.Flags));
        (throttle, wheel) = (1, true);
        Float();
    }

    /// <summary>A flag at the masthead and one over the tower, or their cloth taken out of the world.</summary>
    private void Fly(bool on)
    {
        foreach (Banner flag in flags) flag.Dispose();
        flags = on ? [Banner.Aloft(engine, world, ShipFlagId, dye, Ship), Banner.Ashore(engine, world, TowerFlagId, dye, Tower.LampAt + Vector3.UnitY * FlagOverLamp)] : [];
    }

    private void Float()
    {
        floating = [Ship.Body, Raft.Body, .. Timber.Bodies];
        read = [.. floating, .. Ship.Cargo];
        engine.Dynamics.SetWater(new DynamicsWaterRequest(world, Ocean, floating) with
        {
            Oceans = new[] { new DynamicsOceanEntry(Ocean) { LinearDrag = Timber.WaterDrag, AngularDrag = Timber.WaterSpinDrag } },
        });
    }

    private void ComeIn()
    {
        Fly(false);
        Raft.Dispose();
        Timber.Dispose();
        Ship.Dispose();
        world.Dispose();
    }

    /// <summary>The ground there is to stand on, to roll down and to run aground on.</summary>
    private void Stand()
    {
        List<HeightfieldColliderFocus> focuses = [new(Watcher.Eye.X, Watcher.Eye.Z), new(Ship.Pose.Translation.X, Ship.Pose.Translation.Z), new(Land.Snags[0].X, Land.Snags[0].Z)];
        if (Timber.Last is { } log) focuses.Add(new(log.Transform.Translation.X, log.Transform.Translation.Z));
        engine.Spatial.SetHeightfieldColliderFocuses(new(shoal, focuses.ToArray()));
    }

    /// <summary>Fells the tree nearest a place, the way it is pushed.</summary>
    internal bool Fell(Vector2 place, float radius, Vector2 toward)
    {
        if (woods.Fell(place, radius) is not { } felled) return false;
        cut = (felled.Look, felled.Bole, felled.Tree, toward, CutStands);
        return true;
    }

    /// <summary>
    /// A cut tree goes when its time is up. A worker takes its trunk out of the collision scene meanwhile: it
    /// is done long before, so a trip played again falls it at the same step, and a late one is waited for.
    /// </summary>
    private void LetFall(float seconds)
    {
        if (cut is not { } tree) return;
        cut = tree with { Stands = tree.Stands - seconds };
        if (tree.Stands > seconds || engine.Spatial.ReadCollisionResidency(new(session)).PendingBatches > 0) return;
        Timber.Add(tree.Look, tree.Bole, tree.Tree, tree.Toward);
        Float();
        cut = null;
    }

    private bool Fell()
    {
        Vector2 ahead = Vector2.Normalize(new(Watcher.Forward.X, Watcher.Forward.Z)), at = new(Watcher.Eye.X, Watcher.Eye.Z);
        return Fell(at + ahead * (FellReach / 2), FellReach / 2, ahead);
    }

    private void Restart(bool atWheel)
    {
        journey.End();
        (cut, walksTo, goesTo) = (null, null, null);
        ComeIn();
        woods.Restore();
        PutToSea();
        fixedSight = null;
        wheel = atWheel;
        Watcher.Peer = 1;
        Weather.Set(Journey.StartDay, Journey.StartStorm, Journey.StormWind);
        Weather.Tell(Ocean, 0);
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("coastline.journey", Description = "Makes the whole trip by itself, the same way each time, from the wheel to the bluff.")]
    public string Play()
    {
        Restart(false);
        journey.Begin();
        return Inspect();
    }

    [DebugCommand("coastline.restart", Description = "Back to the wheel, outside in the storm, with everything felled standing again.")]
    public string Again()
    {
        Restart(true);
        return Inspect();
    }

    [DebugCommand("coastline.inspect", Description = "Read-only: the trip, the ship, what was felled, the weather, the sea at the eye, and the milliseconds of the last 512 Dynamics steps and character steps.")]
    public string Inspect()
    {
        OceanReadout sea = engine.Ocean.Read(Ocean);
        VegetationReadout trees = woods.Read();
        HeightfieldReadout ground = engine.Heightfield.Read(land);
        object Took(double[] milliseconds)
        {
            double[] taken = milliseconds.Take((int)Math.Min(steps, milliseconds.Length)).Order().ToArray();
            double At(double share) => taken.Length == 0 ? 0 : taken[(int)(share * (taken.Length - 1))];
            return new { median = At(0.5), p99 = At(0.99), most = At(1) };
        }
        object Spot(Vector3 at) => new { x = MathF.Round(at.X, 2), y = MathF.Round(at.Y, 2), z = MathF.Round(at.Z, 2) };
        return JsonSerializer.Serialize(new
        {
            leg = journey.Leg, seconds = MathF.Round(journey.Seconds, 2), eye = Spot(Watcher.Eye), looks = Spot(Watcher.Forward), aboard = Watcher.On(Ship.Body), inShip = Spot(Ship.Within(Watcher.Feet)), moves = Watcher.Moves.ToString(), Watcher.Grounded, Watcher.Climbs,
            raft = new { at = Spot(Raft.Pose.Translation), leans = float.RadiansToDegrees(Raft.Leans), aboard = Watcher.On(Raft.Body) },
            ship = new { at = Spot(Ship.Pose.Translation), Ship.Speed, course = float.RadiansToDegrees(Ship.Course), roll = float.RadiansToDegrees(Ship.Roll), pitch = float.RadiansToDegrees(Ship.Pitch), Helm.Anchored, contacts = shipContacts, barrels = Ship.CargoAboard.Select(Spot) },
            log = Timber.Last is { } log ? new
            {
                at = Spot(log.Transform.Translation), speed = log.LinearVelocity.Length(), log.Water.SubmergedFraction, contacts = log.ContactCount, meetsHull = LogMeetsHull,
                lies = float.RadiansToDegrees(MathF.Acos(MathF.Abs(Vector3.Transform(Vector3.UnitY, log.Transform.Rotation).Y))),
            } : null,
            weather = new { Weather.Day, Weather.Storm, wind = new { x = Weather.Wind.X, z = Weather.Wind.Y } },
            water = new { underEye.Wet, underEye.Submerged, underEye.Surface, underEye.Bed },
            sea = new { sea.SignificantHeight, sea.Keyframes, sea.KeyframeMicroseconds, sea.WaitedKeyframes, sea.WaitedMicroseconds, sea.ResidentBytes },
            trees = new { trees.Tiles, trees.PendingTiles, trees.Instances }, flags = flags.Select(flag => flag.Stretch), ground = new { ground.Settled },
            step = Took(stepMilliseconds), feet = Took(footMilliseconds), off = off.Select(feature => feature.ToString()),
        }, Plain);
    }

    private static readonly JsonSerializerOptions Plain = new() { NumberHandling = System.Text.Json.Serialization.JsonNumberHandling.AllowNamedFloatingPointLiterals };

    [DebugCommand("coastline.feature", Description = "Switches a feature on (true) or off (false): Sea, Ground, Trees, Ship, Tower, Flags, Rain, Clouds, Mist, Shadows, Reflections, Occlusion, Rays, Mirrors or Bounces.")]
    public string Switch(Feature feature, bool on)
    {
        if (on) off.Remove(feature);
        else off.Add(feature);
        RendererSettingsRequest settings = engine.RendererSettings.Read().Requested;
        switch (feature)
        {
            case Feature.Sea when on: engine.Ocean.Show(Ocean, engine.Ocean.PresetLook(OceanWater.Temperate)); break;
            case Feature.Sea: engine.Ocean.Hide(Ocean); break;
            case Feature.Ground: engine.Heightfield.SetVisible(new(land, on)); break;
            case Feature.Trees:
                woods.Show(on);
                undergrowth.Show(on);
                break;
            case Feature.Tower: Tower.Lit = on; break;
            case Feature.Flags: Fly(on); break;
            case Feature.Rain: Weather.Rains = on; break;
            case Feature.Clouds: Weather.Clouds = on; break;
            case Feature.Mist:
                Weather.Mist = on;
                engine.RendererSettings.Set(settings with { VolumetricFog = on ? VolumetricFogQuality.Low : VolumetricFogQuality.Off });
                break;
            case Feature.Shadows: Weather.Shadows = on; break;
            case Feature.Reflections: engine.RendererSettings.Set(settings with { ScreenReflections = on ? ScreenReflectionsQuality.Low : ScreenReflectionsQuality.Off }); break;
            case Feature.Occlusion: engine.RendererSettings.Set(settings with { AmbientOcclusion = on ? AmbientOcclusionMode.ScreenSpace : AmbientOcclusionMode.Disabled }); break;
            case Feature.Rays: engine.RendererSettings.Set(settings with { RayTracedDirectLight = on }); break;
            case Feature.Mirrors: engine.RendererSettings.Set(settings with { RayTracedReflections = on }); break;
            case Feature.Bounces:
                engine.RendererSettings.Set(settings with { GlobalIllumination = on ? GlobalIllumination.RayTraced : GlobalIllumination.Off, Antialiasing = Smoothing(on) });
                break;
        }
        return $"off: {string.Join(", ", off)}";
    }

    /// <summary>Bounced light comes noisy from its rays, and only DLSS takes the noise out of it.</summary>
    private static Antialiasing Smoothing(bool bounces) => bounces ? Antialiasing.Dlss : Antialiasing.Temporal;

    [DebugCommand("coastline.look", Description = "Holds the camera at a point, looking at another; coastline.free lets it go.")]
    public string LookFrom(float x, float y, float z, float atX, float atY, float atZ)
    {
        fixedSight = new(new(x, y, z), new(atX, atY, atZ));
        return "held";
    }

    [DebugCommand("coastline.free", Description = "Gives the camera back to whoever is there.")]
    public string Free()
    {
        fixedSight = null;
        return "free";
    }

    [DebugCommand("coastline.weather", Description = "The weather at once: the hour from noon (0) to sunset (1), the storm from 0 to 1, and the wind along x and z in metres a second.")]
    public string Sky(float day, float storm, float windX, float windZ)
    {
        Weather.Set(day, storm, new(windX, windZ));
        Weather.Tell(Ocean, 0);
        return Inspect();
    }

    [DebugCommand("coastline.stand", Description = "Stands on the land, or in the water over it, at x and z, facing a bearing in degrees from inland toward +x.")]
    public string PutAshore(float x, float z, float faces)
    {
        journey.End();
        wheel = false;
        Watcher.PutAt(new(x, MathF.Max(Land.Height(x, z), 0) + 0.05f, z), float.DegreesToRadians(faces));
        return Inspect();
    }

    [DebugCommand("coastline.walk", Description = "Walks or swims by themself to x and z.")]
    public string Walk(float x, float z)
    {
        walksTo = new(x, z);
        return Inspect();
    }

    [DebugCommand("coastline.go", Description = "Goes by themself to a place aboard from another: Helm, DoorInside, DoorOutside, SideAft, SideMiddle, Rail, HatchCorner, HatchHead, Mast, Bow, HoldFoot, HoldMiddle or HoldAft.")]
    public string Go(Place place)
    {
        (wheel, goesTo) = (false, place);
        Gangway.Begin();
        return Inspect();
    }

    [DebugCommand("coastline.jump", Description = "Jumps, where they stand.")]
    public string Jump()
    {
        Watcher.Jump();
        return Inspect();
    }

    [DebugCommand("coastline.anchor", Description = "Puts the ship at her anchorage in the cove with the anchor down.")]
    public string Moor()
    {
        Vector2 way = Vector2.Normalize(Journey.LandWind);
        Vector2 bow = Journey.Anchorage + way * 9, at = bow + way * (CoasterLook.Length / 2);
        Helm.Weigh();
        Ship.PutAt(new(bow, MathF.Atan2(-way.X, -way.Y)));
        Ship.PutAt(new(Journey.Anchorage + way * (CoasterLook.Length / 2 - 0.4f), MathF.Atan2(-way.X, -way.Y)));
        Helm.LetGo();
        // Cloth would stay strung out behind a ship that has jumped.
        Fly(!off.Contains(Feature.Flags));
        return $"{at}";
    }

    [DebugCommand("coastline.fell", Description = "Fells the tree nearest a place within a radius, pushed toward a bearing in degrees.")]
    public string FellAt(float x, float z, float radius, float toward)
    {
        float bearing = float.DegreesToRadians(toward);
        return Fell(new(x, z), radius, new(MathF.Sin(bearing), MathF.Cos(bearing))) ? Inspect() : "no tree there";
    }

    /// <summary>A camera held still, for a picture or a timing.</summary>
    private readonly record struct Sight(Vector3 Eye, Vector3 Target)
    {
        internal CameraDescriptor Camera()
        {
            CameraQueries.TryLookAtPose(Eye, Target, 0, out CameraPose pose);
            return new(pose, CameraBasisMode.Derived, default, new(CameraProjectionKind.Perspective, 60, 0, 0.08, 26_000), CameraViewports.Full);
        }
    }
}
