using System.Numerics;

namespace CsharpCity;

/// <summary>A walk down a street, across the market and along a lane, by where it is after so many seconds.</summary>
internal static class Stroll
{
    private const float Speed = 4, EyeHeight = 1.7f, LooksAhead = 9;
    private static readonly Vector2[] Way =
    [
        new(Town.StreetX(10), 150), new(Town.StreetX(10), 54), new(12, 40), new(3, 26), new(3.5f, -14), new(-6, -34),
        new(Town.StreetX(9), Town.LaneZ(1)), new(Town.StreetX(7), Town.LaneZ(1)), new(Town.StreetX(6), Town.LaneZ(1)), new(Town.StreetX(6), Town.LaneZ(0)),
    ];

    public static float Seconds { get; } = Length() / Speed;

    public static (Vector3 Eye, Vector3 Target) At(double seconds)
    {
        float along = (float)Math.Min(seconds, Seconds) * Speed;
        Vector2 eye = Along(along), ahead = Along(along + LooksAhead);
        return (new(eye.X, EyeHeight, eye.Y), new(ahead.X, EyeHeight + 0.4f, ahead.Y));
    }

    private static float Length() => Way.Zip(Way.Skip(1), Vector2.Distance).Sum();

    private static Vector2 Along(float metres)
    {
        for (int leg = 1; leg < Way.Length; leg++)
        {
            float length = Vector2.Distance(Way[leg - 1], Way[leg]);
            if (metres <= length) return Vector2.Lerp(Way[leg - 1], Way[leg], metres / length);
            metres -= length;
        }
        // Past the end it goes on the way it went, so that the last look has something ahead.
        return Way[^1] + Vector2.Normalize(Way[^1] - Way[^2]) * metres;
    }
}
