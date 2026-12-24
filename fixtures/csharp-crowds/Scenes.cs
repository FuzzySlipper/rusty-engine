using System.Numerics;
using Rusty.Engine;

namespace CsharpCrowds;

/// <summary>
/// Who is in the town and what they are after. The crowd is told goals; whose turn it is at a door, who steps aside and
/// which way round somebody goes is the Engine's.
/// </summary>
internal sealed class Scenes : IDisposable
{
    public const ulong Player = 1, Cart = 2, Beast = 3, Captain = 10;
    private const ulong FirstPerson = 1_000;
    private const float RunAway = 14, SafeAt = 24, BeastSpeed = 4.4f, RunSpeed = 3.6f, CartSpeed = 0.9f;
    /// <summary>The ox and the wagon it draws, as one body.</summary>
    private const float CartHalfWidth = 0.75f, CartLength = 4.7f;
    private const float RankGap = 1.1f, FileGap = 0.9f;
    private const int Files = 4;
    public static readonly string[] Names = ["market", "door", "panic", "company"];

    private sealed class Person
    {
        public required CrowdBody Body;
        public float Busy;
        public bool Afraid, Leaves, Out;
        /// <summary>The place at a stall that is theirs, or none.</summary>
        public int Stand = -1;
    }

    private readonly IEngineContext engine;
    private readonly Town town;
    private readonly Crowd crowd;
    private readonly Dictionary<ulong, Person> people = [];
    private readonly Dictionary<ulong, Role> roles = [];
    private readonly List<CrowdGoal> goals = [];
    private readonly List<CrowdBody> changed = [];
    private readonly bool[] shut = [false, true];
    private readonly bool[] taken;
    private Random random = new(1);
    private float seconds;
    private int leg;

    private static readonly Vector3[] CartWay = [new(17.5f, 0, -11.5f), new(17.5f, 0, 11.5f), new(-15.5f, 0, 11.5f), new(-15.5f, 0, -11.5f)];
    /// <summary>Seconds after which the bull tears itself loose, and leaves.</summary>
    private const float Loose = 6, Leaves = 60;
    private static readonly Vector3 Tether = new(-34, Town.TerraceHeight, -10);
    private static readonly Vector3[] BeastWay = [new(-24, Town.TerraceHeight, -3), new(-33, Town.TerraceHeight, 6), new(-26, Town.TerraceHeight, -7), new(-5, 0, 3), new(12, 0, -11), new(18, 0, 10), new(-8, 0, 12), new(-15, 0, -3), new(3, 0, -4)];
    private static readonly Vector3[] March = [new(0, 0, 22), new(0, 0, 11.5f), new(18, 0, 11.5f), new(18, 0, -12), new(-16, 0, -12), new(-16, 0, 11.5f), new(-1, 0, 11.5f), new(0, 0, 24), new(-13, 0, 40), new(13, 0, 54)];

    public Scenes(IEngineContext engine, Town town)
    {
        (this.engine, this.town) = (engine, town);
        crowd = engine.Crowd.Create(town.Session);
        taken = new bool[town.Stands.Count];
        town.Shut(shut);
    }

    public string Scene { get; private set; } = "";
    public int Asked { get; private set; } = 200;
    public IReadOnlyDictionary<ulong, Role> Roles => roles;
    public bool[] Shut => shut;
    public ReadOnlyMemory<CrowdWalker> Walkers { get; private set; }
    public CrowdReadout Readout { get; private set; }
    public float Seconds => seconds;
    public (Vector3 At, float Yaw)? CartPlace { get; private set; }
    public (Vector3 At, float Yaw)? BeastPlace => Walkers.Find(Beast) is CrowdWalker beast ? (beast.Position, beast.YawRadians) : null;

    /// <summary>How many of those who began in the hall have come out of it.</summary>
    public int CameOut => people.Values.Count(person => person.Out);

