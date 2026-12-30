using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.ExceptionServices;
using System.Threading;
using System.Threading.Tasks;
using Rusty.Engine.NativeProduct;

namespace Rusty.Engine;

/// <summary>
/// What a product's world is made of, asked a chunk at a time. Called on worker threads, for several columns at once, so it
/// reads only product data that the product will not change under it (its recipe, a snapshot of its stored edits) and calls
/// no Engine service.
/// </summary>
public interface IVoxelChunkSampler
{
    /// <summary>
    /// The chunks of a column that may hold anything, stored edits included. Those outside it are taken for empty and never
    /// asked for; one inside it may turn out empty.
    /// </summary>
    VoxelColumnExtent Extent(long x, long z);

    /// <summary>Fills one chunk, which is all air when it comes. Left so, it is not put in the session.</summary>
    void Fill(VoxelChunkSamples chunk);
}

/// <summary>The lowest and the highest chunk of a column that may hold anything.</summary>
public readonly record struct VoxelColumnExtent(long Lowest, long Highest)
{
    /// <summary>A column of nothing but air.</summary>
    public static VoxelColumnExtent Empty => new(0, -1);
}

/// <summary>
/// One chunk as an <see cref="IVoxelChunkSampler"/> fills it, x fastest, then y, then z. The streamer uses it again for
/// another chunk, so the sampler keeps nothing of it.
/// </summary>
public sealed class VoxelChunkSamples
{
    private float[] densities = [];
    private uint[] states = [];

    internal VoxelChunkSamples(uint edge)
    {
        Edge = (int)edge;
        Materials = new uint[Edge * Edge * Edge];
    }

    public VoxelChunkIdentity Chunk { get; private set; }

    /// <summary>Voxels along the chunk's side.</summary>
    public int Edge { get; }

    /// <summary>Material slots; 0 is air.</summary>
    public uint[] Materials { get; }

    internal bool HasDensities { get; private set; }

    internal bool HasStates { get; private set; }

    internal List<VoxelBodyCrossing> Crossings { get; } = [];

    internal ReadOnlySpan<float> Densities => HasDensities ? densities : [];

    internal ReadOnlySpan<uint> States => HasStates ? states : [];

    /// <summary>Where a voxel of the chunk is in the arrays, each of its coordinates from 0 to <see cref="Edge"/> - 1.</summary>
    public int Index(int x, int y, int z) => (((z * Edge) + y) * Edge) + x;

    /// <summary>The chunk's densities, for reconstructed surfaces: all of them are the sampler's to fill. A chunk that has them is put in the session even when it is all air.</summary>
    public Span<float> UseDensities()
    {
        if (densities.Length == 0) densities = new float[Materials.Length];
        HasDensities = true;
        return densities;
    }

    /// <summary>The voxels' states (<see cref="VoxelCellState"/>), 0 until set.</summary>
    public Span<uint> UseStates()
    {
        if (states.Length == 0) states = new uint[Materials.Length];
        else if (!HasStates) Array.Clear(states);
        HasStates = true;
        return states;
    }

    /// <summary>Where a surface crosses a voxel's edge, for sharp edges that were read from the session before.</summary>
    public void AddCrossing(VoxelBodyCrossing crossing) => Crossings.Add(crossing);

    internal bool HoldsAnything => HasDensities || Materials.AsSpan().ContainsAnyExcept(0u);

    internal void Begin(VoxelChunkIdentity chunk)
    {
        Chunk = chunk;
        Array.Clear(Materials);
        HasDensities = HasStates = false;
        Crossings.Clear();
    }
}

/// <summary>
/// A place round which ground is kept: the player, somebody who fights far off, a journey's end. In metres from the world's
/// voxel (0, 0, 0), which do not change when the world's origin moves.
/// </summary>
/// <param name="Reach">How far round it, level, everything is wanted.</param>
/// <param name="Height">How far above and below it. All of each column by default.</param>
public readonly record struct VoxelStreamCentre(double X, double Y, double Z, double Reach, double Height = double.PositiveInfinity);

/// <summary>What <see cref="VoxelStreamer.Edit"/> did.</summary>
/// <param name="Receipt">The session's, or null when no edit was for a chunk that is in.</param>
/// <param name="Applied">Edits made in the session.</param>
/// <param name="Later">Edits of chunks that are not in. The sampler puts them there when the chunk comes, if it ever does.</param>
public readonly record struct VoxelStreamEdit(VoxelEditReceipt? Receipt, int Applied, int Later);

