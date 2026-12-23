using System.Numerics;
using Rusty.Engine;

namespace CsharpVoxelBodies;

/// <summary>
/// The person walking the hall: an upright capsule in the same Dynamics world, so walls, holes and
/// fallen pieces stop it as the cells they are.
/// </summary>
internal sealed class Walker : IDisposable
{
    private const float Radius = 0.28f, HalfHeight = 0.56f, Mass = 80;
    private const float EyeAboveCenter = 0.68f;
    private const float WalkSpeed = 2.6f, RunSpeed = 4.6f, JumpSpeed = 3.4f, GroundReach = 0.12f, LowestHeight = -4;
    private static readonly AxisLocks Upright = new(false, false, false, true, true, true);

    private readonly IDynamicsService dynamics;
    private readonly DynamicsWorld world;
    private readonly DynamicsBody body;
    private readonly Vector3 start;

    /// <param name="eye">Where its eyes start.</param>
    public Walker(IDynamicsService dynamics, DynamicsWorld world, Vector3 eye)
    {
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

    public void Dispose() => body.Dispose();

    private void Place(Vector3 center)
    {
        dynamics.Reset(new(body, At(center), Vector3.Zero, Vector3.Zero, false));
        Center = center;
    }

    private bool OnGround() => dynamics.CastRay(new DynamicsRayCastRequest(
        world, Center, -Vector3.UnitY, HalfHeight + Radius + GroundReach) with { Ignore = body }).Hit;

    private static Transform At(Vector3 center) => new(center, Quaternion.Identity, Vector3.One);

    /// <summary>No friction: its speed is what it wants, and it does not hang on a wall.</summary>
    private static DynamicsBodyProperties Moving(Vector3 velocity, bool present) =>
        new(Mass, default, velocity, Vector3.Zero, Upright, 0, 0, 1, 0, 0, uint.MaxValue, uint.MaxValue, present, false, true);
}
