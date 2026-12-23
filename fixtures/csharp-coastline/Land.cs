using System.Numerics;

namespace CsharpCoastline;

/// <summary>A tree the land grows: its species, its foot and how it stands.</summary>
internal readonly record struct Standing(uint Species, float X, float Z, float Yaw, float Scale);

/// <summary>
/// The lie of the land, all of it a function of the place alone: open sea to the south (−z), a headland on
/// the west (−x) that keeps the storm off a cove, a beach at the cove's head, woods behind it, and a bluff
/// at the beach's west end. The drawn ground, the ground that collides, the sea's bed and the trees are
/// readings of it.
/// </summary>
internal static class Land
{
    internal const uint Oak = 1, Pine = 2, Birch = 3, Shrub = 4, Snag = 5;

    internal const float OpenDepth = 60;
    // The shoreline.
    private const float MainlandZ = 112, CoastFalls = 0.32f, CoveRadius = 118, HeadlandWidth = 72, TipWidth = 34, Blend = 34;
    private static readonly Vector2 Cove = new(-12, 2), HeadlandRoot = new(-196, 190), HeadlandTip = new(-216, -300);
    // The beach: a gentle foreshore under the water, a steeper face over it, then its flat top.
    private const float ForeshoreSlope = 0.1f, FaceSlope = 0.135f, FaceWidth = 17, TopSlope = 0.035f, TopWidth = 26;
    private const float CoveDepth = 8.5f, CliffFootDepth = 7, CliffFootFall = 9, DeepBegins = 40, DeepFull = 620;
    // What stands on the land.
    private const int LedgeCount = 5;
    private const float RidgeHeight = 46, RidgeEnd = 17, RidgeBack = 70, CliffFoot = 3, CliffWidth = 27;
    private const float BluffHeight = 33, BluffFlat = 46, BluffReach = 142;
    private static readonly Vector2 Bluff = new(-138, 178);
    private const float HillsBegin = 34, HillsFull = 620, HillHeight = 92, RangeBegin = 900, RangeFull = 3_800, RangeHeight = 620;

    /// <summary>Where the light stands, on a levelled knoll at the headland's end.</summary>
    internal static readonly Vector2 Tower = new(-214, -286);
    private const float KnollHeight = 19, KnollFlat = 9, KnollReach = 34;

    /// <summary>The way ashore: from the surf up the beach, into the woods, round into the evening sun and out on the bluff.</summary>
    internal static readonly Vector2[] Path = [new(-6, 122), new(-2, 142), new(9, 170), new(4, 200), new(-22, 226), new(-62, 236), new(-94, 208), new(-110, 180), new(-104, 158), new(-87, 140)];
    private const float PathClear = 2.6f, LookoutClear = 9, LookoutOpens = 75, LookoutBehind = 3, LookoutAlong = 0.45f;
    /// <summary>Where the way turns into the low sun: a few birches stand there, and no pines, so it comes through their leaves.</summary>
    private const int GladeAt = 6;
    private const float GladeLong = 110, GladeBehind = 12, GladeHalfWidth = 13, GladeWood = 0.3f;
    private static readonly Vector2 GladeWay = Vector2.Normalize(new(-0.54f, -0.84f));
    /// <summary>Trees the storm has stripped, at the top of the beach.</summary>
    internal static readonly Standing[] Snags = [new(Snag, 7, 131.5f, 0.4f, 1), new(Snag, 31, 137, 2.1f, 0.86f), new(Snag, -47, 131, 4.0f, 0.78f)];

    private const float BareFrom = -120, BareTo = -60, ForestFrom = 36, TreeLine = 3.2f, PatchScale = 150, ClearingScale = 80, ClearingShare = 0.24f, Mixing = 0.18f;
    private const float PineFrom = 0.55f, BirchTo = 0.42f, PineHeight = 95, ShrubShare = 0.5f, ShrubSpacing = 1.3f, SteepestTree = 0.75f;

