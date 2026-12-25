using System.Numerics;
using Rusty.Engine;

namespace CsharpFlood;

/// <summary>What is heard: water where it falls and strikes, through walls and round corners, and all of it dull to ears under water.</summary>
internal sealed class Sounds : IDisposable
{
    /// <summary>How many falls sound at once, the strongest of them.</summary>
    private const int Falls = 4;
    private const float Reach = 30, LoudFlow = 2.5f, Loudest = 0.9f, Quietest = 0.02f, Near = 1.5f, Turns = 0.15f;
    /// <summary>What ears under water still hear, and how soon they do going under and coming up.</summary>
    private const float UnderWater = 500, InAir = 20_000, GoesUnder = 0.15f, ComesUp = 0.35f;

    private readonly IEngineContext engine;
    private readonly AudioClip water;
    private readonly Fall[] falls;
    private bool under;

    public Sounds(IEngineContext engine)
    {
        this.engine = engine;
        water = engine.Audio.OpenClip(new("falls.wav"));
        falls = [.. Enumerable.Range(0, Falls).Select(index => new Fall(1 + (index - 1.5f) * 0.06f))];
        foreach (Fall fall in falls) fall.Voice = engine.Audio.CreateVoice(Of(fall));
    }

    /// <summary>The walls it all goes through.</summary>
    public void Enter(SpatialSession session) => engine.Audio.SetAcousticSpace(session);

    /// <summary>Whether the ears are under water.</summary>
    public void Hear(bool wet)
    {
        if (wet == under) return;
        under = wet;
        foreach (AudioBus bus in new[] { AudioBus.Sfx, AudioBus.Ambient })
            engine.Audio.SetBusLowPass(new(bus, wet ? UnderWater : InAir, wet ? GoesUnder : ComesUp));
    }

    /// <summary>Each fall goes on in the voice that is nearest to it; what no longer falls dies away.</summary>
    public void Step(VoxelPlace place, float seconds)
    {
        List<PlaceWaterStream> strike = [.. engine.PlaceWater.ReadStreams(place).ToArray()
            .Where(stream => stream.Strikes).OrderByDescending(Strength).Take(Falls)];
        foreach (Fall fall in falls)
        {
            int nearest = strike.FindIndex(stream => Vector3.Distance(stream.To, fall.At) < Near);
            fall.Wanted = nearest < 0 ? 0 : Strength(strike[nearest]);
            if (nearest >= 0) strike.RemoveAt(nearest);
        }
        foreach (PlaceWaterStream stream in strike)
            if (falls.FirstOrDefault(fall => fall is { Wanted: 0, Loud: < Quietest }) is { } free) (free.At, free.Wanted) = (stream.To, Strength(stream));
        foreach (Fall fall in falls)
        {
            fall.Loud += (fall.Wanted - fall.Loud) * Math.Min(1, seconds / Turns);
            if (MathF.Abs(fall.Loud - fall.Played) < Quietest && (fall.Wanted > 0 || fall.Played == 0)) continue;
            if (fall.Loud < Quietest) fall.Loud = 0;
            fall.Played = fall.Loud;
            engine.Audio.UpdateVoice(new(fall.Voice!, Of(fall)));
        }
    }

    public void Dispose()
    {
        engine.Audio.ClearAcousticSpace();
        foreach (Fall fall in falls) fall.Voice?.Dispose();
        water.Dispose();
    }

    /// <summary>By how much falls, and how hard it strikes.</summary>
    private static float Strength(PlaceWaterStream stream) => Loudest * Math.Min(1, MathF.Sqrt(stream.Flow * stream.Speed / LoudFlow));

    private AudioSourceDescriptor Of(Fall fall) => new(water, AudioBus.Sfx, fall.Loud, fall.Pitch, true, 1, Reach,
        AudioRolloff.LinearDecibels, 0, AudioEmitterKind.World3d, fall.At, 0, Vector3.Zero);

    /// <param name="pitch">Its own, so that two falls are not one twice as loud.</param>
    private sealed class Fall(float pitch)
    {
        public float Pitch { get; } = pitch;
        public AudioVoice? Voice;
        public Vector3 At;
        public float Wanted, Loud, Played;
    }
}
