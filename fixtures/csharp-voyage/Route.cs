using System.Numerics;
using Rusty.Engine;

namespace CsharpVoyage;

/// <summary>Where the voyage is watched from.</summary>
public enum View
{
    /// <summary>Behind the wheel, looking where the helmsman looks.</summary>
    Helm,
    /// <summary>Astern and above, turning with the look.</summary>
    Chase,
    Bow,
    /// <summary>Low in the hold, among the cargo.</summary>
    Hold,
    /// <summary>On the hatch, looking aft at the wheelhouse.</summary>
    Deck,
    /// <summary>From the beach as the ship leaves.</summary>
    Shore,
    /// <summary>Going round the ship.</summary>
    Circle,
    /// <summary>Beside it, sinking through the surface.</summary>
    Waterline,
    /// <summary>Under it, looking up.</summary>
    Under,
}

/// <summary>
/// One stretch of a route. The day and the weather move to its end's as it runs; the sea is told of its
/// wind as the stretch begins and takes as long to answer.
/// </summary>
internal sealed record Leg(string Name, float Seconds, View View, float Day, float Storm, float Throttle, Vector2 Toward)
{
    public OceanPreset? Sea { get; init; }
    public float SeaSeconds { get; init; }
}

/// <summary>A voyage that plays the same way each time: where the ship starts, and what follows.</summary>
internal sealed record Route(string Name, Berth Start, float StartSpeed, OceanPreset Sea, float Day, float Storm, Leg[] Legs)
{
    /// <summary>From the calm behind the headlands to a noon swell, and into a storm as the sun goes down.</summary>
    public static readonly Route Passage = new("passage", new(new(2, 232), MathF.PI), 1.5f, OceanPreset.OpenSwell, 0, 0,
    [
        new("the cove", 20, View.Shore, 0, 0, 0.8f, new(0, -2000)),
        new("out through the channel", 26, View.Helm, 0, 0.05f, 1, new(0, -2000)),
        new("the open sea at noon", 24, View.Circle, 0.05f, 0.1f, 1, new(0, -2000)),
        new("the first swells under the bow", 18, View.Bow, 0.2f, 0.15f, 1, new(0, -2000)) { Sea = OceanPreset.RoughSea, SeaSeconds = 55 },
        new("the wind gets up", 26, View.Chase, 0.75f, 0.6f, 0.9f, new(-900, -2200)),
        new("the storm at sunset", 26, View.Circle, 1, 0.85f, 0.75f, new(-900, -2200)),
        new("at the wheel", 22, View.Helm, 1, 1, 0.75f, new(-900, -2200)),
    ]);

    /// <summary>One ship in a rough sea from every side: outside, aboard, in its hold, through the waterline, and below.</summary>
    public static readonly Route Ship = new("ship", new(new(-160, -620), MathF.PI * 1.1f), 4, OceanPreset.RoughSea, 0.45f, 0.35f,
    [
        new("round the ship", 24, View.Circle, 0.45f, 0.35f, 0.7f, new(-1400, -2600)),
        new("on deck", 16, View.Deck, 0.5f, 0.4f, 0.7f, new(-1400, -2600)),
        new("in the hold", 26, View.Hold, 0.55f, 0.4f, 0.7f, new(-1400, -2600)),
        new("through the waterline", 24, View.Waterline, 0.6f, 0.4f, 0.7f, new(-1400, -2600)),
        new("under the keel", 20, View.Under, 0.6f, 0.4f, 0.7f, new(-1400, -2600)),
    ]);

    public float Seconds => Legs.Sum(leg => leg.Seconds);

    /// <summary>The leg at a time since the start, how far into it that is, and what the day and the weather have come to.</summary>
    public (Leg Leg, int Index, float Into, float Day, float Storm)? At(float seconds)
    {
        (float day, float storm) = (Day, Storm);
        for (int index = 0; index < Legs.Length; index++)
        {
            Leg leg = Legs[index];
            if (seconds < leg.Seconds)
            {
                float share = seconds / leg.Seconds;
                return (leg, index, seconds, float.Lerp(day, leg.Day, share), float.Lerp(storm, leg.Storm, share));
            }
            seconds -= leg.Seconds;
            (day, storm) = (leg.Day, leg.Storm);
        }
        return null;
    }
}
