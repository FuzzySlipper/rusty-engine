using System.Numerics;
using Rusty.Engine;

namespace CsharpSkirmish;

/// <summary>
/// What a charge of powder does where it goes off: smoke, a tongue of fire, burning grains and light. The smoke is
/// the Engine's, which also says how much is seen through it.
/// </summary>
internal sealed class Powder : IDisposable
{
    internal const float PanGrams = 0.6f, PistolGrams = 5, MusketGrams = 9, GunGrams = 1_100;
    private const int LightCount = 32;
    private const float FlashSeconds = 0.09f, Fade = 2.2f;
    private static readonly Vector3 FlashColour = new(1, 0.62f, 0.28f);

    private readonly IEngineContext engine;
    private readonly ulong firstLight;
    private readonly Light[] lights = new Light[LightCount];
    private readonly (Vector3 At, float Strength, float Reach, float Left)[] flashes = new (Vector3, float, float, float)[LightCount];
    private readonly List<PowderShot> shots = [];
    private int nextLight;
    private ulong seed;

    internal Powder(IEngineContext engine, ulong firstLight)
    {
        (this.engine, this.firstLight) = (engine, firstLight);
        engine.PowderSmoke.SetLook(default); // so that the first shot has its smoke
        for (int index = 0; index < LightCount; index++) lights[index] = engine.Graphics.CreateLight(Light(index));
    }

    /// <summary>Grams burnt so far.</summary>
    internal double Burnt { get; private set; }

    /// <summary>A muzzle's flash is <paramref name="size"/> metres long. One in a few of a volley lights what is round it.</summary>
    internal void Fire(Vector3 muzzle, Vector3 direction, float grams, float size, bool lights)
    {
        Smoke(muzzle, direction, grams);
        engine.Presentation.EmitParticles(ParticleEffects.MuzzleFlash(muzzle, direction, ++seed, size));
        engine.Presentation.EmitParticles(ParticleEffects.MuzzleSparks(muzzle, direction, ++seed, size, (uint)(16 + 30 * size)));
        if (lights) Flash(muzzle + direction * size * 0.4f, 60 * size * size, 9 + 9 * size);
    }

    internal void Smoke(Vector3 at, Vector3 direction, float grams)
    {
        shots.Add(new(at, direction, grams, MathF.Max(at.Y - Land.Height(at.X, at.Z), 0)));
        Burnt += grams;
    }

    internal void Flash(Vector3 at, float strength, float reach)
    {
        flashes[nextLight] = (at, strength, reach, FlashSeconds);
        nextLight = (nextLight + 1) % LightCount;
    }

    /// <summary>What a ball knocks out of the ground.</summary>
    internal void Strike(Vector3 at, float size)
    {
        engine.Presentation.EmitParticles(ParticleEffects.Impact(at, Vector3.UnitY, ++seed, size));
        if (size > 1) engine.Presentation.EmitParticles(ParticleEffects.Chips(at, Vector3.UnitY, ++seed, 0.06f, 60) with
        {
            Motion = ParticleEffects.Chips(at, Vector3.UnitY, seed).Motion with { ConeSpeedMin = 3, ConeSpeedMax = 11 },
        });
    }

    internal void Step(float seconds)
    {
        if (shots.Count > 0) engine.PowderSmoke.Fire(new PowderShotsRequest(shots.ToArray()));
        shots.Clear();
        for (int index = 0; index < LightCount; index++)
        {
            if (flashes[index].Left <= 0) continue;
            flashes[index].Left -= seconds;
            engine.Graphics.UpdateLight(new(lights[index], Light(index)));
        }
    }

    private LightRequest Light(int index)
    {
        (Vector3 at, float strength, float reach, float left) = flashes[index];
        float share = MathF.Pow(Math.Clamp(left / FlashSeconds, 0, 1), Fade);
        return new(firstLight + (ulong)index, false, 0, new LightDescriptor(LightKind.Point, FlashColour, strength * share, share > 0, at,
            Vector3.UnitY, true, MathF.Max(reach, 1), 2, 0, 0, LightShadowIntent.Disabled));
    }

    public void Dispose()
    {
        foreach (Light light in lights) light.Dispose();
    }
}
