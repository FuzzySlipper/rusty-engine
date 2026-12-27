using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>Where ground is kept.</summary>
internal static class Places
{
    private const double Far = 5_000;

    /// <summary>Two places five kilometres apart in one session: somebody walks on both.</summary>
    public static void TwoFarApart(EngineTestHost host)
    {
        using World world = new(host);
        VoxelStreamCentre here = new(3, 0, 3, Reach: 24), there = new(Far, 0, 3, Reach: 12);
        host.Call(_ => world.Ground.SetCentres([here, there]));
        world.UntilAllIsIn();
        host.Call(_ => Check.That(world.Ground.GroundIsIn(3, 0, 3, 24) && world.Ground.GroundIsIn(Far, 0, 3, 12)
            && !world.Ground.GroundIsIn(Far / 2, 0, 3, 1) && !world.Ground.GroundIsIn(Far, 0, 3, 40), "ground is in where it is wanted and nowhere else"));
        Check.That(world.Walks(3, 3, 60) && world.Walks(Far, 3, 60), "somebody walks at both");
        world.AgreesWithTheLand(World.VoxelAt(3, 0, 3), World.VoxelAt(Far, 0, 3));

        // The far one is done with: only its chunks go.
        int both = world.Ground.Resident;
        host.Call(_ => world.Ground.SetCentres([here]));
        int gone = 0;
        world.Until(_ => !world.Ground.GroundIsIn(Far, 0, 3, 1) && world.Ground.Went.Count == 0, "the far ground went", _ =>
        {
            gone += world.Ground.Went.Count;
            Check.That(world.Ground.Went.All(chunk => chunk.X * Land.ChunkMetres > Far / 2), "only far chunks go");
        });
        Check.That(gone > 0 && world.Ground.Resident == both - gone && world.Walks(3, 3, 60), "the near ground stays");
    }

    /// <summary>A chunk that two places want is made and held once, and who paces a border loads nothing twice.</summary>
    public static void OverlapAndGoBackAndForth(EngineTestHost host)
    {
        const int PerUpdate = 5;
        using World world = new(host, PerUpdate);
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 30), new(20, 0, 0, Reach: 30)]));
        int came = 0;
        world.Until(_ => world.Ground.AllIsIn, "all was in", _ =>
        {
            Check.That(world.Ground.Came.Count <= PerUpdate, "no more chunks come in an update than are allowed");
            came += world.Ground.Came.Count;
        });
        Check.That(came == world.Ground.Resident && world.Land.Made.Values.All(times => times == 1), "each chunk was made once");

        double border = Land.ChunkMetres;
        for (int time = 0; time < 20; time++)
        {
            double x = border + (time % 2 == 0 ? 0.1 : -0.1);
            host.Call(_ => world.Ground.SetCentres([new(x, 0, 0, Reach: 30), new(20, 0, 0, Reach: 30)]));
            world.UntilAllIsIn();
        }
        Check.That(world.Land.Made.Values.All(times => times == 1), "pacing a border makes nothing twice");
    }

    /// <summary>A place moves away while its ground is made: what comes of it then is not put in.</summary>
    public static void LeftWhileItsGroundIsMade(EngineTestHost host)
    {
        using World world = new(host);
        world.Land.Open.Reset();
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 20)]));
        world.Until(_ => world.Land.Waiting > 1, "workers were at it");
        host.Call(_ => world.Ground.SetCentres([new(Far, 0, 0, Reach: 10)]));
        world.Land.Open.Set();
        world.UntilAllIsIn();
        Check.That(world.Ground.Dropped > 0 && world.Holds(new(0, -5, 0)) == 0 && world.Ground.Went.Count == 0, "nothing of the first place is in");
        world.AgreesWithTheLand(World.VoxelAt(Far, 0, 0));
        // And back: it is made anew.
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 20)]));
        world.UntilAllIsIn();
        world.AgreesWithTheLand(World.VoxelAt(0, 0, 0));
    }

    /// <summary>A place that wants only some of each column, as in a cave, and moves up out of it.</summary>
    public static void AboveAndBelow(EngineTestHost host)
    {
        using World world = new(host);
        const double Deep = -18, Reach = 10, Height = 4;
        host.Call(_ => world.Ground.SetCentres([new(0, Deep, 0, Reach, Height)]));
        world.UntilAllIsIn();
        int below = world.Ground.Resident;
        host.Call(_ => Check.That(world.Ground.GroundIsIn(0, Deep, 0, Height) && !world.Ground.GroundIsIn(0, 0, 0, Height), "only what is round it is in"));
        for (double y = Deep; y <= 4; y += 2)
        {
            host.Call(_ => world.Ground.SetCentres([new(0, y, 0, Reach, Height)]));
            world.UntilAllIsIn();
            host.Call(_ => Check.That(world.Ground.GroundIsIn(0, y, 0, Height), "what is round it came along"));
        }
        host.Call(_ => Check.That(!world.Ground.GroundIsIn(0, Deep, 0, 1), "what lies deep went"));
        world.Until(_ => world.Ground.Went.Count == 0, "the last had gone");
        Check.That(world.Ground.Resident < below * 2 && world.Land.Made.Values.All(times => times == 1), "and was made once");
        host.Call(engine => Check.That(engine.Voxel.ReadScene(new(world.Session)).ResidentChunkCount == (ulong)world.Ground.Resident, "nothing was left behind"));
    }
}
