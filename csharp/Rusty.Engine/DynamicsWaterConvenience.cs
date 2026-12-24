using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct DynamicsWaterPlane
{
    /// <summary>Fresh water's density in kilograms per cubic metre.</summary>
    public const float FreshWaterDensity = 1000;

    /// <summary>A drag rate, per second at full immersion, that settles a light raft within a few seconds.</summary>
    public const float SettlingDrag = 3;

    /// <summary>
    /// Still fresh water at <paramref name="surface"/> over the rectangle from <paramref name="min"/> to
    /// <paramref name="max"/> (x and z), with the settling drag. Use <c>with</c> for a current, another
    /// density or other drags.
    /// </summary>
    public static DynamicsWaterPlane Still(Vector2 min, Vector2 max, float surface) =>
        new(min.X, min.Y, max.X, max.Y, surface, 0, 0, FreshWaterDensity, SettlingDrag, SettlingDrag);

    /// <summary>This plane's water flowing at <paramref name="current"/> (x and z).</summary>
    public DynamicsWaterPlane Flowing(Vector2 current) => this with { CurrentX = current.X, CurrentZ = current.Y };
}

public readonly partial record struct DynamicsWaterFieldEntry
{
    /// <summary>A water field as fresh water with the settling drag.</summary>
    public DynamicsWaterFieldEntry(WaterField Field)
        : this(Field, DynamicsWaterPlane.FreshWaterDensity, DynamicsWaterPlane.SettlingDrag, DynamicsWaterPlane.SettlingDrag)
    {
    }
}

public readonly partial record struct DynamicsPlaceWaterEntry
{
    /// <summary>A voxel place's water as fresh water with the settling drag.</summary>
    public DynamicsPlaceWaterEntry(VoxelPlace Place)
        : this(Place, DynamicsWaterPlane.FreshWaterDensity, DynamicsWaterPlane.SettlingDrag, DynamicsWaterPlane.SettlingDrag)
    {
    }
}

public readonly partial record struct DynamicsWaterRequest
{
    /// <summary>Flat planes of water acting on <paramref name="Bodies"/>.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, ReadOnlyMemory<DynamicsWaterPlane> Planes, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, Planes, ReadOnlyMemory<DynamicsWaterFieldEntry>.Empty, Bodies)
    {
    }

    /// <summary>Flat planes and water fields acting on <paramref name="Bodies"/>.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, ReadOnlyMemory<DynamicsWaterPlane> Planes,
        ReadOnlyMemory<DynamicsWaterFieldEntry> Fields, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, Planes, Fields, ReadOnlyMemory<DynamicsOceanEntry>.Empty, Bodies)
    {
    }

    /// <summary>Flat planes, water fields and oceans acting on <paramref name="Bodies"/>.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, ReadOnlyMemory<DynamicsWaterPlane> Planes,
        ReadOnlyMemory<DynamicsWaterFieldEntry> Fields, ReadOnlyMemory<DynamicsOceanEntry> Oceans, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, Planes, Fields, Oceans, ReadOnlyMemory<DynamicsPlaceWaterEntry>.Empty, Bodies)
    {
    }

    /// <summary>A voxel place's water acting on <paramref name="Bodies"/>. Add the sea outside to it with <c>with</c>.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, VoxelPlace Place, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, ReadOnlyMemory<DynamicsWaterPlane>.Empty, ReadOnlyMemory<DynamicsWaterFieldEntry>.Empty,
            ReadOnlyMemory<DynamicsOceanEntry>.Empty, new[] { new DynamicsPlaceWaterEntry(Place) }, Bodies)
    {
    }

    /// <summary>An ocean of sea water acting on <paramref name="Bodies"/>. Add rivers and lakes to it with <c>with</c>.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, Ocean Ocean, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, ReadOnlyMemory<DynamicsWaterPlane>.Empty, ReadOnlyMemory<DynamicsWaterFieldEntry>.Empty,
            new[] { new DynamicsOceanEntry(Ocean) }, Bodies)
    {
    }
}
