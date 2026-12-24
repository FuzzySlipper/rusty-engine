using System;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>
/// Common particle effects as descriptors, to emit as they are or to vary with <c>with</c>. Those that happen once
/// (<see cref="Impact"/>, <see cref="Chips"/>, <see cref="Sparks"/>, <see cref="Splash"/>, <see cref="MuzzleFlash"/>,
/// <see cref="MuzzleSparks"/>, <see cref="Footfall"/>) go to <c>Presentation.EmitParticles</c>; those that go on
/// (<see cref="Trail"/>, <see cref="Leaves"/>, <see cref="Embers"/>, <see cref="Motes"/>) want a <c>LogicalId</c> and go to
/// <c>CreateEmitter</c>. A seed draws one effect's particles: two with the same seed look the same, so give each its own.
/// Lengths are metres, colours linear, and what the scene lights takes its colour as what it reflects.
/// </summary>
public static class ParticleEffects
{
    /// <summary>Dry earth, as dust.</summary>
    public static readonly Color Earth = new(0.42f, 0.33f, 0.23f, 1);
    /// <summary>Autumn, as leaves.</summary>
    public static readonly Color Autumn = new(0.62f, 0.27f, 0.06f, 1);

    private const float Gravity = 9.81f;
    /// <summary>
    /// The light a billboard is given comes from all round, a quarter of what a surface gets that faces a lamp. Dust hands it
    /// on from grain to grain, a leaf shows its face or lets light through, and drops and motes glint.
    /// </summary>
    private const float DustGives = 3.2f, LeafGives = 2.5f, DropGives = 3.5f, MoteGives = 5;
    private static readonly PresentationParticleCollision Settles = new(0.01f, 0.05f, 0.75f, 12, 0.25f, PresentationParticleCollisionLimitBehavior.Sleep);
    private static readonly PresentationParticleCollision Skitters = new(0.005f, 0.42f, 0.25f, 12, 0.15f, PresentationParticleCollisionLimitBehavior.Sleep);
    private static readonly PresentationParticleCollision Bursts = new(0.005f, 0, 1, 1, 0, PresentationParticleCollisionLimitBehavior.Kill);

    /// <summary>The dust a foot, a hoof or a fallen thing <paramref name="size"/> metres across puts up.</summary>
    public static PresentationParticleDescriptor Footfall(Vector3 position, ulong seed, float size = 0.3f, Color? colour = null) =>
        Dust(position, seed, size, colour) with
        {
            SignalId = "engine.particles.footfall",
            BurstCount = 10,
            MaxParticles = 10,
            Acceleration = new(0, -0.1f, 0),
            Motion = Drifting(size * 0.4f, 4) with
            {
                ConeDirection = Vector3.UnitY, ConeDegrees = 80, ConeSpeedMin = size, ConeSpeedMax = size * 4,
            },
        };

    /// <summary>
    /// The dust behind a wheel, a slide or a gallop: put its anchor on what raises it (<c>EntityAttached</c>), and its
    /// <c>RatePerSecond</c> to 0 while that stands.
    /// </summary>
    public static PresentationParticleDescriptor Trail(PresentationAnchor anchor, ulong seed, float size = 0.6f, float ratePerSecond = 40, Color? colour = null) =>
        Dust(default, seed, size, colour) with
        {
            SignalId = "engine.particles.trail",
            Anchor = anchor,
            RatePerSecond = ratePerSecond,
            BurstCount = 0,
            MaxParticles = Room(ratePerSecond, 3.5f),
            LifetimeMinSeconds = 1.6f,
            LifetimeMaxSeconds = 3.5f,
            Motion = Drifting(size * 0.3f, 3) with
            {
                ConeDirection = Vector3.UnitY, ConeDegrees = 60, ConeSpeedMin = size * 0.6f, ConeSpeedMax = size * 2.5f, AnchorVelocity = 0.35f,
            },
        };

    /// <summary>The dust a shot or a blow knocks out of what it hits. <paramref name="normal"/> is that surface's.</summary>
    public static PresentationParticleDescriptor Impact(Vector3 position, Vector3 normal, ulong seed, float size = 0.35f, Color? colour = null) =>
        Dust(position, seed, size, colour) with
        {
            SignalId = "engine.particles.impact",
            BurstCount = 32,
            MaxParticles = 32,
            SizeCurve = Sizes((0, size * 0.2f), (0.25f, size * 0.7f), (1, size * 1.8f)),
            LifetimeMinSeconds = 0.6f,
            LifetimeMaxSeconds = 2.2f,
            Motion = Drifting(size * 0.1f, 5) with
            {
                ConeDirection = normal, ConeDegrees = 32, ConeSpeedMin = size * 2, ConeSpeedMax = size * 16,
            },
        };

