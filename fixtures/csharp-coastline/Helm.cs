using System.Numerics;
using CsharpVoyage;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>
/// What sails the ship while nobody holds the wheel: along a course to an anchorage, where the anchor goes
/// down on its chain and the wind swings her to it.
/// </summary>
internal sealed class Helm(Coaster ship)
{
    private const float Reached = 40, Stopped = 0.35f;
    /// <summary>How hard she is sure to slow, in metres a second each second, and what of the engine a metre a second too fast or too slow asks for.</summary>
    private const float Slowing = 0.1f, Answer = 0.8f;
    /// <summary>The chain let out for each metre from the hawse down to the bottom, and what a metre of it weighs in the water, in newtons.</summary>
    private const float Scope = 2.9f, ChainWeight = 130;
    private const float AirDensity = 1.225f, SideArea = 105, EndArea = 34, AreaCentre = -2.5f;
    private static readonly Vector3 Hawse = new(0, CoasterLook.DeckHeight - 0.4f, CoasterLook.Length / 2 - 0.4f);

    private Chain chain;
    private Vector2[] marks = [];
    private int next;
    private float throttle;

    internal bool Anchored { get; private set; }
    internal Vector3 Anchor { get; private set; }
    internal Vector3 HawseHole => ship.Aboard(Hawse);

    internal void Sail(float ahead, params Vector2[] through) => (marks, next, throttle) = (through, 0, ahead);

    /// <summary>The last mark is the anchorage: she comes in no faster than she can stop from, and lets go once she lies all but still over it.</summary>
    internal void Steer(float seconds)
    {
        if (Anchored || marks.Length == 0)
        {
            ship.Handle(0, 0, seconds);
            return;
        }
        Vector2 bow = new(HawseHole.X, HawseHole.Z), way = marks[next] - bow;
        bool last = next == marks.Length - 1;
        if (!last && way.Length() < Reached) next++;
        bool past = last && Vector2.Dot(way, new(ship.Bow.X, ship.Bow.Z)) < 1.5f;
        float safe = past ? 0 : MathF.Sqrt(2 * Slowing * way.Length());
        float ahead = last ? float.Clamp((safe - ship.Speed) * Answer, -1, throttle) : throttle;
        ship.Steer(past ? ship.Course : MathF.Atan2(way.X, way.Y), ahead, seconds);
        if (past && ship.Speed < Stopped) LetGo();
    }

    internal void LetGo()
    {
        if (Anchored) return;
        Vector3 hawse = HawseHole;
        Anchor = Land.Point(new(hawse.X, hawse.Z));
        chain = new((hawse.Y - Anchor.Y) * Scope, ChainWeight);
        Anchored = true;
    }

    internal void Weigh() => Anchored = false;

    /// <summary>What the chain does to her during the coming step: pulls her bow toward the anchor and down.</summary>
    internal DynamicsAction Hold()
    {
        if (!Anchored) return new(ship.Body, default, default, default, default, false);
        Vector3 hawse = HawseHole, to = Anchor - hawse, level = to with { Y = 0 };
        float away = MathF.Max(level.Length(), 0.01f), pull = chain.Pull(-to.Y, away);
        Vector3 force = level / away * pull - Vector3.UnitY * (chain.Weight * chain.Lifted(-to.Y, pull));
        return new(ship.Body, force, Vector3.Cross(hawse - ship.Pose.Translation, force), default, default, true);
    }

    /// <summary>The line the chain lies along, from the anchor over the bottom and up to the hawse.</summary>
    internal IEnumerable<Vector3> Lies(int links)
    {
        Vector3 hawse = HawseHole, to = hawse - Anchor, level = to with { Y = 0 };
        float away = MathF.Max(level.Length(), 0.01f), pull = chain.Pull(to.Y, away);
        for (int link = 0; link <= links; link++)
        {
            float along = away * link / links;
            yield return Anchor + level * (along / away) + Vector3.UnitY * chain.Rise(to.Y, away, pull, along);
        }
    }

    /// <summary>The wind on her side, hull and house, which stands a little abaft her middle.</summary>
    internal DynamicsAction Blow(Vector2 wind)
    {
        Vector3 air = new Vector3(wind.X, 0, wind.Y) - ship.Velocity, beam = Vector3.Normalize(Vector3.Cross(Vector3.UnitY, ship.Bow)), bow = Vector3.Normalize(ship.Bow with { Y = 0 });
        float across = Vector3.Dot(air, beam), along = Vector3.Dot(air, bow), half = 0.5f * AirDensity * new Vector2(across, along).Length();
        Vector3 push = beam * (half * across * SideArea) + bow * (half * along * EndArea);
        return new(ship.Body, push, Vector3.UnitY * (half * across * SideArea * AreaCentre), default, default, true);
    }
}
