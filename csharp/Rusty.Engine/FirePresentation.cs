using System;
using System.Collections.Generic;
using System.Linq;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>What <see cref="FirePresentation"/> draws a fire with.</summary>
public enum FirePart
{
    Flames,
    /// <summary>Sparks that fly up.</summary>
    Sparks,
    /// <summary>Glowing bits on what burns or has just burnt.</summary>
    Coals,
    /// <summary>The smoke over a fire in the open.</summary>
    Smoke,
    /// <summary>What water on a fire goes off as. In a room the place's own steam (<c>engine.Smoke</c>) hangs on after it.</summary>
    Steam,
}

/// <summary>
/// How a fire is to look: change what the game wants otherwise with <c>with</c>. The colours of what shines are linear, and
/// over 1 where bloom is to take them up.
/// </summary>
public sealed record FireLook
{
    /// <summary>
    /// Whether it burns under the sky: flames of a front lean on each other and stay by the ground, and its smoke is drawn,
    /// and its steam for as long as it is to be seen. Else those are the place's (<c>engine.Smoke</c>), and it burns in
    /// single flames.
    /// </summary>
    public bool Open { get; init; }

    /// <summary>What flames are: the share of light they hide is their alpha.</summary>
    public PresentationParticleColorKey[] Flames { get; init; } =
    [
        new(0, new(2, 0.8f, 0.2f, 0)), new(0.1f, new(2.5f, 0.85f, 0.14f, 0.75f)), new(0.5f, new(1.9f, 0.42f, 0.04f, 0.6f)), new(1, new(0.6f, 0.05f, 0.005f, 0)),
    ];

    public PresentationParticleColorKey[] Sparks { get; init; } = [new(0, new(7, 2.6f, 0.6f, 1)), new(0.6f, new(4, 0.9f, 0.1f, 1)), new(1, new(1, 0.1f, 0, 0))];

    public PresentationParticleColorKey[] Coals { get; init; } =
        [new(0, new(5, 1.3f, 0.15f, 1)), new(0.3f, new(2.4f, 0.4f, 0.03f, 1)), new(0.6f, new(3, 0.6f, 0.05f, 1)), new(1, new(0.3f, 0.02f, 0, 0))];

    /// <summary>The smoke in the open, lit by the scene.</summary>
    public PresentationParticleColorKey[] Smoke { get; init; } =
        [new(0, new(0.2f, 0.18f, 0.17f, 0)), new(0.25f, new(0.17f, 0.16f, 0.15f, 0.26f)), new(0.5f, new(0.24f, 0.23f, 0.23f, 0.18f)), new(1, new(0.34f, 0.33f, 0.33f, 0))];

    /// <summary>Steam as it goes off, lit by the scene.</summary>
    public PresentationParticleColorKey[] Steam { get; init; } =
        [new(0, new(0.9f, 0.9f, 0.9f, 0)), new(0.12f, new(0.9f, 0.9f, 0.9f, 0.4f)), new(0.5f, new(0.92f, 0.92f, 0.92f, 0.16f)), new(1, new(0.95f, 0.95f, 0.95f, 0))];

    /// <summary>How high flames stand and how many there are, against a wood or grass fire's; the same for sparks, smoke and steam.</summary>
    public float Height { get; init; } = 1;
    public float FlameAmount { get; init; } = 1;
    public float SparkAmount { get; init; } = 1;
    public float SmokeAmount { get; init; } = 1;
    public float SteamAmount { get; init; } = 1;

    /// <summary>
    /// Has the last word on all that is given off: a sprite of the game's own in place of the Engine's flame, another size,
    /// a signal.
    /// </summary>
    public Func<FirePart, PresentationParticleDescriptor, PresentationParticleDescriptor>? Vary { get; init; }