    /// <summary>The bits that fly with <see cref="Impact"/>: they bounce, and lie where they stop until they fade.</summary>
    public static PresentationParticleDescriptor Chips(Vector3 position, Vector3 normal, ulong seed, float size = 0.02f, uint count = 24, Color? colour = null) => new()
    {
        SignalId = "engine.particles.chips",
        Seed = seed,
        Visible = true,
        Anchor = At(position),
        Visual = PresentationParticleVisual.Cube,
        Lit = true,
        BurstCount = count,
        MaxParticles = count,
        LifetimeMinSeconds = 4,
        LifetimeMaxSeconds = 8,
        Acceleration = new(0, -Gravity, 0),
        SizeCurve = Sizes((0, size), (0.9f, size), (1, 0)),
        ColorCurve = Colours((0, Faded(colour ?? Earth, 1))),
        HasCollision = true,
        MeetsWorld = true,
        Collision = Settles with { Restitution = 0.3f, Friction = 0.35f, Radius = size * 0.5f },
        Motion = new()
        {
            ConeDirection = normal, ConeDegrees = 50, ConeSpeedMin = 0.8f, ConeSpeedMax = 4.5f,
            Drag = 0.2f, SpinMinDegreesPerSecond = -900, SpinMaxDegreesPerSecond = 900,
            Facing = PresentationParticleFacing.World, Turned = true, SizeSpread = 0.7f, ShadeSpread = 0.4f,
        },
    };

    /// <summary>
    /// Leaves coming down out of a box, on the wind, to lie where they land until something stirs them. A light fall is
    /// one or two a second for each tree.
    /// </summary>
    public static PresentationParticleDescriptor Leaves(Vector3 centre, Vector3 halfExtents, ulong seed, float ratePerSecond = 12, Color? colour = null) => new()
    {
        SignalId = "engine.particles.leaves",
        Seed = seed,
        Visible = true,
        Anchor = At(centre),
        Visual = PresentationParticleVisual.Leaf,
        SizeMode = PresentationParticleSizeMode.World,
        Lit = true,
        RatePerSecond = ratePerSecond,
        MaxParticles = Room(ratePerSecond, 60),
        LifetimeMinSeconds = 40,
        LifetimeMaxSeconds = 60,
        // Over its drag: a leaf comes down at about a metre a second.
        Acceleration = new(0, -3.2f, 0),
        SizeCurve = Sizes((0, 0), (0.01f, 0.09f), (0.95f, 0.09f), (1, 0)),
        ColorCurve = Colours((0, Lit(colour ?? Autumn, LeafGives, 1))),
        HasCollision = true,
        MeetsWorld = true,
        Collision = Settles,
        Motion = new()
        {
            SpawnHalfExtents = halfExtents, Drag = 3, Wind = 0.8f, Turbulence = 1.1f, TurbulenceMetres = 1.6f,
            Facing = PresentationParticleFacing.World, Turned = true, SpinMinDegreesPerSecond = -260, SpinMaxDegreesPerSecond = 260,
            SizeSpread = 0.45f, ShadeSpread = 0.65f,
        },
    };

    /// <summary>Embers going up from a fire <paramref name="size"/> metres across. They shine by bloom.</summary>
    public static PresentationParticleDescriptor Embers(Vector3 position, ulong seed, float size = 0.5f, float ratePerSecond = 30) => new()
    {
        SignalId = "engine.particles.embers",
        Seed = seed,
        Visible = true,
        Anchor = At(position),
        Visual = PresentationParticleVisual.Glow,
        SizeMode = PresentationParticleSizeMode.World,
        Blend = PresentationParticleBlendMode.Additive,
        RatePerSecond = ratePerSecond,
        MaxParticles = Room(ratePerSecond, 5),
        LifetimeMinSeconds = 1.5f,
        LifetimeMaxSeconds = 5,
        Acceleration = new(0, 3.2f, 0),
        SizeCurve = Sizes((0, 0.03f), (0.7f, 0.022f), (1, 0.006f)),
        ColorCurve = Colours((0, new(14, 5, 1.1f, 1)), (0.5f, new(8, 1.7f, 0.2f, 1)), (1, new(1.5f, 0.12f, 0.01f, 0.6f))),
        Motion = new()
        {
            SpawnHalfExtents = new(size * 0.5f, size * 0.1f, size * 0.5f), SpawnBall = true,
            Drag = 1.8f, Wind = 0.9f, Turbulence = 1.3f, TurbulenceMetres = 0.7f,
            Facing = PresentationParticleFacing.Velocity, StretchSeconds = 0.012f, SizeSpread = 0.6f, ShadeSpread = 0.7f,
        },
    };

