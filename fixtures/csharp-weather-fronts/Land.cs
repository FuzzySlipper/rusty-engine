using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Heightfields;
using Rusty.Engine.VegetationTiles;

namespace CsharpWeatherFronts;

/// <summary>
/// The lie of the land, a function of the place alone: a plain in the west (−x), a ridge that runs north and south
/// across the wind, a valley in its lee and a lower ridge beyond that. What is drawn and what the weather goes over
/// are readings of it.
/// </summary>
internal static class Land
{
    /// <summary>What the weather is told of the land: the mean height of so many cells a side about the world's zero.</summary>
    private const int WeatherCells = 160, WeatherReadings = 3;
    private const double WeatherCell = 512;

    private const float Plain = 90, Rolling = 70, Ridge = 1350, RidgeWidth = 3400, RidgeBends = 1500, Beyond = 820, BeyondAt = 17_000, BeyondWidth = 3600, Foothills = 260;
    /// <summary>A pass lets the ridge down here, and rivers have cut the slopes.</summary>
    private const float PassAt = -9500, PassWidth = 2200, PassDepth = 0.55f, Cut = 330;

    internal static readonly (string Name, Vector2 At)[] Villages = [("Westham", new(-9_000, 600)), ("Leeford", new(8_600, -300))];

    /// <summary>Metres above the world's zero.</summary>
    internal static float Height(float x, float z)
    {
        float broad = Noise(x / 9000, z / 9000, 3), crag = 1 - MathF.Abs(Noise(x / 2600 + 7, z / 2600, 5)), fine = Noise(x / 420, z / 420, 4);
        float across = x + RidgeBends * Noise(z / 11_000, 0.3f, 2), pass = 1 - PassDepth * MathF.Exp(-Square((z - PassAt) / PassWidth));
        float main = Hill(across / RidgeWidth) * pass, beyond = Hill((across - BeyondAt) / BeyondWidth);
        float rise = Ridge * main * (0.72f + 0.4f * crag) + Beyond * beyond * (0.7f + 0.4f * crag);
        // Gullies in the slopes, none on the flat nor along the crest.
        float slope = 4 * main * (1 - main) + 4 * beyond * (1 - beyond);
        rise -= Cut * slope * Square(MathF.Max(0, 1 - 2.2f * MathF.Abs(Noise(x / 3400, z / 1900 + 3, 3))));
        float height = Plain + Rolling * broad + Foothills * MathF.Max(0, broad) * (1 - main) + rise + fine * (9 + 0.055f * rise);
        foreach ((_, Vector2 at) in Villages)
        {
            float near = Smooth(900, 260, Vector2.Distance(at, new(x, z)));
            if (near > 0) height = float.Lerp(height, Plain + 20, near);
        }
        return height;
    }

    /// <summary>What the weather goes over.</summary>
    internal static WeatherLandRequest ForWeather()
    {
        const double corner = -WeatherCells * WeatherCell / 2;
        float[] heights = new float[WeatherCells * WeatherCells];
        Parallel.For(0, WeatherCells, row =>
        {
            for (int column = 0; column < WeatherCells; column++)
            for (int reading = 0; reading < WeatherReadings * WeatherReadings; reading++)
            {
                double x = column + (reading % WeatherReadings + 0.5) / WeatherReadings, z = row + (reading / WeatherReadings + 0.5) / WeatherReadings;
                heights[row * WeatherCells + column] += Height((float)(corner + x * WeatherCell), (float)(corner + z * WeatherCell)) / (WeatherReadings * WeatherReadings);
            }
        });
        return new(corner, corner, WeatherCell, WeatherCells, WeatherCells, heights);
    }

    internal static Vector3 On(Vector2 at, float above) => new(at.X, Height(at.X, at.Y) + above, at.Y);

    internal static float Steepness(float x, float z)
    {
        const float Near = 24;
        return new Vector2(Height(x + Near, z) - Height(x - Near, z), Height(x, z + Near) - Height(x, z - Near)).Length() / (2 * Near);
    }

    internal static float Smooth(float from, float to, float value)
    {
        float t = float.Clamp((value - from) / (to - from), 0, 1);
        return t * t * (3 - 2 * t);
    }

