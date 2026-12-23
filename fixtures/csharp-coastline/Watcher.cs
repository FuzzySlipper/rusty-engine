using System.Numerics;
using CsharpVoyage;
using Rusty.Engine;
using Rusty.Engine.Input;

namespace CsharpCoastline;

/// <summary>The places someone aboard can go, joined by the ways between them: eyes in the ship's own space.</summary>
internal static class Gangway
{
    internal const int Helm = 0, Door = 1, HatchFore = 5, HoldFloor = 8, HoldMiddle = 9, HoldAft = 10, BowRail = 12, PortRail = 13;
    private const float Eye = CoasterLook.DeckHeight + 1.72f, HoldEye = -0.38f;

    internal static readonly Vector3[] Places =
    [
        new(0, Eye, -10.15f), new(1.45f, Eye, -11.2f), new(2.85f, Eye, -11.2f), new(2.75f, Eye, -4), new(2.6f, Eye, 4), new(-0.4f, Eye, 6.75f),
        new(-0.62f, Eye + 0.25f, 5.55f), new(-0.62f, 1.6f, 4.75f), new(-0.6f, HoldEye, 4.4f), new(-0.7f, HoldEye, 1.2f), new(-0.9f, HoldEye - 0.1f, -3.3f),
        new(-1.1f, Eye, 8.3f), new(-1, Eye, 10.4f), new(2.35f, Eye, 8.4f),
    ];
    private static readonly (int From, int To)[] Ways = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (6, 7), (7, 8), (8, 9), (9, 10), (5, 11), (11, 12), (12, 13), (4, 13)];

    internal static IEnumerable<int> From(int place) => Ways.Where(way => way.From == place || way.To == place).Select(way => way.From == place ? way.To : way.From);

    /// <summary>The next place on the way from one to another.</summary>
    internal static int Next(int from, int to)
    {
        int[] before = Enumerable.Repeat(-1, Places.Length).ToArray();
        Queue<int> ahead = new([to]);
        before[to] = to;
        while (ahead.TryDequeue(out int at))
            foreach (int beside in From(at))
                if (before[beside] < 0)
                {
                    before[beside] = at;
                    ahead.Enqueue(beside);
                }
        return before[from];
    }
}

/// <summary>
/// Whoever sees all this: aboard, along the ship's ways and swaying with her; then over the side, through
/// the water and up the land on their own feet, by the Engine's character steps. The eye never jumps.
/// </summary>
internal sealed class Watcher
{
    private const float DeckPace = 1.5f, LadderPace = 1, EyeEase = 0.22f, TiltSeconds = 0.9f, LookSeconds = 0.55f, LookMost = 1.5f;
    private const float FootDrag = 6;
    private const float WalkSpeed = 3.1f, SwimSpeed = 2.3f, SwimAcceleration = 7, WaterDrag = 1.8f, WaterBuoyancy = 1.06f, EyeBelowCrown = 0.14f, WadeDepth = 1.15f;
    private static readonly Vector3 Leap = new(2.1f, 2.4f, 0.4f);
    private const double FieldOfView = 60, HoldFieldOfView = 74, Near = 0.08, Far = 26_000;
    private const float LensSeconds = 1.4f;

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    /// <summary>Whether there is ground to stand on at a place yet.</summary>
    private readonly Func<Vector3, bool> firm;
    private readonly CharacterControllerConfig config;
    private CharacterMotion motion;
    private Vector3 body, eased;
    private Quaternion tilt = Quaternion.Identity;
    private float course, ashoreSeconds;
    private ulong sequence;
    private bool arriving;
    private int at, toward;
    private Vector3 alongShip;
    private float bearing, pitch, yawSpeed, pitchSpeed;
    private double lens = FieldOfView;

    internal Watcher(IEngineContext engine, SpatialSession session, Func<Vector3, bool> firm)
    {
        (this.engine, this.session, this.firm) = (engine, session, firm);
        CharacterControllerConfig standard = engine.Spatial.DefaultCharacterControllerConfig();
        config = standard with { Ground = standard.Ground with { ForwardSpeed = WalkSpeed, BackwardSpeed = WalkSpeed, StrafeSpeed = WalkSpeed },
            // What a wave gave them they lose again once they stand.
            ExternalMotion = standard.ExternalMotion with { ExternalDecayPerSecond = FootDrag } };
        Board(Gangway.Helm);
    }

    internal bool Aboard { get; private set; }
    /// <summary>The place aboard last reached.</summary>
    internal int Stands => at;
    internal Vector3 Eye { get; private set; }
    internal Vector3 Forward { get; private set; } = Vector3.UnitZ;
    internal CharacterMovementMode Moves { get; private set; }
    internal bool Grounded => motion.Grounded;
    internal Vector3 Feet => body - Vector3.UnitY * (config.Shape.StandingHeight / 2);
    /// <summary>How wide the eye takes things in: under 1 for looking hard at something far.</summary>
    internal float Peer { get; set; } = 1;