    /// <summary>The ground's height over the sea's mean level.</summary>
    internal static float Height(float x, float z)
    {
        float shore = Shore(x, z), cliffs = Cliffs(x, z);
        float broad = Noise(x / 230, z / 230, 3), rough = Noise(x / 34, z / 34, 3), fine = Noise(x / 7, z / 7, 2);
        if (shore <= 0)
        {
            float beach = MathF.Max(ForeshoreSlope * shore, -CoveDepth), foot = -CliffFootDepth * (1 - MathF.Exp(shore / CliffFootFall));
            float near = float.Lerp(beach, MathF.Min(foot, beach), cliffs);
            float open = Smooth(DeepBegins, DeepFull, -z) * Smooth(0, 160, -shore);
            return float.Lerp(near, -OpenDepth, open) + (rough * 1.6f + fine * 0.35f * cliffs) * Smooth(0, 40, -shore);
        }
        float sand = FaceSlope * MathF.Min(shore, FaceWidth) + TopSlope * float.Clamp(shore - FaceWidth, 0, TopWidth);
        float hills = HillHeight * Smooth(HillsBegin, HillsFull, shore) * (1 + 0.7f * broad) + 7 * (rough + 0.4f) * Smooth(HillsBegin, 130, shore);
        float ranges = RangeHeight * Smooth(RangeBegin, RangeFull, z) * MathF.Pow(0.5f + 0.5f * Noise(x / 1_300 + 7, z / 1_300, 5), 1.7f);
        float rock = Smooth(CliffFoot, CliffFoot + CliffWidth, shore + 5 * rough);
        float along = float.Clamp((z - HeadlandTip.Y) / (HeadlandRoot.Y - HeadlandTip.Y), 0, 1);
        // Gullies and buttresses down the rock, and ledges across it.
        float crag = Smooth(0.02f, 0.35f, rock) * Smooth(1, 0.55f, rock);
        rock = float.Clamp(rock + crag * (0.30f * MathF.Abs(Noise(x / 19, z / 19, 3)) - 0.16f + 0.05f * MathF.Sin((rock + 0.15f * rough) * LedgeCount * MathF.Tau)), 0, 1);
        float ridge = float.Lerp(RidgeEnd, RidgeHeight, Smooth(0.05f, 0.5f, along)) * rock * Headland(x, z) * (1 + 0.16f * rough) * Smooth(RidgeBack + 130, RidgeBack, z);
        float bluff = BluffHeight * rock * Smooth(BluffReach, BluffFlat, Vector2.Distance(new(x, z), Bluff));
        float ground = MathF.Max(sand, sand * 0.3f + MathF.Sqrt(MathF.Sqrt(ridge * ridge * ridge * ridge + bluff * bluff * bluff * bluff))) + hills + ranges + fine * 0.22f * Smooth(6, 40, shore);
        float knoll = Smooth(KnollReach, KnollFlat, Vector2.Distance(new(x, z), Tower));
        return float.Lerp(ground, KnollHeight, knoll);
    }

    /// <summary>Metres inland from the water's edge, and less than nothing off it.</summary>
    internal static float Shore(float x, float z)
    {
        float mainland = z - MainlandZ + CoastFalls * MathF.Max(x - 90, 0) + 22 * Noise(x / 170, 0.4f, 2)
            + 170 * Noise(x / 900, 3.7f, 4) * Smooth(260, 900, MathF.Abs(x + 60));
        float headland = float.Lerp(TipWidth, HeadlandWidth, Smooth(0, 0.6f, Along(x, z))) - ToHeadland(x, z);
        float land = -SmoothMin(-mainland, -headland);
        return SmoothMin(land, Vector2.Distance(new(x, z), Cove) - CoveRadius) + 5 * Noise(x / 27, z / 27, 2) * Smooth(0, 1, 0.25f + Cliffs(x, z));
    }

    /// <summary>How rocky the shore is here: none along the beach, all of it round the headland and under the bluff.</summary>
    private static float Cliffs(float x, float z) => MathF.Max(Smooth(-52, -92, x) * Smooth(260, 200, z), Smooth(150, 260, x));

