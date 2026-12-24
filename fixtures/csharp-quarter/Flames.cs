using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>Flames, sparks, embers and firelight for whatever burns: one emitter each over the list of all of it.</summary>
internal sealed class Flames : IDisposable
{
    private const ulong ByCount = 1, ByWatts = 2, FirstEmitter = 1, FirstLight = 200;
    private const int PlaceSteps = 6, MostLights = 9, ShadowedLights = 3, Frames = 8;
    private const uint MostFlames = 40_000, MostSparks = 6_000;
    private const float FlamesASecond = 5, SmallFireFlames = 40, MostSmallFireFlames = 2_400, MostFlamesASecond = 24_000, SparksAWatt = 1 / 9_000f, MostSparksASecond = 1_600, RateChange = 0.1f;
    private const float Hearth = 2, LightWatts = 90_000, LightReach = 13, MostIntensity = 40, Fades = 5, Look = Plan.Voxel;
    private static readonly Vector3 FireColour = new(1, 0.42f, 0.13f);
    private static readonly PresentationParticleColorKey[] Colours =
        [new(0, new(2, 0.8f, 0.2f, 0)), new(0.1f, new(2.5f, 0.85f, 0.14f, 0.75f)), new(0.5f, new(1.9f, 0.42f, 0.04f, 0.6f)), new(1, new(0.6f, 0.05f, 0.005f, 0))];
    private static readonly PresentationParticleColorKey[] SparkColours = [new(0, new(7, 2.6f, 0.6f, 1)), new(0.6f, new(4, 0.9f, 0.1f, 1)), new(1, new(1, 0.1f, 0, 0))];

    private readonly IEngineContext engine;
    private readonly Dictionary<(int, int, int), (ulong Id, Light Light, Vector3 At, float Watts)> lights = [];
    private readonly List<PresentationParticlePlace> byCount = [], byWatts = [];
    private readonly RenderResource flame, ember;
    private readonly Emitter flames, sparks;
    private int step;
    private ulong named = FirstLight;
    private double time;

    public Flames(IEngineContext engine, Look look)
    {
        this.engine = engine;
        flame = look.Picture("flame", TextureWrap.Clamp);
        ember = look.Picture("ember", TextureWrap.Clamp);
        flames = new(engine, Sheet());
        sparks = new(engine, Sparks());
    }

    /// <summary>What burns altogether, in watts, when it was last looked at.</summary>
    public float Watts { get; private set; }
    public int Burning { get; private set; }

    public void Step(List<(Vector3 At, float Watts)> fires, Cells cells, float seconds)
    {
        time += seconds;
        Dictionary<(int, int, int), (Vector3 Sum, float Watts)> hearths = [];
        (Watts, Burning) = (0, fires.Count);
        foreach ((Vector3 at, float watts) in fires)
        {
            (int, int, int) cell = Cell(at);
            (Vector3 sum, float all) = hearths.GetValueOrDefault(cell);
            hearths[cell] = (sum + at * watts, all + watts);
            Watts += watts;
        }
        Shine(hearths, seconds);
        if (step++ % PlaceSteps != 0 || fires.Count == 0 && byCount.Count == 0) return;
        const float half = 0.07f;
        byCount.Clear();
        byWatts.Clear();
        foreach ((Vector3 at, float watts) in fires)
        {
            // Flames stand as high as what burns about them makes them, and no higher than the ceiling.
            float height = Math.Clamp(0.235f * MathF.Pow(hearths[Cell(at)].Watts / 1_000, 0.4f), 0.3f, 2.4f), free = Look;
            while (free < height && cells.At(at + new Vector3(0, free, 0)) is Stuff.None) free += Look;
            byCount.Add(new() { Position = at, HalfWidth = half, Weight = 1, Scale = Math.Clamp(Math.Min(height, free * 1.4f), 0.2f, 2.4f) });
            byWatts.Add(new() { Position = at, HalfWidth = half, Weight = watts });
        }
        engine.Presentation.SetParticlePlaces(new(ByCount, byCount.ToArray()));
        engine.Presentation.SetParticlePlaces(new(ByWatts, byWatts.ToArray()));
        flames.Give(Math.Min(MostFlamesASecond, Math.Max(fires.Count * FlamesASecond, Math.Min(MostSmallFireFlames, fires.Count * SmallFireFlames))));
        sparks.Give(Math.Min(MostSparksASecond, Watts * SparksAWatt));
    }