    /// <summary>
    /// The light of the fire: a lamp for what burns in each cell of a grid 1.6 metres wide, for the
    /// brightest <see cref="Lamps"/> of them, of which <see cref="ShadowedLamps"/> cast shadows. However much burns, there
    /// are no more. With none, it lights nothing.
    /// </summary>
    public int Lamps { get; init; } = 8;
    public int ShadowedLamps { get; init; } = 3;
    public Vector3 LampColour { get; init; } = new(1, 0.42f, 0.13f);
    /// <summary>What a lamp shines with at 60 kW of fire, which goes by the root of that, and the most it does.</summary>
    public float LampIntensity { get; init; } = 7;
    public float MostLampIntensity { get; init; } = 28;
    public float LampReach { get; init; } = 9;
    /// <summary>
    /// Its lamps, emitters and lists of particles' places take ids from here up, which the game's own are to stay below. Two
    /// fires drawn at once want ranges of their own.
    /// </summary>
    public ulong FirstId { get; init; } = 1UL << 40;

    /// <summary>
    /// The voxels flames go round: those of a session, which are <see cref="VoxelSize"/> metres wide. None, and they rise
    /// through what is over them.
    /// </summary>
    public SpatialSession? Session { get; init; }
    public float VoxelSize { get; init; }

    /// <summary>Whether something else is at a point that flames go round: glass, a hull.</summary>
    public Func<Vector3, bool>? Blocks { get; init; }
}

/// <summary>
/// Draws an <c>engine.Fire</c> from what burns in it: flames, sparks, coals and firelight, and smoke in the open. What it
/// costs grows with the fire only so far: indoors a few bursts hold many flames each, in the open one emitter gives flames
/// to all that burns, there are as many lamps for a field as for a room, and what burns is read less often the more it is.
/// Call <see cref="Update"/> once an update.
/// </summary>
public sealed class FirePresentation : IDisposable
{
    /// <summary>Metres within which what burns makes flames together, and has one lamp.</summary>
    private const float Hearth = 1.6f;
    private const float Step = 1f / 60, FlameSeconds = 0.8f;
    private const int MostSteps = 6, MostFed = 24, FlamesEach = 3, MostTongues = 64, CoalSteps = 30, PlaceSteps = 6;
    /// <summary>What burns is read again after a step for each so many of it.</summary>
    private const int ReadAStep = 3_000;
    /// <summary>In the open, how many of what burns are places for particles at once. More take turns, each time it is read.</summary>
    private const int MostPlaces = 8_192;
    private const float Fades = 5, FadesForAnother = 20, Keeps = 1.25f, LampWatts = 60_000, LeastLamp = 200, FlamesPerSecond = 14;
    /// <summary>
    /// Metres that the middle of what burns goes before its lamp follows, and that it follows it to. The middle is never
    /// still, and a lamp that moves has its whole shadow maps drawn again: three did, in each frame.
    /// </summary>
    private const float Strays = 0.25f, Arrives = 0.02f;
    // In the open, by two lists of places: one that gives everything as many flames, and one that goes by the watts.
    private const ulong ByCount = 0, ByWatts = 1, JustBurnt = 2, ByGrams = 3, FirstOwn = 4;
    private const float GramsAPuff = 4, GramsAPuffInside = 2, GlowsInside = 2.5f, HidesInside = 1.8f, MostSteamASecond = 3_600;
    private const uint MostFlames = 60_000, MostSparks = 8_000, MostPuffs = 16_000, CoalsEach = 2;
    private const float OpenFlames = 2.5f, FewestFlames = 120, SmallFireFlames = 30, MostSmallFireFlames = 2_400;
    private const float SparksAWatt = 1 / 5_000f, MostSparksASecond = 2_400, PuffsAWatt = 1 / 420_000f, MostPuffsASecond = 1_800;
    private static readonly PresentationParticleCollision Lands = new(0.01f, 0.2f, 0.3f, 8, 0.1f, PresentationParticleCollisionLimitBehavior.Kill);

    private readonly IEngineContext engine;
    private readonly Dictionary<(int, int, int), Lamp> lamps = [];
    private readonly Dictionary<(int, int, int), Heat> hearths = [];
    private readonly HashSet<(int, int, int)> lit = [];
    private readonly List<PresentationParticlePlace> ashes = [], damp = [];
    private readonly FollowingEmitter flames, sparks, puffs;
    private readonly ulong firstId;
    private readonly Random chance;
    // What burns, as it was last read. Indoors where each is and the watts of all up to it, in the open two lists of places.
    private int burning;
    private float all;
    private Vector3[] spots = [];
    private float[] upTo = [];
    private PresentationParticlePlace[] byCount = [], byWatts = [];
    private bool spread;
    private FireLook? readFor;
    private float sparksOwed, coalsOwed, steamOwed, waits;
    private int step, readAt, readLast, turn;
    private ulong seed, own = FirstOwn;
    private double time;

