using System.Numerics;
using Rusty.Engine;

namespace CsharpVoyage;

/// <summary>
/// The light and the weather over the sea, from noon (0) to sunset (1) and from fair (0) to storm (1).
/// The waves are not here: a gale takes longer to raise a sea than to bring its clouds.
/// </summary>
internal sealed class Sky
{
    private const ulong SunId = 1, OverheadId = 2, FillId = 3;
    private static readonly Vector3 NoonToSun = Vector3.Normalize(new(0.38f, 0.80f, -0.46f)), SunsetToSun = Vector3.Normalize(new(-0.60f, 0.10f, -0.79f));
    private static readonly Vector3 NoonColor = new(1, 0.95f, 0.87f), SunsetColor = new(1, 0.52f, 0.24f);
    private const float NoonIntensity = 3.3f, SunsetIntensity = 1.9f, StormShare = 0.45f;
    private const float FairCover = 0.32f, StormCover = 0.86f, CloudAltitude = 1100, CloudScale = 620, CloudThickness = 900;
    private const float FairSight = 24_000, StormSight = 2_600;
    private static readonly Vector3 NoonAir = new(0.60f, 0.74f, 0.93f), SunsetAir = new(0.66f, 0.29f, 0.15f), StormGrey = new(0.30f, 0.32f, 0.35f);
    /// <summary>How far a storm greys the air, at noon and at sunset, when the glow under the clouds still colours it.</summary>
    private const float NoonGreying = 0.8f, SunsetGreying = 0.3f;
    private const float NoonExposure = 1.15f, SunsetExposure = 1.45f;
    private const uint Drops = 42_000;
    private const float RainBegins = 0.55f, RainSize = 0.022f, RainStreak = 0.045f, RainRadius = 18, RainHeight = 12;
    /// <summary>The square of sky looked down over for what stands under it: a hold, a wheelhouse.</summary>
    private const float OverheadReach = 40, OverheadLight = 0.02f;
    /// <summary>What finds its way in under a roof from the side, off the sea and the planks.</summary>
    private const float FillLight = 0.35f, FillUnderStorm = 0.7f;
    private static readonly Vector3 PlankBounce = new(0.62f, 0.52f, 0.40f);

    private readonly IEngineContext engine;
    private readonly RenderResource noon, sunset;
    private readonly Light sun, overhead, fill;

    public Sky(IEngineContext engine)
    {
        this.engine = engine;
        noon = engine.Graphics.OpenResource(new("noon.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sunset = engine.Graphics.OpenResource(new("sunset.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle;
        sun = engine.Graphics.CreateLight(Sun(0, 0));
        overhead = engine.Graphics.CreateLight(Overhead(Vector3.Zero));
        fill = engine.Graphics.CreateLight(Fill(0, 0));
        engine.CameraView.SetSkyLight(new(1));
        engine.CameraView.SetBloom(new(1, 0.35f));
        engine.CameraView.SetSunShafts(new(0.35f, 0));
    }

    /// <summary>Lights the scene for the time of day and the weather, about whoever looks.</summary>
    public void Show(float day, float storm, Vector2 wind, Vector3 eye)
    {
        engine.CameraView.SetSkyBackgroundBlend(new(noon, sunset, day));
        engine.Graphics.UpdateLight(new(sun, Sun(day, storm)));
        engine.Graphics.UpdateLight(new(overhead, Overhead(eye)));
        engine.Graphics.UpdateLight(new(fill, Fill(day, storm)));
        Vector3 air = Vector3.Lerp(Vector3.Lerp(NoonAir, SunsetAir, day), StormGrey * float.Lerp(1, 0.55f, day), float.Lerp(NoonGreying, SunsetGreying, day) * storm);
        engine.CameraView.SetFog(new(FogMode.Exponential, new(air.X, air.Y, air.Z, 1), 0, 0, 1 / (FairSight * MathF.Pow(StormSight / FairSight, storm))));
        Vector3 haze = Vector3.Lerp(NoonAir, SunsetColor, day) * float.Lerp(1, 0.6f, storm);
        engine.CameraView.SetAtmosphere(new(0, 220, new(haze.X, haze.Y, haze.Z, 1), 9, 0.65f, 0.4f) { SunRadiance = 55 });
        engine.CameraView.SetClouds(new(float.Lerp(FairCover, StormCover, storm), wind * 0.9f, CloudAltitude, CloudScale,
            Vector3.One * float.Lerp(1, 0.42f, storm), CloudThickness, CloudKind.Cumulus, 6));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, float.Lerp(NoonExposure, SunsetExposure, day)));
        float rain = float.Clamp((storm - RainBegins) / (1 - RainBegins), 0, 1);
        float drop = float.Lerp(1, 0.4f, day);
        engine.CameraView.SetPrecipitation(new((uint)(Drops * rain), PrecipitationShape.Streak, new(wind.X * 0.55f, -11, wind.Y * 0.55f),
            RainSize, RainStreak, new(0.8f * drop, 0.85f * drop, 0.95f * drop, 0.35f), false, RainRadius, RainHeight, 0));
        engine.CameraView.SetWetness(new(0.8f * float.Clamp(storm * 2, 0, 1), 0, 0));
    }

    private static LightRequest Sun(float day, float storm)
    {
        Vector3 toSun = Vector3.Normalize(Vector3.Lerp(NoonToSun, SunsetToSun, day));
        float late = MathF.Pow(day, 1.6f);
        return new(SunId, false, 0, new LightDescriptor(LightKind.Directional, Vector3.Lerp(NoonColor, SunsetColor, late),
            float.Lerp(NoonIntensity, SunsetIntensity, late) * float.Lerp(1, StormShare, storm), true, Vector3.Zero, -toSun, false, 0, 0, 0, 0,
            LightShadowIntent.Requested));
    }

    private static LightRequest Fill(float day, float storm)
    {
        Vector3 air = Vector3.Lerp(NoonAir, SunsetAir, day);
        return new(FillId, false, 0, LightDescriptor.Hemisphere(air, air * PlankBounce, FillLight * float.Lerp(1, FillUnderStorm, storm)));
    }

    private static LightRequest Overhead(Vector3 at) => new(OverheadId, false, 0, new LightDescriptor(LightKind.Ambient, Vector3.One, OverheadLight, true,
        at, Vector3.UnitY, true, OverheadReach, 0, 0, 0, LightShadowIntent.Requested));
}
