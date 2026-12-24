using System;
using System.Numerics;
using Rusty.Engine;

namespace SdkPackageConsumer;

internal static class ParticleEmissionChecks
{
    internal static void Run(IEngineContext engine)
    {
        PresentationParticleDescriptor minimal = new()
        {
            SignalId = "fixture.particle.minimal",
            Visible = true,
            Anchor = new() { Kind = PresentationAnchorKind.World, Position = new Vector3(2, 3, 4) },
            BurstCount = 8,
        };
        ExpectRefusal(engine, minimal); // A billboard with no sprite.
        // No maximum, lifetime or curves: drawn as given, with a warning.
        engine.Presentation.EmitParticles(minimal with { SignalId = "fixture.particle.minimal-cube", Visual = PresentationParticleVisual.Cube });
        PresentationParticleDescriptor valid = minimal with
        {
            Visual = PresentationParticleVisual.Cube,
            MaxParticles = 8,
            LifetimeMinSeconds = 0.5f,
            LifetimeMaxSeconds = 1,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.2f), new(1, 0.1f) },
            ColorCurve = new PresentationParticleColorKey[] { new(0, new Color(1, 1, 1, 1)), new(1, new Color(1, 1, 1, 0)) },
        };
        Require(engine.Presentation.EmitParticles(valid).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "valid cube burst was not admitted after refusal");
        // A NaN colour reaches the shaded colour: refused.
        ExpectRefusal(engine, valid with
        {
            SignalId = "fixture.particle.nan-color",
            ColorCurve = new PresentationParticleColorKey[] { new(0, new Color(float.NaN, 1, 1, 1)), new(1, new Color(1, 1, 1, 0)) },
        });
        Require(engine.Presentation.EmitParticles(valid with { SignalId = "fixture.particle.default-anchor", Anchor = default }).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "a default anchor was not admitted as the world origin");
        Require(engine.Presentation.EmitParticles(valid with { SignalId = "fixture.particle.unset-collision", HasCollision = true }).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "unset collision values were not drawn as given");
        Require(engine.Presentation.EmitParticles(valid with { SignalId = "fixture.particle.wide-seed", Seed = ulong.MaxValue }).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "a seed using all 64 bits was not admitted");
        Require(engine.Presentation.EmitParticles(valid).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "a repeated signal label was not admitted as a distinct burst");
        Require(engine.Presentation.EmitParticles(valid with { SignalId = "fixture.particle.no-color", ColorCurve = default }).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "a missing colour curve was not drawn as given");
        RenderResourceInfo texture = engine.Graphics.OpenResource(new RenderResourceRequest("spatial-particle.png"));
        PresentationParticleDescriptor billboard = valid with
        {
            SignalId = "fixture.particle.billboard",
            Visual = PresentationParticleVisual.Billboard,
            Sprite = texture.Handle,
        };
        // A frame count of 0 draws the one frame.
        Require(engine.Presentation.EmitParticles(billboard).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "a billboard burst without a frame count was not admitted");
        Require(engine.Presentation.EmitParticles(billboard with { SpriteFrameCount = 1 }).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "valid billboard burst was not admitted");
        Require(engine.Presentation.EmitParticles(billboard with
        {
            SignalId = "fixture.particle.world-billboard",
            SpriteFrameCount = 1,
            SizeMode = PresentationParticleSizeMode.World,
        }).Outcome == PresentationParticleEmissionOutcome.Admitted, "world-size billboard burst was not admitted");
        Require(engine.Presentation.EmitParticles(valid with { SignalId = "fixture.particle.after-errors" }).Outcome == PresentationParticleEmissionOutcome.Admitted,
            "emission did not recover after caught descriptor failures");
        Require(engine.Presentation.EmitParticles(valid with
        {
            SignalId = "fixture.particle.debris",
            HasCollision = true,
            Collision = new(0.1f, 0.2f, 0.5f, 4, 0.01f, PresentationParticleCollisionLimitBehavior.Sleep),
            CollisionVolumes = new PresentationParticleCollisionVolume[]
            {
                new(PresentationParticleCollisionVolumeKind.Aabb, default, 0, new Vector3(-3), new Vector3(3)),
            },
        }).Outcome == PresentationParticleEmissionOutcome.Admitted, "colliding cube debris was not admitted");
        foreach (PresentationParticleDescriptor effect in (PresentationParticleDescriptor[])
        [
            ParticleEffects.Footfall(default, 1), ParticleEffects.Impact(default, Vector3.UnitY, 2), ParticleEffects.Chips(default, Vector3.UnitY, 3),
            ParticleEffects.Sparks(default, Vector3.UnitY, 4), ParticleEffects.Splash(default, 5),
            ParticleEffects.MuzzleFlash(default, Vector3.UnitX, 6), ParticleEffects.MuzzleSparks(default, Vector3.UnitX, 7),
        ])
            Require(engine.Presentation.EmitParticles(effect).Outcome == PresentationParticleEmissionOutcome.Admitted, $"{effect.SignalId} was not admitted");
        ulong logicalId = 7_000;
        foreach (PresentationParticleDescriptor effect in (PresentationParticleDescriptor[])
        [
            ParticleEffects.Trail(default, 8), ParticleEffects.Leaves(default, Vector3.One, 9), ParticleEffects.Embers(default, 10), ParticleEffects.Motes(default, Vector3.One, 11),
        ])
            engine.Presentation.CreateEmitter(effect with { LogicalId = ++logicalId }).Dispose();
        Console.WriteLine("PARTICLE_EMISSION_CHECKS_PASSED");
    }

    private static void ExpectRefusal(IEngineContext engine, PresentationParticleDescriptor descriptor)
    {
        try { engine.Presentation.EmitParticles(descriptor); }
        catch (EngineCallException error)
        {
            Require(error.Service == "Presentation" && error.Operation == "EmitParticles"
                && error.Diagnostics.Length > 0 && !string.IsNullOrWhiteSpace(error.Diagnostics.Span[0].Message),
                "particle refusal lost its named operation diagnostic");
            return;
        }
        throw new InvalidOperationException("invalid particle descriptor was accepted");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
