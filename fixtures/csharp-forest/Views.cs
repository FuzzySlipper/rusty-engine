using System.Numerics;

namespace CsharpForest;

/// <summary>Where the camera stands and what it looks at.</summary>
internal readonly record struct Sight(Vector3 Eye, Vector3 Target);

/// <summary>
/// The fixed views and the camera's routes. A route is a function of its time alone, so two ways of
/// drawing the trees are seen from the same places at the same times.
/// </summary>
internal static class Views
{
    private const double EyeHeight = 1.7;

    internal static readonly Dictionary<string, Sight> Fixed = new()
    {
        // The hillside across the meadow.
        ["hillside"] = new(Land.Point(0, 262, 9), Land.Point(0, -170, 14)),
        // Among the trees.
        ["stand"] = new(Land.Point(20, 120, EyeHeight), Land.Point(-14, 60, 5)),
        // Part way up, looking up at crowns against the sky.
        ["below"] = new(Land.Point(60, -20, EyeHeight), Land.Point(75, -190, 26)),
        // From the hilltop, over canopy to the ranges.
        ["over"] = new(Land.Point(-60, -330, 48), Land.Point(500, 900, 0)),
        // The edge of the woods on the meadow.
        ["edge"] = new(Land.Point(-30, 232, EyeHeight), Land.Point(60, 160, 6)),
        // A glade ringed by birches.
        ["glade"] = new(Land.Point(-198, 86, EyeHeight), Land.Point(-182, 132, 8)),
    };

    internal static readonly string[] Routes = ["pan", "walk", "fly", "turn", "approach"];

    internal static Sight Along(string route, double seconds)
    {
        switch (route)
        {
            // Along the meadow, facing the hillside: the trees slide past at every distance.
            case "pan":
            {
                double x = -180 + (6 * seconds);
                return new(Land.Point(x, 262, 7), Land.Point(x + 60, -170, 14));
            }

            // Uphill through the woods.
            case "walk":
            {
                double z = 150 - (1.8 * seconds), x = 18 + (6 * Math.Sin(z / 23));
                return new(Land.Point(x, z, EyeHeight), Land.Point(18 + (6 * Math.Sin((z - 12) / 23)), z - 12, 3));
            }

            // Low over the canopy: trees pass through every level.
            case "fly":
            {
                double x = -500 + (22 * seconds), z = 180 - (9 * seconds);
                return new(Land.Point(x, z, 42), Land.Point(x + 160, z - 66, 6));
            }

            // Turning on the spot.
            case "turn":
            {
                double heading = seconds * Math.PI / 9;
                return new(Land.Point(0, 262, 9), Land.Point(300 * Math.Sin(heading), 262 - (300 * Math.Cos(heading)), 12));
            }

            // Toward one part of the hillside from far off.
            default:
            {
                double z = 900 - (18 * seconds);
                return new(Land.Point(-40, z, 16), Land.Point(-40, z - 200, 16));
            }
        }
    }

    /// <summary>Round a point of the comparison plot, metres aside of its middle and above the ground: degrees of azimuth and elevation, and metres away.</summary>
    internal static Sight Round(Vector3 about, double azimuth, double elevation, double away)
    {
        (double sine, double cosine) = Math.SinCos(azimuth * Math.PI / 180);
        (double rise, double level) = Math.SinCos(elevation * Math.PI / 180);
        Vector3 middle = Land.Point(Land.PlotX + about.X, Land.PlotZ + about.Z, about.Y);
        return new(middle + (new Vector3((float)(sine * level), (float)rise, (float)(cosine * level)) * (float)away), middle);
    }
}
