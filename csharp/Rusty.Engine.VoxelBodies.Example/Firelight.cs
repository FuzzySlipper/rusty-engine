using System.Numerics;
using System.Reflection;
using Rusty.Engine;

/// <summary>However what burns moves about, no more lamps shine than its look allows.</summary>
internal static class Firelight
{
    private const float Step = 1f / 60, Watts = 60_000;
    private const int Steady = 180;

    public static void Run(IEngineContext engine)
    {
        IEngineContext seen = DispatchProxy.Create<IEngineContext, Told>();
        Told told = (Told)(object)seen;
        told.Engine = engine;
        using FirePresentation flames = new(seen, null!, new() { Lamps = 1 });

        int Most(int steps, params Vector3[] burns)
        {
            int most = 0;
            told.Burns = [.. burns.Select(at => new FireSpot { Position = at, Watts = Watts })];
            for (int step = 0; step < steps; step++)
            {
                told.Shine.Clear();
                flames.Update(Step);
                most = Math.Max(most, told.Shine.Count);
            }
            return most;
        }

        Vector3 here = new(0.8f), beside = here + new Vector3(1.6f, 0, 0), far = here + new Vector3(16, 0, 0);
        Check.That(Most(Steady, here) == 1 && Near(told, here), "what burns has a lamp");
        float bright = told.Shine[0].Intensity;
        Check.That(Most(1, beside) == 1 && told.Shine[0].Intensity > bright / 2, "the lamp goes over to what burns next to it, still bright");
        Check.That(Most(Steady, beside) == 1 && Near(told, beside), "and stands there soon");
        Check.That(Most(Steady, far) == 1 && Near(told, far), "one far off waits until it is out");

        Check.That(Most(Steady, here, far) == 1, "of two alike one is lit");
        flames.Look = flames.Look with { Lamps = 2 };
        Check.That(Most(Steady, here, far) == 2, "both are when there may be two");
        flames.Look = flames.Look with { Lamps = 0 };
        Check.That(Most(1, here, far) == 0, "none is, at once, when there may be none");

        // A large fire is read less often than a small one, so an update costs no more for it.
        flames.Look = flames.Look with { Lamps = 1 };
        told.Reads = 0;
        Most(Steady, here);
        Check.That(told.Reads == Steady, "a small fire is read at every step");
        Vector3[] wide = [.. Enumerable.Range(0, 27_000).Select(at => new Vector3(at % 180, 0, at / 180) * 0.125f)];
        Most(1, wide);
        told.Reads = 0;
        Check.That(Most(Steady, wide) == 1 && told.Reads == Steady / 9, "a fire of 27,000 cells is read at every ninth");
    }

    private static bool Near(Told told, Vector3 at) => Vector3.Distance(told.Shine[0].Position, at) < 0.5f;

    /// <summary>The Engine, but for what burns, and a note of every lamp that is lit.</summary>
    public class Told : DispatchProxy
    {
        public IEngineContext Engine { get; set; } = null!;
        public FireSpot[] Burns { get; set; } = [];
        public List<LightDescriptor> Shine { get; } = [];
        public int Reads { get; set; }

        protected override object? Invoke(MethodInfo? called, object?[]? with)
        {
            if (called!.ReturnType == typeof(IFireService)) return Part<IFireService>((method, _) =>
            {
                if (method.Name != nameof(IFireService.ReadBurning)) return ReadOnlyMemory<FireSteam>.Empty;
                Reads++;
                return (ReadOnlyMemory<FireSpot>)Burns;
            });
            if (called.ReturnType != typeof(IGraphicsService)) return called.Invoke(Engine, with);
            return Part<IGraphicsService>((method, given) =>
            {
                if (given is [LightUpdateRequest light] && light.Replacement.Descriptor is { Enabled: true } lit) Shine.Add(lit);
                return method.Invoke(Engine.Graphics, given);
            });
        }

        private static T Part<T>(Func<MethodInfo, object?[]?, object?> does) where T : class
        {
            T made = Create<T, Answers>();
            ((Answers)(object)made).Does = does;
            return made;
        }
    }

    public class Answers : DispatchProxy
    {
        public Func<MethodInfo, object?[]?, object?> Does { get; set; } = null!;
        protected override object? Invoke(MethodInfo? called, object?[]? with) => Does(called!, with);
    }
}
