using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>A timber wall burns in a test's own time, is saved as it does, and burns on where it is put again.</summary>
internal static class Burning
{
    private const uint Timber = 1, Char = 2;
    private const double VoxelSize = 0.25;
    private const uint Tenth = 6;
    private const int TwoMinutes = 1200, UntilSaved = 500;
    private const ulong Seed = 7, Torch = 1;
    private static readonly VoxelBodyCell Wall = new(12, 10, 1);

    public static void Run(EngineTestHost host)
    {
        List<FireChange> once = Burn(host), again = Burn(host);
        foreach (FireEvent what in new[] { FireEvent.Caught, FireEvent.Charred, FireEvent.Burnt })
            Check.That(once.Exists(change => change.Event == what), $"some of the wall is {what}");
        Check.That(once.SequenceEqual(again), "the same seed burns the same way");
        Console.WriteLine($"A wall burnt for two minutes, {once.Count} changes, the same twice.");
        Save(host);
        Step(host);
    }

    private static List<FireChange> Burn(EngineTestHost host)
    {
        using Site site = host.Call(engine => new Site(engine));
        host.Call(engine => engine.Fire.SetTorch(site.Fire, Torch, Site.Foot, 90_000));
        List<FireChange> all = [];
        for (int tenth = 0; tenth < TwoMinutes; tenth++) all.AddRange(site.Pass(host));
        FireReadout read = host.Call(engine => engine.Fire.Read(site.Fire));
        Check.That(read.DroppedSeconds == 0 && Math.Abs(read.Time - 120) < 0.2, "none of its time is lost");
        return all;
    }

    /// <summary>
    /// The wall burns by a game's own steps: all of them in one call that is no update, and some in each of many updates.
    /// </summary>
    private static void Step(EngineTestHost host)
    {
        const int Steps = 45 * 60, Many = 4;
        List<FireChange>[] ways = [[], []];
        foreach (List<FireChange> all in ways)
        {
            using Site site = host.Call(engine => new Site(engine, stepping: FireStepping.Product));
            void Go(IEngineContext engine, int steps)
            {
                for (int step = 0; step < steps; step++)
                {
                    engine.Fire.Step(site.Fire, 1.0 / 60);
                    FireChange[] changes = engine.Fire.ReadChanges(site.Fire).ToArray();
                    site.Make(engine, changes);
                    all.AddRange(changes);
                }
            }

            host.Call(engine => engine.Fire.SetTorch(site.Fire, Torch, Site.Foot, 90_000));
            if (all == ways[0]) host.Call(engine => Go(engine, Steps));
            else for (int step = 0; step < Steps; step += Many) host.Update(1, (engine, _) => Go(engine, Many));
            FireReadout read = host.Call(engine => engine.Fire.Read(site.Fire));
            Check.That(read is { PendingSeconds: 0, DroppedSeconds: 0 } && Math.Abs(read.Time - 45) < 1e-6, "it burnt for as long as it was told");
        }
        Check.That(ways[0].Exists(change => change.Event == FireEvent.Charred), "some of the wall chars");
        Check.That(ways[0].SequenceEqual(ways[1]), "however many steps a call makes, it burns the same way");
        Console.WriteLine($"By a game's own steps {ways[0].Count} changes, the same in one call and in {Steps / Many} updates.");
    }

    private static void Save(EngineTestHost host)
    {
        using Site site = host.Call(engine => new Site(engine));
        host.Call(engine => engine.Fire.SetTorch(site.Fire, Torch, Site.Foot, 90_000));
        for (int tenth = 0; tenth < UntilSaved; tenth++) site.Pass(host);
        host.Call(engine => engine.Fire.RemoveTorch(site.Fire, Torch));
        (FireCapturedPart part, byte[] bytes) = host.Call(engine =>
        {
            FireCaptureResult captured = engine.Fire.CaptureVoxels(site.Fire, new(0, 0, 0), Wall);
            site.Make(engine, engine.Fire.ReadChanges(site.Fire));
            FireCapturedPart only = captured.Parts.Span[0];
            return (only, captured.BytesOf(only).ToArray());
        });
        Check.That(part is { Burning: > 10, Charred: > 0, Fuel: > 0 }, "the wall is on fire as it is saved");

        using Site later = host.Call(engine => new Site(engine, site.Slots));
        FireRestoreResult back = host.Call(engine => engine.Fire.RestoreVoxels(later.Fire, new(0, 0, 0), bytes));
        Check.That(back is { Understood: true, Cells: > 10, LeftOut: 0 }, "all of it is put back");
        for (int tenth = 0; tenth < 10; tenth++) later.Pass(host);
        uint burning = host.Call(engine => engine.Fire.Read(later.Fire)).Burning;
        Check.That(burning > part.Burning / 2, "and burns on");
        FireRestoreResult unknown = host.Call(engine => engine.Fire.RestoreVoxels(later.Fire, new(0, 0, 0), new byte[] { 9, 0, 0, 0 }));
        Check.That(!unknown.Understood, "bytes of another kind are not understood");
        Console.WriteLine($"It was saved in {bytes.Length} bytes with {part.Burning} voxels on fire, and {burning} burnt a second later.");
    }

    /// <summary>The wall in a session of its own, and what the fire has made of it.</summary>
    private sealed class Site : IDisposable
    {
        public static readonly Vector3 Foot = new(1.5f, 0.3f, 0.3f);
        private readonly SpatialSession _session;

        public Site(IEngineContext engine, Dictionary<VoxelAddress, uint>? slots = null, FireStepping stepping = FireStepping.Updates)
        {
            Slots = slots ?? (from x in Enumerable.Range(0, (int)Wall.X)
                              from y in Enumerable.Range(0, (int)Wall.Y)
                              select new VoxelAddress(x, y, 0)).ToDictionary(at => at, _ => Timber);
            _session = engine.Spatial.CreateSession(new(VoxelSize, 16, VoxelSurfaceMode.GreedyCubes));
            engine.Voxel.ApplyEdits(new(_session, Slots.Select(at => new VoxelEdit(VoxelEditKind.Set, at.Key, at.Value)).ToArray()));
            Fire = engine.Fire.Create(new FireCreateRequest(_session) with { Seed = Seed, Stepping = stepping });
            FireMatter timber = FireMatters.Timber(Timber, Char) with { Seconds = 30 };
            engine.Fire.SetMatters(Fire, timber, FireMatters.Char(Char) with { Seconds = 30 });
        }

        public Fire Fire { get; }

        public Dictionary<VoxelAddress, uint> Slots { get; }

        /// <summary>A tenth of a second, all of it burnt before the next.</summary>
        public FireChange[] Pass(EngineTestHost host)
        {
            host.Update(Tenth, (_, _) => { });
            while (host.Update(0, (engine, _) => engine.Fire.Read(Fire).PendingSeconds > 0)) Thread.Yield();
            return host.Call(engine =>
            {
                FireChange[] changes = engine.Fire.ReadChanges(Fire).ToArray();
                Make(engine, changes);
                return changes;
            });
        }

        public void Make(IEngineContext engine, ReadOnlyMemory<FireChange> changes)
        {
            List<VoxelEdit> edits = [];
            changes.AddEdits(edits);
            foreach (VoxelEdit edit in edits)
            {
                if (edit.Kind == VoxelEditKind.Set) Slots[edit.Address] = edit.MaterialSlot;
                else Slots.Remove(edit.Address);
            }
            if (edits.Count > 0) engine.Voxel.ApplyEdits(new(_session, edits.ToArray()));
        }

        public void Dispose()
        {
            Fire.Dispose();
            _session.Dispose();
        }
    }
}
