using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>What falls hard enough breaks, by what it is made of, and what is only put down does not.</summary>
internal static class Knocking
{
    private const uint Stone = 1, Clay = 2, Wood = 3, Iron = 4;
    private const float Cell = 0.03f, StepSeconds = 1f / 60;
    private static readonly VoxelBodyCell VaseSize = new(10, 14, 10), CrateSize = new(14, 14, 14);

    public static void Run(IEngineContext engine)
    {
        using Room room = new(engine);
        LooseVoxelBody stood = room.Put(Vase(new(0, 0, 0))), dropped = room.Put(Vase(new(2, 1.2f, 0))), spared = room.Put(Vase(new(4, 1.2f, 0)));
        LooseVoxelBody low = room.Put(Crate(new(6, 1.2f, 0))), high = room.Put(Crate(new(-2, 4, 0))), footed = room.Put(Vase(new(10, 1.2f, 0), Iron));
        room.Kept.Spare(spared.Body);
        uint vase = room.Cells(stood), crate = room.Cells(low);
        const int Steps = 90;
        int until = 0;
        for (; until < Steps && room.Off(dropped).Length == 0; until++) room.Step(1);
        // Counted as it breaks: a shard that lands on another may lose crumbs later, which are gone.
        long kept = room.Off(dropped).Sum(shard => room.Cells(shard)) + room.Cells(dropped);
        room.Step(Steps - until);

        LooseVoxelBody[] shards = room.Off(dropped);
        Check.That(room.Cells(stood) == vase && room.Off(stood).Length == 0, "a vase that is put down stays whole");
        Check.That(room.Cells(spared) == vase && room.Off(spared).Length == 0, "and so does one that is spared");
        Check.That(shards.Length is >= 5 and < 40, $"one that falls from a table is in shards: {shards.Length}");
        Check.That(kept == vase, $"with nothing lost: {kept} of {vase}");
        float spread = shards.Max(shard => Vector3.Distance(room.Middle(shard), room.Middle(dropped)));
        Check.That(spread is > 0.15f and < 3, $"which lie about: {spread} m");
        Check.That(room.Cells(low) == crate, "a crate stands that fall");
        uint left = room.Cells(high);
        Check.That(left < crate && left > crate / 2, $"and loses some of itself from a roof: {left} of {crate}");
        Check.That(room.Knocked > 0, "the knocks are told");
        Check.That(room.Off(footed).Length > 3, $"an iron foot passes on what it lands with: {room.Off(footed).Length}");
        int bodies = room.Kept.Bodies.Count;
        room.Step(60);
        Check.That(room.Kept.Bodies.Count == bodies, "what lies there breaks no more");

        // Something heavy runs into the one that stands, and then a pebble.
        room.Put(new VoxelBodyCreateRequest(new(3, 3, 3), 0.02, new Vector3(-0.6f, 0.2f, 0.1f), Enumerable.Repeat(Wood, 27).ToArray()), new Vector3(4, 0, 0));
        room.Step(30);
        Check.That(room.Off(stood).Length == 0, "a chip of wood does not break a vase");
        room.Put(new VoxelBodyCreateRequest(new(8, 8, 8), 0.05, new Vector3(-1.2f, 0.05f, 0), Enumerable.Repeat(Stone, 512).ToArray()), new Vector3(6, 0, 0));
        room.Step(45);
        Check.That(room.Off(stood).Length > 3, $"a block of stone does: {room.Off(stood).Length}");

        Console.WriteLine($"A vase of {vase} cells fell into {shards.Length + 1} pieces of {kept}, {spread} m apart, and a crate of {crate} kept {left}.");

        // Without knocks nothing breaks by itself.
        room.Kept.Rules = room.Kept.Rules with { Knocks = default };
        LooseVoxelBody last = room.Put(Vase(new(8, 3, 0)));
        room.Step(90);
        Check.That(room.Cells(last) == vase && room.Off(last).Length == 0, "nothing breaks where nothing is said to");
    }

    private static VoxelBodyCreateRequest Vase(Vector3 at, uint foot = Clay)
    {
        List<uint> cells = [];
        for (int z = 0; z < VaseSize.Z; z++)
            for (int y = 0; y < VaseSize.Y; y++)
                for (int x = 0; x < VaseSize.X; x++)
                {
                    float wide = MathF.Sqrt((x - 4.5f) * (x - 4.5f) + (z - 4.5f) * (z - 4.5f));
                    cells.Add(wide < 5 && (y < 2 || wide > 3) ? (y < 2 ? foot : Clay) : 0);
                }
        return new(VaseSize, Cell, at, cells.ToArray());
    }

    private static VoxelBodyCreateRequest Crate(Vector3 at)
    {
        List<uint> cells = [];
        for (int z = 0; z < CrateSize.Z; z++)
            for (int y = 0; y < CrateSize.Y; y++)
                for (int x = 0; x < CrateSize.X; x++)
                {
                    bool inside = x is > 0 and < 13 && y is > 0 and < 13 && z is > 0 and < 13;
                    cells.Add(inside ? 0 : Wood);
                }
        return new(CrateSize, 0.05, at, cells.ToArray());
    }

    /// <summary>A stone floor, and what is put into the room above it.</summary>
    private sealed class Room : IDisposable
    {
        private readonly IEngineContext _engine;
        private readonly SpatialSession _session;
        private readonly DynamicsWorld _world;
        private readonly List<LooseVoxelBody> _came = [];

        public Room(IEngineContext engine)
        {
            _engine = engine;
            _session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
            List<VoxelEdit> floor = [];
            for (int z = -8; z < 8; z++)
                for (int x = -8; x < 14; x++) floor.Add(new(VoxelEditKind.Set, new(x, -1, z), Stone));
            engine.Voxel.ApplyEdits(new(_session, floor.ToArray()));
            _world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
            engine.Dynamics.BindWorldCollision(new(_world, _session));
            MatterTable matters = new() { [Stone] = Matters.Stone, [Clay] = Matters.Pottery, [Wood] = Matters.Boards(Wood), [Iron] = Matters.Iron };
            Kept = new(engine, _session, _world) { Rules = new() { Weights = matters.Weights, Knocks = matters.Knocks } };
        }

        public VoxelUpkeep Kept { get; }

        public int Knocked { get; private set; }

        public LooseVoxelBody Put(VoxelBodyCreateRequest body, Vector3 velocity = default)
        {
            LooseVoxelBody put = Kept.Keep(_engine.VoxelBodies.Create(body));
            if (velocity != default) _engine.VoxelBodies.SetProperties(new(put.Body, Kept.Rules.Body with { LinearVelocity = velocity }));
            return put;
        }

        public uint Cells(LooseVoxelBody of) => _engine.VoxelBodies.Read(of.Body).State.SolidCount;

        public Vector3 Middle(LooseVoxelBody of) => _engine.VoxelBodies.Read(of.Body).Transform.Translation;

        /// <summary>All that came off a body, and off that.</summary>
        public LooseVoxelBody[] Off(LooseVoxelBody of)
        {
            HashSet<VoxelBodyReference> from = [of.Body];
            return [.. _came.Where(piece => from.Contains(piece.From) && from.Add(piece.Body))];
        }

        public void Step(int steps)
        {
            for (int step = 0; step < steps; step++)
            {
                _engine.Dynamics.Step(new(_world, StepSeconds, 1, default));
                VoxelUpkeepResult did = Kept.Follow();
                _came.AddRange(did.Came);
                Knocked += did.Knocked.Length;
            }
        }

        public void Dispose()
        {
            Kept.Dispose();
            _world.Dispose();
            _session.Dispose();
        }
    }
}
