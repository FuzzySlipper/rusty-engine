using System.Numerics;
using CsharpVoyage;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>The light on the headland's end: a banded white tower whose beam goes round.</summary>
internal sealed class Tower
{
    private const ulong Id = 60, LampId = 6, BeamId = 7, OtherBeamId = 8;
    private const float Height = 17, FootRadius = 2.7f, NeckRadius = 1.75f, LampHeight = Height + 1.35f, RoundSeconds = 9;
    private const float LampIntensity = 420, LampRange = 140, BeamIntensity = 5_500, BeamRange = 620, BeamAngle = 0.045f, BeamSoft = 0.6f, BeamDip = -0.03f;
    private const uint White = 0, Red = 1, Iron = 2, Glass = 3;
    private const int Sides = 28;
    private static readonly Vector3 Glow = new(1, 0.86f, 0.62f);

    private readonly IEngineContext engine;
    private readonly Appearance look;
    private readonly Light lamp;
    private readonly Light[] beams;
    private readonly Vector3 foot = Land.Point(Land.Tower);

    internal Tower(IEngineContext engine)
    {
        this.engine = engine;
        Color white = new(1, 1, 1, 1);
        Material Paint(float r, float g, float b, float roughness) => engine.Graphics.CreateMaterial(new(Color.FromSrgb(r, g, b), default, roughness, white, Vector3.Zero, 0, false));
        Material[] materials = [Paint(0.90f, 0.89f, 0.85f, 0.7f), Paint(0.62f, 0.13f, 0.10f, 0.6f), Paint(0.13f, 0.14f, 0.15f, 0.5f),
            engine.Graphics.CreateMaterial(new(new(0, 0, 0, 1), default, 1, white, Glow * 34, 1, false))];
        Shapes shape = new();
        const int bands = 5;
        for (int band = 0; band < bands; band++)
        {
            float low = band / (float)bands, high = (band + 1f) / bands;
            shape.Post(band % 2 == 0 ? White : Red, new(0, low * Height - 0.4f, 0), Height / bands + (band == 0 ? 0.4f : 0.4f), float.Lerp(FootRadius, NeckRadius, low), float.Lerp(FootRadius, NeckRadius, high), Sides);
        }
        shape.Post(Iron, new(0, Height, 0), 0.22f, NeckRadius + 0.75f, NeckRadius + 0.85f, Sides);
        shape.Post(White, new(0, Height + 0.2f, 0), 0.45f, 1.25f, 1.25f, Sides);
        shape.Post(Glass, new(0, Height + 0.75f, 0), 1.2f, 0.45f, 0.45f, 16);
        for (int bar = 0; bar < 8; bar++)
        {
            (float sin, float cos) = MathF.SinCos(MathF.Tau * bar / 8);
            shape.Box(Iron, new(sin * 1.2f, Height + 1.35f, cos * 1.2f), new(0.035f, 0.75f, 0.035f));
            for (int rail = 1; rail <= 2; rail++) shape.Box(Iron, new(sin * 2.4f, Height + 0.2f + 0.25f * rail, cos * 2.4f), new(0.03f, 0.27f, 0.03f));
        }
        shape.Post(Iron, new(0, Height + 2.05f, 0), 1.1f, 1.45f, 0.1f, Sides);
        shape.Post(Iron, new(0, Height + 3.1f, 0), 1.6f, 0.05f, 0.03f, 8);
        // The keeper's door, on the land's side.
        shape.Box(Iron, new(0, 1.05f, FootRadius - 0.05f), new(0.5f, 1.05f, 0.12f));
        look = engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(shape.Mesh(materials)));
        lamp = engine.Graphics.CreateLight(Lamp());
        beams = [engine.Graphics.CreateLight(Beam(BeamId, 0)), engine.Graphics.CreateLight(Beam(OtherBeamId, 0.5f))];
    }

    internal bool Lit { get; set; } = true;
    internal Vector3 LampAt => foot + Vector3.UnitY * LampHeight;

    internal void Show(double time)
    {
        float round = (float)(time / RoundSeconds % 1);
        engine.Graphics.UpdateLight(new(lamp, Lamp()));
        engine.Graphics.UpdateLight(new(beams[0], Beam(BeamId, round)));
        engine.Graphics.UpdateLight(new(beams[1], Beam(OtherBeamId, round + 0.5f)));
    }

    internal AppearanceFact Fact() => new(Id, false, 0, new(foot, Quaternion.Identity, Vector3.One), look, true, RenderLayer.Scene, ShadowCasting.Cast);

    private LightRequest Lamp() => new(LampId, false, 0, new LightDescriptor(LightKind.Point, Glow, LampIntensity, Lit, LampAt, -Vector3.UnitY, true, LampRange, 2, 0, 0, LightShadowIntent.Disabled));

    private LightRequest Beam(ulong id, float round)
    {
        Vector3 way = Vector3.Normalize(new(MathF.Sin(round * MathF.Tau), BeamDip, MathF.Cos(round * MathF.Tau)));
        return new(id, false, 0, new LightDescriptor(LightKind.Spot, Glow, BeamIntensity, Lit, LampAt + way * 1.6f, way, true, BeamRange, 2, BeamAngle, BeamSoft, LightShadowIntent.Disabled));
    }
}
