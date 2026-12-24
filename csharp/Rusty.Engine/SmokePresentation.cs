using System;
using System.Collections.Generic;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>How smoke is to look that has left a place: change what the game wants otherwise with <c>with</c>.</summary>
public sealed record DriftLook
{
    /// <summary>What it reflects, linear, and the share of light a puff hides at its thickest.</summary>
    public Color Colour { get; init; } = new(0.85f, 0.85f, 0.87f, 0.15f);
    /// <summary>How many puffs there are.</summary>
    public float Amount { get; init; } = 1;
    /// <summary>How long a puff is seen, at most, and how far up it goes in a second.</summary>
    public float Seconds { get; init; } = 9;
    public float Rises { get; init; } = 0.5f;

    /// <summary>Has the last word on the puffs: a sprite of the game's own, another size, a signal.</summary>
    public Func<PresentationParticleDescriptor, PresentationParticleDescriptor>? Vary { get; init; }

    /// <summary>
    /// Its emitter and list of particles' places take this id, which the game's own are to stay below. Two places' smoke
    /// drawn at once wants an id for each.
    /// </summary>
    public ulong Id { get; init; } = 4UL << 40;
}

/// <summary>
/// Draws smoke that has left a place (<c>engine.Smoke.ReadLeaving</c>): puffs that go on with the wind from where it goes out
/// of a chimney or past the edge, where the place's own picture of its smoke ends. However many spots it leaves at, they are
/// one emitter. Call <see cref="Update"/> once an update.
/// </summary>
public sealed class SmokePresentation : IDisposable
{
    private const float Every = 0.1f;
    /// <summary>The picture of the place's own smoke thins out over the last metre, where the puffs come in.</summary>
    private const float Upwind = 0.1f;
    private const float PuffsAGram = 22, PuffsASpot = 4, MostPuffsASecond = 240, PlainGrams = 0.5f, LeastScale = 0.8f, LeastWideScale = 1.6f, MostScale = 2.2f, Beside = 3;
    private const uint Most = 2_400;

    private readonly IEngineContext engine;
    private readonly List<PresentationParticlePlace> spots = [];
    private readonly Dictionary<(int, int, int), float> beside = [];
    private readonly FollowingEmitter puffs;
    private readonly ulong id;
    private readonly int seed;
    private float waits = Every;

    /// <summary>Draws it until it is disposed.</summary>
    public SmokePresentation(IEngineContext engine, VoxelPlace place, DriftLook? look = null, int seed = 1)
    {
        this.engine = engine;
        this.seed = seed;
        Place = place;
        Look = look ?? new();
        id = Look.Id;
        puffs = new(engine, id);
    }

    /// <summary>The place it is drawn for: another one when the game builds its own anew.</summary>
    public VoxelPlace Place { get; set; }

    /// <summary>Changed at any time, it holds for what comes after.</summary>
    public DriftLook Look { get; set; }

    /// <summary>
    /// Goes on by <paramref name="seconds"/> of game time. The puffs go with the scene's wind (<c>CameraView.SetWind</c>), and
    /// with <paramref name="wind"/> beside it, in metres a second: what the place is told of the wind where the scene has none.
    /// </summary>
    public void Update(float seconds, Vector3 wind = default)
    {
        if ((waits += seconds) < Every) return;
        waits = 0;
        bool left = spots.Count > 0;
        spots.Clear();
        float all = 0;
        int across = 0;
        ReadOnlySpan<SmokeLeaving> leaving = engine.Smoke.ReadLeaving(Place).Span;
        beside.Clear();
        foreach (SmokeLeaving spot in leaving) beside[About(spot.At)] = beside.GetValueOrDefault(About(spot.At)) + spot.Smoke;
        foreach (SmokeLeaving spot in leaving)
        {
            all += spot.Smoke;
            // Out of a chimney it comes narrow. A cloud that goes past the edge does so at many spots, and goes on as wide as it is.
            float near = beside[About(spot.At)];
            bool wide = near > spot.Smoke * 1.5f;
            if (wide) across++;
            spots.Add(new()
            {
                Position = spot.At - wind * Upwind, HalfWidth = wide ? 0.6f : 0.15f, Weight = spot.Smoke, Wind = new(wind.X, wind.Z),
                Scale = Math.Clamp(MathF.Sqrt(MathF.Sqrt(near / PlainGrams)), wide ? LeastWideScale : LeastScale, MostScale),
            });
        }
        if (spots.Count == 0 && !left) return;
        engine.Presentation.SetParticlePlaces(new(id, spots.ToArray()));
        // Much smoke is deep as well as wide, so it takes fewer puffs a gram; a wide cloud takes some all over.
        puffs.Give(Look, Look.Amount * Math.Min(MostPuffsASecond, PuffsAGram * MathF.Sqrt(all) + PuffsASpot * across), () => Look.Vary?.Invoke(Puffs()) ?? Puffs());
    }

    /// <summary>Takes its emitter away. The place and its smoke are the product's.</summary>
    public void Dispose()
    {
        puffs.Dispose();
        engine.Presentation.SetParticlePlaces(new(id, default));
    }

    private static (int, int, int) About(Vector3 at) => ((int)MathF.Floor(at.X / Beside), (int)MathF.Floor(at.Y / Beside), (int)MathF.Floor(at.Z / Beside));

    private PresentationParticleDescriptor Puffs() => new()
    {
        SignalId = "engine.smoke.drift",
        Visible = true,
        Anchor = new() { Kind = PresentationAnchorKind.World },
        Places = id,
        ScaledByPlaces = true,
        Visual = PresentationParticleVisual.Puff,
        SizeMode = PresentationParticleSizeMode.World,
        Lit = true,
        MaxParticles = Most,
        LifetimeMinSeconds = Look.Seconds * 0.55f,
        LifetimeMaxSeconds = Look.Seconds,
        VelocityMin = new(-0.15f, 0, -0.15f),
        VelocityMax = new(0.15f, Look.Rises, 0.15f),
        Acceleration = new(0, Look.Rises, 0),
        SoftnessMetres = 0.8f,
        Seed = (ulong)seed,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.7f), new(0.3f, 2), new(1, 4.5f) },
        ColorCurve = new PresentationParticleColorKey[]
        {
            new(0, Look.Colour with { A = 0 }), new(0.07f, Look.Colour), new(0.4f, Look.Colour with { A = Look.Colour.A / 2 }), new(1, Look.Colour with { A = 0 }),
        },
        Motion = new()
        {
            SpawnHalfExtents = new(0.1f), Drag = 4, Wind = 1, Turbulence = 0.5f, TurbulenceMetres = 2, Turned = true,
            SpinMinDegreesPerSecond = -12, SpinMaxDegreesPerSecond = 12, SizeSpread = 0.3f, ShadeSpread = 0.15f,
        },
    };
}
