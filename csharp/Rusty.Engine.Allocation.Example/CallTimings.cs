using System.Diagnostics;
using System.Numerics;
using Rusty.Engine.Testing;

namespace Rusty.Engine.Allocation.Example;

/// <summary>What a product's <see cref="EngineCalls.Listener"/> is told, and that being told costs no memory.</summary>
internal static class CallTimings
{
    private sealed class Heard : IEngineCallListener
    {
        internal readonly List<(string Call, long Began, long Ended)> Calls = [];
        public void Called(string service, string operation, long began, long ended) => Calls.Add(($"{service}.{operation}", began, ended));
    }

    private sealed class Counting : IEngineCallListener
    {
        internal int Calls;
        public void Called(string service, string operation, long began, long ended) => Calls++;
    }

    /// <summary>A listener that asks the Engine something about the call it is told of, which is refused.</summary>
    private sealed class Asking(IEngineContext engine) : IEngineCallListener
    {
        public void Called(string service, string operation, long began, long ended) => engine.Graphics.PublishSnapshot([]);
    }

    /// <summary>A listener that hands over to another, or to nobody, and then asks the Engine something, which is refused all the same.</summary>
    private sealed class Leaving(IEngineContext engine, IEngineCallListener? next) : IEngineCallListener
    {
        internal int Calls, Refused;
        public void Called(string service, string operation, long began, long ended)
        {
            Calls++;
            EngineCalls.Listener = next;
            try { engine.Graphics.PublishSnapshot([]); }
            catch (InvalidOperationException) { Refused++; }
        }
    }

    /// <summary>A listener that leaves at its first call and then asks the Engine for another light.</summary>
    private sealed class AskingAgain(IEngineContext engine, SpatialLightRequest other) : IEngineCallListener
    {
        internal bool Refused;
        public void Called(string service, string operation, long began, long ended)
        {
            EngineCalls.Listener = null;
            try { engine.Spatial.SampleLight(other); }
            catch (InvalidOperationException) { Refused = true; }
        }
    }

    /// <summary>A listener that, at its first call, lets another game in this process make one on its own thread, which may then take the listener away.</summary>
    private sealed class Beside(IEngineContext engine, bool taken) : IEngineCallListener
    {
        internal int Calls;
        internal Exception? Other;
        internal bool Refused;
        public void Called(string service, string operation, long began, long ended)
        {
            if (Interlocked.Increment(ref Calls) > 1) return;
            Thread other = new(() =>
            {
                try
                {
                    using EngineTestHost host = EngineTestHost.Create();
                    host.Call(static engine => engine.Graphics.PublishChanges(new(default, default, default)));
                    if (taken) EngineCalls.Listener = null;
                }
                catch (Exception error) { Other = error; }
            });
            other.Start();
            other.Join();
            try { engine.Graphics.PublishSnapshot([]); }
            catch (InvalidOperationException) { Refused = true; }
        }
    }

    /// <summary>While one game's listener is told, only that game's own thread is refused the Engine.</summary>
    internal static void TwoGames(IEngineContext engine)
    {
        foreach (bool taken in new[] { false, true })
        {
            Beside listener = new(engine, taken);
            EngineCalls.Listener = listener;
            engine.Graphics.PublishChanges(new(default, default, default));
            EngineCalls.Listener = null;
            if (listener.Other is not null || listener.Calls < 2 || !listener.Refused)
                throw new InvalidOperationException($"Another game called beside a listener, taken away: {taken}; {listener.Calls} calls told, its own call refused: {listener.Refused}.", listener.Other);
        }
    }

    /// <summary>The answer a listener is told of reaches the caller whole, though the listener left and asked for another.</summary>
    internal static void AnswerSurvives(IEngineContext engine)
    {
        const int PointCount = 1000;
        using SpatialSession session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        SpatialLightPoint[] points = [.. Enumerable.Range(1, PointCount).Select(id => new SpatialLightPoint(new Vector3(id * 0.01f, 0, 0)))];
        LightDescriptor[] lights = [new(LightKind.Point, Vector3.One, 5, true, Vector3.Zero, -Vector3.UnitY, true, 20, 2, 0, 0, default, 0, 0, false, default)];
        SpatialLightRequest lit = new(session, points, lights, default, 60);
        ReadOnlyMemory<SpatialLightSample> right = engine.Spatial.SampleLight(lit);
        AskingAgain listener = new(engine, new(session, points, default, default, 60));
        EngineCalls.Listener = listener;
        ReadOnlyMemory<SpatialLightSample> told = engine.Spatial.SampleLight(lit);
        bool whole = told.Span.SequenceEqual(right.Span);
        if (!listener.Refused || !whole || EngineCalls.Listener is not null)
            throw new InvalidOperationException($"A listener left and asked again; refused: {listener.Refused}, the answer whole: {whole}.");
    }

    internal static void Listen(IEngineContext engine)
    {
        AppearanceChangesRequest none = new(default, default, default);
        Heard heard = new();
        long before = Stopwatch.GetTimestamp();
        EngineCalls.Listener = heard;
        SpatialSession session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        for (int call = 0; call < 3; call++) engine.Graphics.PublishChanges(none);
        bool refused = false;
        try { engine.Spatial.CreateSession(new(0, 0, VoxelSurfaceMode.GreedyCubes)); }
        catch (EngineCallException) { refused = true; }
        session.Dispose();
        EngineCalls.Listener = null;
        long after = Stopwatch.GetTimestamp();
        engine.Graphics.PublishChanges(none);

        string told = string.Join(", ", heard.Calls.Select(call => call.Call));
        const string Expected = "Spatial.CreateSession, Graphics.PublishChanges, Graphics.PublishChanges, Graphics.PublishChanges, Spatial.CreateSession, Spatial.DestroySession";
        if (!refused || told != Expected) throw new InvalidOperationException($"The listener was told of {told}; refused: {refused}.");
        long last = before;
        foreach ((string call, long began, long ended) in heard.Calls)
        {
            if (began < last || ended < began) throw new InvalidOperationException($"{call} was told out of order.");
            last = ended;
        }
        if (last > after) throw new InvalidOperationException("A call was told to end after it did.");

        Counting counting = new();
        EngineCalls.Listener = counting;
        Allocation.Require("PublishChanges, listened to", () => engine.Graphics.PublishChanges(none));
        if (counting.Calls == 0) throw new InvalidOperationException("The counting listener was told nothing.");

        EngineCalls.Listener = new Asking(engine);
        engine.Graphics.PublishChanges(none);
        if (EngineCalls.Listener is not null) throw new InvalidOperationException("A listener that called the Engine is still told.");

        foreach (Counting? next in new[] { null, new Counting() })
        {
            Leaving leaving = new(engine, next);
            EngineCalls.Listener = leaving;
            engine.Graphics.PublishChanges(none);
            engine.Graphics.PublishChanges(none);
            if (leaving is not { Calls: 1, Refused: 1 } || EngineCalls.Listener != next || next is { Calls: not 1 })
                throw new InvalidOperationException($"A listener that left while it was told heard {leaving.Calls} calls, was refused {leaving.Refused}, and the next heard {next?.Calls}.");
        }
        EngineCalls.Listener = null;
    }
}
