using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>A gate that burns and is blown up, and what the SDK's <see cref="VoxelUpkeep"/> makes of it.</summary>
internal static class Keeping
{
    private const uint Stone = 1;
    private const uint Wood = 2;
    private const uint Char = 3;
    private const uint SmallestBody = 6;
    private const float VoxelSize = 0.25f;
    private const float StepSeconds = 1f / 60;
    private const ulong Door = 7, Hatch = 11;
    private static readonly VoxelBodySceneRegion Floor = new(new(-20, -2, -20), new(20, 0, 20)), Left = new(new(-10, 0, 0), new(-8, 12, 2)),
        Right = new(new(8, 0, 0), new(10, 12, 2)), Beam = new(new(-10, 12, 0), new(10, 14, 2));

    /// <summary>The right post burns, the left one is blown out, and the beam comes down once, in one piece.</summary>
    public static void BurnAndBlast(IEngineContext real)
    {
        using Gate gate = new(real);
        VoxelUpkeep kept = gate.Kept;
        Check.That(kept.Follow() is { Changed: false, Edits.IsEmpty: true, Came.Count: 0 }, "nothing happened yet");

        gate.Told.Burnt = [.. Within(new(new(8, 5, 0), new(10, 8, 2))).Select(at => Burn(at)), Turn(new(8, 4, 0), FireEvent.Charred, Char)];
        VoxelUpkeepResult burnt = kept.Follow();
        gate.Told.Broken = [new(BlastBreakKind.Solid, Wood, default, Door, Vector3.Zero, 0, Vector3.UnitX)];
        Check.That(kept.Follow() is { Changed: false, Came.Count: 0, Broken.Length: 1 } && gate.Told.Removed.SequenceEqual([Door]), "nothing came loose, and the door is out of the place");
        Check.That(burnt.Changed && burnt.Came.Count == 0 && burnt.Edits.Length == 13 && burnt.Burnt.Length == 13, "the other post holds the beam");
        Check.That(burnt.Region == new VoxelBodySceneRegion(new(8, 4, 0), new(10, 8, 2)), "the box that changed");
        Check.That(gate.Slot(new(8, 4, 0)) == Char && gate.Slot(new(8, 5, 0)) == 0, "charred and gone");

        // A shutter that burnt through goes too, one that only caught or is of another place stays, and a cracked voxel is gone.
        gate.Told.Burnt = [Panel(1, 8, FireEvent.Burnt), Panel(1, 9, FireEvent.Caught) with { Solid = true }, Panel(2, 10, FireEvent.Broke), Turn(new(9, 4, 0), FireEvent.Broke, Wood)];
        VoxelUpkeepResult hot = kept.Follow();
        Check.That(hot.Edits.Length == 1 && gate.Slot(new(9, 4, 0)) == 0 && hot.Solids is [8] && gate.Told.Removed is [Door, 8], "what heat did to solids and glass");
        Check.That(!kept.Follow().Changed, "nothing hung on that");

        // Water breaks a hatch and a voxel in the update in which a blast breaks another.
        VoxelAddress wet = new(9, 1, 1), dry = new(9, 1, 0);
        (gate.Told.Broken, gate.Told.Pressed) = ([Break(dry)], [new(BlastBreakKind.Solid, Wood, default, Hatch, Vector3.Zero, 0, Vector3.UnitX), Break(wet)]);
        VoxelUpkeepResult pressed = kept.Follow();
        Check.That(pressed is { Broken.Length: 3, Pressed.Length: 2, Edits.Length: 2, Solids: [Hatch] } && gate.Slot(wet) == 0 && gate.Slot(dry) == 0, "what gave way under water goes with what was blown out");
        Check.That(!kept.Follow().Changed, "and the post stands on the rest");

        // A layer of a post is blown out above another, and what is left between them is too small to fall.
        VoxelAddress crumb = new(-10, 6, 0);
        gate.Told.Broken = [.. Within(new(new(-10, 5, 0), new(-8, 8, 2))).Where(at => at != crumb).Select(Break)];
        VoxelUpkeepResult broke = kept.Follow();
        Check.That(broke.Changed && broke.Edits.Length == 11 && broke.Came.Count == 0 && gate.Slot(crumb) != 0, "the layer is gone, and the rest hangs there for an update");
        // Of what is told while the beam falls, the beam takes its own along, and the rest is for the update after.
        VoxelAddress stump = new(8, 3, 0), chars = new(0, 12, 0);
        gate.Told.Burnt = [Burn(stump), Turn(chars, FireEvent.Charred, Char)];
        VoxelUpkeepResult blown = kept.Follow();
        Check.That(blown.Came.Count == 1 && blown.Crumbs == 1 && gate.Slot(crumb) == 0, "the beam falls, and the crumb is gone");
        Check.That(blown.Burnt.Length == 2 && gate.Slot(stump) == Wood && gate.Slot(chars) == 0, "what else burns is told at once");
        LooseVoxelBody beam = blown.Came[0];
        Check.That(beam == kept.Find(beam.Body) && real.VoxelBodies.Read(beam.Body).State.SolidCount == 80 + 16 + 16, "with what is left of the posts' tops");
        Check.That(blown.Edits.Length == 1 + 1 + 80 + 32 && blown.Edits.ToArray().All(edit => gate.Slot(edit.Address) == 0), "all that is not there any more is told");
        Check.That(blown.Region == new VoxelBodySceneRegion(new(-10, 6, 0), new(10, 14, 2)), "and the box it was in");
        Check.That(real.VoxelBodies.ReadPresentation(gate.Drawn).BodyCount == 1, "the beam is drawn");

        Check.That(kept.Follow().Edits.Length == 1 && gate.Slot(stump) == 0, "and made so an update later");

        gate.Step(90);
        // On what still stands of the posts, five voxels of each.
        float lies = real.VoxelBodies.Read(beam.Body).Transform.Translation.Y;
        Check.That(lies < 6 * VoxelSize && lies > 4 * VoxelSize, $"it fell onto the stumps: {lies}");

        // The beam burns through and falls in two, both of which the product can push and float.
        VoxelBodyReadout read = real.VoxelBodies.Read(beam.Body);
        gate.Told.Burnt = [.. Enumerable.Range(0, (int)(read.Size.Y * read.Size.Z)).Select(at =>
            Burn(beam.Body, new(9, (uint)at % read.Size.Y, (uint)at / read.Size.Y)))];
        VoxelUpkeepResult through = kept.Follow();
        Check.That(!through.Changed && through.Came.Count == 1 && kept.Bodies.Count == 2, "it burnt through");
        LooseVoxelBody half = through.Came[0];
        Check.That(real.VoxelBodies.Read(half.Body).DynamicsBody == half.Moving && real.VoxelBodies.ReadPresentation(gate.Drawn).BodyCount == 2, "the other half moves and is drawn");

        // And a blast takes all of that half.
        BlastBreak[] BreakAll(VoxelBody body) => [.. gate.CellsOf(body).Select(middle => new BlastBreak(BlastBreakKind.Body, Wood, default, body.Handle.Value, middle, VoxelSize, default))];
        gate.Told.Broken = BreakAll(half.Body);
        VoxelUpkeepResult gone = kept.Follow();
        Check.That(gone.Went.SequenceEqual([(VoxelBodyReference)half.Body]) && kept.Bodies.Count == 1 && !real.VoxelBodies.Read(half.Body).State.Present, "nothing is left of it");

        // The rest burns up in the update in which a blast breaks it too.
        read = real.VoxelBodies.Read(beam.Body);
        gate.Told.Broken = BreakAll(beam.Body);
        gate.Told.Burnt = [.. Enumerable.Range(0, (int)(read.Size.X * read.Size.Y * read.Size.Z)).Select(at => Burn(beam.Body,
            new((uint)at % read.Size.X, (uint)at / read.Size.X % read.Size.Y, (uint)at / (read.Size.X * read.Size.Y))))];
        Check.That(kept.Follow().Went.SequenceEqual([(VoxelBodyReference)beam.Body]) && kept.Bodies.Count == 0, "and nothing of the other");
    }

