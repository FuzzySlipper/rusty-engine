using System.Diagnostics;
using System.Globalization;
using System.Numerics;
using System.Text;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpVoxelEditCost;

/// <summary>
/// Times voxel edits in a populated scene: the dual-contoured landscape of 16 × 3 × 16 chunks
/// of 16³ one-metre voxels drawn with level of detail, edited by 1, 50 and 256 cells in one
/// chunk, 256 cells across 16 chunks, and two one-cell edits before one refresh. Each case
/// reports <c>ApplyEdits</c> and <c>RefreshScene</c> times with the Engine's breakdown.
/// It also streams: each update admits 8 chunks ahead of the landscape and evicts 8 behind it
/// in one deferred <c>ApplyResidency</c>, then refreshes, the camera moving with the stream.
/// The density cases shoot at <see cref="DensityWorld"/>'s walls instead.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const float VoxelSize = 1;
    private const int ChunkSize = 16;
    private const int ChunksAcross = 16, ChunksHigh = 3;
    private const uint GroundSlot = 1, RockSlot = 2;
    // Ground covers the top few voxels; rock lies below.
    private const double GroundDepth = 3;
    private const float MinimumDensity = 0.001f;
    // The terrain: a base height with a ridge along x, valleys along z and a diagonal ripple.
    private const double BaseHeight = 22, RidgeHeight = 9, RidgeFrequency = .045;
    private const double ValleyDepth = 7, ValleyFrequency = .06, RippleHeight = 3, RippleFrequency = .11;
    // Voxels are sampled at their centres.
    private const double CellCentre = .5;
    private const double CoarseDistance = 64;
    private const double FieldOfView = 60, NearClip = .1, FarClip = 600;
    private static readonly Vector3 Eye = new(10, 46, 10), Target = new(200, 18, 200);
    // The edited chunk column, within the coarse distance of the camera, and the first
    // column of the 4 × 4 block the spread case edits.
    private const int EditedChunkX = 2, EditedChunkZ = 2, SpreadChunkX = 1, SpreadChunkZ = 1, SpreadChunks = 4;
    // The one- and fifty-cell cases stay this far from the chunk's sides.
    private const int Inset = 4;
    private const int FewCells = 50, ManyCells = 256;
    private const int DefaultRepeats = 9;
    // The stream: chunks admitted and evicted each update, and how many updates by default.
    private const int StreamChunksPerUpdate = 8, DefaultStreamUpdates = 600;
    private const int ChunkVolume = ChunkSize * ChunkSize * ChunkSize;
    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    private readonly Material ground, rock;
    private readonly Camera camera;
    private VoxelScenePresentation? presentation;
    private double admissionMs, projectionMs;
    // Each repeat sets the cells to the other material, so every edit changes them.
    private bool rockNext = true;
    // The density cases: batches by default, shots of sustained fire in one batch, and how far
    // shots scatter over the wall, in voxels.
    private const int DefaultShots = 60, SustainedShots = 10, RandomSeed = 12177;
    private const float SmallScatter = 6, CraterScatter = 5, SustainedScatter = 22, SeamScatter = 1;
    private const float SmallHit = 1, MediumHit = 2, LargeHit = 3, Blast = 14;
    // Beside and above the wall the shots land in, looking along it.
    private static readonly Vector3 DensityEye = new(8.6f, 2.3f, 11), DensityTarget = new(6.5f, 1.7f, 10);
    private DensityMaterials? densityMaterials;
    private DensityWorld? densityWorld;
    // The stream's queues, the first column it has not queued, its updates left and its samples.
    private readonly Queue<VoxelChunkIdentity> streamIn = new(), streamOut = new();
    private long nextStreamColumn = ChunksAcross;
    private int streamUpdatesLeft;
    private readonly List<StreamSample> streamSamples = [];

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        session = engine.Spatial.CreateSession(new(VoxelSize, ChunkSize, VoxelSurfaceMode.DualContouring));
        ground = CreateMaterial(new Color(.38f, .55f, .27f, 1));
        rock = CreateMaterial(new Color(.48f, .46f, .43f, 1));
        camera = engine.CameraView.CreateCamera(Descriptor(Eye, Target));
        engine.CameraView.SetActiveCamera(camera);
    }

    public void Start()
    {
        long started = Stopwatch.GetTimestamp();
        Admit();
        admissionMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        started = Stopwatch.GetTimestamp();
        presentation = engine.VoxelScenePresentation.ProjectScene(new(session,
            new VoxelSceneMaterialBinding[] { new(GroundSlot, ground), new(RockSlot, rock) }));
        projectionMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        engine.VoxelScenePresentation.SetLevelOfDetail(new(presentation, CoarseDistance));
    }

    /// <summary>The terrain height in metres at a column.</summary>
    private static double Height(double x, double z) =>
        BaseHeight + RidgeHeight * Math.Sin(x * RidgeFrequency) + ValleyDepth * Math.Cos(z * ValleyFrequency)
        + RippleHeight * Math.Sin((x - z) * RippleFrequency);

    private void Admit()
    {
        List<VoxelChunkIdentity> chunks = [];
        for (long cz = 0; cz < ChunksAcross; cz++)
        for (long cy = 0; cy < ChunksHigh; cy++)
        for (long cx = 0; cx < ChunksAcross; cx++)
            chunks.Add(new(cx, cy, cz));
        engine.Voxel.ApplyResidency(Residency(chunks, [], deferred: false));
    }

    /// <summary>A residency transaction admitting the landscape's chunks and evicting others.</summary>
    private VoxelResidencyTransaction Residency(IReadOnlyList<VoxelChunkIdentity> admitted, IReadOnlyList<VoxelChunkIdentity> evicted, bool deferred)
    {
        List<VoxelResidencyOperation> operations = [];
        uint[] materials = new uint[admitted.Count * ChunkVolume];
        float[] densities = new float[materials.Length];
        int next = 0;
        foreach (VoxelChunkIdentity chunk in admitted)
        {
            uint offset = (uint)next;
            // X-fastest, then Y, then Z: the Engine's dense payload order.
            for (long z = 0; z < ChunkSize; z++)
            for (long y = 0; y < ChunkSize; y++)
            for (long x = 0; x < ChunkSize; x++)
            {
                double worldX = (chunk.X * ChunkSize + x + CellCentre) * VoxelSize, worldZ = (chunk.Z * ChunkSize + z + CellCentre) * VoxelSize;
                double worldY = (chunk.Y * ChunkSize + y + CellCentre) * VoxelSize;
                float distance = (float)((worldY - Height(worldX, worldZ)) / VoxelSize);
                bool solid = distance < 0;
                materials[next] = !solid ? 0 : distance > -GroundDepth ? GroundSlot : RockSlot;
                densities[next] = solid ? Math.Min(distance, -MinimumDensity) : Math.Max(distance, MinimumDensity);
                next++;
            }
            operations.Add(new(VoxelResidencyOperationKind.Admit, chunk, offset, ChunkVolume, offset, ChunkVolume));
        }
        foreach (VoxelChunkIdentity chunk in evicted)
            operations.Add(new(VoxelResidencyOperationKind.Evict, chunk, 0, 0));
        return new(ReadOnlyMemory<uint>.Empty, session, operations.ToArray(), materials, densities, deferred);
    }

    /// <summary>
    /// The top solid cell of a column, kept within the vertical chunk the surface crosses at the
    /// chunk column's centre, so every cell of a case lies in the chunks it names.
    /// </summary>
    private static VoxelAddress SurfaceCell(int chunkX, int chunkZ, int localX, int localZ)
    {
        long x = chunkX * ChunkSize + localX, z = chunkZ * ChunkSize + localZ;
        double centre = Height((chunkX + CellCentre) * ChunkSize, (chunkZ + CellCentre) * ChunkSize);
        long chunkY = Math.Clamp((long)Math.Floor(centre / ChunkSize), 0, ChunksHigh - 1);
        long top = (long)Math.Floor(Height(x + CellCentre, z + CellCentre) - CellCentre);
        return new(x, Math.Clamp(top, chunkY * ChunkSize, chunkY * ChunkSize + ChunkSize - 1), z);
    }

    private static VoxelAddress[] OneCell() => [SurfaceCell(EditedChunkX, EditedChunkZ, ChunkSize / 2, ChunkSize / 2)];

    private static VoxelAddress[] FewInOneChunk()
    {
        int across = ChunkSize - 2 * Inset;
        return Enumerable.Range(0, FewCells)
            .Select(index => SurfaceCell(EditedChunkX, EditedChunkZ, Inset + index % across, Inset + index / across))
            .ToArray();
    }

    private static VoxelAddress[] ManyInOneChunk() => Enumerable.Range(0, ManyCells)
        .Select(index => SurfaceCell(EditedChunkX, EditedChunkZ, index % ChunkSize, index / ChunkSize))
        .ToArray();

    private static VoxelAddress[] ManyAcrossChunks()
    {
        int perChunk = ManyCells / (SpreadChunks * SpreadChunks), side = (int)Math.Sqrt(perChunk);
        return Enumerable.Range(0, ManyCells)
            .Select(index =>
            {
                int chunk = index / perChunk, cell = index % perChunk;
                return SurfaceCell(SpreadChunkX + chunk % SpreadChunks, SpreadChunkZ + chunk / SpreadChunks,
                    Inset + cell % side, Inset + cell / side);
            })
            .ToArray();
    }

    private static VoxelAddress[] SecondCell() => [SurfaceCell(EditedChunkX + 1, EditedChunkZ + 1, ChunkSize / 2, ChunkSize / 2)];

    private sealed record EditCase(string Name, VoxelAddress[][] Batches);

    private static IReadOnlyList<EditCase> Cases() =>
    [
        new("1 cell", [OneCell()]),
        new("50 cells, one chunk", [FewInOneChunk()]),
        new("256 cells, one chunk", [ManyInOneChunk()]),
        new("256 cells, 16 chunks", [ManyAcrossChunks()]),
        new("1 cell twice, one refresh", [OneCell(), SecondCell()]),
    ];

    private sealed record Sample(double ApplyMs, double RefreshMs, VoxelEditReceipt Receipt, VoxelScenePresentationReadout Readout);

    private Sample Run(EditCase edit)
    {
        uint slot = rockNext ? RockSlot : GroundSlot;
        rockNext = !rockNext;
        VoxelEditReceipt receipt = default;
        long started = Stopwatch.GetTimestamp();
        foreach (VoxelAddress[] batch in edit.Batches)
        {
            VoxelEdit[] edits = batch.Select(address => new VoxelEdit(VoxelEditKind.Set, address, slot)).ToArray();
            receipt = engine.Voxel.ApplyEdits(new VoxelEditTransaction(session, edits));
        }
        double applyMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        started = Stopwatch.GetTimestamp();
        VoxelScenePresentationReadout readout = engine.VoxelScenePresentation.RefreshScene(presentation!);
        double refreshMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        return new(applyMs, refreshMs, receipt, readout);
    }

    private static double Median(IEnumerable<double> values)
    {
        double[] sorted = values.Order().ToArray();
        return sorted.Length % 2 == 1 ? sorted[sorted.Length / 2] : (sorted[sorted.Length / 2 - 1] + sorted[sorted.Length / 2]) / 2;
    }

    [DebugCommand("edits.run", Description = "Runs each edit case the given number of times and reports median and worst ApplyEdits and RefreshScene milliseconds with the Engine's breakdown of the last run.")]
    public string RunCases(int repeats = DefaultRepeats)
    {
        if (repeats < 1) throw new ArgumentOutOfRangeException(nameof(repeats));
        StringBuilder report = new(Inspect());
        foreach (EditCase edit in Cases())
        {
            Sample[] samples = Enumerable.Range(0, repeats).Select(_ => Run(edit)).ToArray();
            Sample last = samples[^1];
            report.AppendLine().Append(CultureInfo.InvariantCulture,
                $"{edit.Name}: cells={edit.Batches.Sum(batch => batch.Length)} " +
                $"applyMs median={Median(samples.Select(sample => sample.ApplyMs)):F2} max={samples.Max(sample => sample.ApplyMs):F2} " +
                $"refreshMs median={Median(samples.Select(sample => sample.RefreshMs)):F2} max={samples.Max(sample => sample.RefreshMs):F2} | " +
                $"rebuiltChunks={last.Receipt.RebuiltMeshChunks} meshUs={last.Receipt.MeshMicroseconds} " +
                $"colliderUs={last.Receipt.ColliderMicroseconds} settleUs={last.Receipt.SettleMicroseconds} | " +
                $"everyChunk={last.Readout.ProjectedEveryChunk} projected={last.Readout.ProjectedChunkCount} " +
                $"published={last.Readout.PublishedMeshCount} " +
                $"coarsePlanned={last.Readout.CoarsePlannedCount} " +
                $"projectionUs={last.Readout.ProjectionMicroseconds}");
        }
        return report.ToString();
    }

    /// <summary>Points about a place in voxels, the same sequence every run.</summary>
    private static Func<Vector3> Scatter(Vector3 center, float spread)
    {
        Random random = new(RandomSeed);
        float Offset(float extent) => (random.NextSingle() - .5f) * extent;
        return () => center + new Vector3(Offset(1), Offset(spread), Offset(spread));
    }

    /// <summary>A case's batches in order; those not timed set the next one up.</summary>
    private static IEnumerable<(string Name, IEnumerable<(bool Timed, VoxelDensityEdit[] Edits)> Batches)> DensityCases(int batches)
    {
        IEnumerable<(bool, VoxelDensityEdit[])> Shots(Vector3 center, float spread, float radius, int shots = 1)
        {
            Func<Vector3> next = Scatter(center, spread);
            for (int batch = 0; batch < batches; batch++)
                yield return (true, Enumerable.Range(0, shots).SelectMany(_ => DensityWorld.Shot(next(), radius)).ToArray());
        }

        IEnumerable<(bool, VoxelDensityEdit[])> Refills()
        {
            for (int batch = 0; batch < batches; batch++)
            {
                yield return (false, DensityWorld.Shot(DensityWorld.Wall, LargeHit));
                yield return (true, [DensityWorld.Fill(DensityWorld.Wall, LargeHit)]);
            }
        }

        IEnumerable<(bool, VoxelDensityEdit[])> Paints()
        {
            for (int batch = 0; batch < batches; batch++)
                yield return (true, [DensityWorld.Paint(DensityWorld.Wall, LargeHit, scorch: batch % 2 == 0)]);
        }

        IEnumerable<(bool, VoxelDensityEdit[])> Blasts()
        {
            for (int batch = 0; batch < batches; batch++)
            {
                yield return (true, DensityWorld.Shot(DensityWorld.ChunkCorner, Blast));
                yield return (false, [DensityWorld.Fill(DensityWorld.ChunkCorner, Blast)]);
            }
        }

        yield return ("hit r1", Shots(DensityWorld.Wall, SmallScatter, SmallHit));
        yield return ("hit r2", Shots(DensityWorld.Wall, SustainedScatter, MediumHit));
        yield return ("hit r3", Shots(DensityWorld.Wall, SustainedScatter, LargeHit));
        yield return ("crater, same place", Shots(DensityWorld.Wall, CraterScatter, MediumHit));
        yield return ("chunk corner r2", Shots(DensityWorld.ChunkCorner, SeamScatter, MediumHit));
        yield return ("floor seam r3", Shots(DensityWorld.FloorSeam, SeamScatter, LargeHit));
        yield return ("sustained, 10 shots", Shots(DensityWorld.Wall, SustainedScatter, MediumHit, SustainedShots));
        yield return ("refill r3", Refills());
        yield return ("paint r3", Paints());
        yield return ("blast r14", Blasts());
    }

    /// <summary>The density cases' rooms as admitted, with the camera on the wall they shoot at.</summary>
    private DensityWorld FreshDensityWorld()
    {
        densityMaterials ??= new(engine);
        densityWorld?.Dispose();
        densityWorld = new(engine, densityMaterials);
        engine.CameraView.UpdateCamera(new(camera, Descriptor(DensityEye, DensityTarget)));
        return densityWorld;
    }

    [DebugCommand("density.run", Description = "Runs each density case the given number of batches, each case in freshly admitted rooms, and reports median and 95th percentile ApplyDensityEdits and RefreshScene milliseconds with the Engine's meshing and projection.")]
    public string RunDensityCases(int batches = DefaultShots)
    {
        if (batches < 1) throw new ArgumentOutOfRangeException(nameof(batches));
        StringBuilder report = new();
        foreach ((string name, var steps) in DensityCases(batches))
        {
            DensityWorld world = FreshDensityWorld();
            List<DensitySample> samples = [];
            foreach ((bool timed, VoxelDensityEdit[] edits) in steps)
            {
                DensitySample sample = world.Apply(edits);
                // A shot into a crater deeper than itself may change nothing.
                if (timed && sample.Receipt.Status == VoxelEditStatus.Accepted) samples.Add(sample);
            }
            if (samples.Count == 0) continue;
            string Phase(string label, Func<DensitySample, double> value) => FormattableString.Invariant(
                $" {label} median={Median(samples.Select(value)):F2} p95={Percentile(samples.Select(value), .95):F2}");
            report.Append(CultureInfo.InvariantCulture, $"{name}: batches={samples.Count}")
                .Append(Phase("wallMs", sample => sample.WallMs))
                .Append(Phase("applyMs", sample => sample.ApplyMs))
                .Append(Phase("refreshMs", sample => sample.RefreshMs))
                .Append(Phase("meshMs", sample => sample.Receipt.MeshMicroseconds / 1000d))
                .Append(CultureInfo.InvariantCulture,
                    $" changed={Median(samples.Select(sample => (double)sample.Receipt.ChangedVoxels)):F0}" +
                    $" rebuiltChunks={samples.Max(sample => sample.Receipt.RebuiltMeshChunks)}" +
                    $" published={samples.Max(sample => sample.Readout.PublishedMeshCount)}")
                .AppendLine();
        }
        return report.ToString();
    }

    [DebugCommand("density.shoot", Description = "Fires this many shots of a radius in voxels over the wall in view, one batch each, into freshly admitted rooms.")]
    public string Shoot(int shots = SustainedShots, float radius = MediumHit)
    {
        DensityWorld world = FreshDensityWorld();
        Func<Vector3> next = Scatter(DensityWorld.Wall, SustainedScatter);
        double worst = 0;
        for (int shot = 0; shot < shots; shot++) worst = Math.Max(worst, world.Apply(DensityWorld.Shot(next(), radius)).WallMs);
        return FormattableString.Invariant($"{shots} shots of {radius} voxels, worst {worst:F2} ms");
    }

    private sealed record StreamSample(double ApplyMs, double RefreshMs, VoxelResidencyReceipt Receipt, VoxelScenePresentationReadout Readout);

    [DebugCommand("stream.start", Description = "Streams for the given number of updates: each admits 8 chunks ahead of the landscape and evicts 8 behind it in one deferred ApplyResidency, then refreshes.")]
    public string StartStream(int updates = DefaultStreamUpdates)
    {
        if (updates < 1) throw new ArgumentOutOfRangeException(nameof(updates));
        streamSamples.Clear();
        streamUpdatesLeft = updates;
        return FormattableString.Invariant($"streaming for {updates} updates");
    }

    /// <summary>One update of the stream: the next 8 chunks in, the 8 a column behind out, then a refresh.</summary>
    private void Stream()
    {
        if (streamIn.Count < StreamChunksPerUpdate)
        {
            // A column is the chunks of one x across the landscape's depth and height.
            for (long cz = 0; cz < ChunksAcross; cz++)
            for (long cy = 0; cy < ChunksHigh; cy++)
            {
                streamIn.Enqueue(new(nextStreamColumn, cy, cz));
                streamOut.Enqueue(new(nextStreamColumn - ChunksAcross, cy, cz));
            }
            nextStreamColumn++;
            // The camera keeps its place over the moving landscape.
            Vector3 moved = new((nextStreamColumn - ChunksAcross) * ChunkSize * VoxelSize, 0, 0);
            engine.CameraView.UpdateCamera(new(camera, Descriptor(Eye + moved, Target + moved)));
        }
        VoxelChunkIdentity[] admitted = Take(streamIn), evicted = Take(streamOut);
        VoxelResidencyTransaction transaction = Residency(admitted, evicted, deferred: true);
        long started = Stopwatch.GetTimestamp();
        VoxelResidencyReceipt receipt = engine.Voxel.ApplyResidency(transaction);
        double applyMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        started = Stopwatch.GetTimestamp();
        VoxelScenePresentationReadout readout = engine.VoxelScenePresentation.RefreshScene(presentation!);
        double refreshMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        streamSamples.Add(new(applyMs, refreshMs, receipt, readout));

        static VoxelChunkIdentity[] Take(Queue<VoxelChunkIdentity> queue) =>
            Enumerable.Range(0, Math.Min(StreamChunksPerUpdate, queue.Count)).Select(_ => queue.Dequeue()).ToArray();
    }

    private static double Percentile(IEnumerable<double> values, double fraction)
    {
        double[] sorted = values.Order().ToArray();
        return sorted[Math.Min(sorted.Length - 1, (int)(sorted.Length * fraction))];
    }

    [DebugCommand("stream.report", Description = "Reports the stream's ApplyResidency and RefreshScene milliseconds (median, 95th percentile, worst) and the median of each phase the Engine reports.")]
    public string StreamReport()
    {
        if (streamSamples.Count == 0) return "no stream samples; run stream.start";
        string Line(string name, Func<StreamSample, double> value) => FormattableString.Invariant(
            $"{name} median={Median(streamSamples.Select(value)):F2} p95={Percentile(streamSamples.Select(value), .95):F2} max={streamSamples.Max(value):F2}");
        double Phase(Func<StreamSample, ulong> value) => Median(streamSamples.Select(sample => value(sample) / 1000d));
        return string.Join(Environment.NewLine,
            FormattableString.Invariant($"updates={streamSamples.Count} left={streamUpdatesLeft} chunks={streamSamples[^1].Readout.ChunkCount} coarse={streamSamples[^1].Readout.CoarseChunkCount}"),
            Line("applyMs", sample => sample.ApplyMs),
            Line("refreshMs", sample => sample.RefreshMs),
            Line("applyPlusRefreshMs", sample => sample.ApplyMs + sample.RefreshMs),
            FormattableString.Invariant(
                $"phase medians ms: settle={Phase(sample => sample.Receipt.SettleMicroseconds):F2} write={Phase(sample => sample.Receipt.WriteMicroseconds):F2} ") +
            FormattableString.Invariant(
                $"rebuild={Phase(sample => sample.Receipt.RebuildMicroseconds):F2} projection={Phase(sample => sample.Readout.ProjectionMicroseconds):F2} ") +
            FormattableString.Invariant(
                $"scatter={Phase(sample => sample.Readout.ScatterMicroseconds):F2} projected={Median(streamSamples.Select(sample => (double)sample.Readout.ProjectedChunkCount)):F0} ") +
            FormattableString.Invariant(
                $"published={Median(streamSamples.Select(sample => (double)sample.Readout.PublishedMeshCount)):F0}"));
    }

    [DebugCommand("edits.inspect", Description = "Reports chunks, chunks drawn coarse, and admission and first projection milliseconds.")]
    public string Inspect()
    {
        VoxelScenePresentationReadout readout = engine.VoxelScenePresentation.RefreshScene(presentation!);
        return FormattableString.Invariant(
            $"chunks={readout.ChunkCount} coarse={readout.CoarseChunkCount} admissionMs={admissionMs:F0} projectionMs={projectionMs:F1}");
    }

    private Material CreateMaterial(Color color) => engine.Graphics.CreateMaterial(
        new MaterialRequest(color, default, 1, new Color(1, 1, 1, 1), default, 0, false));

    private static CameraDescriptor Descriptor(Vector3 eye, Vector3 target)
    {
        CameraQueries.TryLookAtPose(eye, target, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default,
            new(CameraProjectionKind.Perspective, FieldOfView, 0, NearClip, FarClip), CameraViewports.Full);
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);
    public ProductUpdateResult Update(ProductUpdate update)
    {
        if (streamUpdatesLeft > 0)
        {
            streamUpdatesLeft--;
            Stream();
        }
        return ProductUpdateResult.None;
    }
    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        densityWorld?.Dispose();
        densityMaterials?.Dispose();
        presentation?.Dispose();
        camera.Dispose();
        rock.Dispose();
        ground.Dispose();
        session.Dispose();
    }
}
