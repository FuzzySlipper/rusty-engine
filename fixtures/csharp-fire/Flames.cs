using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>Something on fire.</summary>
internal readonly record struct Burning(Vector3 At, float Watts);

/// <summary>Flames, sparks and firelight for whatever burns.</summary>
internal sealed class Flames : IDisposable
{
    // The Engine steps every burst that lives, so a few hold many sprites each and none holds one.
    private const int Fed = 24, FlamesEach = 3, FlameSteps = 48, MostTongues = 64, MostLights = 8, ShadowedLights = 3, CoalSteps = 30;
    // In the open one emitter each gives flames, sparks and smoke to all that burns, by two lists of places: one that gives
    // everything as many, and one that goes by the watts.
    private const ulong ByCount = 1, ByWatts = 2, JustBurnt = 3, FirstEmitter = 1;
    private const int PlaceSteps = 6;
    private const uint MostFlames = 60_000, MostSparks = 8_000, MostPuffs = 16_000;
    private const float FlamesASecond = 2.5f, FewestFlames = 120, SmallFireFlames = 30, MostSmallFireFlames = 2_400;
    private const float SparksAWatt = 1 / 5_000f, MostSparksASecond = 2_400, PuffsAWatt = 1 / 420_000f, MostPuffsASecond = 1_800, RateChange = 0.1f;
    private const uint CoalsEach = 2;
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
    private readonly float[] owed = new float[Enum.GetValues<Bits>().Length];
    private readonly List<PresentationParticlePlace> byCount = [], byWatts = [], ashes = [];
    private readonly Emitter flames, sparks, puffs;
    private int step;
    private ulong seed, named = FirstLight;
    private double time;