    private static float Headland(float x, float z) => Smooth(HeadlandWidth * 1.9f, HeadlandWidth * 0.5f, ToHeadland(x, z));

    private static float Along(float x, float z)
    {
        Vector2 axis = HeadlandRoot - HeadlandTip;
        return float.Clamp(Vector2.Dot(new Vector2(x, z) - HeadlandTip, axis) / axis.LengthSquared(), 0, 1);
    }

    private static float ToHeadland(float x, float z) => Vector2.Distance(new(x, z), Vector2.Lerp(HeadlandTip, HeadlandRoot, Along(x, z)));

    /// <summary>How calm the headland keeps the water, 0 to 1: the storm comes from the south-west.</summary>
    internal static float Shelter(float x, float z)
    {
        // Along the storm's way from the headland's end, the lee is to the right.
        float lee = (x - HeadlandTip.X - 20) - 0.55f * (z - HeadlandTip.Y);
        return 0.72f * Smooth(170, -60, lee) * Smooth(HeadlandTip.Y - 20, HeadlandTip.Y + 150, z);
    }

    internal static Vector3 Point(Vector2 place, float above = 0) => new(place.X, Height(place.X, place.Y) + above, place.Y);

    internal static float Steepness(float x, float z)
    {
        const float Near = 1.5f;
        return new Vector2(Height(x + Near, z) - Height(x - Near, z), Height(x, z + Near) - Height(x, z - Near)).Length() / (2 * Near);
    }

    /// <summary>Metres to the way ashore.</summary>
    internal static float ToPath(float x, float z)
    {
        float nearest = float.MaxValue;
        Vector2 at = new(x, z);
        for (int leg = 1; leg < Path.Length; leg++)
        {
            Vector2 from = Path[leg - 1], along = Path[leg] - from;
            float share = float.Clamp(Vector2.Dot(at - from, along) / along.LengthSquared(), 0, 1);
            nearest = MathF.Min(nearest, Vector2.Distance(at, from + along * share));
        }
        return nearest;
    }

    /// <summary>How much of the ground is wooded here, 0 to 1.</summary>
    private static float Wooded(float x, float z)
    {
        float shore = Shore(x, z), height = Height(x, z);
        if (height < TreeLine || shore < 18 || Vector2.Distance(new(x, z), Tower) < KnollReach || Vector2.Distance(new(x, z), Path[^1]) < LookoutClear
            || (z < Path[^1].Y + LookoutBehind + LookoutAlong * MathF.Max(x - Path[^1].X, 0) && Vector2.Distance(new(x, z), Path[^1]) < LookoutOpens)) return 0;
        // The headland is blown nearly bare.
        float bare = 1 - Headland(x, z) * (0.8f * Smooth(150, 40, z) + 0.2f * Smooth(BareTo, BareFrom, z));
        float edge = Smooth(18, ForestFrom, shore), clearing = float.Clamp((0.5f + 0.5f * Noise(x / ClearingScale, z / ClearingScale, 2) - ClearingShare) * 10, 0.12f, 1);
        return Steepness(x, z) > SteepestTree ? 0 : edge * clearing * bare * (Glade(x, z) ? GladeWood : 1);
    }

    private static bool Glade(float x, float z)
    {
        Vector2 from = new Vector2(x, z) - Path[GladeAt];
        return Vector2.Dot(from, GladeWay) is > -GladeBehind and < GladeLong && MathF.Abs(from.X * GladeWay.Y - from.Y * GladeWay.X) < GladeHalfWidth;
    }