/// <summary>
/// Keeps a session's voxel ground loaded round one or more places. The product says where (<see cref="SetCentres"/>) and what
/// a chunk is made of (<see cref="IVoxelChunkSampler"/>); each <see cref="Update"/> asks workers for what is missing, nearest
/// first, puts a bounded number of finished chunks in the session, deferred, and lets go of what no place wants any more. It
/// keeps no edits and no cache, and it does not say what is seen far off. Use one for a session, and put chunks in that
/// session by nothing else.
/// <code>
/// ground = new VoxelStreamer(engine.Voxel, session, new MyLand());
/// // Each update:
/// ground.SetCentres([new(player.X, player.Y, player.Z, Reach: 200), new(gate.X, gate.Y, gate.Z, Reach: 40)]);
/// if (ground.Update()) engine.VoxelScenePresentation.RefreshScene(scene);
/// if (ground.GroundIsIn(gate.X, gate.Y, gate.Z, metres: 4)) PutGuardDown();
/// </code>
/// </summary>
public sealed class VoxelStreamer : IDisposable
{
    // A chunk is let go this many chunks farther out than it is asked for, so who paces a border loads nothing twice.
    private const int KeptBeyond = 1;
    // Fewer columns under way than this leave workers waiting for the next update on a small machine.
    private const int LeastInFlight = 8;
    // Far enough for a column without an end, near enough to add to.
    private const long Endless = long.MaxValue / 4;
    // Columns made and put in together when a whole region is made in one call. Each chunk takes its arrays twice over until
    // it is in: 1.3 GB for the 2,600 chunks of a level at once, 50 MB so.
    private const int MostAtOnce = 64;

    /// <summary>Chunks of a column, both ends included; none when the first is above the last.</summary>
    private readonly record struct Span(long From, long To)
    {
        internal static Span None => new(0, -1);

        internal bool IsEmpty => From > To;

        internal bool Has(long y) => y >= From && y <= To;

        internal bool Has(Span other) => other.IsEmpty || (Has(other.From) && Has(other.To));

        internal bool Meets(Span other) => !With(other).IsEmpty;

        /// <summary>What both have.</summary>
        internal Span With(Span other) => new(Math.Max(From, other.From), Math.Min(To, other.To));

        /// <summary>Both, and what is between them.</summary>
        internal Span And(Span other) =>
            IsEmpty ? other : other.IsEmpty ? this : new(Math.Min(From, other.From), Math.Max(To, other.To));
    }

    /// <summary>A chunk that is in the session, and the session's revision from which it collides. All air now, it only waits to go.</summary>
    private readonly record struct Held(long Y, ulong Revision, bool Air = false);

    private sealed class Column(long x, long z)
    {
        internal readonly long X = x, Z = z;
        internal int Plan;
        /// <summary>What a place wants of it, and what is not let go yet.</summary>
        internal Span Wanted, Kept;
        internal long Distance;
        /// <summary>What has been made and handed over, air included.</summary>
        internal Span Done = Span.None;
        /// <summary>What of that is to be made once more.</summary>
        internal Span Again = Span.None;
        internal readonly List<Held> Chunks = [];
        /// <summary>It is among those with chunks to let go.</summary>
        internal bool Leaves;
        /// <summary>The one piece of work under way for it.</summary>
        internal Work? Out;

        internal int Find(long y)
        {
            for (int index = 0; index < Chunks.Count; index++)
                if (Chunks[index].Y == y) return index;
            return -1;
        }
    }

    /// <summary>What a worker makes of one column.</summary>
    private sealed class Work
    {
        internal Column Column = null!;
        internal Span Range, Again;
        /// <summary>What of the range is used at the end: less than was asked for once a place has moved on, also if it came back.</summary>
        internal Span Counts;
        /// <summary>What changed since it was asked for, so that this is out of date.</summary>
        internal Span Late;
        internal bool Abandoned;
        internal int Next;
        internal readonly List<VoxelChunkSamples> Chunks = [];
    }

    /// <summary>One change of the session, in arrays that are used again.</summary>
    private sealed class Batch
    {
        private uint[] materials = [], states = [];
        private float[] densities = [];
        private VoxelBodyCrossing[] crossings = [];
        private VoxelResidencyOperation[] operations = [];
        private int count, materialCount, densityCount, crossingCount;
        private bool hasStates;

        internal readonly List<(Column Column, long Y)> Handed = [];

        internal bool IsEmpty => count == 0;

        internal void Admit(VoxelChunkSamples chunk)
        {
            uint size = (uint)chunk.Materials.Length;
            Room(ref operations, count + 1);
            operations[count++] = new(VoxelResidencyOperationKind.Admit, chunk.Chunk, (uint)materialCount, size,
                (uint)densityCount, (uint)chunk.Densities.Length, (uint)crossingCount, (uint)chunk.Crossings.Count);
            Room(ref materials, materialCount + chunk.Materials.Length);
            chunk.Materials.CopyTo(materials, materialCount);
            if (chunk.HasStates || hasStates)
            {
                // States are for all of a change's voxels or for none.
                Room(ref states, materialCount + chunk.Materials.Length);
                if (!hasStates) Array.Clear(states, 0, materialCount);
                hasStates = true;
                if (chunk.HasStates) chunk.States.CopyTo(states.AsSpan(materialCount));
                else Array.Clear(states, materialCount, chunk.Materials.Length);
            }
            materialCount += chunk.Materials.Length;
            Room(ref densities, densityCount + chunk.Densities.Length);
            chunk.Densities.CopyTo(densities.AsSpan(densityCount));
            densityCount += chunk.Densities.Length;
            Room(ref crossings, crossingCount + chunk.Crossings.Count);
            chunk.Crossings.CopyTo(crossings, crossingCount);
            crossingCount += chunk.Crossings.Count;
        }

