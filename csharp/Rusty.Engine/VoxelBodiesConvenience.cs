using System;
using System.Numerics;

namespace Rusty.Engine;

public static class VoxelBodiesExtensions
{
    /// <summary>Reads one cell of <paramref name="body"/> without copying its full grid.</summary>
    public static VoxelBodyCellValue ReadCell(this IVoxelBodiesService bodies, VoxelBodyReference body, VoxelBodyCell cell) =>
        bodies.ReadCell(new VoxelBodyCellReadRequest(body, cell));
}

public readonly partial record struct VoxelBodyReference
{
    public VoxelBodyReference(VoxelBody body) : this(body.Handle.Value) { }

    /// <summary>A handle names its body wherever a reference is taken.</summary>
    public static implicit operator VoxelBodyReference(VoxelBody body) => new(body);
}

public readonly partial record struct VoxelBodyRegion
{
    /// <summary>The one cell.</summary>
    public static VoxelBodyRegion Of(VoxelBodyCell cell) =>
        new(cell, new VoxelBodyCell(cell.X + 1, cell.Y + 1, cell.Z + 1));

    /// <summary>Cells along each axis.</summary>
    public VoxelBodyCell Size => new(Max.X - Min.X, Max.Y - Min.Y, Max.Z - Min.Z);

    public bool Contains(VoxelBodyCell cell) =>
        cell.X >= Min.X && cell.Y >= Min.Y && cell.Z >= Min.Z
        && cell.X < Max.X && cell.Y < Max.Y && cell.Z < Max.Z;
}

public readonly partial record struct VoxelBodyCreateRequest
{
    /// <summary>
    /// A body of <paramref name="Size"/> cells, <paramref name="CellSize"/> metres wide, filled from
    /// <paramref name="MaterialSlots"/> (x fastest, then y, then z; 0 is empty) and standing at
    /// <paramref name="Position"/>. The solid cells in <paramref name="SupportCells"/> hold it in
    /// place; without them it is free to move. Use <c>with</c> to turn it or to give its cells
    /// states, protected cells or a texture origin.
    /// </summary>
    public VoxelBodyCreateRequest(VoxelBodyCell Size, double CellSize, Vector3 Position,
        ReadOnlyMemory<uint> MaterialSlots, ReadOnlyMemory<VoxelBodyRegion> SupportCells = default)
        : this(Size, CellSize, new Transform(Position, Quaternion.Identity, Vector3.One), MaterialSlots,
            default, SupportCells, default, default, default, default, default)
    {
    }

    /// <summary>
    /// The body that <paramref name="Body"/>, <paramref name="Cells"/> and <paramref name="Surface"/>
    /// were read from, once more, where it was. <paramref name="Session"/> draws a surface as it did
    /// that of the scene the body came from; a body of cubes has no use for it. Nothing holds or
    /// protects its cells: use <c>with</c> to say what does.
    /// </summary>
    public VoxelBodyCreateRequest(VoxelBodyReadout Body, ReadOnlyMemory<VoxelBodyCellValue> Cells,
        VoxelBodySurfaceResult Surface = default, OptionalSpatialSession Session = default)
        : this(Body.Size, Body.CellSize, Body.Transform, Array.ConvertAll(Cells.ToArray(), cell => cell.MaterialSlot),
            Array.ConvertAll(Cells.ToArray(), cell => cell.State), default, default, Body.TextureOrigin,
            Surface.Densities.IsEmpty ? default : Session, Surface.Densities, Surface.Crossings)
    {
    }
}

public readonly partial record struct VoxelBodySceneRegion
{
    /// <summary>The one voxel.</summary>
    public static VoxelBodySceneRegion Of(VoxelAddress voxel) =>
        new(voxel, new VoxelAddress(voxel.X + 1, voxel.Y + 1, voxel.Z + 1));
}

