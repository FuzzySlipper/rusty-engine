using Rusty.Engine;
using Rusty.Engine.Testing;

internal static class Origin
{
    /// <summary>The world's origin moves again and again while chunks are made and put in: all lies where it should.</summary>
    public static void MovesWhileChunksAreMade(EngineTestHost host)
    {
        using World world = new(host, chunksPerUpdate: 6);
        world.Land.SlowMilliseconds = 1;
        const double Stride = 1_200;
        int moves = 0;
        for (int stop = 1; stop <= 4; stop++)
        {
            double x = stop * Stride;
            host.Call(_ => world.Ground.SetCentres([new(x, 0, 0, Reach: 30), new(x - Stride, 0, 0, Reach: 12)]));
            int calls = 0;
            world.Until(_ => world.Ground.AllIsIn, "all was in", engine =>
            {
                if (calls++ == 3)
                {
                    Check.That(world.Ground.InFlight > 0, "chunks are under way as the origin moves");
                    long metres = (long)x;
                    using WorldOriginPrepared prepared = engine.WorldOrigin.Prepare(new(world.Session, metres, 0, 0, Array.Empty<WorldOriginEntityRow>()));
                    engine.WorldOrigin.Commit(new(prepared));
                    world.Origin = metres;
                    moves++;
                }
                foreach (double at in new[] { x + 3.2, x - 19.8, x - Stride + 4.2 })
                {
                    if (!world.Ground.GroundIsIn(at, 0, 1, 1)) continue;
                    VoxelAddress spot = World.VoxelAt(at, 0, 1);
                    Check.That(world.Under(engine, at, 1.2) == world.Land.Top(spot.X, spot.Z), "what is said to be in is where it should be");
                }
            });
            world.AgreesWithTheLand(World.VoxelAt(x, 0, 0), World.VoxelAt(x - Stride, 0, 0));
            Check.That(world.Walks(x, 0, 40) && world.Walks(x - Stride, 0, 40), "somebody walks at both");
        }
        Check.That(moves == 4, "the origin moved each time");
    }
}
