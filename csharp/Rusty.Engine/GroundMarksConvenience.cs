using System;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct GroundMarksCreateRequest
{
    /// <summary>
    /// Marks whose grid's corner stands at <paramref name="Origin"/> in the scene. Use <c>with</c> for a finer cell,
    /// storeys, or a world anchor.
    /// </summary>
    public GroundMarksCreateRequest(Vector3 Origin)
        : this(default, default, Origin, 0, 0, 0)
    {
    }

    /// <summary>The same at a world point, where they stay through a world-origin rebase.</summary>
    public GroundMarksCreateRequest(SpatialSession Session, WorldOriginGlobalPosition Anchor)
        : this(Session, Anchor, default, 0, 0, 0)
    {
    }
}

/// <summary>Soft grounds to start from, each to change with <c>with</c>.</summary>
public static class SoftGrounds
{
    /// <summary>Lying snow: steep-sided holes, little beside them, bluish and glossier where it is packed.</summary>
    public static SoftGround Snow(uint id, float depth = 0.3f) =>
        new(id, depth, 0.12f, 0.1f, 3, new Color(0.8f, 0.86f, 0.96f, 1), 0.6f, 0);

    /// <summary>Mud that heaps up round a boot, and holds water <paramref name="water"/> metres over the ground.</summary>
    public static SoftGround Mud(uint id, float depth = 0.12f, float water = 0) =>
        new(id, depth, 0.15f, 0.5f, 1.4f, new Color(0.62f, 0.58f, 0.55f, 1), 0.45f, water);

    /// <summary>Loose dry sand: shallow marks with soft edges.</summary>
    public static SoftGround Sand(uint id, float depth = 0.1f) =>
        new(id, depth, 0.25f, 0.35f, 0.7f, new Color(0.74f, 0.7f, 0.65f, 1), 0.85f, 0);

    /// <summary>Ash or dust: it packs down and hardly heaps.</summary>
    public static SoftGround Ash(uint id, float depth = 0.08f) =>
        new(id, depth, 0.1f, 0.05f, 1.2f, new Color(0.6f, 0.6f, 0.6f, 1), 0.95f, 0);
}

public static class GroundMarksConvenience
{
    /// <summary>Sets soft grounds by their ids.</summary>
    public static void SetGrounds(this IGroundMarksService service, GroundMarks marks, params SoftGround[] grounds) =>
        service.SetGrounds(new SoftGroundsRequest(marks, grounds));

    /// <summary>Says which materials, and which layers of terrain layer materials, are soft, instead of those before.</summary>
    public static void SetSurfaces(this IGroundMarksService service, GroundMarks marks, params SoftSurface[] surfaces) =>
        service.SetSurfaces(new SoftSurfacesRequest(marks, surfaces, 0, 0));

    /// <summary>
    /// The same, and the snow of <c>CameraView.SetSnow</c> is the soft ground <paramref name="snow"/>: it lies over
    /// heightfields as deep as it covers them, and marks go into it there and on voxels.
    /// </summary>
    public static void SetSurfaces(this IGroundMarksService service, GroundMarks marks, uint snow, params SoftSurface[] surfaces) =>
        service.SetSurfaces(new SoftSurfacesRequest(marks, surfaces, snow, 0));

    /// <summary>
    /// The same, with the marks drawn in square steps, <paramref name="texelsPerMetre"/> to a metre: for ground whose
    /// textures are crisp pixels as large. A <paramref name="snow"/> of 0 leaves the snow out.
    /// </summary>
    public static void SetSurfaces(
        this IGroundMarksService service, GroundMarks marks, uint snow, float texelsPerMetre,
        params SoftSurface[] surfaces) =>
        service.SetSurfaces(new SoftSurfacesRequest(marks, surfaces, snow, texelsPerMetre));

    /// <summary>Gives presses a sole to name by <paramref name="id"/>.</summary>
    public static void SetStamp(this IGroundMarksService service, GroundMarks marks, uint id, GroundSole sole) =>
        service.SetStamp(new GroundStampRequest(marks, id, sole.Across, sole.Along, sole.Relief));

    /// <summary>Presses one thing in.</summary>
    public static GroundPressed Press(this IGroundMarksService service, GroundMarks marks, GroundPress press) =>
        service.Press(new GroundPressesRequest(marks, new[] { press })).Span[0];

    /// <summary>Lays metres of snow, sand or silt back into every mark of a soft ground.</summary>
    public static void Fill(this IGroundMarksService service, GroundMarks marks, uint ground, float metres) =>
        service.Fill(new GroundFillRequest(marks, ground, metres));

