using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>Something loose.</summary>
internal sealed record Thing(ulong Id, Kind Kind, Vector3 Size, DynamicsBody Body)
{
    public Transform At { get; set; }
}

/// <summary>
/// What lies about and is thrown, floats and falls: crates, casks, carts, kegs of powder, the barge in the dock, grenades,
/// and what breaks off. The kegs go off by themselves when fire comes to them or a blast hits them hard.
/// </summary>
internal sealed class Things : IDisposable
{
    private const ulong FirstThing = 10_000;
    private const int MostPieces = 260, Longest = 8;
    private const float GrenadeRadius = 0.06f, GrenadeMass = 0.45f, ThrowSpeed = 11, Fuse = 2.4f, GrenadeKilograms = 0.25f;
    private const float PlankDensity = 420, BrickDensity = 1_700, CargoDensity = 330, BargeDensity = 260, DoorDensity = 500;
    /// <summary>Loose powder catches from a flame, and from as much glare as sets paper on fire; a keg takes three times that, or a blow of so many pascals, as cells of a metre show it.</summary>
    private const float TrailGlare = 9_000, KegGlare = 27_000, KegPeak = 50_000, KegEvery = 0.1f, KegReach = 1.5f;
    private const int Kegs = 5;
    private const float TrailSpeed = 0.55f;

    /// <summary>
    /// The powder that a leaking keg left behind it on its way from the warehouse, over the lane, into the workshop and down
    /// its stair. Fire that comes to it anywhere lights it, and it burns towards the kegs.
    /// </summary>
    public static readonly Vector3[] Trail =
    [
        new(27.6f, 3.02f, 23.6f), new(25.6f, 3.02f, 22.8f), new(24.3f, 3.02f, 23.8f), new(22.8f, 3.02f, 24.7f), new(20.8f, 3.02f, 24.9f), new(20.9f, 3.02f, 26.2f), new(21.8f, 3.02f, 25.9f), new(21.8f, 0.55f, 23.1f), new(20.6f, 0.55f, 23),
        new(16.6f, 0.55f, 28.3f),
    ];

    private readonly IEngineContext engine;
    private readonly Quarter quarter;
    private readonly Clock clock;
    private readonly Random chance = new(12502);
    private readonly List<Thing> loose = [];
    private readonly List<Thing> pieces = [];
    private readonly List<(Thing Thing, float Left)> grenades = [];
    private readonly List<(Vector3 At, float Kilograms)> due = [];
    /// <summary>Kegs that have been under water: their powder stays wet, also where a blast shoves the water aside.</summary>
    private readonly HashSet<ulong> soaked = [];
    private readonly DynamicsBody gate;
    private readonly VoxelBody barge;
    private ulong named = FirstThing;
    private float sinceKegs;
    private bool drowned;

    public Things(IEngineContext engine, Quarter quarter, Clock clock)
    {
        (this.engine, this.quarter, this.clock) = (engine, quarter, clock);
        // Everything loose floats, and what breaks off or falls later too.
        engine.Dynamics.SetWater(new DynamicsWaterRequest(quarter.World, quarter.Place));
        VoxelPlaceSolid leaf = quarter.Gate;
        gate = Box(new(leaf.Center, leaf.Rotation, Vector3.One), leaf.HalfExtents, 1);
        engine.Dynamics.MoveBodyKinematic(new(gate, new(leaf.Center, leaf.Rotation, Vector3.One)));
        barge = Barge();
        quarter.Take(barge, engine.VoxelBodies.Bind(new(barge, quarter.World, BargeDensity)));
        foreach ((Kind kind, Vector3 at, Vector3 half, float turn) in Lying())
            Add(kind, at, Quaternion.CreateFromAxisAngle(Vector3.UnitY, turn), half, CargoDensity);
        for (int at = 0; at < Kegs; at++)
            Add(Kind.Keg, Plan.Powder + new Vector3((at % 3 - 1) * 0.62f, at / 3 * 0.7f - 0.1f, at / 3 * -0.1f), Quaternion.Identity, new(0.26f, 0.34f, 0.26f), 900);
    }

