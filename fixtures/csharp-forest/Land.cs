using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Heightfields;
using Rusty.Engine.VegetationTiles;

namespace CsharpForest;

/// <summary>A tree the land grows: its species, its foot and how it stands.</summary>
internal readonly record struct Standing(uint Species, double X, double Z, float Yaw, float Scale);

/// <summary>
/// The ground and what grows on it, both functions of the place alone: a valley with a hillside on its
/// north, hills to the horizon, a meadow, and woods whose species change with the height and in broad
/// patches. The heightfield draws it and the forest's field is sampled from it.
/// </summary>
internal static class Land
{
    internal const uint Oak = 1, Pine = 2, Birch = 3, Shrub = 4;
    // The hillside: rises north (toward -z) from the valley.
    private const double HillFoot = 40, HillWidth = 420, HillHeight = 105;
    private const double RollScale = 260, RollHeight = 16, BumpScale = 45, BumpHeight = 2.2;
    private const double RangeFrom = 900, RangeWidth = 1_500, RangeScale = 1_100, RangeHeight = 260;
    // The meadow in the valley, where nothing grows, and the flat plot the species are compared on.
    private const double MeadowZ = 235, MeadowHalf = 55, MeadowReach = 700, MeadowEdge = 30;
    internal const double PlotX = 1_400, PlotZ = 900, PlotRadius = 150, PlotEdge = 90;
    private const double PlotHeight = 40;
    private const double PatchScale = 170, ClearingScale = 95, ClearingShare = .27;
    private const double PineFrom = .56, BirchTo = .43, PineHeight = 85, Mixing = .16;
    private const double ShrubShare = .45, ShrubSpacing = 1.35;

    internal static double Height(double x, double z)
    {
        double height = Rise((HillFoot - z) / HillWidth) * HillHeight
            + ((Noise(x / RollScale, z / RollScale, 3) - .5) * 2 * RollHeight)
            + ((Noise(x / BumpScale, z / BumpScale, 2) - .5) * 2 * BumpHeight);
        double away = Math.Sqrt((x * x) + (z * z));
        height += Rise((away - RangeFrom) / RangeWidth) * RangeHeight * Math.Pow(Noise((x + 9_000) / RangeScale, z / RangeScale, 4), 1.6);
        double plot = Rise((Math.Sqrt(Square(x - PlotX) + Square(z - PlotZ)) - PlotRadius) / PlotEdge);
        return PlotHeight + ((height - PlotHeight) * plot);
    }

    internal static Vector3 Point(double x, double z, double above = 0) => new((float)x, (float)(Height(x, z) + above), (float)z);

    /// <summary>How much of the ground is wooded here, 0 to 1.</summary>
    private static double Wooded(double x, double z)
    {
        double meadow = Math.Max((Math.Abs(z - MeadowZ) - MeadowHalf) / MeadowEdge, (Math.Abs(x) - MeadowReach) / MeadowEdge);
        double plot = (Math.Sqrt(Square(x - PlotX) + Square(z - PlotZ)) - PlotRadius) / PlotEdge;
        double clearing = (Noise(x / ClearingScale, z / ClearingScale, 2) - ClearingShare) * 12;
        return Math.Clamp(Math.Min(Math.Min(meadow, plot), clearing), 0, 1);
    }

    /// <summary>
    /// The trees with their feet in a square, one at most in each cell of <paramref name="spacing"/>
    /// metres, and shrubs between them.
    /// </summary>
    internal static IEnumerable<Standing> Trees(double x, double z, double size, double spacing)
    {
        foreach ((double px, double pz, long cx, long cz) in Spots(x, z, size, spacing, 0))
        {
            if (Unit(cx, cz, 3) >= Wooded(px, pz)) continue;
            double patch = Noise(px / PatchScale, pz / PatchScale, 3);
            uint species = Height(px, pz) > PineHeight || patch > PineFrom ? Pine : patch < BirchTo ? Birch : Oak;
            // A few of the others in every patch.
            double odd = Unit(cx, cz, 4);
            if (odd < Mixing) species = Oak + (uint)(odd / Mixing * 3);
            yield return new(species, px, pz, Turn(cx, cz), (float)(.72 + (.55 * Unit(cx, cz, 6))));
        }

        foreach ((double px, double pz, long cx, long cz) in Spots(x, z, size, spacing * ShrubSpacing, 10))
        {
            if (Unit(cx, cz, 13) >= ShrubShare * Wooded(px, pz)) continue;
            yield return new(Shrub, px, pz, Turn(cx, cz), (float)(.7 + (.7 * Unit(cx, cz, 16))));
        }
    }

    private static float Turn(long x, long z) => (float)(Unit(x, z, 5) * Math.Tau);