    /// <summary>Fire and a blast take from the same bodies in one update, and neither loses what the other did.</summary>
    public static void BurnAndBreakOne(IEngineContext real)
    {
        const uint Length = 21, Through = 11;
        using Gate gate = new(real);
        VoxelUpkeep kept = gate.Kept;
        LooseVoxelBody Plank(float z) => kept.Keep(real.VoxelBodies.Create(
            new VoxelBodyCreateRequest(new(Length, 1, 1), VoxelSize, new Vector3(0, 0, z), Enumerable.Repeat(Wood, (int)Length).ToArray())));
        LooseVoxelBody plank = Plank(3), other = Plank(4);
        FireChange Burnt(LooseVoxelBody of, uint x) => new(default, of.Body, new(x, 0, 0), default, default, VoxelSize, FireEvent.Burnt, 0, false, false);
        FireChange Charred(LooseVoxelBody of, uint x) => new(default, of.Body, new(x, 0, 0), default, default, VoxelSize, FireEvent.Charred, Char, true, false);
        BlastBreak Broken(LooseVoxelBody of, int x) => new(BlastBreakKind.Body, Wood, default, of.Body.Handle.Value, gate.CellsOf(of.Body).ElementAt(x), VoxelSize, default);

        // The end breaks off what comes away as another body when the plank burns through.
        gate.Told.Burnt = [Burnt(plank, Through), Charred(plank, 0), Charred(plank, 1)];
        gate.Told.Broken = [Broken(plank, (int)Length - 1), Broken(plank, 1), Broken(plank, 0)];
        VoxelUpkeepResult both = kept.Follow();
        uint Cells(LooseVoxelBody of) => real.VoxelBodies.Read(of.Body).State.SolidCount;
        Check.That(both.Came.Count == 1 && Cells(plank) == Through - 2 && Cells(both.Came[0]) == Length - Through - 2,
            $"both ends are gone, one of which had just charred: {Cells(plank)}, {string.Join(' ', both.Came.Select(Cells))}");

        // And where the fire only chars, the blast still breaks it.
        gate.Told.Burnt = [Charred(other, 4), Charred(other, 10)];
        gate.Told.Broken = [Broken(other, 10)];
        both = kept.Follow();
        Check.That(both.Came.Count == 1 && Cells(other) == 10 && Cells(both.Came[0]) == 10, "it breaks in two where it charred");
    }