    /// <summary>Draws a fire until it is disposed. The same <paramref name="seed"/> and the same fire look the same.</summary>
    public FirePresentation(IEngineContext engine, Fire fire, FireLook? look = null, int seed = 1)
    {
        this.engine = engine;
        Fire = fire;
        Look = look ?? new();
        chance = new(seed);
        this.seed = (ulong)seed << 32;
        firstId = Look.FirstId;
        flames = new(engine, firstId);
        sparks = new(engine, firstId + 1);
        puffs = new(engine, firstId + 2);
    }

    public Fire Fire { get; }

    /// <summary>Changed at any time, it holds for what comes after.</summary>
    public FireLook Look { get; set; }

    /// <summary>Goes on by <paramref name="seconds"/> of game time and draws what burns now.</summary>
    public void Update(float seconds)
    {
        waits += seconds;
        int steps = Math.Min((int)(waits / Step + 0.01f), MostSteps);
        if (steps == 0) return;
        waits = Math.Clamp(waits - steps * Step, 0, Step);
        if (step >= readAt || !ReferenceEquals(readFor, Look)) Read();
        time += steps * Step;
        Shine(steps * Step);
        for (int at = 0; at < steps; at++) Burn();
    }

    /// <summary>Ground that has just burnt off glows for a while: say where it bared (<c>FireEvent.Bared</c>).</summary>
    public void Smoulder(Vector3 at) => ashes.Add(new() { Position = at, HalfWidth = 0.25f, Weight = 1 });

    /// <summary>Takes its lamps and emitters away. The fire is the product's.</summary>
    public void Dispose()
    {
        foreach (FollowingEmitter emitter in (FollowingEmitter[])[flames, sparks, puffs]) emitter.Dispose();
        foreach (ulong list in (ulong[])[ByCount, ByWatts, JustBurnt, ByGrams]) engine.Presentation.SetParticlePlaces(new(firstId + list, default));
        foreach (Lamp light in lamps.Values) light.Light.Dispose();
        lamps.Clear();
    }

    /// <summary>Sums up what burns by hearth, gives the hearths' lamps out anew, and keeps what the flames are drawn from.</summary>
    private void Read()
    {
        ReadOnlySpan<FireSpot> fires = engine.Fire.ReadBurning(Fire).Span;
        burning = fires.Length;
        float since = (step - readLast) * Step;
        readLast = step;
        readFor = Look;
        readAt = step + Math.Max(Look.Open ? PlaceSteps : 1, burning / ReadAStep);
        if (!Look.Open) (spots, upTo) = (Room(spots), Room(upTo));
        hearths.Clear();
        all = 0;
        // Neighbours in the list mostly are of one hearth.
        (int, int, int) cell = default;
        Heat? hearth = null;
        for (int at = 0; at < fires.Length; at++)
        {
            (Vector3 position, float watts) = (fires[at].Position, fires[at].Watts);
            (int, int, int) here = Cell(position);
            if (hearth is null || here != cell)
            {
                cell = here;
                if (!hearths.TryGetValue(cell, out hearth)) hearths.Add(cell, hearth = new());
            }
            hearth.Sum += position * watts;
            hearth.Watts += watts;
            all += watts;
            if (!Look.Open) (spots[at], upTo[at]) = (position, all);
        }
        foreach (Heat one in hearths.Values) one.Height = Height(one.Watts);
        // What has a lamp keeps it from what is hardly brighter.
        lit.Clear();
        lit.UnionWith(hearths.OrderByDescending(one => one.Value.Watts * (lamps.ContainsKey(one.Key) ? Keeps : 1)).Take(Math.Max(0, Look.Lamps)).Select(one => one.Key));
        Spread(Look.Open ? fires : default);
        Steam(since);
    }

