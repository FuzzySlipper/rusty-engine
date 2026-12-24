using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeLook;

/// <summary>What is too small to be a body: splinters in the colours of what broke, and a breath of dust.</summary>
internal sealed class Dust(IEngineContext engine)
{
    private const int CubesPerSplinter = 6;
    private const uint FewestSplinters = 4, MostSplinters = 22, Kinds = 3, Puffs = 14;
    private const float Spread = 2.0f, Lift = 2.6f, Outward = 1.8f, ShortestLife = 0.6f, LongestLife = 1.5f, Gravity = -9.81f;
    private const float PuffLife = 1.2f, PuffSpeed = 0.7f, PuffFrom = 0.16f, PuffGrown = 0.40f;
    /// <summary>Splinters are parts of a cube: a few coarse ones among many small.</summary>
    private static readonly (float Size, float Share)[] Splinters = [(0.62f, 0.3f), (0.34f, 1)];
    private static readonly Color Haze = new(0.52f, 0.49f, 0.45f, 0.14f);

    private ulong seed;

    public void Burst(Vector3 at, Vector3 outward, List<ushort> stuff, float size)
    {
        foreach (IGrouping<ushort, ushort> kind in stuff.GroupBy(slot => slot).OrderByDescending(kind => kind.Count()).Take((int)Kinds))
        foreach ((float part, float share) in Splinters)
        {
            uint count = (uint)(Math.Clamp((uint)(kind.Count() / CubesPerSplinter), FewestSplinters, MostSplinters) * share);
            Color color = Paints.Opaque(Palette.All[(Stuff)kind.Key].Chip);
            float whole = CubeWorld.Size * part;
            engine.Presentation.EmitParticles(new PresentationParticleDescriptor
            {
                SignalId = "cube-look.splinters",
                Visible = true,
                Lit = true,
                Anchor = new() { Kind = PresentationAnchorKind.World, Position = at + outward * size * 0.5f },
                Visual = PresentationParticleVisual.Cube,
                SizeMode = PresentationParticleSizeMode.World,
                BurstCount = count,
                MaxParticles = count,
                LifetimeMinSeconds = ShortestLife,
                LifetimeMaxSeconds = LongestLife,
                VelocityMin = outward * Outward + new Vector3(-Spread, -Lift / 3, -Spread),
                VelocityMax = outward * Outward + new Vector3(Spread, Lift, Spread),
                Acceleration = new(0, Gravity, 0),
                Seed = seed++,
                SizeCurve = new PresentationParticleScalarKey[] { new(0, whole), new(0.8f, whole), new(1, 0) },
                ColorCurve = new PresentationParticleColorKey[] { new(0, color), new(1, color) },
            });
        }
        engine.Presentation.EmitParticles(new PresentationParticleDescriptor
        {
            SignalId = "cube-look.dust",
            Visible = true,
            Lit = true,
            Anchor = new() { Kind = PresentationAnchorKind.World, Position = at + outward * size },
            Visual = PresentationParticleVisual.Cube,
            SizeMode = PresentationParticleSizeMode.World,
            BurstCount = Puffs,
            MaxParticles = Puffs,
            LifetimeMinSeconds = PuffLife / 2,
            LifetimeMaxSeconds = PuffLife,
            VelocityMin = outward * 0.6f + new Vector3(-PuffSpeed, 0, -PuffSpeed),
            VelocityMax = outward * 0.6f + new Vector3(PuffSpeed, PuffSpeed, PuffSpeed),
            Seed = seed++,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size * PuffFrom), new(1, size * PuffGrown) },
            ColorCurve = new PresentationParticleColorKey[] { new(0, Haze), new(1, Haze with { A = 0 }) },
        });
    }
}
