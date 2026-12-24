using System;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct VoxelPlaceCreateRequest
{
    /// <summary>
    /// The box of voxels from <paramref name="Min"/> as one place, in cells of about a metre. Use
    /// <c>with</c> to choose the cells, to read coarse voxels finely enough for doors, or to name
    /// materials that let things through.
    /// </summary>
    public VoxelPlaceCreateRequest(SpatialSession Session, VoxelAddress Min, uint SizeX, uint SizeY, uint SizeZ)
        : this(Session, Min, SizeX, SizeY, SizeZ, 0, 0, default)
    {
    }
}

public readonly partial record struct VoxelPlaceShockRequest
{
    /// <summary>
    /// A shock that strikes at <paramref name="From"/> and goes as far as <paramref name="Reach"/> metres through standing
    /// water and what is made of <paramref name="ConductingSlots"/>. Use <c>with</c> to ask whether it reaches given
    /// <see cref="Points"/>, or to say how deep water must be to carry it.
    /// </summary>
    public VoxelPlaceShockRequest(VoxelPlace Place, Vector3 From, float Reach, ReadOnlyMemory<uint> ConductingSlots)
        : this(Place, From, Reach, ConductingSlots, 0, 0, default)
    {
    }
}

public static class VoxelPlaceConvenience
{
    /// <summary>Sets a door, a crate or a built wall into the place, or moves the one with its id.</summary>
    public static void SetSolid(this IVoxelPlaceService places, VoxelPlace place, VoxelPlaceSolid solid) =>
        places.SetSolids(new VoxelPlaceSolidsRequest(place, new[] { solid }, default));

    /// <summary>
    /// Says what it is like outside: the wind in metres a second, how many kelvin the place's air is warmer than outside
    /// while nothing happens in it, and rain in millimetres an hour.
    /// </summary>
    public static void SetWeather(this IVoxelPlaceService places, VoxelPlace place, Vector3 wind, float warmth = 0, float rain = 0) =>
        places.SetWeather(new VoxelPlaceWeatherRequest(place, wind, warmth, rain));

    /// <summary>Takes the solid with <paramref name="id"/> out of the place.</summary>
    public static void RemoveSolid(this IVoxelPlaceService places, VoxelPlace place, ulong id) =>
        places.SetSolids(new VoxelPlaceSolidsRequest(place, default, new[] { id }));
}