    public int Count => loose.Count + pieces.Count;
    public int KegsLeft => loose.Count(thing => thing.Kind == Kind.Keg);
    public IEnumerable<Thing> All => loose.Concat(pieces).Concat(grenades.Select(grenade => grenade.Thing));
    /// <summary>How far along the trail it burns, in metres, or below 0.</summary>
    public float Burnt { get; private set; } = -1;
    /// <summary>Where the barge lies, if it has not burnt.</summary>
    public Vector3? BargeAt => quarter.Holds(barge) ? engine.VoxelBodies.Read(barge).Transform.Translation : null;

    /// <summary>Steps them, and says what goes off now and how hard.</summary>
    public List<(Vector3 At, float Kilograms)> Step(float seconds, uint steps)
    {
        due.Clear();
        float passed = seconds * steps;
        VoxelPlaceSolid leaf = quarter.Gate;
        engine.Dynamics.MoveBodyKinematic(new(gate, new(leaf.Center, leaf.Rotation, Vector3.One)));
        Thing[] all = [.. All];
        DynamicsStepAndReadRequest request = new(quarter.World, seconds, steps, default, all.Select(thing => thing.Body).ToArray());
        long began = Stopwatch.GetTimestamp();
        ReadOnlySpan<DynamicsBodyFact> read = engine.Dynamics.StepAndRead(request).Bodies.Span;
        clock.Add("- step", Stopwatch.GetElapsedTime(began).TotalMilliseconds);
        for (int at = 0; at < read.Length; at++) all[at].At = read[at].Readout.Transform with { Scale = all[at].Size };
        Lose(loose);
        Lose(pieces);
        for (int at = grenades.Count - 1; at >= 0; at--)
        {
            (Thing grenade, float left) = grenades[at];
            grenades[at] = (grenade, left - passed);
            if (left > passed) continue;
            due.Add((grenade.At.Translation, GrenadeKilograms));
            grenade.Body.Dispose();
            grenades.RemoveAt(at);
        }
        if (Burnt >= 0) Burnt += TrailSpeed * passed;
        if ((sinceKegs += passed) < KegEvery) return due;
        sinceKegs = 0;
        Watch();
        return due;
    }

    /// <summary>Lights the trail so many of its corners from its start.</summary>
    public void LightTrail(int corner = 0)
    {
        if (Burnt >= 0) return;
        Burnt = 0;
        for (int at = 1; at <= corner; at++) Burnt += Vector3.Distance(Trail[at - 1], Trail[at]);
    }

    /// <summary>Where the trail burns, if it does.</summary>
    public Vector3? Spark
    {
        get
        {
            if (Burnt < 0 || drowned) return null;
            float left = Burnt;
            for (int at = 1; at < Trail.Length; at++)
            {
                float length = Vector3.Distance(Trail[at - 1], Trail[at]);
                if (left <= length) return Vector3.Lerp(Trail[at - 1], Trail[at], left / length);
                left -= length;
            }
            return null;
        }
    }

    /// <summary>How long the trail still burns before it comes to the kegs.</summary>
    public float? FuseSeconds => Spark is null ? null : (Trail.Zip(Trail.Skip(1), Vector3.Distance).Sum() - Burnt) / TrailSpeed;

    public void Throw(Vector3 from, Vector3 along)
    {
        DynamicsBody body = engine.Dynamics.CreateSphereBodyWithProperties(new(quarter.World, new DynamicsSphereBodyPropertiesConfig(new(from + along * 0.5f, Quaternion.Identity, Vector3.One), GrenadeRadius,
            Properties(GrenadeMass, along * ThrowSpeed + new Vector3(0, 2, 0), Vector3.Zero) with { AngularDamping = 2, Restitution = 0.35f, ContinuousCollision = true })));
        grenades.Add((new(named++, Kind.Grenade, new(GrenadeRadius * 2), body), Fuse));
    }

