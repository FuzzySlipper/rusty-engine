using Rusty.Engine;

namespace CsharpVoxelLandscape;

/// <summary>
/// Keeps the land resident round the rider: workers make a column's chunks, each update hands the Engine a
/// bounded number of them in one deferred transaction, nearest first, and lets go of what lies behind.
/// The shape is Rusty Wandering's (TerrainResidencyStreamer, 269733f0): its radii, its chunk size and its
/// 8 operations an update, here 24 for a ride instead of a walk.
/// </summary>
internal sealed class Stream(IEngineContext engine, PreparationJobs jobs, SpatialSession session) : IDisposable
{
    /// <summary>How many chunks out the land reaches, and how many farther it is let go.</summary>
    public const int Radius = 13;
    private const int Slack = 1, OperationsPerUpdate = 24, JobsAtOnce = 6, ColumnsPerJob = 4;

    private readonly record struct Column(int X, int Z);

    private sealed record Prepared(Column At, int Low, int High, uint[] Materials, float[] Densities);

    private readonly Dictionary<Column, (int Low, int High)> resident = [];
    private readonly HashSet<Column> asked = [];
    private readonly List<PreparationJob<Prepared[]>> running = [];
    private readonly List<Prepared> ready = [];
    private readonly List<Column> order = Order();
    private Column centre;

    public int Resident => resident.Values.Sum(column => column.High - column.Low + 1);

    /// <summary>The columns that came and went since <see cref="Told"/>.</summary>
    public List<(int X, int Z)> Came { get; } = [];

    public List<(int X, int Z)> Went { get; } = [];

    public void Told()
    {
        Came.Clear();
        Went.Clear();
    }

    public long Admitted { get; private set; }

    public long Evicted { get; private set; }

    /// <summary>Whether everything within the radius has been handed to the Engine.</summary>
    public bool Settled => order.All(offset => resident.ContainsKey(new(centre.X + offset.X, centre.Z + offset.Z)));

    /// <summary>Everything within the radius at once, drawn and collided with when this returns.</summary>
    public void Fill(double x, double z)
    {
        centre = At(x, z);
        Column[] missing = [.. order.Select(offset => new Column(centre.X + offset.X, centre.Z + offset.Z)).Where(column => !resident.ContainsKey(column))];
        Prepared[] all = new Prepared[missing.Length];
        Parallel.For(0, all.Length, index => all[index] = Prepare(missing[index]));
        Drop();
        Apply([.. all], [.. resident.Keys.Where(column => !Within(column, Radius + Slack))], deferred: false);
    }

    /// <summary>One update's share of the stream.</summary>
    public void Follow(double x, double z)
    {
        centre = At(x, z);
        for (int job = running.Count - 1; job >= 0; job--)
        {
            if (!running[job].TryTake(out Prepared[]? columns)) continue;
            ready.AddRange(columns);
            running[job].Dispose();
            running.RemoveAt(job);
        }
        Ask();

        ready.RemoveAll(column => !Within(column.At, Radius) && asked.Remove(column.At));
        ready.Sort((one, other) => Distance(one.At).CompareTo(Distance(other.At)));
        int budget = OperationsPerUpdate, take = 0;
        while (take < ready.Count && budget > 0) budget -= ready[take].High - ready[take++].Low + 1;
        List<Column> behind = [];
        foreach ((Column column, (int low, int high)) in resident)
        {
            if (budget <= 0) break;
            if (Within(column, Radius + Slack)) continue;
            behind.Add(column);
            budget -= high - low + 1;
        }
        if (take == 0 && behind.Count == 0) return;
        Apply(ready.GetRange(0, take), behind, deferred: true);
        ready.RemoveRange(0, take);
    }

    public void Dispose() => Drop();

    private void Ask()
    {
        List<Column> batch = [];
        foreach (Column offset in order)
        {
            if (running.Count >= JobsAtOnce) return;
            Column column = new(centre.X + offset.X, centre.Z + offset.Z);
            if (resident.ContainsKey(column) || !asked.Add(column)) continue;
            batch.Add(column);
            if (batch.Count == ColumnsPerJob) Send();
        }
        if (batch.Count > 0) Send();

        void Send()
        {
            Column[] columns = [.. batch];
            running.Add(jobs.Run(_ => Array.ConvertAll(columns, Prepare)));
            batch.Clear();
        }
    }

    private void Drop()
    {
        foreach (PreparationJob<Prepared[]> job in running) job.Dispose();
        running.Clear();
        ready.Clear();
        asked.Clear();
    }

    private void Apply(List<Prepared> arriving, List<Column> behind, bool deferred)
    {
        List<VoxelResidencyOperation> operations = [];
        uint[] materials = new uint[arriving.Sum(column => column.Materials.Length)];
        float[] densities = new float[materials.Length];
        int next = 0;
        foreach (Prepared column in arriving)
        {
            column.Materials.CopyTo(materials, next);
            column.Densities.CopyTo(densities, next);
            for (int y = column.Low; y <= column.High; y++, next += Land.ChunkVolume)
                operations.Add(new(VoxelResidencyOperationKind.Admit, new(column.At.X, y, column.At.Z), (uint)next, Land.ChunkVolume, (uint)next, Land.ChunkVolume));
            resident[column.At] = (column.Low, column.High);
            asked.Remove(column.At);
            Came.Add((column.At.X, column.At.Z));
            Admitted += column.High - column.Low + 1;
        }
        foreach (Column column in behind)
        {
            resident.Remove(column, out (int Low, int High) reach);
            for (int y = reach.Low; y <= reach.High; y++) operations.Add(new(VoxelResidencyOperationKind.Evict, new(column.X, y, column.Z), 0, 0));
            Went.Add((column.X, column.Z));
            Evicted += reach.High - reach.Low + 1;
        }
        engine.Voxel.ApplyResidency(new(ReadOnlyMemory<uint>.Empty, session, operations.ToArray(), materials, densities, deferred));
    }

    private static Prepared Prepare(Column column)
    {
        (int low, int high) = Land.Reach(column.X, column.Z);
        uint[] materials = new uint[(high - low + 1) * Land.ChunkVolume];
        float[] densities = new float[materials.Length];
        for (int y = low; y <= high; y++)
        {
            int from = (y - low) * Land.ChunkVolume;
            Land.Fill(column.X, y, column.Z, materials.AsSpan(from, Land.ChunkVolume), densities.AsSpan(from, Land.ChunkVolume));
        }
        return new(column, low, high, materials, densities);
    }

    private static Column At(double x, double z) => new((int)Math.Floor(x / Land.ChunkSize), (int)Math.Floor(z / Land.ChunkSize));

    private int Distance(Column column) => Square(column.X - centre.X) + Square(column.Z - centre.Z);

    private bool Within(Column column, int radius) => Distance(column) <= Square(radius);

    private static List<Column> Order()
    {
        List<Column> all = [];
        for (int z = -Radius; z <= Radius; z++)
        for (int x = -Radius; x <= Radius; x++)
            if (Square(x) + Square(z) <= Square(Radius)) all.Add(new(x, z));
        return [.. all.OrderBy(column => Square(column.X) + Square(column.Z))];
    }

    private static int Square(int value) => value * value;
}
