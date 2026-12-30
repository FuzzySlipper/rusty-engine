using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>What is said of the ground, and what is under one's feet.</summary>
internal static class Ground
{
    /// <summary>With slow workers: whenever ground is said to be in, a ray meets it and somebody stands on it.</summary>
    public static void IsSaidToBeInOnlyOnceItHolds(EngineTestHost host)
    {
        using World world = new(host, maxInFlight: 3);
        world.Land.SlowMilliseconds = 3;
        (double X, double Z)[] spots = [(1.2, 1.2), (17.2, 5.2), (-12.8, 22.2), (30.2, -29.8), (-40.8, -1.8), (6.2, 46.7)];
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 48)]));
        int no = 0, writtenOnly = 0;
        world.Until(_ => world.Ground.AllIsIn, "all was in", engine =>
        {
            foreach ((double x, double z) in spots)
            {
                bool said = world.Ground.GroundIsIn(x, 0, z, 1);
                VoxelAddress surface = World.VoxelAt(x, 0, z);
                surface = surface with { Y = world.Land.Top(surface.X, surface.Z) };
                if (!said)
                {
                    no++;
                    if (engine.Voxel.Read(new(world.Session, surface)).MaterialSlot != 0) writtenOnly++;
                    continue;
                }
                Check.That(world.Under(engine, x, z) == surface.Y, "a ray meets the ground that is said to be in");
            }
        });
        Check.That(no > 0 && writtenOnly > 0, "there were times when it was not in, and when its voxels were written and did not hold yet");
        Check.That(spots.All(spot => world.Walks(spot.X, spot.Z, 40)), "somebody walks at each");
    }

    /// <summary>The ground under somebody's feet, and a whole land, made in the call.</summary>
    public static void IsThereAtOnce(EngineTestHost host)
    {
        using World world = new(host);
        world.Land.SlowMilliseconds = 1;
        host.Call(engine =>
        {
            world.Ground.SetCentres([new(0, 0, 0, Reach: 40)]);
            world.Ground.Update();
            Check.That(!world.Ground.GroundIsIn(0, 0, 0, 5), "it is not in yet");
            Check.That(world.Ground.MakeNow(0, 0, 5) && world.Ground.GroundIsIn(0, 0, 0, 5) && world.Ground.Came.Count > 0, "it is, once asked for");
            VoxelAddress at = World.VoxelAt(0, 0, 0);
            Check.That(world.Under(engine, 0.2, 0.2) == world.Land.Top(at.X, at.Z), "and a ray meets it in the same call");
            Check.That(!world.Ground.AllIsIn && !world.Ground.MakeNow(500, 0, 5), "the rest is not, and nobody wants it far off");
        });
        // What workers were making of it meanwhile is not used.
        world.UntilAllIsIn();
        Check.That(world.Ground.Dropped > 0, "it was made twice, once in vain");
        world.AgreesWithTheLand(World.VoxelAt(0, 0, 0));

        host.Call(_ =>
        {
            world.Ground.SetCentres([new(900, 0, 0, Reach: 40)]);
            world.Ground.FillNow();
            Check.That(world.Ground.AllIsIn && world.Ground.Went.Count > 0 && world.Ground.Came.Count == world.Ground.Resident, "a jump: all there is there, and nothing else");
        });
        world.AgreesWithTheLand(World.VoxelAt(900, 0, 0));
        Check.That(world.Walks(900, 0, 40), "somebody walks there");
    }

    /// <summary>A whole land made in one call takes room for a part of it at a time, and gives that back.</summary>
    public static void TakesLittleRoomAtOnce(EngineTestHost host)
    {
        using World world = new(host);
        host.Call(_ =>
        {
            world.Ground.SetCentres([new(0, 0, 0, Reach: 100)]);
            world.Ground.FillNow();
        });
        Check.That(host.Call(_ => world.Ground.AllIsIn) && world.Land.Taken < world.Ground.Resident / 3, $"room for a third of {world.Ground.Resident} chunks did for all, and not for {world.Land.Taken}");
        world.AgreesWithTheLand(World.VoxelAt(0, 0, 0), World.VoxelAt(60, 0, -60), World.VoxelAt(-90, 0, 0));
        GC.Collect();
        Check.That(!world.Land.Kept.Any(), "none of it is kept once all is in");
    }

    /// <summary>The recipe changes: the old ground stands until the new is in.</summary>
    public static void IsMadeAgain(EngineTestHost host)
    {
        using World world = new(host);
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 20)]));
        world.UntilAllIsIn();
        VoxelAddress spot = World.VoxelAt(1, 0, 1);
        int before = world.Land.Top(spot.X, spot.Z), resident = world.Ground.Resident;

        world.Land.Open.Reset();
        world.Land.Raised = 20;
        host.Call(engine =>
        {
            world.Ground.AskAgain(new VoxelBodySceneRegion(new(-200, -200, -200), new(200, 200, 200)));
            Check.That(!world.Ground.GroundIsIn(1, 0, 1, 1), "ground that is to be made again is not in");
        });
        world.Until(_ => world.Land.Waiting > 0, "workers were at it");
        world.Until(_ => true, "", engine => Check.That(world.Under(engine, 1.2, 1.2) == before, "the old ground still stands"));
        world.Land.Open.Set();
        world.UntilAllIsIn();
        host.Call(engine => Check.That(world.Under(engine, 1.2, 1.2) == before + 20, "then the new one does"));
        world.AgreesWithTheLand(spot);

        // Down again: chunks that are air now go.
        world.Land.Raised = 0;
        host.Call(_ => Check.That(world.Ground.AskAgain(world.Ground.ChunkOf(spot)) && !world.Ground.AskAgain(new VoxelChunkIdentity(900, 0, 0)), "it says whether it has the chunk"));
        host.Call(_ => world.Ground.AskAgain(new VoxelBodySceneRegion(new(-200, -200, -200), new(200, 200, 200))));
        world.UntilAllIsIn();
        world.AgreesWithTheLand(spot);
        Check.That(world.Ground.Resident == resident, "as many chunks as at first");
    }

    /// <summary>Ground that is made again and is all air then is in once nothing collides there any more, not before.</summary>
    public static void IsAirOnlyOnceTheOldIsGone(EngineTestHost host)
    {
        using World world = new(host);
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 20)]));
        world.UntilAllIsIn();
        for (int time = 0; time < 6; time++)
        {
            world.Land.Raised = time % 2 == 0 ? -1_000 : 0;
            host.Call(_ => world.Ground.AskAgain(new VoxelBodySceneRegion(new(-200, -200, -200), new(200, 200, 200))));
            world.Until(_ => world.Ground.AllIsIn && world.Ground.InFlight == 0, "all was in", engine =>
            {
                if (!world.Ground.GroundIsIn(1, 0, 1, 1) || !world.Ground.AreaIsIn(1, 1, 1)) return;
                Check.That(world.Under(engine, 1.2, 1.2) is null == (world.Land.Raised < 0), "what a ray meets is the ground that is said to be in");
            });
        }
        world.AgreesWithTheLand(World.VoxelAt(1, 0, 1));
    }

    /// <summary>Ground that turns to air goes a few chunks an update, as what no place wants does.</summary>
    public static void GoesALittleAtATime(EngineTestHost host)
    {
        const int Most = 2;
        using World world = new(host, chunksPerUpdate: Most);
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 12), new(900, 0, 0, Reach: 12)]));
        world.UntilAllIsIn();
        int there = world.Ground.Resident, went = 0;
        world.Land.Raised = -1_000;
        host.Call(_ =>
        {
            world.Ground.AskAgain(new VoxelBodySceneRegion(new(-200, -200, -200), new(200, 200, 200)));
            world.Ground.SetCentres([new(0, 0, 0, Reach: 12)]);
        });
        world.Until(_ => world.Ground.Resident == 0, "all of it was gone", _ =>
        {
            went += world.Ground.Went.Count;
            Check.That(world.Ground.Went.Count <= Most, "no more go in an update than were allowed");
        });
        Check.That(went == there, "each is said to have gone once");
        world.UntilAllIsIn();
        world.AgreesWithTheLand(World.VoxelAt(0, 0, 0));
    }
}
