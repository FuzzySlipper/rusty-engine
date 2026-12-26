using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeLook;

/// <summary>What one shot did, the milliseconds it took, and how many of those went into looking for what it left loose.</summary>
internal readonly record struct Damage(int Gone, int Pieces, int Dust, double Milliseconds, double Looking);

/// <summary>
/// A scene's cubes in the Engine: drawn, solid, and breakable. The product says which cubes a hit takes; the SDK's
/// <see cref="VoxelUpkeep"/> has the Engine find which of the rest nothing holds any more, and lets those fall.
/// </summary>
internal sealed class CubeWorld : IDisposable
{
    public const float Size = 1f / PerMetre;
    public const int PerMetre = 16;
    public const float CornerShade = 0.42f;
    private const float Gravity = -9.81f, Reach = 120;
    private const int ChunksAtOnce = 128;
    /// <summary>A lump of more cubes than this counts as part of the building.</summary>
    private const int HeldFrom = 300_000;
    public const uint SmallestBody = 14;
    private const uint RubbleBelow = 10;
    private const float Push = 5;
    /// <summary>What goes flies off as the cubes it was, up to so many of a hit.</summary>
    public const uint MostDebris = 1_000;
    /// <summary>Metres per second that a hit throws them back with, for each cube of its radius.</summary>
    private const float ThrownBack = 0.2f;
    private static readonly Color Haze = new(0.52f, 0.49f, 0.45f, 0.14f);

    private static readonly VoxelBodyResistance[] Resistances =
        [.. Palette.All.Select(entry => new VoxelBodyResistance((uint)entry.Key, entry.Value.Strength))];

    private readonly IEngineContext engine;
    private readonly Cubes cubes;
    private readonly int foundation;
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation presentation;
    private readonly VoxelBodyPresentation loose;
    private readonly DynamicsWorld world;
    private readonly VoxelUpkeep kept;
    private ulong hits;
    private readonly List<VoxelBody> still = [];
    /// <summary>Unseen ground under the trees that were felled, by its handle.</summary>
    private readonly Dictionary<ulong, VoxelBody> grounds = [];

