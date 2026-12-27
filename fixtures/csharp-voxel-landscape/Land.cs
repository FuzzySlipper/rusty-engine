using Rusty.Engine;

namespace CsharpVoxelLandscape;

/// <summary>What a voxel is made of: the material slots of the session.</summary>
internal enum Ground : uint { Air, Grass, Dirt, Rock, Scree }

/// <summary>
/// The land: rolling country that one winding track crosses along x, through a gorge and through a hill by
/// tunnel. A pure function of place, so any worker makes any chunk of it.
/// </summary>
internal static class Land
{
    public const int ChunkSize = 16;
    
    // The gorge and the tunnelled hill: where along the track, how far it reaches, how high it stands.
    public const double GorgeAt = 820, HillAt = 1560;
    private const double GorgeReach = 190, GorgeRise = 62, HillReach = 120, HillRise = 58, TunnelReach = 95, TunnelTaper = 14;
    private const double HillsReach = 190, HillsRise = 34, KnollsReach = 62, KnollsRise = 9;
    // The track's bed, then slopes up to the land: gentle ones, steep in the gorge.
    private const double TrackWide = 2.1, BedWide = 8, SlopeWide = 46, GorgeSlopeWide = 9;
    private const double TunnelRadius = 5.2, TunnelLift = 3.1;
    private const double LedgeDepth = 1.5, LedgesPerMetre = 0.75;
    private const double GrassDepth = 1.6, SteepGround = 0.95, ScreeGround = 0.62;
    private const float LeastDensity = 0.001f;

    /// <summary>The track's z at an x.</summary>
    public static double TrackZ(double x) => 40 * Math.Sin(x / 170) + 20 * Math.Sin(x / 71 + 1);

    /// <summary>The track's height at an x.</summary>
    public static double TrackY(double x) => 38 + 9 * Math.Sin(x / 240) + 3.5 * Math.Sin(x / 97 + 2);

    /// <summary>The height of the ground, or of the tunnel's floor inside the hill.</summary>
    public static double Floor(double x, double z) =>
        InTunnel(x) > 0.5 && FromTrack(x, z) < TunnelRadius ? TrackY(x) : Height(x, z);

    /// <summary>The height of the land's surface over a column.</summary>
    public static double Height(double x, double z)
    {
        double gorge = Rise(x, GorgeAt, GorgeReach), hill = Rise(x, HillAt, HillReach);
        double land = 28 + HillsRise * Noise.Layers(x / HillsReach, z / HillsReach, 3) + KnollsRise * Noise.Layers(x / KnollsReach + 40, z / KnollsReach, 2)
            + GorgeRise * gorge * (0.75 + 0.5 * Noise.At(x / 48, z / 48 + 9)) + HillRise * hill * Math.Exp(-Square(z - TrackZ(HillAt)) / Square(1.6 * HillReach));
        double slope = double.Lerp(SlopeWide, GorgeSlopeWide, Math.Min(gorge * 1.6, 1));
        double away = Smooth((FromTrack(x, z) - BedWide - 5 * Noise.At(x / 23, z / 23)) / slope);
        double cut = double.Lerp(TrackY(x) + 0.5 * Noise.At(x / 7, z / 7), land, away);
        return double.Lerp(cut, land, InTunnel(x));
    }

    /// <summary>The lowest and highest chunk of a column the surface or the tunnel crosses.</summary>
    public static VoxelColumnExtent Extent(long chunkX, long chunkZ)
    {
        double low = double.MaxValue, high = double.MinValue;
        for (int z = 0; z <= ChunkSize; z += 4)
        for (int x = 0; x <= ChunkSize; x += 4)
        {
            double worldX = chunkX * ChunkSize + x, worldZ = chunkZ * ChunkSize + z, height = Height(worldX, worldZ);
            low = Math.Min(low, height);
            high = Math.Max(high, height);
            if (InTunnel(worldX) > 0 && FromTrack(worldX, worldZ) < 2 * TunnelRadius) low = Math.Min(low, TrackY(worldX));
        }
        return new((long)Math.Floor((low - 4) / ChunkSize), (long)Math.Floor((high + 4) / ChunkSize));
    }

