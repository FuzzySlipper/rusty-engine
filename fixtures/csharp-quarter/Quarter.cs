using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>
/// The quarter with fire, smoke, water, blasts and gravity in it. The Engine runs each of them in one voxel place, where most
/// of what they do to one another needs nobody. What is here is what is left for a game: it makes the voxels what fire and
/// blast say they are, and lets go of what they held up.
/// </summary>
internal sealed class Quarter : IDisposable
{
    private const uint FogRegion = 1, FewestToFall = 10, MostToFall = 60_000;
    private const int ChunksAtOnce = 128;
    private const float FallDensity = 550, TimberSeconds = 60, Reach = 80, Shade = 0.7f;
    private const ulong FirstDoor = 1, GateSolid = 50;
    private const ulong WestWater = 1, EastWater = 2;
    /// <summary>Loose things fly this many times as far as they would: as one is used to from films.</summary>
    private const float Throws = 2.5f, BlastCell = 1, LathPressure = 8_000, BoardPressure = 20_000, WallDust = 0.4f, LittleDust = 0.1f;
    private const float GateSeconds = 6, DoorSeconds = 0.7f, WeatherEvery = 0.5f, Gusts = 0.25f;
    private static readonly SmokeLook Smoky = new() { Hides = 0.42f, Albedo = new(0.3f, 0.29f, 0.28f), NoiseScale = 0.5f, NoiseStrength = 0.8f };

    private readonly IEngineContext engine;
    private readonly Clock clock;
    private readonly VoxelScenePresentation scene;
    private readonly VoxelBodyPresentation debris;
    private readonly VoxelUpkeep kept;
    private readonly float[] open = new float[Plan.Doors.Length];
    private float gate, time, told = -WeatherEvery;

    public Quarter(IEngineContext engine, Look look, Clock clock, Without without)
    {
        (this.engine, this.clock) = (engine, clock);
        long began = Stopwatch.GetTimestamp();
        Cells = Plan.Build();
        Session = Load(Cells);
        engine.Voxel.ConfigureVertexOcclusion(new(Session, Shade));
        // Walls muffle what is heard, and it comes round corners.
        engine.Audio.SetAcousticSpace(Session);
        engine.Voxel.ConfigureMaterialOcclusion(new(Session, new VoxelMaterialOcclusion[] { new((uint)Stuff.Glass, false) }));
        scene = engine.VoxelScenePresentation.ProjectScene(new(Session, look.Walls));
        debris = engine.VoxelBodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(look.Walls) with { Drawing = VoxelBodyDrawing.Automatic, CornerOcclusion = Shade });
        World = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.BindWorldCollision(new(World, Session));
        engine.Impacts.Listen(World);

