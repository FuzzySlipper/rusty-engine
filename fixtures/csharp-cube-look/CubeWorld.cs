using System.Diagnostics;
using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeLook;

/// <summary>What one shot did, the milliseconds it took, and how many of those went into looking for what it left loose.</summary>
internal readonly record struct Damage(int Gone, int Pieces, int Dust, double Milliseconds, double Looking);

/// <summary>
/// A scene's cubes in the Engine: drawn, solid, and breakable. The product says which cubes a hit takes and
/// which of the rest nothing holds any more; the Engine lifts those out as bodies and lets them fall.
/// </summary>
internal sealed class CubeWorld : IDisposable
{
    public const float Size = 1f / PerMetre;
    public const int PerMetre = 16;
    private const float CornerShade = 0.42f, Gravity = -9.81f, Density = 1900, Reach = 120;
    private const int ChunksAtOnce = 128;
    /// <summary>A lump of more cubes than this counts as part of the building.</summary>
    private const int HeldFrom = 300_000;
    private const int DustBelow = 14;
    private const uint RubbleBelow = 10;
    private const float Push = 5;

    private static readonly (int X, int Y, int Z)[] Sides = [(0, -1, 0), (1, 0, 0), (-1, 0, 0), (0, 0, 1), (0, 0, -1), (0, 1, 0)];
    private static readonly VoxelBodyResistance[] Resistances =
        [.. Palette.All.Select(entry => new VoxelBodyResistance((uint)entry.Key, entry.Value.Strength))];

    private readonly IEngineContext engine;
    private readonly Cubes cubes;
    private readonly Dust dust;
    private readonly int foundation;
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation presentation;
    private readonly VoxelBodyPresentation loose;
    private readonly DynamicsWorld world;
    private readonly Dictionary<ulong, (VoxelBody Body, DynamicsBody Moving)> pieces = [];
    private readonly List<VoxelBody> still = [];

    /// <param name="foundation">Cubes below this height hold up everything that reaches them.</param>
    public CubeWorld(IEngineContext engine, Cubes cubes, Paints paints, Dust dust, int foundation)
    {
        (this.engine, this.cubes, this.dust, this.foundation) = (engine, cubes, dust, foundation);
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
        LoadMilliseconds = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
    }