    /// <summary>One chunk's materials and densities, x fastest, then y, then z: the Engine's order.</summary>
    public static void Fill(long chunkX, long chunkY, long chunkZ, Span<uint> materials, Span<float> densities)
    {
        const int Around = ChunkSize + 2;
        Span<double> heights = stackalloc double[Around * Around];
        double left = chunkX * ChunkSize - 0.5, front = chunkZ * ChunkSize - 0.5, bottom = chunkY * ChunkSize + 0.5;
        for (int z = 0; z < Around; z++)
        for (int x = 0; x < Around; x++) heights[z * Around + x] = Height(left + x, front + z);

        for (int z = 0; z < ChunkSize; z++)
        for (int x = 0; x < ChunkSize; x++)
        {
            int middle = (z + 1) * Around + x + 1;
            double height = heights[middle], worldX = left + x + 1, worldZ = front + z + 1;
            double steep = Math.Sqrt(Square(heights[middle + 1] - heights[middle - 1]) + Square(heights[middle + Around] - heights[middle - Around])) / 2;
            double track = FromTrack(worldX, worldZ), tunnel = InTunnel(worldX), floor = TrackY(worldX), gorge = Rise(worldX, GorgeAt, GorgeReach);
            for (int y = 0; y < ChunkSize; y++)
            {
                double worldY = bottom + y, above = (worldY - height) / Math.Sqrt(1 + steep * steep);
                // Ledges in the gorge's walls, which lean out over the ones below.
                if (steep > 0.6) above += LedgeDepth * gorge * Math.Min(steep - 0.6, 1) * Math.Sin(worldY * LedgesPerMetre + 2 * Noise.At(worldX / 31, worldZ / 31));
                double open = above;
                if (tunnel > 0 && track < 3 * TunnelRadius)
                {
                    double round = Math.Sqrt(track * track + Square(worldY - floor - TunnelLift)) - TunnelRadius - Noise.At(worldX / 5, worldY / 5 + worldZ / 6);
                    open = Math.Max(above, -Math.Max(round, floor - worldY));
                }
                int cell = (z * ChunkSize + y) * ChunkSize + x;
                bool solid = open < 0;
                bool onTrack = track < TrackWide + 0.7 * Noise.At(worldX / 3, worldZ / 3) && Math.Abs(worldY - floor) < 3;
                materials[cell] = (uint)(!solid ? Ground.Air
                    : onTrack ? Ground.Dirt
                    : above < -GrassDepth || steep > SteepGround ? Ground.Rock
                    : steep > ScreeGround ? Ground.Scree : Ground.Grass);
                densities[cell] = solid ? Math.Min((float)open, -LeastDensity) : Math.Max((float)open, LeastDensity);
            }
        }
    }

    /// <summary>Whether a tree could stand here: on grass, off the track.</summary>
    public static bool Fertile(double x, double z)
    {
        double steep = Math.Sqrt(Square(Height(x + 1, z) - Height(x - 1, z)) + Square(Height(x, z + 1) - Height(x, z - 1))) / 2;
        return steep < ScreeGround && FromTrack(x, z) > 2 * TrackWide;
    }

    private static double FromTrack(double x, double z) => Math.Abs(z - TrackZ(x)) / Math.Sqrt(1 + Square(TrackZ(x + 0.5) - TrackZ(x - 0.5)));

    /// <summary>One inside the hill, nothing outside it.</summary>
    private static double InTunnel(double x) => Smooth((TunnelReach - Math.Abs(x - HillAt)) / TunnelTaper);

    private static double Rise(double x, double at, double reach) => Smooth(1.4 - 1.4 * Math.Abs(x - at) / reach);

    private static double Smooth(double share)
    {
        share = Math.Clamp(share, 0, 1);
        return share * share * (3 - 2 * share);
    }

    private static double Square(double value) => value * value;
}

/// <summary>The land as the Engine's streamer asks for it, on its workers.</summary>
internal sealed class LandSampler : IVoxelChunkSampler
{
    public VoxelColumnExtent Extent(long x, long z) => Land.Extent(x, z);

    public void Fill(VoxelChunkSamples chunk) => Land.Fill(chunk.Chunk.X, chunk.Chunk.Y, chunk.Chunk.Z, chunk.Materials, chunk.UseDensities());
}

/// <summary>Smooth noise from -1 to 1 on a unit grid, the same everywhere and always.</summary>
internal static class Noise
{
    public static double At(double x, double z)
    {
        double cellX = Math.Floor(x), cellZ = Math.Floor(z), shareX = Ease(x - cellX), shareZ = Ease(z - cellZ);
        long atX = (long)cellX, atZ = (long)cellZ;
        return double.Lerp(double.Lerp(Corner(atX, atZ), Corner(atX + 1, atZ), shareX), double.Lerp(Corner(atX, atZ + 1), Corner(atX + 1, atZ + 1), shareX), shareZ);
    }

    public static double Layers(double x, double z, int layers)
    {
        double sum = 0, weight = 1, most = 0;
        for (int layer = 0; layer < layers; layer++)
        {
            sum += weight * At(x, z);
            most += weight;
            (x, z, weight) = (x * 2 + 17, z * 2 - 5, weight / 2);
        }
        return sum / most;
    }

    /// <summary>A share from 0 to 1 drawn for a whole-numbered place.</summary>
    public static double Share(long x, long z)
    {
        ulong mixed = unchecked((ulong)x * 0x9E3779B97F4A7C15UL ^ (ulong)z * 0xC2B2AE3D27D4EB4FUL);
        mixed = unchecked((mixed ^ mixed >> 31) * 0xD6E8FEB86659FD93UL);
        return (mixed ^ mixed >> 32) / (double)ulong.MaxValue;
    }

    private static double Corner(long x, long z) => Share(x, z) * 2 - 1;

    private static double Ease(double share) => share * share * (3 - 2 * share);
}