    /// <summary>What another support holds stays up, however that got there.</summary>
    public static void SwapSupport(IEngineContext real)
    {
        const int Length = 10;
        using Gate gate = new(real);
        VoxelUpkeep kept = gate.Kept;
        VoxelAddress post = new(0, 0, 10), next = new(1, 0, 10), last = new(2, 0, 10);
        VoxelBodySceneRegion roof = new(new(0, 1, 10), new(Length, 2, 11));
        static VoxelEdit Put(VoxelAddress at) => new(VoxelEditKind.Set, at, Wood);
        static VoxelEdit Take(VoxelAddress at) => new(VoxelEditKind.Clear, at, 0);
        bool Stands(VoxelUpkeepResult did) => did.Came.Count == 0 && did.Crumbs == 0 && Within(roof).All(at => gate.Slot(at) == Wood);
        Check.That(Stands(kept.Edit([Put(post), .. Within(roof).Select(Put)])), "a roof on a post");
        Check.That(Stands(kept.Edit([Take(post), Put(next)])) && gate.Slot(post) == 0, "one post for another");
        Check.That(Stands(kept.Edit([Take(next), Put(next)])), "the same anew");

        // The post is blown out, and there is one again before anything fell.
        gate.Told.Broken = [Break(next)];
        Check.That(Stands(kept.Follow()) && gate.Slot(next) == 0, "it falls an update later");
        Check.That(Stands(kept.Edit([Put(next)])) && Stands(kept.Follow()), "but for a new post");
        gate.Told.Broken = [Break(next)];
        kept.Follow();
        real.Voxel.ApplyEdits(new(gate.Session, new[] { Put(next) }));
        Check.That(Stands(kept.Changed(VoxelBodySceneRegion.Of(next))) && Stands(kept.Follow()), "which the product may set by itself");

        // What is set on a piece that falls goes with it, and so does a crumb.
        VoxelUpkeepResult falls = kept.Edit([Take(next), Put(new(0, 2, 10)), Put(last), Take(last)]);
        Check.That(falls.Came.Count == 1 && real.VoxelBodies.Read(falls.Came[0].Body).State.SolidCount == Length + 1, "with what was put on it");
        kept.Edit([Put(post), Put(new(0, 1, 10))]);
        falls = kept.Edit([Take(post), Put(next)]);
        Check.That(falls.Came.Count == 0 && falls.Crumbs == 1 && gate.Slot(new(0, 1, 10)) == 0 && gate.Slot(next) == Wood, "a crumb goes though something is set");
        Check.That(falls.Edits.Length == 3 && falls.Changed, "and all three are told");
    }

