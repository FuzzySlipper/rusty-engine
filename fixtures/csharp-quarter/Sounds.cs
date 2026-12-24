using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>What is heard: what falls and breaks through <c>engine.Impacts</c>, and beside it bangs, the fire where it burns most, and the rain.</summary>
internal sealed class Sounds : IDisposable
{
    private const uint Hollow = 100, Iron = (uint)Stuff.Iron;
    private const float BangReach = 250, FireReach = 45, LoudFire = 6_000_000, LoudRain = 60, Changes = 1.5f, Every = 0.25f, Quietest = 0.02f, SpeedOfSound = 340, Kilogram = 1;

    private readonly IEngineContext engine;
    private readonly AudioClip bang, fire, rain;
    private readonly AudioVoice burns, pours;
    private readonly List<(Vector3 At, float Kilograms, float In)> coming = [];
    private Vector3 hearth;
    private float fireLoud, rainLoud, since;

    public Sounds(IEngineContext engine)
    {
        this.engine = engine;
        engine.Impacts.SetSounds(new ImpactSoundsRequest(
            new ImpactMaterial[]
            {
                new((uint)Stuff.Boards, ImpactSound.Wood), new((uint)Stuff.Stone, ImpactSound.Stone), new((uint)Stuff.Brick, ImpactSound.Brick), new((uint)Stuff.Earth, ImpactSound.Earth),
                new((uint)Stuff.Glass, ImpactSound.Glass), new(Iron, ImpactSound.Metal), new ImpactMaterial(Hollow, ImpactSound.Wood) with { Hollow = 1 },
            },
            Enum.GetValues<Stuff>().Where(stuff => stuff is not (Stuff.None or Stuff.Oil)).Select(stuff => new ImpactVoxel((uint)stuff, (uint)Like(stuff))).ToArray()));
        (bang, fire, rain) = (engine.Audio.OpenClip(new("bang.wav")), engine.Audio.OpenClip(new("fire.wav")), engine.Audio.OpenClip(new("rain.wav")));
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

    /// <summary>A bang, which comes as late as sound does.</summary>
    public void Bang(Vector3 at, float kilograms, Vector3 ear) => coming.Add((at, kilograms, Vector3.Distance(at, ear) / SpeedOfSound));

    public void Step(List<(Vector3 At, float Watts)> burning, float rainfall, float seconds)
    {
        for (int at = coming.Count - 1; at >= 0; at--)
        {
            (Vector3 from, float kilograms, float late) = coming[at];
            coming[at] = (from, kilograms, late - seconds);
            if (late > seconds) continue;
            coming.RemoveAt(at);
            // Deeper and louder the more there is of it.
            engine.Audio.Emit(new("bang", new(bang, AudioBus.Sfx, Math.Clamp(0.55f * MathF.Cbrt(kilograms / Kilogram), 0.15f, 1), Math.Clamp(1 / MathF.Pow(kilograms / Kilogram, 0.12f), 0.6f, 1.5f),
                false, 1, BangReach, AudioRolloff.LinearDecibels, 0, AudioEmitterKind.World3d, from, 0, Vector3.Zero)));
        }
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
        bang.Dispose();
        fire.Dispose();
        rain.Dispose();
    }

    private AudioSourceDescriptor Fire() => new(fire, AudioBus.Sfx, fireLoud, 1, true, 1, FireReach, AudioRolloff.LinearDecibels, 0, AudioEmitterKind.World3d, hearth, 0, Vector3.Zero);
    private AudioSourceDescriptor Rain() => new(rain, AudioBus.Sfx, rainLoud, 1, true, 0, 1, AudioRolloff.Linear, 0, AudioEmitterKind.Global2d, Vector3.Zero, 0, Vector3.Zero);

    private static Stuff Like(Stuff stuff) => stuff switch
    {
        Stuff.Cobble or Stuff.Stone => Stuff.Stone,
        Stuff.Brick or Stuff.Plaster or Stuff.Ochre or Stuff.Rose => Stuff.Brick,
        Stuff.Timber or Stuff.Boards or Stuff.Shingle or Stuff.Char => Stuff.Boards,
        Stuff.Glass or Stuff.Iron => stuff,
        _ => Stuff.Earth,
    };
}
