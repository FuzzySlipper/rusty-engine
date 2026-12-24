using System.Numerics;
using Rusty.Engine;

namespace CsharpBlast;

/// <summary>What is seen of a charge as it goes off, the splinters of what breaks, and the flames of the straw.</summary>
internal sealed class Effects : IDisposable
{
    private const ulong FlashId = 20, StrawId = 21;
    private const uint Stirrer = 1;
    private const float FlashSeconds = 0.35f, StirSeconds = 0.1f, FlashIntensity = 160, FlashRange = 16;
    private const float FireRange = 6, FireIntensity = 6, FlameEvery = 0.06f;
    private const int Lump = 4, MostLumps = 60;
    private const ushort FlameFrames = 8;
    private static readonly Vector3 FlashColour = new(1, 0.66f, 0.34f), FireColour = new(1, 0.45f, 0.15f);
    private static readonly Color GlassColour = new(0.6f, 0.75f, 0.78f, 1), WoodColour = new(0.3f, 0.17f, 0.08f, 1), BrickColour = new(0.36f, 0.14f, 0.09f, 1), DustColour = new(0.42f, 0.37f, 0.31f, 0.5f);

    private readonly IEngineContext engine;
    private readonly RenderResource flame;
    private readonly Light flash, fire;
    private readonly Random chance = new(5);
    private Vector3 flashAt;
    private float since = float.PositiveInfinity, strength;
    private ulong seed;
    private float sinceFlames;