    /// <summary>The product shoots, builds and digs by itself, and has its own bodies.</summary>
    public static void ByHand(IEngineContext real)
    {
        using Gate gate = new(real);
        VoxelUpkeep kept = gate.Kept;
        Check.That(kept.Edit(Clear(new(new(8, 5, 0), new(10, 8, 2)))).Came.Count == 0, "one post holds");
        kept.Rules = kept.Rules with { MostVoxels = 100 };
        VoxelUpkeepResult stays = kept.Edit(Clear(new(new(-10, 5, 0), new(-8, 6, 2))));
        Check.That(stays.Came.Count == 0 && stays.TooLarge > 0, "what is too large stays up");
        kept.Rules = kept.Rules with { MostVoxels = 0 };

        // The Engine makes a change by itself, and the product says where.
        real.Voxel.ApplyEdits(new(gate.Session, Clear(new(new(-10, 6, 0), new(-8, 7, 2)))));
        VoxelUpkeepResult falls = kept.Changed(new(new(-10, 6, 0), new(-8, 7, 2)));
        Check.That(falls.Changed && falls.Came.Count == 1 && falls.Edits.Length == 80 + 16 + 20, "and then it falls");

        VoxelBody table = real.VoxelBodies.Create(new VoxelBodyCreateRequest(new(8, 1, 4), VoxelSize, new Vector3(0, 0, 3), Enumerable.Repeat(Wood, 32).ToArray()));
        LooseVoxelBody stands = kept.Keep(table);
        Check.That(gate.Told.Burns.SequenceEqual([(VoxelBodyReference)table]) && kept.Bodies.Count == 2, "it burns with the rest");
        IReadOnlyList<LooseVoxelBody> halves = kept.Take(real.VoxelBodies.Edit(new VoxelBodyEditRequest(table,
            VoxelBodyBrush.Box(new Vector3(4 * VoxelSize, 0, 3), new Vector3(VoxelSize / 2, 1, 2), Quaternion.Identity))));
        Check.That(halves.Count == 1 && kept.Bodies.Count == 3 && kept.Find(table) == stands, "a shot breaks it in two");
        Check.That(kept.Release(table) == stands && kept.Bodies.Count == 2, "and the product has one back");
        stands.Body.Dispose();
    }

    /// <summary>A product whose beams carry only so far says itself what falls.</summary>
    public static void ByItsOwnRule(IEngineContext real)
    {
        using Gate gate = new(real);
        VoxelAddress[] end = Within(new(new(-7, 12, 0), new(-4, 14, 2))), bit = [new(-3, 12, 0)];
        ReadOnlyMemory<VoxelAddress>[] loose = [end, bit];
        IReadOnlyList<VoxelEdit>? asked = null;
        gate.Kept.Rules = gate.Kept.Rules with
        {
            Loosens = edits =>
            {
                asked = [.. edits];
                return loose;
            },
        };
        VoxelUpkeepResult falls = gate.Kept.Edit([new(VoxelEditKind.Clear, new(-8, 12, 0), 0)]);
        Check.That(asked!.Count == 1 && falls.Came.Count == 1 && falls.Crumbs == 1 && falls.Edits.Length == 1 + 1 + end.Length, "as it said");

        // Pieces may come in any order, or empty, and take along what chars on them while they fall.
        VoxelAddress chars = new(1, 12, 0);
        VoxelAddress[] next = [.. Within(new(new(0, 12, 0), new(3, 14, 2))).Reverse()];
        loose = [];
        gate.Told.Burnt = [Burn(new(-1, 12, 0))];
        gate.Kept.Follow();
        loose = [next, default];
        gate.Told.Burnt = [Turn(chars, FireEvent.Charred, Char)];
        falls = gate.Kept.Follow();
        Check.That(falls.Came.Count == 1 && real.VoxelBodies.Read(falls.Came[0].Body).State.SolidCount == next.Length && gate.Slot(chars) == 0, "charred and all");
        loose = [];
        Check.That(gate.Kept.Follow().Edits.IsEmpty && gate.Slot(chars) == 0, "and nothing of it is put back");
    }

