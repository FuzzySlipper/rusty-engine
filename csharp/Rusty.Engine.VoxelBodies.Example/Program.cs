using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Testing;

using EngineTestHost host = EngineTestHost.Create();
host.Call(Carving.Run);
host.Call(Carving.Shatter);
host.Call(Falling.Run);
host.Call(Floating.Run);
host.Call(Walking.IntoOneThatFalls);
host.Call(Walking.OnOneThatSlides);
host.Call(Walking.OnOneThatGoes);
host.Call(Felling.TakeAndReturn);
host.Call(Felling.Run);
host.Call(Felling.SettleOntoOthers);
host.Call(Felling.BreakRock);
host.Call(Felling.FellFarOut);
host.Call(Loosening.Undermine);
host.Call(Loosening.Carve);
host.Call(Keeping.BurnAndBlast);
host.Call(Keeping.BurnAndBreakOne);
host.Call(Keeping.SwapSupport);
host.Call(Keeping.ByHand);
host.Call(Keeping.ByItsOwnRule);
host.Call(Keeping.ByWeight);
host.Call(Knocking.Run);
host.Call(Keeping.FliesOff);
host.Call(Saving.Run);
host.Call(Splintering.Run);
host.Call(Firelight.Run);
Burning.Run(host);
Struck.Run();
Furnishing.Run();
Naming.Run();
Showing showing = new();
host.Call(showing.Build);
host.Call(showing.Breach);
host.Call(showing.Fall);
host.Call(showing.Repaint);
host.Call(showing.TakeDown);
Resting resting = new();
host.Call(resting.Build);
host.Call(resting.Cut);
int fell = Resting.Until(host, resting.Fall, "the top sleeps");
int rested = Resting.Until(host, resting.Rest, "it is given meshes");
int moved = Resting.Until(host, resting.Shove, "it is a volume again");
host.Call(resting.TakeDown);
Console.WriteLine($"A piece fell for {fell} calls, was meshes after {rested} at rest and a volume after {moved} on the move.");
Console.WriteLine("Voxel bodies were carved, split, dropped, shown, saved, taken from a scene and put back.");

/// <summary>A standing pillar shot through, and the piece that comes off it.</summary>
internal static class Carving
{
    private const uint Concrete = 1;
    private const uint Iron = 2;
    private const uint ScorchedVariant = 1;
    private const double CellSize = 0.125;
    private const float IronResistance = 5;
    private static readonly VoxelBodyCell PillarSize = new(10, 24, 10);

    public static void Run(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        uint pillarCells = PillarSize.X * PillarSize.Y * PillarSize.Z;
        uint[] cells = new uint[pillarCells];
        Array.Fill(cells, Concrete);
        // An iron bar through the pillar's top half.
        for (uint y = 16; y < PillarSize.Y; y++) cells[Index(new VoxelBodyCell(4, y, 4))] = Iron;
        VoxelBodyRegion foot = new(default, PillarSize with { Y = 1 });
        using VoxelBody pillar = bodies.Create(new(PillarSize, CellSize, new Vector3(10, 0, 5), cells, new[] { foot }));

        VoxelBodyReadout stands = bodies.Read(pillar);
        Check.That(stands.State is { Present: true, Moving: false } && stands.State.SolidCount == pillarCells
            && stands.State.SupportCount == 100, "the pillar stands whole on its foot");

        // Scorch alone changes how the cells look.
        VoxelBodyScorch[] scorches = [new(Concrete, ScorchedVariant)];
        Vector3 face = stands.Transform.Translation + new Vector3(0.625f, 1.25f, 1.25f);
        VoxelBodyEditResult soot = bodies.Edit(new VoxelBodyEditRequest(pillar,
            VoxelBodyBrush.Sphere(face, 0.2f, power: -1, scorch: 0)) with { Scorches = scorches });
        Check.That(soot.Changed && soot.ScorchedCount > 0 && soot.DestroyedCount == 0 && soot.Pieces.IsEmpty,
            "a scorch removes nothing");
        Check.That(soot.EditMicroseconds > 0 && soot.PhysicsMicroseconds == 0, "a body in no world costs no physics");
        Check.That(soot.After.OccupancyRevision == soot.Before.OccupancyRevision
            && soot.After.MaterialRevision == soot.Before.MaterialRevision + 1, "only the look changed");

        // Two hits at once: one goes clean through the middle, the other is stopped by the iron.
        VoxelBodyResistance[] resistances = [new(Iron, IronResistance)];
        VoxelBodyBrush[] shots =
        [
            VoxelBodyBrush.Box(stands.Transform.Translation + new Vector3(0.625f, 1.25f, 0.625f),
                new Vector3(1, 0.125f, 1), Quaternion.Identity, power: 1, scorch: 0.125f),
            VoxelBodyBrush.Sphere(stands.Transform.Translation + new Vector3(0.5625f, 2.5625f, 0.5625f), 0.05f, power: 1),
        ];
        VoxelBodyEditRequest volley = new VoxelBodyEditRequest(pillar, shots) with
        {
            Resistances = resistances,
            Scorches = scorches,
            RubbleBelow = 8,
        };
        VoxelBodyEditResult cut = bodies.Edit(volley);
        Check.That(cut.DestroyedCount == 200 && cut.Destroyed.Span[0].Value.MaterialSlot == Concrete,
            "two layers went, and the iron held");
        Check.That(cut.Pieces.Length == 1 && cut.After is { Present: true, Moving: false },
            "the top came off and the foot still stands");
        // No more than a layer of 100 is left scorched below the cut.
        Check.That(cut.ScorchedCount > 100, "the rim of the piece that left is scorched and counted, too");
        VoxelBodyPiece top = cut.Pieces.Span[0];
        Check.That(cut.After.SolidCount + top.State.SolidCount + cut.DestroyedCount == pillarCells,
            "every cell is somewhere");
        Check.That(top.State.Moving && top.Offset == new VoxelBodyCell(0, 11, 0)
            && top.Transform.Translation == stands.Transform.Translation + new Vector3(0, 1.375f, 0),
            "the top is free, where it was");

        // The product takes the piece, tips it over and hits it where it now lies.
        VoxelBody piece = bodies.Take(top.Body);
        Quaternion tipped = Quaternion.CreateFromAxisAngle(Vector3.UnitZ, MathF.PI / 2);
        VoxelBodyReadout lies = bodies.SetPose(new(piece, new Transform(new Vector3(2, 0, 0), tipped, Vector3.One)));
        Check.That(lies.State.PoseRevision > top.State.PoseRevision, "it moved");
        // Its own up now points along the world's -X, so the bar's far end is at x = 2 - 13 cells.
        Vector3 barEnd = new Vector3(2 - 12.5f * 0.125f, 4.5f * 0.125f, 4.5f * 0.125f);
        VoxelBodyEditResult second = bodies.Edit(new VoxelBodyEditRequest(top.Body,
            VoxelBodyBrush.Sphere(barEnd, 0.05f, power: IronResistance)) with { Resistances = resistances });
        Check.That(second.DestroyedCount == 1 && second.Destroyed.Span[0].Value.MaterialSlot == Iron,
            "the iron's end, and nothing else");
        ReadOnlySpan<VoxelBodyCellValue> left = bodies.ReadCells(piece).Span;
        VoxelBodyCell end = new(4, 12, 4);
        Check.That(left[(int)(end.X + PillarSize.X * (end.Y + lies.Size.Y * end.Z))].MaterialSlot == 0,
            "the cell read back is empty");

        // A shot that finishes a body, and one that arrives after it.
        VoxelBodyEditRequest blast = new(piece, VoxelBodyBrush.Sphere(Vector3.Zero, 100, power: 100));
        VoxelBodyEditResult gone = bodies.Edit(blast);
        Check.That(gone.Changed && !gone.After.Present && gone.DestroyedCount == gone.Before.SolidCount,
            "nothing is left of it");
        Check.That(!bodies.Edit(blast).Changed && !bodies.Read(piece).State.Present && bodies.ReadCells(piece).IsEmpty,
            "hitting it again does nothing");
        piece.Dispose();

        VoxelBodyReference name = pillar;
        pillar.Dispose();
        Check.That(!bodies.Read(name).State.Present, "a disposed body is gone");

        Check.Refused(() => bodies.Read(new VoxelBodyReference(1000)), "a name no body ever had");
        Check.Refused(() => bodies.Create(new(PillarSize, CellSize, Vector3.Zero, new uint[3])), "too few cells");
        Check.Refused(() => bodies.Create(new(new(1, 1, 1), CellSize, Vector3.Zero, new uint[1])), "no solid cell");
    }