        internal void Evict(VoxelChunkIdentity chunk)
        {
            Room(ref operations, count + 1);
            operations[count++] = new(VoxelResidencyOperationKind.Evict, chunk, 0, 0);
        }

        internal VoxelResidencyTransaction Of(SpatialSession session, bool deferred) => new(
            hasStates ? states.AsMemory(0, materialCount) : default, session, operations.AsMemory(0, count),
            materials.AsMemory(0, materialCount), densities.AsMemory(0, densityCount), deferred, crossings.AsMemory(0, crossingCount));

        internal void Clear()
        {
            count = materialCount = densityCount = crossingCount = 0;
            hasStates = false;
            Handed.Clear();
        }

        /// <summary>Gives back what a whole region at once took.</summary>
        internal void Shrink() => (materials, states, densities, crossings) = ([], [], [], []);

        private static void Room<T>(ref T[] array, int length)
        {
            if (array.Length < length) Array.Resize(ref array, Math.Max(length, array.Length * 2));
        }
    }

    private readonly IVoxelService voxels;
    private readonly SpatialSession session;
    private readonly IVoxelChunkSampler sampler;
    private readonly int chunksPerUpdate, maxInFlight;
    private readonly double voxelSize, chunkMetres;
    private readonly uint edge;

    private readonly Dictionary<(long X, long Z), Column> columns = [];
    private readonly List<(long X, long Y, long Z, double Reach, double Height)> centres = [];
    private readonly List<Column> order = [];
    private readonly Queue<Column> sooner = new();
    private readonly List<Column> leaving = [];
    private readonly List<Column> retired = [];
    private readonly List<VoxelChunkIdentity> strays = [];
    // Let go of, and from which revision nothing collides there any more.
    private readonly List<(VoxelChunkIdentity Chunk, ulong Revision)> gone = [];
    private readonly List<VoxelChunkIdentity> cameByEdit = [];
    private readonly HashSet<VoxelChunkIdentity> touched = [];
    private readonly List<VoxelEdit> applying = [];
    private readonly List<VoxelChunkIdentity> came = [], went = [];
    private readonly List<Column> near = [];
    private readonly List<Work> now = [];
    private readonly Batch batch = new();
    private int plan, cursor;

    private readonly FinishedWork<Work> finished = new(WorkKind.VoxelChunks);
    private readonly CancellationTokenSource stopping = new();
    private readonly Stack<Work> idleWork = new();
    // Rented on workers and given back on the update.
    private readonly Stack<VoxelChunkSamples> idleSamples = new();
    private Work? taking;
    private long sampleTicks;
    private (ulong Meshes, ulong Colliders) shown;