    /// <summary>What falls weighs what it is made of, before and after it breaks and burns.</summary>
    public static void ByWeight(IEngineContext real)
    {
        const float StoneDensity = 2_300, WoodDensity = 500, CharDensity = 200, Cell = VoxelSize * VoxelSize * VoxelSize;
        using Gate gate = new(real);
        VoxelUpkeep kept = gate.Kept;
        // Stone and char are as heavy as blasts take them for.
        MatterTable matters = new() { [Stone] = Matters.Stone, [Wood] = Matters.Boards(Char) with { Weighs = WoodDensity }, [Char] = Matters.Char };
        kept.Rules = kept.Rules with { Weights = matters.Weights };
        // A beam that is stone on its left half.
        kept.Edit([.. Within(new(new(-10, 12, 0), new(0, 14, 2))).Select(at => new VoxelEdit(VoxelEditKind.Set, at, Stone))]);
        LooseVoxelBody beam = kept.Edit([.. Clear(new(new(-10, 11, 0), new(-8, 12, 2))), .. Clear(new(new(8, 11, 0), new(10, 12, 2)))]).Came.Single();
        MassProperties mass = Mass(beam);
        Check.That(MathF.Abs(mass.Mass / (40 * Cell * (StoneDensity + WoodDensity)) - 1) < 1e-5f, $"half stone and half wood: {mass.Mass}");
        float middle = VoxelSize * (5 * StoneDensity + 15 * WoodDensity) / (StoneDensity + WoodDensity);
        Check.That(MathF.Abs(mass.CenterOfMass.X - middle) < 1e-4f && middle < 10 * VoxelSize, $"it balances in the stone: {mass.CenterOfMass}");

        // Its last voxels of wood char, and it breaks where the wood begins.
        VoxelBodyReadout read = real.VoxelBodies.Read(beam.Body);
        VoxelBodyCell[] ends = [.. Row(18, read.Size), .. Row(19, read.Size)];
        real.VoxelBodies.Edit(new VoxelBodyEditRequest(beam.Body, ends.Select(cell => new VoxelBodyCellEdit(cell, Char, 0)).ToArray()));
        LooseVoxelBody other = kept.Take(real.VoxelBodies.Edit(new VoxelBodyEditRequest(beam.Body,
            Row(10, read.Size).Select(cell => new VoxelBodyCellEdit(cell, 0, 0)).ToArray()))).Single();
        float[] halves = [.. new[] { beam, other }.Select(half => Mass(half).Mass / Cell).Order()];
        Check.That(MathF.Abs(halves[0] - (28 * WoodDensity + 8 * CharDensity)) < 0.1f && MathF.Abs(halves[1] - 40 * StoneDensity) < 0.1f, $"each half weighs its own: {halves[0]}, {halves[1]}");
        float before = Mass(other).Mass;
        real.VoxelBodies.SetProperties(new(other.Body, new VoxelBodyProperties(Density: 1)));
        Check.That(Mass(other).Mass == before, "and keeps that when its properties change");

        MassProperties Mass(LooseVoxelBody of) => real.Dynamics.Read(new DynamicsReadRequest(of.Moving)).MassProperties;
        static IEnumerable<VoxelBodyCell> Row(uint x, VoxelBodyCell size) =>
            Enumerable.Range(0, (int)(size.Y * size.Z)).Select(at => new VoxelBodyCell(x, (uint)at % size.Y, (uint)at / size.Y));
    }

