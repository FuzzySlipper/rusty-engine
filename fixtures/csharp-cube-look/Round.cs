using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeLook;

/// <summary>A stretch of the walk round a scene, in metres: where to, what is looked at meanwhile, and what is fired there.</summary>
/// <param name="Fires">round, blast, or nothing.</param>
/// <param name="Stays">Seconds to stand at its end; what is fired goes off then.</param>
internal readonly record struct Leg(float X, float Z, Vector3 Look, string Fires = "", float Stays = 0);

/// <summary>Someone's walk round a scene, the same every time: to look at, to film and to time.</summary>
internal sealed class Round(IReadOnlyList<Leg> legs)
{
    /// <summary>The share of walking speed it goes at, and how close counts as there.</summary>
    private const float Pace = 0.7f, There = 0.3f, SlowsWithin = 0.8f;
    /// <summary>How quickly the look follows, per second; a leg that takes longer than this many seconds is given up.</summary>
    private const float Turns = 3.2f, GivesUp = 8;

    private int at;
    private float walked, stood;
    private Vector2 turning;

    public bool Done => at >= legs.Count;

    /// <summary>The next step: how to move, as keys would, where to look, and what to fire.</summary>
    public (Vector2 Planar, LookState Aim, string Fires) Step(Vector3 eye, LookState aim, float seconds)
    {
        Leg leg = legs[at];
        Vector3 toward = leg.Look - eye;
        Vector2 off = new(MathF.IEEERemainder(MathF.Atan2(toward.X, -toward.Z) - aim.YawRadians, MathF.Tau),
            MathF.Atan2(toward.Y, new Vector2(toward.X, toward.Z).Length()) - aim.PitchRadians);
        // A look with some weight: it sets off softly and does not swing past.
        turning += (off * (Turns * Turns) - turning * (2 * Turns)) * seconds;
        aim = new(aim.YawRadians + turning.X * seconds, aim.PitchRadians + turning.Y * seconds);

        Vector2 way = new(leg.X - eye.X, leg.Z - eye.Z);
        float far = way.Length();
        if (far > There && (walked += seconds) < GivesUp)
        {
            way *= Pace * Math.Min(1, far / SlowsWithin) / far;
            (float sin, float cos) = MathF.SinCos(aim.YawRadians);
            return (new(way.X * cos + way.Y * sin, way.X * sin - way.Y * cos), aim, "");
        }
        if ((stood += seconds) < leg.Stays) return (Vector2.Zero, aim, "");
        (at, walked, stood) = (at + 1, 0, 0);
        return (Vector2.Zero, aim, leg.Fires);
    }
}
