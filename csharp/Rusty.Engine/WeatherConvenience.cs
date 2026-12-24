using System;
using System.Collections.Generic;
using System.Linq;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>A front with its own points: where its centre is at <paramref name="BornHours"/> and every <paramref name="StepHours"/> after.</summary>
/// <param name="Radius">Metres.</param>
/// <param name="Core">The share of the radius it is at full strength in.</param>
public sealed record WeatherTrack(WeatherBrings Brings, float Radius, float Core, double BornHours, double StepHours, ReadOnlyMemory<WeatherPoint> Points);

public readonly partial record struct WeatherFair
{
    /// <summary>A mild day: a few heaped clouds over a kilometre up, a light wind toward +x, 15 degrees at the world's zero, and fog in the valleys after a clear night. Use <c>with</c> for another.</summary>
    public static WeatherFair Mild => new(Cover: 0.3f, Kind: 1, Base: 1400, Top: 2600, High: 0.2f, Wind: new Vector2(3, 0), Temperature: 15, ValleyFog: 1);
}

public static class WeatherConvenience
{
    /// <summary>All the fronts there are, in place of those before: each that touches the parts of the world drawn or asked about at the hour of interest or in the 16 hours before it, which the ground is still wet from.</summary>
    public static void SetFronts(this IWeatherService weather, IReadOnlyCollection<WeatherTrack> tracks) =>
        weather.SetFronts(new WeatherFrontsRequest(
            tracks.Select(track => new WeatherFront(track.Brings, track.Radius, track.Core, track.BornHours, track.StepHours, (uint)track.Points.Length)).ToArray(),
            tracks.SelectMany(track => track.Points.ToArray()).ToArray()));

    /// <summary>What the weather is at one place (world x, z) and hour of the clock the fronts are laid down by.</summary>
    public static WeatherAir Ask(this IWeatherService weather, double x, double z, double hours) =>
        weather.Ask(new WeatherAskRequest(new[] { new WeatherPlace(x, z) }, hours)).Span[0];

    /// <summary>Draws the weather over the world of <paramref name="session"/>, or over the scene as it stands, with its ground fog in <paramref name="fogColor"/> (linear) while the scene has no distance fog.</summary>
    public static void Show(this IWeatherService weather, SpatialSession? session, Vector3 fogColor) =>
        weather.SetDrawing(new WeatherDrawing(true, new OptionalSpatialSession(session), fogColor));

    /// <summary>Gives the scene its own cloud layer and wetness back. The weather still answers.</summary>
    public static void Hide(this IWeatherService weather) => weather.SetDrawing(default);
}
