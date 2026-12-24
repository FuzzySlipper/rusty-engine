using System.Numerics;
using CsharpVoyage;

namespace CsharpCoastline;

/// <summary>Places about the ship to walk to: by the open deck, through the wheelhouse door and down the ladder.</summary>
public enum Place { Helm, DoorInside, DoorOutside, SideAft, SideMiddle, Rail, HatchCorner, HatchHead, Mast, Bow, HoldFoot, HoldMiddle, HoldAft }

/// <summary>Takes someone aboard from place to place on their own feet, straight ways between the places in turn.</summary>
internal sealed class Gangway(Watcher who, Coaster ship)
{
    private const float Pace = 0.6f, Arrives = 0.25f, Floor = -2;
    private static readonly Vector3[] Places =
    [
        On(0, -10.2f), On(1.2f, -11.25f), On(2.5f, -11.25f), On(2.6f, -8), On(2.75f, -4), On(2.7f, 3.4f),
        On(2, 6.7f), On(0, 6.6f), On(0.9f, 7.9f), On(0.95f, 10.5f),
        new(0, Floor, 4.6f), new(-0.6f, Floor, 1.2f), new(-0.9f, Floor, -3.2f),
    ];
    private static readonly (Place From, Place To)[] Ways =
    [
        (Place.Helm, Place.DoorInside), (Place.DoorInside, Place.DoorOutside), (Place.DoorOutside, Place.SideAft), (Place.SideAft, Place.SideMiddle), (Place.SideMiddle, Place.Rail),
        (Place.Rail, Place.HatchCorner), (Place.HatchCorner, Place.HatchHead), (Place.HatchCorner, Place.Mast), (Place.HatchHead, Place.Mast), (Place.Mast, Place.Bow),
        (Place.HatchHead, Place.HoldFoot), (Place.HoldFoot, Place.HoldMiddle), (Place.HoldMiddle, Place.HoldAft),
    ];
    private Ladder Down => new(ship.Body, CoasterLook.HoldWay);
    private Place at = Place.Helm;

    /// <summary>Where a place is now.</summary>
    internal Vector3 Of(Place place) => ship.Aboard(Places[(int)place]);

    /// <summary>The place whoever is aboard is nearest to.</summary>
    internal Place Nearest()
    {
        Vector3 feet = ship.Within(who.Feet);
        return Enum.GetValues<Place>().MinBy(place => Vector3.Distance(Places[(int)place], feet));
    }

    /// <summary>Begins from where they are.</summary>
    internal void Begin() => at = Nearest();

    /// <summary>The next place on the way to one.</summary>
    internal Place Next(Place to)
    {
        Dictionary<Place, Place> before = new() { [to] = to };
        Queue<Place> ahead = new([to]);
        while (ahead.TryDequeue(out Place place))
            foreach ((Place from, Place other) in Ways)
            {
                if (from != place && other != place) continue;
                Place beside = from == place ? other : from;
                if (before.TryAdd(beside, place)) ahead.Enqueue(beside);
            }
        return before[at];
    }

    /// <summary>Goes on toward a place. True once there.</summary>
    internal bool GoTo(Place place)
    {
        Place next = Next(place);
        bool there = (at, next) switch
        {
            (Place.HatchHead, Place.HoldFoot) => Climb(-1),
            (Place.HoldFoot, Place.HatchHead) => Climb(1),
            _ => Walk(next),
        };
        if (there) (at, climbing) = (next, false);
        return there && next == place;
    }

    private bool climbing;

    private bool Climb(float way)
    {
        if (climbing && !who.Climbs) return true;
        climbing = who.Climbs || who.TakeHold([Down]);
        if (climbing) who.Go(default, way, false);
        // Not within reach of it yet, or knocked off.
        else Walk(at);
        return false;
    }

    private bool Walk(Place to)
    {
        Vector3 place = Of(to);
        return who.WalkTo(new(place.X, place.Z), Pace, near: Arrives);
    }

    private static Vector3 On(float x, float z) => new(x, CoasterLook.DeckHeight, z);
}
