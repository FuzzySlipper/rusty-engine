using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpRockfall;

/// <summary>
/// The cliff and what has come off it. A blast says which voxels are which boulder and the Engine takes
/// each out with the surface it has; from then on a boulder is a voxel body like any other.
/// </summary>
internal sealed class Rockfall : IDisposable
{
    public const float Density = 2600;
    private const uint DustBelow = 14;
    private const float CrackWidth = 0.13f, BiteRadius = 0.45f, BlastPush = 5.5f, ShotPush = 1.6f, Reach = 200;

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation scene;
    private readonly VoxelBodyPresentation look;
    private readonly DynamicsWorld world;
    private readonly Dictionary<ulong, (VoxelBody Body, DynamicsBody Moving)> pieces = [];

    public Rockfall(IEngineContext engine, Rock rock)
    {
        this.engine = engine;
        session = engine.Spatial.CreateSession(new(Cliff.Voxel, Cliff.Chunk, VoxelSurfaceMode.DualContouring));
        Rock.Configure(engine, session);
        engine.Voxel.ApplyResidency(Cliff.Admit(session));
        scene = engine.VoxelScenePresentation.ProjectScene(new(session, rock.Bindings()));
        look = engine.VoxelBodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(rock.Bindings()) with
        {
            Drawing = VoxelBodyDrawing.Automatic,
            CornerOcclusion = Rock.Occlusion,
        });
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.BindWorldCollision(new(world, session));
    }

    public Measures Measures { get; } = new();
    public SpatialSession Session => session;

    public void Step(float seconds)
    {
        long started = Stopwatch.GetTimestamp();
        engine.Dynamics.Step(new(world, seconds, 1, default));
        Measures.Solver.Add(Since(started));
    }

    /// <summary>Follows the drawing work of the last update.</summary>
    public void Follow() => Measures.Drawing.Add(engine.VoxelBodies.ReadPresentation(look).ProjectionMicroseconds / 1000);

    /// <summary>Breaks the rock within <paramref name="radius"/> of a point into boulders some <paramref name="size"/> metres large, and throws them out.</summary>
    public string Blast(Vector3 at, float radius, float size)
    {
        List<VoxelAddress>[] boulders = Boulders(at, radius, size);
        long started = Stopwatch.GetTimestamp();
        List<VoxelBodyReference> taken = [];
        foreach (List<VoxelAddress> boulder in boulders)
            if (Take(boulder.ToArray()) is { } body) taken.Add(body);
        Changed();
        foreach (VoxelBodyReference body in taken)
        {
            Vector3 middle = Middle(body), away = Vector3.Normalize(middle - at + new Vector3(0, 0.3f, 0.9f) * radius);
            Push(body, middle + 0.3f * size * Vector3.UnitY, away * BlastPush * (0.7f + 0.6f * Cliff.Random(middle * 10)));
        }
        double took = Since(started);
        Measures.Blasts.Add(took);
        return FormattableString.Invariant($"{taken.Count} boulders of {boulders.Sum(boulder => boulder.Count)} voxels in {took:0.0} ms");
    }

    /// <summary>Takes the rock of a slanting slab out in one piece and lets it go.</summary>
    public string Slab(Vector3 at, Vector3 half)
    {
        List<VoxelAddress> voxels = [];
        foreach ((VoxelAddress address, Vector3 place) in Solid(at - half * 1.3f, at + half * 1.3f))
        {
            Vector3 from = (place - at) / half;
            float edge = 0.35f * (Cliff.Noise(place * 1.1f) - 0.5f);
            if (MathF.Max(MathF.Abs(from.X + 0.25f * from.Y), MathF.Max(MathF.Abs(from.Y), MathF.Abs(from.Z))) + edge < 1) voxels.Add(address);
        }
        long started = Stopwatch.GetTimestamp();
        if (Take(voxels.ToArray()) is not { } body) return "no rock there";
        Changed();
        Push(body, Middle(body) + half.Y * Vector3.UnitY, new Vector3(0, 0, 1.4f));
        return FormattableString.Invariant($"{voxels.Count} voxels in {Since(started):0.0} ms");
    }

    /// <summary>What is fired from the eye: it bites a boulder and cracks it through, or bites the cliff.</summary>
    public string Shoot(Vector3 eye, Vector3 forward)
    {
        DynamicsRayHit hit = engine.Dynamics.CastRay(new(world, eye, forward, Reach));
        SpatialHit cliff = engine.Spatial.PickVoxel(new(session, eye, forward, hit.Hit ? hit.Distance : Reach));
        if (cliff.Present)
        {
            Vector3 at = eye + forward * (float)cliff.Distance;
            engine.Voxel.ApplyDensityEdits(new(session, new[] { VoxelDensityEdit.Sphere(at, BiteRadius, VoxelDensityOperation.Subtract, (uint)Stone.Fresh) }));
            Changed();
            return "cliff";
        }
        return hit.Hit && pieces.ContainsKey(hit.VoxelBody.Value) ? Crack(hit.VoxelBody, hit.Point, forward) : "nothing";
    }

    /// <summary>Cracks a boulder through along a leaning plane.</summary>
    public string Crack(VoxelBodyReference body, Vector3 at, Vector3 forward)
    {
        Quaternion turn = Quaternion.CreateFromYawPitchRoll(
            MathF.Atan2(forward.X, forward.Z), 0.5f * Cliff.Random(at * 31) - 0.25f, 1.2f * Cliff.Random(at * 17) - 0.6f);
        long started = Stopwatch.GetTimestamp();
        VoxelBodyEditResult cut = engine.VoxelBodies.Edit(new VoxelBodyEditRequest(body, new[]
        {
            VoxelBodyBrush.Box(at, new(CrackWidth, 40, 40), turn),
            VoxelBodyBrush.Sphere(at, BiteRadius),
        }) with { RubbleBelow = DustBelow });
        VoxelBodyPiece[] loose = cut.Pieces.ToArray();
        foreach (VoxelBodyPiece piece in loose) Hold(piece.Body, engine.VoxelBodies.TakeDynamicsBody(piece.Body));
        double took = Since(started);
        Measures.Cracks.Add(took);
        Forget();
        Vector3 side = Vector3.Transform(Vector3.UnitX, turn);
        foreach (VoxelBodyReference part in loose.Select(piece => piece.Body).Append(body).Where(part => pieces.ContainsKey(part.Value)))
        {
            Vector3 middle = Middle(part);
            Push(part, middle, (Vector3.Dot(middle - at, side) > 0 ? side : -side) * ShotPush + forward);
        }
        return FormattableString.Invariant($"{cut.Before.SolidCount} voxels in {loose.Length + 1} parts in {took:0.0} ms");
    }

    /// <summary>Cracks the largest boulder through its middle.</summary>
    public string CrackLargest()
    {
        if (pieces.Count == 0) return "nothing";
        VoxelBodyReference body = pieces.Values.MaxBy(piece => engine.VoxelBodies.Read(piece.Body).State.SolidCount).Body;
        return Crack(body, Middle(body), Vector3.UnitZ);
    }

    /// <summary>Every boulder at rest becomes part of the ground it lies on.</summary>
    public string Settle()
    {
        int settled = 0, waiting = 0;
        long started = Stopwatch.GetTimestamp();
        foreach ((VoxelBody body, DynamicsBody moving) in pieces.Values.ToArray())
        {
            if (!engine.Dynamics.Read(new(moving)).Sleeping || !engine.VoxelBodies.Settle(new(body, session, DropBlocked: true)).Settled)
            {
                waiting++;
                continue;
            }
            settled++;
        }
        Forget();
        if (settled > 0) Changed();
        return FormattableString.Invariant($"{settled} settled, {waiting} still move, in {Since(started):0.0} ms");
    }

    public string Inspect()
    {
        VoxelBodyPresentationReadout drawn = engine.VoxelBodies.ReadPresentation(look);
        int asleep = pieces.Values.Count(piece => engine.Dynamics.Read(new(piece.Moving)).Sleeping);
        return $"{pieces.Count} boulders, {asleep} asleep, {drawn.MeshedCount} of {drawn.BodyCount} drawn as meshes\n{Measures}";
    }

    public void Dispose()
    {
        foreach ((VoxelBody body, _) in pieces.Values) body.Dispose();
        look.Dispose();
        world.Dispose();
        scene.Dispose();
        session.Dispose();
    }

    private static double Since(long started) => Stopwatch.GetElapsedTime(started).TotalMilliseconds;

    /// <summary>The rock round a point, each voxel with the seed it is nearest to: seeds are one to a cube of the boulders' size, moved about in it.</summary>
    private List<VoxelAddress>[] Boulders(Vector3 at, float radius, float size)
    {
        Dictionary<Vector3, List<VoxelAddress>> boulders = [];
        foreach ((VoxelAddress address, Vector3 place) in Solid(at - new Vector3(radius), at + new Vector3(radius)))
        {
            if (Vector3.Distance(place, at) > radius * (0.8f + 0.4f * Cliff.Noise(place * 0.9f))) continue;
            Vector3 cell = new(MathF.Floor(place.X / size), MathF.Floor(place.Y / size), MathF.Floor(place.Z / size)), nearest = default;
            float least = float.MaxValue;
            for (int near = 0; near < 27; near++)
            {
                Vector3 seed = cell + new Vector3(near % 3 - 1, near / 3 % 3 - 1, near / 9 - 1);
                Vector3 inside = new(Cliff.Random(seed), Cliff.Random(seed + new Vector3(101)), Cliff.Random(seed + new Vector3(211)));
                float away = Vector3.DistanceSquared(place / size, seed + inside);
                if (away < least) (least, nearest) = (away, seed);
            }
            if (!boulders.TryGetValue(nearest, out List<VoxelAddress>? voxels)) boulders[nearest] = voxels = [];
            voxels.Add(address);
        }
        return [.. boulders.Values.Where(voxels => voxels.Count >= DustBelow)];
    }

    private List<(VoxelAddress, Vector3)> Solid(Vector3 low, Vector3 high)
    {
        VoxelAddress min = Address(low);
        (uint x, uint y, uint z) = Span(high - low);
        List<(VoxelAddress, Vector3)> solid = [];
        ReadOnlySpan<VoxelDensitySample> samples = engine.Voxel.ReadDensities(new(session, min, x, y, z)).Samples.Span;
        for (int index = 0; index < samples.Length; index++)
        {
            if (samples[index].MaterialSlot == 0) continue;
            VoxelAddress address = new(min.X + index % x, min.Y + index / x % y, min.Z + index / (x * y));
            Vector3 place = new Vector3(address.X + 0.5f, address.Y + 0.5f, address.Z + 0.5f) * Cliff.Voxel;
            // The ground stays: what falls has to land on something.
            if (place.Y > 0.9f) solid.Add((address, place));
        }
        return solid;
    }

    private static VoxelAddress Address(Vector3 at) =>
        new((long)MathF.Floor(at.X / Cliff.Voxel), (long)MathF.Floor(at.Y / Cliff.Voxel), (long)MathF.Floor(at.Z / Cliff.Voxel));

    private static (uint X, uint Y, uint Z) Span(Vector3 size)
    {
        static uint Voxels(float metres) => (uint)MathF.Ceiling(metres / Cliff.Voxel) + 1;
        return (Voxels(size.X), Voxels(size.Y), Voxels(size.Z));
    }

    private VoxelBodyReference? Take(VoxelAddress[] voxels)
    {
        if (voxels.Length == 0) return null;
        long started = Stopwatch.GetTimestamp();
        VoxelBodyDetachReceipt taken = engine.VoxelBodies.Detach(new(session, voxels));
        Measures.Detaches.Add(Since(started));
        started = Stopwatch.GetTimestamp();
        VoxelBody body = engine.VoxelBodies.Take(taken.Body);
        Hold(body, engine.VoxelBodies.Bind(new(body, world, Density)));
        Measures.Binds.Add(Since(started));
        engine.VoxelBodies.Show(new(look, body));
        return body;
    }

    private void Hold(VoxelBodyReference body, DynamicsBody moving) => Hold(engine.VoxelBodies.Take(body), moving);

    private void Hold(VoxelBody body, DynamicsBody moving) => pieces[((VoxelBodyReference)body).Value] = (body, moving);

    /// <summary>Lets go of the boulders that are gone.</summary>
    private void Forget()
    {
        foreach ((ulong name, (VoxelBody body, _)) in pieces.ToArray())
        {
            if (engine.VoxelBodies.Read(body).State.Present) continue;
            body.Dispose();
            pieces.Remove(name);
        }
    }

    private Vector3 Middle(VoxelBodyReference body)
    {
        VoxelBodyReadout read = engine.VoxelBodies.Read(body);
        Vector3 half = new Vector3(read.Size.X, read.Size.Y, read.Size.Z) * (float)read.CellSize / 2;
        return read.Transform.Translation + Vector3.Transform(half, read.Transform.Rotation);
    }

    private void Push(VoxelBodyReference body, Vector3 at, Vector3 speed)
    {
        float mass = engine.VoxelBodies.Read(body).State.SolidCount * MathF.Pow(Cliff.Voxel, 3) * Density;
        engine.Dynamics.ApplyPointImpulse(new(pieces[body.Value].Moving, at, speed * mass));
    }

    private void Changed()
    {
        engine.Dynamics.BindWorldCollision(new(world, session));
        engine.VoxelScenePresentation.RefreshScene(scene);
    }
}