    public SpatialSession Session => session;
    public DynamicsWorld World => world;
    public double LoadMilliseconds { get; }
    public int PieceCount => pieces.Count;
    public Damage Last { get; private set; }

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
        engine.VoxelBodies.Show(new(loose, body));
        DynamicsBody moving = engine.VoxelBodies.Bind(new(body, world, Density));
        if (free) pieces[((VoxelBodyReference)body).Value] = (body, moving);
        else still.Add(body);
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
        if (pieces.Count > 0) engine.Dynamics.Step(new(world, seconds, 1, default));
    }

    /// <summary>Lands a shot: a ball of cubes gone, and whatever only they held falling.</summary>
    /// <param name="radius">Of the ball, in cubes.</param>
    public Damage Fire(Vector3 eye, Vector3 forward, float radius, float power)
    {
        DynamicsRayHit hit = engine.Dynamics.CastRay(new(world, eye, forward, Reach));
        SpatialHit wall = engine.Spatial.PickVoxel(new(session, eye, forward, hit.Hit ? hit.Distance + Size : Reach));
        bool strikesPiece = hit.Hit && hit.VoxelBody != default && (!wall.Present || hit.Distance < wall.Distance);
        if (!strikesPiece && !wall.Present) return Last = default;
        long started = Stopwatch.GetTimestamp();
        Damage damage = strikesPiece ? Crack(hit, forward, radius, power) : Cut(wall.Point + forward * (radius * 0.35f * Size), forward, radius, power);
        return Last = damage with { Milliseconds = Stopwatch.GetElapsedTime(started).TotalMilliseconds };
    }

    /// <summary>Takes the cubes within a ragged ball out of the scene.</summary>
    public Damage Cut(Vector3 at, Vector3 forward, float radius, float power)
    {
        Vector3 center = at / Size;
        List<VoxelAddress> gone = [];
        List<ushort> stuff = [];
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
            stuff.Add(slot);
            cubes[x, y, z] = 0;
        }
        if (gone.Count == 0) return default;
        dust.Burst(at, -forward, stuff, radius * Size);
        long started = Stopwatch.GetTimestamp();
        List<List<VoxelAddress>> lumps = Loosened(gone);
        double looking = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        foreach (List<VoxelAddress> small in lumps.Where(lump => lump.Count < DustBelow)) gone.AddRange(small);
        engine.Voxel.ApplyEdits(new(session, gone.Select(cube => new VoxelEdit(VoxelEditKind.Clear, cube, 0)).ToArray()));
        int fallen = 0;
        foreach (List<VoxelAddress> lump in lumps.Where(lump => lump.Count >= DustBelow))
        {
            VoxelBodyDetachReceipt taken = engine.VoxelBodies.Detach(new(session, lump.ToArray()));
            VoxelBody body = engine.VoxelBodies.Take(taken.Body);
            DynamicsBody moving = engine.VoxelBodies.Bind(new(body, world, Density));
            pieces[((VoxelBodyReference)body).Value] = (body, moving);
            engine.VoxelBodies.Show(new(loose, body));
            Shove(body, moving, at, forward);
            fallen++;
        }
        engine.Dynamics.BindWorldCollision(new(world, session));
        engine.VoxelScenePresentation.RefreshScene(presentation);
        return new(gone.Count, fallen, lumps.Count - fallen, 0, looking);
    }

    public string Describe()
    {
        VoxelSceneReadout scene = engine.Voxel.ReadScene(new(session));
        VoxelBodyPresentationReadout drawn = engine.VoxelBodies.ReadPresentation(loose);
        return FormattableString.Invariant($"{scene.SolidVoxelCount} cubes in {scene.ResidentChunkCount} chunks, admitted in {LoadMilliseconds:0} ms; ")
            + $"{pieces.Count} loose pieces, {still.Count} laid, {drawn.MeshedCount} of {drawn.BodyCount} bodies drawn as meshes; last hit {Last}";
    }

    public void Dispose()
    {
        foreach ((VoxelBody body, _) in pieces.Values) body.Dispose();
        foreach (VoxelBody body in still) body.Dispose();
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
            });
        if (!cut.Destroyed.IsEmpty)
            dust.Burst(hit.Point, -forward, [.. cut.Destroyed.Span.ToArray().Select(lost => (ushort)lost.Value.MaterialSlot)], radius * Size);
        foreach (VoxelBodyPiece piece in cut.Pieces.ToArray())
        {
            VoxelBody body = engine.VoxelBodies.Take(piece.Body);
            DynamicsBody moving = engine.VoxelBodies.TakeDynamicsBody(piece.Body);
            pieces[piece.Body.Value] = (body, moving);
            engine.VoxelBodies.Show(new(loose, body));
            Shove(body, moving, hit.Point, forward);
        }
        if (!cut.After.Present && pieces.Remove(hit.VoxelBody.Value, out (VoxelBody Body, DynamicsBody Moving) lostPiece)) lostPiece.Body.Dispose();
        else if (pieces.TryGetValue(hit.VoxelBody.Value, out (VoxelBody Body, DynamicsBody Moving) left)) Shove(left.Body, left.Moving, hit.Point, forward);
        return new((int)cut.DestroyedCount, cut.Pieces.Length, cut.Rubble.Length, 0, 0);
    }

    /// <summary>The lumps next to what is gone that no longer reach the ground, taken out of the field.</summary>
    private List<List<VoxelAddress>> Loosened(List<VoxelAddress> gone)
    {
        CubeSet looked = new(), stands = new();
        List<List<VoxelAddress>> lumps = [];
        List<(int X, int Y, int Z)> lump = [];
        Stack<(int X, int Y, int Z)> ahead = [];
        foreach (VoxelAddress hole in gone)
        foreach ((int dx, int dy, int dz) in Sides)
        {
            (int X, int Y, int Z) start = ((int)hole.X + dx, (int)hole.Y + dy, (int)hole.Z + dz);
            if (!cubes.Solid(start.X, start.Y, start.Z) || !looked.Add(start.X, start.Y, start.Z)) continue;
            lump.Clear();
            ahead.Clear();
            lump.Add(start);
            ahead.Push(start);
            bool held = false;
            while (!held && ahead.TryPop(out (int X, int Y, int Z) cube))
            {
                held = cube.Y < foundation || lump.Count > HeldFrom;
                // Down last, so it is looked at first: what stands is found to stand soon.
                for (int side = Sides.Length - 1; side >= 0 && !held; side--)
                {
                    (int X, int Y, int Z) next = (cube.X + Sides[side].X, cube.Y + Sides[side].Y, cube.Z + Sides[side].Z);
                    if (!cubes.Solid(next.X, next.Y, next.Z)) continue;
                    // One looked at before belongs to this lump, or to one that stands: a lump that falls was looked at to its end.
                    if (looked.Add(next.X, next.Y, next.Z))
                    {
                        lump.Add(next);
                        ahead.Push(next);
                    }
                    else held = stands.Contains(next.X, next.Y, next.Z);
                }
            }
            if (held) foreach ((int x, int y, int z) in lump) stands.Add(x, y, z);
            else lumps.Add([.. lump.Select(cube => new VoxelAddress(cube.X, cube.Y, cube.Z))]);
        }
        foreach (VoxelAddress cube in lumps.SelectMany(lump => lump)) cubes[(int)cube.X, (int)cube.Y, (int)cube.Z] = 0;
        return lumps;
    }

    private void Shove(VoxelBody body, DynamicsBody moving, Vector3 from, Vector3 forward)
    {
        VoxelBodyReadout read = engine.VoxelBodies.Read(body);
        if (!read.State.Moving) return;
        float mass = read.State.SolidCount * Size * Size * Size * Density;
        engine.Dynamics.ApplyPointImpulse(new(moving, from, forward * (mass * Push / (1 + mass / 150))));
    }
}
