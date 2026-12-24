using System.Numerics;
using System.Runtime.CompilerServices;

namespace CsharpCubeLook;

/// <summary>
/// A scene as cubes, in chunks that exist only where something was put. Coordinates are cubes, y up; a
/// value is the material a cube is made of, 0 for air.
/// </summary>
internal sealed class Cubes
{
    public const int Edge = 32, Volume = Edge * Edge * Edge;
    private const int Shift = 5, Mask = Edge - 1;

    private readonly Dictionary<(int X, int Y, int Z), ushort[]> chunks = [];
    private (int X, int Y, int Z) lastAt = (int.MinValue, 0, 0);
    private ushort[]? last;

    public IReadOnlyDictionary<(int X, int Y, int Z), ushort[]> Chunks => chunks;

    public ushort this[int x, int y, int z]
    {
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        get => Chunk(x >> Shift, y >> Shift, z >> Shift, false) is { } chunk ? chunk[Index(x, y, z)] : (ushort)0;
        set
        {
            if (Chunk(x >> Shift, y >> Shift, z >> Shift, value != 0) is { } chunk) chunk[Index(x, y, z)] = value;
        }
    }

    public bool Solid(int x, int y, int z) => this[x, y, z] != 0;

    /// <summary>Fills a box: from the first corner, up to but not including the second.</summary>
    public void Box(int x0, int y0, int z0, int x1, int y1, int z1, ushort slot)
    {
        for (int z = z0; z < z1; z++)
        for (int y = y0; y < y1; y++)
        for (int x = x0; x < x1; x++)
            this[x, y, z] = slot;
    }

    /// <summary>Fills one upright line of cubes, from <paramref name="low"/> up to but not including <paramref name="high"/>.</summary>
    public void Column(int x, int z, int low, int high, ushort slot)
    {
        while (low < high)
        {
            int until = Math.Min(high, (low >> Shift) + 1 << Shift);
            if (Chunk(x >> Shift, low >> Shift, z >> Shift, slot != 0) is { } chunk)
            {
                int index = Index(x, low, z);
                for (int y = low; y < until; y++, index += Edge) chunk[index] = slot;
            }
            low = until;
        }
    }

    public void Column(int x, int z, int low, int high, Stuff stuff) => Column(x, z, low, high, (ushort)stuff);

    /// <summary>How many sides of cubes stand open, by what they are made of: what there is to draw before like faces merge.</summary>
    public IReadOnlyList<(ushort Slot, long Sides)> OpenSides()
    {
        long[] sides = new long[ushort.MaxValue + 1];
        Surface((_, _, _, slot, open) =>
        {
            Interlocked.Add(ref sides[slot], BitOperations.PopCount((uint)open));
            return slot;
        });
        return [.. sides.Select((count, slot) => ((ushort)slot, count)).Where(entry => entry.count > 0).OrderByDescending(entry => entry.count)];
    }

    /// <summary>Gives every cube with an open side another material, by its place, the one it has and the sides that are open.</summary>
    public void Surface(Func<int, int, int, ushort, Open, ushort> paint) => Parallel.ForEach(chunks, entry =>
    {
        ((int cx, int cy, int cz), ushort[] chunk) = entry;
        ushort[]?[] beside = [At(cx - 1, cy, cz), At(cx + 1, cy, cz), At(cx, cy - 1, cz), At(cx, cy + 1, cz), At(cx, cy, cz - 1), At(cx, cy, cz + 1)];
        for (int index = 0; index < Volume; index++)
        {
            ushort slot = chunk[index];
            if (slot == 0) continue;
            int x = index & Mask, y = index >> Shift & Mask, z = index >> (2 * Shift);
            Open open = 0;
            if ((x > 0 ? chunk[index - 1] : beside[0]?[index + Mask] ?? 0) == 0) open |= Open.Left;
            if ((x < Mask ? chunk[index + 1] : beside[1]?[index - Mask] ?? 0) == 0) open |= Open.Right;
            if ((y > 0 ? chunk[index - Edge] : beside[2]?[index + Mask * Edge] ?? 0) == 0) open |= Open.Down;
            if ((y < Mask ? chunk[index + Edge] : beside[3]?[index - Mask * Edge] ?? 0) == 0) open |= Open.Up;
            if ((z > 0 ? chunk[index - Edge * Edge] : beside[4]?[index + Mask * Edge * Edge] ?? 0) == 0) open |= Open.Back;
            if ((z < Mask ? chunk[index + Edge * Edge] : beside[5]?[index - Mask * Edge * Edge] ?? 0) == 0) open |= Open.Front;
            if (open != 0) chunk[index] = paint((cx << Shift) + x, (cy << Shift) + y, (cz << Shift) + z, slot, open);
        }
    });

    /// <summary>
    /// Wears the edges that stand out, here and there: a cube open on two sides that meet takes its material's worn kind.
    /// </summary>
    /// <param name="share">How much of the edges, about.</param>
    public void Wear(float share)
    {
        ushort[] worn = Palette.Wear;
        Surface((x, y, z, slot, open) =>
        {
            if (worn[slot] == slot) return slot;
            int ways = ((open & (Open.Left | Open.Right)) != 0 ? 1 : 0) + ((open & (Open.Down | Open.Up)) != 0 ? 1 : 0) + ((open & (Open.Back | Open.Front)) != 0 ? 1 : 0);
            if (ways < 2) return slot;
            float eaten = Chance.Noise(x * 0.13f, y * 0.13f, z * 0.13f, 91) + share - 0.5f;
            return Chance.Of(x, y, z, 93) < (eaten - 0.45f) * 2.2f ? worn[slot] : slot;
        });
    }

