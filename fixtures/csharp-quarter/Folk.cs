using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>How somebody is.</summary>
internal enum Mood { Calm, Flees, Thrown, Lies, Swims, Out }

/// <summary>
/// The hundred who live there. The crowd walks them; what they are after, what frightens them and which way out they take is
/// here. They keep away from smoke, fire and deep water, which the ways through the quarter are told of.
/// </summary>
internal sealed class Folk : IDisposable
{
    private const ulong Grid = 1, FirstPerson = 500_000;
    private const float Cell = 0.25f, Radius = 0.3f, Height = 1.75f, StepHeight = 0.32f, Drop = 3;
    private const float RunSpeed = 3.4f, SenseEvery = 0.25f, MapEvery = 0.2f, RemapEvery = 1.5f;
    /// <summary>What frightens: grams of smoke in a cubic metre at the head, watts a square metre at the chest, metres of water, pascals. And how loud a bang is that everyone runs from, and one that half of them do.</summary>
    private const float SmokeFear = 0.25f, GlareFear = 700, WaterFear = 0.3f, BlastFear = 400, Shout = 5, Terrifies = 0.8f, Startles = 0.25f;
    /// <summary>A wind that takes somebody off their feet, in metres a second.</summary>
    private const float Topples = 14, SwimLeans = 0.35f;
    /// <summary>Deeper than this one swims, as fast as this, with so much of one's height under water. Who wades is slower.</summary>
    private const float SwimDepth = 1.2f, SwimPace = 0.9f, Sinks = 1.4f, WadeSlows = 0.5f;
    private const float Volume = 0.07f, Shows = 0.65f, Mass = 75, Throws = 2.2f, MostThrow = 9;
    private const float OutWithin = 1.6f, CalmsAfter = 25;
    private const string Producer = "generate-people.py", Licence = "CC0-1.0";
    private const float WalkPace = 1.28f, RunPace = 3.4f, Moving = 0.15f, Runs = 2.2f, Fade = 0.22f, Smooth = 8;
    private static readonly string[] Names = ["farmer", "maid", "monk", "merchant", "weaver", "guard"];

    /// <summary>Where they are about, how many of a hundred, and how high its floor is.</summary>
    private static readonly (Box Where, int Share)[] Abouts =
    [
        (Plan.Yard, 40), (Box.Of(4.5f, 3, 20, 13, 5, 30), 17), (Box.Of(4, 6, 20, 12, 8, 24.5f), 3), (Box.Of(5, 0.5f, 21, 13, 2.5f, 29.5f), 2), (Box.Of(15, 3, 21, 22, 5, 29), 5),
        (Box.Of(27, 3, 19, 35, 5, 30), 9), (Box.Of(23, 3, 1.2f, 33.5f, 5, 6), 5), (Box.Of(37.2f, 3, 9, 46, 5, 12.3f), 4), (Box.Of(4, 12, 4, 8, 14, 8), 3), (Box.Of(3, 3, 37.9f, 45, 5, 39.4f), 8), (Box.Of(37.2f, 3, 14, 47, 5, 18.5f), 4),
    ];

    private sealed class Person
    {
        public required ulong Id;
        public required int Name, About;
        public required float Size, Pace;
        public required AnimationInstance Figure;
        public Mood Mood;
        public Vector3 Feet, Flies;
        public bool Wades;
        public List<Vector3> Ashore = [];
        public float Yaw, Busy, Since, Going, Rate;
        public string Clip = "";
        public int Exit;
        public CrowdState State;
        public readonly BlastExposure Exposure = new();
        public CrowdBody Body => new CrowdBody(Id, Feet, Yaw) with { Speed = Pace, Radius = 0.28f, Height = 1.75f * Size };
    }

    private readonly IEngineContext engine;
    private readonly Quarter quarter;
    private readonly Clock clock;
    private readonly Danger danger;
    private readonly Crowd crowd;
    private readonly RenderResource clips;
    private readonly RenderResource[] bodies;
    private readonly Appearance[] looks;
    private readonly List<Person> people = [];
    private readonly List<CrowdGoal> goals = [];
    private readonly List<CrowdBody> changed = [];
    private readonly List<(Person Who, float In)> startled = [];
    private readonly Random chance = new(12502);
    private float sinceSense, sinceMap, sinceMapped;
    private ulong mapped;