    /// <param name="foundation">Cubes below this height hold up everything that reaches them.</param>
    public CubeWorld(IEngineContext engine, Cubes cubes, Paints paints, int foundation)
    {
        (this.engine, this.cubes, this.foundation) = (engine, cubes, foundation);
        long started = Stopwatch.GetTimestamp();
        session = Admit(engine, cubes, Size, collides: true);
        presentation = engine.VoxelScenePresentation.ProjectScene(new(session, paints.Bindings));
        loose = engine.VoxelBodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(paints.Bindings) with
        {
            Drawing = VoxelBodyDrawing.Automatic,
            CornerOcclusion = CornerShade,
        });
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, Gravity, 0)));
        engine.Dynamics.BindWorldCollision(new(world, session));
        kept = new(engine, session, world)
        {
            Scene = presentation, Drawn = loose,
            Rules = new()
            {
                Ground = new[] { VoxelBodySceneRegion.Below(foundation) }, SmallestBody = SmallestBody, MostVoxels = HeldFrom, Weights = Palette.Weights,
                Debris = new(MostDebris), DebrisMatters = Palette.Debris,
            },
        };
        LoadMilliseconds = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
    }

    public SpatialSession Session => session;
    public DynamicsWorld World => world;
    public double LoadMilliseconds { get; }
    /// <summary>Trees that stand round the scene without being part of it, if any do.</summary>
    public Grove? Grove { get; set; }
    public int PieceCount => kept.Bodies.Count;
    public Damage Last { get; private set; }

    /// <summary>
    /// How many cubes fly off of a hit at most, how many for each that went, and from how many a piece that comes loose is a body
    /// instead of flying off as well.
    /// </summary>
    public void Fly(uint most, float share, uint smallestBody) =>
        kept.Rules = kept.Rules with { Debris = kept.Rules.Debris with { Most = most, Share = share }, SmallestBody = smallestBody };

    /// <summary>Gives the Engine every chunk that holds a cube.</summary>
    public static SpatialSession Admit(IEngineContext engine, Cubes cubes, float size, bool collides)
    {
        SpatialSession session = engine.Spatial.CreateSession(new(size, Cubes.Edge, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ConfigureVertexOcclusion(new(session, CornerShade));
        engine.Voxel.ConfigureMaterialCollision(new(session,
            Palette.All.Where(entry => entry.Value.Soft || !collides).Select(entry => new VoxelMaterialCollision((uint)entry.Key, false)).ToArray()));
        foreach (var batch in cubes.Chunks.Where(chunk => chunk.Value.AsSpan().ContainsAnyExcept((ushort)0)).Chunk(ChunksAtOnce))
        {
            uint[] slots = new uint[batch.Length * Cubes.Volume];
            VoxelResidencyOperation[] operations = new VoxelResidencyOperation[batch.Length];
            for (int index = 0; index < batch.Length; index++)
            {
                ((int x, int y, int z), ushort[] chunk) = batch[index];
                int from = index * Cubes.Volume;
                for (int cube = 0; cube < Cubes.Volume; cube++) slots[from + cube] = chunk[cube];
                operations[index] = new(VoxelResidencyOperationKind.Admit, new(x, y, z), (uint)from, Cubes.Volume);
            }
            engine.Voxel.ApplyResidency(new(session, operations, slots));
        }
        return session;
    }

    /// <summary>
    /// Something made of cubes that lies at an angle of its own. It stays as it is put, or falls and can be
    /// pushed about when <paramref name="free"/>.
    /// </summary>
    public void Lay(Cubes thing, (int X, int Y, int Z) size, Vector3 at, Quaternion turned, bool free = false)
    {
        uint[] slots = new uint[size.X * size.Y * size.Z];
        for (int z = 0; z < size.Z; z++)
        for (int y = 0; y < size.Y; y++)
        for (int x = 0; x < size.X; x++)
            slots[x + size.X * (y + size.Y * z)] = thing[x, y, z];
        VoxelBodyCell cells = new((uint)size.X, (uint)size.Y, (uint)size.Z);
        VoxelBodyRegion[] held = free ? [] : [new(new(0, 0, 0), cells)];
        VoxelBody body = engine.VoxelBodies.Create(new VoxelBodyCreateRequest(cells, Size, at, slots, held) with
        {
            Transform = new(at, turned, Vector3.One),
        });
        if (free)
        {
            kept.Keep(body);
            return;
        }
        engine.VoxelBodies.Show(new(loose, body));
        Bind(body);
        still.Add(body);
    }

    /// <summary>Where someone whose eye is at a place would stand: on the highest thing under them that bears.</summary>
    /// <param name="reach">How far round the place it looks, in metres.</param>
    public float GroundUnder(Vector3 eye, float reach)
    {
        int around = (int)(reach / Size) + 1, from = (int)(eye.Y / Size), highest = 0;
        (int cx, int cz) = ((int)MathF.Floor(eye.X / Size), (int)MathF.Floor(eye.Z / Size));
        for (int z = cz - around; z <= cz + around; z++)
        for (int x = cx - around; x <= cx + around; x++)
        {
            int y = from;
            while (y > highest && (cubes[x, y - 1, z] is var slot && (slot == 0 || Palette.All[(Stuff)slot].Soft))) y--;
            highest = Math.Max(highest, y);
        }
        return highest * Size;
    }

    public void Step(float seconds)
    {
        Grove?.Step();
        if (kept.Bodies.Count > 0) engine.Dynamics.Step(new(world, seconds, 1, default));
    }

    /// <summary>Lands a shot: a ball of cubes gone, and whatever only they held falling.</summary>
    /// <param name="radius">Of the ball, in cubes.</param>
    public Damage Fire(Vector3 eye, Vector3 forward, float radius, float power)
    {
        DynamicsRayHit hit = engine.Dynamics.CastRay(new(world, eye, forward, Reach));
        SpatialHit wall = engine.Spatial.PickVoxel(new(session, eye, forward, hit.Hit ? hit.Distance + Size : Reach));
        bool strikesPiece = Strikes(hit) && (!wall.Present || hit.Distance < wall.Distance);
        float nearest = hit.Hit && hit.VoxelBody != default && (!wall.Present || hit.Distance < wall.Distance) ? hit.Distance : wall.Present ? (float)wall.Distance : Reach;
        long started = Stopwatch.GetTimestamp();
        if (Grove?.Struck(eye, forward, nearest) is { } struck)
        {
            VoxelBody tree = Grove.Fell(struck.Tree, out VoxelBody ground);
            grounds[((VoxelBodyReference)ground).Value] = ground;
            Bind(ground);
            kept.Keep(tree);
            hit = engine.Dynamics.CastRay(new(world, eye, forward, Reach));
            strikesPiece = Strikes(hit);
            if (!strikesPiece) return Last = default;
        }
        if (!strikesPiece && !wall.Present) return Last = default;
        Damage damage = strikesPiece ? Crack(hit, forward, radius, power) : Cut(wall.Point + forward * (radius * 0.35f * Size), forward, radius, power);
        return Last = damage with { Milliseconds = Stopwatch.GetElapsedTime(started).TotalMilliseconds };
    }

    /// <summary>Whether a ray met something that breaks: not the unseen ground of the woods.</summary>
    private bool Strikes(DynamicsRayHit hit) => hit.Hit && hit.VoxelBody != default && !grounds.ContainsKey(hit.VoxelBody.Value);

    /// <summary>Takes the cubes within a ragged ball out of the scene.</summary>
    public Damage Cut(Vector3 at, Vector3 forward, float radius, float power)
    {
        Vector3 center = at / Size;
        List<VoxelAddress> gone = [];
        int reach = (int)MathF.Ceiling(radius) + 1;
        (int cx, int cy, int cz) = ((int)MathF.Floor(center.X), (int)MathF.Floor(center.Y), (int)MathF.Floor(center.Z));
        for (int z = cz - reach; z <= cz + reach; z++)
        for (int y = cy - reach; y <= cy + reach; y++)
        for (int x = cx - reach; x <= cx + reach; x++)
        {
            ushort slot = cubes[x, y, z];
            if (slot == 0 || y < foundation) continue;
            float off = Vector3.Distance(new(x + 0.5f, y + 0.5f, z + 0.5f), center) / radius;
            // The edge is ragged, and what is harder gives way only near the middle.
            if (off + 0.35f * Chance.Of(x, y, z, 77) > 1 || Palette.All[(Stuff)slot].Strength > power * (1.25f - off)) continue;
            gone.Add(new(x, y, z));
            cubes[x, y, z] = 0;
        }
        if (gone.Count == 0) return default;
        Puff(at, -forward, radius * Size);
        VoxelUpkeepResult done = kept.Edit(gone.Select(cube => new VoxelEdit(VoxelEditKind.Clear, cube, 0)), new(-forward * (radius * ThrownBack)));
        foreach (VoxelEdit edit in done.Edits.Span) cubes[(int)edit.Address.X, (int)edit.Address.Y, (int)edit.Address.Z] = 0;
        foreach (LooseVoxelBody lump in done.Came) Shove(lump, at, forward);
        return new(gone.Count + done.Crumbs, done.Came.Count, done.Crumbs, 0, done.Times.Loosen.TotalMilliseconds);
    }

    public string Describe()
    {
        VoxelSceneReadout scene = engine.Voxel.ReadScene(new(session));
        VoxelBodyPresentationReadout drawn = engine.VoxelBodies.ReadPresentation(loose);
        return FormattableString.Invariant($"{scene.SolidVoxelCount} cubes in {scene.ResidentChunkCount} chunks, admitted in {LoadMilliseconds:0} ms; ")
            + $"{kept.Bodies.Count} loose pieces, {still.Count} laid, {drawn.MeshedCount} of {drawn.BodyCount} bodies drawn as meshes; last hit {Last}";
    }

    public void Dispose()
    {
        kept.Dispose();
        foreach (VoxelBody body in still) body.Dispose();
        foreach (VoxelBody body in grounds.Values) body.Dispose();
        loose.Dispose();
        world.Dispose();
        presentation.Dispose();
        session.Dispose();
    }

    /// <summary>Hits a piece that has come off already, or something laid.</summary>
    private Damage Crack(DynamicsRayHit hit, Vector3 forward, float radius, float power)
    {
        VoxelBodyEditResult cut = engine.VoxelBodies.Edit(
            new VoxelBodyEditRequest(hit.VoxelBody, VoxelBodyBrush.Sphere(hit.Point + forward * (radius * 0.35f * Size), radius * Size, power)) with
            {
                Resistances = Resistances,
                RubbleBelow = RubbleBelow,
                Debris = kept.Rules.Debris with { Push = -forward * (radius * ThrownBack) },
                DebrisMatters = Palette.Debris,
            });
        if (!cut.Destroyed.IsEmpty) Puff(hit.Point, -forward, radius * Size);
        foreach (LooseVoxelBody piece in kept.Take(cut)) Shove(piece, hit.Point, forward);
        if (kept.Find(hit.VoxelBody) is { } left) Shove(left, hit.Point, forward);
        return new((int)cut.DestroyedCount, cut.Pieces.Length, cut.Rubble.Length, 0, 0);
    }

    /// <summary>A breath of dust over what broke.</summary>
    private void Puff(Vector3 at, Vector3 outward, float size) =>
        engine.Presentation.EmitParticles(ParticleEffects.Impact(at, outward, hits++, size, Haze));

    private void Bind(VoxelBody body) =>
        engine.VoxelBodies.Bind(new VoxelBodyBindRequest(body, world, Look.Stone) with { Weights = Palette.Weights });

    private void Shove(LooseVoxelBody piece, Vector3 from, Vector3 forward)
    {
        if (!engine.VoxelBodies.Read(piece.Body).State.Moving) return;
        float mass = engine.Dynamics.Read(new DynamicsReadRequest(piece.Moving)).MassProperties.Mass;
        engine.Dynamics.ApplyPointImpulse(new(piece.Moving, from, forward * (mass * Push / (1 + mass / 150))));
    }
}
