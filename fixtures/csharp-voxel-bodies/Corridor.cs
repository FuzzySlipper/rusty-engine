using System.Numerics;
using System.Runtime.InteropServices;
using Rusty.Engine;

namespace CsharpVoxelBodies;

/// <summary>One bullet or pellet.</summary>
/// <param name="Bite">How far past the surface it digs before it bursts.</param>
/// <param name="Push">Newton seconds, along its way, for what it leaves loose.</param>
internal readonly record struct Round(Vector3 Origin, Vector3 Direction, float Radius, float Bite, float Power, float Push);

/// <summary>What one body takes in one step: every hole, and every push.</summary>
/// <param name="Flies">How what each hole was flies off.</param>
internal sealed record Blow(List<VoxelBodyBrush> Brushes, List<VoxelBodyImpulse> Impulses, List<VoxelDebrisHit> Flies)
{
    public static Blow New => new([], [], []);

    public void Cut(VoxelBodyBrush brush, VoxelDebrisHit flies)
    {
        Brushes.Add(brush);
        Flies.Add(flies);
    }
}

/// <summary>What the last step's hits did, over all the bodies they met.</summary>
internal readonly record struct Damage(
    uint Destroyed, uint Scorched, int Pieces, int Rubble, float EditMicroseconds, float PhysicsMicroseconds);

/// <summary>
/// The hall and everything in it that is made of cells or bumps into them: the bodies, their pieces, the
/// two ordinary props, and the Dynamics world they share. One is built for every round of play.
/// </summary>
internal sealed class Corridor : IDisposable
{
    public const string CrateName = "supply crate", DroneName = "courier drone";

    private const float Gravity = -9.81f, Reach = 60;
    private const float PropFriction = 0.5f;
    /// <summary>How far ahead of its middle the drone looks for a wall, in metres.</summary>
    private const float DroneClearance = 0.6f;
    /// <summary>What a charge breaks flies this many times as fast as what a round does.</summary>
    private static readonly VoxelDebrisHit Blasted = new(default, 1, 2.4f);
    /// <summary>The dust where a round strikes, in metres.</summary>
    private const float DustSize = 0.22f;
    private static readonly Color Dust = new(0.30f, 0.27f, 0.24f, 0.22f);

    private sealed class Actor(string name, VoxelBody body, DynamicsBody dynamics, bool carried)
    {
        public string Name { get; } = name;
        public VoxelBody Body { get; } = body;
        public DynamicsBody Dynamics { get; } = dynamics;
        public bool Carried { get; } = carried;
        /// <summary>It came off something, or lost its support.</summary>
        public bool Loose { get; set; }
    }

    private readonly IEngineContext engine;
    private readonly SceneFile scene;
    private readonly SceneLook look;
    private readonly List<Actor> actors = [];
    private readonly VoxelBodyResistance[] resistances;
    private readonly VoxelBodyScorch[] scorches;
    private readonly VoxelDebrisMatter[] debris;
    private readonly DynamicsBody crate, drone;
    private DrawingChoice drawing;
    private int droneAt, droneWay;
    private uint tick;

    public Corridor(IEngineContext engine, SceneFile scene, CellFiles cells, SceneLook look, DrawingChoice drawing)
    {
        this.engine = engine;
        this.scene = scene;
        this.look = look;
        this.drawing = drawing;
        resistances = [.. from entry in scene.Materials select new VoxelBodyResistance(entry.Slot, entry.Resistance)];
        scorches = [.. from entry in scene.Materials
                       where entry.Scorched != entry.Slot
                       select new VoxelBodyScorch(entry.Slot, 0, entry.Scorched, 0)];
        debris = [.. from entry in scene.Materials select Sounds.Matter(entry).Debris with { MaterialSlot = entry.Slot }];
        RubbleBelow = scene.RubbleBelow;
        World = engine.Dynamics.CreateWorld(new(new Vector3(0, Gravity, 0)));
        foreach (BodyFile file in scene.Bodies) Stand(file, cells[file]);
        crate = Prop(CrateName);
        drone = Prop(DroneName);
        engine.Dynamics.MoveBodyKinematic(new(drone, scene.DroneWay[0].Transform));
    }

    /// <summary>What goes flies off as the cubes it was, up to so many of a body in a step.</summary>
    public VoxelDebris Debris { get; set; } = new(1_500);

    /// <summary>A piece of fewer voxels than this flies off as they are instead of falling as a body.</summary>
    public uint RubbleBelow { get; set; }

    public DynamicsWorld World { get; }
    public DynamicsBodyReference Drone => drone;
    public Damage LastDamage { get; private set; }
    public uint Destroyed { get; private set; }
    public int BodyCount => actors.Count;
    public int LooseCount => actors.Count(actor => actor.Loose);

    /// <summary>How the bodies are drawn from now on.</summary>
    public DrawingChoice Drawing
    {
        get => drawing;
        set
        {
            drawing = value;
            foreach (Actor actor in actors) Show(actor);
        }
    }