    public Folk(IEngineContext engine, Quarter quarter, Shown shown, Clock clock, int count)
    {
        (this.engine, this.quarter, this.clock) = (engine, quarter, clock);
        clips = engine.Animation.OpenAnimationClipPack(new("clips.glb"));
        bodies = Array.ConvertAll(Names, name => engine.Animation.OpenAnimatedMesh(new(name + ".glb")));
        looks = Array.ConvertAll(bodies, body =>
        {
            engine.Animation.AssociateAnimationClipPackByJointNames(new(body, clips, Producer, Licence));
            return engine.Animation.CreateAnimatedMeshAppearance(new(body));
        });
        Derive(false);
        mapped = quarter.Changed;
        danger = new(engine, quarter, Grid, Cell);
        crowd = engine.Crowd.Create(quarter.Session);
        List<(int About, int Name, Vector3 At)> come = [];
        for (int at = 0; at < count; at++)
        {
            int about = Share(at * 100 / Math.Max(count, 1));
            if (Free(Abouts[about].Where) is { } place) come.Add((about, chance.Next(Names.Length), place));
        }
        // A figure needs its fact before its instance.
        ulong id = FirstPerson;
        foreach ((_, int name, Vector3 place) in come) shown.Put(id++, looks[name], place, Vector3.One);
        shown.Send();
        id = FirstPerson;
        foreach ((int about, int name, Vector3 place) in come)
        {
            Person person = new()
            {
                Id = id, About = about, Name = name, Size = 0.93f + 0.12f * chance.NextSingle(), Pace = 1 + 0.5f * chance.NextSingle(), Feet = place, Yaw = chance.NextSingle() * MathF.Tau,
                Busy = chance.NextSingle() * 8, Figure = engine.Animation.CreateInstance(new(looks[name], id++)),
            };
            people.Add(person);
            changed.Add(person.Body);
        }
        Tell();
    }

    public CollisionNavigationReplaceReceipt Navigation => engine.Spatial.ReadCollisionNavigation(new(quarter.Session, Grid)).Installed;
    public bool Drops { get; set; } = true;
    public CrowdReadout Readout { get; private set; }
    public int Count => people.Count;
    public Danger Danger => danger;
    public int How(Mood mood) => people.Count(person => person.Mood == mood);
    /// <summary>How many got out by each exit.</summary>
    public int[] By { get; } = new int[Plan.Exits.Length];
    public IEnumerable<Vector3> Near(Vector3 at, float within) => people.Where(person => person.Mood != Mood.Out && Vector3.DistanceSquared(person.Feet, at) < within * within).Select(person => person.Feet);

    /// <summary>Those still there, for whoever looks for what holds them up.</summary>
    public string Left(int most) => string.Join("\n", people.Where(person => person.Mood != Mood.Out).Take(most).Select(person => $"{person.Id} {Names[person.Name]} {person.Mood} {person.State} at {person.Feet} to {Plan.Exits[person.Exit].Name}"));

    /// <summary>The player, whom they go round.</summary>
    public void Meet(Vector3? feet, float yaw)
    {
        const ulong player = 1;
        if (feet is not { } at)
        {
            if (met) engine.Crowd.Remove(crowd, player);
            met = false;
            return;
        }
        if (!met) engine.Crowd.SetBody(crowd, new CrowdBody(player, at, yaw) with { Mover = CrowdMover.Product });
        met = true;
        engine.Crowd.Place(crowd, player, at, Vector3.Zero, yaw);
    }

    private bool met;

