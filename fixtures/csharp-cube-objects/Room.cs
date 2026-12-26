using System.Diagnostics;
using System.Numerics;
using System.Text.Json.Serialization;
using Rusty.Engine;

namespace CsharpCubeObjects;

/// <summary>
/// The house as it is and all that is in it, for a save: the voxels in <see cref="Runs"/>, the furniture as
/// <see cref="CubeObjects.Save()"/> gives it, and what fell of the house itself.
/// </summary>
internal sealed record Saved(uint[] House, CubeObjectSave[] Things, Fallen[] Fell);

/// <summary>A piece of the house that is a body now. Its cells are in <see cref="Runs"/>, each its slot and, in the upper half, its state.</summary>
internal sealed record Fallen(VoxelBodyReadout Body, uint[] Cells);

[JsonSourceGenerationOptions(IncludeFields = true)]
[JsonSerializable(typeof(Saved))]
internal sealed partial class SavedJson : JsonSerializerContext;

/// <summary>
/// The house with its furniture, and everything that can happen to them: shots, kicks, fire and charges. All that keeps voxels,
/// bodies, pictures and physics in step is the SDK's <see cref="VoxelUpkeep"/>, and the furniture is its <see cref="CubeObjects"/>.
/// </summary>
internal sealed class Room : IDisposable
{
    /// <summary>The ground outside, in metres: how high it lies, and how far it goes each way.</summary>
    public const float MeadowTop = 0.15f, Meadow = 150;
    private const float Voxel = House.Voxel, Reach = 40;
    private const float ShotImpulse = 10, ShotEnergy = 350, KickImpulse = 70, KickEnergy = 90, KickReach = 1.7f, HandImpulse = 9;
    /// <summary>What a shot takes out of a wall, in voxels.</summary>
    private const float Hole = 1.6f;
    /// <summary>How far a kilogram cuts through wood and plaster, in metres.</summary>
    private const float CutByKilogram = 0.8f;
    /// <summary>What a shot into the house sounds like: a stone thrown at it.</summary>
    private const float StruckMass = 0.5f, StruckSpeed = 8;
    private const int MostOfPane = 700, MostChips = 36;
    /// <summary>The most cubes that fly off at a time.</summary>
    private const uint MostDebris = 800;
    /// <summary>How fast what a shot takes out of the house flies, and how much faster than from a shot from a charge.</summary>
    private const float ShotOut = 2, Blasted = 2.4f;
    private const float TorchWatts = 25_000, SmokeHides = 0.035f, CornerShade = 0.42f;
    private const uint Fog = 1;
    private const ulong Torch = 1;
    /// <summary>A lump of more voxels than this is the house.</summary>
    private const uint HeldFrom = 120_000;

    private readonly IEngineContext engine;
    private readonly House house = new();
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation scene;
    private readonly VoxelBodyPresentation drawn;
    private readonly DynamicsWorld world;
    private readonly VoxelPlace place;
    private readonly Fire fire;
    private readonly FirePresentation flames;
    private readonly Blast blast;
    private readonly BlastPresentation bangs;
    private readonly SmokePresentation drift;
    private readonly VoxelUpkeep kept;
    private readonly CubeObjects things;
    private readonly MatterTable matters = Palette.Matter();
    private readonly uint window = Palette.Slot("window"), oil = Palette.Slot("oil");
    /// <summary>What the last updates took: keeping it all in step, and one step of the world.</summary>
    private readonly (TimeSpan Follow, TimeSpan Step)[] costs = new (TimeSpan, TimeSpan)[240];
    private int costAt;
    private readonly HashSet<uint> hard = [Palette.Slot("stone"), Palette.Slot("timber")];

