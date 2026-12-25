using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>How somebody is.</summary>
internal enum Mood { Calm, Flees, Thrown, Lies, Swims, Out }

/// <summary>
/// The hundred who live there. The crowd walks them, round smoke, fire and water and to the way out that is best; what they
/// are after, what frightens them and how they swim is here.
/// </summary>
internal sealed class Folk : IDisposable
{
    private const ulong Grid = 1, FirstPerson = 500_000, WaysOut = 1, Powder = 1;
    private const float Cell = 0.25f, Radius = 0.3f, Height = 1.75f, StepHeight = 0.32f, Drop = 3;
    private const float RunSpeed = 3.4f, SenseEvery = 0.25f, RemapEvery = 1.5f;
    /// <summary>What frightens: grams of smoke in a cubic metre at the head, watts a square metre at the chest, metres of water, pascals. And how loud a bang is that everyone runs from, and one that half of them do.</summary>
    private const float SmokeFear = 0.25f, GlareFear = 700, WaterFear = 0.3f, BlastFear = 400, Shout = 5, Terrifies = 0.8f, Startles = 0.25f;
    /// <summary>A wind that takes somebody off their feet, in metres a second.</summary>
    private const float Topples = 14, SwimLeans = 0.35f;
    /// <summary>Deeper than this one swims, as fast as this, with so much of one's height under water. Who wades is slower.</summary>
    private const float SwimDepth = 1.2f, SwimPace = 0.9f, ClimbPace = 1.2f, Sinks = 1.4f;
    private const float Volume = 0.07f, Shows = 0.65f, Mass = 75, Throws = 2.2f, MostThrow = 9;
    private const float OutWithin = 1.6f;
    /// <summary>What a metre beside the kegs of powder counts for, while there are any.</summary>
    private const uint Shunned = 10;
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
        public List<Vector3> Ashore = [];
        public float Yaw, Busy, Since, Going, Rate;
        public string Clip = "";
        public CrowdState State;
        public float Smoke, Glare, Depth;
        public readonly BlastExposure Exposure = new();
        public CrowdBody Body => new CrowdBody(Id, Feet, Yaw) with { Speed = Pace, Radius = 0.28f, Height = 1.75f * Size };
    }

    private readonly IEngineContext engine;
    private readonly Quarter quarter;
    private readonly Clock clock;
    private readonly Crowd crowd;
    private readonly RenderResource clips;
    private readonly RenderResource[] bodies;
    private readonly Appearance[] looks;
    private readonly List<Person> people = [];
    private readonly List<CrowdGoal> goals = [];
    private readonly List<CrowdBody> changed = [];
    private readonly List<(Person Who, float In)> startled = [];
    private readonly Random chance = new(12502);
    private float sinceSense, sinceMapped;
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
        crowd = engine.Crowd.Create(quarter.Session);
        engine.Crowd.SetDangers(new CrowdDangersRequest(crowd, new[] { quarter.Place }, new[] { quarter.Fire }) with { WadesMetres = SwimDepth });
        engine.Crowd.SetPoints(crowd, WaysOut, Array.ConvertAll(Plan.Exits, exit => exit.At));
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
    public int How(Mood mood) => people.Count(person => person.Mood == mood);
    /// <summary>How many got out by each exit.</summary>
    public int[] By { get; } = new int[Plan.Exits.Length];
    public IEnumerable<Vector3> Near(Vector3 at, float within) => people.Where(person => person.Mood != Mood.Out && Vector3.DistanceSquared(person.Feet, at) < within * within).Select(person => person.Feet);

    /// <summary>Those still there, for whoever looks for what holds them up.</summary>
    public string Left(int most) => string.Join("\n", people.Where(person => person.Mood != Mood.Out).Take(most).Select(person => $"{person.Id} {Names[person.Name]} {person.Mood} {person.State} at {person.Feet}, {person.Smoke:0.00} g of smoke, {person.Glare:0} W, {person.Depth:0.0} m of water"));

    /// <summary>Nobody goes by the kegs who can help it: that they are powder only the product knows.</summary>
    public void Beware(bool powder)
    {
        if (powder == bewares) return;
        bewares = powder;
        const float about = 2;
        Vector3 reach = new(about, 1, about);
        if (powder) engine.Spatial.SetNavigationArea(quarter.Session, NavigationArea.Dear(Powder, Plan.Powder - reach, Plan.Powder + reach, Shunned), Grid);
        else engine.Spatial.RemoveNavigationAreas(quarter.Session, new[] { Powder }, Grid);
    }

    private bool bewares;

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
            if (walker.State == CrowdState.Afloat) { Dip(person); continue; }
            float pace = new Vector2(walker.Velocity.X, walker.Velocity.Z).Length();
            (person.Feet, person.Yaw, person.State) = (walker.Position, walker.YawRadians, walker.State);
            (person.Smoke, person.Glare, person.Depth) = (walker.Smoke, walker.Glare, walker.WaterDepth);
            person.Going += (pace - person.Going) * Math.Min(1, Smooth * seconds);
            if (person.Mood == Mood.Flees) Run(person);
            else if (walker.State is not (CrowdState.Walks or CrowdState.Waits) && (person.Busy -= seconds) <= 0) Wander(person);
        }
        if ((sinceSense += seconds) >= SenseEvery)
        {
            sinceSense = 0;
            clock.Time("- sense", Sense);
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

    /// <summary>Who is frightened by what the crowd says it is like for them, or by whom they hear.</summary>
    private void Sense()
    {
        Vector3[] shouting = [.. people.Where(person => person.Mood == Mood.Flees && person.Since < 3).Select(person => person.Feet)];
        foreach (Person person in people)
        {
            if (person.Mood != Mood.Calm) continue;
            bool afraid = person.Smoke > SmokeFear || person.Glare > GlareFear || person.Depth > WaterFear;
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
        else if (person.Exposure.Here.Fronts > 0 && person.Exposure.Here.Front.Gust > Topples && person.Mood is not (Mood.Lies or Mood.Swims))
        {
            engine.Crowd.Remove(crowd, person.Id);
            (person.Mood, person.Since) = (Mood.Thrown, 0);
            Vector3 along = person.Exposure.Here.Wind.LengthSquared() > 1 ? Vector3.Normalize(person.Exposure.Here.Wind) : person.Exposure.Here.Front.Direction;
            person.Flies = along * Math.Min(MostThrow, person.Exposure.Here.Front.Gust * 0.12f) + new Vector3(0, 2, 0);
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
        if (to.Y < 0)
        {
            // Over the edge of all there is.
            person.Mood = Mood.Out;
            return;
        }
        PlaceWaterSample water = engine.PlaceWater.Sample(quarter.Place, to);
        if (water.Wet && water.Depth > SwimDepth)
        {
            changed.Add(person.Body);
            Dip(person);
            return;
        }
        if (!down || new Vector2(person.Flies.X, person.Flies.Z).Length() > 0.6f) return;
        (person.Mood, person.Since, person.Busy) = (Mood.Lies, 0, 1.5f + 4 * chance.NextSingle());
    }

    /// <summary>Somebody whom the water is too deep for: the crowd leaves them where they are put.</summary>
    private static void Dip(Person person)
    {
        (person.Mood, person.Since, person.Going) = (Mood.Swims, 0, SwimPace);
        person.Ashore = [];
    }

    /// <summary>Swims to the nearest place where one can climb out, and is up on the water meanwhile. Ashore the crowd walks them on.</summary>
    private void Swim(Person person, float seconds)
    {
        const float again = 2;
        if (person.Ashore.Count == 1)
        {
            Climb(person, seconds);
            return;
        }
        PlaceWaterSample water = engine.PlaceWater.Sample(quarter.Place, person.Feet + new Vector3(0, 0.1f, 0));
        if (!water.Wet)
        {
            // It sank away under them, or they lie on its edge.
            engine.Crowd.Remove(crowd, person.Id);
            (person.Mood, person.Flies) = (Mood.Thrown, Vector3.Zero);
            return;
        }
        float ceiling = water.Surface - Sinks;
        while (Solid(new(person.Feet.X, ceiling + 1.6f, person.Feet.Z)) && !Solid(new(person.Feet.X, ceiling - Plan.Voxel, person.Feet.Z))) ceiling -= Plan.Voxel;
        person.Feet.Y += Math.Clamp(ceiling - person.Feet.Y, -seconds, seconds);
        if (person.Since > again || person.Ashore.Count == 0)
        {
            person.Since = 0;
            person.Ashore = Ashore(person.Feet, water.Surface);
        }
        if (person.Ashore.Count > 0) Stroke(person, seconds);
        engine.Crowd.Place(crowd, person.Id, person.Feet, Vector3.Zero, person.Yaw);
    }

    private static void Stroke(Person person, float seconds)
    {
        Vector3 to = person.Ashore[0], way = (to - person.Feet) with { Y = 0 };
        float step = SwimPace * seconds;
        if (way.Length() <= step)
        {
            person.Ashore.RemoveAt(0);
            return;
        }
        way = Vector3.Normalize(way);
        person.Feet += way * step;
        person.Yaw = MathF.Atan2(way.X, -way.Z);
    }

    /// <summary>Up out of the water onto the floor beside it.</summary>
    private void Climb(Person person, float seconds)
    {
        Vector3 to = person.Ashore[0], way = to - person.Feet;
        float step = ClimbPace * seconds;
        bool up = way.Length() <= step;
        person.Feet = up ? to : person.Feet + Vector3.Normalize(way) * step;
        engine.Crowd.Place(crowd, person.Id, person.Feet, Vector3.Zero, person.Yaw);
        if (!up) return;
        person.Ashore.Clear();
        Flee(person);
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
        (person.Mood, person.Since) = (Mood.Flees, 0);
        changed.Add(person.Body with { Speed = RunSpeed * (0.85f + 0.3f * chance.NextSingle()), Room = 0.05f, Leaps = Drops });
        goals.Add(CrowdGoal.GoToNearest(person.Id, WaysOut, 1));
    }

    private void Run(Person person)
    {
        int exit = Array.FindIndex(Plan.Exits, exit => Vector3.Distance(person.Feet, exit.At) < OutWithin);
        if (exit < 0) return;
        engine.Crowd.Remove(crowd, person.Id);
        By[exit]++;
        person.Mood = Mood.Out;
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
            .Select(sample => $"{sample.SurfaceY:0.00} {sample.Outcome}{(sample.TraversalCost > 1 ? $" costs {sample.TraversalCost}" : "")}"));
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
