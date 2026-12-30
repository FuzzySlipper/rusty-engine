using System.Collections.Concurrent;
using System.Numerics;
using System.Runtime.CompilerServices;
using Rusty.Engine;
using Rusty.Engine.Testing;

internal static class Check
{
    public static void That(bool holds, string what)
    {
        if (!holds) throw new InvalidOperationException($"Not so: {what}.");
    }
}

/// <summary>Hills of half-metre voxels without an end, with the edits that were stored for them.</summary>
internal sealed class Land : IVoxelChunkSampler
{
    public const double Voxel = 0.5;
    public const uint Edge = 16, Rock = 1, Brick = 2;
    public const double ChunkMetres = Voxel * Edge;

    public readonly ConcurrentDictionary<VoxelAddress, uint> Edits = new();
    /// <summary>How often each chunk was made.</summary>
    public readonly ConcurrentDictionary<VoxelChunkIdentity, int> Made = new();
    /// <summary>What chunks were made in, for as long as anybody keeps it, and how many of them there have been.</summary>
    public readonly ConditionalWeakTable<VoxelChunkSamples, object> Kept = [];
    public int Taken;
    /// <summary>Shut, workers wait in it with the land as it was when they came.</summary>
    public readonly ManualResetEventSlim Open = new(true);
    public volatile int SlowMilliseconds, Waiting;
    /// <summary>How much the recipe raises the land.</summary>
    public volatile int Raised;
    public volatile bool Fails;

    public int Top(long x, long z) => (int)Math.Round(6 * Math.Sin(x / 23.0) + 5 * Math.Cos(z / 31.0)) + Raised;

    public uint At(VoxelAddress at) => Edits.TryGetValue(at, out uint slot) ? slot : at.Y <= Top(at.X, at.Z) && at.Y > -40 ? Rock : 0;

    public VoxelColumnExtent Extent(long x, long z)
    {
        (long low, long high) = (Chunk(-39), Chunk(11 + Raised));
        foreach (VoxelAddress at in Edits.Keys)
            if (Chunk(at.X) == x && Chunk(at.Z) == z) (low, high) = (Math.Min(low, Chunk(at.Y)), Math.Max(high, Chunk(at.Y)));
        return new(low, high);
    }

    public void Fill(VoxelChunkSamples chunk)
    {
        if (Fails) throw new InvalidDataException("a hole in the recipe");
        Kept.GetValue(chunk, _ => Interlocked.Increment(ref Taken));
        Made.AddOrUpdate(chunk.Chunk, 1, (_, times) => times + 1);
        for (int z = 0; z < Edge; z++)
        for (int y = 0; y < Edge; y++)
        for (int x = 0; x < Edge; x++)
            chunk.Materials[chunk.Index(x, y, z)] = At(new(chunk.Chunk.X * Edge + x, chunk.Chunk.Y * Edge + y, chunk.Chunk.Z * Edge + z));
        if (SlowMilliseconds > 0) Thread.Sleep(SlowMilliseconds);
        Interlocked.Increment(ref Waiting);
        Open.Wait();
        Interlocked.Decrement(ref Waiting);
    }

    public static long Chunk(long voxel) => (long)Math.Floor(voxel / (double)Edge);
}

/// <summary>A session with that land in it, and what a product would ask of it.</summary>
internal sealed class World : IDisposable
{
    private const int MostCalls = 20_000;
    public readonly EngineTestHost Host;
    public readonly Land Land = new();
    public readonly SpatialSession Session;
    public readonly VoxelStreamer Ground;
    /// <summary>Where the world's origin is, in metres along x.</summary>
    public double Origin;

    public World(EngineTestHost host, int chunksPerUpdate = 24, int maxInFlight = 0)
    {
        Host = host;
        (Session, Ground) = host.Call(engine =>
        {
            SpatialSession session = engine.Spatial.CreateSession(new(Land.Voxel, Land.Edge, VoxelSurfaceMode.GreedyCubes));
            return (session, new VoxelStreamer(engine.Voxel, session, Land, chunksPerUpdate, maxInFlight));
        });
    }

    /// <summary>Updates until something holds, and <paramref name="each"/> in every one.</summary>
    public void Until(Func<IEngineContext, bool> holds, string what, Action<IEngineContext>? each = null)
    {
        for (int call = 0; call < MostCalls; call++)
        {
            if (Host.Call(engine =>
            {
                Ground.Update();
                each?.Invoke(engine);
                return holds(engine);
            })) return;
            Thread.Sleep(1);
        }
        throw new InvalidOperationException($"It never came to it that {what}.");
    }