    /// <summary>The mark at one point of the ground.</summary>
    public static GroundMark Sample(this IGroundMarksService service, GroundMarks marks, Vector3 point) =>
        service.Sample(new GroundMarksSampleRequest(marks, new[] { point })).Span[0];

    /// <summary>Puts captured marks in place of those there.</summary>
    public static void Restore(this IGroundMarksService service, GroundMarks marks, ReadOnlyMemory<byte> captured) =>
        service.Restore(new GroundMarksRestoreRequest(marks, captured));
}

/// <summary>Common presses. Each is a <see cref="GroundPress"/> to change with <c>with</c>.</summary>
public static class GroundPresses
{
    /// <summary>
    /// A foot, by its sole. <paramref name="forward"/> is where its toe points, <paramref name="size"/> its width and
    /// length.
    /// </summary>
    public static GroundPress Foot(uint ground, uint stamp, Vector3 position, Vector3 forward, Vector2 size, float sink) => new()
    {
        Ground = ground, Shape = GroundPressShape.Stamp, Stamp = stamp, Position = position, Rotation = Facing(forward),
        HalfExtents = new Vector3(size.X / 2, 0, size.Y / 2), Sink = sink,
    };

    /// <summary>A round foot: a hoof, a crutch, an elephant's.</summary>
    public static GroundPress Hoof(uint ground, Vector3 position, float radius, float sink) => new()
    {
        Ground = ground, Shape = GroundPressShape.Cylinder, Position = position, Rotation = Quaternion.Identity,
        HalfExtents = new Vector3(radius, 0.05f, radius), Sink = sink,
    };

    /// <summary>
    /// A wheel that rolled from <paramref name="from"/> to <paramref name="position"/>, the ground under its middle
    /// then and now. <paramref name="axle"/> points along its axle.
    /// </summary>
    public static GroundPress Wheel(
        uint ground, Vector3 from, Vector3 position, Vector3 axle, float radius, float width, float sink) => new()
    {
        Ground = ground, Shape = GroundPressShape.Cylinder, Position = position, From = from, Swept = true,
        Rotation = Upright(axle), HalfExtents = new Vector3(radius, width / 2, radius), Sink = sink,
    };

    /// <summary>
    /// A body lying or sliding on the ground, by its box. <paramref name="ground"/> is the soft ground,
    /// <paramref name="center"/> the ground under its middle.
    /// </summary>
    public static GroundPress Body(uint ground, Vector3 center, Quaternion rotation, Vector3 halfExtents, float sink) => new()
    {
        Ground = ground, Shape = GroundPressShape.Box, Position = center, Rotation = rotation, HalfExtents = halfExtents,
        Sink = sink,
    };

    private static Quaternion Facing(Vector3 forward) =>
        Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.Atan2(-forward.X, -forward.Z));

    private static Quaternion Upright(Vector3 axis)
    {
        Vector3 along = Vector3.Normalize(axis);
        Vector3 cross = Vector3.Cross(Vector3.UnitY, along);
        // Straight down is the same axle as straight up.
        return cross.LengthSquared() < 1e-6f
            ? Quaternion.Identity
            : Quaternion.Normalize(new Quaternion(cross, 1 + Vector3.Dot(Vector3.UnitY, along)));
    }
}

/// <summary>
/// The underside of a sole: how far each place of a grid over it stands above its lowest, metres, x fastest, from its
/// left at the toe. NaN touches nothing.
/// </summary>
public sealed record GroundSole(uint Across, uint Along, ReadOnlyMemory<float> Relief)
{
    /// <summary>A boot: round at toe and heel, narrow at the arch, with bars across it <paramref name="tread"/> metres deep.</summary>
    public static GroundSole Boot(float tread = 0.008f)
    {
        const int Across = 12, Along = 32, Bars = 4;
        const float Round = 0.16f, Waist = 0.6f, Arch = 0.012f;
        float[] relief = new float[Across * Along];
        for (int row = 0; row < Along; row++)
        {
            float t = (row + 0.5f) / Along;
            float end = 1 - MathF.Min(MathF.Min(t, 1 - t) / Round, 1);
            float waist = MathF.Exp(-MathF.Pow((t - Waist) / 0.2f, 2));
            float half = 0.5f * MathF.Sqrt(1 - end * end) * (1 - 0.26f * waist);
            float height = Arch * MathF.Exp(-MathF.Pow((t - Waist) / 0.12f, 2)) + (row % Bars == 0 ? tread : 0);
            for (int column = 0; column < Across; column++)
            {
                float u = (column + 0.5f) / Across - 0.5f;
                relief[row * Across + column] = MathF.Abs(u) > half ? float.NaN : height;
            }
        }
        return new GroundSole(Across, Along, relief);
    }
}
