using System.Diagnostics;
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
    }
}