    /// <summary>An array for all that burns: the one there is, if it is large enough.</summary>
    private T[] Room<T>(T[] had) => had.Length >= burning ? had : new T[burning + burning / 2];

    /// <summary>Water that dried since the last reading gives puffs by the gram, in one burst for all of it.</summary>
    private void Steam(float seconds)
    {
        ReadOnlySpan<FireSteam> steams = engine.Fire.ReadSteaming(Fire).Span;
        if (steams.IsEmpty) return;
        damp.Clear();
        foreach (FireSteam steam in steams)
        {
            damp.Add(new() { Position = steam.Position, HalfWidth = Look.Open ? 0.4f : 0.15f, Weight = steam.Steam });
            steamOwed += Look.SteamAmount * steam.Steam * seconds / (Look.Open ? GramsAPuff : GramsAPuffInside);
        }
        if (steamOwed < 1) return;
        engine.Presentation.SetParticlePlaces(new(firstId + ByGrams, damp.ToArray()));
        uint count = (uint)Math.Min(steamOwed, 1 + MostSteamASecond * seconds);
        Emit(FirePart.Steam, (Look.Open ? Wisps(count) : Hisses(count)) with { Places = firstId + ByGrams });
        steamOwed %= 1;
    }

    private void Burn()
    {
        step++;
        if (step % CoalSteps == 0 && ashes.Count > 0)
        {
            // One burst for all of it: what it has given birth to does not need the list any more.
            engine.Presentation.SetParticlePlaces(new(firstId + JustBurnt, ashes.ToArray()));
            Emit(FirePart.Coals, Coals(default, 0, (uint)ashes.Count * CoalsEach) with { Places = firstId + JustBurnt });
            ashes.Clear();
        }
        if (Look.Open || all <= 0) return;
        // A few flames on everything that burns, and more on a small fire.
        float births = Look.FlameAmount * Math.Max(burning * FlamesEach * Step / FlameSeconds, Math.Min(40, 2 + burning / 2));
        if (births > 0)
        {
            int fed = Math.Min(MostFed, 2 + burning / 2);
            uint tongues = (uint)Math.Clamp(births / fed, 1, MostTongues);
            float wide = Math.Min(0.2f, 0.05f + 0.05f * (tongues - 1));
            for (int at = 0; at < fed; at++)
            {
                Vector3 spot = Draw();
                Rise(spot, hearths[Cell(spot)].Height, tongues, new(wide, 0.04f, wide));
            }
        }
        Often(ref sparksOwed, Look.SparkAmount * all / 300_000, 1, 1, count => Emit(FirePart.Sparks, Sparks(Draw(), count)));
        Often(ref coalsOwed, burning / 1200f, 6, 2, count => Emit(FirePart.Coals, Coals(Draw(), 0.07f + 0.02f * count, count)));
    }

    /// <summary>Flames, sparks and smoke for a fire in the open, however wide it is.</summary>
    private void Spread(ReadOnlySpan<FireSpot> fires)
    {
        if (fires.Length == 0 && !spread) return;
        const float half = 0.3f;
        spread = fires.Length > 0;
        if (spread && byCount.Length == 0) (byCount, byWatts) = (new PresentationParticlePlace[MostPlaces], new PresentationParticlePlace[MostPlaces]);
        (int, int, int) cell = default;
        float height = 0;
        int every = (fires.Length + MostPlaces - 1) / MostPlaces, places = 0;
        for (int at = every > 1 ? turn++ % every : 0; at < fires.Length; at += every)
        {
            Vector3 position = fires[at].Position;
            (int, int, int) here = Cell(position);
            if (places == 0 || here != cell) (cell, height) = (here, hearths[here].Height);
            // Flames stand as high as what burns about them makes them; sparks and smoke are as large everywhere.
            byCount[places] = new() { Position = position, HalfWidth = half, Weight = 1, Scale = height };
            byWatts[places++] = new() { Position = position, HalfWidth = half, Weight = fires[at].Watts };
        }
        engine.Presentation.SetParticlePlaces(new(firstId + ByCount, byCount.AsMemory(0, places)));
        engine.Presentation.SetParticlePlaces(new(firstId + ByWatts, byWatts.AsMemory(0, places)));
        float watts = spread ? all : 0;
        flames.Give(Look, Look.FlameAmount * Math.Max(fires.Length * OpenFlames, spread ? Math.Min(MostSmallFireFlames, FewestFlames + fires.Length * SmallFireFlames) : 0),
            () => Vary(FirePart.Flames, Sheet()));
        sparks.Give(Look, Look.SparkAmount * Math.Min(MostSparksASecond, watts * SparksAWatt),
            () => Vary(FirePart.Sparks, Sparks(default, 0) with { Places = firstId + ByWatts, MaxParticles = MostSparks }));
        puffs.Give(Look, Look.SmokeAmount * Math.Min(MostPuffsASecond, watts * PuffsAWatt),
            () => Vary(FirePart.Smoke, Puffs() with { Places = firstId + ByWatts, MaxParticles = MostPuffs }));
    }