    private static FireChange Turn(VoxelAddress at, FireEvent what, uint slot) => new() { Address = at, Event = what, MaterialSlot = slot, Solid = what == FireEvent.Charred };

    private static FireChange Burn(VoxelAddress at) => Turn(at, FireEvent.Burnt, 0);

    private static FireChange Burn(VoxelBodyReference body, VoxelBodyCell cell) => new() { Body = body, BodyCell = cell, Event = FireEvent.Burnt };

    private static FireChange Panel(ulong place, ulong id, FireEvent what) => new() { Panel = new(place, id), Event = what };

    private static BlastBreak Break(VoxelAddress at) => new(BlastBreakKind.Voxel, Wood, at, 0, Vector3.Zero, VoxelSize, Vector3.UnitX);

    private static VoxelEdit[] Clear(VoxelBodySceneRegion region) => [.. Within(region).Select(at => new VoxelEdit(VoxelEditKind.Clear, at, 0))];

    private static VoxelAddress[] Within(VoxelBodySceneRegion region)
    {
        List<VoxelAddress> within = [];
        for (long z = region.Min.Z; z < region.Max.Z; z++)
            for (long y = region.Min.Y; y < region.Max.Y; y++)
                for (long x = region.Min.X; x < region.Max.X; x++)
                    within.Add(new(x, y, z));
        return [.. within];
    }