    /// <summary>A thin rail broken in many places at once: what is too small to live comes back as rubble.</summary>
    public static void Shatter(IEngineContext engine)
    {
        const float Cell = 0.125f;
        uint[] rail = Enumerable.Range(0, 32).Select(x => x < 16 ? Concrete : Iron).ToArray();
        using VoxelBody body = engine.VoxelBodies.Create(new(new VoxelBodyCell(32, 1, 1), CellSize, Vector3.Zero, rail));
        // Cells 3, 14 and 18 go: runs of 3, 10, 3 and 13 are left.
        VoxelBodyBrush[] hits = new[] { 3, 14, 18 }
            .Select(x => VoxelBodyBrush.Sphere(new Vector3((x + 0.5f) * Cell, 0.5f * Cell, 0.5f * Cell), 0.01f)).ToArray();
        VoxelBodyEditResult broken = engine.VoxelBodies.Edit(new VoxelBodyEditRequest(body, hits) with { RubbleBelow = 5 });
        Check.That(broken.After.SolidCount == 13 && broken.Pieces.Length == 1 && broken.Rubble.Length == 2,
            "the largest run is still the body, one is a piece and two are rubble");
        VoxelBodyRubble mixed = broken.Rubble.Span[1];
        ReadOnlyMemory<VoxelBodyMaterialCount> madeOf = broken.MaterialsOf(mixed);
        Check.That(mixed.SolidCount == 3 && madeOf.Length == 2
            && madeOf.Span[0] == new VoxelBodyMaterialCount(new(Concrete, 0), 1)
            && madeOf.Span[1] == new VoxelBodyMaterialCount(new(Iron, 0), 2), "the rubble says what it was made of");
        Check.That(Vector3.Distance(mixed.Center, new Vector3(16.5f * Cell, 0.5f * Cell, 0.5f * Cell)) < 1e-6f,
            "and where it was");
        Check.That(broken.Regions.Length == 2 && broken.Regions.Span[0].Size.X == 16, "the changes by block");
        engine.VoxelBodies.Take(broken.Pieces.Span[0].Body).Dispose();
    }

    private static uint Index(VoxelBodyCell cell) => cell.X + PillarSize.X * (cell.Y + PillarSize.Y * cell.Z);
}

internal static class Check
{
    public static void That(bool holds, string what)
    {
        if (!holds) throw new InvalidOperationException($"Not so: {what}.");
    }

    public static void Near(float value, float expected, string what) =>
        That(MathF.Abs(value - expected) <= 1e-3f * MathF.Max(1, MathF.Abs(expected)), $"{what}: {value}, not {expected}");

    public static void Refused(Action call, string what)
    {
        try
        {
            call();
        }
        catch (EngineCallException)
        {
            return;
        }
        throw new InvalidOperationException($"The Engine took {what}.");
    }
}