    private static (int, int, int) Cell(Vector3 at) => ((int)MathF.Floor(at.X / Hearth), (int)MathF.Floor(at.Y / Hearth), (int)MathF.Floor(at.Z / Hearth));

    /// <summary>Adds up a share of one a step, and every few steps hands out what came together in a few lots.</summary>
    private void Often(ref float came, float share, int every, int most, Action<uint> how)
    {
        const float mostShare = 40, mostLot = 64;
        came += Math.Min(share, mostShare);
        if (step % every != 0) return;
        int lots = Math.Min((int)came, most);
        if (lots == 0) return;
        uint each = (uint)Math.Min(came / lots, mostLot);
        for (int at = 0; at < lots; at++) how(each);
        came = Math.Min(came - lots * each, 1);
    }

    /// <summary>Where something burns, more likely the more watts it has.</summary>
    private Vector3 Draw()
    {
        int at = Array.BinarySearch(upTo, 0, burning, chance.NextSingle() * all);
        return spots[Math.Min(at < 0 ? ~at : at, burning - 1)];
    }

    /// <summary>Flames stand as high as what burns about them together makes them.</summary>
    private float Height(float watts) => Look.Height * Math.Clamp(0.235f * MathF.Pow(watts / 1000, 0.4f), 0.3f, 2.6f);

    /// <summary>How far it is free from a point along a way, up to a distance.</summary>
    private float Free(Vector3 from, Vector3 way, float far)
    {
        if (Look.Session is { } session)
        {
            SpatialHit hit = engine.Spatial.PickVoxel(new(session, from, way, far));
            if (hit.Present) far = Math.Min(far, (float)hit.Distance);
        }
        const float look = 0.1f;
        if (Look.Blocks is { } blocks)
            for (float at = look; at < far; at += look)
                if (blocks(from + way * at)) return at;
        return far;
    }