    /// <summary>Sparks struck off metal or thrown by a shot, that bounce, skitter over the floor and die.</summary>
    public static PresentationParticleDescriptor Sparks(Vector3 position, Vector3 direction, ulong seed, uint count = 80, float speed = 7) => new()
    {
        SignalId = "engine.particles.sparks",
        Seed = seed,
        Visible = true,
        Anchor = At(position),
        Visual = PresentationParticleVisual.Glow,
        SizeMode = PresentationParticleSizeMode.World,
        Blend = PresentationParticleBlendMode.Additive,
        BurstCount = count,
        MaxParticles = count,
        LifetimeMinSeconds = 0.35f,
        LifetimeMaxSeconds = 1.8f,
        Acceleration = new(0, -Gravity, 0),
        SizeCurve = Sizes((0, 0.02f), (0.8f, 0.014f), (1, 0.004f)),
        ColorCurve = Colours((0, new(40, 26, 12, 1)), (0.35f, new(26, 10, 2, 1)), (1, new(2, 0.25f, 0.02f, 0.4f))),
        HasCollision = true,
        MeetsWorld = true,
        Collision = Skitters,
        Motion = new()
        {
            ConeDirection = direction, ConeDegrees = 38, ConeSpeedMin = speed * 0.15f, ConeSpeedMax = speed,
            Drag = 0.6f, Facing = PresentationParticleFacing.Velocity, StretchSeconds = 0.022f, SizeSpread = 0.6f, ShadeSpread = 0.6f,
        },
    };

    /// <summary>The drops thrown up where something meets water, gone where they come down.</summary>
    public static PresentationParticleDescriptor Splash(Vector3 position, ulong seed, float size = 0.5f, uint count = 260) => new()
    {
        SignalId = "engine.particles.splash",
        Seed = seed,
        Visible = true,
        Anchor = At(position),
        Visual = PresentationParticleVisual.Glow,
        SizeMode = PresentationParticleSizeMode.World,
        Lit = true,
        BurstCount = count,
        MaxParticles = count,
        LifetimeMinSeconds = 0.5f,
        LifetimeMaxSeconds = 1.6f,
        Acceleration = new(0, -Gravity, 0),
        SizeCurve = Sizes((0, size * 0.05f), (0.2f, size * 0.11f), (1, size * 0.05f)),
        ColorCurve = Colours((0, Lit(Water, DropGives, 0.75f)), (0.6f, Lit(Water, DropGives, 0.5f)), (1, Lit(Water, DropGives, 0))),
        HasCollision = true,
        MeetsWorld = true,
        Collision = Bursts,
        Motion = new()
        {
            SpawnHalfExtents = new(size * 0.3f, 0, size * 0.3f), SpawnBall = true,
            ConeDirection = Vector3.UnitY, ConeDegrees = 24, ConeSpeedMin = 0.8f * MathF.Sqrt(size), ConeSpeedMax = 6.5f * MathF.Sqrt(size),
            Drag = 0.7f, Facing = PresentationParticleFacing.Velocity, StretchSeconds = 0.02f, SizeSpread = 0.8f, ShadeSpread = 0.3f,
        },
    };

    /// <summary>What hangs in the air of a room, drifting, seen where light falls on it.</summary>
    public static PresentationParticleDescriptor Motes(Vector3 centre, Vector3 halfExtents, ulong seed, float ratePerSecond = 60, Color? colour = null) => new()
    {
        SignalId = "engine.particles.motes",
        Seed = seed,
        Visible = true,
        Anchor = At(centre),
        Visual = PresentationParticleVisual.Glow,
        SizeMode = PresentationParticleSizeMode.World,
        Lit = true,
        RatePerSecond = ratePerSecond,
        MaxParticles = Room(ratePerSecond, 14),
        LifetimeMinSeconds = 6,
        LifetimeMaxSeconds = 14,
        Acceleration = new(0, -0.02f, 0),
        SizeCurve = Sizes((0, 0.008f)),
        ColorCurve = Colours((0, Lit(colour ?? Lint, MoteGives, 0)), (0.2f, Lit(colour ?? Lint, MoteGives, 0.7f)), (1, Lit(colour ?? Lint, MoteGives, 0))),
        Motion = new() { SpawnHalfExtents = halfExtents, Drag = 2, Wind = 0.05f, Turbulence = 0.06f, TurbulenceMetres = 0.8f, SizeSpread = 0.6f },
    };

