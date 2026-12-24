using System.Numerics;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>
/// The one weather over everything: the hour from noon (0) to sunset (1), how much of a storm there is, and
/// a wind in metres a second that raises the sea, drives the clouds and the rain, bends the trees and flags
/// and pushes what floats. All of it moves toward what it is told at the pace weather keeps.
/// </summary>
internal sealed class Weather
{
    private const ulong SunId = 1, OverheadId = 2, FillId = 3;
    private const float StormPace = 0.022f, DayPace = 0.012f, SpeedPace = 0.2f, TurnPace = 0.035f;
    private static readonly Vector3 NoonToSun = Vector3.Normalize(new(0.38f, 0.80f, -0.46f)), SunsetToSun = Vector3.Normalize(new(-0.62f, 0.185f, -0.76f));
    private static readonly Vector3 NoonColor = new(1, 0.95f, 0.87f), SunsetColor = new(1, 0.60f, 0.32f);
    private const float NoonIntensity = 3.3f, SunsetIntensity = 2.6f, StormShare = 0.3f, ShadowRange = 260;
    private const float FairCover = 0.30f, StormCover = 0.88f, CloudAltitude = 1100, CloudScale = 620, CloudThickness = 900, CloudPace = 0.9f, FairWisps = 0.45f;
    /// <summary>The storm itself: it stands this far off over the sea in fair weather and overhead when the weather is all storm, and it is this large.</summary>
    private const uint SquallId = 1;
    private const float SquallOff = 22_000, SquallRadius = 9_000, SquallThickness = 8_500, SquallCover = 0.95f, SquallDark = 0.55f, SquallRain = 0.85f, SquallBuilds = 4;
    private const float FairSight = 24_000, StormSight = 2_400;
    private static readonly Vector3 NoonAir = new(0.60f, 0.74f, 0.93f), SunsetAir = new(0.72f, 0.42f, 0.27f), StormGrey = new(0.30f, 0.32f, 0.35f);
    private const float NoonGreying = 0.8f, SunsetGreying = 0.3f, NoonExposure = 1.15f, SunsetExposure = 1.45f;
    /// <summary>The eye opens in a wood or a hold, and leaves a storm as dark as it is: the brightness it aims at is the open cove's.</summary>
    private const float EyeSpeed = 0.9f, EyeLeast = 0.9f, EyeMost = 4, EyeAimsAt = 0.05f;
    private const uint Drops = 42_000;
    private const float RainBegins = 0.5f, RainSize = 0.022f, RainStreak = 0.045f, RainRadius = 18, RainHeight = 12, RainFall = -11, RainLean = 0.55f;
    private const float OverheadReach = 40, OverheadLight = 0.02f;
    /// <summary>What finds its way in under a roof or a crown from the side, off the sea and the ground.</summary>
    private const float FillLight = 0.45f, FillUnderStorm = 0.7f;
    private static readonly Vector3 GroundBounce = new(0.62f, 0.52f, 0.40f);
    /// <summary>A wind presses with the square of its speed: this one, in metres a second, bends foliage by what its materials say.</summary>
    private const float FoliageWind = 10, Gusts = 0.5f;
    private const float MistDensity = 0.0028f, StormMist = 0.004f, MistHeight = 45, MistReach = 220, MistForward = 0.72f;
    // The sea is told of a wind that has turned or freshened by this much, and takes this long to answer.
    private const float ToldTurn = 0.2f, ToldSpeed = 1.5f, SeaSeconds = 24;
    private const float StormFetch = 140_000, LandFetch = 6_000, SwellPeriod = 10.5f, StormSwell = 1.6f, FairSwell = 0.9f, Chop = 1;
    private static readonly Vector2 SwellToward = Vector2.Normalize(new(0.55f, 0.83f));

    private readonly IEngineContext engine;
    private readonly RenderResource noon, sunset;
    private readonly Light sun, overhead, fill;
    private float heading, headingTo, speed, speedTo, stormTo, dayTo;
    private (float Heading, float Speed) told;

