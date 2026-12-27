using Rusty.Engine;
using Rusty.Engine.Testing;

internal static class Roaming
{
    private const int Rounds = 12, UpdatesInARound = 60;

    /// <summary>Two places roam and jump while the land is dug, built on and made again at random. In the end the session is the land.</summary>
    public static void Run(EngineTestHost host)
    {
        Random random = new(12962);
        using World world = new(host, chunksPerUpdate: 7, maxInFlight: 5);
        (double X, double Z) one = (0, 0), other = (60, 0);
        for (int round = 0; round < Rounds; round++)
        {
            world.Land.SlowMilliseconds = round % 3;
            for (int update = 0; update < UpdatesInARound; update++)
            {
                one = (one.X + random.NextDouble() * 6 - 2, one.Z + random.NextDouble() * 6 - 3);
                if (random.Next(40) == 0) other = (one.X + random.Next(-60, 60), one.Z + random.Next(-60, 60));
                host.Call(_ => world.Ground.SetCentres([new(one.X, random.Next(-10, 10), one.Z, 28, 12), new(other.X, 0, other.Z, 14)]));
                (double X, double Z) at = random.Next(2) == 0 ? one : other;
                VoxelAddress spot = World.VoxelAt(at.X + random.Next(-30, 30), random.Next(-19, 14), at.Z + random.Next(-30, 30));
                switch (random.Next(8))
                {
                    case 0: world.Edit((spot, 0), (spot with { Y = spot.Y + 1 }, Land.Brick)); break;
                    case 1: world.Edit((spot with { Y = 60 }, Land.Brick), (spot, 0)); break;
                    case 2: host.Call(_ => world.Ground.AskAgain(world.Ground.ChunkOf(spot))); break;
                    case 3 when update % 5 == 0: host.Call(_ => world.Ground.MakeNow(at.X, at.Z, 3)); break;
                }
                host.Call(engine =>
                {
                    world.Ground.Update();
                    if (!world.Ground.GroundIsIn(at.X, 0, at.Z, 1)) return;
                    VoxelAddress here = World.VoxelAt(at.X, 0, at.Z);
                    for (long y = -2; y < 2; y++)
                        Check.That(engine.Voxel.Read(new(world.Session, here with { Y = y })).MaterialSlot == world.Land.At(here with { Y = y }), "what is in is the land's, edits and all");
                });
            }
            // All of the columns, so that the whole of them can be compared.
            host.Call(_ => world.Ground.SetCentres([new(one.X, 0, one.Z, 28), new(other.X, 0, other.Z, 14)]));
            world.UntilAllIsIn();
            world.Until(_ => world.Ground.Went.Count == 0, "the rest had gone");
            world.AgreesWithTheLand(World.VoxelAt(one.X, 0, one.Z), World.VoxelAt(other.X, 0, other.Z));
        }
    }
}
