using System;
using System.Numerics;

namespace Rusty.Engine;

public static class PlaceWaterConvenience
{
    /// <summary>Fills a tank or a cellar as high as the box, with water that has long stood there.</summary>
    public static void Fill(this IPlaceWaterService water, VoxelPlace place, Vector3 center, Vector3 halfExtents) =>
        water.Fill(new PlaceWaterFillRequest(place, new[] { new PlaceWaterBox(center, halfExtents) }));

    /// <summary>
    /// Puts <paramref name="volume"/> cubic metres into a box at once, or takes up to so much out of it when that is
    /// less than nothing.
    /// </summary>
    public static void Pour(this IPlaceWaterService water, VoxelPlace place, Vector3 center, Vector3 halfExtents, float volume) =>
        water.Pour(new PlaceWaterPourRequest(place, new[] { new PlaceWaterPour(center, halfExtents, volume) }));

    /// <summary>Opens a spring or a drain, or changes the one with its id.</summary>
    public static void SetSource(this IPlaceWaterService water, VoxelPlace place, PlaceWaterSource source) =>
        water.SetSources(new PlaceWaterSourcesRequest(place, new[] { source }, default));

    /// <summary>Takes the source with <paramref name="id"/> away. What it gave stays.</summary>
    public static void RemoveSource(this IPlaceWaterService water, VoxelPlace place, ulong id) =>
        water.SetSources(new PlaceWaterSourcesRequest(place, default, new[] { id }));

    /// <summary>Says what stands past the place's edge in a box, or changes the outside with its id.</summary>
    public static void SetOutside(this IPlaceWaterService water, VoxelPlace place, PlaceWaterOutside outside) =>
        water.SetOutsides(new PlaceWaterOutsidesRequest(place, new[] { outside }, default));

    /// <summary>Makes lower ground of the outside with <paramref name="id"/> again.</summary>
    public static void RemoveOutside(this IPlaceWaterService water, VoxelPlace place, ulong id) =>
        water.SetOutsides(new PlaceWaterOutsidesRequest(place, default, new[] { id }));

    /// <summary>
    /// Says what material slots stand against the water, as they do against a blast (<see cref="BlastMatters"/>). The rest stand
    /// however much presses on them.
    /// </summary>
    public static void SetMatters(this IPlaceWaterService water, VoxelPlace place, params BlastMatter[] matters) =>
        water.SetMatters(new PlaceWaterMattersRequest(place, matters, default));

    /// <summary>
    /// Draws the place's water with <paramref name="surface"/>, what falls with <paramref name="falls"/>, and its side
    /// behind voxels of the <paramref name="clearSlots"/> with <paramref name="side"/>, which is best one-sided: the
    /// surface's for each that is not named.
    /// </summary>
    public static void Present(this IPlaceWaterService water, VoxelPlace place, Material surface, Material? falls = null,
        ReadOnlyMemory<uint> clearSlots = default, Material? side = null) =>
        water.Present(new PlaceWaterPresentRequest(place, surface, new OptionalMaterial(falls), clearSlots, new OptionalMaterial(side)));

    /// <summary>Stops drawing the place's water.</summary>
    public static void Hide(this IPlaceWaterService water, VoxelPlace place) =>
        water.Present(new PlaceWaterPresentRequest(place, default, default, default, default));

    /// <summary>The water at one point of the session's frame.</summary>
    public static PlaceWaterSample Sample(this IPlaceWaterService water, VoxelPlace place, Vector3 point)
    {
        ReadOnlyMemory<Vector3> points = new[] { point };
        return water.Sample(new PlaceWaterSampleRequest(place, points)).Span[0];
    }
}

public readonly partial record struct PlaceWaterSample
{
    /// <summary>
    /// The water a character swims in, for this step's <see cref="CharacterControllerCommand"/>, or none where its
    /// feet are dry. <paramref name="feet"/> is the point this was sampled at, just over the ground under it. In a
    /// flooded tunnel the water reaches past the ceiling, as it presses. Pass <see cref="Velocity"/> as the command's
    /// external velocity for the current to carry the character.
    /// </summary>
    public CharacterMovementRequest Swimming(Vector3 feet, float verticalIntent, float speed, float acceleration,
        float drag, float gravityScale, float buoyancy) => !Wet
        ? default
        : new(CharacterMovementMode.Swimming, verticalIntent, speed, acceleration, drag,
            new(feet.X - SwimmingReach, feet.Y - SwimmingReach, feet.Z - SwimmingReach),
            new(feet.X + SwimmingReach, feet.Y + Pressure, feet.Z + SwimmingReach), gravityScale, buoyancy, 0);

    /// <summary>How far to each side of a character its water reaches: past any character's own width.</summary>
    private const float SwimmingReach = 2;
}

public readonly partial record struct PlaceWaterOutside
{
    /// <summary>
    /// Water that stands still at <paramref name="Level"/> past the openings in the box. Of a canal, a river or a sewer
    /// that goes on past the edge say so, <c>with { GoesOn = true }</c>, and waves run out along it.
    /// </summary>
    public PlaceWaterOutside(ulong Id, Vector3 Center, Vector3 HalfExtents, float Level)
        : this(Id, Center, HalfExtents, Level, default, default, false)
    {
    }

    /// <summary>A water field that takes what runs out of the openings in the box, and floods the place by them.</summary>
    public PlaceWaterOutside(ulong Id, Vector3 Center, Vector3 HalfExtents, WaterField Field)
        : this(Id, Center, HalfExtents, 0, Field, default, false)
    {
    }

    /// <summary>A sea whose waves come in by the openings in the box.</summary>
    public PlaceWaterOutside(ulong Id, Vector3 Center, Vector3 HalfExtents, Ocean Ocean)
        : this(Id, Center, HalfExtents, 0, default, Ocean, false)
    {
    }
}

public readonly partial record struct OptionalWaterField
{
    /// <summary>A named water field.</summary>
    public static implicit operator OptionalWaterField(WaterField field) => new(field);
}

public readonly partial record struct OptionalOcean
{
    /// <summary>A named ocean.</summary>
    public static implicit operator OptionalOcean(Ocean ocean) => new(ocean);
}