    /// <summary>−1 to 1.</summary>
    internal static float Noise(float x, float z, int octaves)
    {
        float sum = 0, total = 0, amplitude = 1;
        for (int octave = 0; octave < octaves; octave++)
        {
            float fx = MathF.Floor(x), fz = MathF.Floor(z), u = Smooth(0, 1, x - fx), v = Smooth(0, 1, z - fz);
            int ix = (int)fx, iz = (int)fz;
            sum += amplitude * float.Lerp(float.Lerp(Unit(ix, iz, octave), Unit(ix + 1, iz, octave), u), float.Lerp(Unit(ix, iz + 1, octave), Unit(ix + 1, iz + 1, octave), u), v);
            total += amplitude;
            amplitude *= 0.5f;
            (x, z) = (x * 2.03f, z * 2.03f);
        }
        return 2 * sum / total - 1;
    }

    private static float Hill(float off) => MathF.Exp(-off * off);
    private static float Square(float of) => of * of;

    private static float Unit(int x, int z, int salt)
    {
        uint mixed = (uint)x * 0x9E3779B1u ^ (uint)z * 0x85EBCA77u ^ (uint)salt * 0xC2B2AE3Du;
        mixed = (mixed ^ mixed >> 15) * 0x2C1B3C6Du;
        mixed = (mixed ^ mixed >> 12) * 0x297A2D39u;
        return (mixed ^ mixed >> 15) / (float)uint.MaxValue;
    }
}

/// <summary>The land as it is drawn: meadow, wood, moor and rock by height and slope.</summary>
internal sealed class Ground : IHeightfieldSampler
{
    private static readonly Vector3 Meadow = new(0.13f, 0.21f, 0.055f), Field = new(0.27f, 0.25f, 0.09f), Moor = new(0.17f, 0.15f, 0.075f), Rock = new(0.21f, 0.20f, 0.19f);
    private const float MoorFrom = 650, MoorFull = 1050, RockFrom = 0.42f, RockFull = 0.75f, FieldSize = 260;

    public void Sample(HeightfieldTileRequest tile, HeightfieldTileSamples samples)
    {
        int cells = (int)tile.TileCells;
        for (int j = -1; j <= cells + 1; j++)
        for (int i = -1; i <= cells + 1; i++)
        {
            float x = (float)tile.SampleX(i), z = (float)tile.SampleZ(j), height = Land.Height(x, z);
            samples.SetHeight(i, j, height);
            if (i < 0 || j < 0 || i > cells || j > cells) continue;
            float patch = Land.Noise(x / 700, z / 700, 3), steep = Land.Steepness(x, z);
            Vector3 color = Vector3.Lerp(Meadow, Field, Land.Smooth(0.05f, 0.3f, Land.Noise(MathF.Floor(x / FieldSize), MathF.Floor(z / FieldSize), 1) - 6 * steep));
            color = Vector3.Lerp(color, Moor, Land.Smooth(MoorFrom, MoorFull, height + 180 * patch));
            color = Vector3.Lerp(color, Rock, Land.Smooth(RockFrom, RockFull, steep + 0.08f * patch)) * (0.9f + 0.2f * patch);
            samples.SetColor(i, j, new(color.X, color.Y, color.Z, 1));
        }
    }
}

/// <summary>Woods on the middle slopes and in patches on the plain.</summary>
internal sealed class Woods : IVegetationSampler
{
    private const uint Bare = 1;
    private const float TreeLine = 880, Steepest = 0.7f, Clear = 700;

    public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
    {
        int cells = (int)tile.TileCells;
        for (int j = -1; j <= cells + 1; j++)
        for (int i = -1; i <= cells + 1; i++)
        {
            float x = (float)tile.SampleX(i), z = (float)tile.SampleZ(j), height = Land.Height(x, z);
            samples.SetHeight(i, j, height);
            if (i < 0 || j < 0 || i > cells || j > cells) continue;
            float patch = Land.Noise(x / 1500 + 5, z / 1500, 3), hill = Land.Smooth(180, 420, height) * Land.Smooth(TreeLine, TreeLine - 200, height + 150 * patch);
            bool wooded = patch + 0.9f * hill > 0.32f && height < TreeLine + 150 * patch && Land.Steepness(x, z) < Steepest
                && Land.Villages.All(village => Vector2.Distance(village.At, new(x, z)) > Clear);
            if (!wooded) samples.SetGround(i, j, Bare);
        }
    }
}
