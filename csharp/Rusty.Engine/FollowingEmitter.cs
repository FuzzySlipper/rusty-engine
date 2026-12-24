using System;

namespace Rusty.Engine;

/// <summary>An emitter that is made when something first wants its particles, and whose rate follows what makes them.</summary>
internal sealed class FollowingEmitter(IEngineContext engine, ulong id) : IDisposable
{
    private const float RateChange = 0.1f;
    private PresentationParticleDescriptor given;
    private PresentationEmitter? emitter;
    private object? look;

    /// <summary>Has it give off so many a second. <paramref name="make"/> is asked again when the look is another one.</summary>
    public void Give(object wanted, float rate, Func<PresentationParticleDescriptor> make)
    {
        // Little changes are not worth a new description.
        bool same = ReferenceEquals(look, wanted);
        if (same && Math.Abs(rate - given.RatePerSecond) <= RateChange * given.RatePerSecond) return;
        given = (same ? given : make() with { LogicalId = id, BurstCount = 0 }) with { RatePerSecond = rate };
        look = wanted;
        if (emitter is null) emitter = engine.Presentation.CreateEmitter(given);
        else engine.Presentation.UpdateEmitter(emitter, given);
    }

    public void Dispose() => emitter?.Dispose();
}
