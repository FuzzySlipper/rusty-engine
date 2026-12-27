using Rusty.Engine;
using Rusty.Engine.Testing;

internal static class Faults
{
    /// <summary>What the sampler throws comes out of the update, and the ground comes once it no longer does.</summary>
    public static void InTheSampler(EngineTestHost host)
    {
        using World world = new(host);
        world.Land.Fails = true;
        host.Call(_ => world.Ground.SetCentres([new(0, 0, 0, Reach: 20)]));
        int thrown = 0;
        for (int call = 0; call < 5_000 && thrown < 3; call++)
        {
            try
            {
                host.Call(_ => world.Ground.Update());
            }
            catch (InvalidDataException)
            {
                thrown++;
            }
            Thread.Sleep(1);
        }
        Check.That(thrown == 3, "it is told each time");
        world.Land.Fails = false;
        for (int call = 0; call < 5_000 && !host.Call(_ => world.Ground.AllIsIn && world.Ground.InFlight == 0); call++)
        {
            try
            {
                host.Call(_ => world.Ground.Update());
            }
            catch (InvalidDataException)
            {
                // One that had already thrown.
            }
            Thread.Sleep(1);
        }
        host.Call(_ => Check.That(world.Ground.AllIsIn, "all came after it"));
        world.AgreesWithTheLand(new VoxelAddress(0, 0, 0));
    }
}