public readonly partial record struct VoxelBodyPresentationCreateRequest
{
    /// <summary>One material for each material slot, its bodies drawn as volumes in the scene with shadows and no corner shade.</summary>
    public VoxelBodyPresentationCreateRequest(ReadOnlyMemory<VoxelSceneMaterialBinding> Materials)
        : this(Materials, default, default, VoxelBodyDrawing.Volume, RenderLayer.Scene, ShadowCasting.Cast, 0)
    {
    }
}

public readonly partial record struct VoxelBodyPresentationUpdateRequest
{
    /// <summary>Gives <paramref name="Presentation"/> the look another would be made with.</summary>
    public VoxelBodyPresentationUpdateRequest(VoxelBodyPresentation Presentation, VoxelBodyPresentationCreateRequest Look)
        : this(Presentation, Look.Materials, Look.FaceMaterials, Look.SeeThroughSlots, Look.Drawing, Look.Layer,
            Look.ShadowCasting, Look.CornerOcclusion)
    {
    }
}

public readonly partial record struct VoxelBodyShowRequest
{
    /// <summary>Shows a body and whatever will come off it.</summary>
    public VoxelBodyShowRequest(VoxelBodyPresentation Presentation, VoxelBodyReference Body) : this(Presentation, Body, true)
    {
    }
}

public readonly partial record struct VoxelBodyDetachRequest
{
    /// <summary>
    /// Every solid voxel of <paramref name="Region"/>, held by nothing. Use <c>with</c> to take some
    /// materials only, or to say which voxels hold the body in place.
    /// </summary>
    public VoxelBodyDetachRequest(SpatialSession Session, VoxelBodySceneRegion Region)
        : this(Session, default, new[] { Region }, default, default, default)
    {
    }

    /// <summary>The solid voxels at <paramref name="Addresses"/>, held by nothing.</summary>
    public VoxelBodyDetachRequest(SpatialSession Session, ReadOnlyMemory<VoxelAddress> Addresses)
        : this(Session, Addresses, default, default, default, default)
    {
    }
}

public readonly partial record struct VoxelBodySettleRequest
{
    /// <summary>
    /// Settles the body whole, or not at all when a voxel is in the way of one of its cells.
    /// </summary>
    public VoxelBodySettleRequest(VoxelBodyReference Body, SpatialSession Session) : this(Body, Session, false)
    {
    }
}

public readonly partial record struct VoxelBodyReadout
{
    /// <summary>The voxel a cell of a detached body was in its scene.</summary>
    public VoxelAddress AddressOf(VoxelBodyCell cell) =>
        new(TextureOrigin.X + cell.X, TextureOrigin.Y + cell.Y, TextureOrigin.Z + cell.Z);
}

public readonly partial record struct VoxelBodyProperties
{
    /// <summary>
    /// A body at rest whose cells weigh <paramref name="Density"/> kilograms per cubic metre if their
    /// material has no <see cref="VoxelBodyWeight"/>, that nothing slows, that meets everything, and that no thin thing lets through when it is fast.
    /// </summary>
    public VoxelBodyProperties(float Density)
        : this(Density, Vector3.Zero, Vector3.Zero, default, 0, 0, 1, 0.5f, 0, uint.MaxValue, uint.MaxValue,
            true, false, true, DynamicsSleepThresholds.Default)
    {
    }
}

public readonly partial record struct VoxelBodyBindRequest
{
    /// <summary>A body that weighs <paramref name="Density"/> kilograms per cubic metre of cell, whatever it is made of.</summary>
    public VoxelBodyBindRequest(VoxelBodyReference Body, DynamicsWorld World, float Density)
        : this(Body, World, new VoxelBodyProperties(Density))
    {
    }

    /// <summary>
    /// A body of one density throughout. Use <c>with</c> to give its materials their <see cref="Weights"/>.
    /// </summary>
    public VoxelBodyBindRequest(VoxelBodyReference Body, DynamicsWorld World, VoxelBodyProperties Properties)
        : this(Body, World, Properties, default)
    {
    }
}

