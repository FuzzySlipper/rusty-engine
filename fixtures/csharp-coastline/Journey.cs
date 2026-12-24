using System.Numerics;
using CsharpVoyage;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>
/// The whole trip with no cut: at the wheel in a storm, down in the hold, on the bow as she comes into the
/// lee, over the side at anchor, up through the surf, a stripped tree felled into the sea and followed until
/// it meets the hull, and through the woods to the bluff that looks back on it all. It does with the ship,
/// the weather and the watcher only what hands could, and goes on when each thing is done rather than by
/// the clock.
/// </summary>
internal sealed class Journey(Product trip)
{
    internal static readonly Berth Start = new(new(-318, -640), 0.72f);
    internal const float StartSpeed = 4.4f, StartDay = 0.35f, StartStorm = 1, LowSun = 0.84f;
    internal static readonly Vector2 StormWind = Vector2.Normalize(new(0.6f, 0.8f)) * 17, LandWind = Vector2.Normalize(new(-0.5f, -0.87f)) * 10;
    /// <summary>Water enough under her all round her chain, blown in or out.</summary>
    internal static readonly Vector2 Anchorage = new(-3, 78);
    internal static readonly Vector2[] Track = [new(-128, -418), new(-66, -250), new(-22, -70), Anchorage];
    private static readonly Vector2 AxeStands = new(1.5f, 134), Strand = new(6, 121.5f);
    /// <summary>
    /// Which way the snag is pushed: aslant to the water. It rolls about its thin end and comes to rest with its
    /// thick end down the slope, so felled along the shore it would only turn and stay on the beach.
    /// </summary>
    private static readonly Vector2 Seaward = new(0.64f, -0.77f);
    private const float LongestDrift = 90, DiveClear = 11;

    private IEnumerator<string>? steps;
    private float seconds;

    internal string Leg { get; private set; } = "";
    internal float Seconds { get; private set; }
    internal bool Runs => steps is not null;

    internal void Begin()
    {
        (steps, Seconds, Leg) = (Legs().GetEnumerator(), 0, "");
    }

    internal void End() => (steps, Leg) = (null, "");

    /// <summary>One step of it.</summary>
    internal void Step(float step)
    {
        if (steps is null) return;
        seconds = step;
        Seconds += step;
        if (steps.MoveNext()) Leg = steps.Current;
        else End();
    }

    private Watcher Eyes => trip.Watcher;
    private Coaster Ship => trip.Ship;

