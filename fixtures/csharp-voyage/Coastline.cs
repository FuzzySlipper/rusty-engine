using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Heightfields;

namespace CsharpVoyage;

/// <summary>
/// The land and the sea bed: a cove behind two headlands, open to the south (−z). One height function
/// gives the drawn ground, the bed that calms the waves, and what a keel runs aground on.
/// </summary>
/// <param name="painted">Whether samples carry the ground's colours: a collider takes heights alone.</param>
internal sealed class Coastline(bool painted) : IHeightfieldSampler
{
    // The grid the ocean takes the bed and the shelter from.
    public const uint Samples = 161;
    public const float Spacing = 10;
    public static readonly Vector2 Corner = new(-Spacing * (Samples - 1) / 2, -Spacing * (Samples - 1) + 700);

    public const float OpenDepth = 60;
    private const float CoveRadius = 210, ChannelHalfWidth = 55, ChannelEnd = 190;
    private static readonly Vector2 Cove = new(0, 330);
    /// <summary>How broadly the cove, the channel and the open shore run into each other.</summary>
    private const float Blend = 60;
    private const float CoveDepth = 11, BeachSlope = 0.09f, BeachWidth = 45, HillHeight = 46, HillsBegin = 30, HillsFull = 260;
    private const float ShelfDepth = 14, ShelfFall = 55, DeepBegins = 60, DeepFull = 750;
    /// <summary>The headlands stand steep to the sea.</summary>
    private const float HeadlandHeight = 26, HeadlandReach = 150;

    private static readonly Vector3 DrySand = Srgb(0.80f, 0.71f, 0.54f), WetSand = Srgb(0.52f, 0.45f, 0.34f), Grass = Srgb(0.36f, 0.43f, 0.20f),
        Heath = Srgb(0.45f, 0.40f, 0.24f), Rock = Srgb(0.44f, 0.41f, 0.38f), Weed = Srgb(0.24f, 0.27f, 0.17f);

    /// <summary>The ground's height over the sea's mean level at x, z.</summary>
    public static float Height(float x, float z)
    {
        float shore = Shore(x, z);
        float rough = Noise(x / 140, z / 140) * 0.6f + Noise(x / 45, z / 45) * 0.28f + Noise(x / 13, z / 13) * 0.12f;
        if (shore <= 0)
        {
            float near = -ShelfDepth * (1 - MathF.Exp(shore / ShelfFall));
            float open = Smooth(DeepBegins, DeepFull, -z);
            float bed = float.Lerp(near, -OpenDepth, open);
            return float.Max(bed, z > 0 ? -CoveDepth : -OpenDepth) + rough * 1.2f * Smooth(0, 60, -shore);
        }
        float beach = BeachSlope * float.Min(shore, BeachWidth);
        float hills = HillHeight * Smooth(HillsBegin, HillsFull, shore) * (0.65f + 0.7f * rough);
        float headland = HeadlandHeight * Smooth(HeadlandReach, 0, MathF.Abs(z - 90)) * Smooth(4, 46, shore) * (0.8f + 0.5f * rough);
        return beach + hills + headland + rough * 0.8f * Smooth(0, 30, shore);
    }

    /// <summary>How calm the land keeps the water: the cove lies behind its headlands, the channel half does.</summary>
    public static float Shelter(float x, float z) => 0.93f * Smooth(-60, 230, z);

    /// <summary>The bed and the shelter as the ocean takes them, row after row along z.</summary>
    public static (float[] Bed, float[] Shelter) Grid()
    {
        float[] bed = new float[Samples * Samples], shelter = new float[Samples * Samples];
        for (uint row = 0; row < Samples; row++)
        for (uint column = 0; column < Samples; column++)
        {
            float x = Corner.X + column * Spacing, z = Corner.Y + row * Spacing;
            bed[row * Samples + column] = Height(x, z);
            shelter[row * Samples + column] = Shelter(x, z);
        }
        return (bed, shelter);
    }

