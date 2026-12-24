using System.Numerics;
using Rusty.Engine;

/// <summary>What a hit leaves without support falls, and the product keeps no copy of the scene to find it.</summary>
internal static class Loosening
{
    private const uint Stone = 1;
    private const uint Lamp = 2;
    private const uint Water = 3;
    private const uint DustBelow = 4;
    private const float Weight = 2000;
    private const float StepSeconds = 1f / 60;
    private static readonly VoxelBodySceneRegion Ground = VoxelBodySceneRegion.Below(0);

    /// <summary>A gate stands on one post, and falls when that goes too. What only it held goes with it.</summary>
    public static void Undermine(IEngineContext engine)
    {
        const float VoxelSize = 0.25f;
        IVoxelService voxels = engine.Voxel;
        using SpatialSession gate = engine.Spatial.CreateSession(new(VoxelSize, 16, VoxelSurfaceMode.GreedyCubes));
        VoxelBodySceneRegion post = new(new(-10, 0, 0), new(-8, 12, 2)), other = new(new(8, 0, 0), new(10, 12, 2)),
            beam = new(new(-10, 12, 0), new(10, 14, 2));
        VoxelAddress lamp = new(0, 11, 0), chain = new(-8, 6, 0);
        VoxelEdit[] built = [.. Filled(new(new(-20, -2, -20), new(20, 0, 20)), Stone), .. Filled(post, Stone),
            .. Filled(other, Stone), .. Filled(beam, Stone), .. Filled(VoxelBodySceneRegion.Of(lamp), Lamp),
            .. Filled(VoxelBodySceneRegion.Of(chain), Lamp)];
        voxels.ApplyEdits(new(gate, built));

        VoxelAddress[] shot = Within(post with { Min = new(-10, 5, 0), Max = new(-8, 8, 2) });
        VoxelLooseResult found = voxels.FindLoose(new(gate, shot, Ground));
        Check.That(found.Pieces.Length == 1 && found.VoxelsOf(found.Pieces.Span[0]).Span.SequenceEqual([chain]),
            "the other post holds the rest");
        // It counts as gone what is still there, so what falls to dust goes in the same edit.
        voxels.ApplyEdits(Cleared(gate, [.. shot, .. found.Voxels.Span]));

        shot = Within(other with { Min = new(8, 5, 0), Max = new(10, 8, 2) });
        VoxelLooseRequest search = new(gate, shot, Ground);
        found = voxels.FindLoose(search);
        VoxelLoosePiece top = found.Pieces.Span[0];
        Check.That(found.Pieces.Length == 1 && top.Count == 80 + 16 + 16 + 1 && top.Region == new VoxelBodySceneRegion(new(-10, 8, 0), new(10, 14, 2)),
            "the beam with what is left of both posts, and the lamp");
        Check.That(voxels.FindLoose(search with { GroundSlots = new[] { Lamp } }).Pieces.IsEmpty, "a lamp that holds, holds all of it");
        VoxelLooseResult limited = voxels.FindLoose(search with { MostVoxels = top.Count - 1 });
        Check.That(limited.Pieces.IsEmpty && limited.TooLargeCount > 0, "too large to fall");

        voxels.ApplyEdits(Cleared(gate, shot));
        using DynamicsWorld world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        VoxelBodyDetachReceipt taken = engine.VoxelBodies.Detach(new(gate, found.VoxelsOf(top)));
        using VoxelBody falling = engine.VoxelBodies.Take(taken.Body);
        Check.That(taken.State.SolidCount == top.Count && voxels.FindLoose(search).Pieces.IsEmpty, "all of it is a body, and nothing else is loose");
        engine.Dynamics.BindWorldCollision(new(world, gate));
        engine.VoxelBodies.Bind(new(falling, world, Weight));
        engine.Dynamics.Step(new(world, StepSeconds, 60, default));
        Check.That(engine.VoxelBodies.Read(falling).Transform.Translation.Y < 8 * VoxelSize - 0.5f, "it falls");
    }

    /// <summary>A boulder of sculpted rock in a pool, whose foot a brush takes away.</summary>
    public static void Carve(IEngineContext engine)
    {
        const VoxelDensityOperation Add = VoxelDensityOperation.Add;
        using SpatialSession rock = engine.Spatial.CreateSession(new(0.25f, 32, VoxelSurfaceMode.DualContouring));
        engine.Voxel.ApplyDensityEdits(new(rock, new[]
        {
            VoxelDensityEdit.Box(new(-6, -1, -6), new(6, 0, 6), Add, Stone),
            VoxelDensityEdit.Box(new(-0.4f, -0.5f, -0.4f), new(0.4f, 2.2f, 0.4f), Add, Stone),
            VoxelDensityEdit.Sphere(new(0, 3, 0), 1.2f, Add, Stone),
        }, default, default));
        var cut = engine.Voxel.ApplyDensityEdits(new(rock, new[]
        {
            VoxelDensityEdit.Sphere(new(0, 1, 0), 0.7f, VoxelDensityOperation.Subtract, Stone),
        }, default, default));
        // The hole fills up. Water holds nothing.
        engine.Voxel.ApplyEdits(new(rock, Filled(new(new(-3, 0, -3), new(3, 8, 3)), Water)
            .Where(edit => engine.Voxel.Read(new(rock, edit.Address)).MaterialSlot == 0).ToArray()));
        VoxelLooseResult found = engine.Voxel.FindLoose(
            new VoxelLooseRequest(rock, VoxelBodySceneRegion.Between(cut.ChangedMin, cut.ChangedMaxInclusive), Ground) with
            {
                IgnoredSlots = new[] { Water },
            });
        VoxelLoosePiece[] boulders = [.. found.Pieces.ToArray().Where(piece => piece.Count >= DustBelow)];
        Check.That(boulders.Length == 1 && boulders[0].Count > 300 && boulders[0].Region.Min.Y > 4, "the boulder and no foot");
        VoxelBodyDetachReceipt taken = engine.VoxelBodies.Detach(new(rock, found.VoxelsOf(boulders[0])));
        using VoxelBody boulder = engine.VoxelBodies.Take(taken.Body);
        Check.That(taken.State.SolidCount == boulders[0].Count && taken.ReconstructedCount == taken.State.SolidCount, "with the surface it had");
    }

    private static VoxelEditTransaction Cleared(SpatialSession session, VoxelAddress[] gone) =>
        new(session, gone.Select(at => new VoxelEdit(VoxelEditKind.Clear, at, 0)).ToArray());

    private static VoxelEdit[] Filled(VoxelBodySceneRegion region, uint slot) =>
        [.. Within(region).Select(at => new VoxelEdit(VoxelEditKind.Set, at, slot))];

    private static VoxelAddress[] Within(VoxelBodySceneRegion region)
    {
        List<VoxelAddress> within = [];
        for (long z = region.Min.Z; z < region.Max.Z; z++)
            for (long y = region.Min.Y; y < region.Max.Y; y++)
                for (long x = region.Min.X; x < region.Max.X; x++)
                    within.Add(new(x, y, z));
        return [.. within];
    }
}
