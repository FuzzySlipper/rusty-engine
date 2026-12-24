using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>Something on fire, and how far up it is free.</summary>
internal readonly record struct Burning(Vector3 At, float Watts, float Free);

/// <summary>Flames, sparks and firelight for whatever burns.</summary>
internal sealed class Flames : IDisposable
{
    private const int Fed = 40, FlamesEach = 3, FedFlying = 48, MostLights = 8, ShadowedLights = 3;
    private const float LightEvery = 1.6f, LightWatts = 60_000, LightReach = 9, MostIntensity = 28, Fades = 5;
    private const ulong FirstLight = 200;
    private const ushort Frames = 8;
    private static readonly Vector3 FireColour = new(1, 0.42f, 0.13f);
    private static readonly PresentationParticleColorKey[] Colours =
    [
        new(0, new(2, 0.8f, 0.2f, 0)), new(0.1f, new(2.5f, 0.85f, 0.14f, 0.75f)), new(0.5f, new(1.9f, 0.42f, 0.04f, 0.6f)), new(1, new(0.6f, 0.05f, 0.005f, 0)),
    ];
    private static readonly PresentationParticleColorKey[] SparkColours = [new(0, new(7, 2.6f, 0.6f, 1)), new(0.6f, new(4, 0.9f, 0.1f, 1)), new(1, new(1, 0.1f, 0, 0))];

    private static readonly PresentationParticleColorKey[] CoalColours = [new(0, new(5, 1.3f, 0.15f, 1)), new(0.3f, new(2.4f, 0.4f, 0.03f, 1)), new(0.6f, new(3, 0.6f, 0.05f, 1)), new(1, new(0.3f, 0.02f, 0, 0))];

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

