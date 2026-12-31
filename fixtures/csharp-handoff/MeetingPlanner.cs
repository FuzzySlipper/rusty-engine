using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>
/// How two people stand to pass a thing between them, about that thing: a point on the ground under it. It was fitted to
/// the two bodies, so it is turned and moved as a whole and never bent.
/// </summary>
internal readonly record struct Formation(Stance Giver, Stance Receiver)
{
    /// <summary>A man of 1.8 m and a woman of 1.6 m with a cup at 1.2 m. The people of the fixture bring their own.</summary>
    public static readonly Formation Standing = new(
        new(new(-0.332f, 0, -0.409f), MathF.PI - 1.141f), new(new(0.251f, 0, 0.403f), MathF.PI + 2.000f));

    /// <summary>The two stances with the thing over a point and all of it turned about the vertical.</summary>
    public (Stance Giver, Stance Receiver) At(Vector3 middle, float turn) => (Turned(Giver, middle, turn), Turned(Receiver, middle, turn));

    private static Stance Turned(Stance one, Vector3 middle, float turn) =>
        new(middle + Vector3.Transform(one.At, Quaternion.CreateFromAxisAngle(Vector3.UnitY, -turn)), MathF.IEEERemainder(one.Yaw + turn, MathF.Tau));
}

/// <summary>Somebody on the way to a meeting: where they are now and how fast they walk.</summary>
internal readonly record struct Comer(Vector3 At, float Yaw, float Speed);

/// <summary>A way over the grid: the middles of its cells from one end to the other, and its length.</summary>
internal sealed record Route(Vector3[] Points, float Length)
{
    /// <summary>Cells ahead by which the first and the last direction of a way are told.</summary>
    private const int Looking = 4;
    private const float Nothing = 1e-4f;

    /// <summary>The yaw one sets out with, or the one given where there is no way to go.</summary>
    public float Heading(float yaw) => Yaw(Points[Math.Min(Points.Length - 1, Looking)] - Points[0], yaw);
    /// <summary>The yaw one comes with.</summary>
    public float Coming(float yaw) => Yaw(Points[^1] - Points[Math.Max(0, Points.Length - 1 - Looking)], yaw);
    private static float Yaw(Vector3 way, float yaw) => way.LengthSquared() > Nothing ? Stance.YawOf(way) : yaw;
}

/// <summary>A place to meet, chosen: both stances, both ways there and how long each will take.</summary>
internal sealed record Meeting(Vector3 Middle, float Turn, Stance Giver, Stance Receiver, Route GiverWay, Route ReceiverWay, float GiverSeconds, float ReceiverSeconds, float Cost);

/// <summary>What the last search did.</summary>
internal readonly record struct PlanEffort(int Places, int Queries, double Microseconds);

/// <summary>What a meeting place is worth. These are the product's, in seconds.</summary>
internal sealed record MeetingTaste
{
    public float BothWalk { get; init; } = 0.22f;
    public float OneWaits { get; init; } = 0.15f;
    /// <summary>Seconds a radian of turning takes, on the way and at the end of it.</summary>
    public float TurnsOnTheWay { get; init; } = 0.31f;
    public float TurnsAtTheEnd { get; init; } = 0.43f;
    /// <summary>The middles of two people's ways stay this far apart, so that neither bars the other's.</summary>
    public float WaysApart { get; init; } = 0.65f;
    /// <summary>How many places are looked at in full once one was found.</summary>
    public int Looks { get; init; } = 24;
}

/// <summary>
/// Finds where two people can meet. It asks the Engine's navigation grids and nothing else: what is in the way, how far it
/// is and where there is room to stand are the Engine's answers; which place is best is decided here.
/// </summary>
internal sealed class MeetingPlanner(IEngineContext engine, Square square, MeetingTaste taste)
{
    private const int Turns = 24;
    private const uint Budget = 20_000;
    /// <summary>Points of a way on either side of one by which its direction there is told.</summary>
    private const int Around = 4;
    private static readonly float[] Aside = [0, 0.46f, -0.46f, 0.93f, -0.93f, 1.55f, -1.55f, 2.25f, -2.25f];
    private static readonly float[] Parts = [0.5f, 0.32f, 0.68f, 0.17f, 0.83f];
    private static readonly float[] ReachedAcross = [0.25f, 0.5f, 0.75f];
    private const float SamePlace = 0.3f;
    /// <summary>Points of a way, from its end back, that are tried for a straight line.</summary>
    private const int Sights = 8;
    /// <summary>Cells to either side in which one looks for an open one to step out to.</summary>
    private const int StepsOut = 3;
    private const float Level = 0.05f;

    private int queries;

    public PlanEffort Effort { get; private set; }