    /// <summary>Throws the pieces of what broke: a door whole, wood in planks, and walls in lumps.</summary>
    public void Scatter(ReadOnlySpan<BlastBreak> breaks)
    {
        Dictionary<VoxelAddress, BlastBreak> left = [];
        foreach (BlastBreak broken in breaks)
        {
            if (broken.Kind == BlastBreakKind.Solid)
            {
                Vector3 half = quarter.Leaf((int)broken.Id - 1).HalfExtents;
                Piece(Kind.Door, broken.Position, half - new Vector3(0.03f), DoorDensity, broken.Velocity, Vector3.Zero, Quaternion.Identity);
            }
            else if (broken.Kind == BlastBreakKind.Voxel && Of((Stuff)broken.MaterialSlot) is not null) left[broken.Address] = broken;
        }
        // Large blasts break more than anyone can follow: then only every so many-th piece is thrown.
        int every = 1 + left.Count / 2_500, met = 0;
        foreach (VoxelAddress first in left.Keys.OrderBy(at => at.Y).ThenBy(at => at.Z).ThenBy(at => at.X).ToArray())
        {
            if (!left.TryGetValue(first, out BlastBreak broken) || Of((Stuff)broken.MaterialSlot) is not Kind kind) continue;
            int length = 1;
            Vector3 way = Vector3.UnitX;
            if (kind == Kind.Plank)
            {
                int most = chance.Next(3, Longest + 1);
                foreach (Vector3 along in (Vector3[])[Vector3.UnitY, Vector3.UnitZ, Vector3.UnitX])
                {
                    int run = 1;
                    while (run < most && left.TryGetValue(By(first, along, run), out BlastBreak next) && next.MaterialSlot == broken.MaterialSlot) run++;
                    if (run > length) (length, way) = (run, along);
                }
            }
            for (int at = 0; at < length; at++) left.Remove(By(first, way, at));
            if (met++ % every != 0) continue;
            Vector3 size = Vector3.One + way * (length - 1);
            Vector3 middle = (new Vector3(first.X, first.Y, first.Z) + size / 2) * Plan.Voxel;
            Vector3 half = size * Plan.Voxel / 2 - (kind == Kind.Plank ? new Vector3(0.018f) : new Vector3(0.01f));
            Piece(kind, middle, half, kind == Kind.Plank ? PlankDensity : BrickDensity, broken.Velocity * (0.5f + 0.7f * chance.NextSingle()), Spin(), Quaternion.Identity);
        }
    }

    /// <summary>Knocks what a shot meets before <paramref name="reach"/>.</summary>
    public bool Knock(Vector3 from, Vector3 along, float reach)
    {
        const float impulse = 60;
        DynamicsRayHit hit = engine.Dynamics.CastRay(new DynamicsRayCastRequest(quarter.World, from, along, reach));
        if (!hit.Hit || All.FirstOrDefault(thing => new DynamicsBodyReference(thing.Body) == hit.Body) is not { } struck) return false;
        engine.Dynamics.ApplyPointImpulse(new(struck.Body, hit.Point, along * impulse));
        return true;
    }

    public void Show(Shown shown, Look look)
    {
        foreach (Thing thing in All) shown.Put(thing.Id, look[thing.Kind], thing.At);
    }

    public void Dispose()
    {
        foreach (Thing thing in All) thing.Body.Dispose();
        gate.Dispose();
    }

    /// <summary>Fire at the trail lights it, fire or a blast at a keg sets it off, and water keeps both from it.</summary>
    private void Watch()
    {
        Thing[] kegs = [.. loose.Where(thing => thing.Kind == Kind.Keg)];
        if (kegs.Length == 0) return;
        Vector3[] at = [.. kegs.Select(keg => keg.At.Translation), .. Trail];
        ReadOnlySpan<FireSample> fires = engine.Fire.Sample(new(quarter.Fire, at)).Span;
        ReadOnlySpan<BlastSample> blasts = engine.Blast.Sample(new(quarter.Blast, at.AsMemory(0, kegs.Length))).Span;
        bool[] wet = [.. at.Select(point => engine.PlaceWater.Sample(quarter.Place, point).Wet)];
        for (int keg = 0; keg < kegs.Length; keg++)
        {
            if (wet[keg]) soaked.Add(kegs[keg].Id);
            wet[keg] = soaked.Contains(kegs[keg].Id);
        }
        if (Spark is { } spark && engine.PlaceWater.Sample(quarter.Place, spark).Wet) drowned = true;
        bool spent = Burnt >= 0 && Spark is null && !drowned;
        bool[] goes = new bool[kegs.Length];
        for (int keg = 0; keg < kegs.Length; keg++) goes[keg] = !wet[keg] && (Lights(fires[keg], KegGlare) || blasts[keg].Front.Peak >= KegPeak || spent && keg == 0);
        // One keg sets off the dry ones beside it in the same moment.
        for (int again = 0; again < kegs.Length; again++)
            for (int keg = 0; keg < kegs.Length; keg++)
                goes[keg] |= !wet[keg] && Enumerable.Range(0, kegs.Length).Any(other => goes[other] && Vector3.Distance(at[keg], at[other]) < KegReach);
        for (int keg = 0; keg < kegs.Length; keg++)
        {
            if (!goes[keg]) continue;
            due.Add((at[keg], Plan.PowderKilograms / Kegs));
            kegs[keg].Body.Dispose();
            loose.Remove(kegs[keg]);
        }
        for (int corner = 0; corner < Trail.Length; corner++)
            if (!wet[kegs.Length + corner] && Lights(fires[kegs.Length + corner], TrailGlare)) LightTrail(corner);
    }