    public Transform CrateTransform => engine.Dynamics.Read(new(crate)).Transform;
    public Transform DroneTransform => engine.Dynamics.Read(new(drone)).Transform;

    /// <summary>Sends the drone along its way, or back.</summary>
    public void SendDrone() => droneWay = droneAt == 0 ? 1 : -droneWay;

    /// <summary>
    /// Lands everything that hits in this step on the hall as it now stands, so no round flies through
    /// a hole that another of them makes: one batch for each body.
    /// </summary>
    public void Strike(IEnumerable<Round> rounds, IEnumerable<ChargeFile> charges, DynamicsBodyReference shooter)
    {
        Dictionary<VoxelBodyReference, Blow> blows = [];
        foreach (Round round in rounds)
        {
            DynamicsRayHit hit = engine.Dynamics.CastRay(
                new DynamicsRayCastRequest(World, round.Origin, round.Direction, Reach) with { Ignore = shooter });
            if (!hit.Hit) continue;
            Vector3 push = round.Direction * round.Push;
            if (hit.VoxelBody == default)
            {
                if (hit.Body == crate) engine.Dynamics.ApplyPointImpulse(new(crate, hit.Point, push));
                continue;
            }
            Blow blow = At(blows, hit.VoxelBody);
            blow.Cut(VoxelBodyBrush.Sphere(
                hit.Point + round.Direction * round.Bite, round.Radius, round.Power, scene.Scorch), new(default(Vector3)));
            if (round.Push > 0) blow.Impulses.Add(new(hit.Point, push));
            engine.Presentation.EmitParticles(ParticleEffects.Impact(hit.Point, hit.Normal, tick + (ulong)blow.Brushes.Count, DustSize, Dust));
        }
        foreach (ChargeFile charge in charges)
        {
            if (actors.Find(actor => actor.Name == charge.Body) is { } actor) Set(charge, actor, At(blows, actor.Body));
        }
        Damage damage = default;
        foreach ((VoxelBodyReference body, Blow blow) in blows) damage = Land(body, blow, damage);
        if (blows.Count > 0) LastDamage = damage;
        Destroyed += damage.Destroyed;
    }

    /// <summary>Cuts a body into blocks, a cell apart, in one edit: as many pieces at once as it will give.</summary>
    /// <param name="edge">Of a block, in cells.</param>
    public Damage? Crumble(string name, uint edge)
    {
        if (actors.Find(actor => actor.Name == name) is not { } actor) return null;
        VoxelBodyRegion occupied = engine.VoxelBodies.Read(actor.Body).State.Occupied;
        Vector3 low = new(occupied.Min.X, occupied.Min.Y, occupied.Min.Z), high = new(occupied.Max.X, occupied.Max.Y, occupied.Max.Z);
        float cell = (float)scene.CellSize;
        Blow blow = Blow.New;
        for (int axis = 0; axis < 3; axis++)
        {
            for (float at = low[axis] + edge; at < high[axis]; at += edge + 1)
            {
                Vector3 center = (low + high) / 2, half = (high - low) / 2;
                center[axis] = at + 0.5f;
                half[axis] = 0.5f;
                blow.Cut(VoxelBodyBrush.Box(center * cell, half * cell, Quaternion.Identity, float.MaxValue).InBody(), VoxelDebrisHit.Drops);
            }
        }
        LastDamage = Land(actor.Body, blow, default);
        Destroyed += LastDamage.Destroyed;
        return LastDamage;
    }

    /// <summary>Moves what is carried, then everything else falls for one step.</summary>
    public void Step(float seconds)
    {
        tick++;
        foreach (Actor actor in actors)
        {
            if (actor.Carried)
                engine.Dynamics.MoveBodyKinematic(new(actor.Dynamics, scene.PanelWay[tick % (uint)scene.PanelWay.Length].Transform));
        }
        FlyDrone();
        engine.Dynamics.Step(new(World, seconds, 1, default));
    }

    public string Describe() => string.Join('\n', actors.Select(actor =>
    {
        VoxelBodyReadout readout = engine.VoxelBodies.Read(actor.Body);
        Vector3 at = readout.Transform.Translation;
        return $"{actor.Name}: {readout.State.SolidCount} cells at {at.X:F2} {at.Y:F2} {at.Z:F2}"
            + (readout.State.Moving ? engine.Dynamics.Read(new(actor.Dynamics)).Sleeping ? ", asleep" : ", moving" : ", held");
    }));

    public void Dispose()
    {
        foreach (Actor actor in actors) actor.Body.Dispose();
        crate.Dispose();
        drone.Dispose();
        World.Dispose();
    }

    private void Stand(BodyFile file, uint[] cells)
    {
        VoxelBodyCell size = new(file.Size[0], file.Size[1], file.Size[2]);
        VoxelBody body = engine.VoxelBodies.Create(new VoxelBodyCreateRequest(size, scene.CellSize, Vector3.Zero, cells,
            file.Anchors.Select(anchor => anchor.Region).ToArray()) with { Transform = file.Pose.Transform });
        // The hall is large and never moves; the rest may fly.
        VoxelBodyProperties properties = new VoxelBodyProperties(scene.Density) with { ContinuousCollision = actors.Count > 0 };
        Actor actor = new(file.Name, body, engine.VoxelBodies.Bind(new(body, World, properties)), file.Carried);
        actors.Add(actor);
        Show(actor);
    }