        Place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(Session, default, Plan.Width, Plan.Height, Plan.Depth));
        for (int door = 0; door < Plan.Doors.Length; door++)
        {
            Wanted[door] = Plan.Doors[door].Open;
            open[door] = Wanted[door] ? 1 : 0;
        }
        engine.VoxelPlace.SetSolids(new(Place, Enumerable.Range(0, Plan.Doors.Length).Select(Leaf).Append(Gate).ToArray(), default));
        engine.Smoke.SetMaterials(new(Place, Heats));
        if (!without.HasFlag(Without.Water)) Flood(look);

        Fire = engine.Fire.Create(new FireCreateRequest(Session));
        FireMatter timber = FireMatters.Timber((uint)Stuff.Timber, (uint)Stuff.Char) with { Seconds = TimberSeconds, Grows = 4, Skin = 1_700 };
        FireMatter straw = FireMatters.Thatch((uint)Stuff.Straw) with { Seconds = 50 };
        engine.Fire.SetMatters(Fire, timber, timber with { MaterialSlot = (uint)Stuff.Boards }, timber with { MaterialSlot = (uint)Stuff.Shingle, Seconds = 45 },
            FireMatters.Char((uint)Stuff.Char) with { Seconds = TimberSeconds, Grows = 4, Skin = 1_700 }, straw, straw with { MaterialSlot = (uint)Stuff.Thatch },
            FireMatters.Cloth((uint)Stuff.Cloth) with { Seconds = 40 }, FireMatters.Cloth((uint)Stuff.Red) with { Seconds = 40 }, FireMatters.Oil((uint)Stuff.Oil));
        engine.Fire.SetPlaces(Fire, Place);
        Flames = new(engine, Fire, Burning);
        Draw(without);

        Blast = engine.Blast.Create(new BlastCreateRequest(Place, World) with { Throws = Throws, CellSize = BlastCell });
        // Walls of plaster on laths stand no more than boards. So much falls at once here that dust as thick as of one wall would hide all of it.
        BlastMatter Wood(Stuff stuff) => BlastMatters.Boards((uint)stuff) with { Pressure = BoardPressure, Dust = LittleDust };
        BlastMatter Lath(Stuff stuff) => BlastMatters.Brick((uint)stuff) with { Pressure = LathPressure, Dust = WallDust };
        engine.Blast.SetMatters(Blast, BlastMatters.Glass((uint)Stuff.Glass) with { Dust = 0 }, Wood(Stuff.Boards), Wood(Stuff.Shingle), Wood(Stuff.Char), Wood(Stuff.Thatch), Wood(Stuff.Straw),
            Lath(Stuff.Plaster), Lath(Stuff.Ochre), Lath(Stuff.Rose), BlastMatters.Brick((uint)Stuff.Brick) with { Dust = WallDust },
            BlastMatters.Brick((uint)Stuff.Timber) with { Dust = LittleDust }, BlastMatters.Stone((uint)Stuff.Stone) with { Dust = WallDust });
        BuiltMilliseconds = Stopwatch.GetElapsedTime(began).TotalMilliseconds;
        kept = new(engine, Session, World)
        {
            Scene = scene, Drawn = debris, Place = Place, Fire = Fire, Blast = Blast,
            Rules = new() { Ground = new[] { VoxelBodySceneRegion.Below(Plan.Foundation) }, SmallestBody = FewestToFall, MostVoxels = MostToFall, Body = new(FallDensity) },
        };
    }

    public Cells Cells { get; }
    public SpatialSession Session { get; }
    public DynamicsWorld World { get; }
    public VoxelPlace Place { get; }
    public FirePresentation Flames { get; }
    public Fire Fire { get; }
    public Blast Blast { get; }
    public double BuiltMilliseconds { get; }
    public int Broken { get; private set; }
    public int Burnt { get; private set; }
    /// <summary>Counts up whenever a body came or went that may float.</summary>
    public ulong Fell { get; private set; }
    /// <summary>What has fallen, and what was given to it.</summary>
    public int FallenCount => kept.Bodies.Count;
    public IEnumerable<DynamicsBody> FallenBodies => kept.Bodies.Select(body => body.Moving);
    /// <summary>Counts up whenever voxels went, for whoever keeps something made of them.</summary>
    public ulong Changed { get; private set; }

    /// <summary>Which doors should stand open, and which are off their hinges.</summary>
    public bool[] Wanted { get; } = new bool[Plan.Doors.Length];
    public bool[] Gone { get; } = new bool[Plan.Doors.Length];
    public bool GateWanted { get; set; }

    /// <summary>Metres a second, millimetres an hour, and kelvin the houses are kept warmer than outside.</summary>
    public Vector3 Wind { get; set; }
    public float Rain { get; set; }
    public float Warmth { get; set; } = 6;
    public Vector3 Blows { get; private set; }

    /// <summary>The sluice gate, which goes up out of the water.</summary>
    public VoxelPlaceSolid Gate => new(GateSolid, Plan.Gate.Middle + new Vector3(0, gate * Plan.Gate.Half.Y * 2, 0), Quaternion.Identity, Plan.Gate.Half, (uint)Stuff.Boards);

    /// <summary>Shows smoke and flames, or leaves them out.</summary>
    public void Draw(Without without)
    {
        if (without.HasFlag(Without.Smoke)) engine.Smoke.Hide(Place);
        else engine.Smoke.Show(Place, FogRegion, Smoky);
        Flames.Look = without.HasFlag(Without.Flames) ? Burning with { FlameAmount = 0, SparkAmount = 0, Lamps = 0 } : Burning;
    }

    /// <summary>A body that is not of the session's voxels burns with the rest from here on, and goes with the quarter.</summary>
    public void Take(VoxelBody body, DynamicsBody moving) => kept.Keep(body, moving);

    public bool Holds(VoxelBody body) => kept.Find(body) is not null;

    /// <summary>In single flames, as in a house; the smoke is the place's.</summary>
    private FireLook Burning => new() { SmokeAmount = 0, Lamps = 9, LampReach = 13, Session = Session, VoxelSize = Plan.Voxel };

    /// <summary>The canal, which goes on past both edges and gives what runs out of it here.</summary>
    private void Flood(Look look)
    {
        engine.PlaceWater.Fill(Place, (Plan.Canal.Low + Plan.Canal.High with { Y = Plan.Water }) / 2, (Plan.Canal.High with { Y = Plan.Water } - Plan.Canal.Low) / 2);
        foreach ((ulong id, float x) in ((ulong, float)[])[(WestWater, 0), (EastWater, Plan.Width * Plan.Voxel)])
            engine.PlaceWater.SetOutside(Place, new(id, Plan.Canal.Middle with { X = x }, new(0.5f, 3, Plan.Canal.Half.Z + 0.5f), Plan.Water));
        engine.PlaceWater.Present(Place, look.Water, look.Falls, new[] { (uint)Stuff.Glass });
    }

    /// <summary>A door's leaf as it hangs now.</summary>
    public VoxelPlaceSolid Leaf(int door)
    {
        const float thin = 0.04f, gap = 0.02f;
        DoorPlan plan = Plan.Doors[door];
        Vector3 along = plan.AlongX ? Vector3.UnitX : Vector3.UnitZ, half = plan.Shut.Half, hinge = plan.Shut.Middle - along * (plan.HingeLow ? 1 : -1) * Vector3.Dot(half, along);
        float swing = open[door] * MathF.PI / 2 * (plan.HingeLow ? 1 : -1) * (plan.AlongX ? -1 : 1);
        Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, swing);
        half = (plan.AlongX ? half with { Z = thin } : half with { X = thin }) - new Vector3(plan.AlongX ? gap : 0, gap, plan.AlongX ? 0 : gap);
        return new(FirstDoor + (ulong)door, hinge + Vector3.Transform(plan.Shut.Middle - hinge, turn), turn, half, (uint)Stuff.Boards);
    }

    public void Step(float seconds)
    {
        time += seconds;
        Blows = Wind * (1 + Gusts * (MathF.Sin(time * 0.9f) + MathF.Sin(time * 2.3f)) / 2);
        if (time - told >= WeatherEvery)
        {
            told = time;
            engine.VoxelPlace.SetWeather(Place, Blows, Warmth, Rain);
        }
        for (int door = 0; door < open.Length; door++)
            if (!Gone[door] && Moves(ref open[door], Wanted[door], seconds / DoorSeconds)) engine.VoxelPlace.SetSolid(Place, Leaf(door));
        if (Moves(ref gate, GateWanted, seconds / GateSeconds)) engine.VoxelPlace.SetSolid(Place, Gate);
    }

    /// <summary>Makes the quarter what fire and blast say it is, and gives what the blast broke.</summary>
    public ReadOnlyMemory<BlastBreak> Follow()
    {
        VoxelUpkeepResult done = kept.Follow();
        foreach (FireChange change in done.Burnt.Span)
            if (change is { Event: FireEvent.Burnt, Solid: false, Ground: false, Body.Value: 0 }) Burnt++;
        Broken += done.Broken.Length;
        foreach (BlastBreak broken in done.Broken.Span)
        {
            if (broken.Kind != BlastBreakKind.Solid) continue;
            // The sluice stands whatever comes.
            if (broken.Id == GateSolid) engine.VoxelPlace.SetSolid(Place, Gate);
            else Gone[broken.Id - FirstDoor] = true;
        }
        Note(done);
        return done.Broken;
    }

    /// <summary>Breaks a hole about a point into whatever a shot goes through, and says what it was of.</summary>
    public (int Count, Stuff Of) Shoot(Vector3 at, float radius)
    {
        List<VoxelEdit> edits = [];
        Vector3 middle = at / Plan.Voxel;
        int reach = (int)MathF.Ceiling(radius / Plan.Voxel);
        Stuff of = Cells.At(at);
        for (int z = -reach; z <= reach; z++)
            for (int y = -reach; y <= reach; y++)
                for (int x = -reach; x <= reach; x++)
                {
                    VoxelAddress voxel = new((long)MathF.Floor(middle.X) + x, (long)MathF.Floor(middle.Y) + y, (long)MathF.Floor(middle.Z) + z);
                    Stuff stuff = Cells[voxel];
                    if (stuff is Stuff.None or Stuff.Earth || voxel.Y < Plan.Foundation) continue;
                    if (Vector3.Distance(new Vector3(voxel.X, voxel.Y, voxel.Z) + new Vector3(0.5f), middle) * Plan.Voxel <= radius) edits.Add(new(0, VoxelEditKind.Clear, voxel, 0));
                }
        Note(kept.Edit(edits));
        return (edits.Count, of);
    }

    /// <summary>Where a line of sight meets the voxels.</summary>
    public SpatialHit Aim(Vector3 from, Vector3 along) => engine.Spatial.PickVoxel(new(Session, from, along, Reach));

    /// <summary>What burns: of the voxels, and on what fell.</summary>
    public void Gather(List<(Vector3 At, float Watts)> burning)
    {
        foreach (FireSpot spot in engine.Fire.ReadBurning(Fire).Span) burning.Add((spot.Position, spot.Watts));
    }

    public void Dispose()
    {
        kept.Dispose();
        Flames.Dispose();
        Blast.Dispose();
        Fire.Dispose();
        engine.PlaceWater.Hide(Place);
        Place.Dispose();
        debris.Dispose();
        scene.Dispose();
        World.Dispose();
        Session.Dispose();
    }

    private static SmokeMaterial[] Heats =>
        [.. new[] { Stuff.Timber, Stuff.Boards, Stuff.Shingle, Stuff.Thatch, Stuff.Straw, Stuff.Cloth, Stuff.Red, Stuff.Char }.Select(wood => new SmokeMaterial((uint)wood, 0.15f, 800_000))];

    private static bool Moves(ref float at, bool wanted, float most)
    {
        float to = wanted ? 1 : 0;
        if (at == to) return false;
        at += Math.Clamp(to - at, -most, most);
        return true;
    }

    /// <summary>Keeps the quarter's own copy of its voxels, and tells whoever makes something of them or floats what fell.</summary>
    private void Note(VoxelUpkeepResult done)
    {
        foreach (VoxelEdit edit in done.Edits.Span) Cells[edit.Address] = edit.Kind == VoxelEditKind.Clear ? Stuff.None : (Stuff)edit.MaterialSlot;
        if (done.Changed) Changed++;
        if (done.Came.Count + done.Went.Count > 0) Fell++;
        clock.Add("- bodies", done.Times.Bodies.TotalMilliseconds);
        clock.Add("- loose", done.Times.Loosen.TotalMilliseconds);
        clock.Add("- edit", done.Times.Edit.TotalMilliseconds);
        clock.Add("- fall", done.Times.Fall.TotalMilliseconds);
        clock.Add("- follow", done.Times.Follow.TotalMilliseconds);
    }

    /// <summary>Gives the Engine every chunk that holds a voxel.</summary>
    private SpatialSession Load(Cells cells)
    {
        const int volume = Plan.ChunkSize * Plan.ChunkSize * Plan.ChunkSize;
        SpatialSession session = engine.Spatial.CreateSession(new(Plan.Voxel, Plan.ChunkSize, VoxelSurfaceMode.GreedyCubes));
        List<uint> slots = [];
        List<VoxelResidencyOperation> operations = [];
        uint[] chunk = new uint[volume];
        for (int cz = 0; cz < Plan.Depth / Plan.ChunkSize; cz++)
            for (int cy = 0; cy < Plan.Height / Plan.ChunkSize; cy++)
                for (int cx = 0; cx < Plan.Width / Plan.ChunkSize; cx++)
                {
                    int at = 0;
                    for (int z = 0; z < Plan.ChunkSize; z++)
                        for (int y = 0; y < Plan.ChunkSize; y++)
                            for (int x = 0; x < Plan.ChunkSize; x++)
                                chunk[at++] = (uint)cells[cx * Plan.ChunkSize + x, cy * Plan.ChunkSize + y, cz * Plan.ChunkSize + z];
                    if (!chunk.AsSpan().ContainsAnyExcept(0u)) continue;
                    operations.Add(new(VoxelResidencyOperationKind.Admit, new(cx, cy, cz), (uint)slots.Count, volume));
                    slots.AddRange(chunk);
                    if (operations.Count == ChunksAtOnce) Send();
                }
        Send();
        return session;

        void Send()
        {
            if (operations.Count > 0) engine.Voxel.ApplyResidency(new(session, operations.ToArray(), slots.ToArray()));
            operations.Clear();
            slots.Clear();
        }
    }
}