    private static bool Lights(FireSample fire, float glare) => fire.Flames > 0 || fire.Glare >= glare;

    private static Kind? Of(Stuff stuff) => stuff switch
    {
        Stuff.Boards or Stuff.Timber or Stuff.Shingle or Stuff.Char => Kind.Plank,
        Stuff.Brick or Stuff.Stone or Stuff.Plaster or Stuff.Ochre or Stuff.Rose => Kind.Brick,
        _ => null,
    };

    private static VoxelAddress By(VoxelAddress at, Vector3 along, int run) => new(at.X + (int)along.X * run, at.Y + (int)along.Y * run, at.Z + (int)along.Z * run);

    private void Piece(Kind kind, Vector3 at, Vector3 half, float density, Vector3 goes, Vector3 spins, Quaternion turn)
    {
        DynamicsBody body = Box(new(at, turn, Vector3.One), half, 8 * half.X * half.Y * half.Z * density, goes, spins);
        engine.Impacts.SetBody(body, Sounds.Of(kind));
        pieces.Add(new(named++, kind, half * 2, body) { At = new(at, turn, half * 2) });
        if (pieces.Count <= MostPieces) return;
        pieces[0].Body.Dispose();
        pieces.RemoveAt(0);
    }

    /// <summary>What went over the edge falls for ever otherwise. <see cref="VoxelUpkeep"/> does the same for what is of voxels.</summary>
    private static void Lose(List<Thing> things) => things.RemoveAll(thing =>
    {
        bool lost = thing.At.Translation.Y < Plan.LostBelow;
        if (lost) thing.Body.Dispose();
        return lost;
    });

    private void Add(Kind kind, Vector3 at, Quaternion turn, Vector3 half, float density)
    {
        DynamicsBody body = Box(new(at, turn, Vector3.One), half, 8 * half.X * half.Y * half.Z * density);
        engine.Impacts.SetBody(body, Sounds.Of(kind));
        loose.Add(new(named++, kind, kind == Kind.Cart ? Vector3.One : half * 2, body) { At = new(at, turn, half * 2) });
    }

    private Vector3 Spin()
    {
        const float most = 12;
        float Any() => (chance.NextSingle() * 2 - 1) * most;
        return new(Any(), Any(), Any());
    }

    private DynamicsBody Box(Transform at, Vector3 half, float mass, Vector3 goes = default, Vector3 spins = default) =>
        engine.Dynamics.CreateCuboidBody(new(quarter.World, new DynamicsCuboidBodyConfig(at, half, Properties(mass, goes, spins))));

    private static DynamicsBodyProperties Properties(float mass, Vector3 goes, Vector3 spins) =>
        new(mass, default, goes, spins, default, 0.05f, 0.3f, 1, 0.6f, 0.12f, uint.MaxValue, uint.MaxValue, true, false, false);

