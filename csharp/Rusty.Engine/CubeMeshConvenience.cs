using System;

namespace Rusty.Engine;

public readonly partial record struct CubeMeshRequest
{
    /// <summary>
    /// A mesh of <paramref name="Size"/> cells, <paramref name="CellSize"/> metres wide, filled from
    /// <paramref name="MaterialSlots"/> (x fastest, then y, then z; 0 is empty), whose origin lies at
    /// the grid point <paramref name="Foot"/>. It is drawn as a voxel body of the same cells in the
    /// same materials is, from afar: <see cref="Relief"/> cuts theirs in. Use <c>with</c> for that, corner
    /// shade, cell states, face materials, the lighter mesh of a wider <see cref="Step"/>, or a mesh made
    /// on a worker (<see cref="Deferred"/>).
    /// </summary>
    public CubeMeshRequest(VoxelBodyCell Size, double CellSize, VoxelBodyCell Foot,
        ReadOnlyMemory<uint> MaterialSlots, ReadOnlyMemory<VoxelSceneMaterialBinding> Materials)
        : this(Size, CellSize, Foot, MaterialSlots, default, Materials, default, default, 0, default, 1, false, false)
    {
    }

    /// <summary>
    /// The mesh of the body that <paramref name="Body"/> and <paramref name="Cells"/> were read from,
    /// as <paramref name="Look"/> draws it, with the relief of its materials.
    /// </summary>
    public CubeMeshRequest(VoxelBodyReadout Body, ReadOnlyMemory<VoxelBodyCellValue> Cells, VoxelBodyCell Foot,
        VoxelBodyPresentationCreateRequest Look)
        : this(Body.Size, Body.CellSize, Foot, Array.ConvertAll(Cells.ToArray(), cell => cell.MaterialSlot),
            Array.ConvertAll(Cells.ToArray(), cell => cell.State), Look.Materials, Look.FaceMaterials,
            Look.SeeThroughSlots, Look.CornerOcclusion, Body.TextureOrigin, 1, false, true)
    {
    }
}