    /// <summary>The best place to meet, or none when they cannot come together. Places in <paramref name="failed"/> are left out.</summary>
    public Meeting? Find(Formation formation, Comer giver, Comer receiver, IReadOnlyList<Vector3>? failed = null)
    {
        long began = Stopwatch.GetTimestamp();
        queries = 0;
        int places = 0;
        Meeting? best = null;
        // Who cannot come to one another at all cannot meet anywhere between them either.
        if (Out(receiver.At) is Vector3 there && Way(giver.At, there) is Route between)
        {
            int looks = 0;
            foreach ((Vector3 middle, float turn, float least) in Candidates(formation, giver, receiver, between))
            {
                if (best is not null && (looks >= taste.Looks || least >= best.Cost)) break;
                if (failed is not null && failed.Any(one => Vector3.Distance(one, middle) < SamePlace)) continue;
                places++;
                if (best is not null) looks++;
                if (Look(formation, giver, receiver, middle, turn) is Meeting found && (best is null || found.Cost < best.Cost)) best = found;
            }
        }
        Effort = new(places, queries, Stopwatch.GetElapsedTime(began).TotalMicroseconds);
        return best;
    }

    /// <summary>One place looked at in full: whether it will do for these two now, and what it costs them.</summary>
    public Meeting? Look(Formation formation, Comer giver, Comer receiver, Vector3 middle, float turn)
    {
        (Stance first, Stance second) = formation.At(middle, turn);
        if (!Free(first, second)) return null;
        if (Way(giver.At, first.At) is not Route one || Way(receiver.At, second.At) is not Route other || !Apart(one, other)) return null;
        float a = Seconds(giver, first, one), b = Seconds(receiver, second, other);
        return new(middle, turn, first, second, one, other, a, b, Cost(a, b));
    }

    /// <summary>Whether both can stand there and nothing is between them where they reach.</summary>
    public bool Free(Stance giver, Stance receiver) => Clear(giver.At, Square.StandGrid) && Clear(receiver.At, Square.StandGrid)
        && ReachedAcross.All(part => Clear(Vector3.Lerp(giver.At, receiver.At, part), Square.WalkGrid));

    /// <summary>
    /// The way between two points for one who walks, or none. Who stands where something was put down close by, in a cell that is shut now,
    /// first steps out to the nearest that is not, as the crowd does.
    /// </summary>
    public Route? Way(Vector3 from, Vector3 to)
    {
        if (Out(from) is not Vector3 open || Between(open, to) is not Route rest) return null;
        return open == from ? rest : new([from, .. rest.Points], Vector3.Distance(from, open) + rest.Length);
    }

    /// <summary>Where one stands with room on the floor: there, or in the nearest cell in which one does.</summary>
    private Vector3? Out(Vector3 from)
    {
        if (Clear(from, Square.WalkGrid)) return from;
        static float Middle(float along, int cells) => (MathF.Floor(along / Square.Cell) + cells + 0.5f) * Square.Cell;
        IEnumerable<int> about = Enumerable.Range(-StepsOut, 2 * StepsOut + 1);
        return about.SelectMany(x => about.Select(z => new Vector3(Middle(from.X, x), 0, Middle(from.Z, z))))
            .OrderBy(one => Vector3.DistanceSquared(one, from)).Select(one => (Vector3?)one).FirstOrDefault(one => Clear(one!.Value, Square.WalkGrid));
    }

    private Route? Between(Vector3 from, Vector3 to)
    {
        queries++;
        NavigationStepResult found = engine.Spatial.EvaluateNavigationStep(new(square.Session, from, to, 1, Budget, Square.WalkGrid, ReadOnlyMemory<ulong>.Empty));
        if (found.Outcome != NavigationPathOutcome.Reached) return null;
        ReadOnlySpan<PlanarNavCell> cells = found.Path.Span;
        List<Vector3> points = [from];
        // The ends are the points asked about rather than the middles of their cells.
        for (int index = 1; index + 1 < cells.Length; index++) points.Add(new((cells[index].X + 0.5f) * Square.Cell, 0, (cells[index].Z + 0.5f) * Square.Cell));
        points.Add(to);
        float length = 0;
        for (int index = 1; index < points.Count; index++) length += Vector3.Distance(points[index - 1], points[index]);
        return new([.. points], length);
    }

    /// <summary>The yaw one sets out with who takes a way as straight as it can be walked, as the crowd does, and not from cell to cell.</summary>
    public float SetsOut(Route way, float yaw)
    {
        for (int part = Sights; part > 0; part--)
        {
            Vector3 to = way.Points[(way.Points.Length - 1) * part / Sights], along = to - way.Points[0];
            int looks = (int)MathF.Ceiling(along.Length() / Square.Cell);
            if (looks > 0 && Enumerable.Range(1, looks).All(look => Clear(way.Points[0] + along * look / looks, Square.WalkGrid))) return Stance.YawOf(along);
        }
        return way.Heading(yaw);
    }