    public void Dispose()
    {
        foreach ((_, Light light, _, _) in lights.Values) light.Dispose();
        sparks.Dispose();
        flames.Dispose();
    }

    private static (int, int, int) Cell(Vector3 at) => ((int)MathF.Floor(at.X / Hearth), (int)MathF.Floor(at.Y / Hearth), (int)MathF.Floor(at.Z / Hearth));

    /// <summary>An emitter whose rate follows the fire.</summary>
    private sealed class Emitter(IEngineContext engine, PresentationParticleDescriptor descriptor) : IDisposable
    {
        private PresentationParticleDescriptor given = descriptor;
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

    /// <summary>Flames a metre high; each place says how much more or less its own are.</summary>
    private PresentationParticleDescriptor Sheet()
    {
        const float life = 0.55f, speed = 0.9f, size = 0.5f, sway = 0.12f;
        return Billboard("quarter.flames", flame, FirstEmitter, ByCount, MostFlames) with
        {
            Blend = PresentationParticleBlendMode.Alpha,
            SpriteFrameCount = Frames,
            FlipbookFramesPerSecond = 14,
            ColorCurve = Colours,
            Anchor = new() { Kind = PresentationAnchorKind.World, Offset = new(0, size * 0.25f, 0) },
            ScaledByPlaces = true,
            LifetimeMinSeconds = life * 0.7f,
            LifetimeMaxSeconds = life * 1.3f,
            VelocityMin = new(-sway, speed * 0.7f, -sway),
            VelocityMax = new(sway, speed * 1.2f, sway),
            Acceleration = new(0, speed, 0),
            SoftnessMetres = 0.15f,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * 0.7f), new(0.35f, size * 1.3f), new(1, size * 0.6f) },
            Motion = new() { SpawnHalfExtents = new(0.08f, 0.04f, 0.08f), Drag = 1, Wind = 0.75f, Turbulence = 0.6f, TurbulenceMetres = 0.9f, SizeSpread = 0.55f, ShadeSpread = 0.3f },
        };
    }

    private PresentationParticleDescriptor Sparks() => Billboard("quarter.sparks", ember, FirstEmitter + 1, ByWatts, MostSparks) with
    {
        LifetimeMinSeconds = 1,
        LifetimeMaxSeconds = 4.5f,
        VelocityMin = new(-0.6f, 0.8f, -0.6f),
        VelocityMax = new(0.6f, 3.4f, 0.6f),
        Acceleration = new(0, 2.6f, 0),
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.04f), new(0.7f, 0.028f), new(1, 0.01f) },
        ColorCurve = SparkColours,
        Motion = new()
        {
            SpawnHalfExtents = new(0.2f, 0.1f, 0.2f), Drag = 1.6f, Wind = 0.9f, Turbulence = 1.5f, TurbulenceMetres = 0.8f,
            Facing = PresentationParticleFacing.Velocity, StretchSeconds = 0.014f, SizeSpread = 0.6f, ShadeSpread = 0.7f,
        },
    };

    private static PresentationParticleDescriptor Billboard(string name, RenderResource sprite, ulong id, ulong places, uint most) => new()
    {
        SignalId = name,
        LogicalId = id,
        Visible = true,
        Anchor = new() { Kind = PresentationAnchorKind.World },
        Visual = PresentationParticleVisual.Billboard,
        Sprite = sprite,
        SpriteFrameCount = 1,
        SizeMode = PresentationParticleSizeMode.World,
        Blend = PresentationParticleBlendMode.Additive,
        Places = places,
        MaxParticles = most,
        Seed = id,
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
        return new(LightKind.Point, FireColour, Math.Min(MostIntensity, 7 * MathF.Sqrt(watts / LightWatts)) * flicker, watts > 0, at + new Vector3(0, 0.35f, 0), -Vector3.UnitY,
            true, LightReach, 2, 0, 0, shadows ? LightShadowIntent.Requested : LightShadowIntent.Disabled);
    }
}