    private IEnumerable<string> Legs()
    {
        trip.Helm.Sail(1, Track);
        const string storm = "running before the storm";
        foreach (string leg in For(26, storm, () => Look(Ship.Aboard(new(1.5f, 1.5f, 40)), 1.2f))) yield return leg;
        foreach (string leg in GoTo(Gangway.HatchFore, storm)) yield return leg;

        const string hold = "in the hold";
        foreach (string leg in GoTo(Gangway.HoldFloor, hold)) yield return leg;
        foreach (string leg in GoTo(Gangway.HoldMiddle, hold, () => Ship.Aboard(new(0.6f, -0.9f, -6)))) yield return leg;
        foreach (string leg in GoTo(Gangway.HoldAft, hold, () => Ship.LanternFlame)) yield return leg;
        foreach (string leg in For(9, hold, () => Look(Ship.LanternFlame, 1.4f))) yield return leg;
        foreach (string leg in GoTo(Gangway.HoldFloor, hold, () => Ship.Aboard(new(0.2f, 3.5f, 4.8f)))) yield return leg;

        const string lee = "into the lee of the headland";
        foreach (string leg in GoTo(Gangway.BowRail, lee, () => trip.Tower.LampAt)) yield return leg;
        foreach (string leg in Until(() => Ship.Pose.Translation.Z > Land.Tower.Y + 40, 60, lee, () => Look(trip.Tower.LampAt - Vector3.UnitY * 8, 1.6f))) yield return leg;
        trip.Weather.Head(LowSun, 0.12f, LandWind);
        foreach (string leg in Until(() => Ship.Pose.Translation.Z > -40, 90, lee, () => Look(Land.Point(new(-60, 190), 12), 2.6f))) yield return leg;

        const string anchor = "to anchor in the cove";
        foreach (string leg in GoTo(Gangway.PortRail, anchor, () => Land.Point(new(20, 150), 4))) yield return leg;
        foreach (string leg in Until(() => trip.Helm.Anchored, 90, anchor, () => Look(Land.Point(new(8, 134), 5), 1.6f))) yield return leg;
        foreach (string leg in For(5, anchor, () => Look(trip.Helm.Anchor with { Y = -0.5f }, 1.1f))) yield return leg;

        const string surf = "ashore through the surf";
        Eyes.GoOver(Ship);
        foreach (string leg in For(1.7f, surf, () => { Look(Eyes.Eye + new Vector3(2, -3, 4), 0.7f); Eyes.Step(default, 0, false, trip.Ocean, seconds); })) yield return leg;
        // Down past the hull, then up under the waves to where feet find the bottom.
        Vector2 clear = Off(Ship.Aboard(new(CoasterLook.Beam / 2 + DiveClear, 0, 3)));
        foreach (string leg in Until(() => Eyes.WalkTo(clear, 1, -0.45f, trip.Ocean, seconds), 9, surf, () => Look(Land.Point(clear, 2), 1.1f))) yield return leg;
        foreach (string leg in For(6, surf, () => { Look(Ship.Aboard(new(0, 0.3f, 1)), 1.6f); Eyes.Step(default, -0.15f, false, trip.Ocean, seconds); })) yield return leg;
        Vector2 landing = Land.Path[0];
        foreach (string leg in Until(() => Eyes.WalkTo(landing, 1, trip.Depth(Eyes.Eye) > 1.1f ? 0.35f : 0, trip.Ocean, seconds), 90, surf,
            () => Look(Land.Point(landing, 1.2f), 1.6f))) yield return leg;

        const string tree = "a tree for the sea";
        foreach (string leg in Until(() => Eyes.WalkTo(AxeStands, 0.8f, 0, trip.Ocean, seconds), 30, tree, () => Look(Land.Point(Foot(Land.Snags[0]), 5), 1.2f))) yield return leg;
        foreach (string leg in For(1.6f, tree, () => Look(Land.Point(Foot(Land.Snags[0]), 4), 1))) yield return leg;
        trip.Fell(Foot(Land.Snags[0]), 1, Seaward);
        foreach (string leg in Until(() => trip.Timber.Last is { Water.SubmergedFraction: > 0.4f }, 25, tree, () => { WatchLog(0.9f); Stand(); })) yield return leg;
        // Down after it to the water's edge, to see where it goes.
        const string adrift = "adrift";
        foreach (string leg in Until(() => Eyes.WalkTo(Strand, 0.45f, 0, trip.Ocean, seconds), 30, adrift, () => WatchLog(1.2f))) yield return leg;
        Eyes.Peer = 0.55f;
        foreach (string leg in Until(() => trip.LogMeetsHull, LongestDrift, adrift, () => { WatchLog(1.4f); Stand(); })) yield return leg;
        foreach (string leg in For(9, adrift, () => { WatchLog(1.4f); Stand(); })) yield return leg;
        Eyes.Peer = 1;

        const string woods = "up through the woods";
        for (int mark = 2; mark < Land.Path.Length; mark++)
        {
            // The sun goes down as they come out on the bluff.
            if (mark == Land.Path.Length - 2) trip.Weather.Head(1, 0.12f, LandWind);
            Vector2 to = Land.Path[mark], beyond = Land.Path[Math.Min(mark + 1, Land.Path.Length - 1)];
            foreach (string leg in Until(() => Eyes.WalkTo(to, 1, 0, trip.Ocean, seconds), 60, woods, () =>
            {
                float near = Land.Smooth(16, 3, Vector2.Distance(to, new(Eyes.Eye.X, Eyes.Eye.Z)));
                Look(Land.Point(Vector2.Lerp(to, beyond, near), 2.2f + 0.8f * near), 1.5f);
            })) yield return leg;
        }

        const string bluff = "back over the cove";
        foreach (string leg in For(8, bluff, () => { Look(Ship.Pose.Translation + new Vector3(12, 0, -14), 2.2f); Stand(); })) yield return leg;
        Eyes.Peer = 0.42f;
        foreach (string leg in For(9, bluff, () => { WatchLog(1.6f); Stand(); })) yield return leg;
        Eyes.Peer = 1;
        foreach (string leg in For(9, bluff, () => { Look(trip.Tower.LampAt, 3); Stand(); })) yield return leg;
        yield return "";
    }

    private void Stand() => Eyes.Step(default, 0, false, trip.Ocean, seconds);
    private void Look(Vector3 at, float ease) => Eyes.LookAt(at, Ship, seconds, ease);
    /// <summary>Follows the log, and the cut tree until it goes.</summary>
    private void WatchLog(float ease) => Look(trip.Timber.Last?.Transform.Translation ?? Land.Point(Foot(Land.Snags[0]), 4), ease);
    private static Vector2 Off(Vector3 at) => new(at.X, at.Z);
    private static Vector2 Foot(Standing tree) => new(tree.X, tree.Z);

    private IEnumerable<string> For(float length, string leg, Action does)
    {
        for (float left = length; left > 0; left -= seconds)
        {
            does();
            yield return leg;
        }
    }

    private IEnumerable<string> Until(Func<bool> done, float most, string leg, Action does)
    {
        for (float left = most; left > 0 && !done(); left -= seconds)
        {
            does();
            yield return leg;
        }
    }

    /// <summary>Goes to a place aboard, looking where they go or at something else.</summary>
    private IEnumerable<string> GoTo(int place, string leg, Func<Vector3>? at = null)
    {
        while (!Eyes.GoTo(place, seconds))
        {
            Look(at?.Invoke() ?? Ship.Aboard(Vector3.Lerp(Gangway.Places[Gangway.Next(Eyes.Stands, place)], Gangway.Places[place], 0.5f)), 0.9f);
            yield return leg;
        }
    }
}