    private ushort[]? At(int cx, int cy, int cz) => chunks.GetValueOrDefault((cx, cy, cz));

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    private static int Index(int x, int y, int z) => (x & Mask) | (y & Mask) << Shift | (z & Mask) << (2 * Shift);

    private ushort[]? Chunk(int cx, int cy, int cz, bool make)
    {
        if (last is not null && lastAt == (cx, cy, cz)) return last;
        if (!chunks.TryGetValue((cx, cy, cz), out ushort[]? chunk))
        {
            if (!make) return null;
            chunks[(cx, cy, cz)] = chunk = new ushort[Volume];
        }
        (lastAt, last) = ((cx, cy, cz), chunk);
        return chunk;
    }
}

/// <summary>A set of cubes, a bit each.</summary>
internal sealed class CubeSet
{
    private const int Shift = 5, Mask = Cubes.Edge - 1;

    private readonly Dictionary<(int X, int Y, int Z), uint[]> chunks = [];
    private (int X, int Y, int Z) lastAt = (int.MinValue, 0, 0);
    private uint[] last = [];

    /// <summary>Puts a cube in; false when it was in already.</summary>
    public bool Add(int x, int y, int z)
    {
        ref uint row = ref Chunk(x, y, z)[(y & Mask) | (z & Mask) << Shift];
        uint bit = 1u << (x & Mask);
        if ((row & bit) != 0) return false;
        row |= bit;
        return true;
    }

    public bool Contains(int x, int y, int z) => (Chunk(x, y, z)[(y & Mask) | (z & Mask) << Shift] >> (x & Mask) & 1) != 0;

    private uint[] Chunk(int x, int y, int z)
    {
        (int, int, int) at = (x >> Shift, y >> Shift, z >> Shift);
        if (at == lastAt) return last;
        if (!chunks.TryGetValue(at, out uint[]? chunk)) chunks[at] = chunk = new uint[Cubes.Edge * Cubes.Edge];
        (lastAt, last) = (at, chunk);
        return chunk;
    }
}

/// <summary>The sides of a cube that nothing stands against.</summary>
[Flags]
internal enum Open
{
    Left = 1,
    Right = 2,
    Down = 4,
    Up = 8,
    Back = 16,
    Front = 32,
    Beside = Left | Right | Back | Front,
}

/// <summary>Chance that is the same on every run: by place, not by turn.</summary>
internal static class Chance
{
    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    public static uint Mix(int x, int y, int z, uint seed)
    {
        uint h = unchecked((uint)x * 0x9E3779B1u ^ (uint)y * 0x85EBCA77u ^ (uint)z * 0xC2B2AE3Du ^ seed * 0x27D4EB2Fu);
        h = unchecked((h ^ h >> 15) * 0x2C1B3C6Du);
        h = unchecked((h ^ h >> 12) * 0x297A2D39u);
        return h ^ h >> 15;
    }

    /// <summary>From 0 up to 1.</summary>
    public static float Of(int x, int y, int z, uint seed) => (Mix(x, y, z, seed) >> 8) / 16777216f;

    /// <summary>From <paramref name="low"/> to <paramref name="high"/>, both of them possible.</summary>
    public static int Between(int low, int high, int x, int y, int z, uint seed) =>
        low + (int)(Mix(x, y, z, seed) % (uint)(high - low + 1));

    /// <summary>Smooth noise from 0 to 1 that changes over a distance of 1.</summary>
    public static float Noise(float x, float y, float z, uint seed)
    {
        int ix = (int)MathF.Floor(x), iy = (int)MathF.Floor(y), iz = (int)MathF.Floor(z);
        float fx = Ease(x - ix), fy = Ease(y - iy), fz = Ease(z - iz);
        float Edge(int dy, int dz) => float.Lerp(Of(ix, iy + dy, iz + dz, seed), Of(ix + 1, iy + dy, iz + dz, seed), fx);
        return float.Lerp(float.Lerp(Edge(0, 0), Edge(1, 0), fy), float.Lerp(Edge(0, 1), Edge(1, 1), fy), fz);
    }

    /// <summary>Noise with <paramref name="octaves"/> of finer noise in it, from 0 to 1.</summary>
    public static float Rough(float x, float y, float z, uint seed, int octaves = 4)
    {
        float sum = 0, weight = 1, all = 0;
        for (int octave = 0; octave < octaves; octave++)
        {
            sum += weight * Noise(x, y, z, seed + (uint)octave);
            all += weight;
            (x, y, z, weight) = (x * 2.03f, y * 2.03f, z * 2.03f, weight * 0.5f);
        }
        return sum / all;
    }

    /// <summary>
    /// The block a place belongs to when the plane is laid with rows of blocks, some of them twice as long: its
    /// middle, and a number of its own.
    /// </summary>
    public static (int X, int Z, int Id) Block(int x, int z, int size, uint seed)
    {
        int row = (int)MathF.Floor(z / (float)size), slide = Between(0, size - 1, row, 0, 0, seed);
        int column = (int)MathF.Floor((x + slide) / (float)size);
        if (Of(column, row, 1, seed) < 0.35f) column--;
        return (column * size - slide + size / 2, row * size + size / 2, column * 7919 + row);
    }

    private static float Ease(float t) => t * t * (3 - 2 * t);
}
