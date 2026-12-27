using System.Numerics;
using Rusty.Engine;

namespace CsharpWeatherFronts;

/// <summary>Lightning in the belt of rain: one light within its clouds, for a fraction of a second every few.</summary>
internal sealed class Lightning(IEngineContext engine)
{
    private const uint Id = 1;
    /// <summary>A strike lasts so long, in seconds, and comes this often on average.</summary>
    private const double Lasts = 0.25, Every = 3;
    private const float Reach = 4_000, Across = 7_000, Along = 9_000, StormRain = 2.5f;
    /// <summary>How bright each part of a strike is.</summary>
    private static readonly float[] Flicker = [1, 0.35f, 0.8f, 0.15f, 0.5f, 0.2f];
    private static readonly Vector3 Color = new(5, 5.8f, 7.5f);

    private double until, struck = double.PositiveInfinity;
    private Vector2 at;
    private int strikes;
    private bool lit;

    internal void Update(double hours, double seconds)
    {
        until -= seconds;
        struck += seconds;
        if (until <= 0)
        {
            Vector2 near = Fronts.Middle(hours) + new Vector2(Across * Land.Noise(strikes * 1.7f, 2.5f, 1), Along * Land.Noise(strikes * 1.3f, 7.5f, 1));
            if (engine.Weather.Ask(near.X, near.Y, hours).Rain > StormRain) Strike(near);
            until = Every * (1 + 0.8 * Land.Noise(strikes * 2.3f, 4.5f, 1));
            strikes++;
        }
        bool now = struck < Lasts;
        if (now) engine.CameraView.SetCloudLight(new(Id, at, Reach, Color * Flicker[(int)(struck / Lasts * Flicker.Length)]));
        else if (lit) engine.CameraView.RemoveCloudLight(new(Id));
        lit = now;
    }

    /// <summary>A strike in the cloud over <paramref name="near"/>.</summary>
    internal void Strike(Vector2 near) => (at, struck) = (near, 0);
}
