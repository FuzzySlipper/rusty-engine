using System.Numerics;
using Rusty.Engine;

namespace CsharpVoyage;

/// <summary>The camera: where each view stands, on the ship or beside it, and which way it looks.</summary>
internal sealed class Lookout(Func<Vector3, float> surface)
{
    private const double FieldOfView = 62, HoldFieldOfView = 72, Near = 0.08, Far = 24_000;
    private static readonly Vector3 HelmEye = new(0, CoasterLook.DeckHeight + 1.72f, -10.15f), BowEye = new(1.1f, CoasterLook.DeckHeight + 1.7f, 9.4f),
        HoldEye = new(-1.3f, -0.55f, -3.6f), DeckEye = new(1.5f, CoasterLook.DeckHeight + 2.1f, 6.4f);
    private static readonly Vector3 HoldLook = new(1.3f, -0.3f, 7.5f), DeckLook = new(-0.6f, CoasterLook.DeckHeight + 0.9f, -10), BowLook = new(-0.6f, 0.9f, 40),
        HelmLook = new(0, CoasterLook.DeckHeight + 0.2f, 20);
    private static readonly Vector3 ShoreEye = new(-72, 0, 112);
    /// <summary>What the headland looks at when there is no ship: the head of the cove and its surf.</summary>
    private static readonly Vector3 CoastLook = new(30, 0, 190);
    private const float EyeOverGround = 2.6f;
    private const float ChaseDistance = 36, CircleDistance = 34, CircleHeight = 6.5f, CircleSpeed = 0.085f;
    private const float WaterlineAbeam = 13, WaterlineAhead = 9, WaterlineFrom = 1.6f, WaterlineTo = -2.6f, WaterlineHolds = 7, WaterlineSinks = 10;
    private const float UnderDepth = -6.5f, UnderAbeam = 13, UnderAhead = 9;
    private const float EaseSeconds = 0.6f;

    private Vector3 eased;
    private bool fresh = true;

    public Vector3 Eye { get; private set; }

    /// <summary>Begins a view: what it stands on is taken anew.</summary>
    public void Cut() => fresh = true;

    /// <param name="yaw">How far the watcher turned from the view's own way of looking, and the pitch, in radians.</param>
    /// <param name="into">Seconds since the view began.</param>
    public CameraDescriptor Watch(View view, Coaster? ship, float yaw, float pitch, float into, float seconds)
    {
        Vector3 target = ship?.Pose.Translation ?? CoastLook;
        eased = fresh ? target : Vector3.Lerp(eased, target, 1 - MathF.Exp(-seconds / EaseSeconds));
        CameraDescriptor camera = (view, ship) switch
        {
            (View.Shore, _) or (_, null) => Outside(ShoreEye with { Y = Coastline.Height(ShoreEye.X, ShoreEye.Z) + EyeOverGround }, eased, yaw, pitch),
            (View.Helm, _) => Aboard(ship, HelmEye, HelmLook, yaw, pitch, FieldOfView),
            (View.Bow, _) => Aboard(ship, BowEye, BowLook, yaw, pitch, FieldOfView),
            (View.Deck, _) => Aboard(ship, DeckEye, DeckLook, yaw, pitch, FieldOfView),
            (View.Hold, _) => Aboard(ship, HoldEye, HoldLook, yaw, pitch, HoldFieldOfView),
            (View.Chase, _) => Round(ship.Course + MathF.PI + yaw, 0.2f - pitch, ChaseDistance),
            (View.Circle, _) => Outside(eased with { Y = 0 } + Along(ship.Course + 2.4f + CircleSpeed * into) * CircleDistance + Vector3.UnitY * CircleHeight, eased + Vector3.UnitY, yaw, pitch),
            (View.Waterline, _) => Waterline(ship, into, yaw, pitch),
            _ => Outside(eased + Along(ship.Course + MathF.PI / 2) * UnderAbeam + Along(ship.Course) * UnderAhead + new Vector3(0, UnderDepth - eased.Y, 0), eased - Vector3.UnitY, yaw, pitch),
        };
        fresh = false;
        Eye = camera.Pose.Position;
        return camera;
    }

    private CameraDescriptor Round(float bearing, float rise, float distance)
    {
        rise = float.Clamp(rise, -0.5f, 1.3f);
        Vector3 away = Along(bearing) * MathF.Cos(rise) + Vector3.UnitY * MathF.Sin(rise);
        Vector3 about = eased + Vector3.UnitY * 2.5f;
        return Toward(about + away * distance, about);
    }

    /// <summary>Beside the ship, riding the water over its place and sinking through it: the lens crosses the surface once however the sea heaves.</summary>
    private CameraDescriptor Waterline(Coaster ship, float into, float yaw, float pitch)
    {
        Vector3 beside = eased + Along(ship.Course) * WaterlineAhead + Along(ship.Course + MathF.PI / 2) * WaterlineAbeam;
        float down = float.Clamp((into - WaterlineHolds) / WaterlineSinks, 0, 1);
        float height = float.Lerp(WaterlineFrom, WaterlineTo, down * down * (3 - 2 * down));
        return Outside(beside with { Y = surface(beside) + height }, eased, yaw, pitch);
    }

    private static CameraDescriptor Outside(Vector3 eye, Vector3 target, float yaw, float pitch)
    {
        Vector3 along = target - eye;
        float bearing = MathF.Atan2(along.X, along.Z) + yaw, rise = MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()) + pitch;
        rise = float.Clamp(rise, -1.5f, 1.5f);
        return Toward(eye, eye + Along(bearing) * MathF.Cos(rise) + Vector3.UnitY * MathF.Sin(rise));
    }

    private static CameraDescriptor Toward(Vector3 eye, Vector3 target)
    {
        CameraQueries.TryLookAtPose(eye, target, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default, Lens(FieldOfView), CameraViewports.Full);
    }

    /// <summary>Fixed to the ship, so it rolls and pitches with it.</summary>
    private static CameraDescriptor Aboard(Coaster ship, Vector3 eye, Vector3 target, float yaw, float pitch, double fieldOfView)
    {
        Vector3 along = target - eye;
        float bearing = MathF.Atan2(along.X, along.Z) + yaw;
        float rise = float.Clamp(MathF.Atan2(along.Y, new Vector2(along.X, along.Z).Length()) + pitch, -1.5f, 1.5f);
        Vector3 forward = Along(bearing) * MathF.Cos(rise) + Vector3.UnitY * MathF.Sin(rise);
        Vector3 right = Vector3.Normalize(Vector3.Cross(forward, Vector3.UnitY));
        Quaternion turn = ship.Pose.Rotation;
        CameraBasis basis = new(Vector3.Transform(forward, turn), Vector3.Transform(right, turn), Vector3.Transform(Vector3.Cross(right, forward), turn));
        CameraQueries.TryLookAtPose(Vector3.Zero, basis.Forward, 0, out CameraPose pose);
        return new(pose with { Position = ship.Aboard(eye) }, CameraBasisMode.Explicit, basis, Lens(fieldOfView), CameraViewports.Full);
    }

    private static CameraProjection Lens(double fieldOfView) => new(CameraProjectionKind.Perspective, fieldOfView, 0, Near, Far);

    /// <summary>The level way a bearing points: from +z toward +x.</summary>
    private static Vector3 Along(float bearing) => new(MathF.Sin(bearing), 0, MathF.Cos(bearing));
}
