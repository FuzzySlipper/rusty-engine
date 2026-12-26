using System.Numerics;
using Rusty.Engine;

/// <summary>What a blast broke flies off in no more bits and bursts than its look allows.</summary>
internal static class Splintering
{
    private const float Voxel = 0.125f;

    public static void Run(IEngineContext engine)
    {
        // One voxel each of so many materials, which never lump together.
        Check.That(Fly(engine, new() { MostLumps = 1, MostSplinters = 6 }, Mixed(2)) == (6, 1, 1), "of two materials one lump is shown");
        Check.That(Fly(engine, new() { MostLumps = 60, MostSplinters = 16 }, Mixed(5)) == (16, 3, 5), "the last lump has what is left, and the others only dust");
        Check.That(Fly(engine, new() { MostSplinters = 0 }, Mixed(5)) == (0, 0, 5), "none asked for, none fly");
        Check.That(Fly(engine, new() { MostLumps = 0 }, Mixed(5)) == (0, 0, 0), "no lumps, nothing");
        Check.That(Fly(engine, new() { MostSplinters = 100 }, Wall(20)) is (<= 100 and > 60, _, _), "a wall flies in nearly all the bits there may be");
        BlastBreak[] shard = [.. Wall(1), .. Wall(3).Select(voxel => voxel with { MaterialSlot = 2 })];
        List<Vector3> dust = [];
        Fly(engine, new() { MostLumps = 1 }, shard, dust);
        Check.That(dust.Count == 1 && dust[0].X > 0.1f, "the larger lump is the one shown");

        (uint Bits, int Bursts, int Dust) flew = default;
        using BlastPresentation shot = new(engine, new() { MostSplinters = 10, Vary = (part, burst) => Count(part, burst, ref flew) });
        shot.Break(Vector3.Zero, Vector3.UnitY, 1, 50, new(0.2f));
        Check.That(flew == (10, 1, 1), "a single box keeps to the limit, too");

        flew = default;
        FireChange hot = new() { MaterialSlot = 1, Position = new(1, 2, 3), Size = Voxel, Event = FireEvent.Burnt };
        shot.Crack([hot]);
        Check.That(flew == default, "what burnt away does not fall in splinters");
        shot.Crack([hot, hot with { Event = FireEvent.Broke }]);
        Check.That(flew is { Bits: > 0, Bursts: 1 }, "what the heat cracked does");
    }

    private static (uint Bits, int Bursts, int Dust) Fly(IEngineContext engine, BlastLook look, BlastBreak[] breaks, List<Vector3>? dust = null)
    {
        (uint Bits, int Bursts, int Dust) flew = default;
        using BlastPresentation blasts = new(engine, look with
        {
            Vary = (part, burst) =>
            {
                if (part == BlastPart.Dust) dust?.Add(burst.Anchor.Position);
                return Count(part, burst, ref flew);
            },
        });
        blasts.Break(breaks);
        return flew;
    }

    private static PresentationParticleDescriptor Count(BlastPart part, PresentationParticleDescriptor burst, ref (uint Bits, int Bursts, int Dust) flew)
    {
        if (part == BlastPart.Splinters) flew = (flew.Bits + burst.BurstCount, flew.Bursts + 1, flew.Dust);
        if (part == BlastPart.Dust) flew.Dust++;
        return burst;
    }

    private static BlastBreak[] Mixed(int materials) => [.. Enumerable.Range(0, materials).Select(slot => Broken((uint)slot + 1, Vector3.Zero))];

    private static BlastBreak[] Wall(int wide) =>
        [.. Enumerable.Range(0, wide * wide).Select(at => Broken(1, new Vector3(at % wide, at / wide, 0) * Voxel))];

    private static BlastBreak Broken(uint slot, Vector3 at) => new()
    {
        Kind = BlastBreakKind.Voxel, MaterialSlot = slot, Position = at, Size = Voxel, Velocity = Vector3.UnitX,
    };
}