    public void Step(IReadOnlyList<Burning> fires, Func<Vector3, bool> blocks, bool open, float seconds)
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
        int fed = Math.Min(Fed, 2 + fires.Count / 2);
        // Each that is fed stands for as many as it takes for a few flames on everything that burns.
        uint tongues = (uint)Math.Clamp(fires.Count * FlamesEach / (fed * FedFlying), 1, 14);
        for (int at = 0; at < fed; at++)
        {
            Burning fire = Draw(fires, all);
            // Flames stand as high as what burns about them together makes them.
            float near = hearths[((int)MathF.Floor(fire.At.X / LightEvery), (int)MathF.Floor(fire.At.Y / LightEvery), (int)MathF.Floor(fire.At.Z / LightEvery))].Watts;
            Rise(fire, Math.Clamp(0.235f * MathF.Pow(near / 1000, 0.4f), 0.3f, 2.6f), tongues, blocks);
        }
        Often(all / 300_000, sparks => Fly(Draw(fires, all).At, sparks));
        if (!open) Often(fires.Count / 1200f, _ => Coals(Draw(fires, all).At, 0.07f, 1));
        // In the open nothing else shows the smoke.
        else Often(all / 25_000_000, puffs => Billow(Draw(fires, all).At, puffs));
    }

    public void Dispose()
    {
        foreach ((_, Light light, _, _) in lights.Values) light.Dispose();
        smoke.Dispose();
        ember.Dispose();
        flame.Dispose();
    }

    /// <summary>Does something as many times a step as a share says, or now and then.</summary>
    private void Often(float share, Action<uint> how)
    {
        const int most = 6;
        int times = (int)Math.Min(share, 40);
        if (chance.NextSingle() < share - times) times++;
        for (int at = 0; at < Math.Min(times, most); at++) how((uint)Math.Max(1, times / most));
    }

    private Burning Draw(IReadOnlyList<Burning> fires, float all)
    {
        float left = chance.NextSingle() * all;
        foreach (Burning fire in fires)
            if ((left -= fire.Watts) <= 0) return fire;
        return fires[^1];
    }

    private void Rise(Burning fire, float height, uint tongues, Func<Vector3, bool> blocks)
    {
        float free = Math.Max(0.15f, Math.Min(height, fire.Free)), life = 0.35f + 0.22f * height, speed = free / life, size = 0.16f + 0.2f * height;
        // What a ceiling keeps from rising runs along under it, as far as the walls.
        float along = chance.NextSingle() * MathF.Tau, reach = Math.Max(0, (height - free) * 0.7f * chance.NextSingle()), clear = 0;
        Vector3 way = new(MathF.Cos(along), 0, MathF.Sin(along)), eaves = fire.At + new Vector3(0, free * 0.8f, 0);
        while (clear < reach + size / 2 && !blocks(eaves + way * clear)) clear += 0.1f;
        Vector3 aside = way * (Math.Clamp(clear - size / 2, 0, reach) / life);
        const float sway = 0.12f, mostSpread = 0.9f;
        float spread = Math.Min(mostSpread, 0.05f + 0.12f * (tongues - 1));
        engine.Presentation.EmitParticles(Billboard("fire.flames", fire.At, flame, tongues) with
        {
            Blend = PresentationParticleBlendMode.Alpha,
            SpriteFrameCount = Frames,
            FlipbookFramesPerSecond = 14,
            LifetimeMinSeconds = life * 0.7f,
            LifetimeMaxSeconds = life * 1.3f,
            VelocityMin = aside + new Vector3(-sway, speed * 0.7f, -sway),
            VelocityMax = aside + new Vector3(sway, speed * 1.2f, sway),
            Acceleration = new(0, speed, 0),
            SoftnessMetres = 0.12f,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * 0.7f), new(0.35f, size * 1.3f), new(1, size * 0.6f) },
            ColorCurve = Colours,
            Motion = new()
            {
                SpawnHalfExtents = new(spread, 0.04f, spread), Drag = 1, Wind = 0.75f, Turbulence = 0.35f + 0.25f * height, TurbulenceMetres = 0.5f + 0.4f * height,
                SizeSpread = 0.45f, ShadeSpread = 0.3f,
            },
        });
    }

    /// <summary>Glowing bits on what burns or has just burnt.</summary>
    public void Coals(Vector3 at, float half, uint count) => engine.Presentation.EmitParticles(Billboard("fire.coals", at, ember, count) with
    {
        LifetimeMinSeconds = 2,
        LifetimeMaxSeconds = 9,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.05f), new(1, 0.02f) },
        ColorCurve = CoalColours,
        Motion = new() { SpawnHalfExtents = new(half, 0.02f, half), SizeSpread = 0.6f, ShadeSpread = 0.7f },
    });

    private void Billow(Vector3 at, uint puffs) => engine.Presentation.EmitParticles(Billboard("fire.smoke", at + new Vector3(0, 1.6f, 0), smoke, puffs) with
    {
        Blend = PresentationParticleBlendMode.Alpha,
        Lit = true,
        LifetimeMinSeconds = 5,
        LifetimeMaxSeconds = 12,
        VelocityMin = new(-0.3f, 1.5f, -0.3f),
        VelocityMax = new(0.3f, 3, 0.3f),
        Acceleration = new(0, 1.4f, 0),
        SoftnessMetres = 1,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.9f), new(0.3f, 4), new(1, 11) },
        ColorCurve = new PresentationParticleColorKey[] { new(0, new(0.2f, 0.18f, 0.17f, 0)), new(0.08f, new(0.16f, 0.15f, 0.14f, 0.5f)), new(0.5f, new(0.24f, 0.23f, 0.23f, 0.3f)), new(1, new(0.34f, 0.33f, 0.33f, 0)) },
        Motion = new()
        {
            SpawnHalfExtents = new(0.6f, 0.3f, 0.6f), Drag = 0.8f, Wind = 1, Turbulence = 0.9f, TurbulenceMetres = 4, Turned = true,
            SpinMinDegreesPerSecond = -14, SpinMaxDegreesPerSecond = 14, SizeSpread = 0.4f, ShadeSpread = 0.4f,
        },
    });

    private void Fly(Vector3 at, uint sparks) => engine.Presentation.EmitParticles(Billboard("fire.sparks", at, ember, sparks) with
    {
        LifetimeMinSeconds = 1,
        LifetimeMaxSeconds = 4.5f,
        VelocityMin = new(-0.6f, 0.8f, -0.6f),
        VelocityMax = new(0.6f, 3.4f, 0.6f),
        Acceleration = new(0, 2.6f, 0),
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.034f), new(0.7f, 0.024f), new(1, 0.008f) },
        ColorCurve = SparkColours,
        HasCollision = false,
        MeetsWorld = true,
        Collision = new() { Radius = 0.01f, Restitution = 0.2f, Friction = 0.3f, MaximumImpacts = 8, SleepSpeed = 0.1f, LimitBehavior = PresentationParticleCollisionLimitBehavior.Kill },
        Motion = new()
        {
            SpawnHalfExtents = new(0.2f, 0.1f, 0.2f), Drag = 1.6f, Wind = 0.9f, Turbulence = 1.5f, TurbulenceMetres = 0.8f,
            Facing = PresentationParticleFacing.Velocity, StretchSeconds = 0.014f, SizeSpread = 0.6f, ShadeSpread = 0.7f,
        },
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
        return new(LightKind.Point, FireColour, Math.Min(MostIntensity, 7 * MathF.Sqrt(watts / LightWatts)) * flicker, watts > 0, at + new Vector3(0, 0.25f, 0), -Vector3.UnitY,
            true, LightReach, 2, 0, 0, shadows ? LightShadowIntent.Requested : LightShadowIntent.Disabled);
    }
}
