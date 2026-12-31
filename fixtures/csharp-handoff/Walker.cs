using System.Numerics;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>What a walker is at.</summary>
internal enum Going { Stands, TurnsToGo, Walks, TurnsThere, IsThere }

/// <summary>
/// One person of the crowd. The crowd alone moves the body; this says where it is to go and which way it is to look, and
/// turns it on the spot no faster than feet can follow.
/// </summary>
internal sealed class Walker(IEngineContext engine, Crowd crowd, ulong id)
{
    /// <summary>
    /// A crowd that comes to a point at full speed brakes as late as it can and stops there within a millimetre; one that
    /// slows down as people do stops up to a tenth of a metre short of it.
    /// </summary>
    private const float Within = 0.02f;
    private const float TurnsASecond = 2.2f, TurnGathers = 6f, Looks = 0.01f, TurnsFirst = 0.9f, StopsWithin = 0.1f, StandsStill = 0.01f;

    /// <summary>They keep their whole width: nobody here is in such a press as to turn a shoulder.</summary>
    private const float WholeWidth = 1;

    private Vector3 to;
    private float toYaw, firstYaw, turns, yaw;
    private bool faces;
    private ulong whom;

    public ulong Id => id;
    public CrowdWalker Now { get; private set; }
    public Going Going { get; private set; }
    public Vector3 To => to;
    public float Speed { get; private set; }
    public float Braking { get; private set; }
    public Comer Comer => new(Now.Position, Now.YawRadians, Speed);
    public Stance Stance => new(Now.Position, Now.YawRadians);
    public bool Still => Now.Velocity.Length() < StandsStill;

    public void Appear(Vector3 at, float yawRadians, float speed, float braking)
    {
        (Speed, Braking, Going) = (speed, braking, Going.Stands);
        engine.Crowd.SetBody(crowd, new CrowdBody(id, at, yawRadians) with { Speed = speed, Acceleration = braking, Radius = Square.WalkRadius, Narrows = WholeWidth, GridId = Square.WalkGrid });
        engine.Crowd.Place(new(crowd, new CrowdPlace[] { new(id, at, Vector3.Zero, yawRadians) }));
        engine.Crowd.SetGoal(crowd, CrowdGoal.Stand(id));
    }

    /// <summary>Goes along a way and looks at last where a stance says. The other of the two is named, so that neither goes round the other.</summary>
    public void GoTo(Stance stop, Route way, ulong other) => Set(stop.At, stop.Yaw, true, way, other);

    /// <summary>Goes along a way to its end.</summary>
    public void GoTo(Route way) => Set(way.Points[^1], 0, false, way, 0);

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
    }

    private void Set(Vector3 point, float yawRadians, bool looks, Route way, ulong other)
    {
        (to, toYaw, faces, whom) = (point, yawRadians, looks, other);
        firstYaw = way.Heading(Now.YawRadians);
        if (Still && MathF.Abs(Stance.Turn(Now.YawRadians, firstYaw)) > TurnsFirst) (Going, yaw, turns) = (Going.TurnsToGo, Now.YawRadians, 0);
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
        return MathF.Abs(Stance.Turn(Now.YawRadians, goal)) < Looks;
    }
}
