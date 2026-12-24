using System.Numerics;
using Rusty.Engine;

namespace CsharpVoyage;

/// <summary>
/// The barrels loose in a coaster's hold: bodies of their own that roll, slide and fall over as she moves. She
/// keeps the sea off them, so the water does not lift them.
/// </summary>
internal sealed class Barrels : IDisposable
{
    public static int Count => CoasterLook.Barrels.Length;
    private const float Mass = 90, Friction = 0.45f, Restitution = 0.15f;
    /// <summary>As it is drawn: a round middle to roll on between two narrower ends.</summary>
    private const float MiddleShare = 0.3f;
    private static readonly Quaternion Fore = Quaternion.CreateFromAxisAngle(Vector3.UnitX, MathF.PI / 2);

    private readonly IEngineContext engine;
    private readonly ulong firstId;
    private readonly DynamicsBody[] bodies;
    private readonly Transform[] poses = new Transform[Count];

    public Barrels(IEngineContext engine, DynamicsWorld world, ulong firstId, Transform ship)
    {
        this.engine = engine;
        this.firstId = firstId;
        Vector3 end = Vector3.UnitY * (CoasterLook.BarrelLength / 2);
        BodyShape shape = new BodyShape()
            .Cylinder(-end, end, (CoasterLook.BarrelEnd + CoasterLook.BarrelRadius) / 2)
            .Cylinder(-end * MiddleShare, end * MiddleShare, CoasterLook.BarrelRadius);
        DynamicsBodyProperties properties = new(Mass, default, default, default, default, 0, 0, 1, Friction, Restitution, uint.MaxValue, uint.MaxValue, true, false, false);
        bodies = Enumerable.Range(0, Count).Select(index => engine.Dynamics.CreateBody(world, Berth(ship, index), shape, properties)).ToArray();
        for (int index = 0; index < Count; index++) poses[index] = Berth(ship, index);
    }

    public IEnumerable<DynamicsBody> Bodies => bodies;

    /// <summary>Each barrel's place in the ship.</summary>
    public IEnumerable<Vector3> Aboard(Transform ship) =>
        poses.Select(pose => Vector3.Transform(pose.Translation - ship.Translation, Quaternion.Conjugate(ship.Rotation)));

    public void Follow(ReadOnlySpan<DynamicsBodyFact> facts)
    {
        for (int index = 0; index < Count; index++) poses[index] = facts[index].Readout.Transform;
    }

    /// <summary>Puts them back where they were stowed, moving with the ship.</summary>
    public void Stow(Transform ship, Vector3 velocity)
    {
        for (int index = 0; index < Count; index++)
        {
            poses[index] = Berth(ship, index);
            engine.Dynamics.Reset(new(bodies[index], poses[index], velocity, default, false));
        }
    }

    public IEnumerable<AppearanceFact> Facts(Appearance barrel) => poses.Select((pose, index) =>
        new AppearanceFact(firstId + (ulong)index, false, 0, pose, barrel, true, RenderLayer.Scene, ShadowCasting.Cast));

    public void Dispose()
    {
        foreach (DynamicsBody body in bodies) body.Dispose();
    }

    private static Transform Berth(Transform ship, int index)
    {
        (Vector3 at, bool lying) = CoasterLook.Barrels[index];
        return new(ship.Translation + Vector3.Transform(at, ship.Rotation), lying ? ship.Rotation * Fore : ship.Rotation, Vector3.One);
    }
}