    /// <summary>Whether a body has room there and its feet on the floor: close by something low the grid may have it stand on the edge of that.</summary>
    private bool Clear(Vector3 at, ulong grid)
    {
        queries++;
        NavigationWaypointReadout found = engine.Spatial.EvaluateNavigationWaypoint(new(square.Session, at, at, 1, Budget, grid, ReadOnlyMemory<ulong>.Empty));
        return found.Outcome == NavigationPathOutcome.Reached && MathF.Abs(found.Start.Y - at.Y) < Level;
    }

    private float Cost(float a, float b) => MathF.Max(a, b) + taste.BothWalk * (a + b) + taste.OneWaits * MathF.Abs(a - b);

    /// <summary>Places along the way from one to the other, on it and beside it, those that can be cheapest first.</summary>
    private List<(Vector3 Middle, float Turn, float Least)> Candidates(Formation formation, Comer giver, Comer receiver, Route between)
    {
        // The formation's own direction from giver to receiver.
        float own = Stance.YawOf(formation.Receiver.At - formation.Giver.At);
        List<(Vector3, float, float)> all = [];
        foreach (float part in (float[])[giver.Speed / (giver.Speed + receiver.Speed), .. Parts])
        {
            (Vector3 on, Vector3 along) = Along(between, part * between.Length);
            foreach (float aside in Aside)
            {
                Vector3 middle = on + new Vector3(-along.Z, 0, along.X) * aside;
                if (MathF.Abs(middle.X) > Square.HalfX || MathF.Abs(middle.Z) > Square.HalfZ) continue;
                for (int index = 0; index < Turns; index++)
                {
                    float turn = Stance.YawOf(along) - own + index * MathF.Tau / Turns;
                    (Stance first, Stance second) = formation.At(middle, turn);
                    // No way is shorter than the straight one.
                    all.Add((middle, turn, Cost(Vector3.Distance(giver.At, first.At) / giver.Speed, Vector3.Distance(receiver.At, second.At) / receiver.Speed)));
                }
            }
        }
        // Those of one cost stay as they came, so that the same question always has the same answer.
        return [.. all.OrderBy(one => one.Item3)];
    }

    private static (Vector3 At, Vector3 Along) Along(Route way, float metres)
    {
        for (int index = 1; index < way.Points.Length; index++)
        {
            Vector3 step = way.Points[index] - way.Points[index - 1];
            float length = step.Length();
            if (metres > length && index + 1 < way.Points.Length)
            {
                metres -= length;
                continue;
            }
            Vector3 at = way.Points[index - 1] + step * (length > 0 ? Math.Clamp(metres / length, 0, 1) : 0);
            // The direction of the way as a whole here, not of one step from cell to cell.
            Vector3 wide = way.Points[Math.Min(way.Points.Length - 1, index + Around)] - way.Points[Math.Max(0, index - 1 - Around)];
            return (at, wide.LengthSquared() > 1e-6f ? Vector3.Normalize(wide) : -Vector3.UnitZ);
        }
        return (way.Points[0], -Vector3.UnitZ);
    }

    private float Seconds(Comer comer, Stance stop, Route way)
    {
        float seconds = way.Length / comer.Speed;
        float heads = way.Heading(comer.Yaw), comes = way.Coming(heads);
        return seconds + taste.TurnsOnTheWay * (MathF.Abs(Stance.Turn(comer.Yaw, heads)) + MathF.Abs(Stance.Turn(heads, comes)))
            + taste.TurnsAtTheEnd * MathF.Abs(Stance.Turn(comes, stop.Yaw));
    }

    /// <summary>
    /// Whether two ways keep out of one another's. Two who are closer than that already may walk apart: they need no more room than
    /// they have now, and more with every metre they walk.
    /// </summary>
    public bool Apart(Route one, Route other)
    {
        float now = Vector3.Distance(one.Points[0], other.Points[0]), first = 0;
        for (int a = 0; a < one.Points.Length; a++)
        {
            if (a > 0) first += Vector3.Distance(one.Points[a - 1], one.Points[a]);
            float second = 0;
            for (int b = 0; b < other.Points.Length; b++)
            {
                if (b > 0) second += Vector3.Distance(other.Points[b - 1], other.Points[b]);
                float room = MathF.Min(taste.WaysApart, now + MathF.Max(first, second));
                if (a + b > 0 && Vector3.DistanceSquared(one.Points[a], other.Points[b]) < room * room) return false;
            }
        }
        return true;
    }
}