    public void Begin(string scene, int count)
    {
        engine.Crowd.Remove(crowd, [.. roles.Keys]);
        (Scene, Asked, seconds, leg, CartPlace, random) = (scene, count, 0, 0, null, new(12375));
        people.Clear();
        Array.Clear(taken);
        roles.Clear();
        goals.Clear();
        changed.Clear();
        OpenDoor(1, false);
        OpenDoor(0, true);
        switch (scene)
        {
            case "door":
                for (int index = 0; index < count; index++)
                {
                    // Three of four want out of the hall, the rest in.
                    bool inside = index % 4 != 3;
                    Vector3 at = inside ? Free(new(-11, -38), new(11, -19)) : Free(new(-18, -14), new(18, -9.5f));
                    ulong id = Add(Townsman(), at);
                    Vector3 to = inside ? Free(new(-19, -14), new(19, 14)) : Free(new(-11, -38), new(11, -22));
                    goals.Add(CrowdGoal.Go(id, to, 0.8f));
                    people[id].Leaves = inside;
                }
                break;
            case "company":
                Company(count);
                for (int index = 0; index < 60; index++) Add(Townsman(), Anywhere());
                break;
            default:
                for (int index = 0; index < count; index++) people[Add(Townsman(), Anywhere())].Busy = random.NextSingle() * 6;
                if (scene == "panic")
                {
                    // Tethered in a corner of the terrace until it tears itself loose.
                    roles[Beast] = new(null, 1);
                    changed.Add(new CrowdBody(Beast, Tether, MathF.PI) with { Radius = 0.7f, Height = 1.5f, Speed = BeastSpeed, Weight = 10 });
                    break;
                }
                roles[Cart] = new(null, 1);
                CartPlace = (CartWay[0], MathF.PI);
                changed.Add(new CrowdBody(Cart, CartWay[0]) with { Radius = CartHalfWidth, Length = CartLength, Height = 1.8f, Weight = 20, Mover = CrowdMover.Product });
                break;
        }
        Send();
        Walkers = engine.Crowd.ReadWalkers(crowd);
    }

    /// <summary>The player as something to walk round, or not there.</summary>
    public void Meet(Vector3? feet, Vector3 velocity, float yaw)
    {
        bool there = roles.ContainsKey(Player);
        if (feet is not Vector3 at)
        {
            if (!there) return;
            engine.Crowd.Remove(crowd, Player);
            roles.Remove(Player);
            return;
        }
        if (!there)
        {
            roles[Player] = new(null, 1);
            engine.Crowd.SetBody(crowd, new CrowdBody(Player, at, yaw) with { Mover = CrowdMover.Product });
        }
        engine.Crowd.Place(crowd, Player, at, velocity, yaw);
    }

    public void OpenDoor(int door, bool open)
    {
        if (shut[door] == !open) return;
        shut[door] = !open;
        town.Shut(shut);
    }

    /// <summary>The company halts where it is, or marches on.</summary>
    public bool Halted { get; private set; }

    public void Halt(bool halt)
    {
        Halted = halt;
        if (Scene == "company") goals.Add(halt ? CrowdGoal.Stand(Captain) : CrowdGoal.Go(Captain, March[leg], 1));
    }

    public void Look(Vector3 eye, float near, float far)
    {
        if (far > 0) engine.Crowd.SetFocus(crowd, eye, near, far);
        else engine.Crowd.SetFocus(new(crowd, ReadOnlyMemory<Vector3>.Empty, 0, 0));
    }

    public void Update(float passed)
    {
        seconds += passed;
        Walkers = engine.Crowd.ReadWalkers(crowd);
        Readout = engine.Crowd.Read(crowd);
        if (Scene is "market") Drive(passed);
        if (Scene is "panic") Hunt();
        if (Scene is "company") Lead();
        Vector3? beast = Scene != "panic" || seconds < Loose ? null : BeastPlace?.At;
        foreach (CrowdWalker walker in Walkers.Span)
        {
            if (!people.TryGetValue(walker.Id, out Person? person)) continue;
            if (Scene == "door")
            {
                bool outside = walker.Position.Z > Town.Doors[0].Z || walker.Position.X > Town.Doors[1].X;
                person.Out |= outside && person.Leaves;
                continue;
            }
            if (beast is Vector3 danger)
            {
                float away = Vector3.Distance(danger, walker.Position);
                if (!person.Afraid && away < RunAway) Fear(walker.Id, person, true);
                else if (person.Afraid && away > SafeAt && walker.State == CrowdState.Stands) Fear(walker.Id, person, false);
            }
            else if (person.Afraid)
            {
                Fear(walker.Id, person, false);
            }
            if (person.Afraid) continue;
            // Somebody who has come where they wanted to stays a while, then wants something else.
            if (walker.State is CrowdState.Walks or CrowdState.Waits) continue;
            if ((person.Busy -= passed) > 0) continue;
            Wander(walker.Id, person);
        }
        Send();
    }

    public void Dispose() => crowd.Dispose();

    private void Send()
    {
        if (changed.Count > 0) engine.Crowd.SetBodies(crowd, changed.ToArray());
        if (goals.Count > 0) engine.Crowd.SetGoals(crowd, goals.ToArray());
        changed.Clear();
        goals.Clear();
    }

    private void Fear(ulong id, Person person, bool afraid)
    {
        person.Afraid = afraid;
        changed.Add(afraid ? person.Body with { Speed = RunSpeed, Room = 0.05f, Leaps = true } : person.Body);
        if (afraid) goals.Add(CrowdGoal.Flee(id, Beast, SafeAt + 4));
        else person.Busy = 1 + 5 * random.NextSingle();
    }

