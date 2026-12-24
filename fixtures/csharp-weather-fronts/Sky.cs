using System.Numerics;
using Rusty.Engine;

namespace CsharpWeatherFronts;

/// <summary>The light of an hour, and what falls about the camera: the rest of the weather is drawn by the Engine.</summary>
internal sealed class Sky
{
    private const ulong SunId = 1, FillId = 2;
    private const float SunRises = 6, HighestSun = 0.95f, ShadowRange = 2500, Sun = 3.4f, Fill = 0.3f, Night = 0.12f, LowSun = 0.32f, SouthOfWest = 0.5f;
    private static readonly Vector3 NoonColor = new(1, 0.95f, 0.88f), LowColor = new(1, 0.62f, 0.36f), NoonAir = new(0.56f, 0.70f, 0.90f), LowAir = new(0.60f, 0.52f, 0.50f), WetAir = new(0.46f, 0.49f, 0.53f);
    private const float ClearSight = 52_000, RainSight = 5_000, HardRain = 5;
    private const float CloudAltitude = 1400, CloudScale = 1700, CloudThickness = 1200, Wisps = 0.4f, Puddles = 0.35f, FoliageWind = 12, Gusts = 0.5f;
    private const uint Drops = 9_000;
    private const float DropFall = -10, FlakeFall = -1.4f, DropSize = 0.02f, FlakeSize = 0.035f, StreakSeconds = 0.045f, FallRadius = 20, FallHeight = 14, SnowFrom = 0.5f;

    private readonly IEngineContext engine;
    private readonly RenderResource noon, sunset;
    private readonly Light sun, fill;

    internal Sky(IEngineContext engine)
    {
        this.engine = engine;
        noon = engine.Graphics.OpenResource(new("noon.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sunset = engine.Graphics.OpenResource(new("sunset.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sun = engine.Graphics.CreateLight(SunAt(12));
        fill = engine.Graphics.CreateLight(FillAt(12));
        engine.CameraView.SetSkyLight(new(1));
        engine.CameraView.SetBloom(new(1, 0.2f));
        engine.CameraView.SetWetness(new(0, Puddles, 0));
    }

    /// <summary>The sky at an hour, for an eye in <paramref name="air"/>, <paramref name="pace"/> times as fast as the clock on the wall.</summary>
    internal void Show(double hours, float eyeHeight, WeatherAir air, double pace)
    {
        float low = Low(hours), rain = 1 - MathF.Exp(-air.Rain / HardRain);
        engine.CameraView.SetSkyBackgroundBlend(new(noon, sunset, low));
        engine.Graphics.UpdateLight(new(sun, SunAt(hours)));
        engine.Graphics.UpdateLight(new(fill, FillAt(hours)));
        bool under = eyeHeight < air.Base;
        Vector3 tone = Vector3.Lerp(Vector3.Lerp(NoonAir, LowAir, low), WetAir, 0.8f * MathF.Max(rain, 0.7f * air.Cover * air.Darkness)) * Daylight(hours);
        engine.CameraView.SetFog(new(FogMode.Exponential, new(tone.X, tone.Y, tone.Z, 1), 0, 0, 1 / float.Lerp(ClearSight, RainSight, under ? rain : 0)));
        engine.CameraView.SetAtmosphere(new(0, 1500, new(tone.X, tone.Y, tone.Z, 1), 8, 0.6f, 0.4f) { SunRadiance = 40 });
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.1f));
        // The clouds go as fast as the hours do.
        engine.CameraView.SetClouds(new(0, air.Wind * (float)Math.Max(pace, 1), CloudAltitude, CloudScale, Vector3.One, CloudThickness, CloudKind.Cumulus, 6) { Wisps = Wisps });
        bool snows = air.Snow > SnowFrom;
        engine.CameraView.SetPrecipitation(new(under ? (uint)(Drops * rain) : 0, snows ? PrecipitationShape.Flake : PrecipitationShape.Streak,
            new(air.Wind.X, snows ? FlakeFall : DropFall, air.Wind.Y), snows ? FlakeSize : DropSize, StreakSeconds, new(0.75f, 0.8f, 0.88f, snows ? 0.8f : 0.3f), false, FallRadius, FallHeight, 0));
        engine.CameraView.SetWind(new(air.Wind, air.Wind.LengthSquared() / (FoliageWind * FoliageWind), Gusts));
    }

    /// <summary>The sine of the sun's height.</summary>
    private static float Height(double hours) => HighestSun * MathF.Sin((float)((hours - SunRises) / 12 * Math.PI));
    private static float Low(double hours) => Land.Smooth(LowSun, 0.02f, Height(hours));
    private static float Daylight(double hours) => float.Lerp(Night, 1, Land.Smooth(-0.12f, 0.12f, Height(hours)));

    private static LightRequest SunAt(double hours)
    {
        float height = Height(hours), along = MathF.Cos((float)((hours - SunRises) / 12 * Math.PI));
        Vector3 toSun = Vector3.Normalize(new(along, MathF.Max(height, 0.03f), SouthOfWest));
        return new(SunId, false, 0, new LightDescriptor(LightKind.Directional, Vector3.Lerp(NoonColor, LowColor, Low(hours)), Sun * Land.Smooth(-0.02f, 0.16f, height), true, Vector3.Zero, -toSun, true, ShadowRange, 0, 0, 0,
            LightShadowIntent.Requested));
    }

    private static LightRequest FillAt(double hours) => new(FillId, false, 0, LightDescriptor.Hemisphere(NoonAir, NoonAir * 0.4f, Fill * Daylight(hours)));
}
