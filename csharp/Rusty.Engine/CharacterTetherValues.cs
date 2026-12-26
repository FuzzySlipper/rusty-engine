using System;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct CharacterMotion
{
    /// <summary>Creates the value of a character on no tether and not wedged.</summary>
    public CharacterMotion(Vector3 ControlledVelocity, Vector3 ExternalVelocity, bool Grounded, CharacterStance Stance, float JumpBufferRemaining, float CoyoteRemaining, float LandingLockoutRemaining, bool SupportEntityPresent, ulong SupportEntity, Vector3 SupportLocalAnchor, Vector3 SupportPreviousTranslation, Quaternion SupportPreviousRotation, Vector3 SupportPointVelocity, float FallOriginY, float PeakY, ulong LastCommandSequence, ulong CollisionWorldHash)
        : this(false, 0, 0, false, 0, Vector3.Zero, Vector3.Zero, ControlledVelocity, ExternalVelocity, Grounded, false, Stance, JumpBufferRemaining, CoyoteRemaining, LandingLockoutRemaining, SupportEntityPresent, SupportEntity, default, SupportLocalAnchor, SupportPreviousTranslation, SupportPreviousRotation, SupportPointVelocity, FallOriginY, PeakY, LastCommandSequence, CollisionWorldHash)
    {
    }
}

public readonly partial record struct CharacterStepRequest
{
    /// <summary>Creates the ordinary untethered value.</summary>
    public CharacterStepRequest(SpatialSession Session, Vector3 Position, CharacterMotion Motion, CharacterSupport Support, ReadOnlyMemory<CharacterObstacle> Obstacles, ReadOnlyMemory<CharacterMeshInstance> MeshInstances, CharacterControllerConfig Config, CharacterControllerCommand Command)
        : this(default, Session, Position, Motion, Support, Obstacles, MeshInstances, default, Config, Command)
    {
    }

    /// <summary>Creates the value of a character that meets no bodies of a Dynamics world.</summary>
    public CharacterStepRequest(CharacterTetherRequest Tether, SpatialSession Session, Vector3 Position, CharacterMotion Motion, CharacterSupport Support, ReadOnlyMemory<CharacterObstacle> Obstacles, ReadOnlyMemory<CharacterMeshInstance> MeshInstances, CharacterControllerConfig Config, CharacterControllerCommand Command)
        : this(Tether, Session, Position, Motion, Support, Obstacles, MeshInstances, default, Config, Command)
    {
    }
}

public readonly partial record struct CharacterStepReceipt
{
    /// <summary>Creates the ordinary untethered value.</summary>
    public CharacterStepReceipt(ulong Generation, ulong Entity, ulong CommandSequence, Transform TransformBefore, Transform Transform, CharacterMotion Motion, Vector3 WishVelocity, Vector3 Displacement, CharacterContact Contact, CharacterGround Ground, CharacterFloorProbe FloorProbe, CharacterStanceFact Stance, CharacterStep Step, CharacterPlatform Platform, CharacterBlockFlags BlockFlags, uint ContactCount, uint CastCount, uint RecoveryPasses, float RecoveryDistance)
        : this(default, default, Generation, Entity, CommandSequence, TransformBefore, Transform, Motion, WishVelocity, Displacement, Contact, Ground, FloorProbe, Stance, Step, Platform, BlockFlags, ContactCount, CastCount, RecoveryPasses, RecoveryDistance, default, 0)
    {
    }
}

public readonly partial record struct CharacterTetherRequest
{
    public static CharacterTetherRequest AtFixedAnchor(ulong id, Vector3 anchor, float maximumLength, Vector3 localAnchor = default)
        => new(true, id, localAnchor, false, anchor, default, maximumLength, maximumLength, 0);

    public static CharacterTetherRequest AtDynamicAnchor(ulong id, DynamicsAnchorObservation anchor, float maximumLength, Vector3 localAnchor = default)
        => new(true, id, localAnchor, true, default, anchor, maximumLength, maximumLength, 0);
}
