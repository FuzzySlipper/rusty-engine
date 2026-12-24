// The forest's species are named by the land they grow on.
global using Land = CsharpFire.Land;
using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Heightfields;
using Rusty.Engine.VegetationTiles;

namespace CsharpFire;

/// <summary>What grows on a spot of the field.</summary>
internal enum Grows : uint { Nothing = 0, Dry = 1, Green = 2, Ash = 3 }

/// <summary>A tree of the field: its species in the forest's numbers, its foot, how it stands and the ball of its crown.</summary>
internal readonly record struct Tree(uint Species, float X, float Z, float Yaw, float Scale, float Trunk, float Crown);

/// <summary>
/// The field: dry grass on a gentle slope with the wind across it, a sandy path from one side to the other, a brook with
/// green banks, and trees. It is a function of the place, but for what is burnt.
/// </summary>
internal sealed class Land
{
    internal const uint Oak = 1, Pine = 2, Birch = 3, Shrub = 4;
    /// <summary>Metres of a cell of the fire's, and of the ground that shows what it did.</summary>
    public const float Cell = 0.5f;
    public const int Tile = 16;
    private const int Half = 256;
    private const float PathHalf = 2.7f, BrookHalf = 5, BrookDeep = 0.9f, BrookFull = 0.45f, Water = 2.4f;

    private readonly bool[] burnt = new bool[4 * Half * Half];

    public static readonly Tree[] Trees = [.. Grove()];

    public static float PathAt(float z) => 20 + 6 * MathF.Sin(z / 19) + 2 * MathF.Sin(z / 7);
    private static float BrookAt(float x) => 27 + 5 * MathF.Sin(x / 23);

    public static float Height(float x, float z)
    {
        float brook = Math.Clamp(1 - MathF.Abs(z - BrookAt(x)) / BrookHalf, 0, 1);
        return Banks(x, z) - BrookDeep * brook * brook * (3 - 2 * brook);
    }

    /// <summary>The level of the brook's water, and NaN away from it.</summary>
    public static float Brook(float x, float z)
    {
        float middle = BrookAt(x);
        return MathF.Abs(z - middle) < BrookHalf ? Banks(x, middle) - BrookDeep + BrookFull : float.NaN;
    }

    private static float Banks(float x, float z)
    {
        float far = Math.Clamp((new Vector2(x - 15, z).Length() - 90) / 700, 0, 1);
        return 1.6f * Noise(x / 38, z / 38) + 0.25f * Noise(x / 7, z / 7) - Math.Clamp(z, -120, 120) * 0.045f + 75 * far * far * (3 - 2 * far) * (0.75f + Noise(x / 210, z / 210));
    }

    public static Vector3 On(float x, float z, float above = 0) => new(x, Height(x, z) + above, z);

    public Grows At(float x, float z)
    {
        if (MathF.Abs(x - PathAt(z)) < PathHalf + 0.3f * Noise(x / 2, z / 2)) return Grows.Nothing;
        float brook = MathF.Abs(z - BrookAt(x));
        if (brook < Water) return Grows.Nothing;
        if (brook < BrookHalf + 0.5f + 1.5f * Noise(x / 5, z / 5)) return Grows.Green;
        return Index(x, z) is { } at && Volatile.Read(ref burnt[at]) ? Grows.Ash : Grows.Dry;
    }

    public void Burn(float x, float z)
    {
        if (Index(x, z) is { } at) Volatile.Write(ref burnt[at], true);
    }

    private static int? Index(float x, float z)
    {
        int i = (int)MathF.Floor(x / Cell) + Half, j = (int)MathF.Floor(z / Cell) + Half;
        return i is >= 0 and < 2 * Half && j is >= 0 and < 2 * Half ? j * 2 * Half + i : null;
    }

    private static IEnumerable<Tree> Grove()
    {
        (uint Species, float X, float Z, float Scale)[] stand =
        [
            (Oak, 6, -9, 0.8f), (Shrub, 1, 3, 1), (Shrub, -9, -14, 0.9f), (Birch, -4, 14, 0.7f), (Shrub, 11, 8, 1.1f),
            (Pine, 34, -16, 0.7f), (Pine, 40, -10, 0.8f), (Pine, 45, -19, 0.75f), (Oak, 47, 2, 0.8f), (Birch, 36, 8, 0.75f), (Shrub, 31, -4, 1), (Shrub, 41, -3, 1.2f),
            (Birch, 10, 36, 0.8f), (Oak, -14, 41, 0.8f), (Oak, 60, -30, 0.9f), (Pine, 66, -8, 0.9f), (Birch, 58, 14, 0.8f), (Pine, -40, -40, 0.9f), (Oak, -30, -36, 0.8f),
        ];
        foreach ((uint species, float x, float z, float scale) in stand)
        {
            (float trunk, float crown) = species switch { Oak => (5.2f, 3.4f), Pine => (6, 2.2f), Birch => (6, 2.1f), _ => (0.8f, 0.9f) };
            yield return new(species, x, z, x * 1.7f + z, scale, trunk * scale, crown * scale);
        }
    }

