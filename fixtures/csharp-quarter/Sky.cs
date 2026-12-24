using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>The sky over the quarter, what falls from it, its light, and the lamps. The hour and the weather go over slowly.</summary>
internal sealed class Sky : IDisposable
{
    private const ulong SunId = 1, FillId = 2, OverheadId = 3, BoltId = 4, FirstLamp = 10;
    private const float Turns = 0.35f, SunFar = 0, OverheadReach = 27, BoltSeconds = 0.45f, BoltIntensity = 9, LampRange = 8, LampIntensity = 9, Fall = 10, DropsPerMillimetre = 110;
    /// <summary>What a strength of 1 is to SetWind.</summary>
    private const float MetresPerSecondAtOne = 3;
    private const uint ShadowResolution = 2048;
    private static readonly Vector3 LampColour = new(1, 0.68f, 0.36f), SunTravel = Vector3.Normalize(new(-0.62f, -0.62f, -0.5f)), MoonTravel = Vector3.Normalize(new(0.55f, -0.8f, -0.35f));
    /// <summary>Lamps with shadows: those under a roof, whose light must not come through the walls.</summary>
    private static readonly HashSet<int> Shadowed = [0, 2, 8, 10, 11, 12];

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly RenderResource day, night;
    private readonly Light sun, fill, overhead, bolt;
    private readonly Light[] lamps;
    private readonly Random flicker = new(7);
    private float dark, wet, sinceBolt = float.PositiveInfinity, cloud;
    private Vector3 boltAt;

    public Sky(IEngineContext engine, Look look)
    {
        this.engine = engine;
        (day, night) = (look.Picture("sunset"), look.Picture("night"));
        sun = Keep(engine.Graphics.CreateLight(new(SunId, false, 0, Sun())));
        fill = Keep(engine.Graphics.CreateLight(new(FillId, false, 0, Fill())));
        overhead = Keep(engine.Graphics.CreateLight(new(OverheadId, false, 0, Overhead())));
        bolt = Keep(engine.Graphics.CreateLight(new(BoltId, false, 0, Bolt())));
        lamps = [.. Plan.Lamps.Select((_, at) => Keep(engine.Graphics.CreateLight(Lamp(at))))];
        Array.Fill(Lit, true);
        Tell();
    }

    /// <summary>Whether it is night, and how much of a storm there is, from 0 to 1.</summary>
    public bool Night { get; set; }
    public float Storm { get; set; }
    public bool[] Lit { get; } = new bool[Plan.Lamps.Length];
    public float Dark => dark;

    /// <summary>A flash over a place.</summary>
    public void Strike(Vector3 at) => (boltAt, sinceBolt) = (at, 0);

    public bool Flashes => sinceBolt < BoltSeconds;
    public Vector3 BoltAt => boltAt;

    public void Step(Quarter quarter, float seconds)
    {
        float follow = 1 - MathF.Exp(-Turns * seconds);
        dark += ((Night ? 1 : 0) - dark) * follow;
        cloud += (Storm - cloud) * follow;
        float falls = Math.Clamp(quarter.Rain / 40, 0, 1);
        wet += (falls - wet) * (1 - MathF.Exp(-(falls > wet ? 0.25f : 0.03f) * seconds));
        sinceBolt += seconds;
        Tell();
        engine.CameraView.SetPrecipitation(quarter.Rain <= 0 ? default : new((uint)(quarter.Rain * DropsPerMillimetre), PrecipitationShape.Streak,
            quarter.Blows + new Vector3(0, -Fall, 0), 0.012f, 0.035f, new(0.5f, 0.55f, 0.65f, 0.32f * (1 - 0.6f * dark)), false, 16, 10));
        Vector2 way = new(quarter.Blows.X, quarter.Blows.Z);
        engine.CameraView.SetWind(new(way.LengthSquared() > 0 ? Vector2.Normalize(way) : Vector2.UnitX, way.Length() / MetresPerSecondAtOne, 0.25f));
    }

    public void Dispose()
    {
        engine.CameraView.SetPrecipitation(default);
        engine.CameraView.ClearSkyBackground(default);
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    private void Tell()
    {
        engine.CameraView.SetSkyBackgroundBlend(new(day, night, dark));
        engine.CameraView.SetClouds(new(cloud * 0.95f, new Vector2(9, 2), 900, 420, Vector3.One));
        engine.CameraView.SetSkyLight(new(0.55f * (1 - 0.35f * cloud)));
        engine.CameraView.SetWetness(new(wet, wet * 0.7f));
        engine.Graphics.UpdateLight(new(sun, new(SunId, false, 0, Sun())));
        engine.Graphics.UpdateLight(new(fill, new(FillId, false, 0, Fill())));
        engine.Graphics.UpdateLight(new(bolt, new(BoltId, false, 0, Bolt())));
        for (int at = 0; at < lamps.Length; at++) engine.Graphics.UpdateLight(new(lamps[at], Lamp(at)));
    }

    /// <summary>One light is the sun and the moon: it goes down as the one and comes up as the other.</summary>
    private LightDescriptor Sun()
    {
        bool moon = dark > 0.5f;
        float strength = moon ? 0.32f * (dark - 0.5f) * 2 : 3.1f * (0.5f - dark) * 2;
        return new LightDescriptor(LightKind.Directional, moon ? new(0.5f, 0.65f, 1) : new(1, 0.82f, 0.6f), strength * (1 - 0.8f * cloud), true, Vector3.Zero, moon ? MoonTravel : SunTravel,
            true, SunFar, 2, 0, 0, LightShadowIntent.Requested) with { ShadowResolution = ShadowResolution };
    }

    private LightDescriptor Fill() => LightDescriptor.Hemisphere(Vector3.Lerp(new(0.56f, 0.62f, 0.78f), new(0.2f, 0.28f, 0.5f), dark), Vector3.Lerp(new(0.36f, 0.32f, 0.27f), new(0.08f, 0.09f, 0.14f), dark), 0.7f * (1 - 0.72f * dark));

    /// <summary>The square of sky looked down over: under a roof no rain is drawn and nothing gets wet.</summary>
    private static LightDescriptor Overhead() => new(LightKind.Ambient, Vector3.One, 0.06f, true, new Vector3(Plan.Width, 0, Plan.Depth) * Plan.Voxel / 2, Vector3.UnitY,
        true, OverheadReach, 0, 0, 0, LightShadowIntent.Requested);

    private LightDescriptor Bolt()
    {
        float left = Math.Max(1 - sinceBolt / BoltSeconds, 0), jumps = sinceBolt is > 0.1f and < 0.16f ? 0.2f : 1;
        return new(LightKind.Directional, new(0.75f, 0.83f, 1), BoltIntensity * left * left * jumps, left > 0, Vector3.Zero, Vector3.Normalize(new(0.2f, -1, 0.3f)), true, SunFar, 2, 0, 0, LightShadowIntent.Disabled);
    }

    private LightRequest Lamp(int at)
    {
        bool lit = Lit[at] && dark > 0.15f || Lit[at] && at is >= 8 and <= 12;
        return new(FirstLamp + (ulong)at, false, 0, new(LightKind.Point, LampColour, LampIntensity * (at < 8 ? dark : 0.6f) * (0.94f + 0.06f * flicker.NextSingle()), lit, Plan.Lamps[at] - new Vector3(0, 0.25f, 0), -Vector3.UnitY,
            true, LampRange, 2, 0, 0, Shadowed.Contains(at) ? LightShadowIntent.Requested : LightShadowIntent.Disabled));
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
