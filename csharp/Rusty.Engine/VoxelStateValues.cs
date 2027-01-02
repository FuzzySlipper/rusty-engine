namespace Rusty.Engine;

/// <summary>Compact cell orientation and product-defined variant/stage.</summary>
public static class VoxelCellState
{
    /// <summary>
    /// The most a product numbers its own variants to. Those from 2048 to 4095 are cubes with a
    /// slope (docs/cube-objects.md), and those from there to 8191 are cubes with a picture.
    /// </summary>
    public const uint MaximumVariant = 2047;
    private const uint MaximumState = 0x7fff;
    private const uint FirstSloped = 2048 << 2, FirstPictured = 4096 << 2, WithoutSlope = 0xff;
    /// <summary>The state of a whole cube: its turns and its variant, which is not one of a slope's.</summary>
    public static uint Encode(uint quarterTurns, uint variant)
    {
        if (quarterTurns > 3) throw new System.ArgumentOutOfRangeException(nameof(quarterTurns));
        if (variant > MaximumState >> 2) throw new System.ArgumentOutOfRangeException(nameof(variant));
        uint state = (variant << 2) | quarterTurns;
        if (HasSlope(state)) throw new System.ArgumentOutOfRangeException(nameof(variant), variant, $"Variants 2048 to 4095 are those of cubes with a slope. Number a material's own from 0 to {MaximumVariant}.");
        return state;
    }
    public static uint QuarterTurns(uint state) => state & 3;
    /// <summary>The cell's variant, which is 0 to 63 for one with a slope.</summary>
    public static uint Variant(uint state) => (HasSlope(state) ? state & WithoutSlope : state) >> 2;
    /// <summary>Whether the cell is drawn with a slope. A product that changes such a cell keeps
    /// the bits above its variant, or it is a whole cube.</summary>
    public static bool HasSlope(uint state) => state is >= FirstSloped and < FirstPictured;
}

public readonly partial record struct VoxelEdit
{
    public VoxelEdit(VoxelEditKind Kind, VoxelAddress Address, uint MaterialSlot)
        : this(0, Kind, Address, MaterialSlot) { }
}
public readonly partial record struct VoxelResidencyTransaction
{
    public VoxelResidencyTransaction(SpatialSession Session,
        System.ReadOnlyMemory<VoxelResidencyOperation> Operations,
        System.ReadOnlyMemory<uint> MaterialSlots)
        : this(default, Session, Operations, MaterialSlots, default, false, default, default) { }

    /// <summary>Admits chunks with cell states and no densities.</summary>
    public VoxelResidencyTransaction(System.ReadOnlyMemory<uint> States, SpatialSession Session,
        System.ReadOnlyMemory<VoxelResidencyOperation> Operations,
        System.ReadOnlyMemory<uint> MaterialSlots)
        : this(States, Session, Operations, MaterialSlots, default, false, default, default) { }

    /// <summary>A transaction whose meshes and colliders rebuild before it returns.</summary>
    public VoxelResidencyTransaction(System.ReadOnlyMemory<uint> States, SpatialSession Session,
        System.ReadOnlyMemory<VoxelResidencyOperation> Operations,
        System.ReadOnlyMemory<uint> MaterialSlots, System.ReadOnlyMemory<float> Densities)
        : this(States, Session, Operations, MaterialSlots, Densities, false, default, default) { }

    /// <summary>A transaction whose chunks carry no crossings.</summary>
    public VoxelResidencyTransaction(System.ReadOnlyMemory<uint> States, SpatialSession Session,
        System.ReadOnlyMemory<VoxelResidencyOperation> Operations,
        System.ReadOnlyMemory<uint> MaterialSlots, System.ReadOnlyMemory<float> Densities, bool Deferred)
        : this(States, Session, Operations, MaterialSlots, Densities, Deferred, default, default) { }

    /// <summary>A transaction whose chunks' voxels are all in its own arrays.</summary>
    public VoxelResidencyTransaction(System.ReadOnlyMemory<uint> States, SpatialSession Session,
        System.ReadOnlyMemory<VoxelResidencyOperation> Operations,
        System.ReadOnlyMemory<uint> MaterialSlots, System.ReadOnlyMemory<float> Densities, bool Deferred,
        System.ReadOnlyMemory<VoxelBodyCrossing> Crossings)
        : this(States, Session, Operations, MaterialSlots, Densities, Deferred, Crossings, default) { }
}
public readonly partial record struct VoxelResidencyOperation
{
    /// <summary>An operation whose chunk carries no densities.</summary>
    public VoxelResidencyOperation(VoxelResidencyOperationKind Kind, VoxelChunkIdentity Chunk,
        uint MaterialOffset, uint MaterialCount)
        : this(Kind, Chunk, MaterialOffset, MaterialCount, 0, 0, 0, 0) { }

    /// <summary>An operation whose chunk carries no crossings.</summary>
    public VoxelResidencyOperation(VoxelResidencyOperationKind Kind, VoxelChunkIdentity Chunk,
        uint MaterialOffset, uint MaterialCount, uint DensityOffset, uint DensityCount)
        : this(Kind, Chunk, MaterialOffset, MaterialCount, DensityOffset, DensityCount, 0, 0) { }
}
public readonly partial record struct VoxelSceneFaceMaterialBinding
{
    public VoxelSceneFaceMaterialBinding(uint MaterialSlot, SpatialFace Face, Material Material)
        : this(0, MaterialSlot, Face, Material) { }
}
