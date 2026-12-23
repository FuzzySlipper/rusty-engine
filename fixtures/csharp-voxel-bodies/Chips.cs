using System.Numerics;
using Rusty.Engine;

namespace CsharpVoxelBodies;

/// <summary>The splinters and dust a hit throws up: what is too small to be a body.</summary>
internal sealed class Chips(IEngineContext engine, SceneFile scene, SceneLook look)
{
    private const uint CellsPerSplinter = 3, FewestSplinters = 6, MostSplinters = 28, SplintersPerRubble = 5;
    private const float SplinterSize = 0.045f, RubbleSize = 0.075f, Spread = 1.8f, Lift = 1.2f;
    private const float ShortestLife = 0.9f, LongestLife = 2.2f, Gravity = -9.81f, FloorHeight = 0.25f;
    /// <summary>Particles take no light, so they carry about what the hall's lamps would leave them.</summary>
    private const float Lit = 0.4f;
    private const uint DustPuffs = 5;
    private const float DustSize = 0.14f, DustGrown = 0.42f, DustLife = 0.9f, DustSpeed = 0.35f;
    private static readonly Color Dust = new(0.30f, 0.27f, 0.24f, 0.22f);

    private readonly Dictionary<uint, Color> colors = scene.Materials.ToDictionary(
        entry => entry.Slot, entry => new Color(entry.Chip[0] * Lit, entry.Chip[1] * Lit, entry.Chip[2] * Lit, 1));
    private ulong seed;

    /// <summary>Throws from the start again, so the same shots after a reset throw the same chips.</summary>
    public void Reset() => seed = 0;

    /// <summary>Splinters of what was shot away, and of each fragment too small to be a body.</summary>
    public void Scatter(VoxelBodyEditResult result)
    {
        float cell = (float)scene.CellSize;
        foreach (VoxelBodyRubble rubble in result.Rubble.Span)
            Throw(rubble.Center, rubble.Velocity, Most(result.MaterialsOf(rubble).Span), RubbleSize, SplintersPerRubble);
        if (result.DestroyedCount == 0 || result.Regions.IsEmpty) return;
        Transform at = engine.VoxelBodies.Read(result.Body) is { State.Present: true } body ? body.Transform : default;
        if (at == default) return;
        uint each = Math.Clamp(result.DestroyedCount / CellsPerSplinter / (uint)result.Regions.Length, FewestSplinters, MostSplinters);
        Color color = Most(result.Destroyed.Span);
        foreach (VoxelBodyRegion region in result.Regions.Span)
        {
            Vector3 middle = new Vector3(region.Min.X + region.Max.X, region.Min.Y + region.Max.Y, region.Min.Z + region.Max.Z) * (cell / 2);
            Throw(at.Translation + Vector3.Transform(middle, at.Rotation), Vector3.Zero, color, SplinterSize, each);
        }
    }

    /// <summary>A breath of dust where each round struck.</summary>
    public void Puff(ReadOnlySpan<Vector3> impacts)
    {
        foreach (Vector3 impact in impacts)
        {
            engine.Presentation.EmitParticles(new PresentationParticleDescriptor
            {
                SignalId = "voxel-bodies.dust",
                Visible = true,
                Anchor = new() { Kind = PresentationAnchorKind.World, Position = impact },
                Visual = PresentationParticleVisual.Billboard,
                Sprite = look.Dust,
                SpriteFrameCount = 1,
                SizeMode = PresentationParticleSizeMode.World,
                BurstCount = DustPuffs,
                MaxParticles = DustPuffs,
                LifetimeMinSeconds = DustLife / 2,
                LifetimeMaxSeconds = DustLife,
                VelocityMin = new(-DustSpeed, 0, -DustSpeed),
                VelocityMax = new(DustSpeed, DustSpeed, DustSpeed),
                SoftnessMetres = DustGrown,
                Seed = seed++,
                SizeCurve = new PresentationParticleScalarKey[] { new(0, DustSize), new(1, DustGrown) },
                ColorCurve = new PresentationParticleColorKey[] { new(0, Dust), new(1, Dust with { A = 0 }) },
            });
        }
    }

    private void Throw(Vector3 from, Vector3 along, Color color, float size, uint count) =>
        engine.Presentation.EmitParticles(new PresentationParticleDescriptor
        {
            SignalId = "voxel-bodies.splinters",
            Visible = true,
            Anchor = new() { Kind = PresentationAnchorKind.World, Position = from },
            Visual = PresentationParticleVisual.Cube,
            SizeMode = PresentationParticleSizeMode.World,
            BurstCount = count,
            MaxParticles = count,
            LifetimeMinSeconds = ShortestLife,
            LifetimeMaxSeconds = LongestLife,
            VelocityMin = along + new Vector3(-Spread, -Lift / 2, -Spread),
            VelocityMax = along + new Vector3(Spread, Lift, Spread),
            Acceleration = new(0, Gravity, 0),
            HasCollision = true,
            Collision = new(size / 2, 0.3f, 0.6f, 4, 0.2f, PresentationParticleCollisionLimitBehavior.Sleep),
            CollisionVolumes = new PresentationParticleCollisionVolume[]
            {
                new(PresentationParticleCollisionVolumeKind.Plane, Vector3.UnitY, FloorHeight - from.Y, default, default),
            },
            Seed = seed++,
            SizeCurve = new PresentationParticleScalarKey[] { new(0, size), new(0.8f, size), new(1, 0) },
            ColorCurve = new PresentationParticleColorKey[] { new(0, color), new(1, color) },
        });

    private Color Most(ReadOnlySpan<VoxelBodyMaterialCount> materials)
    {
        VoxelBodyMaterialCount most = default;
        foreach (VoxelBodyMaterialCount material in materials)
            if (material.Count > most.Count) most = material;
        return colors[most.Value.MaterialSlot];
    }
}
