using System.Numerics;
using Rusty.Engine;

namespace CsharpSmokeHouse;

/// <summary>Voxels from the first corner up to the second.</summary>
internal readonly record struct Box(int X0, int Y0, int Z0, int X1, int Y1, int Z1)
{
    public Vector3 Low => new Vector3(X0, Y0, Z0) * Plan.Voxel;
    public Vector3 High => new Vector3(X1, Y1, Z1) * Plan.Voxel;
    public Vector3 Middle => (Low + High) / 2;
    public Vector3 Half => (High - Low) / 2;

    public IEnumerable<VoxelAddress> Voxels()
    {
        for (int z = Z0; z < Z1; z++)
            for (int y = Y0; y < Y1; y++)
                for (int x = X0; x < X1; x++)
                    yield return new(x, y, z);
    }
}

/// <summary>
/// The house, in voxels of an eighth of a metre. A room of 4 by 4 m shares a partition one voxel thick with a
/// passage, which turns a corner and is open at its far end. The partition is sheet metal along one half and
/// insulated board along the other, where the door is. The roof and the walls towards the viewer are glass: they
/// are in the place, which holds the smoke in by them, and not drawn.
/// </summary>
internal static class Plan
{
    public const float Voxel = 0.125f;
    public const uint ChunkSize = 16;
    public const uint Stone = 1, Metal = 2, Board = 3, Wood = 4, Glass = 5;
    /// <summary>Whole cells of the place along x, so that it ends where the open end of the house does.</summary>
    public const int Width = 96;
    public const int Height = 26, Depth = 50;

    private const int Floor = 2, Ceiling = 24, PartitionAt = 34, MetalUntil = 18, DoorFrom = 22, DoorTo = 30, DoorTop = 18;

    public static readonly Box Partition = new(PartitionAt, Floor, 2, PartitionAt + 1, Ceiling, 34);
    public static readonly Box Doorway = new(PartitionAt, Floor, DoorFrom, PartitionAt + 1, DoorTop, DoorTo);
    public static readonly Box Room = new(2, Floor, 2, PartitionAt, Ceiling, 34);
    public static readonly Box Passage = new(PartitionAt + 1, Floor, 2, 51, Ceiling, 48);
    public static readonly Box Bend = new(51, Floor, 32, Width, Ceiling, 48);
    /// <summary>The air over the hearth.</summary>
    public static readonly Box Fire = new(15, Floor, 15, 19, 6, 19);
    /// <summary>A hole high in the outer wall, with a shutter in it.</summary>
    public static readonly Box Vent = new(0, 20, 14, 2, 23, 20);

    /// <summary>What is drawn: the floor and the walls away from the viewer.</summary>
    private static readonly (Box Box, uint Slot)[] Solid =
    [
        (new(0, 0, 0, 53, Floor, Depth), Stone),
        (new(53, 0, 30, Width, Floor, Depth), Stone),
        (new(0, Floor, 0, 2, Ceiling, 36), Stone),
        (new(2, Floor, 0, 53, Ceiling, 2), Stone),
        (new(53, Floor, 30, Width, Ceiling, 32), Stone),
        (Partition with { Z1 = MetalUntil }, Metal),
        (Partition with { Z0 = MetalUntil }, Board),
    ];

    /// <summary>What is not: the roof, and the walls towards the viewer.</summary>
    public static readonly Box[] Panes =
    [
        new(0, Ceiling, 0, 53, Height, Depth),
        new(53, Ceiling, 30, Width, Height, Depth),
        new(0, Floor, 34, PartitionAt + 1, Ceiling, 36),
        new(PartitionAt - 1, Floor, 36, PartitionAt + 1, Ceiling, Depth),
        new(PartitionAt + 1, Floor, 48, Width, Ceiling, Depth),
        new(51, Floor, 2, 53, Ceiling, 32),
    ];

    /// <summary>
    /// What each does with heat, spread over its voxel: a sheet of metal under a millimetre thick, and board that is
    /// wool within.
    /// </summary>
    public static readonly SmokeMaterial[] Heat =
    [
        new(Metal, Conductivity: 45, HeatCapacity: 20_000),
        new(Board, Conductivity: 0.04f, HeatCapacity: 90_000),
        new(Wood, Conductivity: 0.15f, HeatCapacity: 800_000),
        new(Glass, Conductivity: 1, HeatCapacity: 2_000_000),
    ];

    public static VoxelEdit[] Build()
    {
        Dictionary<VoxelAddress, uint> voxels = [];
        foreach ((Box box, uint slot) in Solid)
            foreach (VoxelAddress at in box.Voxels()) voxels[at] = slot;
        foreach (VoxelAddress at in Doorway.Voxels().Concat(Vent.Voxels())) voxels.Remove(at);
        return [.. voxels.Select(voxel => new VoxelEdit(0, VoxelEditKind.Set, voxel.Key, voxel.Value))];
    }

    public static uint SlotOf(VoxelAddress at) => at.Z < MetalUntil ? Metal : Board;
}
