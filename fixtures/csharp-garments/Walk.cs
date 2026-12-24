using System.Numerics;

namespace CsharpGarments;

/// <summary>One stretch of the walk: its clip, how fast she goes (m/s) and how far she turns over it (radians).</summary>
internal sealed record Leg(string Name, float Seconds, string Clip, float Speed = 0, float Turn = 0);

/// <summary>What the clothes are put through, again and again: a walk, turns, a run and a hard stop, a seat and stairs.</summary>
internal static class Route
{
    /// <summary>The speeds the walk and jog clips step at (m/s).</summary>
    private const float Walking = 1.4f, Running = 3.6f;
    private const float Climbing = 1.0f, Wheeling = 2.4f;
    /// <summary>How fast she gathers speed and stops (m/s²): legs push about this hard. A step from nothing to a run would throw her clothes over her head.</summary>
    public const float Push = 9;
    public const string Idle = "idle", Walk = "walk", Jog = "jog", SitDown = "sit_down", Sit = "sit", SitUp = "sit_up";
    /// <summary>How long clips cross-fade where one follows another (s).</summary>
    public const float Fade = .25f;
    public const int Steps = 9;
    public const float Rise = .16f, Tread = .32f, StairsWidth = 2.4f;
    /// <summary>The first step is this far ahead where the stairs' leg starts, and a seat's middle this far behind where she sits (m).</summary>
    private const float ToStairs = .45f, ToSeat = .30f;

    public static readonly Leg[] Legs =
    [
        new("stand", 1.5f, Idle),
        new("walk", 3, Walk, Walking),
        new("turn", 1, Walk, .5f, MathF.PI),
        new("run", 1.6f, Jog, Running),
        new("wheel", 1, Jog, Wheeling, MathF.PI),
        new("run back", 1.6f, Jog, Running),
        new("stop", 2, Idle),
        new("to the seat", 1.5f, Walk, Walking),
        new("sit down", 1.3f, SitDown),
        new("sit", 3, Sit),
        new("stand up", 1.03f, SitUp),
        new("to the stairs", 1.5f, Walk, Walking),
        new("stairs", 3.4f, Walk, Climbing),
        new("landing", 1, Walk, Walking),
        new("rest", 2.5f, Idle),
    ];

    public static readonly float Duration = Legs.Sum(leg => leg.Seconds);
    public static readonly (Vector3 At, float Yaw) Seat = From("sit down", -ToSeat);
    public static readonly (Vector3 At, float Yaw) Stairs = From("stairs", ToStairs);

    private static (Vector3 At, float Yaw) From(string leg, float ahead)
    {
        Walker walker = new();
        while (walker.Leg.Name != leg) walker.Advance(1f / 60);
        return (walker.Flat + walker.Forward * ahead, walker.Yaw);
    }

    /// <summary>The slope her feet take up the stairs.</summary>
    public static float HeightAt(Vector3 flat)
    {
        Vector3 along = new(MathF.Sin(Stairs.Yaw), 0, MathF.Cos(Stairs.Yaw));
        if (MathF.Abs(Vector3.Dot(flat - Stairs.At, Vector3.Cross(along, Vector3.UnitY))) > StairsWidth / 2) return 0;
        float climbed = Vector3.Dot(flat - Stairs.At, along) / Tread + .5f;
        return Math.Clamp(climbed, 0, Steps) * Rise;
    }

    /// <summary>How far through a stride a clip gets in a second at a speed: 1 where the clip's own is meant.</summary>
    public static float Rate(Leg leg) => leg.Clip switch
    {
        Walk => leg.Speed / Walking,
        _ => 1,
    };

    public static bool Loops(string clip) => clip is not (SitDown or SitUp);
}

/// <summary>Where she is on the route, stepped along it.</summary>
internal sealed class Walker
{
    private int index;
    private float into, speed;

    public Vector3 Flat { get; private set; }
    public float Yaw { get; private set; }
    public float Seconds { get; private set; }
    /// <summary>The clip now and the one it fades from, each with its own time (s).</summary>
    public (string Clip, float Time) Now { get; private set; } = (Route.Idle, 0);
    public (string Clip, float Time) Before { get; private set; } = (Route.Idle, 0);
    public float Faded { get; private set; } = Route.Fade;

    public Leg Leg => Route.Legs[index];
    public Vector3 Forward => new(MathF.Sin(Yaw), 0, MathF.Cos(Yaw));
    public Vector3 Root => Flat + Vector3.UnitY * Route.HeightAt(Flat);
    public Quaternion Facing => Quaternion.CreateFromAxisAngle(Vector3.UnitY, Yaw);

    /// <summary>A step along the route; false at its end.</summary>
    public bool Advance(float seconds)
    {
        Seconds += seconds;
        into += seconds;
        if (into >= Leg.Seconds)
        {
            if (index == Route.Legs.Length - 1) return false;
            into -= Leg.Seconds;
            index++;
            if (Leg.Clip != Now.Clip)
            {
                Before = Now;
                Now = (Leg.Clip, 0);
                Faded = 0;
            }
        }
        Yaw += Leg.Turn / Leg.Seconds * seconds;
        speed += Math.Clamp(Leg.Speed - speed, -Route.Push * seconds, Route.Push * seconds);
        Flat += Forward * speed * seconds;
        Now = (Now.Clip, Now.Time + seconds * Route.Rate(Leg));
        Before = (Before.Clip, Before.Time + seconds);
        Faded += seconds;
        return true;
    }

    /// <summary>Puts her elsewhere, as a door or a cut does.</summary>
    public void Move(Vector3 by) => Flat += by;
}
