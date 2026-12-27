namespace Rusty.Engine;

public readonly partial record struct CameraDescriptor
{
    /// <summary>A camera whose viewmodel layer draws with the camera's own projection.</summary>
    public CameraDescriptor(
        CameraPose Pose,
        CameraBasisMode BasisMode,
        CameraBasis Basis,
        CameraProjection Projection,
        CameraViewport Viewport)
        : this(Pose, BasisMode, Basis, Projection, Viewport, 0)
    {
    }
}

public readonly partial record struct AtmosphereRequest
{
    /// <summary>An atmosphere whose sky's sun is the brightest directional light, its disc and halo drawn at the light's intensity.</summary>
    public AtmosphereRequest(float FogBaseHeight, float FogFalloffHeight, Color HazeColor, float HazeExponent, float SunRadiusDegrees, float SunHalo)
        : this(FogBaseHeight, FogFalloffHeight, HazeColor, HazeExponent, SunRadiusDegrees, SunHalo, 0, default, default, 0)
    {
    }
}

public readonly partial record struct AutoExposureRequest
{
    /// <summary>The luminance a world is exposed to by photographic convention.</summary>
    public const float MiddleGrey = 0.18f;

    /// <summary>Auto exposure that brings the world's average luminance to middle grey.</summary>
    public AutoExposureRequest(bool Enabled, float Speed, float MinExposure, float MaxExposure)
        : this(Enabled, Speed, MinExposure, MaxExposure, MiddleGrey)
    {
    }
}

public readonly partial record struct MoonRequest
{
    /// <summary>A moon that lights no clouds.</summary>
    public MoonRequest(System.Numerics.Vector3 Direction, float RadiusDegrees, System.Numerics.Vector3 Color, float Radiance, float Phase, float Earthshine, float Halo)
        : this(Direction, RadiusDegrees, Color, Radiance, Phase, Earthshine, Halo, 0, 0, default, default, default)
    {
    }

    /// <summary>The moon in slot 0, a plain disc.</summary>
    public MoonRequest(System.Numerics.Vector3 Direction, float RadiusDegrees, System.Numerics.Vector3 Color, float Radiance, float Phase, float Earthshine, float Halo, float LightIntensity)
        : this(Direction, RadiusDegrees, Color, Radiance, Phase, Earthshine, Halo, LightIntensity, 0, default, default, default)
    {
    }
}

public readonly partial record struct CloudsRequest
{
    /// <summary>A cloud layer of the default kind (cumulus) and thickness (six tenths of its altitude), lit only while the sun is up.</summary>
    public CloudsRequest(float Coverage, System.Numerics.Vector2 Drift, float Altitude, float Scale, System.Numerics.Vector3 Color)
        : this(Coverage, Drift, Altitude, Scale, Color, 0, CloudKind.Cumulus, 0, 0, 0, 0, 0, 0, default)
    {
    }

    /// <summary>A cloud layer lit only while the sun is up.</summary>
    public CloudsRequest(float Coverage, System.Numerics.Vector2 Drift, float Altitude, float Scale, System.Numerics.Vector3 Color, float Thickness, CloudKind Kind)
        : this(Coverage, Drift, Altitude, Scale, Color, Thickness, Kind, 0, 0, 0, 0, 0, 0, default)
    {
    }

    /// <summary>A smooth cloud layer, in neither cells nor steps.</summary>
    public CloudsRequest(float Coverage, System.Numerics.Vector2 Drift, float Altitude, float Scale, System.Numerics.Vector3 Color, float Thickness, CloudKind Kind, float TwilightDegrees)
        : this(Coverage, Drift, Altitude, Scale, Color, Thickness, Kind, TwilightDegrees, 0, 0, 0, 0, 0, default)
    {
    }

    /// <summary>A cloud layer at the volumetric clouds' default edge sharpness and detail erosion.</summary>
    public CloudsRequest(float Coverage, System.Numerics.Vector2 Drift, float Altitude, float Scale, System.Numerics.Vector3 Color, float Thickness, CloudKind Kind, float TwilightDegrees, float PixelMetres, uint ShadeSteps)
        : this(Coverage, Drift, Altitude, Scale, Color, Thickness, Kind, TwilightDegrees, PixelMetres, ShadeSteps, 0, 0, 0, default)
    {
    }
}

public readonly partial record struct PrecipitationRequest
{
    /// <summary>Smooth drops, not hard blocks.</summary>
    public PrecipitationRequest(uint Drops, PrecipitationShape Shape, System.Numerics.Vector3 Velocity, float Size, float StreakSeconds, Color Color, bool Additive, float Radius, float Height)
        : this(Drops, Shape, Velocity, Size, StreakSeconds, Color, Additive, Radius, Height, 0)
    {
    }
}

public readonly partial record struct WetnessRequest
{
    /// <summary>Wet surfaces whose puddles are water, none frozen.</summary>
    public WetnessRequest(float Wetness, float Puddles)
        : this(Wetness, Puddles, 0)
    {
    }
}

public readonly partial record struct CloudRegionRequest
{
    /// <summary>A region of cumulus as thick as the layer.</summary>
    public CloudRegionRequest(uint Id, System.Numerics.Vector2 Center, float Radius, float Coverage, float Darkness, System.Numerics.Vector2 Drift)
        : this(Id, Center, Radius, Coverage, Darkness, Drift, CloudKind.Cumulus, 0, 0, default, default)
    {
    }

    /// <summary>A region of its own kind and thickness, with neither rain nor glow.</summary>
    public CloudRegionRequest(uint Id, System.Numerics.Vector2 Center, float Radius, float Coverage, float Darkness, System.Numerics.Vector2 Drift, CloudKind Kind, float Thickness)
        : this(Id, Center, Radius, Coverage, Darkness, Drift, Kind, Thickness, 0, default, default)
    {
    }
}

public readonly partial record struct CloudLightRequest
{
    /// <summary>A light in the middle of the cloud over <paramref name="Center"/>.</summary>
    public CloudLightRequest(uint Id, System.Numerics.Vector2 Center, float Reach, System.Numerics.Vector3 Color)
        : this(Id, Center, Reach, Color, 0, default)
    {
    }
}

public readonly partial record struct OptionalCamera
{
    /// <summary>The camera; <c>default</c> is none.</summary>
    public static implicit operator OptionalCamera(Camera camera) => new(camera);
}

public readonly partial record struct OptionalSpatialSession
{
    /// <summary>The session; <c>default</c> is none.</summary>
    public static implicit operator OptionalSpatialSession(SpatialSession session) => new(session);
}

public readonly partial record struct FogRegionRequest
{
    /// <summary>The cells the Engine keeps over the region along each of its sides: as many as a field for it has.</summary>
    public (uint X, uint Y, uint Z) Cells
    {
        get
        {
            float size = CellSize;
            uint Along(float half) => (uint)System.MathF.Max(System.MathF.Ceiling(2 * half / size), 2);
            return (Along(HalfExtents.X), Along(HalfExtents.Y), Along(HalfExtents.Z));
        }
    }
}