    /// <param name="chunksPerUpdate">The most chunks put in the session in an update, and the most let go: each that comes costs its copy.</param>
    /// <param name="maxInFlight">The most columns being made or waiting to be put in; 0 for twice the processors.</param>
    public VoxelStreamer(IVoxelService voxels, SpatialSession session, IVoxelChunkSampler sampler, int chunksPerUpdate = 24, int maxInFlight = 0)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(chunksPerUpdate);
        ArgumentOutOfRangeException.ThrowIfNegative(maxInFlight);
        this.voxels = voxels ?? throw new ArgumentNullException(nameof(voxels));
        this.session = session ?? throw new ArgumentNullException(nameof(session));
        this.sampler = sampler ?? throw new ArgumentNullException(nameof(sampler));
        this.chunksPerUpdate = chunksPerUpdate;
        this.maxInFlight = maxInFlight == 0 ? Math.Max(RecordedWork.ProcessorCount * 2, LeastInFlight) : maxInFlight;
        VoxelSceneReadout scene = voxels.ReadScene(new(session));
        (voxelSize, edge) = (scene.VoxelSize, scene.ChunkSize);
        chunkMetres = voxelSize * edge;
        shown = (scene.MeshRevision, scene.CollisionRevision);
    }

    /// <summary>
    /// The chunks that the last <see cref="Update"/>, <see cref="MakeNow"/> or <see cref="FillNow"/> put in the session, for
    /// what a product keeps for each, such as its trees. One made again is not among them.
    /// </summary>
    public IReadOnlyList<VoxelChunkIdentity> Came => came;

    /// <summary>The chunks that it let go.</summary>
    public IReadOnlyList<VoxelChunkIdentity> Went => went;

    /// <summary>Chunks in the session. Air is not counted.</summary>
    public int Resident { get; private set; }

    /// <summary>Columns being made or waiting to be put in.</summary>
    public int InFlight { get; private set; }

    /// <summary>Chunks put in the session so far, those made again included.</summary>
    public long Committed { get; private set; }

    /// <summary>Chunks that were made and not used, since nobody wants them any more or they changed meanwhile.</summary>
    public long Dropped { get; private set; }

    /// <summary>Time the sampler has taken, summed over chunks (they are made side by side).</summary>
    public double SampleMilliseconds => Stopwatch.GetElapsedTime(0, Interlocked.Read(ref sampleTicks)).TotalMilliseconds;

    /// <summary>
    /// The places round which ground is kept, all of them, each time any has moved. Where two overlap, a chunk is held once.
    /// It costs next to nothing until one of them comes into another chunk.
    /// </summary>
    public void SetCentres(ReadOnlySpan<VoxelStreamCentre> places)
    {
        bool same = places.Length == centres.Count;
        for (int index = 0; index < places.Length; index++)
        {
            VoxelStreamCentre place = places[index];
            var centre = (ChunkAt(place.X), ChunkAt(place.Y), ChunkAt(place.Z), place.Reach, place.Height);
            same = same && centres[index] == centre;
            if (index < centres.Count) centres[index] = centre;
            else centres.Add(centre);
        }
        if (same) return;
        centres.RemoveRange(places.Length, centres.Count - places.Length);
        Plan();
    }

    /// <summary>
    /// One update's share: puts finished chunks in the session, lets go of what is no longer wanted and asks workers for what
    /// is missing. True when what the session shows or collides with has changed since the last call: time for
    /// <c>RefreshScene</c> and, with a Dynamics world, <c>BindWorldCollision</c>. A sampler that threw on a worker throws
    /// here, and its column is asked for again.
    /// </summary>
    public bool Update()
    {
        Begin();
        ExceptionDispatchInfo? failure = null;
        for (int budget = chunksPerUpdate; budget > 0;)
        {
            if (taking is null)
            {
                if (!finished.TryTake(out taking, out failure)) break;
                InFlight--;
                if (failure is not null)
                {
                    Fail(taking);
                    taking = null;
                    break;
                }
                if (taking.Abandoned)
                {
                    Dropped += taking.Chunks.Count;
                    Release(taking);
                    taking = null;
                    continue;
                }
            }
            if (HandOver(taking, ref budget)) taking = null;
        }
        LetGo(chunksPerUpdate);
        Apply(deferred: true);
        if (failure is not null) EngineWorker.Rethrow(failure);
        Ask();

        VoxelSceneReadout scene = voxels.ReadScene(new(session));
        for (int index = gone.Count - 1; index >= 0; index--)
            if (gone[index].Revision <= scene.CollisionRevision) gone.RemoveAt(index);
        var now = (scene.MeshRevision, scene.CollisionRevision);
        bool changed = shown != now;
        shown = now;
        return changed;
    }

    /// <summary>
    /// Makes what is missing within so many metres of a point in this call, drawn and solid when it returns: for the ground
    /// under somebody's feet. False when no place in <see cref="SetCentres"/> reaches all of it. It waits for what is still
    /// under way in the session, so call it before <see cref="Update"/>, not after.
    /// </summary>
    public bool MakeNow(double x, double z, double metres)
    {
        Begin();
        bool reached = true;
        near.Clear();
        foreach ((long X, long Z) at in Around(x, z, metres))
        {
            if (columns.TryGetValue(at, out Column? column) && !column.Wanted.IsEmpty) near.Add(column);
            else reached = false;
        }
        Make(near);
        return reached;
    }

    /// <summary>
    /// Makes everything the places want in this call, drawn and solid when it returns, and lets go of the rest: for a level's
    /// start, or a jump elsewhere behind a loading screen.
    /// </summary>
    public void FillNow()
    {
        Begin();
        LetGo(int.MaxValue);
        Make(order);
    }

    /// <summary>
    /// Has a chunk made again, after its recipe changed. The old one stands until the new one is in. What was being made of it
    /// is not used. False when it is not in and not under way: then it is made as it is by then, once it is wanted.
    /// </summary>
    public bool AskAgain(VoxelChunkIdentity chunk)
    {
        if (!columns.TryGetValue((chunk.X, chunk.Z), out Column? column)) return false;
        return AskAgain(column, new(chunk.Y, chunk.Y));
    }

    /// <summary>Has all chunks made again that a box of voxels touches, both corners included.</summary>
    public void AskAgain(VoxelBodySceneRegion region)
    {
        (VoxelChunkIdentity min, VoxelChunkIdentity max) = (ChunkOf(region.Min), ChunkOf(region.Max));
        foreach (Column column in columns.Values)
            if (column.X >= min.X && column.X <= max.X && column.Z >= min.Z && column.Z <= max.Z)
                AskAgain(column, new(min.Y, max.Y));
    }

    /// <summary>
    /// Edits the session's voxels where the ground is in, in this call. Put the edits where the sampler reads them first: a
    /// chunk that is not in, or that is being made, has them when it comes. A voxel set where no chunk is in makes no chunk of
    /// its own.
    /// </summary>
    public VoxelStreamEdit Edit(ReadOnlyMemory<VoxelEdit> edits)
    {
        applying.Clear();
        touched.Clear();
        foreach (VoxelEdit edit in edits.Span)
        {
            VoxelChunkIdentity chunk = ChunkOf(edit.Address);
            touched.Add(chunk);
            if (columns.TryGetValue((chunk.X, chunk.Z), out Column? column) && column.Done.Has(chunk.Y)) applying.Add(edit);
        }
        VoxelEditReceipt? receipt = applying.Count == 0 ? null : voxels.ApplyEdits(new(session, applying.ToArray()));
        foreach (VoxelChunkIdentity chunk in touched) Edited(chunk);
        return new(receipt, applying.Count, edits.Length - applying.Count);
    }

    /// <summary>
    /// Says that the product changed the session's voxels in a box itself, both corners included, as with
    /// <see cref="VoxelUpkeep"/> (<see cref="VoxelUpkeepResult.Region"/>) or a density edit. They stay as they are; a chunk of
    /// them that was just being made is made once more, with what the sampler knows by now.
    /// </summary>
    public void Edited(VoxelBodySceneRegion region)
    {
        (VoxelChunkIdentity min, VoxelChunkIdentity max) = (ChunkOf(region.Min), ChunkOf(region.Max));
        for (long z = min.Z; z <= max.Z; z++)
        for (long y = min.Y; y <= max.Y; y++)
        for (long x = min.X; x <= max.X; x++) Edited(new VoxelChunkIdentity(x, y, z));
    }

    /// <summary>
    /// Whether all ground within so many metres of a point is in: what is solid there can be stood on now. Voxels that are
    /// written but do not collide yet do not count, nor does a chunk that is to be made again. It does not say that anything
    /// solid is there: over a pit it is true as well. False where no place reaches.
    /// </summary>
    public bool GroundIsIn(double x, double y, double z, double metres)
    {
        Span within = new(ChunkAt(y - metres), ChunkAt(y + metres));
        ulong colliders = voxels.ReadScene(new(session)).CollisionRevision;
        foreach ((long X, long Z) at in Around(x, z, metres))
            if (!columns.TryGetValue(at, out Column? column) || !IsIn(column, within, colliders)) return false;
        return true;
    }

    /// <summary>
    /// Whether all that is wanted of the columns within so many metres of a point is in, as in <see cref="GroundIsIn"/>: for a
    /// coarser ring round this one, which may let go of its middle then.
    /// </summary>
    public bool AreaIsIn(double x, double z, double metres)
    {
        ulong colliders = voxels.ReadScene(new(session)).CollisionRevision;
        foreach ((long X, long Z) at in Around(x, z, metres))
            if (!columns.TryGetValue(at, out Column? column) || column.Wanted.IsEmpty || !IsIn(column, column.Wanted, colliders)) return false;
        return true;
    }

    /// <summary>Whether all that the places want is in, as in <see cref="GroundIsIn"/>.</summary>
    public bool AllIsIn
    {
        get
        {
            ulong colliders = voxels.ReadScene(new(session)).CollisionRevision;
            foreach (Column column in order)
                if (!IsIn(column, column.Wanted, colliders)) return false;
            return true;
        }
    }

    /// <summary>The chunk a voxel is in.</summary>
    public VoxelChunkIdentity ChunkOf(VoxelAddress voxel) => new(Floor(voxel.X), Floor(voxel.Y), Floor(voxel.Z));

    /// <summary>Stops the workers; what they are making is dropped. The session keeps its chunks.</summary>
    public void Dispose()
    {
        stopping.Cancel();
        finished.Clear();
        columns.Clear();
        order.Clear();
        sooner.Clear();
        leaving.Clear();
        gone.Clear();
        taking = null;
    }

    private bool IsIn(Column column, Span span, ulong colliders)
    {
        if (!column.Done.Has(span) || column.Again.Meets(span) || (column.Out is { } work && work.Again.Meets(span))) return false;
        foreach (Held chunk in column.Chunks)
            if (span.Has(chunk.Y) && chunk.Revision > colliders) return false;
        foreach ((VoxelChunkIdentity chunk, ulong revision) in gone)
            if (chunk.X == column.X && chunk.Z == column.Z && span.Has(chunk.Y) && revision > colliders) return false;
        return true;
    }

    private long ChunkAt(double metres) => (long)Math.Floor(metres / chunkMetres);

    private long Floor(long voxel) => voxel >= 0 ? voxel / edge : ((voxel + 1) / edge) - 1;

    private Circle Around(double x, double z, double metres) => new(x, z, metres, chunkMetres);

    /// <summary>The columns that a circle touches, one after another.</summary>
    private struct Circle
    {
        private readonly double x, z, metres, chunk;
        private readonly long firstX, lastX, lastZ;
        private long atX, atZ;

        internal Circle(double x, double z, double metres, double chunk)
        {
            (this.x, this.z, this.metres, this.chunk) = (x, z, metres, chunk);
            (firstX, lastX, lastZ) = (At(x - metres), At(x + metres), At(z + metres));
            (atX, atZ) = (firstX - 1, At(z - metres));
        }

        public readonly (long X, long Z) Current => (atX, atZ);

        public readonly Circle GetEnumerator() => this;

        public bool MoveNext()
        {
            while (true)
            {
                if (++atX > lastX) (atX, atZ) = (firstX, atZ + 1);
                if (atZ > lastZ) return false;
                double offX = x - Math.Clamp(x, atX * chunk, (atX + 1) * chunk), offZ = z - Math.Clamp(z, atZ * chunk, (atZ + 1) * chunk);
                if ((offX * offX) + (offZ * offZ) <= metres * metres) return true;
            }
        }

        private readonly long At(double place) => (long)Math.Floor(place / chunk);
    }

    private void Begin()
    {
        came.Clear();
        went.Clear();
        came.AddRange(cameByEdit);
        cameByEdit.Clear();
    }

    /// <summary>
    /// Works out what the places want. A centre counts as anywhere in its chunk, so all within its reach is wanted wherever in
    /// it the place is, and nothing changes until it leaves the chunk.
    /// </summary>
    private void Plan()
    {
        plan++;
        foreach ((long centreX, long centreY, long centreZ, double reach, double height) in centres)
        {
            double far = reach / chunkMetres;
            long out_ = (long)Math.Ceiling(far) + 1 + KeptBeyond;
            for (long z = -out_; z <= out_; z++)
            for (long x = -out_; x <= out_; x++)
            {
                double gapX = Math.Max(0, Math.Abs(x) - 1), gapZ = Math.Max(0, Math.Abs(z) - 1), gap = Math.Sqrt((gapX * gapX) + (gapZ * gapZ));
                if (gap > far + KeptBeyond) continue;
                bool wanted = gap <= far;
                (long X, long Z) at = (centreX + x, centreZ + z);
                if (!columns.TryGetValue(at, out Column? column))
                {
                    if (!wanted) continue;
                    columns.Add(at, column = new(at.X, at.Z));
                }
                if (column.Plan != plan) (column.Plan, column.Wanted, column.Kept, column.Distance) = (plan, Span.None, Span.None, long.MaxValue);
                Span high = double.IsPositiveInfinity(height) ? new(-Endless, Endless)
                    : new(centreY - (long)(height / chunkMetres) - 1, centreY + (long)(height / chunkMetres) + 1);
                column.Kept = column.Kept.And(new(high.From - KeptBeyond, high.To + KeptBeyond));
                if (!wanted) continue;
                column.Wanted = column.Wanted.And(high);
                column.Distance = Math.Min(column.Distance, (x * x) + (z * z));
            }
        }

        order.Clear();
        leaving.Clear();
        cursor = 0;
        foreach (Column column in columns.Values)
        {
            if (column.Plan != plan) (column.Wanted, column.Kept) = (Span.None, Span.None);
            column.Done = column.Done.With(column.Kept);
            column.Again = column.Again.With(column.Kept);
            if (column.Out is { } work) (work.Counts, work.Again) = (work.Counts.With(column.Kept), work.Again.With(column.Kept));
            if (!column.Wanted.IsEmpty) order.Add(column);
            column.Leaves = column.Chunks.Exists(chunk => chunk.Air || !column.Kept.Has(chunk.Y));
            if (column.Leaves) leaving.Add(column);
            else if (IsOver(column)) retired.Add(column);
        }
        foreach (Column column in retired) columns.Remove((column.X, column.Z));
        retired.Clear();
        order.Sort(static (one, other) => (one.Distance, one.X, one.Z).CompareTo((other.Distance, other.X, other.Z)));
    }

    private static bool IsOver(Column column) => column.Kept.IsEmpty && column.Chunks.Count == 0 && column.Out is null;

    /// <summary>What a column lacks next: one side of what it has. Both sides at once, with what is between, for work that is to finish it.</summary>
    private static Span Lacks(Column column, bool all = false)
    {
        (Span wanted, Span done) = (column.Wanted, column.Done);
        if (done.Has(wanted)) return Span.None;
        if (done.IsEmpty) return wanted;
        (bool below, bool above) = (wanted.From < done.From, wanted.To > done.To);
        return below && above && all ? wanted : below ? new(wanted.From, done.From - 1) : new(done.To + 1, wanted.To);
    }

    private void Ask()
    {
        while (InFlight < maxInFlight)
        {
            if (!sooner.TryDequeue(out Column? column))
            {
                if (cursor == order.Count) return;
                column = order[cursor++];
            }
            if (column.Out is not null) continue;
            Span range = Lacks(column);
            if (range.IsEmpty && column.Again.IsEmpty) continue;
            Work work = Rent(column, range, column.Again);
            column.Again = Span.None;
            column.Out = work;
            InFlight++;
            ulong number = finished.Ask();
            CancellationToken token = stopping.Token;
            // Below normal priority on Windows, as heightfield tiles are, so that a start which fills every core leaves the
            // update and the window theirs.
            EngineWorker.Run(sampler, belowNormal: true, () =>
            {
                try
                {
                    Sample(work);
                }
                catch (Exception exception)
                {
                    finished.Finish(number, work, ExceptionDispatchInfo.Capture(exception));
                    return;
                }
                if (!token.IsCancellationRequested) finished.Finish(number, work);
            }, token);
        }
    }

    /// <summary>On a worker, or in the call itself for <see cref="MakeNow"/>.</summary>
    private void Sample(Work work)
    {
        long started = Stopwatch.GetTimestamp();
        VoxelColumnExtent extent = sampler.Extent(work.Column.X, work.Column.Z);
        Span solid = new(extent.Lowest, extent.Highest);
        Fill(work.Range.With(solid));
        Span again = work.Again.With(solid);
        for (long y = again.From; y <= again.To; y++)
            if (!work.Range.Has(y)) Fill(new(y, y));
        Interlocked.Add(ref sampleTicks, Stopwatch.GetTimestamp() - started);

        void Fill(Span span)
        {
            for (long y = span.From; y <= span.To; y++)
            {
                VoxelChunkSamples? chunk;
                lock (idleSamples) idleSamples.TryPop(out chunk);
                chunk ??= new(edge);
                chunk.Begin(new(work.Column.X, y, work.Column.Z));
                work.Chunks.Add(chunk);
                sampler.Fill(chunk);
                if (chunk.HoldsAnything) continue;
                work.Chunks.RemoveAt(work.Chunks.Count - 1);
                lock (idleSamples) idleSamples.Push(chunk);
            }
        }
    }

    /// <summary>Makes all that these columns lack in this call, and has nothing left under way in the session.</summary>
    private void Make(List<Column> all)
    {
        int idle;
        lock (idleSamples) idle = idleSamples.Count;
        for (int next = 0; next < all.Count;)
        {
            now.Clear();
            for (; next < all.Count && now.Count < MostAtOnce; next++)
            {
                Column column = all[next];
                Span range = Lacks(column, all: true), again = column.Again.And(column.Out?.Again ?? Span.None);
                if (!range.IsEmpty || !again.IsEmpty) now.Add(Rent(column, range, again));
            }
            // A page in a browser has one thread.
            if (now.Count < 2 || OperatingSystem.IsBrowser()) now.ForEach(Sample);
            else Parallel.ForEach(now, Sample);
            foreach (Work work in now)
            {
                if (work.Column.Out is { } older)
                {
                    older.Abandoned = true;
                    if (taking == older)
                    {
                        Release(older);
                        taking = null;
                    }
                }
                (work.Column.Out, work.Column.Again) = (work, Span.None);
                int budget = int.MaxValue;
                HandOver(work, ref budget);
            }
            if (next < all.Count && !batch.IsEmpty) Apply(deferred: false);
        }
        foreach (Column column in all)
            for (int index = column.Chunks.Count - 1; index >= 0; index--)
                if (column.Chunks[index].Air) Release(column, index);
        // Also with nothing new: what was put in before collides once this returns.
        Apply(deferred: false);
        // What this took goes, or a level's start would keep it for as long as the game runs.
        batch.Shrink();
        lock (idleSamples)
            while (idleSamples.Count > idle) idleSamples.Pop();
    }

    /// <summary>Puts a column's chunks into the change, so many at most. True once all of them are.</summary>
    private bool HandOver(Work work, ref int budget)
    {
        Column column = work.Column;
        for (; work.Next < work.Chunks.Count; work.Next++)
        {
            VoxelChunkSamples chunk = work.Chunks[work.Next];
            long y = chunk.Chunk.Y;
            if (work.Late.Has(y) || !(work.Counts.Has(y) || work.Again.Has(y)))
            {
                Dropped++;
                continue;
            }
            if (budget == 0) return false;
            budget--;
            batch.Admit(chunk);
            batch.Handed.Add((column, y));
            Committed++;
            int held = column.Find(y);
            // Not in until the session says from which revision it collides.
            if (held >= 0) column.Chunks[held] = new(y, ulong.MaxValue);
            else Hold(column, y, ulong.MaxValue, came);
        }

        // What is all air now and was not goes as what nobody wants does, and stands until then.
        for (int index = 0; index < column.Chunks.Count; index++)
        {
            long y = column.Chunks[index].Y;
            if (!(work.Counts.Has(y) || work.Again.Has(y)) || work.Late.Has(y) || work.Chunks.Exists(chunk => chunk.Chunk.Y == y)) continue;
            column.Chunks[index] = new(y, ulong.MaxValue, Air: true);
            if (!column.Leaves) leaving.Add(column);
            column.Leaves = true;
        }
        column.Done = column.Done.And(work.Counts);
        column.Out = null;
        Release(work);
        if (IsOver(column)) columns.Remove((column.X, column.Z));
        else sooner.Enqueue(column);
        return true;
    }

    /// <summary>Lets go of so many chunks at most: what no place wants, and what is all air now.</summary>
    private void LetGo(int most)
    {
        for (; strays.Count > 0 && most > 0; strays.RemoveAt(strays.Count - 1))
        {
            VoxelChunkIdentity stray = strays[^1];
            // A place may have come there since, and its chunk with it.
            if (columns.TryGetValue((stray.X, stray.Z), out Column? column) && column.Find(stray.Y) >= 0) continue;
            most--;
            Evict(stray);
        }
        while (leaving.Count > 0)
        {
            Column column = leaving[^1];
            for (int index = column.Chunks.Count - 1; index >= 0; index--)
            {
                if (!column.Chunks[index].Air && column.Kept.Has(column.Chunks[index].Y)) continue;
                if (most-- == 0) return;
                Release(column, index);
            }
            leaving.RemoveAt(leaving.Count - 1);
            column.Leaves = false;
            if (IsOver(column)) columns.Remove((column.X, column.Z));
        }
    }

    private void Apply(bool deferred)
    {
        if (batch.IsEmpty && deferred) return;
        ulong revision = voxels.ApplyResidency(batch.Of(session, deferred)).AcceptedRevision;
        foreach ((Column column, long y) in batch.Handed)
        {
            int index = column.Find(y);
            if (index >= 0) column.Chunks[index] = new(y, revision);
        }
        for (int index = gone.Count - 1; index >= 0 && gone[index].Revision == ulong.MaxValue; index--) gone[index] = (gone[index].Chunk, revision);
        batch.Clear();
    }

    private void Hold(Column column, long y, ulong revision, List<VoxelChunkIdentity> tell)
    {
        column.Chunks.Add(new(y, revision));
        tell.Add(new(column.X, y, column.Z));
        Resident++;
    }

    private void Release(Column column, int index)
    {
        VoxelChunkIdentity chunk = new(column.X, column.Chunks[index].Y, column.Z);
        column.Chunks.RemoveAt(index);
        Evict(chunk);
        went.Add(chunk);
        Resident--;
    }

    private void Evict(VoxelChunkIdentity chunk)
    {
        batch.Evict(chunk);
        // Its colliders stand until the session has taken it in.
        gone.Add((chunk, ulong.MaxValue));
    }

    private bool AskAgain(Column column, Span span)
    {
        bool underWay = Supersede(column, span);
        span = span.With(column.Done);
        if (span.IsEmpty) return underWay;
        column.Again = column.Again.And(span);
        if (column.Out is null) sooner.Enqueue(column);
        return true;
    }

    /// <summary>Has what is being made of these chunks not used, and made again after it.</summary>
    private static bool Supersede(Column column, Span span)
    {
        if (column.Out is not { } work) return false;
        Span late = span.With(work.Counts).And(span.With(work.Again));
        if (late.IsEmpty) return false;
        work.Late = work.Late.And(late);
        column.Again = column.Again.And(late);
        return true;
    }

    private void Edited(VoxelChunkIdentity chunk)
    {
        columns.TryGetValue((chunk.X, chunk.Z), out Column? column);
        if (column is not null) Supersede(column, new(chunk.Y, chunk.Y));
        if (column is not null && column.Find(chunk.Y) is >= 0 and int held)
        {
            if (!column.Chunks[held].Air) return;
            // It was to go. With the edit it may hold something, so it is made once more and stands until then.
            column.Chunks[held] = column.Chunks[held] with { Air = false };
            AskAgain(column, new(chunk.Y, chunk.Y));
            return;
        }
        // Voxels set in air made a chunk there.
        if (!voxels.ReadChunk(new(session, chunk)).Present) return;
        if (column is null || !column.Kept.Has(chunk.Y)) strays.Add(chunk);
        else Hold(column, chunk.Y, voxels.ReadScene(new(session)).SourceRevision, cameByEdit);
    }

    private void Fail(Work work)
    {
        if (!work.Abandoned)
        {
            Column column = work.Column;
            column.Out = null;
            column.Again = column.Again.And(work.Again).With(column.Done);
            if (IsOver(column)) columns.Remove((column.X, column.Z));
            else sooner.Enqueue(column);
        }
        Release(work);
    }

    private Work Rent(Column column, Span range, Span again)
    {
        if (!idleWork.TryPop(out Work? work)) work = new();
        (work.Column, work.Range, work.Counts, work.Again, work.Late) = (column, range, range, again, Span.None);
        (work.Abandoned, work.Next) = (false, 0);
        return work;
    }

    private void Release(Work work)
    {
        lock (idleSamples)
            foreach (VoxelChunkSamples chunk in work.Chunks) idleSamples.Push(chunk);
        work.Chunks.Clear();
        work.Column = null!;
        idleWork.Push(work);
    }
}
