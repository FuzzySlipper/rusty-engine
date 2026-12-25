using System.Numerics;
using Rusty.Engine;

namespace CsharpImpacts;

/// <summary>
/// The person walking the yard: an upright capsule in the same Dynamics world. No contact of its body makes a sound
/// (<c>Impacts.Silence</c>); its steps are blows of their own.
/// </summary>
internal sealed class Walker : IDisposable
{
    private const float Radius = 0.28f, HalfHeight = 0.56f, Mass = 80;
    private const float EyeAboveCenter = 0.68f;
    /// <summary>What a boot comes down with, and how far apart they do.</summary>
    private const float StepMass = 2.2f, StepSpeed = 1.1f, RunningStepSpeed = 1.9f, Stride = 0.75f, RunningStride = 1.15f;
    public const float WalkSpeed = 2.6f, RunSpeed = 4.6f;
    private const float JumpSpeed = 3.4f, GroundReach = 0.12f, LowestHeight = -4;
    private static readonly AxisLocks Upright = new(false, false, false, true, true, true);

    private readonly IDynamicsService dynamics;
    private readonly DynamicsWorld world;
    private readonly DynamicsBody body;
    private readonly Yard yard;
    private readonly Vector3 start;
    private float walked;

    /// <param name="eye">Where its eyes start.</param>
    public Walker(IDynamicsService dynamics, DynamicsWorld world, Yard yard, Vector3 eye)
    {
        this.yard = yard;
        this.dynamics = dynamics;
        this.world = world;
        start = eye - Vector3.UnitY * EyeAboveCenter;
        Center = start;
        body = dynamics.CreateCapsuleBody(new(world, new(At(start), HalfHeight, Radius, Moving(Vector3.Zero, true))));
    }

    public DynamicsBodyReference Body => body;
    public Vector3 Center { get; private set; }
    public Vector3 Eye => Center + Vector3.UnitY * EyeAboveCenter;

    /// <summary>
    /// Sets how it wants to move, before the world's step. Not <paramref name="present"/>, nothing
    /// meets it and it stays where it is.
    /// </summary>
    public void Walk(Vector3 direction, bool run, bool jump, bool present)
    {
        Vector3 velocity = Vector3.Zero;
        if (present)
        {
            velocity = direction * (run ? RunSpeed : WalkSpeed);
            velocity.Y = dynamics.Read(new(body)).LinearVelocity.Y;
            if (jump && OnGround()) velocity.Y = JumpSpeed;
        }
        dynamics.UpdateBody(new(body, Moving(velocity, present)));
    }

    /// <summary>Where the world's step left it.</summary>
    public void Follow()
    {
        Center = dynamics.Read(new(body)).Transform.Translation;
        if (Center.Y < LowestHeight) Place(start);
    }

    public void PlaceEye(Vector3 eye) => Place(eye - Vector3.UnitY * EyeAboveCenter);

    /// <summary>The blow of a step on the ground it stands on, when it has come a stride since the last.</summary>
    public (Vector3 At, float Mass, float Speed)? Footfall(Vector3 from, bool run)
    {
        Vector3 moved = Center - from;
        walked += new Vector2(moved.X, moved.Z).Length();
        if (walked < (run ? RunningStride : Stride) || !OnGround()) return null;
        walked = 0;
        return (Center - Vector3.UnitY * (HalfHeight + Radius), StepMass, run ? RunningStepSpeed : StepSpeed);
    }

    public void Dispose() => body.Dispose();

    private void Place(Vector3 center)
    {
        dynamics.Reset(new(body, At(center), Vector3.Zero, Vector3.Zero, false));
        Center = center;
    }

    private bool OnGround()
    {
        const float Reach = HalfHeight + Radius + GroundReach;
        return yard.Along(Center, -Vector3.UnitY, Reach) is not null
            || dynamics.CastRay(new DynamicsRayCastRequest(world, Center, -Vector3.UnitY, Reach) with { Ignore = body }).Hit;
    }

    private static Transform At(Vector3 center) => new(center, Quaternion.Identity, Vector3.One);

    /// <summary>No friction: its speed is what it wants, and it does not hang on a wall.</summary>
    private static DynamicsBodyProperties Moving(Vector3 velocity, bool present) =>
        new(Mass, default, velocity, Vector3.Zero, Upright, 0, 0, 1, 0, 0, uint.MaxValue, uint.MaxValue, present, false, true);
}
