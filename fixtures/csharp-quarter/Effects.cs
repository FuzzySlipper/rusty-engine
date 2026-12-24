using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>What is seen of a charge as it goes off, splinters and dust of what breaks, spray where water strikes, and smoke that has left the quarter.</summary>
internal sealed class Effects : IDisposable
{
    private const ulong FlashId = 100;
    private const uint Stirrer = 1;
    private const float FlashSeconds = 0.4f, StirSeconds = 0.1f, FlashIntensity = 200, FlashRange = 24;
    private const int Lump = 8, MostLumps = 40;
    private static readonly Vector3 FlashColour = new(1, 0.66f, 0.34f);
    private static readonly Color GlassColour = new(0.6f, 0.75f, 0.78f, 1), WoodColour = new(0.3f, 0.17f, 0.08f, 1), WallColour = new(0.5f, 0.38f, 0.28f, 1), DustColour = new(0.42f, 0.37f, 0.31f, 0.5f);

    private readonly IEngineContext engine;
    private readonly RenderResource smoke;
    private readonly Light flash;
    private readonly Random chance = new(5);
    private Vector3 flashAt;
    private float since = float.PositiveInfinity, strength, sprayed, owed;
    private ulong seed;

    public Effects(IEngineContext engine, Look look)
    {
        this.engine = engine;
        smoke = look.Picture("smoke", TextureWrap.Clamp);
        flash = engine.Graphics.CreateLight(FlashLight());
    }

    /// <summary>The flash, the ball of fire, sparks, and what it stirs.</summary>
    public void Flash(Vector3 at, float kilograms)
    {
        float size = MathF.Cbrt(kilograms);
        (flashAt, since, strength) = (at, 0, MathF.Min(size, 2.5f));
        PresentationParticleDescriptor burst = ParticleEffects.MuzzleFlash(at, Vector3.UnitY, ++seed, 1.6f * size);
        engine.Presentation.EmitParticles(burst with
        {
            BurstCount = 20, MaxParticles = 20, LifetimeMinSeconds = 0.06f, LifetimeMaxSeconds = 0.25f,
            Motion = burst.Motion with { ConeDegrees = 180, ConeSpeedMin = 2 * size, ConeSpeedMax = 22 * size },
        });
        PresentationParticleDescriptor sparks = ParticleEffects.Sparks(at, Vector3.UnitY, ++seed, 300, 24 * size);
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
            Chip(sum / count, speeds / count, (Stuff)slot, count, Lump * Plan.Voxel / 2);
    }

    public void Chip(Vector3 at, Vector3 velocity, Stuff of, int count, float half)
    {
        bool glass = of == Stuff.Glass;
        Color colour = glass ? GlassColour : of is Stuff.Boards or Stuff.Timber or Stuff.Shingle or Stuff.Char ? WoodColour : WallColour;
        Vector3 way = velocity.LengthSquared() > 0 ? Vector3.Normalize(velocity) : Vector3.UnitY;
        float speed = velocity.Length();
        PresentationParticleDescriptor chips = ParticleEffects.Chips(at, way, ++seed, glass ? 0.03f : 0.04f, (uint)Math.Clamp(count * (glass ? 9 : 2), 8, 90), colour);
        engine.Presentation.EmitParticles(chips with
        {
            Motion = chips.Motion with { SpawnHalfExtents = new(half), ConeDegrees = glass ? 28 : 45, ConeSpeedMin = speed * 0.25f, ConeSpeedMax = speed * 1.1f },
        });
        if (!glass) engine.Presentation.EmitParticles(ParticleEffects.Impact(at, way, ++seed, 0.9f, DustColour));
    }

    public void Splash(Vector3 at, float size) => engine.Presentation.EmitParticles(ParticleEffects.Splash(at, ++seed, size, 30));

    public void Step(Quarter quarter, float seconds)
    {
        if (since < StirSeconds && since + seconds >= StirSeconds) engine.CameraView.RemoveFogStirrer(new(Stirrer));
        since += seconds;
        engine.Graphics.UpdateLight(new(flash, FlashLight()));
        Spray(quarter, seconds);
        Drift(quarter, seconds);
    }

