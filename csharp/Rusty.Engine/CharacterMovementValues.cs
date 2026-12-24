using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct CharacterControllerCommand
{
    /// <summary>Creates an ordinary walking/airborne command.</summary>
    public CharacterControllerCommand(Vector2 PlanarIntent, float HeadingYawRadians, bool JumpPressed, bool JumpHeld, bool CrouchRequested, Vector3 ExternalVelocity, Vector3 ExternalImpulse, float StepSeconds, ulong Sequence)
        : this(default, PlanarIntent, HeadingYawRadians, JumpPressed, JumpHeld, CrouchRequested, ExternalVelocity, ExternalImpulse, StepSeconds, Sequence) { }
}

public readonly partial record struct CharacterMovementRequest
{
    /// <summary>Creates a request whose climb rail, if it has one, stands still in the world.</summary>
    public CharacterMovementRequest(CharacterMovementMode Mode, float VerticalIntent, float Speed, float Acceleration, float Drag, Vector3 Minimum, Vector3 Maximum, float GravityScale, float Buoyancy, float ClimbReach)
        : this(Mode, VerticalIntent, Speed, Acceleration, Drag, Minimum, Maximum, GravityScale, Buoyancy, ClimbReach, default) { }

    /// <summary>
    /// Climbs along a straight rail, which the character's center follows: a ladder, a rope, a ledge.
    /// It may stand, lean or lie level.
    /// </summary>
    /// <param name="from">One end.</param>
    /// <param name="to">The other end.</param>
    /// <param name="intent">1 for all of <paramref name="speed"/> towards <paramref name="to"/>, -1 for the way back, 0 to hold on.</param>
    /// <param name="speed">In metres a second.</param>
    /// <param name="reach">How far from the rail the character takes hold of it, in metres.</param>
    /// <param name="body">
    /// The Dynamics body the rail is part of, whose frame its ends are then in. It carries the character and
    /// feels its weight.
    /// </param>
    public static CharacterMovementRequest Climb(Vector3 from, Vector3 to, float intent, float speed, float reach, DynamicsBodyReference body = default) =>
        new(CharacterMovementMode.Climbing, intent, speed, 0, 0, from, to, 0, 0, reach, body);
}
