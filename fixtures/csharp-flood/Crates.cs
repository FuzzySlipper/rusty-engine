using System.Numerics;
using Rusty.Engine;

namespace CsharpFlood;

/// <summary>The crates, which fall, float and are carried off, and the gate as they meet it.</summary>
internal sealed class Crates : IDisposable
{
    /// <summary>Light wood with air in it: a third of it is under water.</summary>
    private const float Density = 330, ShotImpulse = 40, Reach = 60;
    private const int Substeps = 1;
    private static readonly Vector3 Gravity = new(0, -9.81f, 0);

    private static readonly (Vector3 At, float Half, float Turn)[] Stacked =
    [
        (new(3.2f, 4.7f, 1.6f), 0.4f, 0.2f), (new(4.2f, 4.65f, 2.6f), 0.35f, 0.7f), (new(3.3f, 5.5f, 1.65f), 0.3f, 0.5f), (new(6.3f, 4.6f, 3.4f), 0.3f, 1.1f),
        (new(10.7f, 3.2f, 2.9f), 0.4f, 0.3f), (new(9.2f, 3.15f, 2.9f), 0.35f, 0.9f),
    ];

    private readonly IEngineContext engine;
    private readonly DynamicsWorld world;
    private readonly DynamicsBody gate;
    private readonly DynamicsBody[] bodies;

    public Crates(IEngineContext engine, Works works)
    {
        this.engine = engine;
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(Gravity));
        engine.Dynamics.BindWorldCollision(new(world, works.Session));
        VoxelPlaceSolid leaf = works.Gate;
        gate = Box(new(leaf.Center, leaf.Rotation, Vector3.One), leaf.HalfExtents, 1);
        engine.Dynamics.MoveBodyKinematic(new(gate, new(leaf.Center, leaf.Rotation, Vector3.One)));
        bodies = [.. Stacked.Select(crate => Box(
            new(crate.At, Quaternion.CreateFromAxisAngle(Vector3.UnitY, crate.Turn), Vector3.One), new(crate.Half), Density * MathF.Pow(2 * crate.Half, 3)))];
        engine.Dynamics.SetWater(new DynamicsWaterRequest(world, works.Place, bodies));
    }

    public int Count => bodies.Length;

    /// <summary>Where each is, with its size as the scale.</summary>
    public IEnumerable<(Transform At, DynamicsReadout Moves)> Read()
    {
        for (int at = 0; at < bodies.Length; at++)
        {
            DynamicsReadout now = engine.Dynamics.Read(new(bodies[at]));
            yield return (now.Transform with { Scale = new(Stacked[at].Half * 2) }, now);
        }
    }

    public void Step(Works works, float seconds)
    {
        VoxelPlaceSolid leaf = works.Gate;
        engine.Dynamics.MoveBodyKinematic(new(gate, new(leaf.Center, leaf.Rotation, Vector3.One)));
        engine.Dynamics.Step(new(world, seconds, Substeps, default));
    }

    /// <summary>Knocks the crate that a shot meets before <paramref name="reach"/>.</summary>
    public bool Knock(Vector3 from, Vector3 along, float reach)
    {
        DynamicsRayHit hit = engine.Dynamics.CastRay(new(world, from, along, Math.Min(reach, Reach)));
        DynamicsBody? body = hit.Hit ? bodies.FirstOrDefault(body => body == hit.Body) : null;
        if (body is null) return false;
        engine.Dynamics.ApplyPointImpulse(new(body, hit.Point, along * ShotImpulse));
        return true;
    }

    public void Dispose()
    {
        foreach (DynamicsBody body in bodies) body.Dispose();
        gate.Dispose();
        world.Dispose();
    }

    private DynamicsBody Box(Transform at, Vector3 half, float mass) => engine.Dynamics.CreateCuboidBody(new(world,
        new DynamicsCuboidBodyConfig(at, half, new DynamicsBodyProperties(mass, default, Vector3.Zero, Vector3.Zero, default,
            0, 0.2f, 1, 0.5f, 0.1f, uint.MaxValue, uint.MaxValue, true, false, false))));
}
