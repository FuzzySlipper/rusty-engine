using System.Numerics;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>
/// A trunk as a body: a tapering round bole of green or dry wood, its boughs weighing on it and catching the
/// wind. Green limbs hold it up where it lies; dead ones are too brittle to, and snap off as it comes down.
/// </summary>
internal readonly record struct Bole(float Length, float FootRadius, float TopRadius, float Density, float CrownShare, float CrownArea, Limb[] Limbs, bool Brittle = false)
{
    private const int Lengths = 6;
    internal static readonly Bole Snag = new(SnagLook.Height, SnagLook.FootRadius, SnagLook.TopRadius, 610, 0.02f, 0, SnagLook.Stubs, Brittle: true);
    private static readonly Bole
        Oak = new(9, 0.42f, 0.16f, 860, 0.5f, 34, Crown(9, 0.35f, 3.4f, 0.09f)),
        Birch = new(12, 0.2f, 0.05f, 780, 0.3f, 14, Crown(12, 0.4f, 1.6f, 0.03f)),
        Pine = new(18, 0.33f, 0.05f, 720, 0.3f, 22, Crown(18, 0.45f, 2, 0.04f));

    internal static Bole Of(uint species) => species switch
    {
        Land.Oak => Oak,
        Land.Birch => Birch,
        _ => Pine,
    };

    /// <summary>The boughs a crown lies on when it is down: around the trunk from a share of its height up, shorter toward the top.</summary>
    private static Limb[] Crown(float length, float from, float reach, float radius) => Enumerable.Range(0, 9).Select(bough =>
    {
        const float golden = 2.4f, rise = 0.6f, shorter = 0.6f;
        float share = bough / 9f, up = float.Lerp(from, 0.95f, share);
        Vector3 foot = new(0, up * length, 0), out_ = new(MathF.Sin(bough * golden), rise, MathF.Cos(bough * golden));
        return new Limb(foot, foot + out_ * (reach * (1 - shorter * share)), radius);
    }).ToArray();

    /// <summary>The bole and the boughs that hold, as a body meets them, about the middle of its length: round lengths, each a little thinner than the one below.</summary>
    internal BodyShape Shape(float scale, Quaternion yaw)
    {
        BodyShape shape = new();
        float half = Length / 2;
        for (int part = 0; part < Lengths; part++)
        {
            float from = part / (float)Lengths, to = (part + 1f) / Lengths;
            shape.Cylinder(Vector3.UnitY * ((from * Length - half) * scale), Vector3.UnitY * ((to * Length - half) * scale),
                float.Lerp(FootRadius, TopRadius, (from + to) / 2) * scale);
        }
        if (Brittle) return shape;
        foreach (Limb limb in Limbs)
        {
            Vector3 At(Vector3 from) => Vector3.Transform(from - Vector3.UnitY * half, yaw) * scale;
            shape.Capsule(At(limb.From), At(limb.To), limb.Radius * scale);
        }
        return shape;
    }

    internal float Volume => MathF.PI * Length / 3 * (FootRadius * FootRadius + FootRadius * TopRadius + TopRadius * TopRadius);
    internal float Mass => Density * Volume * (1 + CrownShare);
    /// <summary>The radius of a round pole of the same length and volume.</summary>
    internal float Girth => MathF.Sqrt(Volume / (MathF.PI * Length));
    /// <summary>How far up from its foot it balances.</summary>
    internal float Balance => Length / 4 * (FootRadius * FootRadius + 2 * FootRadius * TopRadius + 3 * TopRadius * TopRadius)
        / (FootRadius * FootRadius + FootRadius * TopRadius + TopRadius * TopRadius);
}

/// <summary>The felled trees: each falls, rolls, floats and drifts as a body in the ship's own world, and takes the same wind.</summary>
internal sealed class Timber : IDisposable
{
    private const ulong FirstId = 200, FirstStickId = 300;
    private const float Friction = 0.75f, SpinDamping = 0.25f, CrownDamping = 1.6f, Push = 0.34f;
    /// <summary>What the water does to a body without a hull, a second.</summary>
    internal const float WaterDrag = 0.35f, WaterSpinDrag = 0.7f;
    private const float AirDensity = 1.225f, PoleDrag = 1.1f, CrownDrag = 0.4f;
    /// <summary>A stub that snapped off: how thick, how fast it is flung out, how fast it turns, and how much of the trunk's own speed it keeps.</summary>
    private const float StickRadius = 0.04f, Flung = 2.2f, Tumbles = 5, Keeps = 0.4f;
    /// <summary>Trunks meet everything but the sticks, which they press into the sand: under a log's side one would hold it like a chock.</summary>
    private const uint Trunks = 2;
    /// <summary>A trunk that fell at least this fast and was stopped to this share of it within a step has crashed.</summary>
    private const float CrashSpeed = 2, CrashShare = 0.6f;
    /// <summary>The top of the sea runs before the wind at this share of its speed.</summary>
    private const float SurfaceDrift = 0.03f;

