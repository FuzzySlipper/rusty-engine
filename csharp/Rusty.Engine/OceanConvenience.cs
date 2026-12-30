using System;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct OceanCreateRequest
{
    /// <summary>
    /// A sea <paramref name="Depth"/> metres deep whose mean surface stands at
    /// <paramref name="Origin"/>'s height in the scene. Use <c>with</c> to anchor it to a spatial
    /// session's world point, so it follows world-origin rebases, or to start it at the sea time of
    /// a saved game.
    /// </summary>
    public OceanCreateRequest(ulong Seed, float Depth, OceanConditions Conditions, Vector3 Origin = default)
        : this(Seed, Depth, Conditions, 0, default, default, Origin)
    {
    }
}

public readonly partial record struct OceanCoastRequest
{
    /// <summary>Ground under the sea with no shelter from it.</summary>
    public OceanCoastRequest(Ocean Ocean, Vector2 Corner, float Spacing, uint Width, uint Length, ReadOnlyMemory<float> Bed)
        : this(Ocean, Corner, Spacing, Width, Length, Bed, ReadOnlyMemory<float>.Empty)
    {
    }

    /// <summary>Ground under the sea and shelter from it, where all the water is the sea's.</summary>
    public OceanCoastRequest(Ocean Ocean, Vector2 Corner, float Spacing, uint Width, uint Length, ReadOnlyMemory<float> Bed,
        ReadOnlyMemory<float> Shelter)
        : this(Ocean, Corner, Spacing, Width, Length, Bed, Shelter, ReadOnlyMemory<float>.Empty)
    {
    }

    /// <summary>Ground under the sea, shelter and the sea's share of the water, giving way past the grid's edge.</summary>
    public OceanCoastRequest(Ocean Ocean, Vector2 Corner, float Spacing, uint Width, uint Length, ReadOnlyMemory<float> Bed,
        ReadOnlyMemory<float> Shelter, ReadOnlyMemory<float> Share)
        : this(Ocean, Corner, Spacing, Width, Length, Bed, Shelter, Share, OceanCoastBeyond.OpenSea)
    {
    }
}

public readonly partial record struct OceanSample
{
    /// <summary>
    /// The water a character at <paramref name="position"/> swims in, for this step's
    /// <see cref="CharacterControllerCommand"/>: from the bed to the surface of the wave there now, or
    /// none where the place is dry. Pass <see cref="Velocity"/> as the command's external velocity for
    /// the waves to carry the character.
    /// </summary>
    public CharacterMovementRequest Swimming(Vector3 position, float verticalIntent, float speed, float acceleration,
        float drag, float gravityScale, float buoyancy) => !Wet
        ? default
        : new(CharacterMovementMode.Swimming, verticalIntent, speed, acceleration, drag,
            new(position.X - SwimmingReach, Bed, position.Z - SwimmingReach),
            new(position.X + SwimmingReach, Surface, position.Z + SwimmingReach), gravityScale, buoyancy, 0);

    /// <summary>How far to each side of a character its water reaches: past any character's own width.</summary>
    private const float SwimmingReach = 2;
}

public static class OceanConvenience
{
    /// <summary>The water at one scene point, <paramref name="ahead"/> seconds after the time this call commits.</summary>
    public static OceanSample Sample(this IOceanService oceans, Ocean ocean, Vector3 point, float ahead = 0) =>
        oceans.Sample(new OceanSampleRequest(ocean, new[] { point }, ahead)).Span[0];

    /// <summary>
    /// Whether an eye at <paramref name="point"/> looks through water. The wave over the eye decides, so
    /// a crest covers a camera that stands above the mean level.
    /// </summary>
    public static bool IsUnderwater(this IOceanService oceans, Ocean ocean, Vector3 point) =>
        oceans.Sample(ocean, point).Submerged;

    /// <summary>
    /// Keeps every ocean out of <paramref name="volumes"/>, in the space of the published appearance object
    /// <paramref name="objectId"/>: the hold of the ship it draws.
    /// </summary>
    public static void SetDryVolumes(this IOceanService oceans, ulong objectId, params OceanDryVolume[] volumes) =>
        oceans.SetDryVolumes(new OceanDryVolumesRequest(true, objectId, volumes));

    /// <summary>Moves the sea to <paramref name="conditions"/> over <paramref name="seconds"/>.</summary>
    public static OceanReadout SetConditions(this IOceanService oceans, Ocean ocean, OceanConditions conditions, float seconds) =>
        oceans.SetConditions(new OceanConditionsRequest(ocean, conditions, seconds));

    /// <summary>Where a line from <paramref name="origin"/> first meets the surface within <paramref name="distance"/> metres.</summary>
    public static OceanRayHit CastRay(this IOceanService oceans, Ocean ocean, Vector3 origin, Vector3 direction, float distance) =>
        oceans.CastRay(new OceanRayRequest(ocean, origin, direction, distance, 0));
}