    public void Step(float seconds)
    {
        Readout = engine.Crowd.Read(crowd);
        Dictionary<ulong, CrowdWalker> walkers = [];
        foreach (CrowdWalker walker in engine.Crowd.ReadWalkers(crowd).Span) walkers[walker.Id] = walker;
        bool blows = !engine.Blast.Read(quarter.Blast).AtRest;
        Startle(seconds);
        foreach (Person person in people)
        {
            if (person.Mood == Mood.Out) continue;
            person.Since += seconds;
            if (blows) Feel(person, seconds);
            if (person.Mood == Mood.Thrown) { Fly(person, seconds); continue; }
            if (person.Mood == Mood.Swims) { Swim(person, seconds); continue; }
            if (person.Mood == Mood.Lies)
            {
                if (person.Since < person.Busy) continue;
                changed.Add(person.Body with { Speed = RunSpeed, Room = 0.05f, Leaps = Drops });
                Flee(person);
                continue;
            }
            if (!walkers.TryGetValue(person.Id, out CrowdWalker walker)) continue;
            float pace = new Vector2(walker.Velocity.X, walker.Velocity.Z).Length();
            (person.Feet, person.Yaw, person.State) = (walker.Position, walker.YawRadians, walker.State);
            person.Going += (pace - person.Going) * Math.Min(1, Smooth * seconds);
            if (person.Mood == Mood.Flees) Run(person);
            else if (walker.State is not (CrowdState.Walks or CrowdState.Waits) && (person.Busy -= seconds) <= 0) Wander(person);
        }
        if ((sinceSense += seconds) >= SenseEvery)
        {
            sinceSense = 0;
            clock.Time("- sense", Sense);
        }
        if ((sinceMap += seconds) >= MapEvery && How(Mood.Out) < people.Count)
        {
            sinceMap = 0;
            clock.Time("- danger", danger.Read);
        }
        if ((sinceMapped += seconds) >= RemapEvery && mapped != quarter.Changed)
        {
            // Holes in walls and floors are ways, and rubble is none.
            (sinceMapped, mapped) = (0, quarter.Changed);
            clock.Time("- ways", () => Derive(true));
        }
        Tell();
    }

