using System.Numerics;
using Rusty.Engine;

namespace CsharpSoftGround;

/// <summary>The marks that whoever goes over the field leaves in it, and what their feet kick up.</summary>
internal sealed class Tracks : IDisposable
{
    private const uint Boot = 1;
    private const float Cell = 0.02f, LeastKick = 0.0004f, GrainsEach = 6_000;
    private const uint MostGrains = 40;
    // The colour of a grain of snow, mud and sand.
    private static readonly Vector3[] Grains = [new(0.8f, 0.84f, 0.9f), new(0.06f, 0.04f, 0.025f), new(0.42f, 0.33f, 0.2f)];

    private readonly IEngineContext engine;
    private readonly GroundMarks marks;
    private readonly RenderResource grain;
    private Vector3[]? wheels;
    private ulong seed;

    public Tracks(IEngineContext engine, Paint paint)
    {
        this.engine = engine;
        marks = engine.GroundMarks.Create(new GroundMarksCreateRequest(Vector3.Zero) with { CellSize = Cell });
        engine.GroundMarks.SetGrounds(marks, Land.Soft);
        engine.GroundMarks.SetSurfaces(marks, paint.Surfaces);
        engine.GroundMarks.SetStamp(marks, Boot, GroundSole.Boot());
        engine.GroundMarks.Show(marks);
        grain = engine.Graphics.OpenResource(new("grain.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
    }

    public void Step(Man man)
    {
        foreach (Foot foot in man.Feet)
            if (foot.Stands >= 0) Tread(foot.At, foot.Toward, foot.Stands);
    }

    public void Step(Horse horse)
    {
        foreach (Foot foot in horse.Feet)
            if (foot.Stands >= 0) Press(Sinks.Horse, foot.At, foot.Stands, foot.Toward, (ground, at, sink) => GroundPresses.Hoof(ground, at, Horse.Hoof, sink));
        Vector3 axle = Vector3.Cross(horse.CartToward, Vector3.UnitY);
        Vector3[]? before = wheels;
        for (int wheel = 0; wheel < 2; wheel++)
        {
            Vector3 from = before?[wheel] ?? horse.Wheels[wheel];
            Press(Sinks.Wheel, horse.Wheels[wheel], 1, horse.CartToward, (ground, at, sink) =>
                GroundPresses.Wheel(ground, Land.On(from.X, from.Z), at, axle, Horse.WheelRadius, Horse.WheelWidth, sink));
        }
        wheels = horse.Wheels;
    }

    /// <summary>A boot comes down, <paramref name="weight"/> of the way in. How far it sank.</summary>
    public float Tread(Vector3 at, Vector3 toward, float weight) =>
        Press(Sinks.Man, at, weight, toward, (ground, place, sink) => GroundPresses.Foot(ground, Boot, place, toward, Man.Sole, sink));

    /// <summary>A box lies or slides there, its lowest corner that far under the soft ground's surface.</summary>
    public void Lay(Vector3 middle, Quaternion turn, Vector3 half, float sink) =>
        Kick(middle, Vector3.Zero, engine.GroundMarks.Press(marks, GroundPresses.Body(Land.Softest(middle.X, middle.Z), Land.On(middle.X, middle.Z), turn, half, sink)));

    /// <summary>How far the ground is pressed there: a trodden path is easier going.</summary>
    public GroundMark Read(Vector3 at) => engine.GroundMarks.Sample(marks, at);

    /// <summary>Snow falls, or sand blows in.</summary>
    public void Fill(uint ground, float metres) => engine.GroundMarks.Fill(marks, ground, metres);

    /// <summary>The cart is somewhere else now: its wheels did not roll there.</summary>
    public void Lift() => wheels = null;

    public void Clear() => engine.GroundMarks.Clear(marks);

    public byte[] Save() => engine.GroundMarks.Capture(marks).ToArray();

    public void Load(byte[] saved) => engine.GroundMarks.Restore(marks, saved);

    public GroundMarksReadout Count() => engine.GroundMarks.Read(marks);

    public void Dispose()
    {
        marks.Dispose();
        grain.Dispose();
    }

    private float Press(Sinks sinks, Vector3 at, float weight, Vector3 toward, Func<uint, Vector3, float, GroundPress> how)
    {
        float sink = sinks.At(at.X, at.Z).Sink * weight;
        Kick(at, toward, engine.GroundMarks.Press(marks, how(Land.Softest(at.X, at.Z), Land.On(at.X, at.Z), sink)));
        return sink;
    }

    /// <summary>As many grains fly as ground was pressed out.</summary>
    private void Kick(Vector3 at, Vector3 toward, GroundPressed pressed)
    {
        if (pressed.Volume < LeastKick) return;
        uint count = (uint)Math.Clamp(pressed.Volume * GrainsEach, 2, MostGrains), ground = Land.Softest(at.X, at.Z);
        Vector3 colour = Grains[ground - 1];
        float spray = ground == Land.Mud ? 0.5f : 0.9f;
        engine.Presentation.EmitParticles(new()
        {
            SignalId = "soft-ground.kick",
            Visible = true,
            Anchor = new() { Kind = PresentationAnchorKind.World, Position = Land.On(at.X, at.Z, Land.Lies(at.X, at.Z).Depth) },
            Visual = PresentationParticleVisual.Billboard,
            Sprite = grain,
            SpriteFrameCount = 1,
            SizeMode = PresentationParticleSizeMode.World,
            Blend = PresentationParticleBlendMode.Alpha,
            Lit = true,
            BurstCount = count,
            MaxParticles = count,
            Seed = seed++,
            LifetimeMinSeconds = 0.35f,
            LifetimeMaxSeconds = 0.8f,
            VelocityMin = toward * 0.3f - new Vector3(spray * 0.6f, -0.2f, spray * 0.6f),
            VelocityMax = toward * 0.9f + new Vector3(spray * 0.6f, spray * 1.6f, spray * 0.6f),
            Acceleration = new(0, -9.8f, 0),
            SizeCurve = new PresentationParticleScalarKey[] { new(0, 0.022f), new(1, 0.012f) },
            ColorCurve = new PresentationParticleColorKey[] { new(0, new(colour.X, colour.Y, colour.Z, 0.9f)), new(0.8f, new(colour.X, colour.Y, colour.Z, 0.8f)), new(1, new(colour.X, colour.Y, colour.Z, 0)) },
            Motion = new() { SpawnHalfExtents = new(0.09f, 0.01f, 0.09f), Drag = 0.6f, SizeSpread = 0.6f, ShadeSpread = 0.3f },
        });
    }
}