    private static IEnumerable<(double X, double Z, long Cx, long Cz)> Spots(double x, double z, double size, double spacing, int salt)
    {
        for (long cz = (long)Math.Floor(z / spacing); cz <= (long)Math.Floor((z + size) / spacing); cz++)
        for (long cx = (long)Math.Floor(x / spacing); cx <= (long)Math.Floor((x + size) / spacing); cx++)
        {
            double px = (cx + Unit(cx, cz, salt + 1)) * spacing, pz = (cz + Unit(cx, cz, salt + 2)) * spacing;
            if (px >= x && px < x + size && pz >= z && pz < z + size) yield return (px, pz, cx, cz);
        }
    }

    private static double Square(double value) => value * value;

    private static double Rise(double t)
    {
        t = Math.Clamp(t, 0, 1);
        return t * t * (3 - (2 * t));
    }

    /// <summary>Fractal value noise, 0 to 1.</summary>
    internal static double Noise(double x, double z, int octaves)
    {
        double sum = 0, amplitude = .5, total = 0;
        for (int octave = 0; octave < octaves; octave++)
        {
            double fx = Math.Floor(x), fz = Math.Floor(z), u = Rise(x - fx), v = Rise(z - fz);
            long ix = (long)fx, iz = (long)fz;
            double near = double.Lerp(Unit(ix, iz, 40 + octave), Unit(ix + 1, iz, 40 + octave), u);
            double far = double.Lerp(Unit(ix, iz + 1, 40 + octave), Unit(ix + 1, iz + 1, 40 + octave), u);
            sum += amplitude * double.Lerp(near, far, v);
            total += amplitude;
            amplitude *= .5;
            (x, z) = (x * 2.03, z * 2.03);
        }

        return sum / total;
    }

    /// <summary>A draw in 0 to 1 for a cell and a salt.</summary>
    private static double Unit(long x, long z, int salt)
    {
        ulong hash = unchecked(((ulong)x * 0x9E3779B97F4A7C15) ^ ((ulong)z * 0xC2B2AE3D27D4EB4F) ^ ((ulong)salt * 0x165667B19E3779F9));
        hash = unchecked((hash ^ (hash >> 30)) * 0xBF58476D1CE4E5B9);
        hash = unchecked((hash ^ (hash >> 27)) * 0x94D049BB133111EB);
        return ((hash ^ (hash >> 31)) >> 11) * (1.0 / (1UL << 53));
    }
}

/// <summary>The land as the heightfield draws it: litter under the trees, grass in the open, rock where it is steep.</summary>
internal sealed class DrawnLand : IHeightfieldSampler
{
    private const double RockFrom = .7, RockFull = 1.1;
    private static readonly Vector3 Grass = new(.2f, .3f, .08f), Dry = new(.34f, .32f, .13f), Rock = new(.3f, .28f, .25f);

    public void Sample(HeightfieldTileRequest tile, HeightfieldTileSamples samples)
    {
        for (int j = -1; j <= (int)tile.TileCells + 1; j++)
        for (int i = -1; i <= (int)tile.TileCells + 1; i++)
            samples.SetHeight(i, j, (float)Land.Height(tile.SampleX(i), tile.SampleZ(j)));

        for (int j = 0; j <= tile.TileCells; j++)
        for (int i = 0; i <= tile.TileCells; i++)
        {
            double x = tile.SampleX(i), z = tile.SampleZ(j);
            double east = samples.Height(i + 1, j) - samples.Height(i - 1, j), south = samples.Height(i, j + 1) - samples.Height(i, j - 1);
            double slope = Math.Sqrt((east * east) + (south * south)) / (2 * tile.CellSize);
            Vector3 colour = Vector3.Lerp(Grass, Dry, (float)Land.Noise(x / 35, z / 35, 3));
            colour = Vector3.Lerp(colour, Rock, (float)Math.Clamp((slope - RockFrom) / (RockFull - RockFrom), 0, 1));
            samples.SetColor(i, j, new(colour.X, colour.Y, colour.Z, 1));
        }
    }
}

/// <summary>The trees of a tile, their feet a little under the ground the heightfield draws.</summary>
internal sealed class Woods(double spacing) : IVegetationSampler
{
    internal const float Sink = .12f;

    public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
    {
        for (int j = -1; j <= (int)tile.TileCells + 1; j++)
        for (int i = -1; i <= (int)tile.TileCells + 1; i++)
            samples.SetHeight(i, j, (float)Land.Height(tile.SampleX(i), tile.SampleZ(j)));
        foreach (Standing tree in Land.Trees(tile.OriginX, tile.OriginZ, tile.TileCells * tile.CellSize, spacing))
        {
            Vector3 foot = new((float)(tree.X - tile.OriginX), (float)Land.Height(tree.X, tree.Z) - Sink, (float)(tree.Z - tile.OriginZ));
            samples.Records.Add(new VegetationRecord(tree.Species, foot, tree.Yaw, tree.Scale));
        }
    }
}