    public void Show(Shown shown)
    {
        foreach (Person person in people)
        {
            if (person.Mood == Mood.Out) continue;
            // The figures face +z; a yaw of 0 looks along -z.
            Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI - person.Yaw);
            float lies = person.Mood == Mood.Lies ? Math.Min(1, Math.Min(person.Since * 4, (person.Busy - person.Since) * 1.5f)) : person.Mood == Mood.Thrown ? Math.Min(1, person.Since * 3) : 0;
            if (person.Mood == Mood.Swims) turn *= Quaternion.CreateFromAxisAngle(Vector3.UnitX, SwimLeans);
            if (lies > 0) turn *= Quaternion.CreateFromAxisAngle(Vector3.UnitX, -lies * MathF.PI / 2);
            shown.Put(person.Id, looks[person.Name], new Transform(person.Feet + new Vector3(0, 0.12f * lies, 0), turn, new(person.Size)));
            Play(person);
        }
    }

    public void Dispose()
    {
        crowd.Dispose();
        foreach (Person person in people) person.Figure.Dispose();
        foreach (Appearance look in looks) look.Dispose();
        foreach (RenderResource body in bodies) body.Dispose();
        clips.Dispose();
    }

    /// <summary>What each of them sees, breathes and stands in, and whom they hear.</summary>
    private void Sense()
    {
        Person[] there = [.. people.Where(person => person.Mood is Mood.Calm or Mood.Flees)];
        if (there.Length == 0) return;
        ReadOnlySpan<SmokeSample> smoke = engine.Smoke.Sample(new(quarter.Place, there.Select(person => person.Feet + new Vector3(0, 1.6f, 0)).ToArray())).Span;
        ReadOnlySpan<FireSample> fire = engine.Fire.Sample(new(quarter.Fire, there.Select(person => person.Feet + new Vector3(0, 1.1f, 0)).ToArray())).Span;
        ReadOnlySpan<PlaceWaterSample> water = engine.PlaceWater.Sample(new(quarter.Place, there.Select(person => person.Feet + new Vector3(0, 0.05f, 0)).ToArray())).Span;
        Vector3[] shouting = [.. there.Where(person => person.Mood == Mood.Flees && person.Since < 3).Select(person => person.Feet)];
        for (int at = 0; at < there.Length; at++)
        {
            Person person = there[at];
            if (water[at].Wet && water[at].Depth > SwimDepth)
            {
                Dip(person, water[at].Surface);
                continue;
            }
            bool wades = water[at].Wet && water[at].Depth > WaterFear;
            if (wades != person.Wades)
            {
                person.Wades = wades;
                changed.Add(person.Body with { Speed = (person.Mood == Mood.Flees ? RunSpeed : person.Pace) * (wades ? WadeSlows : 1), Room = 0.05f, Leaps = Drops && person.Mood == Mood.Flees });
            }
            bool afraid = smoke[at].Smoke > SmokeFear || fire[at].Glare > GlareFear || fire[at].Burning || water[at].Wet && water[at].Depth > WaterFear;
            if (person.Mood == Mood.Flees)
            {
                if (afraid) person.Busy = 0;
                continue;
            }
            // One in three who hears another run runs too, each time.
            if (afraid || shouting.Any(from => Vector3.DistanceSquared(from, person.Feet) < Shout * Shout) && chance.Next(3) == 0) Flee(person);
        }
    }

    /// <summary>Who hears a bang loud runs, and half of those who hear it fainter, behind walls or farther off, once it has come to them.</summary>
    public void Hear(Vector3 at, float kilograms)
    {
        Person[] calm = [.. people.Where(person => person.Mood == Mood.Calm)];
        ReadOnlySpan<BlastHeard> heard = engine.Blast.Hear(quarter.Blast, at, kilograms, Array.ConvertAll(calm, person => person.Feet + new Vector3(0, person.Size * Height, 0))).Span;
        for (int each = 0; each < calm.Length; each++)
            if (heard[each].Loudness > Terrifies || heard[each].Loudness > Startles && chance.Next(2) == 0) startled.Add((calm[each], heard[each].Seconds));
    }

    private void Startle(float seconds)
    {
        for (int at = startled.Count - 1; at >= 0; at--)
        {
            (Person who, float late) = startled[at];
            startled[at] = (who, late - seconds);
            if (late > seconds) continue;
            startled.RemoveAt(at);
            if (who.Mood == Mood.Calm) Flee(who);
        }
    }

    /// <summary>Everybody runs.</summary>
    public void Alarm()
    {
        foreach (Person person in people)
            if (person.Mood == Mood.Calm) Flee(person);
    }

    private void Feel(Person person, float seconds)
    {
        person.Exposure.Step(engine.Blast, quarter.Blast, person.Feet + new Vector3(0, 1, 0));
        Vector3 push = person.Exposure.Push(Volume, Shows) * (Throws / Mass);
        if (person.Mood == Mood.Thrown) person.Flies += push;
        else if (person.Exposure.Here.Came && person.Exposure.Here.Gust > Topples && person.Mood is not (Mood.Lies or Mood.Swims))
        {
            engine.Crowd.Remove(crowd, person.Id);
            (person.Mood, person.Since) = (Mood.Thrown, 0);
            Vector3 along = person.Exposure.Here.Wind.LengthSquared() > 1 ? Vector3.Normalize(person.Exposure.Here.Wind) : person.Exposure.Here.Direction;
            person.Flies = along * Math.Min(MostThrow, person.Exposure.Here.Gust * 0.12f) + new Vector3(0, 2, 0);
            person.Yaw = MathF.Atan2(-along.X, along.Z);
        }
        if (person.Exposure.TryTake(out BlastHit hit) && hit.Peak > BlastFear && person.Mood == Mood.Calm) Flee(person);
        _ = seconds;
    }

    /// <summary>Through the air and along the ground, until something stops them.</summary>
    private void Fly(Person person, float seconds)
    {
        const float gravity = 9.81f, slides = 5;
        person.Flies = Vector3.Clamp(person.Flies, new(-MostThrow), new(MostThrow));
        person.Flies.Y -= gravity * seconds;
        Vector3 to = person.Feet + person.Flies * seconds;
        if (Solid(new(to.X, person.Feet.Y + 0.4f, person.Feet.Z))) (person.Flies.X, to.X) = (0, person.Feet.X);
        if (Solid(new(to.X, person.Feet.Y + 0.4f, to.Z))) (person.Flies.Z, to.Z) = (0, person.Feet.Z);
        bool down = Solid(to);
        if (down)
        {
            to.Y = (MathF.Floor(to.Y / Plan.Voxel) + 1) * Plan.Voxel;
            float keeps = Math.Max(0, 1 - slides * seconds);
            person.Flies = new(person.Flies.X * keeps, 0, person.Flies.Z * keeps);
        }
        person.Feet = to;
        PlaceWaterSample water = engine.PlaceWater.Sample(quarter.Place, to);
        if (water.Wet && water.Depth > SwimDepth)
        {
            Dip(person, water.Surface);
            return;
        }
        if (!down || new Vector2(person.Flies.X, person.Flies.Z).Length() > 0.6f) return;
        (person.Mood, person.Since, person.Busy) = (Mood.Lies, 0, 1.5f + 4 * chance.NextSingle());
    }

    /// <summary>Somebody whom the water is too deep for leaves the crowd, which knows none.</summary>
    private void Dip(Person person, float surface)
    {
        engine.Crowd.Remove(crowd, person.Id);
        (person.Mood, person.Since, person.Going) = (Mood.Swims, 0, SwimPace);
        person.Feet.Y = surface - Sinks;
        person.Ashore = Ashore(person.Feet, surface);
    }

    /// <summary>Swims to the nearest place where one can climb out, and is up on the water meanwhile.</summary>
    private void Swim(Person person, float seconds)
    {
        const float again = 2;
        PlaceWaterSample water = engine.PlaceWater.Sample(quarter.Place, person.Feet + new Vector3(0, 0.1f, 0));
        if (!water.Wet)
        {
            // It sank away under them, or they lie on its edge.
            (person.Mood, person.Flies) = (Mood.Thrown, Vector3.Zero);
            return;
        }
        float ceiling = water.Surface - Sinks;
        while (Solid(new(person.Feet.X, ceiling + 1.6f, person.Feet.Z)) && !Solid(new(person.Feet.X, ceiling - Plan.Voxel, person.Feet.Z))) ceiling -= Plan.Voxel;
        person.Feet.Y += Math.Clamp(ceiling - person.Feet.Y, -seconds, seconds);
        if (person.Since > again)
        {
            person.Since = 0;
            person.Ashore = Ashore(person.Feet, water.Surface);
        }
        if (person.Ashore.Count == 0) return;
        Vector3 to = person.Ashore[0], way = (to - person.Feet) with { Y = 0 };
        float step = SwimPace * seconds;
        if (way.Length() > step)
        {
            way = Vector3.Normalize(way);
            person.Feet += way * step;
            person.Yaw = MathF.Atan2(way.X, -way.Z);
            return;
        }
        person.Ashore.RemoveAt(0);
        if (person.Ashore.Count > 0) return;
        person.Feet = to;
        (person.Mood, person.Since, person.Busy, person.Flies) = (Mood.Lies, 0, 0.8f, Vector3.Zero);
    }

    /// <summary>The way over the water, quarter metre by quarter metre, to the nearest floor that is low enough over it to climb.</summary>
    private List<Vector3> Ashore(Vector3 from, float surface)
    {
        const int by = Plan.PerMetre / 4, wide = Plan.Width / by, deep = Plan.Depth / by, most = 6_000, low = 4, climbs = 6, tall = 13;
        int level = (int)MathF.Floor(surface / Plan.Voxel);
        int[] came = new int[wide * deep];
        Queue<int> next = [];
        int start = Math.Clamp((int)(from.X * 4), 0, wide - 1) + wide * Math.Clamp((int)(from.Z * 4), 0, deep - 1);
        came[start] = start + 1;
        next.Enqueue(start);
        for (int seen = 0; seen < most && next.TryDequeue(out int here); seen++)
        {
            int x = here % wide, z = here / wide;
            foreach ((int dx, int dz) in ((int, int)[])[(1, 0), (-1, 0), (0, 1), (0, -1)])
            {
                int nx = x + dx, nz = z + dz, there = nx + wide * nz;
                if (nx < 0 || nz < 0 || nx >= wide || nz >= deep || came[there] != 0) continue;
                // The highest floor about the water's level there, if any, and room to stand on it.
                int floor = level + climbs, free = 0;
                while (free < tall && quarter.Cells[nx * by, floor + free, nz * by] == Stuff.None) free++;
                if (free == tall)
                    while (floor > level - low && quarter.Cells[nx * by, floor - 1, nz * by] == Stuff.None) floor--;
                bool shore = free == tall && floor > level - low;
                if (!shore && (quarter.Cells[nx * by, level, nz * by] != Stuff.None || quarter.Cells[nx * by, level - 2, nz * by] != Stuff.None)) continue;
                came[there] = here + 1;
                if (!shore) { next.Enqueue(there); continue; }
                List<Vector3> way = [new((nx * by + by / 2f) * Plan.Voxel, floor * Plan.Voxel, (nz * by + by / 2f) * Plan.Voxel)];
                for (int at = here; at != start; at = came[at] - 1) way.Add(new((at % wide + 0.5f) / 4, 0, (at / wide + 0.5f) / 4));
                way.Reverse();
                return way;
            }
        }
        return [];
    }

    private bool Solid(Vector3 at) => quarter.Cells.At(at) != Stuff.None;

    private void Flee(Person person)
    {
        (person.Mood, person.Since, person.Busy) = (Mood.Flees, 0, CalmsAfter);
        changed.Add(person.Body with { Speed = RunSpeed * (0.85f + 0.3f * chance.NextSingle()), Room = 0.05f, Leaps = Drops });
        person.Exit = Best(person, -1);
        goals.Add(CrowdGoal.Go(person.Id, Plan.Exits[person.Exit].At, 1));
    }

    private void Run(Person person)
    {
        const float again = 2;
        if (Vector3.Distance(person.Feet, Plan.Exits[person.Exit].At) < OutWithin)
        {
            engine.Crowd.Remove(crowd, person.Id);
            By[person.Exit]++;
            person.Mood = Mood.Out;
            return;
        }
        if (person.Since < again) return;
        person.Since = 0;
        // They think again: what was the way out may be in smoke by now.
        int exit = Best(person, person.State == CrowdState.NoWay ? person.Exit : -1);
        if (exit == person.Exit) return;
        person.Exit = exit;
        goals.Add(CrowdGoal.Go(person.Id, Plan.Exits[exit].At, 1));
    }

    /// <summary>The exit that is nearest, reckoning danger on the way there as so many metres more.</summary>
    private int Best(Person person, int but)
    {
        int best = 0;
        float least = float.PositiveInfinity;
        for (int exit = 0; exit < Plan.Exits.Length; exit++)
        {
            Vector3 to = Plan.Exits[exit].At;
            // The quay is over the bridge.
            Vector3 over = new(24.5f, Plan.Street, 34);
            float way = to.Z > Plan.Canal.Low.Z && person.Feet.Z < Plan.Canal.Low.Z
                ? Vector3.Distance(person.Feet, over) + Vector3.Distance(over, to) + danger.Along(person.Feet, over) + danger.Along(over, to)
                : Vector3.Distance(person.Feet, to) + danger.Along(person.Feet, to);
            way *= 1 + 0.15f * ((person.Id * 7 + (ulong)exit * 3) % 5) / 5;
            if (exit == but) way += 1_000;
            if (exit == person.Exit) way *= 0.8f;
            if (way < least) (best, least) = (exit, way);
        }
        return best;
    }

    private void Wander(Person person)
    {
        person.Busy = 4 + 12 * chance.NextSingle();
        if (Free(Abouts[person.About].Where) is { } to) goals.Add(CrowdGoal.GoAndFace(person.Id, to, chance.NextSingle() * MathF.Tau, 0.6f));
    }

    private void Tell()
    {
        if (changed.Count > 0) engine.Crowd.SetBodies(crowd, changed.ToArray());
        if (goals.Count > 0) engine.Crowd.SetGoals(crowd, goals.ToArray());
        changed.Clear();
        goals.Clear();
    }

    private static int Share(int of)
    {
        for (int at = 0; at < Abouts.Length; at++)
            if ((of -= Abouts[at].Share) < 0) return at;
        return 0;
    }

    /// <summary>A point of a floor with room for somebody.</summary>
    private Vector3? Free(Box where)
    {
        const int tries = 40, tall = 14, around = 2;
        for (int at = 0; at < tries; at++)
        {
            int x = chance.Next(where.X0, where.X1), z = chance.Next(where.Z0, where.Z1);
            bool free = quarter.Cells[x, where.Y0 - 1, z] != Stuff.None;
            for (int dz = -around; free && dz <= around; dz++)
                for (int dx = -around; free && dx <= around; dx++)
                    for (int y = 1; free && y < tall; y++) free = quarter.Cells[x + dx, where.Y0 + y, z + dz] == Stuff.None;
            if (free) return new Vector3(x + 0.5f, where.Y0, z + 0.5f) * Plan.Voxel;
        }
        return null;
    }

    private void Play(Person person)
    {
        float edge = person.Rate > 0 ? Moving * 0.6f : Moving;
        (string clip, float pace) = person.Mood switch
        {
            Mood.Thrown or Mood.Lies => ("fall", 0f),
            Mood.Swims => ("walk", WalkPace),
            _ when person.State == CrowdState.Leaps => ("fall", 0f),
            _ when person.Going < edge => (person.Id % 2 == 0 && person.Mood == Mood.Calm ? "talk" : "stand", 0f),
            _ when person.Going > Runs => ("run", RunPace),
            _ => ("walk", WalkPace),
        };
        float rate = person.Mood == Mood.Lies ? 0.05f : pace == 0 ? 1 : Math.Clamp(person.Going / (pace * person.Size), 0.4f, 1.8f);
        bool other = clip != person.Clip;
        if (!other && MathF.Abs(rate - person.Rate) < 0.08f) return;
        bool first = person.Clip.Length == 0;
        engine.Animation.SetPlayback(new(person.Figure, AnimationPlaybackKind.Play, clip, AnimationLoopMode.Repeat, rate, 1, other, Fade, other && !first, person.Id * 0.37f % 1));
        (person.Clip, person.Rate) = (clip, pace == 0 && person.Mood != Mood.Lies ? 0 : rate);
    }

    /// <summary>What the ways hold in the columns along a line, for whoever looks for what breaks one.</summary>
    public string Ways(Vector3 from, Vector3 to)
    {
        List<string> lines = [];
        int steps = (int)(Vector3.Distance(from, to) / Cell);
        for (int at = 0; at <= steps; at++)
        {
            Vector3 here = Vector3.Lerp(from, to, at / (float)Math.Max(steps, 1));
            lines.Add($"{here.X:0.00} {here.Z:0.00}: {Column(here)}");
        }
        return string.Join("\n", lines);

        // And what the step on to the next column's nearest floor is.
        string Column(Vector3 here) => string.Join(", ", engine.Spatial.ExplainCollisionNavigationColumn(new(quarter.Session, (long)(here.X / Cell), (long)(here.Z / Cell), Grid)).Samples.ToArray()
            .Select(sample => $"{sample.SurfaceY:0.00} {sample.Outcome}"));
    }

    private void Derive(bool deferred)
    {
        CharacterControllerConfig walker = engine.Spatial.DefaultCharacterControllerConfig();
        walker = walker with { Shape = walker.Shape with { StandingHeight = Height, Radius = Radius }, Surface = walker.Surface with { MaximumStepHeight = StepHeight } };
        engine.Spatial.ReplaceCollisionNavigation(new(quarter.Session, new(0, 0, 0), new Vector3(Plan.Width, Plan.Height, Plan.Depth) * Plan.Voxel,
            engine.Spatial.DefaultCollisionNavigationConfig() with
            {
                GridId = Grid, CellSize = Cell, MaximumCells = 250_000, Character = walker, DiagonalNeighbors = true, VerticalSearchCells = (uint)(Drop / Cell), MaximumDrop = Drop, SupportsPerColumn = 16,
            }, deferred));
    }
}