    /// <summary>The trees with their feet in a square, one at most in each cell of <paramref name="spacing"/> metres, shrubs between them, and the snags.</summary>
    internal static IEnumerable<Standing> Trees(float x, float z, float size, float spacing)
    {
        foreach ((float px, float pz, int cx, int cz) in Spots(x, z, size, spacing, 0))
        {
            if (Unit(cx, cz, 3) >= Wooded(px, pz) || ToPath(px, pz) < PathClear) continue;
            float patch = 0.5f + 0.5f * Noise(px / PatchScale, pz / PatchScale, 3);
            uint species = Shore(px, pz) < 60 || Height(px, pz) > PineHeight || patch > PineFrom ? Pine : patch < BirchTo ? Birch : Oak;
            // A few of the others in every patch.
            float odd = Unit(cx, cz, 4);
            if (odd < Mixing) species = Oak + (uint)(odd / Mixing * 3);
            if (Glade(px, pz)) species = Birch;
            yield return new(species, px, pz, Turn(cx, cz), 0.7f + 0.55f * Unit(cx, cz, 6));
        }
        foreach ((float px, float pz, int cx, int cz) in Spots(x, z, size, spacing * ShrubSpacing, 10))
        {
            if (Unit(cx, cz, 13) >= ShrubShare * Wooded(px, pz) || ToPath(px, pz) < PathClear) continue;
            yield return new(Shrub, px, pz, Turn(cx, cz), 0.7f + 0.7f * Unit(cx, cz, 16));
        }
        foreach (Standing snag in Snags)
            if (snag.X >= x && snag.X < x + size && snag.Z >= z && snag.Z < z + size) yield return snag;
    }

    private static float Turn(int x, int z) => Unit(x, z, 5) * MathF.Tau;

    private static IEnumerable<(float X, float Z, int Cx, int Cz)> Spots(float x, float z, float size, float spacing, int salt)
    {
        for (int cz = (int)MathF.Floor(z / spacing); cz <= (int)MathF.Floor((z + size) / spacing); cz++)
        for (int cx = (int)MathF.Floor(x / spacing); cx <= (int)MathF.Floor((x + size) / spacing); cx++)
        {
            float px = (cx + Unit(cx, cz, salt + 1)) * spacing, pz = (cz + Unit(cx, cz, salt + 2)) * spacing;
            if (px >= x && px < x + size && pz >= z && pz < z + size) yield return (px, pz, cx, cz);
        }
    }

    private static float SmoothMin(float a, float b)
    {
        float h = float.Clamp(0.5f + 0.5f * (b - a) / Blend, 0, 1);
        return float.Lerp(b, a, h) - Blend * h * (1 - h) * 0.5f;
    }

    internal static float Smooth(float from, float to, float value)
    {
        float t = float.Clamp((value - from) / (to - from), 0, 1);
        return t * t * (3 - 2 * t);
    }

    /// <summary>Fractal value noise, −1 to 1.</summary>
    internal static float Noise(float x, float z, int octaves)
    {
        float sum = 0, total = 0, amplitude = 1;
        for (int octave = 0; octave < octaves; octave++)
        {
            float fx = MathF.Floor(x), fz = MathF.Floor(z), u = Smooth(0, 1, x - fx), v = Smooth(0, 1, z - fz);
            int ix = (int)fx, iz = (int)fz, salt = 40 + octave;
            sum += amplitude * float.Lerp(float.Lerp(Unit(ix, iz, salt), Unit(ix + 1, iz, salt), u), float.Lerp(Unit(ix, iz + 1, salt), Unit(ix + 1, iz + 1, salt), u), v);
            total += amplitude;
            amplitude *= 0.5f;
            (x, z) = (x * 2.03f, z * 2.03f);
        }
        return 2 * sum / total - 1;
    }

    /// <summary>A draw in 0 to 1 for a cell and a salt.</summary>
    private static float Unit(int x, int z, int salt)
    {
        uint mixed = unchecked((uint)(x * 374761393 + z * 668265263 + salt * 974711));
        mixed = unchecked((mixed ^ (mixed >> 15)) * 2246822519);
        mixed = unchecked((mixed ^ (mixed >> 13)) * 3266489917);
        return ((mixed ^ (mixed >> 16)) >> 8) * (1f / (1 << 24));
    }
}
