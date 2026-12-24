using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>Something on fire, and how far up it is free.</summary>
internal readonly record struct Burning(Vector3 At, float Watts, float Free);

/// <summary>Flames, sparks and firelight for whatever burns.</summary>
internal sealed class Flames : IDisposable
{
    private const int Tongues = 48, Sparks = 3, MostLights = 8, ShadowedLights = 3;
    private const float LightEvery = 1.6f, LightWatts = 60_000, LightReach = 9, MostIntensity = 28, Fades = 5;
    private const ulong FirstLight = 200;
    private const ushort Frames = 8;
    private static readonly Vector3 FireColour = new(1, 0.42f, 0.13f);
    private static readonly PresentationParticleColorKey[] Colours =
    [
        new(0, new(0.7f, 0.3f, 0.1f, 0)), new(0.12f, new(1.7f, 0.62f, 0.13f, 0.7f)), new(0.55f, new(1.2f, 0.27f, 0.035f, 0.55f)), new(1, new(0.4f, 0.04f, 0.005f, 0)),
    ];
    private static readonly PresentationParticleColorKey[] SparkColours = [new(0, new(7, 2.6f, 0.6f, 1)), new(0.6f, new(4, 0.9f, 0.1f, 1)), new(1, new(1, 0.1f, 0, 0))];

    private readonly IEngineContext engine;
    private readonly RenderResource flame, ember, smoke;
    private readonly Dictionary<(int, int, int), (ulong Id, Light Light, Vector3 At, float Watts)> lights = [];
    private readonly Random chance = new(12372);
    private ulong seed, named = FirstLight;
    private double time;

    public Flames(IEngineContext engine)
    {
        this.engine = engine;
        flame = engine.Graphics.OpenResource(new("flame.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        smoke = engine.Graphics.OpenResource(new("smoke.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        ember = engine.Graphics.OpenResource(new("ember.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
    }

    public void Step(IReadOnlyList<Burning> fires, Vector3 wind, Func<Vector3, bool> blocks, bool open, float seconds)
    {
        time += seconds;
        Dictionary<(int, int, int), (Vector3 Sum, float Watts)> hearths = [];
        float all = 0;
        foreach (Burning fire in fires)
        {
            (int, int, int) cell = ((int)MathF.Floor(fire.At.X / LightEvery), (int)MathF.Floor(fire.At.Y / LightEvery), (int)MathF.Floor(fire.At.Z / LightEvery));
            (Vector3 sum, float watts) = hearths.GetValueOrDefault(cell);
            hearths[cell] = (sum + fire.At * fire.Watts, watts + fire.Watts);
            all += fire.Watts;
        }
        Shine(hearths, seconds);
        if (all <= 0) return;
        int tongues = Math.Min(Tongues, 2 + fires.Count / 2);
        // Past what can be flying, each flame stands for more of the fire.
        float wide = Math.Clamp(MathF.Sqrt(fires.Count / (tongues * 14f)), 1, 2.4f);
        for (int at = 0; at < tongues; at++)
        {
            Burning fire = Draw(fires, all);
            // Flames stand as high as what burns about them together makes them.
            float near = hearths[((int)MathF.Floor(fire.At.X / LightEvery), (int)MathF.Floor(fire.At.Y / LightEvery), (int)MathF.Floor(fire.At.Z / LightEvery))].Watts;
            Rise(fire, Math.Clamp(0.235f * MathF.Pow(near / 1000, 0.4f), 0.3f, 2.6f), wind, wide, blocks);
        }
        if (chance.NextSingle() < Math.Min(1, all / 400_000)) for (int at = 0; at < Sparks; at++) Fly(Draw(fires, all).At, wind);
        // In the open nothing else shows the smoke.
        if (open && chance.NextSingle() < Math.Min(1, all / 3_000_000)) Billow(Draw(fires, all).At, wind);
    }

    public void Dispose()
    {
        foreach ((_, Light light, _, _) in lights.Values) light.Dispose();
        smoke.Dispose();
        ember.Dispose();
        flame.Dispose();
    }

    private Burning Draw(IReadOnlyList<Burning> fires, float all)
    {
        float left = chance.NextSingle() * all;
        foreach (Burning fire in fires)
            if ((left -= fire.Watts) <= 0) return fire;
        return fires[^1];
    }

    private void Rise(Burning fire, float height, Vector3 wind, float wide, Func<Vector3, bool> blocks)
    {
        float free = Math.Max(0.15f, Math.Min(height, fire.Free)), life = 0.35f + 0.22f * height, speed = free / life, size = (0.16f + 0.2f * height) * wide;
        // What a ceiling keeps from rising runs along under it, as far as the walls.
        float along = chance.NextSingle() * MathF.Tau, reach = Math.Max(0, (height - free) * 0.7f * chance.NextSingle()), clear = 0;
        Vector3 way = new(MathF.Cos(along), 0, MathF.Sin(along)), eaves = fire.At + new Vector3(0, free * 0.8f, 0);
        while (clear < reach + size / 2 && !blocks(eaves + way * clear)) clear += 0.1f;
        Vector3 aside = way * (Math.Clamp(clear - size / 2, 0, reach) / life);
        const float sway = 0.12f;
        engine.Presentation.EmitParticles(Billboard("fire.flames", fire.At, flame, 1) with
        {
            SpriteFrameCount = Frames,
            FlipbookFramesPerSecond = 14,
            LifetimeMinSeconds = life * 0.75f,
            LifetimeMaxSeconds = life * 1.25f,
            VelocityMin = aside + new Vector3(-sway, speed * 0.7f, -sway) + wind * 0.35f,
            VelocityMax = aside + new Vector3(sway, speed * 1.2f, sway) + wind * 0.6f,
            SoftnessMetres = 0.12f,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * 0.7f), new(0.4f, size * 1.25f), new(1, size * 0.7f) },
            ColorCurve = Colours,
        });
    }

    private void Billow(Vector3 at, Vector3 wind) => engine.Presentation.EmitParticles(Billboard("fire.smoke", at + new Vector3(0, 1.4f, 0), smoke, 1) with
    {
        Blend = PresentationParticleBlendMode.Alpha,
        LifetimeMinSeconds = 4,
        LifetimeMaxSeconds = 8,
        VelocityMin = new Vector3(-0.4f, 1.2f, -0.4f) + wind * 0.7f,
        VelocityMax = new Vector3(0.4f, 2.4f, 0.4f) + wind,
        SoftnessMetres = 1,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 1), new(1, 8) },
        ColorCurve = new PresentationParticleColorKey[] { new(0, new(0.35f, 0.14f, 0.05f, 0)), new(0.1f, new(0.09f, 0.07f, 0.06f, 0.4f)), new(1, new(0.13f, 0.12f, 0.12f, 0)) },
    });