/// <summary>
/// How bad it is where, square metre by square metre on three floors: smoke, heat and water. The ways through the quarter are
/// told, so that people go round what they can go round.
/// </summary>
internal sealed class Danger
{
    private const int Wide = Plan.Width / Plan.PerMetre, Deep = Plan.Depth / Plan.PerMetre;
    private const float Worth = 25, Step = 1.5f;
    private static readonly float[] Floors = [Plan.Cellar, Plan.Street, 6];

    private readonly IEngineContext engine;
    private readonly Quarter quarter;
    private readonly ulong grid;
    private readonly float cell;
    private readonly float[][] bad = [new float[Wide * Deep], new float[Wide * Deep], new float[Wide * Deep]];
    private int next;
    private ulong laid;
    private readonly byte[][] told = [new byte[Wide * Deep], new byte[Wide * Deep], new byte[Wide * Deep]];

    public Danger(IEngineContext engine, Quarter quarter, ulong grid, float cell) => (this.engine, this.quarter, this.grid, this.cell) = (engine, quarter, grid, cell);

    /// <summary>So many cells of the ways were made dear.</summary>
    public int Cells { get; private set; }

    /// <summary>One floor at a time; the ways hear of all of them after the last.</summary>
    public void Read()
    {
        Vector3[] points = new Vector3[Wide * Deep];
        float floor = Floors[next];
        void At(float up)
        {
            for (int z = 0; z < Deep; z++)
                for (int x = 0; x < Wide; x++) points[x + Wide * z] = new(x + 0.5f, floor + up, z + 0.5f);
        }
        At(1.5f);
        ReadOnlySpan<SmokeSample> smoke = engine.Smoke.Sample(new(quarter.Place, points)).Span;
        float[] here = bad[next];
        for (int at = 0; at < here.Length; at++) here[at] = Math.Clamp(smoke[at].Smoke * 4 - 0.2f, 0, 3);
        At(1);
        ReadOnlySpan<FireSample> fire = engine.Fire.Sample(new(quarter.Fire, points)).Span;
        for (int at = 0; at < here.Length; at++) here[at] += Math.Clamp(fire[at].Glare / 1_500 - 1, 0, 6) + (fire[at].Flames > 0 ? 3 : 0);
        At(0.1f);
        ReadOnlySpan<PlaceWaterSample> water = engine.PlaceWater.Sample(new(quarter.Place, points)).Span;
        for (int at = 0; at < here.Length; at++)
            if (water[at].Wet) here[at] += Math.Min(water[at].Depth * 4, 6);
        next = (next + 1) % Floors.Length;
        if (next == 0) Tell();
    }

