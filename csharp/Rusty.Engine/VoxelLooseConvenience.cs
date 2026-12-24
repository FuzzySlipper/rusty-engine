namespace Rusty.Engine;

public readonly partial record struct VoxelBodySceneRegion
{
    /// <summary>All voxels lower than <paramref name="height"/>, counted in voxels.</summary>
    public static VoxelBodySceneRegion Below(long height) =>
        new(new VoxelAddress(-Farthest, -Farthest, -Farthest), new VoxelAddress(Farthest, height, Farthest));

    /// <summary>
    /// The voxels from <paramref name="min"/> to <paramref name="maxInclusive"/>, as the receipt of
    /// an edit says what it changed.
    /// </summary>
    public static VoxelBodySceneRegion Between(VoxelAddress min, VoxelAddress maxInclusive) =>
        new(min, new VoxelAddress(maxInclusive.X + 1, maxInclusive.Y + 1, maxInclusive.Z + 1));

    /// <summary>No scene has a voxel this far out.</summary>
    private const long Farthest = 1 << 24;
}

public readonly partial record struct VoxelLooseRequest
{
    /// <summary>
    /// What <paramref name="Cut"/>, gone or about to go, leaves without a hold on
    /// <paramref name="Ground"/>. Use <c>with</c> for materials that hold, for what to leave out, or
    /// for a limit.
    /// </summary>
    public VoxelLooseRequest(SpatialSession Session, ReadOnlyMemory<VoxelAddress> Cut, VoxelBodySceneRegion Ground)
        : this(Session, Cut, default, new[] { Ground }, default, default, default, 0)
    {
    }

    /// <summary>
    /// What a change in <paramref name="Changed"/> left without a hold on <paramref name="Ground"/>,
    /// once it is made: a brush, or a density edit by its receipt.
    /// </summary>
    public VoxelLooseRequest(SpatialSession Session, VoxelBodySceneRegion Changed, VoxelBodySceneRegion Ground)
        : this(Session, default, new[] { Changed }, new[] { Ground }, default, default, default, 0)
    {
    }
}

public readonly partial record struct VoxelLooseResult
{
    /// <summary>The voxels of one piece, as <c>VoxelBodies.Detach</c> takes them.</summary>
    public ReadOnlyMemory<VoxelAddress> VoxelsOf(VoxelLoosePiece piece) => Voxels.Slice((int)piece.First, (int)piece.Count);
}