public readonly partial record struct DynamicsBodyReference
{
    public DynamicsBodyReference(DynamicsBody body) : this(body.Handle.Value) { }

    /// <summary>A handle names its body wherever a reference is taken.</summary>
    public static implicit operator DynamicsBodyReference(DynamicsBody body) => new(body);
}

public readonly partial record struct DynamicsRayCastRequest
{
    /// <summary>A ray that meets every body.</summary>
    public DynamicsRayCastRequest(DynamicsWorld World, Vector3 Origin, Vector3 Direction, float Distance)
        : this(World, Origin, Direction, Distance, uint.MaxValue, default)
    {
    }
}

public readonly partial record struct VoxelBodyBrush
{
    /// <summary>
    /// A ball about a world point that removes what resists at most <paramref name="power"/> and
    /// scorches the cells left up to <paramref name="scorch"/> metres beyond it. A negative value
    /// does without the one or the other.
    /// </summary>
    public static VoxelBodyBrush Sphere(Vector3 center, float radius, float power = 0, float scorch = -1) =>
        new(VoxelBodySpace.World, VoxelBodyBrushShape.Sphere, center, radius, default, default, power, scorch);

    /// <summary>
    /// A box about a world point, <paramref name="halfExtents"/> to its faces and turned by
    /// <paramref name="rotation"/>, that cuts and scorches as <see cref="Sphere"/> does.
    /// </summary>
    public static VoxelBodyBrush Box(Vector3 center, Vector3 halfExtents, Quaternion rotation, float power = 0,
        float scorch = -1) =>
        new(VoxelBodySpace.World, VoxelBodyBrushShape.Box, center, 0, halfExtents, rotation, power, scorch);

    /// <summary>The same brush, its center and rotation in the body's own frame.</summary>
    public VoxelBodyBrush InBody() => this with { Space = VoxelBodySpace.Body };
}

public readonly partial record struct VoxelBodyScorch
{
    /// <summary>
    /// A material that turns to another variant of its own slot, so it looks scorched and resists
    /// as before.
    /// </summary>
    public VoxelBodyScorch(uint MaterialSlot, uint ToVariant) : this(MaterialSlot, 0, MaterialSlot, ToVariant) { }
}

public readonly partial record struct VoxelBodyEditRequest
{
    /// <summary>
    /// Lands <paramref name="Brushes"/> together and sets loose the pieces they cut off. Use
    /// <c>with</c> to say what each material resists and how it scorches, to push what is left, to
    /// have what is brittle come apart in <see cref="Shatters"/>, to return small pieces as rubble, and
    /// to have what goes fly off as <see cref="Debris"/>.
    /// </summary>
    public VoxelBodyEditRequest(VoxelBodyReference Body, ReadOnlyMemory<VoxelBodyBrush> Brushes)
        : this(Body, Brushes, default, default, default, default, default, default, 0, true, 0, default, default, default)
    {
    }

    /// <summary>Makes cells what the product says and sets loose the pieces that come of it.</summary>
    public VoxelBodyEditRequest(VoxelBodyReference Body, ReadOnlyMemory<VoxelBodyCellEdit> Cells)
        : this(Body, default, default, default, default, Cells, default, default, 0, true, 0, default, default, default)
    {
    }

    /// <summary>One hit, as <see cref="VoxelBodyEditRequest(VoxelBodyReference, ReadOnlyMemory{VoxelBodyBrush})"/>.</summary>
    public VoxelBodyEditRequest(VoxelBodyReference Body, VoxelBodyBrush Brush)
        : this(Body, new[] { Brush })
    {
    }
}

public readonly partial record struct VoxelBodyEditResult
{
    /// <summary>What a piece of rubble is made of.</summary>
    public ReadOnlyMemory<VoxelBodyMaterialCount> MaterialsOf(VoxelBodyRubble rubble) =>
        RubbleMaterials.Slice((int)rubble.FirstMaterial, (int)rubble.MaterialCount);
}
