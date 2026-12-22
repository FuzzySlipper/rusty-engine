using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.Numerics;
using System.Runtime.ExceptionServices;
using System.Threading;
using Rusty.Engine.NativeProduct;

namespace Rusty.Engine.Heightfields;

/// <summary>
/// Fills one heightfield tile's samples. Called on worker threads, several tiles at once, so it
/// reads only product-owned data the product will not change under it (its recipe, its world
/// map) and calls no Engine service.
/// </summary>
public interface IHeightfieldSampler
{
    void Sample(HeightfieldTileRequest tile, HeightfieldTileSamples samples);
}

/// <summary>
/// One tile's samples as an <see cref="IHeightfieldSampler"/> fills them: a height at every
/// vertex and one more each side (NaN where there is no surface), and optionally at every vertex
/// a linear colour or terrain layer weights, and a material index. On a heightfield with a water
/// channel, optionally a water height laid out as the heights, and water data at every vertex.
/// </summary>
public sealed class HeightfieldTileSamples
{
    private readonly int heightSide;
    private readonly int side;

    internal HeightfieldTileSamples(HeightfieldTileRequest tile)
    {
        Tile = tile;
        heightSide = tile.HeightSide;
        side = tile.Side;
        Heights = new float[heightSide * heightSide];
    }

    public HeightfieldTileRequest Tile { get; }

    /// <summary>Heights, <c>HeightSide</c>² from vertex (−1, −1), x fastest.</summary>
    public float[] Heights { get; }

    /// <summary>Linear RGBA colours, <c>Side</c>² from vertex (0, 0), x fastest; null for none.</summary>
    public Color[]? Colors { get; private set; }

    /// <summary>How many layers a terrain layer material has at most, and so how many weights each vertex has.</summary>
    public const int MaxTerrainLayers = 32;

    /// <summary>
    /// Terrain layer weights, 0 to 1, <see cref="MaxTerrainLayers"/> a vertex (one for each of a terrain layer
    /// material's layers, in order), <c>Side</c>² vertices from (0, 0), x fastest; null for none. The Engine keeps the
    /// 16 layers a tile weighs most and draws the four heaviest at each pixel.
    /// </summary>
    public float[]? LayerWeights { get; private set; }

    /// <summary>Material indices; null for index 0 everywhere.</summary>
    public uint[]? Materials { get; private set; }

    /// <summary>
    /// Water heights, laid out as <see cref="Heights"/> (NaN where dry); null until one is set. A cell draws water where its
    /// ground draws and all four corners have a water height, cut where the ground rises through it.
    /// </summary>
    public float[]? WaterHeights { get; private set; }

    /// <summary>
    /// Water data, <c>Side</c>² from vertex (0, 0), x fastest; null for none. The water material's shade stage reads it as
    /// <c>Surface.product_data</c>.
    /// </summary>
    public Vector4[]? WaterData { get; private set; }

    /// <summary>The height at vertex (i, j), −1 to <c>TileCells + 1</c>.</summary>
    public void SetHeight(int i, int j, float height) => Heights[((j + 1) * heightSide) + i + 1] = height;

    public float Height(int i, int j) => Heights[((j + 1) * heightSide) + i + 1];

    /// <summary>The linear colour at vertex (i, j), 0 to <c>TileCells</c>.</summary>
    public void SetColor(int i, int j, Color color) => (Colors ??= new Color[side * side])[(j * side) + i] = color;

    /// <summary>Layer <paramref name="layer"/>'s weight, 0 to 1, at vertex (i, j), 0 to <c>TileCells</c>.</summary>
    public void SetLayerWeight(int i, int j, int layer, float weight)
    {
        if ((uint)layer >= MaxTerrainLayers)
        {
            throw new ArgumentOutOfRangeException(nameof(layer), layer, "a terrain layer is 0 to 31");
        }
        (LayerWeights ??= new float[side * side * MaxTerrainLayers])[((((j * side) + i) * MaxTerrainLayers)) + layer] = weight;
    }

    /// <summary>Layers 0 to 3's weights at vertex (i, j), 0 to <c>TileCells</c>.</summary>
    public void SetLayerWeights(int i, int j, Vector4 weights)
    {
        SetLayerWeight(i, j, 0, weights.X);
        SetLayerWeight(i, j, 1, weights.Y);
        SetLayerWeight(i, j, 2, weights.Z);
        SetLayerWeight(i, j, 3, weights.W);
    }

    /// <summary>The material index at vertex (i, j), 0 to <c>TileCells</c>.</summary>
    public void SetMaterial(int i, int j, uint material) => (Materials ??= new uint[side * side])[(j * side) + i] = material;

