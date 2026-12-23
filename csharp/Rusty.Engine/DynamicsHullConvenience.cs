using System;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct DynamicsOceanEntry
{
    /// <summary>Sea water's density in kilograms per cubic metre.</summary>
    public const float SeaWaterDensity = 1025;

    /// <summary>An ocean as sea water, with the drag that settles a light raft within a few seconds.</summary>
    public DynamicsOceanEntry(Ocean Ocean)
        : this(Ocean, SeaWaterDensity, DynamicsWaterPlane.SettlingDrag, DynamicsWaterPlane.SettlingDrag)
    {
    }
}

public readonly partial record struct DynamicsHullCell
{
    /// <summary>A box along the body's own axes.</summary>
    public DynamicsHullCell(Vector3 Center, Vector3 HalfExtents)
        : this(Center, HalfExtents, Quaternion.Identity)
    {
    }
}

public readonly partial record struct DynamicsHullDrag
{
    /// <summary>
    /// A seagoing hull whose length runs along the body's z: it slips along its keel, its keel holds it
    /// against the wind across, and it stops heaving and rolling within a few swings.
    /// </summary>
    public static DynamicsHullDrag Ship => new(
        Linear: new Vector3(AcrossRate, UpRate, AlongRate),
        Quadratic: new Vector3(AcrossPerMetre, UpPerMetre, AlongPerMetre));

    private const float AcrossRate = 0.3f;
    private const float UpRate = 0.6f;
    private const float AlongRate = 0.01f;
    private const float AcrossPerMetre = 0.3f;
    private const float UpPerMetre = 0.2f;
    private const float AlongPerMetre = 0.004f;
}

/// <summary>
/// A simple ship's shape: a box about <paramref name="Center"/> in the body's space, its length along z,
/// that narrows toward its ends and its floor. One form gives a ship both the hull it floats by and the
/// dry space inside it. The bow is at +z.
/// </summary>
/// <param name="Bow">The share of its beam left at the bow (+z).</param>
/// <param name="Stern">The share of its beam left at the stern (-z).</param>
/// <param name="Floor">The share of its beam left at its floor.</param>
public readonly record struct HullForm(Vector3 Center, Vector3 HalfExtents, float Bow, float Stern, float Floor)
{
    /// <summary>The space the form fills, in cubic metres: what a hull of it displaces when wholly under.</summary>
    public float Volume => 8 * HalfExtents.X * HalfExtents.Y * HalfExtents.Z
        * (1 + Floor) / 2 * (0.5f * (MeanEnd(Stern, 0, 1) + MeanEnd(Bow, 0, 1)));

    /// <summary>
    /// What the form displaces when it floats level with <paramref name="draft"/> metres of it under water.
    /// A ship of that volume's weight, with its centre of mass straight over or under that centre, floats so.
    /// </summary>
    public HullDisplacement At(float draft)
    {
        float astern = MeanEnd(Stern, 0, 1);
        float ahead = MeanEnd(Bow, 0, 1);
        // The section's width over the draft, and its first moment about the keel.
        float widening = (1 - Floor) / (2 * HalfExtents.Y);
        float area = draft * (Floor + widening * draft / 2);
        float moment = draft * draft * (Floor / 2 + widening * draft / 3);
        return new(
            2 * HalfExtents.X * HalfExtents.Z * (astern + ahead) * area,
            Center + new Vector3(0, moment / area - HalfExtents.Y, HalfExtents.Z * (Bow - Stern) / (4 * (astern + ahead))));
    }

    /// <summary>
    /// The form as displacement cells: <paramref name="along"/> sections from stern to bow, each of
    /// <paramref name="up"/> layers of <paramref name="across"/> boxes. Together the boxes hold the form's
    /// <see cref="Volume"/> however many there are. A ship needs enough sections to feel a wave shorter than
    /// itself: about its length over a quarter of the shortest wave that should move it.
    /// </summary>
    public DynamicsHullCell[] Cells(int along, int up, int across)
    {
        var cells = new DynamicsHullCell[along * up * across];
        int next = 0;
        for (int section = 0; section < along; section++)
        {
            float aft = 2f * section / along - 1;
            float fore = 2f * (section + 1) / along - 1;
            float length = Width(aft, fore);
            for (int layer = 0; layer < up; layer++)
            {
                // The beam runs straight from floor to top, so a layer's middle has its mean.
                float height = (layer + 0.5f) / up;
                float half = HalfExtents.X * length * float.Lerp(Floor, 1, height);
                var extents = new Vector3(half / across, HalfExtents.Y / up, HalfExtents.Z / along);
                for (int strip = 0; strip < across; strip++)
                {
                    cells[next++] = new DynamicsHullCell(
                        Center + new Vector3(
                            half * ((2 * strip + 1f) / across - 1),
                            HalfExtents.Y * (2 * height - 1),
                            HalfExtents.Z * (aft + fore) / 2),
                        extents);
                }
            }
        }
        return cells;
    }

    /// <summary>
    /// The space inside planking about <paramref name="planking"/> metres thick, open at the top: the dry
    /// volume of a hull of this form.
    /// </summary>
    public OceanDryVolume Inside(float planking)
    {
        float half = HalfExtents.X;
        float Share(float outside) => MathF.Max((half * outside - planking) / (half - planking), 0);
        return new(
            Center + new Vector3(0, planking / 2, 0),
            Quaternion.Identity,
            HalfExtents - new Vector3(planking, planking / 2, planking),
            new Vector2(Share(Stern), Share(Bow)),
            Share(Floor));
    }

    /// <summary>The mean share of the beam between two places along the hull, from -1 at the stern to 1 at the bow.</summary>
    private float Width(float aft, float fore)
    {
        float astern = MathF.Min(fore, 0) - MathF.Min(aft, 0);
        float ahead = MathF.Max(fore, 0) - MathF.Max(aft, 0);
        return (astern * MeanEnd(Stern, MathF.Min(aft, 0), MathF.Min(fore, 0))
            + ahead * MeanEnd(Bow, MathF.Max(aft, 0), MathF.Max(fore, 0))) / (fore - aft);
    }

    /// <summary>The mean over a stretch of the parabola that falls from 1 amidships to <paramref name="end"/>.</summary>
    private static float MeanEnd(float end, float from, float to) =>
        1 - (1 - end) * (from * from + from * to + to * to) / 3;
}

/// <summary>The water a hull displaces: its volume in cubic metres, and its centre in the body's space.</summary>
public readonly record struct HullDisplacement(float Volume, Vector3 Center);

public static class DynamicsHullConvenience
{
    /// <summary>Floats <paramref name="body"/> by a hull of <paramref name="cells"/> instead of by its collision shape.</summary>
    public static DynamicsHullReceipt SetHull(this IDynamicsService dynamics, DynamicsBody body,
        ReadOnlyMemory<DynamicsHullCell> cells, DynamicsHullDrag drag) =>
        dynamics.SetHull(new DynamicsHullRequest(body, cells, drag));
}