    /// <summary>All that is bad along a straight line, as metres.</summary>
    public float Along(Vector3 from, Vector3 to)
    {
        int level = from.Y < 2 ? 0 : from.Y < 5 ? 1 : 2, steps = (int)Vector3.Distance(from, to) + 1;
        float sum = 0;
        for (int at = 0; at <= steps; at++)
        {
            Vector3 here = Vector3.Lerp(from, to, at / (float)steps);
            int x = Math.Clamp((int)here.X, 0, Wide - 1), z = Math.Clamp((int)here.Z, 0, Deep - 1);
            sum += bad[at < 4 ? level : 1][x + Wide * z];
        }
        return sum * 4;
    }

    /// <summary>Tells the ways what it costs to go there, if that is another than they know.</summary>
    private void Tell()
    {
        // Ways that were laid anew have forgotten it.
        ulong revision = engine.Spatial.ReadCollisionNavigation(new(quarter.Session, grid)).Installed.NavigationRevision;
        bool same = laid == revision;
        laid = revision;
        for (int level = 0; level < Floors.Length; level++)
            for (int at = 0; at < bad[level].Length; at++)
            {
                byte step = (byte)MathF.Round(bad[level][at] / Step);
                same &= step == told[level][at];
                told[level][at] = step;
            }
        if (same) return;
        List<NavigationTraversalCell> costs = [];
        int across = (int)(1 / cell);
        for (int level = 0; level < Floors.Length; level++)
            for (int at = 0; at < told[level].Length; at++)
            {
                if (told[level][at] == 0) continue;
                ulong cost = 1 + (ulong)(told[level][at] * Step * Worth);
                int height = (int)MathF.Round(Floors[level] / cell);
                for (int z = 0; z < across; z++)
                    for (int x = 0; x < across; x++)
                        for (int y = height - 1; y <= height; y++) costs.Add(new(new(at % Wide * across + x, y, at / Wide * across + z), true, cost));
            }
        Cells = costs.Count;
        engine.Spatial.ReplaceNavigationTraversal(new(quarter.Session, costs.ToArray(), grid));
    }
}