    /// <summary>
    /// The water's level at vertex (i, j), −1 to <c>TileCells + 1</c>; NaN or unset: dry. Carry the level one vertex over
    /// the bank, so the ground cuts the waterline.
    /// </summary>
    public void SetWaterHeight(int i, int j, float level)
    {
        if (WaterHeights is null)
        {
            WaterHeights = new float[heightSide * heightSide];
            Array.Fill(WaterHeights, float.NaN);
        }
        WaterHeights[((j + 1) * heightSide) + i + 1] = level;
    }

    /// <summary>The water's level at vertex (i, j); NaN where dry.</summary>
    public float WaterHeight(int i, int j) => WaterHeights is null ? float.NaN : WaterHeights[((j + 1) * heightSide) + i + 1];

    /// <summary>The water data at vertex (i, j), 0 to <c>TileCells</c>: <c>Surface.product_data</c> in the water's shade stage.</summary>
    public void SetWaterData(int i, int j, Vector4 data) => (WaterData ??= new Vector4[side * side])[(j * side) + i] = data;
}

/// <summary>
/// Streams a heightfield's tiles: each <see cref="TileStreamer.Update"/> reads the tiles the Engine asks for,
/// samples new ones with the product's <see cref="IHeightfieldSampler"/> on the thread pool, and
/// commits at most <c>commitsPerUpdate</c> finished ones. Call <see cref="TileStreamer.Update"/> from the
/// product's update; every Engine call happens there. Samples the Engine no longer wants (the
/// tile was invalidated or left the rings) are ignored when committed.
/// </summary>
public sealed class HeightfieldStreamer : TileStreamer
{
    private readonly IHeightfieldService heightfields;
    private readonly Heightfield heightfield;

    /// <param name="commitsPerUpdate">The most tiles committed an update: each costs its copy and,
    /// as the call finishes, its share of the Engine's parallel meshing.</param>
    /// <param name="maxInFlight">The most tiles sampled at once; 0 for twice the processors.</param>
    public HeightfieldStreamer(IHeightfieldService heightfields, Heightfield heightfield, IHeightfieldSampler sampler,
        int commitsPerUpdate = 8, int maxInFlight = 0)
        : base(sampler, commitsPerUpdate, maxInFlight)
    {
        this.heightfields = heightfields ?? throw new ArgumentNullException(nameof(heightfields));
        this.heightfield = heightfield ?? throw new ArgumentNullException(nameof(heightfield));
    }

    private protected override bool Commit(HeightfieldTileSamples samples)
    {
        HeightfieldTileRequest tile = samples.Tile;
        return heightfields.CommitTile(new HeightfieldTileCommit(heightfield, tile.Ring, tile.X,
            tile.Z, tile.Revision, samples.Heights, samples.Colors ?? ReadOnlyMemory<Color>.Empty,
            samples.LayerWeights ?? ReadOnlyMemory<float>.Empty, samples.Materials ?? ReadOnlyMemory<uint>.Empty,
            samples.WaterHeights ?? ReadOnlyMemory<float>.Empty, samples.WaterData ?? ReadOnlyMemory<Vector4>.Empty))
            .Accepted;
    }

    private protected override ReadOnlyMemory<HeightfieldTileRequest> Read(uint maxRequests) =>
        heightfields.ReadRequests(new HeightfieldRequestsRequest(heightfield, maxRequests));
}

/// <summary>
/// Streams a heightfield collider's tiles as <see cref="HeightfieldStreamer"/> does a drawn
/// heightfield's, taking only the heights its sampler fills. Call <see cref="TileStreamer.Update"/>
/// from the product's update.
/// </summary>
public sealed class HeightfieldColliderStreamer : TileStreamer
{
    private readonly ISpatialService spatial;
    private readonly HeightfieldCollider collider;

    /// <param name="commitsPerUpdate">The most tiles committed an update.</param>
    /// <param name="maxInFlight">The most tiles sampled at once; 0 for twice the processors.</param>
    public HeightfieldColliderStreamer(ISpatialService spatial, HeightfieldCollider collider, IHeightfieldSampler sampler,
        int commitsPerUpdate = 8, int maxInFlight = 0)
        : base(sampler, commitsPerUpdate, maxInFlight)
    {
        this.spatial = spatial ?? throw new ArgumentNullException(nameof(spatial));
        this.collider = collider ?? throw new ArgumentNullException(nameof(collider));
    }

