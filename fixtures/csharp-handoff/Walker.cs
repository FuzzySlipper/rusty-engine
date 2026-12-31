using System.Numerics;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>What a walker is at.</summary>
internal enum Going { Stands, TurnsToGo, Walks, TurnsThere, IsThere }

/// <summary>
/// One person of the crowd. The crowd alone moves the body; this says where it is to go and which way it is to look, and
/// turns it on the spot no faster than feet can follow.
/// </summary>
internal sealed class Walker(IEngineContext engine, Crowd crowd, ulong id, Gait gait)
{
    /// <summary>
    /// A crowd that comes to a point at full speed brakes as late as it can and stops there within a millimetre; one that
    /// slows down as people do stops up to a tenth of a metre short of it.
    /// </summary>
    private const float Within = 0.02f;
    private const float TurnsASecond = 1.9f, FollowsASecond = 1.9f, TurnGathers = 6f, Looking = 0.01f, TurnsFirst = 0.6f, Slow = 0.4f, StopsWithin = 0.1f, StandsStill = 0.01f;
    /// <summary>How far on it looks at a time when it tells where it will be, and where that is as good as there.</summary>
    private const float Glance = 0.05f, Near = 1, Close = 0.05f, Arrived = 0.002f, Straight = 0.85f;

    /// <summary>They keep their whole width: nobody here is in such a press as to turn a shoulder.</summary>
    private const float WholeWidth = 1;

    private Vector3 to;
    private float toYaw, firstYaw, turns, yaw, looks;
    private bool faces;
    private ulong whom;

    public ulong Id => id;
    public CrowdWalker Now { get; private set; }
    public Going Going { get; private set; }
    public Vector3 To => to;
    public Steps Feet { get; } = new(gait);
    public float Speed { get; private set; }
    public float Braking { get; private set; }
    public Comer Comer => new(Now.Position, looks, Speed);
    /// <summary>Where the body stands and looks. The crowd turns one who sets off faster than feet can follow, and the body comes after.</summary>
    public Stance Stance => new(Now.Position, looks);
    public bool Still => Now.Velocity.Length() < StandsStill;

    public void Appear(Vector3 at, float yawRadians, float speed, float braking)
    {
        (Speed, Braking, Going) = (speed, braking, Going.Stands);
        engine.Crowd.SetBody(crowd, new CrowdBody(id, at, yawRadians) with { Speed = speed, Acceleration = braking, Radius = Square.WalkRadius, Narrows = WholeWidth, GridId = Square.WalkGrid });
        engine.Crowd.Place(new(crowd, new CrowdPlace[] { new(id, at, Vector3.Zero, yawRadians) }));
        engine.Crowd.SetGoal(crowd, CrowdGoal.Stand(id));
        looks = yawRadians;
        Feet.Appear(new(at, yawRadians));
    }

    /// <summary>Turns to where the way begins, goes, and looks at last where a stance says. The other of the two is named, so that neither goes round the other.</summary>
    public void GoTo(Stance stop, float setsOut, ulong other) => Set(stop.At, stop.Yaw, true, setsOut, other);

    /// <summary>Goes to a point, and stands there as he or she comes.</summary>
    public void GoTo(Vector3 point, float setsOut) => Set(point, 0, false, setsOut, 0);

    /// <summary>Stands, and steps aside for who cannot get by.</summary>
    public void MakeWay()
    {
        Going = Going.Stands;
        engine.Crowd.SetGoal(crowd, CrowdGoal.Stand(id));
    }

    /// <summary>Stops as soon as its braking allows, on the way it was going.</summary>
    public void Stop()
    {
        if (Going == Going.Stands) return;
        Going = Going.Stands;
        float speed = Now.Velocity.Length();
        Vector3 ahead = speed > StandsStill ? Now.Velocity / speed * (speed * speed / (2 * Braking)) : Vector3.Zero;
        engine.Crowd.SetGoal(crowd, CrowdGoal.Go(id, Now.Position + ahead, StopsWithin, whom, atFullSpeed: true));
    }