    internal Weather(IEngineContext engine, float day, float storm, Vector2 wind)
    {
        this.engine = engine;
        noon = engine.Graphics.OpenResource(new("noon.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sunset = engine.Graphics.OpenResource(new("sunset.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        Set(day, storm, wind);
        sun = engine.Graphics.CreateLight(Sun());
        overhead = engine.Graphics.CreateLight(Overhead(Vector3.Zero));
        fill = engine.Graphics.CreateLight(Fill());
        engine.CameraView.SetSkyLight(new(1));
        engine.CameraView.SetBloom(new(1, 0.35f));
        // Eyes open under the trees and in the hold.
        engine.CameraView.SetAutoExposure(new(true, EyeSpeed, EyeLeast, EyeMost, EyeAimsAt));
    }

    internal float Day { get; private set; }
    internal float Storm { get; private set; }
    internal Vector2 Wind => new Vector2(MathF.Sin(heading), MathF.Cos(heading)) * speed;
    internal bool Rains { get; set; } = true;
    internal bool Clouds { get; set; } = true;
    internal bool Mist { get; set; } = true;
    internal bool Shadows { get; set; } = true;

    /// <summary>The weather at once, for a start.</summary>
    internal void Set(float day, float storm, Vector2 wind)
    {
        Head(day, storm, wind);
        (Day, Storm, heading, speed) = (dayTo, stormTo, headingTo, speedTo);
    }

    /// <summary>Where the weather is going.</summary>
    internal void Head(float day, float storm, Vector2 wind) =>
        (dayTo, stormTo, headingTo, speedTo) = (day, storm, MathF.Atan2(wind.X, wind.Y), wind.Length());

    /// <summary>What raises the sea now.</summary>
    internal OceanConditions Sea => new(0, Wind, float.Lerp(LandFetch, StormFetch, Storm), float.Lerp(FairSwell, StormSwell, Storm), SwellPeriod, SwellToward, Chop);

    internal void Step(float seconds, Ocean ocean)
    {
        Day = Toward(Day, dayTo, DayPace * seconds);
        Storm = Toward(Storm, stormTo, StormPace * seconds);
        speed = Toward(speed, speedTo, SpeedPace * seconds);
        float off = MathF.IEEERemainder(headingTo - heading, MathF.Tau);
        heading += float.Clamp(off, -TurnPace * seconds, TurnPace * seconds);
        if (MathF.Abs(MathF.IEEERemainder(heading - told.Heading, MathF.Tau)) > ToldTurn || MathF.Abs(speed - told.Speed) > ToldSpeed) Tell(ocean, SeaSeconds);
    }

    internal void Tell(Ocean ocean, float seconds)
    {
        told = (heading, speed);
        engine.Ocean.SetConditions(ocean, Sea, seconds);
    }

    /// <summary>Lights the scene about whoever looks.</summary>
    internal void Show(Vector3 eye)
    {
        (float day, float storm, Vector2 wind) = (Day, Storm, Wind);
        engine.CameraView.SetSkyBackgroundBlend(new(noon, sunset, day));
        engine.Graphics.UpdateLight(new(sun, Sun()));
        engine.Graphics.UpdateLight(new(overhead, Overhead(eye)));
        engine.Graphics.UpdateLight(new(fill, Fill()));
        Vector3 air = Vector3.Lerp(Vector3.Lerp(NoonAir, SunsetAir, day), StormGrey * float.Lerp(1, 0.55f, day), float.Lerp(NoonGreying, SunsetGreying, day) * storm);
        engine.CameraView.SetFog(new(FogMode.Exponential, new(air.X, air.Y, air.Z, 1), 0, 0, 1 / (FairSight * MathF.Pow(StormSight / FairSight, storm))));
        Vector3 haze = Vector3.Lerp(NoonAir, SunsetColor, day) * float.Lerp(1, 0.6f, storm);
        engine.CameraView.SetAtmosphere(new(0, 220, new(haze.X, haze.Y, haze.Z, 1), 9, 0.65f, 0.4f) { SunRadiance = 55 });
        engine.CameraView.SetVolumetricFog(new(Mist ? float.Lerp(MistDensity, StormMist, storm) : 0, new(0.92f, 0.93f, 0.95f), MistForward, 0, MistHeight, MistReach, 1));
        engine.CameraView.SetClouds(new(Clouds ? float.Lerp(FairCover, StormCover, storm) : 0, wind * CloudPace, CloudAltitude, CloudScale,
            Vector3.One * float.Lerp(1, 0.42f, storm), CloudThickness, CloudKind.Cumulus, 6) { Wisps = FairWisps });
        Squall(storm, wind);
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, float.Lerp(NoonExposure, SunsetExposure, day)));
        float rain = Rains ? float.Clamp((storm - RainBegins) / (1 - RainBegins), 0, 1) : 0, drop = float.Lerp(1, 0.4f, day);
        engine.CameraView.SetPrecipitation(new((uint)(Drops * rain), PrecipitationShape.Streak, new(wind.X * RainLean, RainFall, wind.Y * RainLean),
            RainSize, RainStreak, new(0.8f * drop, 0.85f * drop, 0.95f * drop, 0.35f), false, RainRadius, RainHeight, 0));
        engine.CameraView.SetWetness(new(0.85f * float.Clamp(storm * 2, 0, 1), 0, 0));
        engine.CameraView.SetWind(new(wind, wind.LengthSquared() / (FoliageWind * FoliageWind), Gusts));
    }