    /// <summary>
    /// The burning gas a muzzle throws, <paramref name="size"/> metres long: 0.5 for a pistol, 0.9 for a musket, 4 for a
    /// field gun. It lasts a frame or three; give it a light of its own and bloom.
    /// </summary>
    public static PresentationParticleDescriptor MuzzleFlash(Vector3 muzzle, Vector3 direction, ulong seed, float size = 0.9f) => new()
    {
        SignalId = "engine.particles.muzzle-flash",
        Seed = seed,
        Visible = true,
        Anchor = At(muzzle),
        Visual = PresentationParticleVisual.Flash,
        SizeMode = PresentationParticleSizeMode.World,
        Blend = PresentationParticleBlendMode.Additive,
        SoftnessMetres = size * 0.1f,
        BurstCount = 7,
        MaxParticles = 7,
        LifetimeMinSeconds = 0.05f,
        LifetimeMaxSeconds = 0.11f,
        SizeCurve = Sizes((0, size * 0.35f), (0.4f, size * 0.7f), (1, size * 0.8f)),
        ColorCurve = Colours((0, new(30, 20, 9, 1)), (0.5f, new(18, 7, 1.6f, 0.8f)), (1, new(4, 0.7f, 0.1f, 0))),
        Motion = new()
        {
            ConeDirection = direction, ConeDegrees = 7, ConeSpeedMin = 0, ConeSpeedMax = size * 26,
            Drag = 12, Turned = true, SizeSpread = 0.5f, ShadeSpread = 0.4f,
        },
    };

    /// <summary>The grains still burning that fly out with <see cref="MuzzleFlash"/>.</summary>
    public static PresentationParticleDescriptor MuzzleSparks(Vector3 muzzle, Vector3 direction, ulong seed, float size = 0.9f, uint count = 40) =>
        Sparks(muzzle, direction, seed, count, size * 28) with
        {
            SignalId = "engine.particles.muzzle-sparks",
            LifetimeMinSeconds = 0.15f,
            LifetimeMaxSeconds = 0.8f,
            Motion = new()
            {
                ConeDirection = direction, ConeDegrees = 13, ConeSpeedMin = size * 4, ConeSpeedMax = size * 28,
                Drag = 4.5f, Facing = PresentationParticleFacing.Velocity, StretchSeconds = 0.016f, SizeSpread = 0.6f, ShadeSpread = 0.6f,
            },
        };

    private static PresentationParticleDescriptor Dust(Vector3 position, ulong seed, float size, Color? colour)
    {
        Color dust = colour ?? Earth;
        return new()
        {
            SignalId = "engine.particles.dust",
            Seed = seed,
            Visible = true,
            Anchor = At(position),
            Visual = PresentationParticleVisual.Puff,
            SizeMode = PresentationParticleSizeMode.World,
            SoftnessMetres = size * 0.4f,
            Lit = true,
            LifetimeMinSeconds = 0.8f,
            LifetimeMaxSeconds = 2.4f,
            SizeCurve = Sizes((0, size * 0.35f), (0.25f, size), (1, size * 2.2f)),
            ColorCurve = Colours((0, Lit(dust, DustGives, 0.6f)), (0.3f, Lit(dust, DustGives, 0.35f)), (1, Lit(dust, DustGives, 0))),
        };
    }

    private static PresentationParticleMotion Drifting(float spread, float drag) => new()
    {
        SpawnHalfExtents = new(spread, spread * 0.2f, spread), SpawnBall = true, Drag = drag, Wind = 0.6f, Turbulence = 0.35f, TurbulenceMetres = 0.6f,
        Turned = true, SpinMinDegreesPerSecond = -35, SpinMaxDegreesPerSecond = 35, SizeSpread = 0.5f, ShadeSpread = 0.2f,
    };

    private static PresentationAnchor At(Vector3 position) => new() { Kind = PresentationAnchorKind.World, Position = position };

    /// <summary>As many as may live at once, with a little over.</summary>
    private static uint Room(float ratePerSecond, float seconds) => (uint)MathF.Ceiling(ratePerSecond * seconds * 1.05f) + 1;

    private static readonly Color Water = new(0.9f, 0.95f, 1, 1), Lint = new(0.9f, 0.85f, 0.75f, 1);

    private static Color Faded(Color colour, float alpha) => new(colour.R, colour.G, colour.B, colour.A * alpha);

    private static Color Lit(Color colour, float gives, float alpha) => new(colour.R * gives, colour.G * gives, colour.B * gives, colour.A * alpha);

    private static PresentationParticleScalarKey[] Sizes(params (float Age, float Size)[] keys) =>
        Array.ConvertAll(keys, key => new PresentationParticleScalarKey(key.Age, key.Size));

    private static PresentationParticleColorKey[] Colours(params (float Age, Color Colour)[] keys) =>
        Array.ConvertAll(keys, key => new PresentationParticleColorKey(key.Age, key.Colour));
}
