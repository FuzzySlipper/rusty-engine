using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>Digging and building, wherever the chunk is at the time.</summary>
internal static class Edits
{
    /// <summary>A worker has already read the land when somebody digs there: the hole is in the chunk when it comes, for a new chunk and for one that is made again.</summary>
    public static void WhileAChunkIsMade(EngineTestHost host)
    {
        using World world = new(host);
        VoxelAddress dug = World.VoxelAt(1, 0, 1), built = dug with { Y = 30 };
        dug = dug with { Y = world.Land.Top(dug.X, dug.Z) };

        world.Land.Open.Reset();
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 10)]));
        world.Until(_ => world.Land.Waiting > 0, "workers were at it");
        VoxelStreamEdit edit = world.Edit((dug, 0), (built, Land.Brick));
        Check.That(edit is { Receipt: null, Applied: 0, Later: 2 }, "neither can be made in the session yet");
        world.Land.Open.Set();
        world.UntilAllIsIn();
        Check.That(world.Holds(dug) == 0 && world.Holds(built) == Land.Brick, "both are there when the chunks come");

        // Made again, and dug again meanwhile: the hole is there at once, and stays.
        world.Land.Open.Reset();
        host.Call(_ => world.Ground.AskAgain(world.Ground.ChunkOf(dug)));
        world.Until(_ => world.Land.Waiting > 0, "a worker was at it");
        VoxelAddress deeper = dug with { Y = dug.Y - 1 };
        edit = world.Edit((deeper, 0));
        Check.That(edit is { Applied: 1, Later: 0 } && edit.Receipt?.ChangedVoxels == 1 && world.Holds(deeper) == 0, "it is dug at once");
        world.Land.Open.Set();
        world.Until(_ => world.Ground.AllIsIn && world.Ground.InFlight == 0, "all was in", engine =>
            Check.That(engine.Voxel.Read(new(world.Session, deeper)).MaterialSlot == 0, "it is never filled again"));
        world.AgreesWithTheLand(dug);
    }

    /// <summary>Something built in the air makes a chunk that is let go like any other; what is built where nobody wants ground makes none.</summary>
    public static void WhereNoChunkIs(EngineTestHost host)
    {
        using World world = new(host);
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 10)]));
        world.UntilAllIsIn();
        int resident = world.Ground.Resident;
        VoxelAddress high = new(2, 100, 2), far = new(3_000, 0, 0);
        VoxelStreamEdit edit = world.Edit((high, Land.Brick), (far, Land.Brick));
        Check.That(edit is { Applied: 1, Later: 1 } && world.Holds(high) == Land.Brick, "the near one is made");
        world.Until(_ => world.Ground.Came.Count == 0, "all was told", _ => { });
        Check.That(world.Ground.Resident == resident + 1, "its chunk counts");
        world.AgreesWithTheLand(new VoxelAddress(0, 0, 0));

        host.Call(_ => world.Ground.SetCentres([new(1_500, 0, 0, Reach: 10)]));
        world.UntilAllIsIn();
        world.Until(_ => world.Ground.Went.Count == 0, "the first ground had gone");
        Check.That(world.Holds(high) == 0 && world.Holds(far) == Land.Brick, "it went with its column, and the far one came with its own");
        world.AgreesWithTheLand(far);
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 10)]));
        world.UntilAllIsIn();
        Check.That(world.Holds(high) == Land.Brick, "it is there again when somebody returns");
    }

    /// <summary>The product edits the session itself, as VoxelUpkeep does, and says so.</summary>
    public static void ByTheProductItself(EngineTestHost host)
    {
        using World world = new(host);
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 10)]));
        world.UntilAllIsIn();
        VoxelAddress dug = World.VoxelAt(1, 0, 1), stray = new(3_000, 0, 0);
        dug = dug with { Y = world.Land.Top(dug.X, dug.Z) };
        world.Land.Open.Reset();
        host.Call(_ => world.Ground.AskAgain(world.Ground.ChunkOf(dug)));
        world.Until(_ => world.Land.Waiting > 0, "a worker was at it");
        world.Land.Edits[dug] = 0;
        host.Call(engine =>
        {
            engine.Voxel.ApplyEdits(new(world.Session, new VoxelEdit[] { new(VoxelEditKind.Clear, dug, 0), new(VoxelEditKind.Set, stray, Land.Brick) }));
            world.Ground.Edited(new VoxelBodySceneRegion(dug, dug));
            world.Ground.Edited(new VoxelBodySceneRegion(stray, stray));
        });
        world.Land.Open.Set();
        world.Until(_ => world.Ground.AllIsIn && world.Ground.InFlight == 0, "all was in", engine =>
            Check.That(engine.Voxel.Read(new(world.Session, dug)).MaterialSlot == 0, "it is never filled again"));
        Check.That(world.Holds(stray) == 0, "a chunk of one voxel that nobody wants is not left lying about");
        world.AgreesWithTheLand(dug);
    }

    /// <summary>The product edits where nobody wants ground, and a place comes there before the next update and is made at once.</summary>
    public static void WhereAPlaceComesNext(EngineTestHost host)
    {
        using World world = new(host);
        VoxelAddress stray = World.VoxelAt(0, 0, 0);
        host.Call(engine =>
        {
            engine.Voxel.ApplyEdits(new(world.Session, new VoxelEdit[] { new(VoxelEditKind.Set, stray, Land.Brick) }));
            world.Ground.Edited(new VoxelBodySceneRegion(stray, stray));
            world.Ground.SetCentres([new(0, 0, 0, Reach: 10)]);
            Check.That(world.Ground.MakeNow(0, 0, 5), "the place reaches it");
        });
        world.UntilAllIsIn();
        world.AgreesWithTheLand(stray);
    }

    /// <summary>A place goes and comes back while a worker is at its ground, which is dug meanwhile: what was made before is never put in.</summary>
    public static void WhileThePlaceIsAway(EngineTestHost host)
    {
        using World world = new(host);
        // In the lowest chunk, which a worker makes first and is held at.
        VoxelAddress dug = World.VoxelAt(1, 0, 1) with { Y = -36 };
        world.Land.Open.Reset();
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 10)]));
        world.Until(_ => world.Land.Made.ContainsKey(world.Ground.ChunkOf(dug)) && world.Land.Waiting == world.Land.Made.Count, "a worker had made it");
        host.Call(_ => world.Ground.SetCentres([]));
        Check.That(world.Edit((dug, 0)).Later == 1, "the edit is for later");
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 10)]));
        world.Land.Open.Set();
        world.Until(_ => world.Ground.AllIsIn && world.Ground.InFlight == 0, "all was in", engine =>
            Check.That(engine.Voxel.Read(new(world.Session, dug)).MaterialSlot == 0, "it is never filled"));
        world.AgreesWithTheLand(dug);
    }

    /// <summary>Somebody builds in a chunk that turned to air and waits its turn to go: what they built stays.</summary>
    public static void WhereAChunkIsToGo(EngineTestHost host)
    {
        using World world = new(host, chunksPerUpdate: 1);
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 10)]));
        world.UntilAllIsIn();
        VoxelAddress built = World.VoxelAt(1, 0, 1) with { Y = -36 };
        world.Land.Raised = -1_000;
        host.Call(_ => world.Ground.AskAgain(new VoxelBodySceneRegion(new(built.X, -200, built.Z), new(built.X, 200, built.Z))));
        world.Until(_ => world.Ground.Went.Count > 0, "the first of the column went");
        Check.That(world.Holds(built) == Land.Rock, "the lowest still stands");
        world.Edit((built, Land.Brick));
        world.UntilAllIsIn();
        Check.That(world.Holds(built) == Land.Brick && world.Holds(built with { Y = built.Y + 1 }) == 0, "what was built is there, and the rock is not");
    }
}