    /// <summary>The storm builds off over the sea, up the wind, and comes in as the weather worsens: its towers and rain stand on the horizon first.</summary>
    private void Squall(float storm, Vector2 wind)
    {
        if (!Clouds || storm <= 0)
        {
            engine.CameraView.RemoveCloudRegion(new(SquallId));
            return;
        }
        Vector2 upwind = -wind / MathF.Max(wind.Length(), 0.1f);
        engine.CameraView.SetCloudRegion(new CloudRegionRequest(SquallId, upwind * SquallOff * (1 - storm), SquallRadius, SquallCover * MathF.Min(storm * SquallBuilds, 1), SquallDark, Vector2.Zero,
            CloudKind.Cumulonimbus, SquallThickness) { Rain = Rains ? SquallRain : 0 });
    }

    private LightRequest Sun()
    {
        Vector3 toSun = Vector3.Normalize(Vector3.Lerp(NoonToSun, SunsetToSun, Day));
        float late = MathF.Pow(Day, 1.6f);
        return new(SunId, false, 0, new LightDescriptor(LightKind.Directional, Vector3.Lerp(NoonColor, SunsetColor, late),
            float.Lerp(NoonIntensity, SunsetIntensity, late) * float.Lerp(1, StormShare, Storm), true, Vector3.Zero, -toSun, true, ShadowRange, 0, 0, 0,
            Shadows ? LightShadowIntent.Requested : LightShadowIntent.Disabled));
    }

    /// <summary>The square of sky looked down over for what stands under it: a hold, a wheelhouse.</summary>
    private static LightRequest Overhead(Vector3 at) => new(OverheadId, false, 0, new LightDescriptor(LightKind.Ambient, Vector3.One, OverheadLight, true,
        at, Vector3.UnitY, true, OverheadReach, 0, 0, 0, LightShadowIntent.Requested));

    private LightRequest Fill()
    {
        Vector3 air = Vector3.Lerp(NoonAir, SunsetAir, Day);
        return new(FillId, false, 0, LightDescriptor.Hemisphere(air, air * GroundBounce, FillLight * float.Lerp(1, FillUnderStorm, Storm)));
    }

    private static float Toward(float from, float to, float most) => from + float.Clamp(to - from, -most, most);
}
