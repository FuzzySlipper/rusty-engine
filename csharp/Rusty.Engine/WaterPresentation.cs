using System;
using System.Collections.Generic;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>What <see cref="WaterPresentation"/> draws the spray of falling water with.</summary>
public enum SprayPart
{
    /// <summary>The white mist about where it strikes.</summary>
    Mist,
    /// <summary>The drops that jump out of that.</summary>
    Drops,
}

/// <summary>How spray is to look: change what the game wants otherwise with <c>with</c>.</summary>
public sealed record SprayLook
{
    /// <summary>What it reflects, linear.</summary>
    public Color Mist { get; init; } = new(0.75f, 0.85f, 0.88f, 0.4f);
    public Color Drops { get; init; } = new(0.8f, 0.88f, 0.9f, 0.8f);
    /// <summary>How much there is of each.</summary>
    public float MistAmount { get; init; } = 1;
    public float DropAmount { get; init; } = 1;
    /// <summary>Streams of less, in cubic metres a second, throw up none.</summary>
    public float LeastFlow { get; init; } = 0.02f;

    /// <summary>Has the last word on what is given off: a sprite of the game's own, another size, a signal.</summary>
    public Func<SprayPart, PresentationParticleDescriptor, PresentationParticleDescriptor>? Vary { get; init; }

    /// <summary>
    /// Its emitters and list of particles' places take ids from here up, which the game's own are to stay below. Two places'
    /// spray drawn at once wants ranges of their own.
    /// </summary>
    public ulong FirstId { get; init; } = 3UL << 40;
}

/// <summary>
/// Draws the spray where the water of a place falls and strikes something: as much as there is of it, and thrown as high as it
/// comes fast. The water itself is <c>engine.PlaceWater.Show</c>'s. However many streams there are, they are two
/// emitters. Call <see cref="Update"/> once an update.
/// </summary>
public sealed class WaterPresentation : IDisposable
{
    private const float Every = 0.1f, Over = 0.05f;
    /// <summary>The speed at which the look's sizes are as given: from there things grow with the height the water falls.</summary>
    private const float Plain = 5, LeastScale = 0.3f, MostScale = 2.5f;
    private const float PuffsASecond = 15, PuffsAFlow = 5, MostPuffsAStream = 9, DropsAPuff = 3;
    private const uint MostMist = 6_000, MostDrops = 12_000;

    private readonly IEngineContext engine;
    private readonly List<PresentationParticlePlace> strikes = [];
    private readonly FollowingEmitter mist, drops;
    private readonly ulong firstId;
    private readonly int seed;
    private float waits = Every;

    /// <summary>Draws it until it is disposed.</summary>
    public WaterPresentation(IEngineContext engine, VoxelPlace place, SprayLook? look = null, int seed = 1)
    {
        this.engine = engine;
        this.seed = seed;
        Place = place;
        Look = look ?? new();
        firstId = Look.FirstId;
        mist = new(engine, firstId);
        drops = new(engine, firstId + 1);
    }

    /// <summary>The place it is drawn for: another one when the game builds its own anew.</summary>
    public VoxelPlace Place { get; set; }

    /// <summary>Changed at any time, it holds for what comes after.</summary>
    public SprayLook Look { get; set; }

    /// <summary>Goes on by <paramref name="seconds"/> of game time.</summary>
    public void Update(float seconds)
    {
        if ((waits += seconds) < Every) return;
        waits = 0;
        bool fell = strikes.Count > 0;
        strikes.Clear();
        float all = 0;
        foreach (PlaceWaterStream stream in engine.PlaceWater.ReadStreams(Place).Span)
        {
            if (!stream.Strikes || stream.Flow < Look.LeastFlow) continue;
            float puffs = Math.Min(1 + stream.Flow * PuffsAFlow, MostPuffsAStream), fast = stream.Speed / Plain;
            all += puffs;
            strikes.Add(new()
            {
                Position = stream.To + new Vector3(0, Over, 0), Weight = puffs, Scale = Math.Clamp(fast * fast, LeastScale, MostScale),
                HalfWidth = Math.Clamp(MathF.Sqrt(stream.Flow / Math.Max(stream.Speed, 1)) / 2, 0.03f, 0.5f),
            });
        }
        if (strikes.Count == 0 && !fell) return;
        engine.Presentation.SetParticlePlaces(new(firstId, strikes.ToArray()));
        mist.Give(Look, Look.MistAmount * all * PuffsASecond, () => Vary(SprayPart.Mist, Mist()));
        drops.Give(Look, Look.DropAmount * all * PuffsASecond * DropsAPuff, () => Vary(SprayPart.Drops, Drops()));
    }

    /// <summary>Takes its emitters away. The place and its water are the product's.</summary>
    public void Dispose()
    {
        mist.Dispose();
        drops.Dispose();
        engine.Presentation.SetParticlePlaces(new(firstId, default));
    }

    private PresentationParticleDescriptor Vary(SprayPart part, PresentationParticleDescriptor what) => Look.Vary?.Invoke(part, what) ?? what;

    private PresentationParticleDescriptor Mist()
    {
        const float up = 1.1f, grown = 0.34f;
        return Rising("engine.water.mist", PresentationParticleVisual.Puff, MostMist) with
        {
            LifetimeMinSeconds = 0.35f,
            LifetimeMaxSeconds = 0.75f,
            VelocityMin = new(-up, up / 2, -up),
            VelocityMax = new(up, up * 1.5f, up),
            Acceleration = new(0, -4, 0),
            SoftnessMetres = grown / 2,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.05f), new(1, grown) },
            ColorCurve = new PresentationParticleColorKey[] { new(0, Look.Mist), new(1, Look.Mist with { A = 0 }) },
            Motion = new() { Wind = 0.5f, Drag = 1, Turned = true, SpinMinDegreesPerSecond = -60, SpinMaxDegreesPerSecond = 60, SizeSpread = 0.3f },
        };
    }

    private PresentationParticleDescriptor Drops()
    {
        PresentationParticleDescriptor splash = ParticleEffects.Splash(default, 0, 0.3f, 0);
        return Rising("engine.water.drops", splash.Visual, MostDrops) with
        {
            LifetimeMinSeconds = 0.25f,
            LifetimeMaxSeconds = 0.8f,
            Acceleration = splash.Acceleration,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.02f), new(1, 0.012f) },
            ColorCurve = new PresentationParticleColorKey[] { new(0, Look.Drops), new(1, Look.Drops with { A = 0 }) },
            HasCollision = splash.HasCollision,
            MeetsWorld = splash.MeetsWorld,
            Collision = splash.Collision,
            Motion = new()
            {
                ConeDirection = Vector3.UnitY, ConeDegrees = 55, ConeSpeedMin = 0.6f, ConeSpeedMax = 3,
                Drag = 0.7f, Facing = PresentationParticleFacing.Velocity, StretchSeconds = 0.02f, SizeSpread = 0.7f, ShadeSpread = 0.3f,
            },
        };
    }

    private PresentationParticleDescriptor Rising(string name, PresentationParticleVisual visual, uint most) => new()
    {
        SignalId = name,
        Visible = true,
        Anchor = new() { Kind = PresentationAnchorKind.World },
        Places = firstId,
        ScaledByPlaces = true,
        Visual = visual,
        SizeMode = PresentationParticleSizeMode.World,
        Lit = true,
        MaxParticles = most,
        Seed = (ulong)seed,
    };
}