    private DynamicsBody Prop(string name)
    {
        PropFile prop = scene.Props.Single(prop => prop.Name == name);
        Vector3 half = prop.HalfExtents.Vector();
        float mass = 8 * half.X * half.Y * half.Z * prop.Density;
        return engine.Dynamics.CreateCuboidBody(new(World, new(
            new Transform(prop.Position.Vector(), Quaternion.Identity, Vector3.One), half,
            new DynamicsBodyProperties(mass, default, Vector3.Zero, Vector3.Zero, default, 0, 0, 1, PropFriction, 0,
                uint.MaxValue, uint.MaxValue, true, false, true))));
    }

    private static Blow At(Dictionary<VoxelBodyReference, Blow> blows, VoxelBodyReference body) =>
        CollectionsMarshal.GetValueRefOrAddDefault(blows, body, out _) ??= Blow.New;

    private void Set(ChargeFile charge, Actor actor, Blow blow)
    {
        float cell = (float)scene.CellSize;
        if (charge.Cut is { } cut)
            blow.Cut(VoxelBodyBrush.Sphere(cut.Center.Vector(), cut.Radius, scene.BlastPower, scene.Scorch).InBody(), Blasted);
        foreach (RegionFile box in charge.Boxes)
            blow.Cut(VoxelBodyBrush.Box(box.Center * cell, box.HalfExtents * cell, Quaternion.Identity, float.MaxValue).InBody(), Blasted);
        if (charge.Impulse is not { } impulse) return;
        Transform at = engine.VoxelBodies.Read(actor.Body).Transform;
        blow.Impulses.Add(new(at.Translation + Vector3.Transform(impulse.Point.Vector(), at.Rotation), impulse.NewtonSeconds.Vector()));
    }

    private Damage Land(VoxelBodyReference body, Blow blow, Damage damage)
    {
        VoxelBodyEditResult result = engine.VoxelBodies.Edit(new VoxelBodyEditRequest(body, blow.Brushes.ToArray()) with
        {
            Resistances = resistances,
            Scorches = scorches,
            Impulses = blow.Impulses.ToArray(),
            RubbleBelow = RubbleBelow,
            Debris = Debris,
            DebrisMatters = debris,
            DebrisHits = blow.Flies.ToArray(),
        });
        int at = actors.FindIndex(actor => body == actor.Body);
        Actor parent = actors[at];
        foreach (VoxelBodyPiece piece in result.Pieces.Span)
        {
            Actor loose = new(parent.Name + " piece", engine.VoxelBodies.Take(piece.Body),
                engine.VoxelBodies.TakeDynamicsBody(piece.Body), false) { Loose = true };
            actors.Add(loose);
            Show(loose);
        }
        if (!result.After.Present)
        {
            parent.Body.Dispose();
            actors.RemoveAt(at);
        }
        else if (result.After.Moving && !result.Before.Moving)
        {
            parent.Loose = true;
            Show(parent);
        }
        return new(damage.Destroyed + result.DestroyedCount, damage.Scorched + result.ScorchedCount,
            damage.Pieces + result.Pieces.Length, damage.Rubble + result.Rubble.Length,
            damage.EditMicroseconds + result.EditMicroseconds, damage.PhysicsMicroseconds + result.PhysicsMicroseconds);
    }

    private void Show(Actor actor) =>
        engine.VoxelBodies.Show(new(look.Presentation(actor.Loose ? drawing.Debris : drawing.Structure), actor.Body));

    /// <summary>One step along its way, unless something stands in it.</summary>
    private void FlyDrone()
    {
        int next = droneAt + droneWay;
        if (droneWay == 0 || next < 0 || next >= scene.DroneWay.Length) return;
        Vector3 from = scene.DroneWay[droneAt].Transform.Translation, along = scene.DroneWay[next].Transform.Translation - from;
        if (along != Vector3.Zero && engine.Dynamics.CastRay(new DynamicsRayCastRequest(
                World, from, Vector3.Normalize(along), DroneClearance) with { Ignore = drone }).Hit) return;
        droneAt = next;
        engine.Dynamics.MoveBodyKinematic(new(drone, scene.DroneWay[droneAt].Transform));
    }
}

/// <summary>Each body's cells as it stands at the start, one material slot a cell.</summary>
internal sealed class CellFiles(ProductContent content)
{
    private readonly Dictionary<string, uint[]> read = [];

    public uint[] this[BodyFile file]
    {
        get
        {
            if (!read.TryGetValue(file.Cells, out uint[]? cells))
                read[file.Cells] = cells = Array.ConvertAll(content.ReadBytes(file.Cells).ToArray(), slot => (uint)slot);
            return cells;
        }
    }
}
