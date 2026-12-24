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
    /// <summary>
    /// Flat planes of water that every dynamic body of the world floats in by its own shape and mass, those that are
    /// made or break off later too.
    /// </summary>
    public DynamicsWaterRequest(DynamicsWorld World, ReadOnlyMemory<DynamicsWaterPlane> Planes)
        : this(World, Planes, default, default, default, true, default)
    {
    }

    /// <summary>
    /// A voxel place's water that every dynamic body of the world floats in by its own shape and mass, those that are
    /// made or break off later too. Set it once. Add the sea outside to it with <c>with</c>.
    /// </summary>
    public DynamicsWaterRequest(DynamicsWorld World, VoxelPlace Place)
        : this(World, default, default, default, new[] { new DynamicsPlaceWaterEntry(Place) }, true, default)
    {
    }

    /// <summary>
    /// An ocean of sea water that every dynamic body of the world floats in by its own shape and mass, those that are
    /// made or break off later too. Add rivers and lakes to it with <c>with</c>.
    /// </summary>
    public DynamicsWaterRequest(DynamicsWorld World, Ocean Ocean)
        : this(World, default, default, new[] { new DynamicsOceanEntry(Ocean) }, default, true, default)
    {
    }

    /// <summary>Flat planes of water acting on <paramref name="Bodies"/> alone.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, ReadOnlyMemory<DynamicsWaterPlane> Planes, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, Planes, default, default, default, false, References(Bodies))
    {
    }

    /// <summary>Flat planes and water fields acting on <paramref name="Bodies"/> alone.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, ReadOnlyMemory<DynamicsWaterPlane> Planes,
        ReadOnlyMemory<DynamicsWaterFieldEntry> Fields, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, Planes, Fields, default, default, false, References(Bodies))
    {
    }

    /// <summary>Flat planes, water fields and oceans acting on <paramref name="Bodies"/> alone.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, ReadOnlyMemory<DynamicsWaterPlane> Planes,
        ReadOnlyMemory<DynamicsWaterFieldEntry> Fields, ReadOnlyMemory<DynamicsOceanEntry> Oceans, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, Planes, Fields, Oceans, default, false, References(Bodies))
    {
    }

    /// <summary>A voxel place's water acting on <paramref name="Bodies"/> alone. Add the sea outside to it with <c>with</c>.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, VoxelPlace Place, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, default, default, default, new[] { new DynamicsPlaceWaterEntry(Place) }, false, References(Bodies))
    {
    }

    /// <summary>An ocean of sea water acting on <paramref name="Bodies"/> alone. Add rivers and lakes to it with <c>with</c>.</summary>
    public DynamicsWaterRequest(DynamicsWorld World, Ocean Ocean, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, default, default, new[] { new DynamicsOceanEntry(Ocean) }, default, false, References(Bodies))
    {
    }

    /// <summary>
    /// This water acting on <paramref name="bodies"/> alone, which may be ones the product does not own: a
    /// <c>VoxelBodyPiece.Body</c>, a character's <c>CharacterBodyTouch.Body</c>.
    /// </summary>
    public DynamicsWaterRequest For(ReadOnlyMemory<DynamicsBodyReference> bodies) => this with { AllBodies = false, Bodies = bodies };

    private static DynamicsBodyReference[] References(ReadOnlyMemory<DynamicsBody> bodies)
    {
        var references = new DynamicsBodyReference[bodies.Length];
        for (int at = 0; at < references.Length; at++) references[at] = bodies.Span[at];
        return references;
    }
}