    public Flames(IEngineContext engine)
    {
        this.engine = engine;
        flame = engine.Graphics.OpenResource(new("flame.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        smoke = engine.Graphics.OpenResource(new("smoke.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        ember = engine.Graphics.OpenResource(new("ember.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        flames = new(engine, Sheet() with { LogicalId = FirstEmitter });
        sparks = new(engine, Spark(default, 0) with { LogicalId = FirstEmitter + 1, Places = ByWatts, MaxParticles = MostSparks });
        puffs = new(engine, Puff(default, 0) with { LogicalId = FirstEmitter + 2, Places = ByWatts, MaxParticles = MostPuffs });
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
            (int, int, int) cell = Cell(fire.At);
            (Vector3 sum, float watts) = hearths.GetValueOrDefault(cell);
            hearths[cell] = (sum + fire.At * fire.Watts, watts + fire.Watts);
            all += fire.Watts;
        }
        Shine(hearths, seconds);
        Spread(open ? fires : [], hearths, open ? all : 0);
        if (open || all <= 0) return;
        // A few flames on everything that burns, and more on a small fire.
        float births = Math.Max(fires.Count * FlamesEach / (float)FlameSteps, Math.Min(40, 2 + fires.Count / 2));
        int fed = Math.Min(Fed, 2 + fires.Count / 2);
        uint tongues = (uint)Math.Clamp(births / fed, 1, MostTongues);
        for (int at = 0; at < fed; at++)
        {
            Burning fire = Draw(fires, all);
            Rise(fire, Height(hearths[Cell(fire.At)].Watts), tongues, new(Math.Min(0.2f, 0.05f + 0.05f * (tongues - 1)), 0.04f, Math.Min(0.2f, 0.05f + 0.05f * (tongues - 1))), blocks);
        }
        Often(Bits.Sparks, all / 300_000, 1, 1, count => engine.Presentation.EmitParticles(Spark(Draw(fires, all).At, count)));
        Often(Bits.Coals, fires.Count / 1200f, 6, 2, coals => engine.Presentation.EmitParticles(Coal(Draw(fires, all).At, 0.07f + 0.02f * coals, coals)));
    }

    private static (int, int, int) Cell(Vector3 at) => ((int)MathF.Floor(at.X / LightEvery), (int)MathF.Floor(at.Y / LightEvery), (int)MathF.Floor(at.Z / LightEvery));

    /// <summary>Flames, sparks and smoke for a fire in the open, however wide it is.</summary>
    private void Spread(IReadOnlyList<Burning> fires, Dictionary<(int, int, int), (Vector3 Sum, float Watts)> hearths, float all)
    {
        if (step % PlaceSteps != 0 || fires.Count == 0 && byCount.Count == 0) return;
        const float half = 0.3f;
        byCount.Clear();
        byWatts.Clear();
        foreach (Burning fire in fires)
        {
            // Flames stand as high as what burns about them makes them; sparks and smoke are as large everywhere.
            byCount.Add(new() { Position = fire.At, HalfWidth = half, Weight = 1, Scale = Height(hearths[Cell(fire.At)].Watts) });
            byWatts.Add(new() { Position = fire.At, HalfWidth = half, Weight = fire.Watts });
        }
        engine.Presentation.SetParticlePlaces(new(ByCount, byCount.ToArray()));
        engine.Presentation.SetParticlePlaces(new(ByWatts, byWatts.ToArray()));
        flames.Give(Math.Max(fires.Count * FlamesASecond, Math.Min(MostSmallFireFlames, FewestFlames + fires.Count * SmallFireFlames)));
        sparks.Give(Math.Min(MostSparksASecond, all * SparksAWatt));
        puffs.Give(Math.Min(MostPuffsASecond, all * PuffsAWatt));
    }

    /// <summary>An emitter whose rate follows the fire.</summary>
    private sealed class Emitter(IEngineContext engine, PresentationParticleDescriptor descriptor) : IDisposable
    {
        private PresentationParticleDescriptor given = descriptor with { BurstCount = 0, RatePerSecond = 0 };
        private PresentationEmitter? emitter;

        public void Give(float rate)
        {
            // Little changes are not worth a new description.
            if (emitter is not null && Math.Abs(rate - given.RatePerSecond) <= RateChange * given.RatePerSecond) return;
            given = given with { RatePerSecond = rate };
            if (emitter is null) emitter = engine.Presentation.CreateEmitter(given);
            else engine.Presentation.UpdateEmitter(emitter, given);
        }

        public void Dispose() => emitter?.Dispose();
    }

    public void Dispose()
    {
        foreach ((_, Light light, _, _) in lights.Values) light.Dispose();
        puffs.Dispose();
        sparks.Dispose();
        flames.Dispose();
        smoke.Dispose();
        ember.Dispose();
        flame.Dispose();
    }

    /// <summary>Ground that has just burnt off glows for a while.</summary>
    public void Smoulder(Vector3 at) => ashes.Add(new() { Position = at, HalfWidth = 0.25f, Weight = 1 });

    private void Glow()
    {
        if (step % CoalSteps != 0 || ashes.Count == 0) return;
        // One burst for all of it: what it has given birth to does not need the list any more.
        engine.Presentation.SetParticlePlaces(new(JustBurnt, ashes.ToArray()));
        engine.Presentation.EmitParticles(Coal(default, 0, (uint)ashes.Count * CoalsEach) with { Places = JustBurnt });
        ashes.Clear();
    }

    private enum Bits { Sparks, Coals }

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

    /// <summary>Flames stand as high as what burns about them together makes them.</summary>
    private static float Height(float watts) => Math.Clamp(0.235f * MathF.Pow(watts / 1000, 0.4f), 0.3f, 2.6f);

    private void Rise(Burning fire, float height, uint tongues, Vector3 half, Func<Vector3, bool> blocks)
    {
        const float look = Plan.Voxel;
        float free = look;
        while (free < height && !blocks(fire.At + new Vector3(0, free, 0))) free += look;
        free = Math.Max(0.15f, Math.Min(height, free));
        float life = 0.35f + 0.22f * height, speed = free / life, size = 0.16f + 0.2f * height;
        // What a ceiling keeps from rising runs along under it, as far as the walls.
        float along = chance.NextSingle() * MathF.Tau, reach = Math.Max(0, (height - free) * 0.7f * chance.NextSingle()), clear = 0;
        Vector3 way = new(MathF.Cos(along), 0, MathF.Sin(along)), eaves = fire.At + new Vector3(0, free * 0.8f, 0);
        while (clear < reach + size / 2 && !blocks(eaves + way * clear)) clear += 0.1f;
        Vector3 aside = way * (Math.Clamp(clear - size / 2, 0, reach) / life);
        const float sway = 0.12f;
        engine.Presentation.EmitParticles(Flame("fire.flames", fire.At, tongues) with
        {
            LifetimeMinSeconds = life * 0.7f,
            LifetimeMaxSeconds = life * 1.3f,
            VelocityMin = aside + new Vector3(-sway, speed * 0.7f, -sway),
            VelocityMax = aside + new Vector3(sway, speed * 1.2f, sway),
            Acceleration = new(0, speed, 0),
            SoftnessMetres = 0.12f,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * 0.7f), new(0.35f, size * 1.3f), new(1, size * 0.6f) },
            Motion = new()
            {
                SpawnHalfExtents = half, Drag = 1, Wind = 0.75f, Turbulence = 0.35f + 0.25f * height, TurbulenceMetres = 0.5f + 0.4f * height,
                SizeSpread = 0.45f, ShadeSpread = 0.3f,
            },
        });
    }

    private PresentationParticleDescriptor Flame(string name, Vector3 at, uint count) => Billboard(name, at, flame, count) with
    {
        Blend = PresentationParticleBlendMode.Alpha,
        SpriteFrameCount = Frames,
        FlipbookFramesPerSecond = 14,
        ColorCurve = Colours,
    };

    /// <summary>
    /// Grass burns in a sheet: large flames that lean on each other and hardly leave the ground. These are a metre high, and
    /// each place says how much more or less its own are.
    /// </summary>
    private PresentationParticleDescriptor Sheet()
    {
        const float life = 0.57f, speed = 0.44f, size = 0.75f, sway = 0.12f;
        return Flame("fire.sheet", default, 0) with
        {
            Anchor = new() { Kind = PresentationAnchorKind.World, Offset = new(0, size * 0.25f, 0) },
            Places = ByCount,
            ScaledByPlaces = true,
            MaxParticles = MostFlames,
            LifetimeMinSeconds = life * 0.7f,
            LifetimeMaxSeconds = life * 1.3f,
            VelocityMin = new(-sway, speed * 0.7f, -sway),
            VelocityMax = new(sway, speed * 1.2f, sway),
            Acceleration = new(0, speed, 0),
            SoftnessMetres = 0.3f,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * 0.7f), new(0.35f, size * 1.3f), new(1, size * 0.6f) },
            Motion = new()
            {
                SpawnHalfExtents = new(0.1f, 0.04f, 0.1f), Drag = 1, Wind = 0.75f, Turbulence = 0.6f, TurbulenceMetres = 0.9f,
                SizeSpread = 0.55f, ShadeSpread = 0.3f,
            },
        };
    }

    /// <summary>Glowing bits on what burns or has just burnt.</summary>
    private PresentationParticleDescriptor Coal(Vector3 at, float half, uint count) => Billboard("fire.coals", at, ember, count) with
    {
        LifetimeMinSeconds = 2,
        LifetimeMaxSeconds = 9,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.05f), new(1, 0.02f) },
        ColorCurve = CoalColours,
        Motion = new() { SpawnHalfExtents = new(half, 0.02f, half), SizeSpread = 0.6f, ShadeSpread = 0.7f },
    };

    /// <summary>In the open nothing else shows the smoke.</summary>
    private PresentationParticleDescriptor Puff(Vector3 at, uint puffs) => Billboard("fire.smoke", at, smoke, puffs) with
    {
        Anchor = new() { Kind = PresentationAnchorKind.World, Position = at, Offset = new(0, 1.6f, 0) },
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
            SpawnHalfExtents = new(0.8f, 0.3f, 0.8f), Drag = 0.8f, Wind = 1, Turbulence = 0.9f, TurbulenceMetres = 4, Turned = true,
            SpinMinDegreesPerSecond = -14, SpinMaxDegreesPerSecond = 14, SizeSpread = 0.4f, ShadeSpread = 0.4f,
        },
    };

    private PresentationParticleDescriptor Spark(Vector3 at, uint sparks) => Billboard("fire.sparks", at, ember, sparks) with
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
    };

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