    /// <summary>What goes flies off where the rules say so: each as what took it has it fly, and no more of it than they say.</summary>
    public static void FliesOff(IEngineContext real)
    {
        const uint Most = 40, Length = 30;
        using Gate gate = new(real);
        VoxelUpkeep kept = gate.Kept;
        List<VoxelEditTransaction> edits = [];
        List<VoxelBodyEditRequest> cuts = [];
        int cellReads = 0;
        gate.Told.Voxel = Heard<IVoxelService>.Of(real.Voxel, asked => { if (asked is VoxelEditTransaction edit) edits.Add(edit); });
        gate.Told.VoxelBodies = Heard<IVoxelBodiesService>.Of(real.VoxelBodies, asked =>
        {
            if (asked is VoxelBodyEditRequest cut) cuts.Add(cut);
            else if (asked is VoxelBodyCellReadRequest) cellReads++;
        });
        VoxelAddress burns = new(8, 9, 0), cracks = new(9, 9, 0), breaks = new(8, 7, 0), shot = new(-10, 8, 0);
        void Tell()
        {
            gate.Told.Burnt = [Burn(burns), Turn(cracks, FireEvent.Broke, Wood)];
            gate.Told.Broken = [Break(breaks) with { Velocity = new(3, 0, 0) }];
        }

        // Nobody asked for any.
        Tell();
        kept.Follow();
        Check.That(edits is [{ Debris: var none, DebrisHits.IsEmpty: true }] && none == VoxelDebris.None, "what goes is gone");
        kept.Follow();
        edits.Clear();

        MatterTable matters = new() { [Wood] = Matters.Boards(Char), [Stone] = Matters.Stone };
        kept.Rules = kept.Rules with { Debris = new(Most), DebrisMatters = matters.Debris };
        (burns, cracks, breaks) = (new(8, 5, 0), new(9, 5, 0), new(8, 3, 0));
        Tell();
        kept.Follow();
        VoxelEditTransaction told = edits.Single();
        Check.That(told.Debris.Most == Most && told.DebrisMatters.ToArray() is [{ MaterialSlot: Stone }, { MaterialSlot: Wood, Halves: > 0 }], "as the rules say");
        VoxelDebrisHit Flew(VoxelAddress at) => told.DebrisHits.Span[Array.FindIndex(told.Edits.ToArray(), edit => edit.Address == at)];
        Check.That(Flew(burns) == VoxelDebrisHit.Burnt && Flew(cracks) == VoxelDebrisHit.Drops && Flew(breaks) == new VoxelDebrisHit(new Vector3(3, 0, 0)),
            "little is left of what burnt, what cracked drops, and what broke flies as it was blown");
        List<VoxelDebrisHit> hits = [];
        new ReadOnlyMemory<FireChange>([Burn(burns), Turn(cracks, FireEvent.Charred, Char)]).AddDebris(hits);
        new ReadOnlyMemory<BlastBreak>([Break(breaks)]).AddDebris(hits);
        Check.That(hits.Count == 3 && hits[0] == VoxelDebrisHit.Burnt, "one for each edit, for a product that makes them itself");
        kept.Follow();
        edits.Clear();

        // A shot, with the push it gives, cuts a crumb off, which drops.
        VoxelAddress crumb = new(-10, 9, 0);
        VoxelDebrisHit push = new(new Vector3(0, 0, 5));
        VoxelUpkeepResult hole = kept.Edit([.. Within(new(new(-10, 8, 0), new(-8, 11, 2))).Where(at => at != crumb).Select(at => new VoxelEdit(VoxelEditKind.Clear, at, 0))], push);
        told = edits.Single();
        Check.That(hole.Crumbs == 1 && Flew(shot) == push && Flew(crumb) == VoxelDebrisHit.Drops, "the shot pushes what it took, and not the crumb");

        // What breaks of bodies shares what is to fly.
        LooseVoxelBody Plank(float z) => kept.Keep(real.VoxelBodies.Create(
            new VoxelBodyCreateRequest(new(Length, 1, 1), VoxelSize, new Vector3(0, 0, z), Enumerable.Repeat(Wood, (int)Length).ToArray())));
        BlastBreak[] Broken(LooseVoxelBody of, int count) => [.. gate.CellsOf(of.Body).Take(count).Select(at =>
            new BlastBreak(BlastBreakKind.Body, Wood, default, of.Body.Handle.Value, at, VoxelSize, Vector3.UnitY))];
        gate.Told.Broken = [.. Broken(Plank(3), 25), .. Broken(Plank(4), 1)];
        kept.Follow();
        Check.That(cuts.Select(cut => cut.Debris.Most).SequenceEqual([Most * 25 / 26, 12u]) && cuts[0].DebrisHits.Length == 25
            && cuts[0].DebrisHits.Span[0] == new VoxelDebrisHit(Vector3.UnitY), "each has its share, and one that is hardly hit some");

        // So does what a blow bites off, the way the blow went.
        cuts.Clear();
        cellReads = 0;
        gate.Told.Broken = [];
        kept.Rules = kept.Rules with { Knocks = matters.Knocks };
        LooseVoxelBody struck = Plank(5);
        kept.Strike(default(DynamicsRayHit) with { Hit = true, VoxelBody = struck.Body, Point = new(VoxelSize / 2, VoxelSize / 2, 5), Normal = -Vector3.UnitZ }, Vector3.UnitZ * 10, 350);
        Check.That(cuts is [{ Debris.Most: Most, DebrisHits: { Length: 1 } bitten }] && bitten.Span[0].Push is { X: 0, Z: > 0 }, "what a blow bites off flies the way it went");
        Check.That(cellReads == 1, "Strike reads the struck cell directly via ReadCell instead of copying all cells");

        VoxelUpkeepRules fine = new VoxelUpkeepRules().ScaledForVoxelSize(0.03125);
        Check.That(fine.MostVoxels > 400_000 && fine.SmallestBody > 200, "ScaledForVoxelSize scales MostVoxels and SmallestBody for 3 cm voxels");
    }

    /// <summary>A service of the Engine, and what it is asked.</summary>
    public class Heard<T> : System.Reflection.DispatchProxy where T : class
    {
        private T _real = null!;
        private Action<object?> _hears = _ => { };

        public static T Of(T real, Action<object?> hears)
        {
            T heard = Create<T, Heard<T>>();
            ((Heard<T>)(object)heard)._real = real;
            ((Heard<T>)(object)heard)._hears = hears;
            return heard;
        }

        protected override object? Invoke(System.Reflection.MethodInfo? method, object?[]? asked)
        {
            if (asked is [var request, ..]) _hears(request);
            return method!.Invoke(_real, asked);
        }
    }

    private sealed class Gate : IDisposable
    {
        private readonly IEngineContext _real;
        private readonly Material _look;
        private readonly DynamicsWorld _world;