    internal void Board(int place)
    {
        (Aboard, at, toward, alongShip, eased) = (true, place, place, Gangway.Places[place], Gangway.Places[place]);
        (bearing, pitch, yawSpeed, pitchSpeed, tilt) = (0, -0.05f, 0, 0, Quaternion.Identity);
        motion = Still(default);
    }

    /// <summary>Puts them on the land, or in the water over it.</summary>
    internal void PutAt(Vector2 place, float faces)
    {
        Aboard = false;
        Eye = new(place.X, 0, place.Y);
        (course, tilt, ashoreSeconds) = (0, Quaternion.Identity, 1);
        body = new(place.X, MathF.Max(Land.Height(place.X, place.Y), 0) + config.Shape.StandingHeight / 2 + 0.05f, place.Y);
        motion = Still(body);
        (bearing, pitch, eased) = (faces, 0, body);
        arriving = true;
    }

    /// <summary>Turns by hand: to the right, and up.</summary>
    internal void Turn(float right, float rise)
    {
        if (right == 0 && rise == 0) return;
        bearing -= right;
        pitch = float.Clamp(pitch + rise, -LookMost, LookMost);
        (yawSpeed, pitchSpeed) = (0, 0);
    }

    /// <summary>Turns toward something as a head does, gathering speed and slowing down.</summary>
    internal void LookAt(Vector3 target, Coaster ship, float seconds, float ease = LookSeconds)
    {
        Vector3 way = Vector3.Transform(target - Eye, Quaternion.Conjugate(Frame(ship)));
        float wantBearing = bearing + MathF.IEEERemainder(MathF.Atan2(way.X, way.Z) - bearing, MathF.Tau);
        float wantPitch = float.Clamp(MathF.Atan2(way.Y, new Vector2(way.X, way.Z).Length()), -LookMost, LookMost);
        Spring(ref bearing, ref yawSpeed, wantBearing, ease, seconds);
        Spring(ref pitch, ref pitchSpeed, wantPitch, ease, seconds);
    }

    /// <summary>Goes along the ship's ways to a place. True once there.</summary>
    internal bool GoTo(int place, float seconds)
    {
        if (at == place && toward == place) return true;
        if (toward == at) toward = Gangway.Next(at, place);
        Walk(1, seconds);
        return at == place;
    }

    /// <summary>Goes along the way that lies closest to where they look, or back along it.</summary>
    internal void Pace(float ahead, float seconds)
    {
        if (ahead == 0) return;
        if (toward == at)
        {
            Vector3 looks = Local() * MathF.Sign(ahead);
            int best = Gangway.From(at).MaxBy(place => Vector3.Dot(Vector3.Normalize(Gangway.Places[place] - Gangway.Places[at]), looks));
            if (Vector3.Dot(Vector3.Normalize(Gangway.Places[best] - Gangway.Places[at]), looks) < 0.2f) return;
            toward = best;
        }
        else if (Vector3.Dot(Gangway.Places[toward] - Gangway.Places[at], Local() * MathF.Sign(ahead)) < 0) (at, toward) = (toward, at);
        Walk(MathF.Abs(ahead), seconds);
    }

    private void Walk(float share, float seconds)
    {
        Vector3 left = Gangway.Places[toward] - alongShip;
        float pace = (MathF.Abs(left.Y) > 0.5f ? LadderPace : DeckPace) * share * seconds;
        if (left.Length() <= pace) (alongShip, at) = (Gangway.Places[toward], toward);
        else alongShip += Vector3.Normalize(left) * pace;
    }

    /// <summary>Over the side: from where they stand, with the way the ship has.</summary>
    internal void GoOver(Coaster ship)
    {
        if (!Aboard) return;
        course = ship.Course;
        tilt = Quaternion.Normalize(Quaternion.Conjugate(Level()) * ship.Pose.Rotation);
        body = Eye - Vector3.UnitY * EyeOverBody;
        Vector3 out_ = Leap with { X = MathF.CopySign(Leap.X, alongShip.X) };
        motion = Still(body) with { ControlledVelocity = ship.Velocity + Vector3.Transform(out_, Level()), FallOriginY = body.Y, PeakY = body.Y };
        (Aboard, ashoreSeconds) = (false, 0);
        eased = body;
    }

    private float EyeOverBody => config.Shape.StandingHeight / 2 - EyeBelowCrown;