    public void Dispose()
    {
        engine.CameraView.RemoveFogStirrer(new(Stirrer));
        flash.Dispose();
    }

    private void Spray(Quarter quarter, float seconds)
    {
        const float every = 1 / 12f, leastFlow = 0.03f;
        const int most = 6;
        if ((sprayed += seconds) < every) return;
        sprayed = 0;
        foreach (PlaceWaterStream stream in engine.PlaceWater.ReadStreams(quarter.Place).ToArray().Where(stream => stream.Strikes && stream.Flow > leastFlow).OrderByDescending(stream => stream.Flow).Take(most))
            Billow("quarter.spray", stream.To + new Vector3(0, 0.05f, 0), (uint)Math.Clamp(2 + stream.Flow * 4, 2, 10), 0.7f, new(0, stream.Speed * 0.22f, 0), stream.Speed * 0.2f, 0.06f, 0.5f, new(0.75f, 0.85f, 0.88f, 0.4f), -4);
    }

    /// <summary>Puffs that go on with the wind from where smoke leaves the place.</summary>
    private void Drift(Quarter quarter, float seconds)
    {
        const float puffsPerGram = 0.6f, most = 6;
        const uint together = 3;
        SmokeLeaving[] leaving = engine.Smoke.ReadLeaving(quarter.Place).ToArray();
        float all = leaving.Sum(spot => spot.Smoke);
        owed = Math.Min(owed + all * puffsPerGram * seconds / together, most);
        for (; owed >= 1; owed--)
        {
            float left = chance.NextSingle() * all;
            SmokeLeaving from = leaving.FirstOrDefault(spot => (left -= spot.Smoke) <= 0, leaving[^1]);
            Billow("quarter.drift", from.At - quarter.Blows * 0.3f, together, 9, quarter.Blows + new Vector3(0, 0.8f, 0), 0.4f, 1.5f, 7, new(0.2f, 0.19f, 0.19f, 0.35f), 0);
        }
    }

    private void Billow(string name, Vector3 at, uint count, float life, Vector3 goes, float spread, float small, float large, Color colour, float falls) => engine.Presentation.EmitParticles(new PresentationParticleDescriptor
    {
        SignalId = name,
        Visible = true,
        Anchor = new() { Kind = PresentationAnchorKind.World, Position = at },
        Visual = PresentationParticleVisual.Billboard,
        Sprite = smoke,
        SpriteFrameCount = 1,
        SizeMode = PresentationParticleSizeMode.World,
        BurstCount = count,
        MaxParticles = count,
        LifetimeMinSeconds = life * 0.6f,
        LifetimeMaxSeconds = life,
        VelocityMin = goes - new Vector3(spread),
        VelocityMax = goes + new Vector3(spread),
        Acceleration = new(0, falls, 0),
        SoftnessMetres = Math.Min(large / 2, 0.8f),
        Lit = true,
        Seed = seed++,
        SizeCurve = new PresentationParticleScalarKey[] { new(0, small), new(1, large) },
        ColorCurve = new PresentationParticleColorKey[] { new(0, colour with { A = 0 }), new(0.05f, colour), new(0.4f, colour with { A = colour.A * 0.6f }), new(1, colour with { A = 0 }) },
        Motion = new() { SpawnHalfExtents = new(small), Turbulence = 0.3f, TurbulenceMetres = 2, Turned = true, SpinMinDegreesPerSecond = -12, SpinMaxDegreesPerSecond = 12, SizeSpread = 0.3f },
    });

    private LightRequest FlashLight()
    {
        float left = MathF.Max(1 - since / FlashSeconds, 0);
        return new(FlashId, false, 0, new(LightKind.Point, FlashColour, FlashIntensity * strength * left * left * left, left > 0, flashAt + new Vector3(0, 0.3f, 0),
            -Vector3.UnitY, true, FlashRange, 2, 0, 0, LightShadowIntent.Requested));
    }
}
