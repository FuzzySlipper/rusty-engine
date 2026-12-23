using System.Numerics;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>A trunk as a body: a tapering round bole of green or dry wood, its boughs weighing on it and catching the wind.</summary>
internal readonly record struct Bole(float Length, float FootRadius, float TopRadius, float Density, float CrownShare, float CrownArea)
{
    internal static readonly Bole Snag = new(SnagLook.Height, SnagLook.FootRadius, SnagLook.TopRadius, 610, 0.02f, 0);

    internal static Bole Of(uint species) => species switch
    {
        Land.Oak => new(9, 0.42f, 0.16f, 860, 0.5f, 34),
        Land.Birch => new(12, 0.2f, 0.05f, 780, 0.3f, 14),
        _ => new(18, 0.33f, 0.05f, 720, 0.3f, 22),
    };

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
    private const ulong FirstId = 200;
    private const float Friction = 0.75f, SpinDamping = 0.25f, CrownDamping = 1.6f, Push = 0.34f;
    /// <summary>What the water does to a body without a hull, a second.</summary>
    internal const float WaterDrag = 0.35f, WaterSpinDrag = 0.7f;
    private const float AirDensity = 1.225f, PoleDrag = 1.1f, CrownDrag = 0.4f;
    /// <summary>The top of the sea runs before the wind at this share of its speed.</summary>
    private const float SurfaceDrift = 0.03f;

    private readonly IEngineContext engine;
    private readonly DynamicsWorld world;
    private readonly List<Trunk> trunks = [];

    internal Timber(IEngineContext engine, DynamicsWorld world) => (this.engine, this.world) = (engine, world);

    private sealed class Trunk
    {
        internal required DynamicsBody Body;
        internal required Appearance Look;
        internal required Bole Bole;
        internal required float Scale;
        internal required Quaternion Yaw;
        internal DynamicsReadout Now;
    }

    internal int Count => trunks.Count;
    internal IEnumerable<DynamicsBody> Bodies => trunks.Select(trunk => trunk.Body);
    internal DynamicsReadout? Last => trunks.Count > 0 ? trunks[^1].Now : null;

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
        DynamicsBody body = engine.Dynamics.CreateCapsuleBody(new(world, new(new(middle, Quaternion.Identity, Vector3.One), length / 2 - girth, girth,
            new DynamicsBodyProperties(mass, weight, Vector3.Cross(turn, Vector3.UnitY * (length / 2)), turn, default, 0,
                bole.CrownArea > 0 ? CrownDamping : SpinDamping, 1, Friction, 0, uint.MaxValue, uint.MaxValue, true, false, false))));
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

    internal void Follow(ReadOnlySpan<DynamicsBodyFact> facts)
    {
        for (int index = 0; index < trunks.Count; index++) trunks[index].Now = facts[index].Readout;
    }

    internal IEnumerable<AppearanceFact> Facts() => trunks.Select((trunk, index) =>
    {
        Transform pose = trunk.Now.Transform;
        Vector3 foot = pose.Translation - Vector3.Transform(Vector3.UnitY * (trunk.Bole.Length * trunk.Scale / 2), pose.Rotation);
        return Fact(index, new(foot, pose.Rotation * trunk.Yaw, new(trunk.Scale)), trunk.Look);
    });

    /// <summary>A tree cut and not yet falling, where it stood.</summary>
    internal AppearanceFact Stands(Appearance look, VegetationCopy tree) =>
        Fact(trunks.Count, new(new((float)tree.X, (float)tree.Y, (float)tree.Z), tree.Rotation, new(tree.Scale)), look);

    private static AppearanceFact Fact(int index, Transform at, Appearance look) =>
        new(FirstId + (ulong)index, false, 0, at, look, true, RenderLayer.Scene, ShadowCasting.Cast);

    public void Dispose()
    {
        foreach (Trunk trunk in trunks) trunk.Body.Dispose();
        trunks.Clear();
    }
}