    public Effects(IEngineContext engine)
    {
        this.engine = engine;
        flame = engine.Graphics.OpenResource(new("flame.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        flash = engine.Graphics.CreateLight(FlashLight());
        fire = engine.Graphics.CreateLight(FireLight(Vector3.Zero, 0));
    }

    /// <summary>The flash, the ball of fire, sparks, and what it stirs.</summary>
    public void Flash(Vector3 at, float kilograms)
    {
        float size = MathF.Cbrt(kilograms);
        (flashAt, since, strength) = (at, 0, MathF.Min(size, 2));
        PresentationParticleDescriptor burst = ParticleEffects.MuzzleFlash(at, Vector3.UnitY, ++seed, 1.6f * size);
        engine.Presentation.EmitParticles(burst with
        {
            BurstCount = 16, MaxParticles = 16, LifetimeMinSeconds = 0.06f, LifetimeMaxSeconds = 0.2f,
            Motion = burst.Motion with { ConeDegrees = 180, ConeSpeedMin = 2 * size, ConeSpeedMax = 22 * size },
        });
        PresentationParticleDescriptor sparks = ParticleEffects.Sparks(at, Vector3.UnitY, ++seed, 260, 26 * size);
        engine.Presentation.EmitParticles(sparks with { Motion = sparks.Motion with { ConeDegrees = 180 } });
        engine.Presentation.EmitParticles(ParticleEffects.Impact(at, Vector3.UnitY, ++seed, 1.4f * size, DustColour));
        engine.CameraView.SetFogStirrer(new(Stirrer, at, Vector3.Zero, 1.5f * size, 0, 0, 14 * size));
    }

    /// <summary>Splinters and dust of what broke, a burst for each lump of it.</summary>
    public void Shatter(ReadOnlySpan<BlastBreak> breaks)
    {
        Dictionary<(uint, long, long, long), (Vector3 At, Vector3 Velocity, int Count)> lumps = [];
        foreach (BlastBreak broken in breaks)
        {
            if (broken.Kind != BlastBreakKind.Voxel) continue;
            (uint, long, long, long) lump = (broken.MaterialSlot, broken.Address.X / Lump, broken.Address.Y / Lump, broken.Address.Z / Lump);
            (Vector3 at, Vector3 velocity, int count) = lumps.GetValueOrDefault(lump);
            lumps[lump] = (at + broken.Position, velocity + broken.Velocity, count + 1);
        }
        foreach (((uint slot, _, _, _), (Vector3 sum, Vector3 speeds, int count)) in lumps.OrderByDescending(lump => lump.Value.Count).Take(MostLumps))
        {
            (Vector3 at, Vector3 velocity) = (sum / count, speeds / count);
            bool glass = (Stuff)slot == Stuff.Glass;
            Color colour = glass ? GlassColour : (Stuff)slot == Stuff.Brick ? BrickColour : WoodColour;
            Vector3 way = velocity.LengthSquared() > 0 ? Vector3.Normalize(velocity) : Vector3.UnitY;
            float speed = velocity.Length();
            PresentationParticleDescriptor chips = ParticleEffects.Chips(at, way, ++seed, glass ? 0.03f : 0.035f, (uint)Math.Min(count * (glass ? 9 : 4), 90), colour);
            engine.Presentation.EmitParticles(chips with
            {
                Motion = chips.Motion with { SpawnHalfExtents = new(Lump * Plan.Voxel / 2), ConeDegrees = glass ? 28 : 40, ConeSpeedMin = speed * 0.25f, ConeSpeedMax = speed * 1.1f },
            });
            if (!glass) engine.Presentation.EmitParticles(ParticleEffects.Impact(at, way, ++seed, 0.8f, DustColour));
        }
    }

    public void Step(ReadOnlySpan<FireSpot> burning, float seconds)
    {
        if (since < StirSeconds && since + seconds >= StirSeconds) engine.CameraView.RemoveFogStirrer(new(Stirrer));
        since += seconds;
        engine.Graphics.UpdateLight(new(flash, FlashLight()));
        Burn(burning, seconds);
    }

    public void Dispose()
    {
        engine.CameraView.RemoveFogStirrer(new(Stirrer));
        fire.Dispose();
        flash.Dispose();
        flame.Dispose();
    }

    private void Burn(ReadOnlySpan<FireSpot> burning, float seconds)
    {
        (Vector3 middle, float watts) = (Vector3.Zero, 0);
        foreach (FireSpot spot in burning) (middle, watts) = (middle + spot.Position * spot.Watts, watts + spot.Watts);
        const float scale = 300_000;
        engine.Graphics.UpdateLight(new(fire, watts > 0 ? FireLight(middle / watts + new Vector3(0, 0.4f, 0), MathF.Min(MathF.Sqrt(watts / scale), 1.5f) * (0.85f + 0.15f * chance.NextSingle())) : FireLight(Vector3.Zero, 0)));
        if (watts <= 0 || (sinceFlames += seconds) < FlameEvery) return;
        sinceFlames = 0;
        FireSpot from = burning[chance.Next(burning.Length)];
        float height = Math.Clamp(0.235f * MathF.Pow(watts / 1_000, 0.4f), 0.3f, 1.6f), life = 0.35f + 0.22f * height, speed = height / life;
        engine.Presentation.EmitParticles(new PresentationParticleDescriptor
        {
            SignalId = "blast.flames",
            Visible = true,
            Anchor = new() { Kind = PresentationAnchorKind.World, Position = from.Position + new Vector3(0, 0.05f, 0) },
            Visual = PresentationParticleVisual.Billboard,
            Sprite = flame,
            SpriteFrameCount = FlameFrames,
            FlipbookFramesPerSecond = 14,
            SizeMode = PresentationParticleSizeMode.World,
            Blend = PresentationParticleBlendMode.Alpha,
            BurstCount = 3,
            MaxParticles = 3,
            LifetimeMinSeconds = life * 0.7f,
            LifetimeMaxSeconds = life * 1.3f,
            VelocityMin = new(-0.12f, speed * 0.7f, -0.12f),
            VelocityMax = new(0.12f, speed * 1.2f, 0.12f),
            SoftnessMetres = 0.1f,
            Seed = seed++,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.2f), new(0.35f, 0.42f), new(1, 0.18f) },
            ColorCurve = new PresentationParticleColorKey[] { new(0, new(2, 0.8f, 0.2f, 0)), new(0.1f, new(2.5f, 0.85f, 0.14f, 0.75f)), new(0.5f, new(1.9f, 0.42f, 0.04f, 0.6f)), new(1, new(0.6f, 0.05f, 0.005f, 0)) },
            Motion = new() { SpawnHalfExtents = new(0.08f, 0.02f, 0.08f), Drag = 1, Wind = 0.75f, Turbulence = 0.5f, TurbulenceMetres = 0.6f, SizeSpread = 0.4f, ShadeSpread = 0.3f },
        });
    }

    private LightRequest FlashLight()
    {
        float left = MathF.Max(1 - since / FlashSeconds, 0);
        return new(FlashId, false, 0, new(LightKind.Point, FlashColour, FlashIntensity * strength * left * left * left, left > 0, flashAt + new Vector3(0, 0.3f, 0),
            -Vector3.UnitY, true, FlashRange, 2, 0, 0, LightShadowIntent.Requested));
    }

    private static LightRequest FireLight(Vector3 at, float share) => new(StrawId, false, 0,
        new(LightKind.Point, FireColour, FireIntensity * share, share > 0, at, -Vector3.UnitY, true, FireRange, 2, 0, 0, LightShadowIntent.Requested));
}
