using System.Numerics;

namespace CsharpSoftGround;

/// <summary>How far something sinks into snow, mud and sand, metres.</summary>
internal readonly record struct Sinks(float Snow, float Mud, float Sand)
{
    public static readonly Sinks Man = new(0.16f, 0.055f, 0.03f), Horse = new(0.21f, 0.085f, 0.045f), Wheel = new(0.17f, 0.07f, 0.04f);

    /// <summary>How deep it goes at a place, and how high over the hard ground it stands then.</summary>
    public (float Sink, float Stands) At(float x, float z)
    {
        (float depth, float room) = Land.Lies(x, z);
        float sink = MathF.Min(Vector3.Dot(Land.Shares(x, z), new(Snow, Mud, Sand)), room);
        return (sink, depth - sink);
    }
}

/// <summary>A walker's way down the field, winding a little.</summary>
internal readonly record struct Path(float Aside, float From, float Winds)
{
    public Vector3 At(float along)
    {
        float z = From - along;
        return Land.On(Aside + Winds * MathF.Sin(z * 0.11f), z);
    }

    /// <summary>Which way it goes there, over the ground.</summary>
    public Vector3 Toward(float along)
    {
        Vector3 step = At(along + 0.2f) - At(along - 0.2f);
        return Vector3.Normalize(step with { Y = 0 });
    }
}

/// <summary>
/// One foot: where it is, where its toe points, how far its heel is up (0 to 1), and how far it has gone in (0 to 1) where it
/// stands; below 0 it is in the air.
/// </summary>
internal readonly record struct Foot(Vector3 At, Vector3 Toward, float Rolls, float Stands)
{
    private const float Stance = 0.3f, Settles = 0.12f, Clears = 0.09f;

    /// <summary>
    /// The foot whose steps are <paramref name="phase"/> of a stride on, <paramref name="aside"/> of the way and
    /// <paramref name="ahead"/> of a body <paramref name="along"/> it. It stands still while the body goes over it.
    /// </summary>
    public static Foot Of(Path path, float along, float speed, float stride, float phase, float aside, float ahead, Sinks sinks)
    {
        (Vector3 At, Vector3 Toward) Place(float step)
        {
            float there = (step + phase) * stride + ahead;
            Vector3 toward = path.Toward(there), at = path.At(there) + Vector3.Cross(toward, Vector3.UnitY) * aside;
            return (Land.On(at.X, at.Z, sinks.At(at.X, at.Z).Stands), toward);
        }
        float step = along / stride - phase, near = MathF.Round(step), off = step - near;
        if (MathF.Abs(off) <= Stance)
        {
            (Vector3 at, Vector3 toward) = Place(near);
            float landing = MathF.Min((off + Stance) * stride / speed / Settles, 1);
            at.Y += sinks.At(at.X, at.Z).Sink * (1 - landing);
            return new(at, toward, MathF.Max((off - 0.12f) / (Stance - 0.12f), 0), landing);
        }
        float from = off > 0 ? near : near - 1, share = (step - from - Stance) / (1 - 2 * Stance);
        ((Vector3 a, _), (Vector3 b, Vector3 next)) = (Place(from), Place(from + 1));
        float sink = sinks.At(b.X, b.Z).Sink;
        Vector3 over = Vector3.Lerp(a, b + new Vector3(0, sink, 0), Land.Ease(0, 1, share));
        over.Y += (Clears + sink * 1.3f) * MathF.Sin(share * MathF.PI);
        return new(over, next, 1 - share, -1);
    }
}

/// <summary>A man as he is now: what is drawn of him hangs on these.</summary>
internal sealed record Man(Vector3 Hips, Vector3 Toward, Foot[] Feet, float Swing)
{
    public const float Stride = 1.42f, HalfFeet = 0.1f, HipHeight = 0.93f;
    public static readonly Vector2 Sole = new(0.11f, 0.3f);

    public static Man At(Path path, float along, float speed)
    {
        float turn = along / Stride * MathF.Tau;
        Vector3 middle = path.At(along);
        middle.Y += Sinks.Man.At(middle.X, middle.Z).Stands + HipHeight - 0.022f * MathF.Cos(turn * 2);
        return new(middle, path.Toward(along),
            [Foot.Of(path, along, speed, Stride, 0, -HalfFeet, 0, Sinks.Man), Foot.Of(path, along, speed, Stride, 0.5f, HalfFeet, 0, Sinks.Man)], MathF.Sin(turn));
    }
}

/// <summary>A horse with a cart behind it.</summary>
internal sealed record Horse(Vector3 Middle, Vector3 Toward, Foot[] Feet, Vector3 CartToward, Vector3[] Wheels, float Turned)
{
    public const float Stride = 1.75f, Hoof = 0.068f, WheelRadius = 0.62f, WheelWidth = 0.08f;
    private const float Axle = 3.1f, HalfTrack = 0.72f, Withers = 1.18f, Back = -0.72f, Front = 0.62f, HalfFeet = 0.2f;

    public static Horse At(Path path, float along, float speed)
    {
        Foot Leg(float phase, float aside, float ahead) => Foot.Of(path, along, speed, Stride, phase, aside, ahead, Sinks.Horse);
        Vector3 middle = path.At(along), cart = path.At(along - Axle), toward = path.Toward(along - Axle);
        middle.Y += Sinks.Horse.At(middle.X, middle.Z).Stands + Withers;
        Vector3 Wheel(float aside)
        {
            Vector3 at = cart + Vector3.Cross(toward, Vector3.UnitY) * aside;
            return Land.On(at.X, at.Z, Sinks.Wheel.At(at.X, at.Z).Stands + WheelRadius);
        }
        return new(middle, path.Toward(along), [Leg(0, -HalfFeet, Back), Leg(0.25f, -HalfFeet, Front), Leg(0.5f, HalfFeet, Back), Leg(0.75f, HalfFeet, Front)],
            toward, [Wheel(-HalfTrack), Wheel(HalfTrack)], along / WheelRadius);
    }
}
