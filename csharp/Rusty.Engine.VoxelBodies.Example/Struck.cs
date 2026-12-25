using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>Someone is told of the front of every charge once, however many came between two steps.</summary>
internal static class Struck
{
    public static void Run()
    {
        Told told = new();
        BlastExposure exposure = new();
        List<ulong> hits = [];
        void Step(uint round, uint fronts, BlastFront front, BlastFront before = default)
        {
            told.Now = new() { Open = true, Round = round, Fronts = fronts, Front = front, Before = before };
            exposure.Step(told, null!, Vector3.Zero);
            while (exposure.TryTake(out BlastHit hit)) hits.Add(hit.Charge);
        }

        const float soon = 0.01f, settled = 0.05f;
        BlastFront Of(ulong charge, float since) => new() { Charge = charge, Since = since, Peak = 1_000 };

        Step(0, 1, Of(1, settled));
        Check.That(hits.Count == 0, "what came before it was followed is not told");
        Step(0, 2, Of(2, soon), Of(1, settled));
        Check.That(hits.Count == 0, "a front waits until it has passed");
        Step(0, 3, Of(3, soon), Of(2, settled));
        Check.That(hits is [2], "another one ends it");
        Step(0, 5, Of(5, soon), Of(4, soon));
        Check.That(hits is [2, 3, 4], "of two at once the first is over");
        Step(0, 5, Of(5, settled));
        Step(0, 5, Of(5, 1));
        Check.That(hits is [2, 3, 4, 5], "the last once it has passed, and no more");
        Step(1, 0, default);
        Step(1, 1, Of(6, settled));
        Check.That(hits is [2, 3, 4, 5, 6], "and what comes after all was forgotten");
    }

    /// <summary>A blast that is as the test says.</summary>
    private sealed class Told : EngineFake, IBlastService
    {
        public BlastSample Now { get; set; }

        ReadOnlyMemory<BlastSample> IBlastService.Sample(BlastSampleRequest request) => Enumerable.Repeat(Now, request.Points.Length).ToArray();
    }
}
