global using Land = CsharpSkirmish.Land;

using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Heightfields;
using Rusty.Engine.VegetationTiles;

namespace CsharpSkirmish;

/// <summary>A tree the land grows.</summary>
internal readonly record struct Standing(uint Species, float X, float Z, float Yaw, float Scale);

/// <summary>A field between woods, all of it a function of the place: gently uneven where they fight, hills around.</summary>
internal static class Land
{
    internal const uint Oak = 1, Pine = 2, Birch = 3, Shrub = 4;
    internal const float Spacing = 7;
    /// <summary>The oak the leaves come down from, by itself in the field.</summary>
    internal static readonly Standing LoneOak = new(Oak, -58, 44, 0.7f, 1.05f);
    private const float FieldHalfWidth = 210, FieldNorth = -190, FieldSouth = 90, WoodsEdge = 60;
    private const float RiseFrom = 260, RiseWidth = 900, RiseHeight = 95, Rolling = 1.3f, RollingScale = 70;

    internal static float Height(double x, double z)
    {
        float away = MathF.Sqrt((float)(x * x + z * z));
        float far = Smooth((away - RiseFrom) / RiseWidth);
        return Rolling * 2 * (Noise(x / RollingScale, z / RollingScale) - 0.5f) + far * RiseHeight * (0.3f + 0.9f * Noise(x / 420 + 31, z / 420));
    }

    internal static Vector3 Point(double x, double z, double above = 0) => new((float)x, Height(x, z) + (float)above, (float)z);

    private static float Wooded(float x, float z)
    {
        float outside = MathF.Max(MathF.Max(MathF.Abs(x) - FieldHalfWidth, FieldNorth - z), z - FieldSouth) + 45 * (Noise(x / 48, z / 48) - 0.5f);
        return Math.Clamp(outside / WoodsEdge, 0, 1) * (Noise(x / 110 + 7, z / 110) > 0.3f ? 1 : 0.15f);
    }

    internal static IEnumerable<Standing> Trees(double x, double z, double size)
    {
        if (LoneOak.X >= x && LoneOak.X < x + size && LoneOak.Z >= z && LoneOak.Z < z + size) yield return LoneOak;
        for (long cz = (long)Math.Floor(z / Spacing); cz <= (long)Math.Floor((z + size) / Spacing); cz++)
        for (long cx = (long)Math.Floor(x / Spacing); cx <= (long)Math.Floor((x + size) / Spacing); cx++)
        {
            float px = (cx + Unit(cx, cz, 1)) * Spacing, pz = (cz + Unit(cx, cz, 2)) * Spacing;
            if (px < x || px >= x + size || pz < z || pz >= z + size || Unit(cx, cz, 3) >= Wooded(px, pz)) continue;
            float kind = Unit(cx, cz, 4);
            uint species = kind < 0.45f ? Oak : kind < 0.7f ? Birch : kind < 0.82f ? Pine : Shrub;
            yield return new(species, px, pz, Unit(cx, cz, 5) * MathF.Tau, 0.7f + 0.5f * Unit(cx, cz, 6));
        }
    }

    /// <summary>Value noise from 0 to 1 in two octaves.</summary>
    internal static float Noise(double x, double z) => (2 * Octave(x, z, 40) + Octave(x * 2.03, z * 2.03, 41)) / 3;

    private static float Octave(double x, double z, int salt)
    {
        long ix = (long)Math.Floor(x), iz = (long)Math.Floor(z);
        float u = Smooth((float)(x - ix)), v = Smooth((float)(z - iz));
        return float.Lerp(float.Lerp(Unit(ix, iz, salt), Unit(ix + 1, iz, salt), u), float.Lerp(Unit(ix, iz + 1, salt), Unit(ix + 1, iz + 1, salt), u), v);
    }

    private static float Smooth(float share)
    {
        share = Math.Clamp(share, 0, 1);
        return share * share * (3 - 2 * share);
    }

    /// <summary>From 0 to 1 for a cell and a salt, the same every time.</summary>
    internal static float Unit(long x, long z, int salt)
    {
        ulong mixed = unchecked(((ulong)x * 0x9E3779B97F4A7C15) ^ ((ulong)z * 0xC2B2AE3D27D4EB4F) ^ ((ulong)salt * 0x165667B19E3779F9));
        mixed = unchecked((mixed ^ mixed >> 30) * 0xBF58476D1CE4E5B9);
        mixed = unchecked((mixed ^ mixed >> 27) * 0x94D049BB133111EB);
        return (float)(((mixed ^ mixed >> 31) >> 11) * (1.0 / (1UL << 53)));
    }
}

/// <summary>The ground as it is drawn: grass, drier in patches, worn to earth where the lines and the guns stand.</summary>
internal sealed class DrawnLand : IHeightfieldSampler
{
    private static readonly Vector3 Grass = new(0.2f, 0.29f, 0.085f), Dry = new(0.37f, 0.34f, 0.15f), Worn = new(0.34f, 0.27f, 0.17f);

    public void Sample(HeightfieldTileRequest tile, HeightfieldTileSamples samples)
    {
        for (int j = -1; j <= (int)tile.TileCells + 1; j++)
        for (int i = -1; i <= (int)tile.TileCells + 1; i++)
            samples.SetHeight(i, j, Land.Height(tile.SampleX(i), tile.SampleZ(j)));
        for (int j = 0; j <= tile.TileCells; j++)
        for (int i = 0; i <= tile.TileCells; i++)
        {
            double x = tile.SampleX(i), z = tile.SampleZ(j);
            Vector3 colour = Vector3.Lerp(Grass, Dry, Land.Noise(x / 30, z / 30));
            float worn = MathF.Exp(-(float)(z * z) / 18) * (Math.Abs(x) < 42 ? 1 : 0.4f) + MathF.Exp(-(float)(Math.Pow((x - Camp.Centre.X) / 16, 2) + Math.Pow((z - Camp.Centre.Y) / 10, 2)));
            colour = Vector3.Lerp(colour, Worn, Math.Clamp(worn * (0.4f + Land.Noise(x / 3, z / 3)), 0, 0.85f));
            samples.SetColor(i, j, new(colour.X, colour.Y, colour.Z, 1));
        }
    }
}

/// <summary>The trees of a tile, their feet a little in the ground.</summary>
internal sealed class Woods : IVegetationSampler
{
    private const float Sink = 0.12f;

    public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
    {
        for (int j = -1; j <= (int)tile.TileCells + 1; j++)
        for (int i = -1; i <= (int)tile.TileCells + 1; i++)
            samples.SetHeight(i, j, Land.Height(tile.SampleX(i), tile.SampleZ(j)));
        foreach (Standing tree in Land.Trees(tile.OriginX, tile.OriginZ, tile.TileCells * tile.CellSize))
            samples.Records.Add(new VegetationRecord(tree.Species,
                new((float)(tree.X - tile.OriginX), Land.Height(tree.X, tree.Z) - Sink, (float)(tree.Z - tile.OriginZ)), tree.Yaw, tree.Scale));
    }
}
