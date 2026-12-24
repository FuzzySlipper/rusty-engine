using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>What is heard: what falls and breaks through <c>engine.Impacts</c>, what goes off through <c>engine.Blast</c>, and beside them the fire where it burns most, and the rain.</summary>
internal sealed class Sounds : IDisposable
{
    private const uint Hollow = 100, Iron = (uint)Stuff.Iron;
    private const float FireReach = 45, LoudFire = 6_000_000, LoudRain = 60, Changes = 1.5f, Every = 0.25f, Quietest = 0.02f;

    private readonly IEngineContext engine;
    private readonly AudioClip fire, rain;
    private readonly AudioVoice burns, pours;
    private Vector3 hearth;
    private float fireLoud, rainLoud, since;

    public Sounds(IEngineContext engine)
    {
        this.engine = engine;
        engine.Impacts.SetSounds(Materials.Table.Sounds(new ImpactMaterial(Hollow, ImpactSound.Wood) with { Hollow = 1 }));
        (fire, rain) = (engine.Audio.OpenClip(new("fire.wav")), engine.Audio.OpenClip(new("rain.wav")));
        burns = engine.Audio.CreateVoice(Fire());
        pours = engine.Audio.CreateVoice(Rain());
    }

    /// <summary>What a thing sounds as.</summary>
    public static uint Of(Kind kind) => kind switch
    {
        Kind.Crate or Kind.Cask or Kind.Keg => Hollow,
        Kind.Brick => (uint)Stuff.Brick,
        Kind.Sack => (uint)Stuff.Earth,
        Kind.Grenade => Iron,
        _ => (uint)Stuff.Boards,
    };

    public void Step(List<(Vector3 At, float Watts)> burning, float rainfall, float seconds)
    {
        if ((since += seconds) < Every) return;
        since = 0;
        float watts = burning.Sum(one => one.Watts), loud = Math.Min(1, MathF.Sqrt(watts / LoudFire));
        Vector3 middle = watts > 0 ? burning.Aggregate(Vector3.Zero, (sum, one) => sum + one.At * one.Watts) / watts : hearth;
        if (MathF.Abs(loud - fireLoud) > Quietest || Vector3.Distance(middle, hearth) > Changes || loud == 0 && fireLoud > 0)
        {
            (fireLoud, hearth) = (loud, middle);
            engine.Audio.UpdateVoice(new(burns, Fire()));
        }
        loud = Math.Min(1, MathF.Sqrt(rainfall / LoudRain)) * 0.6f;
        if (MathF.Abs(loud - rainLoud) <= Quietest) return;
        rainLoud = loud;
        engine.Audio.UpdateVoice(new(pours, Rain()));
    }

    public void Dispose()
    {
        engine.Impacts.SetSounds(new ImpactSoundsRequest(ReadOnlyMemory<ImpactMaterial>.Empty));
        burns.Dispose();
        pours.Dispose();
        fire.Dispose();
        rain.Dispose();
    }

    private AudioSourceDescriptor Fire() => new(fire, AudioBus.Sfx, fireLoud, 1, true, 1, FireReach, AudioRolloff.LinearDecibels, 0, AudioEmitterKind.World3d, hearth, 0, Vector3.Zero);
    private AudioSourceDescriptor Rain() => new(rain, AudioBus.Sfx, rainLoud, 1, true, 0, 1, AudioRolloff.Linear, 0, AudioEmitterKind.Global2d, Vector3.Zero, 0, Vector3.Zero);
}
