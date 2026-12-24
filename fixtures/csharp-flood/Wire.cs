using System.Numerics;
using Rusty.Engine;

namespace CsharpFlood;

/// <summary>
/// A torn cable that hangs to just over the iron in the lower hall's floor. The Engine says what it reaches through water
/// and iron from there; how strong that is, whom it hurts and what it looks like are the product's.
/// </summary>
internal sealed class Wire
{
    /// <summary>How far it goes, in metres along its way.</summary>
    public const float Reach = 14;

    /// <summary>What conducts besides water. The rest of the works is painted.</summary>
    private static readonly uint[] Conducts = [(uint)Stuff.Iron, (uint)Stuff.Grate, (uint)Stuff.Gate];

    private const float AskEvery = 0.1f, ArcEvery = 0.06f, SparkEvery = 0.22f;
    private const int MostArcs = 34, Bends = 5;

    private readonly IEngineContext engine;
    private readonly Random random = new(12404);
    private readonly List<Transform> arcs = [];
    private VoxelPlaceShocked[] reached = [];
    private float asked, drawn, sparked;
    private ulong seed;

    public Wire(IEngineContext engine) => this.engine = engine;

    /// <summary>Where the bare end hangs.</summary>
    public static Vector3 End { get; } = new Vector3(77.5f, Plan.Rail.Y1 + 0.3f, 32.5f) * Plan.Voxel;

    public bool Live { get; set; }

    /// <summary>What it reaches, from near to far.</summary>
    public ReadOnlySpan<VoxelPlaceShocked> Reached => reached;

    /// <summary>How far it goes to whoever is in the works, if it reaches them.</summary>
    public float? Person { get; private set; }

    /// <summary>How long the last answer took.</summary>
    public TimeSpan Took { get; private set; }

    /// <summary>Thin bars of light, each a piece of an arc.</summary>
    public IReadOnlyList<Transform> Arcs => arcs;

    /// <summary>What flickers over one of the places it reaches, or none.</summary>
    public Vector3? Glows { get; private set; }

    public void Step(Works works, Person person, float seconds)
    {
        if (!Live)
        {
            if (reached.Length == 0 && Person is null) return;
            (reached, Person, Glows) = ([], null, null);
            arcs.Clear();
            return;
        }
        if (Due(ref asked, AskEvery, seconds)) Ask(works, person);
        if (Due(ref drawn, ArcEvery, seconds)) Draw(person);
        if (reached.Length > 0 && Due(ref sparked, SparkEvery, seconds))
            engine.Presentation.EmitParticles(ParticleEffects.Sparks(End, Vector3.UnitY, seed++, 14, 3));
    }

    private void Ask(Works works, Person person)
    {
        long from = System.Diagnostics.Stopwatch.GetTimestamp();
        VoxelPlaceShockResult shock = engine.VoxelPlace.TraceShock(new(works.Place, End, Reach, Conducts) { Points = new[] { person.Feet } });
        Took = System.Diagnostics.Stopwatch.GetElapsedTime(from);
        reached = shock.Shocked.ToArray();
        VoxelPlaceShockPoint feet = shock.Points.Span[0];
        Person = feet.Reached ? feet.Distance : null;
    }

    /// <summary>Arcs between places it reaches and those it came to them by.</summary>
    private void Draw(Person person)
    {
        const float near = 1.7f, over = 0.04f, seldom = 0.3f, body = 0.5f;
        arcs.Clear();
        Glows = null;
        if (reached.Length == 0) return;
        Glows = reached[random.Next(reached.Length)].At + new Vector3(0, 0.25f, 0);
        Vector3 raise = new(0, over, 0);
        Arc(End, reached[0].At + raise);
        for (int arc = 0; arc < Math.Min(MostArcs, reached.Length); arc++)
        {
            int to = random.Next(reached.Length);
            if (reached[to].Kind == VoxelPlaceShockedKind.UnderWater && random.NextSingle() > seldom) continue;
            int from = -1;
            float least = near;
            for (int at = 0; at < to; at++)
                if (Vector3.Distance(reached[at].At, reached[to].At) is float apart && apart < least)
                    (from, least) = (at, apart);
            if (from >= 0) Arc(reached[from].At + raise, reached[to].At + raise);
        }
        if (Person is null) return;
        for (int arc = 0; arc < 3; arc++)
            Arc(person.Feet, person.Feet + new Vector3(random.NextSingle() - 0.5f, 1.5f + random.NextSingle(), random.NextSingle() - 0.5f) * body);
    }

    private void Arc(Vector3 from, Vector3 to)
    {
        const float strays = 0.13f, thick = 0.014f;
        float length = Vector3.Distance(from, to);
        Vector3 last = from;
        for (int bend = 1; bend <= Bends; bend++)
        {
            Vector3 next = Vector3.Lerp(from, to, (float)bend / Bends);
            if (bend < Bends)
                next += new Vector3(random.NextSingle() - 0.5f, random.NextSingle() * 0.5f, random.NextSingle() - 0.5f) * 2 * strays * length;
            Vector3 along = next - last;
            float far = along.Length();
            if (far > 1e-4f)
            {
                Quaternion turn = Quaternion.CreateFromYawPitchRoll(MathF.Atan2(along.X, along.Z), -MathF.Asin(along.Y / far), 0);
                arcs.Add(new((last + next) / 2, turn, new(thick, thick, far)));
            }
            last = next;
        }
    }

    private static bool Due(ref float since, float every, float seconds)
    {
        since += seconds;
        if (since < every) return false;
        since = 0;
        return true;
    }
}