    public void Sample(HeightfieldTileRequest tile, HeightfieldTileSamples samples)
    {
        int side = tile.Side;
        for (int j = -1; j <= side; j++)
        for (int i = -1; i <= side; i++)
        {
            (float x, float z) = At(tile, i, j);
            samples.SetHeight(i, j, Height(x, z));
        }
        if (!painted) return;
        for (int j = 0; j < side; j++)
        for (int i = 0; i < side; i++)
        {
            (float x, float z) = At(tile, i, j);
            samples.SetColor(i, j, Ground(x, z, samples.Height(i, j)));
        }
    }

    private static (float X, float Z) At(HeightfieldTileRequest tile, int i, int j) =>
        ((float)(tile.OriginX + i * tile.CellSize), (float)(tile.OriginZ + j * tile.CellSize));

    private static Color Ground(float x, float z, float height)
    {
        const float Near = 1.5f;
        float steep = new Vector2(Height(x + Near, z) - Height(x - Near, z), Height(x, z + Near) - Height(x, z - Near)).Length() / (2 * Near);
        float patch = 0.5f + 0.5f * Noise(x / 24, z / 24);
        Vector3 low = Vector3.Lerp(Weed, WetSand, Smooth(-7, -1, height));
        Vector3 sand = Vector3.Lerp(low, DrySand, Smooth(0.3f, 1.6f, height));
        Vector3 green = Vector3.Lerp(sand, Vector3.Lerp(Grass, Heath, patch), Smooth(3.2f, 6.5f, height + 1.5f * patch));
        Vector3 ground = Vector3.Lerp(green, Rock, Smooth(0.42f, 0.75f, steep));
        return new(ground.X, ground.Y, ground.Z, 1);
    }

    private static Vector3 Srgb(float r, float g, float b)
    {
        Color linear = Color.FromSrgb(r, g, b);
        return new(linear.R, linear.G, linear.B);
    }

    /// <summary>Metres inland from the water's edge, and less than nothing off it.</summary>
    private static float Shore(float x, float z)
    {
        float open = z + 26 * Noise(x / 190, 0.37f) + 14 * Noise(x / 60, 4.1f);
        float cove = Vector2.Distance(new(x * 0.86f, z), Cove) - CoveRadius;
        float channel = float.Max(MathF.Abs(x) - ChannelHalfWidth, z - ChannelEnd);
        return SmoothMin(SmoothMin(open, channel), cove) + 6 * Noise(x / 34, z / 34);
    }

    private static float SmoothMin(float a, float b)
    {
        float h = float.Clamp(0.5f + 0.5f * (b - a) / Blend, 0, 1);
        return float.Lerp(b, a, h) - Blend * h * (1 - h) * 0.5f;
    }

    private static float Smooth(float from, float to, float value)
    {
        float t = float.Clamp((value - from) / (to - from), 0, 1);
        return t * t * (3 - 2 * t);
    }

    /// <summary>Value noise from −1 to 1.</summary>
    private static float Noise(float x, float z)
    {
        float fx = MathF.Floor(x), fz = MathF.Floor(z);
        int ix = (int)fx, iz = (int)fz;
        float tx = x - fx, tz = z - fz;
        tx = tx * tx * (3 - 2 * tx);
        tz = tz * tz * (3 - 2 * tz);
        return float.Lerp(float.Lerp(Lattice(ix, iz), Lattice(ix + 1, iz), tx), float.Lerp(Lattice(ix, iz + 1), Lattice(ix + 1, iz + 1), tx), tz);
    }

    private static float Lattice(int x, int z)
    {
        uint mixed = unchecked((uint)(x * 374761393 + z * 668265263));
        mixed = unchecked((mixed ^ (mixed >> 13)) * 1274126177);
        return ((mixed ^ (mixed >> 16)) & 0xffff) / 32767.5f - 1;
    }
}