    /// <summary>A flat boat of boards with a load of straw, which lies on the dock's floor until water comes.</summary>
    private VoxelBody Barge()
    {
        const int wide = 20, high = 9, along = 44;
        uint[] cells = new uint[wide * high * along];
        for (int z = 0; z < along; z++)
            for (int y = 0; y < high; y++)
                for (int x = 0; x < wide; x++)
                {
                    // Its ends rise from the bottom.
                    int end = Math.Min(z, along - 1 - z);
                    bool hull = end >= Math.Max(0, 4 - y);
                    bool side = x < 1 || x >= wide - 1 || end - Math.Max(0, 4 - y) < 1;
                    bool load = x is > 3 and < 16 && z is > 12 and < 32 && y < 8;
                    Stuff of = !hull ? Stuff.None : y < 3 ? Stuff.Boards : side ? Stuff.Timber : load ? Stuff.Cloth : Stuff.None;
                    cells[x + wide * (y + high * z)] = (uint)of;
                }
        return engine.VoxelBodies.Create(new VoxelBodyCreateRequest(new(wide, high, along), Plan.Voxel, new Vector3(41.4f, Plan.Bed + 0.02f, 21.6f), cells));
    }

    private static IEnumerable<(Kind, Vector3, Vector3, float)> Lying()
    {
        static Vector3 On(float x, float up, float z) => new(x, Plan.Street + up + 0.01f, z);
        Vector3 crate = new(0.4f), small = new(0.3f), cask = new(0.32f, 0.45f, 0.32f), sack = new(0.35f, 0.16f, 0.22f);
        // The yard: before the warehouse, by the stalls and round the carts.
        foreach ((float x, float up, float z, float turn) in ((float, float, float, float)[])[(27.5f, 0.4f, 16.6f, 0.1f), (28.4f, 0.4f, 16.8f, 0.5f), (27.9f, 1.2f, 16.7f, 0.3f), (33.6f, 0.4f, 16.4f, 0.2f), (34.6f, 0.4f, 15.6f, 0.9f), (10.8f, 0.4f, 10.8f, 0.4f)])
            yield return (Kind.Crate, On(x, up, z), crate, turn);
        foreach ((float x, float z) in ((float, float)[])[(24.2f, 18.6f), (24.9f, 19.2f), (13.2f, 18.3f), (12.4f, 18.4f), (17.3f, 11), (22.4f, 7.6f), (35.6f, 17.3f)])
            yield return (Kind.Cask, On(x, 0.45f, z), cask, x);
        yield return (Kind.Cart, On(24.2f, 0.5f, 11.4f), new(0.7f, 0.45f, 1), 0.7f);
        yield return (Kind.Cart, On(31.2f, 0.5f, 9.8f), new(0.7f, 0.45f, 1), 2.2f);
        foreach ((float x, float z) in ((float, float)[])[(29.4f, 11.2f), (29.9f, 11.9f), (12.2f, 9.3f), (15.2f, 9.3f)]) yield return (Kind.Sack, On(x, x < 20 ? 1.05f : 0.17f, z), sack, x);
        // The tavern: casks behind the bar and in the cellar.
        foreach (float z in (float[])[28, 28.8f, 29.6f]) yield return (Kind.Cask, On(12.8f, 0.45f, z), cask, z);
        foreach ((float x, float z) in ((float, float)[])[(5.2f, 29.4f), (6, 29.5f), (6.8f, 29.4f), (11.6f, 21), (12.4f, 21), (11.9f, 21.8f)])
            yield return (Kind.Cask, new(x, Plan.Cellar + 0.46f, z), cask, x);
        yield return (Kind.Crate, new(9, Plan.Cellar + 0.31f, 21), small, 0.3f);
        yield return (Kind.Crate, new(8.8f, Plan.Cellar + 0.31f, 29.2f), small, 0.8f);
        // The dock's floor, and the warehouse's.
        foreach ((float x, float z) in ((float, float)[])[(39.6f, 26.4f), (40.4f, 27.2f), (45.6f, 21.2f), (45.4f, 27), (44.8f, 27.6f)]) yield return (Kind.Crate, new(x, Plan.Bed + 0.41f, z), crate, x);
        foreach ((float x, float z) in ((float, float)[])[(44.9f, 24.8f), (39.4f, 24.6f)]) yield return (Kind.Cask, new(x, Plan.Bed + 0.46f, z), cask, 0);
        foreach ((float x, float z) in ((float, float)[])[(28, 19.6f), (32, 19.2f), (31.8f, 23.6f)]) yield return (Kind.Crate, On(x, 0.31f, z), small, x);
    }
}
