using System.Numerics;
using Rusty.Engine;

namespace CsharpWeatherFronts;

/// <summary>The fronts of the world, by the clock: every day a belt of rain comes over from the west, each day's its own.</summary>
internal static class Fronts
{
    private const double Day = 24;
    private const float Speed = 11_000, Northward = 0.08f, Radius = 13_000, Core = 0.55f, Comes = 13, Lives = 14, Grows = 3;
    private const int Hours = (int)(2 * Lives);

    /// <summary>All that touch the land on the day of <paramref name="hours"/> or have wetted it before.</summary>
    internal static WeatherTrack[] About(double hours)
    {
        double day = Math.Floor(hours / Day);
        return [Of(day - 1), Of(day), Of(day + 1)];
    }

    /// <summary>Where the middle of the day's belt is.</summary>
    internal static Vector2 Middle(double hours)
    {
        double day = Math.Floor(hours / Day);
        (float late, float north) = Off(day);
        float off = (float)(hours - (day * Day + Comes + late)) * Speed;
        return new(off, north + off * Northward);
    }

    /// <summary>How many hours after its usual time a day's belt comes, and how far north. The first day's is the show's.</summary>
    private static (float Late, float North) Off(double day) =>
        day == 0 ? (0, 0) : (3 * Land.Noise((float)day * 1.3f, 9.5f, 1), 6_000 * Land.Noise((float)day * 1.1f, 4.5f, 1));

    private static WeatherTrack Of(double day)
    {
        float strong = day == 0 ? 1 : 0.55f + 0.45f * Land.Noise((float)day * 1.7f, 0.5f, 1);
        (float late, float north) = Off(day);
        double born = day * Day + Comes + late - Lives;
        WeatherPoint[] points = Enumerable.Range(0, Hours + 1).Select(hour =>
        {
            float off = hour - Lives;
            return new WeatherPoint(off * Speed, north + off * Speed * Northward, strong * float.Clamp((Lives - MathF.Abs(off)) / Grows, 0, 1));
        }).ToArray();
        return new(new(Cover: 0.96f, Kind: 0.5f, Base: 1100, Top: 4800, Darkness: 0.55f, High: 0.7f, Rain: 4, Fog: 0, FogHeight: 0, Gust: 6, Warmth: -4), Radius, Core, born, 1, points);
    }
}