    /// <summary>Takes in where the last step left the body, and says what it does in the next.</summary>
    public void Step(CrowdWalker now, float seconds)
    {
        Now = now;
        switch (Going)
        {
            case Going.TurnsToGo:
                if (Turn(firstYaw, Now.Position, seconds)) Walk();
                break;
            case Going.Walks when now.State == CrowdState.Stands && Still:
                if (!faces) Going = Going.IsThere;
                else
                {
                    (Going, yaw, turns) = (Going.TurnsThere, now.YawRadians, 0);
                    Turn(toYaw, to, seconds);
                }
                break;
            case Going.TurnsThere:
                if (Turn(toYaw, to, seconds)) Going = Going.IsThere;
                break;
        }
        float turned = Math.Clamp(Stance.Turn(looks, now.YawRadians), -FollowsASecond * seconds, FollowsASecond * seconds);
        looks += turned;
        Feet.Step(now.Velocity.Length(), turned / seconds, Ahead, seconds);
    }

    /// <summary>Where the body is going to be after so many seconds, as far as it is known: on its way, at its stop, and turned as it is to stand there.</summary>
    private Stance Ahead(float seconds)
    {
        Vector3 at = Now.Position;
        float speed = Now.Velocity.Length(), whole = seconds;
        if (Going == Going.TurnsToGo) return new(at, Turned(looks, firstYaw, seconds));
        if (Going is Going.TurnsThere or Going.IsThere) return faces ? new(to, Turned(looks, toYaw, seconds)) : new(at, looks);
        bool walks = Going == Going.Walks;
        Vector3 rest = to - at;
        float left = walks ? MathF.Max(rest.Length(), Now.DistanceLeft) : speed * speed / (2 * Braking);
        Vector3 along = speed > Slow ? Now.Velocity / speed : walks && rest.Length() > Close ? Vector3.Normalize(rest) : Stance.Heading(looks);
        // On the last of the way it goes straight to its stop; before a corner it does not.
        if (walks && rest.Length() is > Close and < Near && Vector3.Dot(rest, along) > rest.Length() * Straight) along = Vector3.Normalize(rest);
        for (; seconds > 0 && left > Arrived; seconds -= Glance)
        {
            speed = MathF.Min(MathF.Min(speed + Braking * Glance, Speed), MathF.Sqrt(2 * Braking * left));
            float goes = MathF.Min(left, speed * MathF.Min(Glance, seconds));
            (at, left) = (at + along * goes, left - goes);
        }
        float walking = rest.Length() > Close ? Turned(looks, Stance.YawOf(along), whole, FollowsASecond) : looks;
        if (!walks) return new(at, Turned(looks, Now.YawRadians, whole, FollowsASecond));
        if (left > Arrived) return new(at, walking);
        return new(to, faces ? Turned(walking, toYaw, MathF.Max(0, seconds)) : walking);
    }

    private static float Turned(float from, float goal, float seconds, float fast = TurnsASecond) => from + Math.Clamp(Stance.Turn(from, goal), -fast * seconds, fast * seconds);

    private void Set(Vector3 point, float yawRadians, bool turns, float setsOut, ulong other)
    {
        (to, toYaw, faces, whom) = (point, yawRadians, turns, other);
        firstYaw = setsOut;
        if (Now.Velocity.Length() < Slow && MathF.Abs(Stance.Turn(looks, firstYaw)) > TurnsFirst) (Going, yaw, this.turns) = (Going.TurnsToGo, Now.YawRadians, 0);
        else Walk();
    }

    private void Walk()
    {
        Going = Going.Walks;
        engine.Crowd.SetGoal(crowd, CrowdGoal.Go(id, to, Within, whom, atFullSpeed: true));
    }

    /// <summary>Has the crowd look a little further round, and says whether the body looks where it was to.</summary>
    private bool Turn(float goal, Vector3 at, float seconds)
    {
        float left = Stance.Turn(yaw, goal);
        turns = MathF.Min(TurnsASecond, turns + TurnGathers * seconds);
        yaw += Math.Clamp(left, -turns * seconds, turns * seconds);
        engine.Crowd.SetGoal(crowd, CrowdGoal.GoAndFace(id, at, yaw, Within, whom, atFullSpeed: true));
        return MathF.Abs(Stance.Turn(Now.YawRadians, goal)) < Looking;
    }
}
