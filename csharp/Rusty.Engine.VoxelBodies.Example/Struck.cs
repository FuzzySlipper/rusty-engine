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
        List<float> peaks = [];
        void Go(Vector3 point)
        {
            exposure.Step(told, null!, point);
            while (exposure.TryTake(out BlastHit hit))
            {
                hits.Add(hit.Charge);
                peaks.Add(hit.Peak);
            }
        }
        BlastSample At(uint round, uint fronts, BlastFront front, BlastFront before = default) =>
            new() { Open = true, Round = round, Fronts = fronts, Front = front, Before = before };
        void Step(uint round, uint fronts, BlastFront front, BlastFront before = default)
        {
            told.Now[Vector3.Zero] = At(round, fronts, front, before);
            Go(Vector3.Zero);
        }

        const float soon = 0.01f, settled = 0.05f;
        BlastFront Of(ulong charge, float since, float peak = 1_000) => new() { Charge = charge, Since = since, Peak = peak };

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

        // Someone walks into the next cell of air as fronts pass.
        Vector3 here = Vector3.UnitX, next = 2 * Vector3.UnitX, last = 3 * Vector3.UnitX;
        hits.Clear();
        peaks.Clear();
        told.Now[here] = At(1, 1, Of(6, settled));
        Go(here);
        told.Now[here] = At(1, 2, Of(7, 0.002f, 2_000), Of(6, settled));
        told.Now[next] = At(1, 1, Of(6, settled));
        Go(next);
        Check.That(hits.Count == 0, "a front met on leaving waits, and is not the one that the next place had");
        told.Now[here] = At(1, 2, Of(7, 0.012f, 2_500), Of(6, settled));
        told.Now[next] = At(1, 2, Of(7, 0.010f, 900), Of(6, settled));
        Go(next);
        told.Now[here] = At(1, 3, Of(8, 0.004f, 700), Of(7, 0.042f, 2_600));
        told.Now[next] = At(1, 3, Of(8, 0.002f, 600), Of(7, 0.040f, 950));
        Go(next);
        Check.That(hits is [7] && peaks is [2_600], "it is told once, with what it did where it was met");
        told.Now[next] = At(1, 3, Of(8, settled, 650), Of(7, 1));
        Go(next);
        Check.That(hits is [7, 8] && peaks is [2_600, 650], "and so is the one after it");

        told.Now[last] = At(1, 4, Of(9, 0.001f, 800), Of(8, settled));
        Go(last);
        told.Now[next] = At(1, 4, Of(9, settled, 700), Of(8, 1));
        told.Now[last] = At(1, 4, Of(9, settled, 850), Of(8, 1));
        Go(last);
        Go(last);
        Check.That(hits is [7, 8, 9] && peaks is [2_600, 650, 850], "one that runs the other way is told as well");

        // One front reaches both places in the step in which another comes to the first.
        told.Now[here] = At(1, 1, Of(20, 1));
        Go(here);
        hits.Clear();
        told.Now[here] = At(1, 2, Of(21, 0.001f), Of(20, 1));
        told.Now[next] = At(1, 1, Of(20, 1));
        Go(next);
        told.Now[here] = At(1, 3, Of(22, 0.003f), Of(21, 0.026f));
        told.Now[next] = At(1, 3, Of(22, 0.001f), Of(21, 0.024f));
        Go(next);
        told.Now[here] = At(1, 3, Of(22, settled), Of(21, 1));
        told.Now[next] = At(1, 3, Of(22, settled), Of(21, 1));
        Go(next);
        Check.That(hits is [21, 22], "each once, however they fall");

        // One who is told sooner is told again of a front that grows after that.
        exposure = new BlastExposure(tells: 0.01f);
        hits.Clear();
        peaks.Clear();
        Step(2, 0, default);
        Step(2, 1, Of(30, 0.004f, 700));
        Check.That(hits.Count == 0, "its peak is still to come");
        Step(2, 1, Of(30, 0.012f, 1_000));
        Step(2, 1, Of(30, 0.020f, 1_100));
        Step(2, 1, Of(30, settled, 1_200));
        Check.That(hits is [30] && peaks is [1_000], "a little more is nothing new");
        Step(2, 2, Of(31, 0.012f, 1_000), Of(30, 1));
        Step(2, 2, Of(31, 0.020f, 2_000), Of(30, 1));
        Step(2, 2, Of(31, settled, 2_000), Of(30, 1));
        Step(2, 2, Of(31, 1, 2_000), Of(30, 1));
        Check.That(hits is [30, 31, 31] && peaks is [1_000, 1_000, 2_000], "a good deal more is");
    }

    /// <summary>A blast that is as the test says, place by place.</summary>
    private sealed class Told : EngineFake, IBlastService
    {
        public Dictionary<Vector3, BlastSample> Now { get; } = [];

        ReadOnlyMemory<BlastSample> IBlastService.Sample(BlastSampleRequest request) => request.Points.ToArray().Select(point => Now[point]).ToArray();
    }
}