    private void Wander(ulong id, Person person)
    {
        person.Busy = 3 + 9 * random.NextSingle();
        if (person.Stand >= 0) taken[person.Stand] = false;
        person.Stand = random.Next(taken.Length);
        // Whoever finds the place at a stall taken goes somewhere else.
        if (taken[person.Stand]) person.Stand = -1;
        else
        {
            taken[person.Stand] = true;
            (Vector3 at, float yaw) = town.Stands[person.Stand];
            goals.Add(CrowdGoal.GoAndFace(id, at, yaw, 0.35f));
            roles[id].Stands = "talk";
            return;
        }
        roles[id].Stands = random.Next(2) == 0 ? "stand" : "talk";
        goals.Add(CrowdGoal.GoAndFace(id, Anywhere(), random.NextSingle() * MathF.Tau, 0.6f));
    }

    private void Drive(float passed)
    {
        if (CartPlace is not (Vector3 at, float yaw)) return;
        Vector3 way = CartWay[(leg + 1) % CartWay.Length] - at;
        if (way.Length() < 0.3f)
        {
            leg++;
            return;
        }
        // It turns slowly and drives on whoever is before it; they make way.
        float wanted = MathF.Atan2(way.X, -way.Z), off = MathF.IEEERemainder(wanted - yaw, MathF.Tau);
        yaw += Math.Clamp(off, -0.6f * passed, 0.6f * passed);
        Vector3 velocity = new Vector3(MathF.Sin(yaw), 0, -MathF.Cos(yaw)) * CartSpeed * (MathF.Abs(off) > 0.4f ? 0.25f : 1);
        if (MathF.Abs(off) > 0.4f) velocity = Vector3.Normalize(way) * 0.05f;
        at += velocity * passed;
        CartPlace = (at, yaw);
        engine.Crowd.Place(crowd, Cart, at, velocity, yaw);
    }

    private void Hunt()
    {
        if (seconds < Loose || Walkers.Find(Beast) is not CrowdWalker beast || beast.State != CrowdState.Stands) return;
        if (seconds > Leaves)
        {
            if (beast.Position.Z > 45)
            {
                engine.Crowd.Remove(crowd, Beast);
                roles.Remove(Beast);
            }
            else goals.Add(CrowdGoal.Go(Beast, new(0, 0, 50), 2));
            return;
        }
        goals.Add(CrowdGoal.Go(Beast, BeastWay[leg], 1));
        leg = (leg + 1) % BeastWay.Length;
    }

    private void Company(int count)
    {
        roles[Captain] = new("captain", 1.02f, true) { Stands = "attention" };
        changed.Add(new CrowdBody(Captain, new(0, 0, 26)) with { Speed = 1.25f, Weight = 6 });
        for (int index = 0; index < count; index++)
        {
            int rank = index / Files, file = index % Files;
            float back = (rank + 1) * RankGap + 0.4f, right = (file - (Files - 1) / 2f) * FileGap;
            ulong id = Captain + 1 + (ulong)index;
            roles[id] = new("soldier", 1, true) { Stands = "attention" };
            changed.Add(new CrowdBody(id, new(right, 0, 26 + back)) with { Speed = 1.7f, Weight = 4, Room = 0.05f });
            goals.Add(CrowdGoal.Follow(id, Captain, back, right));
        }
        (leg, Halted) = (0, false);
        goals.Add(CrowdGoal.Go(Captain, March[0], 1));
    }

    private void Lead()
    {
        if (Halted || Walkers.Find(Captain) is not CrowdWalker captain || captain.State != CrowdState.Stands) return;
        if (Vector3.Distance(captain.Position, March[leg]) < 1.6f) leg = (leg + 1) % March.Length;
        goals.Add(CrowdGoal.Go(Captain, March[leg], 1));
    }

    private ulong Add(string look, Vector3 at)
    {
        ulong id = FirstPerson + (ulong)people.Count;
        float size = 0.93f + 0.12f * random.NextSingle();
        CrowdBody body = new CrowdBody(id, at, random.NextSingle() * MathF.Tau) with { Speed = 1.05f + 0.55f * random.NextSingle(), Radius = 0.28f, Height = 1.75f * size };
        people[id] = new() { Body = body };
        roles[id] = new(look, size);
        changed.Add(body);
        return id;
    }

    private string Townsman() => Figures.Townspeople[random.Next(Figures.Townspeople.Length)];

    private Vector3 Anywhere() => random.Next(8) switch
    {
        0 => new(Town.TerraceWest + 2 + 10 * random.NextSingle(), Town.TerraceHeight, -13 + 26 * random.NextSingle()),
        _ => Free(new(-20, -14.5f), new(20, 14.5f)),
    };

    /// <summary>A point of the ground where nothing stands, as the plan has it.</summary>
    private Vector3 Free(Vector2 from, Vector2 to)
    {
        while (true)
        {
            Vector2 at = from + (to - from) * new Vector2(random.NextSingle(), random.NextSingle());
            if (!town.Blocked(at, Town.Radius + 0.1f)) return new(at.X, 0, at.Y);
        }
    }
}
