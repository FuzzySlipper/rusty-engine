using System.Numerics;
using Rusty.Engine;

namespace CsharpRockfall;

/// <summary>The cliff as a function of place: how far a point is outside it, in metres, and what is there.</summary>
internal static class Cliff
{
    public const float Voxel = 0.2f;
    public const uint Chunk = 32;
    public static readonly VoxelAddress Low = new(-96, -32, -64), High = new(96, 96, 96);

    private const float Top = 13, Weathering = 0.55f, TurfDepth = 0.35f;

    public static VoxelResidencyTransaction Admit(SpatialSession session)
    {
        const int Volume = (int)(Chunk * Chunk * Chunk);
        List<VoxelResidencyOperation> operations = [];
        for (long z = Low.Z / Chunk; z < High.Z / Chunk; z++)
        for (long y = Low.Y / Chunk; y < High.Y / Chunk; y++)
        for (long x = Low.X / Chunk; x < High.X / Chunk; x++)
        {
            uint offset = (uint)(operations.Count * Volume);
            operations.Add(new(VoxelResidencyOperationKind.Admit, new(x, y, z), offset, Volume, offset, Volume));
        }
        uint[] slots = new uint[operations.Count * Volume];
        float[] densities = new float[slots.Length];
        Parallel.For(0, slots.Length, index =>
        {
            VoxelChunkIdentity chunk = operations[index / Volume].Chunk;
            int cell = index % Volume;
            Vector3 at = Voxel * new Vector3(
                chunk.X * Chunk + cell % Chunk + 0.5f,
                chunk.Y * Chunk + cell / Chunk % Chunk + 0.5f,
                chunk.Z * Chunk + cell / (Chunk * Chunk) + 0.5f);
            float outside = Outside(at);
            densities[index] = outside / Voxel;
            if (outside < 0) slots[index] = (uint)StoneAt(at, outside);
        });
        return new(ReadOnlyMemory<uint>.Empty, session, operations.ToArray(), slots, densities);
    }

    private static Stone StoneAt(Vector3 at, float outside)
    {
        bool level = Outside(at + Vector3.UnitY * TurfDepth) > 0 && Outside(at + new Vector3(0, TurfDepth, 2 * TurfDepth)) > 0;
        if (level && (at.Y < 2 || at.Y > Top - 2)) return Stone.Turf;
        return outside > -Weathering ? Stone.Weathered : Stone.Fresh;
    }

    /// <summary>A face that leans out over the ground at its foot, in ledges and buttresses.</summary>
    private static float Outside(Vector3 at)
    {
        float lean = 1.9f * Smooth((at.Y - 2.5f) / 5) - 0.9f * Smooth((at.Y - 10) / 3);
        float buttress = 1.5f * MathF.Sin(at.X * 0.42f + 0.8f) * Smooth(at.Y / 6) + 0.8f * MathF.Sin(at.X * 0.95f + at.Y * 0.3f);
        float ledge = 0.35f * MathF.Tanh(2.5f * MathF.Sin(at.Y * 1.7f + 1.2f * Noise(at * 0.35f)));
        Vector3 beds = at * new Vector3(0.5f, 1.3f, 0.5f);
        float rough = 1.5f * (Noise(beds) - 0.5f) + 0.45f * (Noise(beds * 2.1f + new Vector3(9)) - 0.5f);
        float face = 0.8f * (at.Z - lean - buttress - ledge) - rough;
        float top = 0.9f * (at.Y - Top - 1.2f * MathF.Sin(at.X * 0.3f)) - rough;
        float ground = 0.95f * (at.Y - 0.5f * Noise(at * 0.25f) - 0.7f * MathF.Exp(-MathF.Max(at.Z, 0) * 0.6f));
        return MathF.Min(MathF.Max(face, top), ground);
    }

    private static float Smooth(float share)
    {
        share = Math.Clamp(share, 0, 1);
        return share * share * (3 - 2 * share);
    }

    /// <summary>Value noise from 0 to 1, the same everywhere it is asked.</summary>
    public static float Noise(Vector3 at)
    {
        Vector3 cell = new(MathF.Floor(at.X), MathF.Floor(at.Y), MathF.Floor(at.Z)), within = at - cell;
        within = within * within * (new Vector3(3) - 2 * within);
        float total = 0;
        for (int corner = 0; corner < 8; corner++)
        {
            Vector3 step = new(corner & 1, corner >> 1 & 1, corner >> 2);
            Vector3 share = step * within + (Vector3.One - step) * (Vector3.One - within);
            total += share.X * share.Y * share.Z * Random(cell + step);
        }
        return total;
    }

    /// <summary>From 0 to 1, by whole coordinates.</summary>
    public static float Random(Vector3 cell)
    {
        uint mixed = (uint)(int)cell.X * 0x8da6b343u ^ (uint)(int)cell.Y * 0xd8163841u ^ (uint)(int)cell.Z * 0xcb1ab31fu;
        mixed = (mixed ^ mixed >> 13) * 0x5bd1e995u;
        mixed = (mixed ^ mixed >> 15) * 0x27d4eb2du;
        return (mixed ^ mixed >> 16) / (float)uint.MaxValue;
    }
}