    public void UntilAllIsIn() => Until(_ => Ground.AllIsIn && Ground.InFlight == 0, "all was in");

    /// <summary>The height of the highest voxel under a place that a ray meets, or null.</summary>
    public long? Under(IEngineContext engine, double x, double z)
    {
        SpatialHit hit = engine.Spatial.CastRay(new(Session, Local(x, 60, z), -Vector3.UnitY, 120, new(uint.MaxValue, uint.MaxValue),
            ReadOnlyMemory<SpatialEntityCollider>.Empty, ReadOnlyMemory<ulong>.Empty, ReadOnlyMemory<SpatialEntityCollider>.Empty));
        return hit.Present ? hit.VoxelY : null;
    }

    private Vector3 Local(double x, double y, double z) => new((float)(x - Origin), (float)y, (float)z);

    public static VoxelAddress VoxelAt(double x, double y, double z) =>
        new((long)Math.Floor(x / Land.Voxel), (long)Math.Floor(y / Land.Voxel), (long)Math.Floor(z / Land.Voxel));

    public double Feet(double x, double z)
    {
        VoxelAddress at = VoxelAt(x, 0, z);
        return (Land.Top(at.X, at.Z) + 1) * Land.Voxel;
    }

    /// <summary>Puts edits where the sampler reads them, and in the session where it holds them.</summary>
    public VoxelStreamEdit Edit(params (VoxelAddress At, uint Slot)[] edits)
    {
        foreach ((VoxelAddress at, uint slot) in edits) Land.Edits[at] = slot;
        return Host.Call(_ => Ground.Edit(Array.ConvertAll(edits, edit =>
            new VoxelEdit(edit.Slot == 0 ? VoxelEditKind.Clear : VoxelEditKind.Set, edit.At, edit.Slot))));
    }

    public uint Holds(VoxelAddress at) => Host.Call(engine => engine.Voxel.Read(new(Session, at)).MaterialSlot);

    /// <summary>Every chunk that is in is as the land has it now, and the session has no others.</summary>
    public void AgreesWithTheLand(params VoxelAddress[] around) => Host.Call(engine =>
    {
        Check.That(engine.Voxel.ReadScene(new(Session)).ResidentChunkCount == (ulong)Ground.Resident, "the session has the chunks that the streamer counts");
        foreach (VoxelAddress middle in around)
            for (long z = middle.Z - 12; z <= middle.Z + 12; z += 3)
            for (long y = -44; y <= 24; y++)
            for (long x = middle.X - 12; x <= middle.X + 12; x += 3)
                Check.That(engine.Voxel.Read(new(Session, new(x, y, z))).MaterialSlot == Land.At(new(x, y, z)), $"voxel {x}, {y}, {z} is the land's");
    });

    /// <summary>Somebody put down at a place walks for some steps. True when they stay on the ground all the way.</summary>
    public bool Walks(double x, double z, int steps) => Host.Call(engine =>
    {
        const float StepSeconds = 1f / 60;
        CharacterControllerConfig config = engine.Spatial.DefaultCharacterControllerConfig();
        // Up and down a voxel in a stride.
        config = config with { Surface = config.Surface with { MaximumStepHeight = (float)Land.Voxel * 1.2f, FloorSnapDistance = (float)Land.Voxel * 1.2f } };
        Vector3 at = Local(x, Feet(x, z) + config.Shape.StandingHeight / 2 + config.Shape.ContactSkin, z), from = at;
        CharacterMotion motion = new CharacterMotion() with { FallOriginY = at.Y, PeakY = at.Y };
        int grounded = 0;
        for (int step = 0; step < steps; step++)
        {
            CharacterControllerCommand command = new(new Vector2(0, 1), 0, false, false, false, Vector3.Zero, Vector3.Zero, StepSeconds, (ulong)step + 1);
            CharacterStepReceipt receipt = engine.Spatial.ProposeCharacterStep(new(Session, at, motion, default, default, default, config, command));
            (at, motion) = (receipt.Transform.Translation, receipt.Motion);
            if (motion.Grounded) grounded++;
        }
        return grounded > steps / 2 && Math.Abs(at.Y - from.Y) < 4 && Vector3.Distance(at, from) > steps * StepSeconds;
    });

    public void Dispose()
    {
        Land.Open.Set();
        Host.Call(_ =>
        {
            Ground.Dispose();
            Session.Dispose();
        });
    }
}