    private void Fly(Vector3 at, Vector3 wind) => engine.Presentation.EmitParticles(Billboard("fire.sparks", at, ember, 1) with
    {
        LifetimeMinSeconds = 0.8f,
        LifetimeMaxSeconds = 2.4f,
        VelocityMin = new Vector3(-0.7f, 0.8f, -0.7f) + wind * 0.5f,
        VelocityMax = new Vector3(0.7f, 2.6f, 0.7f) + wind,
        Acceleration = new(0, 0.35f, 0),
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.028f), new(1, 0.012f) },
        ColorCurve = SparkColours,
    });

    private PresentationParticleDescriptor Billboard(string name, Vector3 at, RenderResource sprite, uint count) => new()
    {
        SignalId = name,
        Visible = true,
        Anchor = new() { Kind = PresentationAnchorKind.World, Position = at },
        Visual = PresentationParticleVisual.Billboard,
        Sprite = sprite,
        SpriteFrameCount = 1,
        SizeMode = PresentationParticleSizeMode.World,
        Blend = PresentationParticleBlendMode.Additive,
        BurstCount = count,
        MaxParticles = count,
        Seed = seed++,
    };

    /// <summary>One lamp for what burns in each cell of a coarse grid, the brightest of them, which follow it smoothly.</summary>
    private void Shine(Dictionary<(int, int, int), (Vector3 Sum, float Watts)> hearths, float seconds)
    {
        float follow = 1 - MathF.Exp(-Fades * seconds);
        HashSet<(int, int, int)> lit = [.. hearths.OrderByDescending(hearth => hearth.Value.Watts).Take(MostLights).Select(hearth => hearth.Key)];
        foreach ((int, int, int) cell in lit)
            if (!lights.ContainsKey(cell))
            {
                ulong id = named++;
                Vector3 at = hearths[cell].Sum / hearths[cell].Watts;
                lights[cell] = (id, engine.Graphics.CreateLight(new(id, false, 0, Lamp(at, 0, 0, false))), at, 0);
            }
        (int, int, int)[] shadowed = [.. lights.OrderByDescending(light => light.Value.Watts).Take(ShadowedLights).Select(light => light.Key)];
        foreach (((int, int, int) cell, (ulong id, Light light, Vector3 at, float watts)) in lights.ToArray())
        {
            (Vector3 sum, float wanted) = lit.Contains(cell) ? hearths[cell] : default;
            float now = watts + (wanted - watts) * follow;
            if (wanted == 0 && now < 200) { light.Dispose(); lights.Remove(cell); continue; }
            Vector3 there = wanted > 0 ? Vector3.Lerp(at, sum / wanted, follow) : at;
            lights[cell] = (id, light, there, now);
            engine.Graphics.UpdateLight(new(light, new(id, false, 0, Lamp(there, now, id * 1.7, shadowed.Contains(cell)))));
        }
    }

    private LightDescriptor Lamp(Vector3 at, float watts, double phase, bool shadows)
    {
        float flicker = 1 + 0.16f * (float)(Math.Sin(time * 11 + phase) + 0.6 * Math.Sin(time * 27 + phase * 3)) / 1.6f;
        return new(LightKind.Point, FireColour, Math.Min(MostIntensity, 13 * MathF.Sqrt(watts / LightWatts)) * flicker, watts > 0, at + new Vector3(0, 0.25f, 0), -Vector3.UnitY,
            true, LightReach, 2, 0, 0, shadows ? LightShadowIntent.Requested : LightShadowIntent.Disabled);
    }
}