    private void Rise(Vector3 from, float height, uint tongues, Vector3 half)
    {
        // Out of what burns itself.
        Vector3 over = from + new Vector3(0, Look.VoxelSize * 0.51f, 0);
        float free = Math.Max(0.15f, Free(over, Vector3.UnitY, height));
        float life = 0.35f + 0.22f * height, speed = free / life, size = 0.16f + 0.2f * height;
        // What a ceiling keeps from rising runs along under it, as far as the walls.
        Vector3 aside = default;
        float along = chance.NextSingle() * MathF.Tau, reach = (height - free) * 0.7f * chance.NextSingle();
        if (reach > 0)
        {
            Vector3 way = new(MathF.Cos(along), 0, MathF.Sin(along));
            float clear = Free(over + new Vector3(0, free * 0.8f, 0), way, reach + size / 2);
            aside = way * (Math.Clamp(clear - size / 2, 0, reach) / life);
        }
        const float sway = 0.12f;
        Emit(FirePart.Flames, Flames("engine.fire.flames", from, tongues) with
        {
            LifetimeMinSeconds = life * 0.7f,
            LifetimeMaxSeconds = life * 1.3f,
            VelocityMin = aside + new Vector3(-sway, speed * 0.7f, -sway),
            VelocityMax = aside + new Vector3(sway, speed * 1.2f, sway),
            Acceleration = new(0, speed, 0),
            SoftnessMetres = 0.12f,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * 0.7f), new(0.35f, size * 1.3f), new(1, size * 0.6f) },
            Motion = new()
            {
                SpawnHalfExtents = half, Drag = 1, Wind = 0.75f, Turbulence = 0.35f + 0.25f * height, TurbulenceMetres = 0.5f + 0.4f * height,
                SizeSpread = 0.45f, ShadeSpread = 0.3f,
            },
        });
    }

    private PresentationParticleDescriptor Flames(string name, Vector3 at, uint count) => Burst(name, at, PresentationParticleVisual.Flame, count) with
    {
        Blend = PresentationParticleBlendMode.Alpha,
        FlipbookFramesPerSecond = FlamesPerSecond,
        ColorCurve = Look.Flames,
    };

    /// <summary>
    /// Grass burns in a sheet: large flames that lean on each other and hardly leave the ground. These are a metre high, and
    /// each place says how much more or less its own are.
    /// </summary>
    private PresentationParticleDescriptor Sheet()
    {
        const float life = 0.57f, speed = 0.44f, size = 0.75f, sway = 0.12f;
        return Flames("engine.fire.sheet", default, 0) with
        {
            Anchor = new() { Kind = PresentationAnchorKind.World, Offset = new(0, size * 0.25f, 0) },
            Places = firstId + ByCount,
            ScaledByPlaces = true,
            MaxParticles = MostFlames,
            LifetimeMinSeconds = life * 0.7f,
            LifetimeMaxSeconds = life * 1.3f,
            VelocityMin = new(-sway, speed * 0.7f, -sway),
            VelocityMax = new(sway, speed * 1.2f, sway),
            Acceleration = new(0, speed, 0),
            SoftnessMetres = 0.3f,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * 0.7f), new(0.35f, size * 1.3f), new(1, size * 0.6f) },
            Motion = new()
            {
                SpawnHalfExtents = new(0.1f, 0.04f, 0.1f), Drag = 1, Wind = 0.75f, Turbulence = 0.6f, TurbulenceMetres = 0.9f,
                SizeSpread = 0.55f, ShadeSpread = 0.3f,
            },
        };
    }

    private PresentationParticleDescriptor Coals(Vector3 at, float half, uint count) => Burst("engine.fire.coals", at, PresentationParticleVisual.Glow, count) with
    {
        LifetimeMinSeconds = 2,
        LifetimeMaxSeconds = 9,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.05f), new(1, 0.02f) },
        ColorCurve = Look.Coals,
        Motion = new() { SpawnHalfExtents = new(half, 0.02f, half), SizeSpread = 0.6f, ShadeSpread = 0.7f },
    };

    private PresentationParticleDescriptor Puffs() => Burst("engine.fire.smoke", default, PresentationParticleVisual.Puff, 0) with
    {
        Anchor = new() { Kind = PresentationAnchorKind.World, Offset = new(0, 1.6f, 0) },
        Blend = PresentationParticleBlendMode.Alpha,
        Lit = true,
        LifetimeMinSeconds = 5,
        LifetimeMaxSeconds = 12,
        VelocityMin = new(-0.3f, 1.5f, -0.3f),
        VelocityMax = new(0.3f, 3, 0.3f),
        Acceleration = new(0, 1.4f, 0),
        SoftnessMetres = 1,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 1.4f), new(0.3f, 4.5f), new(1, 11) },
        ColorCurve = Look.Smoke,
        Motion = new()
        {
            SpawnHalfExtents = new(0.8f, 0.3f, 0.8f), Drag = 0.8f, Wind = 1, Turbulence = 0.9f, TurbulenceMetres = 4, Turned = true,
            SpinMinDegreesPerSecond = -14, SpinMaxDegreesPerSecond = 14, SizeSpread = 0.4f, ShadeSpread = 0.4f,
        },
    };

    private PresentationParticleDescriptor Wisps(uint count) => Burst("engine.fire.steam", default, PresentationParticleVisual.Puff, count) with
    {
        Blend = PresentationParticleBlendMode.Alpha,
        Lit = true,
        LifetimeMinSeconds = 1.2f,
        LifetimeMaxSeconds = 3.5f,
        VelocityMin = new(-0.5f, 0.8f, -0.5f),
        VelocityMax = new(0.5f, 2.2f, 0.5f),
        Acceleration = new(0, 0.6f, 0),
        SoftnessMetres = 0.5f,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.4f), new(0.3f, 1.3f), new(1, 2.8f) },
        ColorCurve = Look.Steam,
        Motion = new()
        {
            SpawnHalfExtents = new(0.3f, 0.1f, 0.3f), Drag = 0.8f, Wind = 1, Turbulence = 0.8f, TurbulenceMetres = 1.5f, Turned = true,
            SpinMinDegreesPerSecond = -25, SpinMaxDegreesPerSecond = 25, SizeSpread = 0.4f, ShadeSpread = 0.1f,
        },
    };

    /// <summary>In a room they shoot off what is hot, and are gone within seconds: from there on it is the place's.</summary>
    private PresentationParticleDescriptor Hisses(uint count) => Wisps(count) with
    {
        // Firelight goes back and forth in it: as thin and dim as in the open, nobody would see it.
        ColorCurve = Look.Steam.Select(key => key with { Color = new(key.Color.R * GlowsInside, key.Color.G * GlowsInside, key.Color.B * GlowsInside, Math.Min(1, key.Color.A * HidesInside)) }).ToArray(),
        LifetimeMinSeconds = 0.7f,
        LifetimeMaxSeconds = 1.8f,
        VelocityMin = new(-3, 0.2f, -3),
        VelocityMax = new(3, 1.8f, 3),
        Acceleration = new(0, 0.8f, 0),
        SoftnessMetres = 0.2f,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.15f), new(0.3f, 0.6f), new(1, 1.3f) },
        Motion = new()
        {
            SpawnHalfExtents = new(0.05f), Drag = 2.5f, Turbulence = 0.9f, TurbulenceMetres = 0.6f, Turned = true,
            SpinMinDegreesPerSecond = -60, SpinMaxDegreesPerSecond = 60, SizeSpread = 0.5f, ShadeSpread = 0.15f,
        },
    };

    private PresentationParticleDescriptor Sparks(Vector3 at, uint count) => Burst("engine.fire.sparks", at, PresentationParticleVisual.Glow, count) with
    {
        LifetimeMinSeconds = 1,
        LifetimeMaxSeconds = 4.5f,
        VelocityMin = new(-0.6f, 0.8f, -0.6f),
        VelocityMax = new(0.6f, 3.4f, 0.6f),
        Acceleration = new(0, 2.6f, 0),
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.034f), new(0.7f, 0.024f), new(1, 0.008f) },
        ColorCurve = Look.Sparks,
        MeetsWorld = true,
        Collision = Lands,
        Motion = new()
        {
            SpawnHalfExtents = new(0.2f + 0.03f * count, 0.1f, 0.2f + 0.03f * count), Drag = 1.6f, Wind = 0.9f, Turbulence = 1.5f, TurbulenceMetres = 0.8f,
            Facing = PresentationParticleFacing.Velocity, StretchSeconds = 0.014f, SizeSpread = 0.6f, ShadeSpread = 0.7f,
        },
    };

    private PresentationParticleDescriptor Burst(string name, Vector3 at, PresentationParticleVisual visual, uint count) => new()
    {
        SignalId = name,
        Visible = true,
        Anchor = new() { Kind = PresentationAnchorKind.World, Position = at },
        Visual = visual,
        SizeMode = PresentationParticleSizeMode.World,
        Blend = PresentationParticleBlendMode.Additive,
        BurstCount = count,
        MaxParticles = count,
        Seed = seed++,
    };

    private void Emit(FirePart part, PresentationParticleDescriptor burst) =>
        engine.Presentation.EmitParticles(Vary(part, burst));

    private PresentationParticleDescriptor Vary(FirePart part, PresentationParticleDescriptor what) => Look.Vary?.Invoke(part, what) ?? what;

    /// <summary>What burns in a cell of a coarse grid: its places by their watts, those together, and how high its flames stand.</summary>
    private sealed class Heat
    {
        public Vector3 Sum;
        public float Watts, Height;
    }

    private readonly record struct Lamp(ulong Id, Light Light, Vector3 At, float Watts, bool Goes = false, bool Shadows = false);

    /// <summary>
    /// One lamp for what burns in each cell of a coarse grid, the brightest of them, which follow it smoothly. A lamp that
    /// goes out counts until it is dark: it goes over to what now burns beside it, and what burns elsewhere waits for it.
    /// </summary>
    private void Shine(float seconds)
    {
        int most = Math.Max(0, Look.Lamps);
        foreach (((int, int, int) cell, Lamp dark) in lamps.OrderBy(light => lit.Contains(light.Key)).ThenBy(light => light.Value.Watts).Take(lamps.Count - most).ToArray())
        {
            dark.Light.Dispose();
            lamps.Remove(cell);
        }
        bool wait = false;
        foreach ((int, int, int) cell in lit.Where(cell => !lamps.ContainsKey(cell)).ToArray())
        {
            Vector3 at = hearths[cell].Sum / hearths[cell].Watts;
            KeyValuePair<(int, int, int), Lamp>[] beside = [.. lamps.Where(light => !lit.Contains(light.Key) && Vector3.Distance(light.Value.At, at) < Hearth * 2).OrderBy(light => Vector3.Distance(light.Value.At, at)).Take(1)];
            if (beside.Length > 0)
            {
                lamps.Remove(beside[0].Key);
                lamps[cell] = beside[0].Value;
            }
            else if (lamps.Count < most)
            {
                ulong id = firstId + own++;
                lamps[cell] = new(id, engine.Graphics.CreateLight(new(id, false, 0, Shining(at, 0, 0, false))), at, 0);
            }
            else wait = true;
        }
        float follow = 1 - MathF.Exp(-Fades * seconds), leave = wait ? 1 - MathF.Exp(-FadesForAnother * seconds) : follow;
        (int, int, int)[] shadowed = [.. lamps.OrderByDescending(light => light.Value.Watts * (light.Value.Shadows ? Keeps : 1)).Take(Look.ShadowedLamps).Select(light => light.Key)];
        foreach (((int, int, int) cell, Lamp was) in lamps.ToArray())
        {
            Heat? hearth = lit.Contains(cell) ? hearths[cell] : null;
            float wanted = hearth?.Watts ?? 0;
            float now = was.Watts + (wanted - was.Watts) * (wanted > 0 ? follow : leave);
            if (wanted == 0 && now < LeastLamp) { was.Light.Dispose(); lamps.Remove(cell); continue; }
            Vector3 middle = wanted > 0 ? hearth!.Sum / wanted : was.At;
            bool goes = Vector3.Distance(was.At, middle) > (was.Goes ? Arrives : Strays), shadows = shadowed.Contains(cell);
            Vector3 there = goes ? Vector3.Lerp(was.At, middle, follow) : was.At;
            lamps[cell] = was with { At = there, Watts = now, Goes = goes, Shadows = shadows };
            engine.Graphics.UpdateLight(new(was.Light, new(was.Id, false, 0, Shining(there, now, (was.Id - firstId) * 1.7, shadows))));
        }
    }

    private LightDescriptor Shining(Vector3 at, float watts, double phase, bool shadows)
    {
        float flicker = 1 + 0.16f * (float)(Math.Sin(time * 11 + phase) + 0.6 * Math.Sin(time * 27 + phase * 3)) / 1.6f;
        return new(LightKind.Point, Look.LampColour, Math.Min(Look.MostLampIntensity, Look.LampIntensity * MathF.Sqrt(watts / LampWatts)) * flicker, watts > 0, at + new Vector3(0, 0.25f, 0), -Vector3.UnitY,
            true, Look.LampReach, 2, 0, 0, shadows ? LightShadowIntent.Requested : LightShadowIntent.Disabled);
    }
}