    private protected override bool Commit(HeightfieldTileSamples samples)
    {
        HeightfieldTileRequest tile = samples.Tile;
        return spatial.CommitHeightfieldColliderTile(new HeightfieldColliderTileCommit(collider, tile.X, tile.Z,
            tile.Revision, samples.Heights)).Accepted;
    }

    private protected override ReadOnlyMemory<HeightfieldTileRequest> Read(uint maxRequests) =>
        spatial.ReadHeightfieldColliderRequests(new HeightfieldColliderRequestsRequest(collider, maxRequests));
}

/// <summary>What sampling tiles on the thread pool shares between a drawn heightfield and a collider.</summary>
public abstract class TileStreamer : IDisposable
{
    private readonly IHeightfieldSampler sampler;
    private readonly int commitsPerUpdate;
    private readonly int maxInFlight;
    private readonly HashSet<(uint Ring, long X, long Z, uint Revision)> inFlight = [];
    private readonly ConcurrentQueue<HeightfieldTileSamples> finished = new();
    private readonly ConcurrentQueue<(HeightfieldTileRequest Tile, ExceptionDispatchInfo Failure)> failed = new();
    private readonly CancellationTokenSource stopping = new();
    private long sampleTicks;

    private protected TileStreamer(IHeightfieldSampler sampler, int commitsPerUpdate, int maxInFlight)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(commitsPerUpdate);
        ArgumentOutOfRangeException.ThrowIfNegative(maxInFlight);
        this.sampler = sampler ?? throw new ArgumentNullException(nameof(sampler));
        this.commitsPerUpdate = commitsPerUpdate;
        this.maxInFlight = maxInFlight == 0 ? Environment.ProcessorCount * 2 : maxInFlight;
    }

    /// <summary>Tiles being sampled now.</summary>
    public int InFlight => inFlight.Count;

    /// <summary>Tiles the Engine took, and committed tiles it no longer wanted.</summary>
    public long Committed { get; private set; }

    public long Ignored { get; private set; }

    /// <summary>Time the sampler has taken, summed over tiles (they sample in parallel).</summary>
    public double SampleMilliseconds => Stopwatch.GetElapsedTime(0, Interlocked.Read(ref sampleTicks)).TotalMilliseconds;

    private protected abstract bool Commit(HeightfieldTileSamples samples);

    private protected abstract ReadOnlyMemory<HeightfieldTileRequest> Read(uint maxRequests);

    /// <summary>
    /// Commit finished tiles and start sampling new ones. A sampler that threw on a worker throws
    /// here, and its tile is asked for again.
    /// </summary>
    public void Update()
    {
        if (failed.TryDequeue(out var failure))
        {
            HeightfieldTileRequest tile = failure.Tile;
            inFlight.Remove((tile.Ring, tile.X, tile.Z, tile.Revision));
            EngineWorker.Rethrow(failure.Failure);
        }

        for (int committed = 0; committed < commitsPerUpdate && finished.TryDequeue(out HeightfieldTileSamples? samples); committed++)
        {
            HeightfieldTileRequest tile = samples.Tile;
            inFlight.Remove((tile.Ring, tile.X, tile.Z, tile.Revision));
            if (Commit(samples)) Committed++;
            else Ignored++;
        }

        int free = maxInFlight - inFlight.Count;
        if (free <= 0) return;
        ReadOnlyMemory<HeightfieldTileRequest> requests = Read((uint)(maxInFlight * 2));
        foreach (HeightfieldTileRequest tile in requests.Span)
        {
            if (free == 0) break;
            if (!inFlight.Add((tile.Ring, tile.X, tile.Z, tile.Revision))) continue;
            free--;
            CancellationToken token = stopping.Token;
            // On Windows a tile samples below normal priority, so a game start whose tiles fill every core leaves
            // the update, the window and the product's own pool work their cores.
            EngineWorker.Run(sampler, belowNormal: true, () =>
            {
                long started = Stopwatch.GetTimestamp();
                HeightfieldTileSamples samples = new(tile);
                try
                {
                    sampler.Sample(tile, samples);
                }
                catch (Exception exception)
                {
                    failed.Enqueue((tile, ExceptionDispatchInfo.Capture(exception)));
                    return;
                }

                Interlocked.Add(ref sampleTicks, Stopwatch.GetTimestamp() - started);
                if (!token.IsCancellationRequested) finished.Enqueue(samples);
            }, token);
        }
    }

    /// <summary>Stops sampling: tiles being sampled finish on their workers and are dropped.</summary>
    public void Dispose()
    {
        stopping.Cancel();
        finished.Clear();
        inFlight.Clear();
    }
}
