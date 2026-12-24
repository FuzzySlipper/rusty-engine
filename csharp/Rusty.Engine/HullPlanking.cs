using System;
using System.Collections.Generic;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>A hollow ship to run into, from the <see cref="HullForm"/> it floats by.</summary>
public static class HullPlanking
{
    /// <summary>
    /// Adds a form's planking, open at the top: its floor, its two sides in <paramref name="along"/> sections
    /// from stern to bow, its transom and its stem. The space inside is <see cref="HullForm.Inside"/>.
    /// </summary>
    public static BodyShape Planks(this BodyShape shape, HullForm form, float planking, int along = 12)
    {
        Skin outside = new(form), inside = new(form.Inside(planking));
        float keel = outside.Bottom, rail = outside.Top;
        var floor = new List<Vector3>();
        for (int station = 0; station <= along; station++)
        {
            float z = outside.At(2f * station / along - 1);
            foreach (float y in (ReadOnlySpan<float>)[keel, inside.Bottom])
                floor.AddRange([outside.Edge(-1, y, z), outside.Edge(1, y, z)]);
        }
        shape.Convex(floor.ToArray());
        Span<float> heights = [inside.Bottom, rail];
        Span<Vector3> corners = stackalloc Vector3[8];
        for (int section = 0; section < along; section++)
        for (int side = -1; side <= 1; side += 2)
        {
            int corner = 0;
            for (int end = 0; end <= 1; end++)
            {
                float z = outside.At(2f * (section + end) / along - 1);
                foreach (float y in heights)
                {
                    corners[corner++] = outside.Edge(side, y, z);
                    corners[corner++] = inside.Edge(side, y, z);
                }
            }
            shape.Convex(corners);
        }
        foreach ((float outer, float inner) in (ReadOnlySpan<(float, float)>)[(outside.At(-1), inside.At(-1)), (outside.At(1), inside.At(1))])
        {
            int corner = 0;
            foreach (float z in (ReadOnlySpan<float>)[outer, inner])
            foreach (float y in heights)
            {
                corners[corner++] = outside.Edge(-1, y, z);
                corners[corner++] = outside.Edge(1, y, z);
            }
            shape.Convex(corners);
        }
        return shape;
    }

    /// <summary>
    /// Adds a deck between a form's planks, its top at <paramref name="height"/>, from <paramref name="aft"/>
    /// to <paramref name="fore"/> along the hull. With an <paramref name="opening"/> it is two strips, that far
    /// from the middle and out to the sides, with a hatch between them.
    /// </summary>
    /// <param name="opening">Half the hatch's width.</param>
    public static BodyShape Deck(this BodyShape shape, HullForm form, float planking, float height, float thickness,
        float aft, float fore, float opening = 0)
    {
        const int stations = 8;
        Skin inside = new(form.Inside(planking));
        (aft, fore) = (MathF.Max(aft, inside.At(-1)), MathF.Min(fore, inside.At(1)));
        var strip = new List<Vector3>();
        foreach (int side in opening > 0 ? (int[])[-1, 1] : [1])
        {
            strip.Clear();
            for (int station = 0; station <= stations; station++)
            {
                float z = float.Lerp(aft, fore, station / (float)stations);
                Vector3 edge = inside.Edge(side, height, z);
                Vector3 other = opening > 0 ? edge with { X = form.Center.X + side * opening } : inside.Edge(-side, height, z);
                foreach (Vector3 top in (ReadOnlySpan<Vector3>)[edge, other]) strip.AddRange([top, top - Vector3.UnitY * thickness]);
            }
            shape.Convex(strip.ToArray());
        }
        return shape;
    }

    /// <summary>One side of the planking: the beam by height and place along the hull.</summary>
    private readonly struct Skin(Vector3 center, Vector3 half, float stern, float bow, float floor)
    {
        public Skin(HullForm form) : this(form.Center, form.HalfExtents, form.Stern, form.Bow, form.Floor) { }
        public Skin(OceanDryVolume dry) : this(dry.Center, dry.HalfExtents, dry.Ends.X, dry.Ends.Y, dry.Floor) { }

        public float Bottom => center.Y - half.Y;
        public float Top => center.Y + half.Y;
        /// <summary>The place along the hull a share of the way from its middle to the stern (-1) or the bow (1).</summary>
        public float At(float share) => center.Z + share * half.Z;

        /// <summary>Where the skin is on one side (-1 or 1) at a height and a place along the hull.</summary>
        public Vector3 Edge(float side, float y, float z)
        {
            float along = float.Clamp((z - center.Z) / half.Z, -1, 1), up = float.Clamp((y - Bottom) / (2 * half.Y), 0, 1);
            float beam = half.X * (1 - (1 - (along > 0 ? bow : stern)) * along * along) * float.Lerp(floor, 1, up);
            return new(center.X + side * beam, y, z);
        }
    }
}