    /// <summary>Smooth value noise, -1 to 1.</summary>
    public static float Noise(float x, float z)
    {
        float sum = 0, weight = 0.6f;
        for (int octave = 0; octave < 3; octave++)
        {
            int ix = (int)MathF.Floor(x), iz = (int)MathF.Floor(z);
            float u = x - ix, v = z - iz;
            (u, v) = (u * u * (3 - 2 * u), v * v * (3 - 2 * v));
            sum += weight * float.Lerp(float.Lerp(Unit(ix, iz), Unit(ix + 1, iz), u), float.Lerp(Unit(ix, iz + 1), Unit(ix + 1, iz + 1), u), v);
            (x, z, weight) = (x * 2.1f + 17, z * 2.1f - 9, weight * 0.45f);
        }
        return sum / 0.99f;
    }

    /// <summary>A draw for a cell, -1 to 1.</summary>
    public static float Unit(int x, int z)
    {
        uint hash = unchecked((uint)x * 0x9E3779B1 ^ (uint)z * 0x85EBCA77);
        hash = unchecked((hash ^ (hash >> 15)) * 0x2C1B3C6D);
        hash = unchecked((hash ^ (hash >> 12)) * 0x297A2D39);
        return (hash ^ (hash >> 15)) / 2147483648f - 1;
    }
}

/// <summary>The land as the heightfield draws it: straw, green banks, sand, and black where it burnt.</summary>
internal sealed class DrawnLand(Land land) : IHeightfieldSampler
{
    private static readonly Vector3 Straw = new(0.36f, 0.27f, 0.12f), Pale = new(0.5f, 0.4f, 0.2f), Green = new(0.1f, 0.16f, 0.04f), Sand = new(0.44f, 0.36f, 0.25f), Ash = new(0.018f, 0.017f, 0.016f), Grey = new(0.09f, 0.085f, 0.08f);

    public void Sample(HeightfieldTileRequest tile, HeightfieldTileSamples samples)
    {
        for (int j = -1; j <= (int)tile.TileCells + 1; j++)
            for (int i = -1; i <= (int)tile.TileCells + 1; i++)
            {
                (float x, float z) = ((float)tile.SampleX(i), (float)tile.SampleZ(j));
                samples.SetHeight(i, j, Land.Height(x, z));
                if (Land.Brook(x, z) is var level && !float.IsNaN(level)) samples.SetWaterHeight(i, j, level);
            }
        for (int j = 0; j <= tile.TileCells; j++)
            for (int i = 0; i <= tile.TileCells; i++)
            {
                (float x, float z) = ((float)tile.SampleX(i), (float)tile.SampleZ(j));
                float tone = 0.5f + 0.5f * Land.Noise(x / 6, z / 6);
                Vector3 colour = land.At(x, z) switch
                {
                    Grows.Nothing => Sand * (0.8f + 0.3f * tone),
                    Grows.Green => Green * (0.8f + 0.5f * tone),
                    Grows.Ash => Vector3.Lerp(Ash, Grey, tone * tone),
                    _ => Vector3.Lerp(Straw, Pale, tone),
                };
                samples.SetColor(i, j, new(colour.X, colour.Y, colour.Z, 1));
            }
    }
}

/// <summary>What grows on a tile.</summary>
internal sealed class Growth(Land land) : IVegetationSampler
{
    public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
    {
        for (int j = -1; j <= (int)tile.TileCells + 1; j++)
            for (int i = -1; i <= (int)tile.TileCells + 1; i++)
                samples.SetHeight(i, j, Land.Height((float)tile.SampleX(i), (float)tile.SampleZ(j)));
        for (int j = 0; j <= tile.TileCells; j++)
            for (int i = 0; i <= tile.TileCells; i++)
                samples.SetGround(i, j, (uint)land.At((float)tile.SampleX(i), (float)tile.SampleZ(j)));
    }
}

/// <summary>The trees with their feet in a tile.</summary>
internal sealed class Wood : IVegetationSampler
{
    public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
    {
        double side = tile.TileCells * tile.CellSize;
        foreach (Tree tree in Land.Trees)
            if (tree.X >= tile.OriginX && tree.X < tile.OriginX + side && tree.Z >= tile.OriginZ && tree.Z < tile.OriginZ + side)
                samples.Records.Add(new VegetationRecord(Field.FirstTree + tree.Species, new((float)(tree.X - tile.OriginX), Land.Height(tree.X, tree.Z) - 0.1f, (float)(tree.Z - tile.OriginZ)), tree.Yaw, tree.Scale));
    }
}