    /// <summary>One step on their own feet or arms: ahead and to the side by where they look, and up or down in water.</summary>
    internal void Step(Vector2 planar, float rise, bool jump, Ocean ocean, float seconds)
    {
        if (Aboard) return;
        if (arriving && !firm(body)) return;
        arriving = false;
        ashoreSeconds += seconds;
        OceanSample water = engine.Ocean.Sample(ocean, body);
        bool swims = water.Wet && water.Surface - Feet.Y > WadeDepth;
        CharacterMovementRequest movement = swims ? water.Swimming(body, rise, SwimSpeed, SwimAcceleration, WaterDrag, 1, WaterBuoyancy) : default;
        Moves = swims ? CharacterMovementMode.Swimming : CharacterMovementMode.Walking;
        // The waves carry whoever swims, and shove at whoever wades.
        Vector3 carried = swims ? water.Velocity : default;
        CharacterControllerCommand command = new(movement, planar, MathF.PI - course - bearing, jump, false, false, carried, Vector3.Zero, seconds, ++sequence);
        CharacterStepReceipt step = engine.Spatial.ProposeCharacterStep(new(default, session, body, motion, default,
            ReadOnlyMemory<CharacterObstacle>.Empty, ReadOnlyMemory<CharacterMeshInstance>.Empty, config, command));
        (body, motion) = (step.Transform.Translation, step.Motion);
    }

    /// <summary>Walks or swims toward a place on the land, turning as they go. True once there.</summary>
    internal bool WalkTo(Vector2 place, float share, float rise, Ocean ocean, float seconds)
    {
        const float Near = 1.1f;
        Vector2 way = place - new Vector2(body.X, body.Z);
        if (way.Length() < Near) return true;
        way = Vector2.Normalize(way);
        float faces = course + bearing;
        Vector2 ahead = new(MathF.Sin(faces), MathF.Cos(faces)), right = new(-ahead.Y, ahead.X);
        Step(new Vector2(Vector2.Dot(way, right), Vector2.Dot(way, ahead)) * share, rise, false, ocean, seconds);
        return false;
    }

    internal CameraDescriptor See(Coaster ship, float seconds)
    {
        float ease = 1 - MathF.Exp(-seconds / EyeEase);
        if (Aboard)
        {
            eased = Vector3.Lerp(eased, alongShip, ease);
            Eye = ship.Aboard(eased);
        }
        else
        {
            // Steps and stones go by underfoot; the eye takes them softly, and keeps up with a fall.
            eased = new(body.X, float.Lerp(eased.Y, body.Y, motion.Grounded ? ease : 1), body.Z);
            Eye = eased + Vector3.UnitY * EyeOverBody;
        }
        Quaternion frame = Frame(ship);
        Vector3 forward = Local(), right = Vector3.Normalize(Vector3.Cross(forward, Vector3.UnitY));
        CameraBasis basis = new(Vector3.Transform(forward, frame), Vector3.Transform(right, frame), Vector3.Transform(Vector3.Cross(right, forward), frame));
        Forward = basis.Forward;
        bool below = Aboard && alongShip.Y < 1;
        lens = double.Lerp(lens, (below ? HoldFieldOfView : FieldOfView) * Peer, 1 - Math.Exp(-seconds / LensSeconds));
        CameraQueries.TryLookAtPose(Vector3.Zero, basis.Forward, 0, out CameraPose pose);
        return new(pose with { Position = Eye }, CameraBasisMode.Explicit, basis, new(CameraProjectionKind.Perspective, lens, 0, Near, Far), CameraViewports.Full);
    }

    /// <summary>What they look about in: the ship while aboard, then level ground, the ship's last tilt dying away.</summary>
    private Quaternion Frame(Coaster ship) => Aboard ? ship.Pose.Rotation
        : Level() * Quaternion.Slerp(tilt, Quaternion.Identity, Land.Smooth(0, TiltSeconds, ashoreSeconds));

    private Quaternion Level() => Quaternion.CreateFromAxisAngle(Vector3.UnitY, course);

    private Vector3 Local() => new(MathF.Sin(bearing) * MathF.Cos(pitch), MathF.Sin(pitch), MathF.Cos(bearing) * MathF.Cos(pitch));

    /// <summary>A critically damped spring that covers most of its way in <paramref name="ease"/> seconds.</summary>
    private static void Spring(ref float value, ref float speed, float target, float ease, float seconds)
    {
        float omega = 2 / ease, off = value - target, decay = MathF.Exp(-omega * seconds), carried = (speed + omega * off) * seconds;
        speed = (speed - omega * carried) * decay;
        value = target + (off + carried) * decay;
    }

    private static CharacterMotion Still(Vector3 at) => new(Vector3.Zero, Vector3.Zero, false, CharacterStance.Standing, 0, 0, 0, false, 0, Vector3.Zero, Vector3.Zero,
        Quaternion.Identity, Vector3.Zero, at.Y, at.Y, 0, 0);
}
