using System.Numerics;
using Rusty.Engine;

namespace CsharpBlast;

/// <summary>The pressure at the height of a chest as coloured tiles, to look at from above: how a front runs through the house.</summary>
internal sealed class PressureMap : IDisposable
{
    private const int Every = 2, Shades = 14, Low = 4;
    private const float Least = 250, Most = 80_000, Height = (Plan.Floor + 9) * Plan.Voxel, Flat = 0.02f, Glow = 1.6f;
    private static readonly Color White = new(1, 1, 1, 1);
    private static readonly (float At, Vector3 Colour)[] Scale =
        [(0, new(0.02f, 0.09f, 0.16f)), (0.3f, new(0.05f, 0.5f, 0.45f)), (0.55f, new(1, 0.7f, 0.05f)), (0.8f, new(1, 0.12f, 0.02f)), (1, new(1, 1, 1))];

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Appearance[] over, under;
    private readonly Vector3[] points;
    private readonly float[] pressures;

    public PressureMap(IEngineContext engine)
    {
        this.engine = engine;
        over = [.. Enumerable.Range(0, Shades).Select(shade => Lit(Shade(shade / (Shades - 1f))))];
        under = [.. Enumerable.Range(0, Low).Select(shade => Lit(new Vector3(0.05f, 0.12f, 0.9f) * ((shade + 1f) / Low)))];
        points = [.. from z in Enumerable.Range(0, Plan.Depth / Every) from x in Enumerable.Range(0, Plan.Width / Every) select new Vector3((x + 0.5f) * Every * Plan.Voxel, Height, (z + 0.5f) * Every * Plan.Voxel)];
        pressures = new float[points.Length];
    }

    public void Read(Blast blast)
    {
        ReadOnlySpan<BlastSample> samples = engine.Blast.Sample(new(blast, points)).Span;
        for (int at = 0; at < points.Length; at++) pressures[at] = samples[at].Open ? samples[at].Pressure : 0;
    }

    public void Draw(List<AppearanceFact> facts, ulong first)
    {
        const float side = Every * Plan.Voxel * 0.94f;
        for (int at = 0; at < points.Length; at++)
        {
            float pressure = pressures[at], share = MathF.Log(MathF.Max(MathF.Abs(pressure), Least) / Least) / MathF.Log(Most / Least);
            if (MathF.Abs(pressure) < Least) continue;
            Appearance[] shades = pressure > 0 ? over : under;
            Appearance shade = shades[(int)(Math.Clamp(share, 0, 1) * (shades.Length - 1))];
            facts.Add(new(first + (ulong)at, false, 0, new(points[at], Quaternion.Identity, new(side, Flat, side)), shade, true, RenderLayer.Scene) { ShadowCasting = ShadowCasting.None });
        }
    }

    public void Dispose()
    {
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    private Appearance Lit(Vector3 colour)
    {
        Material material = engine.Graphics.CreateMaterial(new MaterialRequest(new(0, 0, 0, 1), default(RenderResourceReference), 1, White, colour, Glow, false));
        owned.Add(material);
        return Shapes.Block(engine, owned, material);
    }

    private static Vector3 Shade(float share)
    {
        int next = Math.Clamp(Array.FindIndex(Scale, mark => mark.At >= share), 1, Scale.Length - 1);
        ((float from, Vector3 low), (float to, Vector3 high)) = (Scale[next - 1], Scale[next]);
        return Vector3.Lerp(low, high, Math.Clamp((share - from) / (to - from), 0, 1));
    }
}