    public Room(IEngineContext engine, Paints paints, Saved? saved = null)
    {
        this.engine = engine;
        if (saved is not null) house.Load(saved.House);

        // The house, its picture, and a world for whatever moves.
        session = engine.Spatial.CreateSession(new(Voxel, 16, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ConfigureVertexOcclusion(new(session, CornerShade));
        engine.Voxel.ConfigureMaterialOcclusion(new(session, new VoxelMaterialOcclusion[] { new(window, false) }));
        engine.Voxel.ApplyResidency(house.Admit(session));
        // The meadow, for what flies out of the window.
        Vector3[] corners = [new(-Meadow, MeadowTop, -Meadow), new(-Meadow, MeadowTop, Meadow), new(Meadow, MeadowTop, Meadow), new(Meadow, MeadowTop, -Meadow)];
        Triangle[] faces = [new(0, 1, 2), new(0, 2, 3)];
        engine.Spatial.ApplyCollisionResidency(new(session, new[] { new StaticMeshAsset(1, 0, (uint)corners.Length, 0, (uint)faces.Length) }, corners, faces,
            new[] { new StaticMeshInstance(1, 1, new(Vector3.Zero, Quaternion.Identity, Vector3.One)) }, default, default));
        scene = engine.VoxelScenePresentation.ProjectScene(new(session, paints.Bindings));
        VoxelBodyPresentationCreateRequest look = new VoxelBodyPresentationCreateRequest(paints.Bindings) with { Drawing = VoxelBodyDrawing.Automatic, CornerOcclusion = CornerShade };
        drawn = engine.VoxelBodies.CreatePresentation(look);
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.BindWorldCollision(new(world, session));

        // Its air, and the smoke, fire and blasts in it.
        place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(session, new(-16, 0, -16), House.Wide + 32, House.High + 8, House.Deep + 32));
        engine.Smoke.Show(place, Fog, new SmokeLook() with { Hides = SmokeHides });
        drift = new(engine, place);
        fire = engine.Fire.Create(new FireCreateRequest(session));
        engine.Fire.SetPlaces(fire, place);
        flames = new(engine, fire, new FireLook { Session = session, VoxelSize = Voxel, Lamps = 6, ShadowedLamps = 1, LampIntensity = 2.5f, MostLampIntensity = 7, Height = 0.7f, FlameAmount = 0.6f });
        blast = engine.Blast.Create(new BlastCreateRequest(place, world) with { Throws = 1.5f });
        engine.Audio.SetAcousticSpace(session);
        engine.Impacts.Listen(world);
        matters.Tell(engine, place, fire, blast);
        engine.Impacts.SetSounds(matters.Sounds());
        // The cubes that break off fly by themselves (Debris). This adds their dust, and the chips between shards, which lose no cube.
        bangs = new(engine, new BlastLook { Splinters = slot => matters[slot].Knocks.Shard > 0 ? matters.Splinters(slot) : matters.Splinters(slot) with { Each = 0 }, MostSplinters = MostChips });

        // What keeps all of that in step, and the furniture in its care.
        kept = new VoxelUpkeep(engine, session, world)
        {
            Scene = scene, Drawn = drawn, Place = place, Fire = fire, Blast = blast,
            Rules = new()
            {
                Ground = new[] { VoxelBodySceneRegion.Below(House.Floor) }, MostVoxels = HeldFrom,
                Weights = matters.Weights, Knocks = matters.Knocks, Debris = new(MostDebris), DebrisMatters = matters.Debris,
            },
        };
        things = new CubeObjects(engine, session, world, kept);
        things.SetPictures(look, paints.Picture);
        Dictionary<string, CubeObjectKind> kinds = Furniture.Models.ToDictionary(name => name, name => things.Open($"objects/{name}.cubeobject", Palette.Slot));
        if (saved is null)
        {
            foreach (Put put in Furniture.All)
            {
                CubeObjectKind kind = kinds[put.Model];
                things.Place(kind, put.At, put.Facing, pictures: put.Shows is null ? null : new Dictionary<string, string> { [kind.Pictures[0].Name] = put.Shows });
            }
        }
        else
        {
            things.Load(saved.Things);
            foreach (Fallen fell in saved.Fell) kept.Keep(Raise(fell));
        }
    }

    public SpatialSession Session => session;
    public DynamicsWorld World => world;
    public CubeObjects Things => things;
    public VoxelUpkeep Kept => kept;

    /// <summary>One update: the steps of the world, and what the fire, the blasts and the knocks did.</summary>
    public void Update(uint steps, float seconds, ReadOnlyMemory<DynamicsAnchorReaction> pushes)
    {
        long began = Stopwatch.GetTimestamp();
        VoxelUpkeepResult done = kept.Follow();
        house.Follow(done.Edits.Span);
        things.Follow();
        long followed = Stopwatch.GetTimestamp();
        if (steps > 0)
        {
            engine.Dynamics.StepWithReactions(new(world, seconds, steps, default, pushes));
            costs[costAt++ % costs.Length] = (Stopwatch.GetElapsedTime(began, followed), Stopwatch.GetElapsedTime(followed) / steps);
        }

        bangs.Break(done.Broken.Span);
        bangs.Crack(done.Burnt.Span);
        foreach (VoxelBodyBlow blow in done.Knocked.Span) Dust(blow);
        matters.Crack(engine.Impacts, done.Burnt);
        bangs.Update(steps * seconds);
        flames.Update(steps * seconds);
        drift.Update(steps * seconds, default);
    }

    /// <summary>A shot: through a pane, into a wall, or into whatever of the furniture it meets.</summary>
    public string Shoot(Vector3 from, Vector3 along)
    {
        DynamicsRayHit hit = engine.Dynamics.CastRay(new(world, from, along, Reach));
        if (!hit.Hit) return "nothing";
        if (hit.VoxelBody == default) return Pierce(hit.Point - hit.Normal * (Voxel / 2), along);
        kept.Strike(hit, along * ShotImpulse, ShotEnergy);
        return things.Find(hit.VoxelBody)?.Kind.Name ?? "a piece of the house";
    }

    /// <summary>A kick at what is near: it takes a leg off a chair, and sends a crate a step away.</summary>
    public string Kick(Vector3 from, Vector3 along)
    {
        DynamicsRayHit hit = engine.Dynamics.CastRay(new(world, from, along, KickReach));
        if (!hit.Hit || hit.VoxelBody == default) return "nothing";
        kept.Strike(hit, along * KickImpulse, KickEnergy);
        return things.Find(hit.VoxelBody)?.Kind.Name ?? "a piece of the house";
    }

    /// <summary>A hand: it opens a door, a lid, and breaks nothing.</summary>
    public string Move(Vector3 from, Vector3 along, Vector3 way)
    {
        DynamicsRayHit hit = engine.Dynamics.CastRay(new(world, from, along, Reach));
        if (hit.VoxelBody == default || kept.Find(hit.VoxelBody) is not { } body) return "nothing";
        engine.Dynamics.ApplyPointImpulse(new(body.Moving, hit.Point, way * HandImpulse));
        return things.Find(hit.VoxelBody)?.Kind.Name ?? "a piece of the house";
    }

    /// <summary>Holds a flame to a point, or takes it away.</summary>
    public void Light(Vector3? at)
    {
        if (at is { } point) engine.Fire.SetTorch(fire, Torch, point, TorchWatts);
        else engine.Fire.RemoveTorch(fire, Torch);
    }

    /// <summary>Oil on whatever is solid about a point.</summary>
    public void Spill(Vector3 at, float reach = 0.35f) => engine.Fire.Cover(fire, at, new(reach), oil);

    /// <summary>
    /// A charge. The front that goes through the room breaks what is weaker than it on one side; a post that it goes round is cut
    /// only by a charge that lies against it.
    /// </summary>
    public void Explode(Vector3 at, float kilograms)
    {
        List<VoxelAddress> cut = Around(Address(at), CutByKilogram * MathF.Cbrt(kilograms) / Voxel);
        if (cut.Count > 0) house.Follow(kept.Edit(cut.Select(voxel => new VoxelEdit(VoxelEditKind.Clear, voxel, 0)), new VoxelDebrisHit(default, 1, Blasted)).Edits.Span);
        engine.Blast.Detonate(blast, at, kilograms, smoke: 8 * kilograms, flame: BlastConvenience.TntFlame * kilograms);
        bangs.GoesOff(at, kilograms);
    }

    /// <summary>Where a line of sight meets the house or what is in it.</summary>
    public DynamicsRayHit Aim(Vector3 from, Vector3 along) => engine.Dynamics.CastRay(new(world, from, along, Reach));

    /// <summary>Wakes everything that lies still, to see what it costs.</summary>
    public void Wake()
    {
        foreach (LooseVoxelBody body in kept.Bodies)
            if (engine.Dynamics.Read(new DynamicsReadRequest(body.Moving)) is { Sleeping: true } still)
                engine.Dynamics.ApplyPointImpulse(new(body.Moving, still.Transform.Translation, new(0, still.MassProperties.Mass * 1e-3f, 0)));
    }

    public Saved Save() => new(house.Save(), things.Save(), [.. kept.Bodies.Where(body => things.Find(body.Body) is null).Select(body => new Fallen(
        engine.VoxelBodies.Read(body.Body),
        Runs.Of(Array.ConvertAll(engine.VoxelBodies.ReadCells(body.Body).ToArray(), cell => cell.MaterialSlot | cell.State << 16))))]);

    /// <summary>Milliseconds that keeping it all in step took, and a step of the world: the median of the last four seconds.</summary>
    public (double Follow, double Step) Cost() => (Median(cost => cost.Follow), Median(cost => cost.Step));

    private double Median(Func<(TimeSpan Follow, TimeSpan Step), TimeSpan> of) =>
        costs.Take(Math.Min(costAt, costs.Length)).Select(of).Order().ElementAtOrDefault(Math.Min(costAt, costs.Length) / 2).TotalMilliseconds;

    /// <summary>Takes all the furniture out.</summary>
    public void Clear()
    {
        foreach (CubeObject thing in things.All.ToArray()) things.Remove(thing);
    }

    /// <summary>What does not lie still, by its kind.</summary>
    public string Awake() => string.Join(", ", kept.Bodies
        .Where(body => !engine.Dynamics.Read(new DynamicsReadRequest(body.Moving)).Sleeping)
        .GroupBy(body => things.Find(body.Body)?.Kind.Name ?? "house").OrderByDescending(kind => kind.Count()).Select(kind => $"{kind.Count()} {kind.Key}"));

    /// <summary>What there is, what of it moves, burns and shines, and what the last step of each solver took.</summary>
    public (int Things, int Untouched, int Bodies, int Awake, int Lit, FireReadout Fire, BlastReadout Blast, VoxelBodyPresentationReadout Drawn) Read() => (
        things.All.Count,
        things.All.Count(thing => thing.Bodies.Count() == thing.Kind.Parts.Count),
        kept.Bodies.Count,
        kept.Bodies.Count(body => !engine.Dynamics.Read(new DynamicsReadRequest(body.Moving)).Sleeping),
        things.All.Sum(thing => Enumerable.Range(0, thing.Kind.Lamps.Count).Count(thing.IsLit)),
        engine.Fire.Read(fire), engine.Blast.Read(blast), engine.VoxelBodies.ReadPresentation(drawn));

    public void Dispose()
    {
        engine.Impacts.Ignore(world);
        things.Dispose();
        flames.Dispose();
        bangs.Dispose();
        drift.Dispose();
        kept.Dispose();
        blast.Dispose();
        fire.Dispose();
        place.Dispose();
        drawn.Dispose();
        scene.Dispose();
        world.Dispose();
        session.Dispose();
    }

    private VoxelBody Raise(Fallen fell)
    {
        uint[] cells = new uint[fell.Body.Size.X * fell.Body.Size.Y * fell.Body.Size.Z];
        Runs.Fill(fell.Cells, cells);
        return engine.VoxelBodies.Create(new VoxelBodyCreateRequest(fell.Body, Array.ConvertAll(cells, cell => new VoxelBodyCellValue(cell & 0xFFFF, cell >> 16))));
    }

    /// <summary>What a shot does to the house: a pane falls out of its bars, plaster and boards lose a handful, stone and beams lose dust.</summary>
    private string Pierce(Vector3 at, Vector3 along)
    {
        VoxelAddress struck = Address(at);
        uint slot = house[struck];
        if (slot == 0) return "nothing";
        List<VoxelAddress> gone = slot == window ? house.Piece(struck, MostOfPane) : hard.Contains(slot) ? [] : Around(struck, Hole);
        Vector3 low = new(float.MaxValue), high = new(float.MinValue);
        foreach (VoxelAddress voxel in gone)
        {
            Vector3 corner = new Vector3(voxel.X, voxel.Y, voxel.Z) * Voxel;
            (low, high) = (Vector3.Min(low, corner), Vector3.Max(high, corner + new Vector3(Voxel)));
        }
        if (gone.Count == 0) (low, high) = (at, at);
        // A pane goes with the shot, and out of a wall it comes back.
        Vector3 away = along * (slot == window ? ShotOut : -ShotOut);
        bangs.Break((low + high) / 2, away, slot, gone.Count, (high - low) / 2);
        engine.Impacts.Strike(at, slot, StruckMass, StruckSpeed);
        house.Follow(kept.Edit(gone.Select(voxel => new VoxelEdit(VoxelEditKind.Clear, voxel, 0)), new VoxelDebrisHit(away)).Edits.Span);
        return "the house";
    }

    private static VoxelAddress Address(Vector3 at) => new((long)MathF.Floor(at.X / Voxel), (long)MathF.Floor(at.Y / Voxel), (long)MathF.Floor(at.Z / Voxel));

    /// <summary>The voxels of the house within so many of one, but for what is hard.</summary>
    private List<VoxelAddress> Around(VoxelAddress middle, float far)
    {
        List<VoxelAddress> near = [];
        int reach = (int)far + 1;
        for (int z = -reach; z <= reach; z++)
        for (int y = -reach; y <= reach; y++)
        for (int x = -reach; x <= reach; x++)
        {
            VoxelAddress at = new(middle.X + x, middle.Y + y, middle.Z + z);
            if (x * x + y * y + z * z <= far * far && at.Y >= House.Floor && house[at] is not 0 and var slot && !hard.Contains(slot)) near.Add(at);
        }
        return near;
    }

    /// <summary>What a knock breaks gives off dust, or chips if it goes to shards.</summary>
    private void Dust(VoxelBodyBlow blow)
    {
        if (blow.Stands <= 0 || blow.Speed < blow.Stands) return;
        KnockMatter struck = matters[blow.MaterialSlot].Knocks;
        float reach = MathF.Min(struck.Reach(blow.Energy), 0.3f);
        bangs.Break(blow.Point, blow.Direction * -MathF.Min(blow.Speed, 4), blow.MaterialSlot, MostChips, new(reach / 2));
    }
}