    private readonly IEngineContext engine;
    private readonly DynamicsWorld world;
    private readonly SnagLook dead;
    private readonly List<Trunk> trunks = [];
    private readonly List<Stick> sticks = [];

    internal Timber(IEngineContext engine, DynamicsWorld world, SnagLook dead) => (this.engine, this.world, this.dead) = (engine, world, dead);

    private sealed class Trunk
    {
        internal required DynamicsBody Body;
        internal required Appearance Look;
        internal required Bole Bole;
        internal required float Scale;
        internal required Quaternion Yaw;
        internal DynamicsReadout Now;
        internal Vector3 Along => Vector3.Transform(Vector3.UnitY, Now.Transform.Rotation);
        internal Vector3 Foot => Now.Transform.Translation - Along * (Bole.Length * Scale / 2);
    }

    private sealed class Stick
    {
        internal required DynamicsBody Body;
        internal required float Length, Scale;
        internal Transform Pose;
    }

    internal IEnumerable<DynamicsBody> Bodies => trunks.Select(trunk => trunk.Body).Concat(sticks.Select(stick => stick.Body));
    internal DynamicsReadout? Last => trunks.Count > 0 ? trunks[^1].Now : null;

    /// <summary>Places along the last trunk felled, from its foot to its top.</summary>
    internal IEnumerable<Vector3> LastLies(int places)
    {
        if (trunks.Count == 0) yield break;
        Trunk trunk = trunks[^1];
        for (int place = 0; place < places; place++) yield return trunk.Foot + trunk.Along * (trunk.Bole.Length * trunk.Scale * place / (places - 1));
    }

    /// <summary>The draft of a round pole of this bole's girth and weight, lying level: how deep its lowest line lies.</summary>
    internal static float Draft(Bole bole)
    {
        // The share of a circle under a line a depth below its top, found by halving.
        float share = float.Min(bole.Density / DynamicsOceanEntry.SeaWaterDensity, 1), low = 0, high = 2 * bole.Girth, r = bole.Girth;
        for (int step = 0; step < 40; step++)
        {
            float depth = (low + high) / 2, angle = 2 * MathF.Acos(float.Clamp(1 - depth / r, -1, 1));
            if ((angle - MathF.Sin(angle)) / MathF.Tau < share) low = depth;
            else high = depth;
        }
        return low;
    }

    /// <summary>Lets a cut tree go: upright still, and leaning the way it was pushed.</summary>
    internal void Add(Appearance look, Bole bole, VegetationCopy tree, Vector2 toward)
    {
        toward = Vector2.Normalize(toward);
        float scale = tree.Scale, length = bole.Length * scale, girth = bole.Girth * scale, mass = bole.Mass * scale * scale * scale;
        Vector3 foot = new((float)tree.X, (float)tree.Y + Woods.Sink, (float)tree.Z);
        float across = mass * length * length / 12, about = mass * girth * girth / 2 * (1 + 12 * bole.CrownShare);
        DynamicsMassPolicy weight = new(DynamicsMassPolicyKind.Explicit,
            new DynamicsExplicitMassProperties(new(0, bole.Balance * scale - length / 2, 0), new Vector3(across, about, across), Quaternion.Identity));
        Vector3 turn = new Vector3(toward.Y, 0, -toward.X) * Push;
        Vector3 middle = foot + Vector3.UnitY * (length / 2);
        DynamicsBody body = engine.Dynamics.CreateBody(world, new(middle, Quaternion.Identity, Vector3.One), bole.Shape(scale, tree.Rotation),
            new DynamicsBodyProperties(mass, weight, Vector3.Cross(turn, Vector3.UnitY * (length / 2)), turn, default, 0,
                bole.CrownArea > 0 ? CrownDamping : SpinDamping, 1, Friction, 0, Trunks, uint.MaxValue, true, false, false));
        trunks.Add(new() { Body = body, Look = look, Bole = bole, Scale = scale, Yaw = tree.Rotation, Now = engine.Dynamics.Read(new(body)) });
    }

