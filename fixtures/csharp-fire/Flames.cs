using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>Something on fire.</summary>
internal readonly record struct Burning(Vector3 At, float Watts);

/// <summary>Flames, sparks and firelight for whatever burns.</summary>
internal sealed class Flames : IDisposable
{
    // The Engine steps every burst that lives, so a few hold many sprites each and none holds one.
    private const int Fed = 24, FlamesEach = 3, FrontFlamesEach = 2, FlameSteps = 48, MostTongues = 64, MostPatches = 480, MostLights = 8, ShadowedLights = 3, CoalSteps = 30;
    private const float CoalPatch = 2;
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
    private readonly Dictionary<(int, int), (Vector3 Sum, int Count)> ashes = [];
    private readonly float[] owed = new float[Enum.GetValues<Bits>().Length];
    private int step, turn;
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
        step++;
        Glow();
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
        // A few flames on everything that burns, and more on a small fire.
        float births = Math.Max(fires.Count * (open ? FrontFlamesEach : FlamesEach) / (float)FlameSteps, Math.Min(40, 2 + fires.Count / 2));
        if (open && hearths.Count > Fed)
        {
            // A wide front: each patch of it has its turn, for all the steps until the next, and the wider it is the larger they are.
            float wide = LightEvery;
            List<Patch> patches = Patches(fires, wide);
            while (patches.Count > MostPatches) patches = Patches(fires, wide *= 2);
            for (int at = 0; at < Fed; at++)
            {
                // Neighbours do not have theirs together.
                const int mixes = 7919;
                turn = (turn + mixes) % patches.Count;
                Patch patch = patches[turn];
                uint tongues = (uint)Math.Clamp(MathF.Round(births * patch.Count / fires.Count * patches.Count / Fed), 1, MostTongues);
                float share = LightEvery * LightEvery / (wide * wide);
                Rise(new((patch.Low + patch.High) / 2, patch.Watts), Height(patch.Watts * share), tongues, (patch.High - patch.Low) / 2 + new Vector3(0.2f, 0.04f, 0.2f), blocks, true);
            }
        }
        else
        {
            int fed = Math.Min(Fed, 2 + fires.Count / 2);
            uint tongues = (uint)Math.Clamp(births / fed, 1, MostTongues);
            for (int at = 0; at < fed; at++)
            {
                Burning fire = Draw(fires, all);
                float near = hearths[((int)MathF.Floor(fire.At.X / LightEvery), (int)MathF.Floor(fire.At.Y / LightEvery), (int)MathF.Floor(fire.At.Z / LightEvery))].Watts;
                Rise(fire, Height(near), tongues, new(Math.Min(0.2f, 0.05f + 0.05f * (tongues - 1)), 0.04f, Math.Min(0.2f, 0.05f + 0.05f * (tongues - 1))), blocks, open);
            }
        }
        Often(Bits.Sparks, all / 300_000, 1, 1, sparks => Fly(Draw(fires, all).At, sparks));
        if (!open) Often(Bits.Coals, fires.Count / 1200f, 6, 2, coals => Coals(Draw(fires, all).At, 0.07f + 0.02f * coals, coals));
        // In the open nothing else shows the smoke.
        else Often(Bits.Smoke, all / 25_000_000, 8, 4, puffs => Billow(Draw(fires, all).At, puffs));
    }

    public void Dispose()
    {
        foreach ((_, Light light, _, _) in lights.Values) light.Dispose();
        smoke.Dispose();
        ember.Dispose();
        flame.Dispose();
    }

    /// <summary>Ground that has just burnt off glows for a while, a patch at a time.</summary>
    public void Smoulder(Vector3 at)
    {
        (int, int) patch = ((int)MathF.Floor(at.X / CoalPatch), (int)MathF.Floor(at.Z / CoalPatch));
        (Vector3 sum, int count) = ashes.GetValueOrDefault(patch);
        ashes[patch] = (sum + at, count + 1);
    }

    private void Glow()
    {
        if (step % CoalSteps != 0) return;
        foreach ((Vector3 sum, int count) in ashes.Values) Coals(sum / count, 0.25f * MathF.Sqrt(count), (uint)count * 2);
        ashes.Clear();
    }

    private enum Bits { Sparks, Coals, Smoke }

    /// <summary>Adds up a share of one a step, and every few steps hands out what came together in a few lots.</summary>
    private void Often(Bits bits, float share, int every, int most, Action<uint> how)
    {
        const float mostShare = 40, mostLot = 64;
        ref float came = ref owed[(int)bits];
        came += Math.Min(share, mostShare);
        if (step % every != 0) return;
        int lots = Math.Min((int)came, most);
        if (lots == 0) return;
        uint each = (uint)Math.Min(came / lots, mostLot);
        for (int at = 0; at < lots; at++) how(each);
        came = Math.Min(came - lots * each, 1);
    }

    private Burning Draw(IReadOnlyList<Burning> fires, float all)
    {
        float left = chance.NextSingle() * all;
        foreach (Burning fire in fires)
            if ((left -= fire.Watts) <= 0) return fire;
        return fires[^1];
    }

    private readonly record struct Patch(Vector3 Low, Vector3 High, float Watts, int Count);

    /// <summary>What burns, by cells of a grid, and how far it reaches in each.</summary>
    private static List<Patch> Patches(IReadOnlyList<Burning> fires, float wide)
    {
        Dictionary<(int, int, int), Patch> found = [];
        foreach (Burning fire in fires)
        {
            (int, int, int) cell = ((int)MathF.Floor(fire.At.X / wide), (int)MathF.Floor(fire.At.Y / wide), (int)MathF.Floor(fire.At.Z / wide));
            Patch patch = found.GetValueOrDefault(cell, new(fire.At, fire.At, 0, 0));
            found[cell] = new(Vector3.Min(patch.Low, fire.At), Vector3.Max(patch.High, fire.At), patch.Watts + fire.Watts, patch.Count + 1);
        }
        return [.. found.Values];
    }

    /// <summary>Flames stand as high as what burns about them together makes them.</summary>
    private static float Height(float watts) => Math.Clamp(0.235f * MathF.Pow(watts / 1000, 0.4f), 0.3f, 2.6f);

    private void Rise(Burning fire, float height, uint tongues, Vector3 half, Func<Vector3, bool> blocks, bool rooted)
    {
        const float look = Plan.Voxel;
        float free = look;
        while (free < height && !blocks(fire.At + new Vector3(0, free, 0))) free += look;
        free = Math.Max(0.15f, Math.Min(height, free));
        float life = 0.35f + 0.22f * height, speed = free / life, size = 0.16f + 0.2f * height, soft = 0.12f, uneven = 0.45f;
        Vector3 from = fire.At;
        if (rooted)
        {
            // Grass burns in a sheet: large flames that lean on each other and hardly leave the ground.
            (size, speed, soft, uneven) = (0.25f + 0.5f * height, speed * 0.25f, 0.3f, 0.55f);
            from.Y += size * 0.25f;
        }
        // What a ceiling keeps from rising runs along under it, as far as the walls.
        float along = chance.NextSingle() * MathF.Tau, reach = Math.Max(0, (height - free) * 0.7f * chance.NextSingle()), clear = 0;
        Vector3 way = new(MathF.Cos(along), 0, MathF.Sin(along)), eaves = fire.At + new Vector3(0, free * 0.8f, 0);
        while (clear < reach + size / 2 && !blocks(eaves + way * clear)) clear += 0.1f;
        Vector3 aside = way * (Math.Clamp(clear - size / 2, 0, reach) / life);
        const float sway = 0.12f;
        engine.Presentation.EmitParticles(Billboard("fire.flames", from, flame, tongues) with
        {
            Blend = PresentationParticleBlendMode.Alpha,
            SpriteFrameCount = Frames,
            FlipbookFramesPerSecond = 14,
            LifetimeMinSeconds = life * 0.7f,
            LifetimeMaxSeconds = life * 1.3f,
            VelocityMin = aside + new Vector3(-sway, speed * 0.7f, -sway),
            VelocityMax = aside + new Vector3(sway, speed * 1.2f, sway),
            Acceleration = new(0, speed, 0),
            SoftnessMetres = soft,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * 0.7f), new(0.35f, size * 1.3f), new(1, size * 0.6f) },
            ColorCurve = Colours,
            Motion = new()
            {
                SpawnHalfExtents = half, Drag = 1, Wind = 0.75f, Turbulence = 0.35f + 0.25f * height, TurbulenceMetres = 0.5f + 0.4f * height,
                SizeSpread = uneven, ShadeSpread = 0.3f,
            },
        });
    }

    /// <summary>Glowing bits on what burns or has just burnt.</summary>
    private void Coals(Vector3 at, float half, uint count) => engine.Presentation.EmitParticles(Billboard("fire.coals", at, ember, count) with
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
            SpawnHalfExtents = new(0.6f + 0.1f * puffs, 0.3f, 0.6f + 0.1f * puffs), Drag = 0.8f, Wind = 1, Turbulence = 0.9f, TurbulenceMetres = 4, Turned = true,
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
            SpawnHalfExtents = new(0.2f + 0.03f * sparks, 0.1f, 0.2f + 0.03f * sparks), Drag = 1.6f, Wind = 0.9f, Turbulence = 1.5f, TurbulenceMetres = 0.8f,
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