        public Gate(IEngineContext real)
        {
            _real = real;
            Session = real.Spatial.CreateSession(new(VoxelSize, 16, VoxelSurfaceMode.GreedyCubes));
            real.Voxel.ApplyEdits(new(Session, new[] { Set(Floor, Stone), Set(Left, Wood), Set(Right, Wood), Set(Beam, Wood) }.SelectMany(part => part).ToArray()));
            _world = real.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
            real.Dynamics.BindWorldCollision(new(_world, Session));
            _look = real.Graphics.CreateMaterial(new MaterialRequest(new Color(0.6f, 0.4f, 0.2f, 1), default, 0.9f, new Color(1, 1, 1, 1), Vector3.Zero, 0, false));
            VoxelSceneMaterialBinding[] looks = [new(Wood, _look)];
            Drawn = real.VoxelBodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(looks));
            Told = new(real);
            Kept = new(Told, Session, _world)
            {
                Drawn = Drawn, Place = new(new(1), () => { }), Fire = new(new(1), () => { }), Blast = new(new(1), () => { }),
                Rules = new() { Ground = new[] { VoxelBodySceneRegion.Below(0) }, SmallestBody = SmallestBody },
            };
        }

        public SpatialSession Session { get; }
        public VoxelBodyPresentation Drawn { get; }
        public Told Told { get; }
        public VoxelUpkeep Kept { get; }

        public uint Slot(VoxelAddress at) => _real.Voxel.Read(new(Session, at)).MaterialSlot;

        public void Step(uint steps) => _real.Dynamics.Step(new(_world, StepSeconds, steps, default));

        /// <summary>Where the middles of a body's cells are.</summary>
        public IEnumerable<Vector3> CellsOf(VoxelBody body)
        {
            VoxelBodyReadout read = _real.VoxelBodies.Read(body);
            return Enumerable.Range(0, (int)(read.Size.X * read.Size.Y * read.Size.Z)).Select(at => read.Transform.Translation + Vector3.Transform(
                new Vector3(at % read.Size.X + 0.5f, at / read.Size.X % read.Size.Y + 0.5f, at / (read.Size.X * read.Size.Y) + 0.5f) * VoxelSize, read.Transform.Rotation));
        }

        public void Dispose()
        {
            Kept.Dispose();
            Drawn.Dispose();
            _look.Dispose();
            _world.Dispose();
            Session.Dispose();
        }

        private static VoxelEdit[] Set(VoxelBodySceneRegion region, uint slot) => [.. Within(region).Select(at => new VoxelEdit(VoxelEditKind.Set, at, slot))];
    }

    /// <summary>The Engine with a fire, a blast and a place's water that say what the test has them say.</summary>
    private sealed class Told(IEngineContext real) : EngineFake, IEngineContext, IFireService, IBlastService, IPlaceWaterService, IVoxelPlaceService
    {
        public FireChange[] Burnt { get; set; } = [];
        public BlastBreak[] Broken { get; set; } = [];
        public BlastBreak[] Pressed { get; set; } = [];
        public List<ulong> Removed { get; } = [];
        public List<VoxelBodyReference> Burns { get; } = [];

        public IVoxelService Voxel { get; set; } = real.Voxel;
        public IVoxelBodiesService VoxelBodies { get; set; } = real.VoxelBodies;

        IDynamicsService IEngineContext.Dynamics => real.Dynamics;

        ReadOnlyMemory<FireChange> IFireService.ReadChanges(Fire fire)
        {
            FireChange[] told = Burnt;
            Burnt = [];
            return told;
        }

        void IFireService.SetBodies(FireBodiesRequest request) => Burns.AddRange(request.Bodies.Span);

        ReadOnlyMemory<BlastBreak> IBlastService.ReadBreaks(Blast blast)
        {
            BlastBreak[] told = Broken;
            Broken = [];
            return told;
        }

        ReadOnlyMemory<BlastBreak> IPlaceWaterService.ReadBreaks(VoxelPlace place)
        {
            BlastBreak[] told = Pressed;
            Pressed = [];
            return told;
        }

        void IVoxelPlaceService.SetSolids(VoxelPlaceSolidsRequest request) => Removed.AddRange(request.Removed.Span);
    }
}