    /// <summary>What the wind does to each during the coming step, and the water it drives.</summary>
    internal IEnumerable<DynamicsAction> Blow(Vector2 wind)
    {
        foreach (Trunk trunk in trunks)
        {
            float under = trunk.Now.Water.SubmergedFraction, scale = trunk.Scale;
            Vector3 air = new Vector3(wind.X, 0, wind.Y) - trunk.Now.LinearVelocity;
            float area = PoleDrag * 2 * trunk.Bole.Girth * trunk.Bole.Length * scale * scale * (1 - under) + CrownDrag * trunk.Bole.CrownArea * scale * scale * (1 - 0.6f * under);
            Vector3 push = air * (0.5f * AirDensity * area * air.Length());
            float mass = trunk.Bole.Mass * scale * scale * scale;
            Vector3 drift = new Vector3(wind.X, 0, wind.Y) * (SurfaceDrift * WaterDrag * under * mass);
            yield return new(trunk.Body, push with { Y = 0 } + drift, default, default, default, under > 0);
        }
    }

    /// <summary>Where each is after a step. True when there are new bodies: a dead tree crashed, and its stubs flew off.</summary>
    internal bool Follow(ReadOnlySpan<DynamicsBodyFact> facts)
    {
        for (int index = 0; index < sticks.Count; index++) sticks[index].Pose = facts[trunks.Count + index].Readout.Transform;
        int before = sticks.Count;
        for (int index = 0; index < trunks.Count; index++)
        {
            Trunk trunk = trunks[index];
            Vector3 was = trunk.Now.LinearVelocity, spun = trunk.Now.AngularVelocity;
            trunk.Now = facts[index].Readout;
            if (trunk.Bole.Brittle && trunk.Look != dead.Bare && was.Y < -CrashSpeed && trunk.Now.LinearVelocity.Y > was.Y * CrashShare) Snap(trunk, was, spun);
        }
        return sticks.Count > before;
    }

    /// <summary>Each stub goes its own way from where it grew. Those the trunk came down on are driven into the sand.</summary>
    private void Snap(Trunk trunk, Vector3 velocity, Vector3 spin)
    {
        trunk.Look = dead.Bare;
        Transform pose = trunk.Now.Transform;
        foreach (Limb limb in trunk.Bole.Limbs)
        {
            Vector3 At(Vector3 from) => trunk.Foot + Vector3.Transform(from * trunk.Scale, pose.Rotation * trunk.Yaw);
            float up = limb.From.Y / trunk.Bole.Length;
            Vector3 out_ = Vector3.Normalize(limb.To - limb.From), bark = At(limb.From + out_ * float.Lerp(trunk.Bole.FootRadius, trunk.Bole.TopRadius, up)), tip = At(limb.To);
            Vector3 middle = (bark + tip) / 2, away = Vector3.Normalize(tip - bark);
            float length = Vector3.Distance(bark, tip), radius = StickRadius * trunk.Scale;
            if (MathF.Min(bark.Y, tip.Y) < Land.Height(middle.X, middle.Z) + radius) continue;
            Quaternion turn = Quaternion.Normalize(new(Vector3.Cross(Vector3.UnitY, away), 1 + away.Y));
            Vector3 flies = (velocity + Vector3.Cross(spin, middle - pose.Translation)) * Keeps + away * Flung;
            DynamicsBodyProperties properties = new(trunk.Bole.Density * MathF.PI * radius * radius * length, default, flies, Vector3.Cross(Vector3.UnitY, away) * Tumbles, default,
                0, SpinDamping, 1, Friction, 0, uint.MaxValue, ~Trunks, true, false, false);
            Transform at = new(middle, turn, Vector3.One);
            sticks.Add(new() { Body = engine.Dynamics.CreateCapsuleBody(new(world, new(at, MathF.Max(length / 2 - radius, 0), radius, properties))), Length = length, Scale = trunk.Scale, Pose = at });
        }
    }

    internal IEnumerable<AppearanceFact> Facts() =>
        trunks.Select((trunk, index) => Fact(index, new(trunk.Foot, trunk.Now.Transform.Rotation * trunk.Yaw, new(trunk.Scale)), trunk.Look))
            .Concat(sticks.Select((stick, index) => new AppearanceFact(FirstStickId + (ulong)index, false, 0,
                stick.Pose with { Scale = new(stick.Scale, stick.Length, stick.Scale) }, dead.Stick, true, RenderLayer.Scene, ShadowCasting.Cast)));

    /// <summary>A tree cut and not yet falling, where it stood.</summary>
    internal AppearanceFact Stands(Appearance look, VegetationCopy tree) =>
        Fact(trunks.Count, new(new((float)tree.X, (float)tree.Y, (float)tree.Z), tree.Rotation, new(tree.Scale)), look);

    private static AppearanceFact Fact(int index, Transform at, Appearance look) =>
        new(FirstId + (ulong)index, false, 0, at, look, true, RenderLayer.Scene, ShadowCasting.Cast);

    public void Dispose()
    {
        foreach (DynamicsBody body in Bodies) body.Dispose();
        trunks.Clear();
        sticks.Clear();
    }
}
