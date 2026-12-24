using System.Numerics;
using CsharpVoyage;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>A way that is climbed: straight stretches the feet go along, one after another, in the space of the body they are part of.</summary>
internal readonly record struct Ladder(DynamicsBodyReference Body, params Vector3[] Feet);

/// <summary>
/// Whoever sees all this, on their own feet by the Engine's character steps wherever they are: a deck in a
/// storm, a ladder, the water, a raft, the land. What carries them turns them with it, and sways what they see.
/// The eye never jumps.
/// </summary>
internal sealed class Watcher
{
    private const float Radius = 0.25f, Weight = 80, Gravity = 9.81f, JumpSpeed = 5;
    private const float WalkSpeed = 3.1f, SwimSpeed = 2.3f, SwimAcceleration = 7, WaterDrag = 1.8f, WaterBuoyancy = 1.06f, WadeDepth = 1.15f, SwimDepth = 0.85f;
    /// <summary>Who swims this near the surface comes up to it by themself, and keeps their eyes so high over it.</summary>
    private const float Surfaced = 2.5f, EyesOver = 0.14f, Bobs = 3;
    private const float ClimbSpeed = 0.9f;
    /// <summary>They take hold of a ladder this near, and keep it a little further off: a raft's leans and bobs under their hands.</summary>
    private const float Reach = 0.9f, Holds = 1.2f;
    /// <summary>Within these many metres of a place they slow down for it.</summary>
    private const float SlowsWithin = 0.4f;
    private const float EyeBelowCrown = 0.14f, EyeEase = 0.22f, LookSeconds = 0.55f, LookMost = 1.5f;
    /// <summary>How much of a deck's lean the eye takes on, the rest is balanced away, and how soon.</summary>
    private const float Sway = 0.6f, SwaySeconds = 0.3f;
    private const double FieldOfView = 60, HoldFieldOfView = 74, Near = 0.08, Far = 26_000;
    private const float LensSeconds = 1.4f;

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    /// <summary>Whether there is ground to stand on at a place yet.</summary>
    private readonly Func<Vector3, bool> firm;
    /// <summary>Where a body is that turns whoever it carries.</summary>
    private readonly Func<DynamicsBodyReference, Transform?> poses;
    private readonly CharacterControllerConfig config;
    private CharacterMotion motion;
    private Vector3 body;
    /// <summary>How far the eye is behind the feet, which take a step at once.</summary>
    private float lag;
    private ulong sequence;
    private bool arriving, swam;
    // What carries them, and where it was when it last did.
    private DynamicsBodyReference carrier;
    private Transform carried;
    private Quaternion tilt = Quaternion.Identity;
    private Ladder? ladder;
    private int stretch;
    // What they do in the coming step: over the ground by x and z, up or down, and off it.
    private Vector2 goes;
    private float rises;
    private bool jumps;
    private float bearing, pitch, yawSpeed, pitchSpeed;
    private double lens = FieldOfView;

    internal Watcher(IEngineContext engine, SpatialSession session, Func<Vector3, bool> firm, Func<DynamicsBodyReference, Transform?> poses)
    {
        (this.engine, this.session, this.firm, this.poses) = (engine, session, firm, poses);
        CharacterControllerConfig standard = engine.Spatial.DefaultCharacterControllerConfig();
        config = standard with
        {
            Shape = standard.Shape with { Radius = Radius },
            Ground = standard.Ground with { ForwardSpeed = WalkSpeed, BackwardSpeed = WalkSpeed, StrafeSpeed = WalkSpeed },
            Vertical = standard.Vertical with { Gravity = Gravity, JumpSpeed = JumpSpeed },
            ExternalMotion = standard.ExternalMotion with { AuthoredMass = Weight },
        };
    }

    internal Vector3 Eye { get; private set; }
    internal Vector3 Forward { get; private set; } = Vector3.UnitZ;
    internal CharacterMovementMode Moves { get; private set; }
    internal bool Grounded => motion.Grounded;
    internal Vector3 Feet => body - Vector3.UnitY * HalfHeight;
    /// <summary>What they give the bodies they stand on, climb and walk into, for the world's next step.</summary>
    internal DynamicsAnchorReaction[] Gives { get; private set; } = [];
    /// <summary>How wide the eye takes things in: under 1 for looking hard at something far.</summary>
    internal float Peer { get; set; } = 1;

    private float HalfHeight => config.Shape.StandingHeight / 2;

    /// <summary>Whether a body carries them: they stand on it, climb it, or jumped off it and have not landed.</summary>
    internal bool On(DynamicsBodyReference what) => carrier == what;

    /// <summary>Puts their feet at a place, facing a bearing and going with what they stand on.</summary>
    internal void PutAt(Vector3 feet, float faces, Vector3 velocity = default, DynamicsBodyReference on = default)
    {
        body = feet + Vector3.UnitY * HalfHeight;
        motion = new(Vector3.Zero, Vector3.Zero, false, CharacterStance.Standing, 0, 0, 0, false, 0, Vector3.Zero, Vector3.Zero,
            Quaternion.Identity, velocity, body.Y, body.Y, 0, 0);
        (bearing, pitch, yawSpeed, pitchSpeed, lag) = (faces, -0.05f, 0, 0, 0);
        (ladder, Gives, arriving, swam, Moves) = (null, [], on == default, false, CharacterMovementMode.Walking);
        (carrier, carried) = (on, poses(on) ?? default);
        tilt = Leans();
        Eye = body + Vector3.UnitY * EyeOverBody;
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
    internal void LookAt(Vector3 target, float seconds, float ease = LookSeconds)
    {
        Vector3 way = Vector3.Transform(target - Eye, Quaternion.Conjugate(tilt));
        float wantBearing = bearing + MathF.IEEERemainder(MathF.Atan2(way.X, way.Z) - bearing, MathF.Tau);
        float wantPitch = float.Clamp(MathF.Atan2(way.Y, new Vector2(way.X, way.Z).Length()), -LookMost, LookMost);
        Spring(ref bearing, ref yawSpeed, wantBearing, ease, seconds);
        Spring(ref pitch, ref pitchSpeed, wantPitch, ease, seconds);
    }

    /// <summary>Goes ahead and to the side by where they look, up or down in water and on a ladder, and off the ground.</summary>
    internal void Go(Vector2 planar, float rise, bool jump)
    {
        Vector2 ahead = new(MathF.Sin(bearing), MathF.Cos(bearing)), right = new(-ahead.Y, ahead.X);
        (goes, rises, jumps) = (ahead * planar.Y + right * planar.X, rise, jumps || jump);
    }

    /// <summary>Walks or swims toward a place. True once within <paramref name="near"/> of being over it.</summary>
    internal bool WalkTo(Vector2 place, float share, float rise = 0, float near = 1.1f)
    {
        Vector2 way = place - new Vector2(body.X, body.Z);
        float away = way.Length();
        if (away < near) return true;
        (goes, rises) = (way / away * (share * MathF.Min(away / SlowsWithin, 1)), rise);
        return false;
    }

    internal void Jump() => jumps = true;

    internal bool Climbs => ladder is not null;

    /// <summary>Takes hold of the nearest of some ladders, if one is within reach.</summary>
    internal bool TakeHold(IEnumerable<Ladder> of)
    {
        (float Away, Ladder On, int Stretch) best = (Reach, default, 0);
        foreach (Ladder one in of)
            for (int leg = 0; leg + 1 < one.Feet.Length; leg++)
            {
                if (poses(one.Body) is not { } pose) continue;
                Vector3 from = At(pose, one.Feet[leg]), along = At(pose, one.Feet[leg + 1]) - from;
                float share = float.Clamp(Vector3.Dot(Feet - from, along) / along.LengthSquared(), 0, 1), away = Vector3.Distance(Feet, from + along * share);
                if (away < best.Away) best = (away, one, leg);
            }
        if (best.Away >= Reach) return false;
        (ladder, stretch) = (best.On, best.Stretch);
        return true;
    }

    internal void LetGo() => ladder = null;

    /// <summary>One step on their own feet or arms, after the world's, so they meet what moves where it now is.</summary>
    /// <param name="ahead">How far the waves the world floats on are past this call's time.</param>
    internal void Step(DynamicsWorld world, Ocean ocean, float ahead, float seconds)
    {
        (Vector2 way, float rise, bool jump) = (goes, rises, jumps);
        (goes, rises, jumps) = (default, 0, false);
        if (arriving && !firm(body)) return;
        arriving = false;
        Carry(seconds);
        OceanSample water = engine.Ocean.Sample(ocean, body, ahead);
        // Who swims bobs at the surface, and goes on until it is shallow enough to stand.
        bool swims = ladder is null && water.Wet && water.Depth > WadeDepth && water.Surface - Feet.Y > (swam ? SwimDepth : WadeDepth);
        // The waves carry whoever swims. What the last one gave is theirs to lose once they stand.
        if (swam && !swims) motion = motion with { ControlledVelocity = motion.ControlledVelocity + motion.ExternalVelocity, ExternalVelocity = Vector3.Zero };
        swam = swims;
        if (swims)
        {
            float sunk = water.Surface + EyesOver - (body.Y + EyeOverBody), up = float.Clamp(sunk * Bobs, -1, 1);
            rise = rise == 0 && sunk < Surfaced ? up : MathF.Min(rise, up);
        }
        CharacterMovementRequest movement = ladder is { } on
            ? CharacterMovementRequest.Climb(Middle(on, stretch), Middle(on, stretch + 1), rise, ClimbSpeed, Holds, on.Body)
            : swims ? water.Swimming(body, rise, SwimSpeed, SwimAcceleration, WaterDrag, 1, WaterBuoyancy) : default;
        CharacterControllerCommand command = new(movement, new(0, way.Length()), MathF.PI - MathF.Atan2(way.X, way.Y), jump, false, false,
            swims ? water.Velocity : default, Vector3.Zero, seconds, ++sequence);
        CharacterStepReceipt step = engine.Spatial.ProposeCharacterStep(new(default, session, body, motion, default,
            ReadOnlyMemory<CharacterObstacle>.Empty, ReadOnlyMemory<CharacterMeshInstance>.Empty, CharacterDynamics.In(world), config, command));
        bool stood = motion.Grounded && step.Motion.Grounded;
        if (stood) lag -= step.Transform.Translation.Y - body.Y - step.Platform.CarriedDisplacement.Y;
        (body, motion, Moves) = (step.Transform.Translation, step.Motion, step.Movement.Mode);
        // The water carries what of them is in it: a raft bears the rest.
        float dry = water.Wet ? 1 - float.Clamp((water.Surface - Feet.Y) / config.Shape.StandingHeight, 0, 1) : 1;
        Gives = step.BodyTouchCount == 0 ? [] : engine.Spatial.ReadCharacterController(new(session)).BodyTouches.ToArray()
            .Select(touch => touch.Reaction with { Impulse = touch.Impulse with { Y = touch.Impulse.Y * dry } }).ToArray();
        Follow(step.Movement, rise);
        DynamicsBodyReference under = ladder?.Body ?? motion.SupportBody;
        if ((motion.Grounded || swims || ladder is not null) && under != carrier) (carrier, carried) = (under, poses(under) ?? default);
    }

    /// <summary>From one stretch of a ladder to the next, and off it at its ends.</summary>
    private void Follow(CharacterMovementFact climbs, float rise)
    {
        if (ladder is not { } on) return;
        if (!climbs.ClimbAttached) ladder = null;
        else if (rise > 0 && climbs.ClimbAtTop && ++stretch == on.Feet.Length - 1) ladder = null;
        else if (rise < 0 && climbs.ClimbAtBottom && --stretch < 0) ladder = null;
    }

    /// <summary>They turn with what carries them, and lean with it a little late.</summary>
    private void Carry(float seconds)
    {
        if (poses(carrier) is { } now)
        {
            bearing += MathF.IEEERemainder(Course(now) - Course(carried), MathF.Tau);
            carried = now;
        }
        tilt = Quaternion.Slerp(tilt, Leans(), 1 - MathF.Exp(-seconds / SwaySeconds));
    }

    private Quaternion Leans() => poses(carrier) is not { } deck ? Quaternion.Identity
        : Quaternion.Slerp(Quaternion.Identity, deck.Rotation * Quaternion.CreateFromAxisAngle(Vector3.UnitY, -Course(deck)), Sway);

    internal CameraDescriptor See(Coaster ship, float seconds)
    {
        // Steps and stones go by underfoot; the eye takes them softly, and keeps up with a fall.
        lag *= MathF.Exp(-seconds / EyeEase);
        Eye = body + Vector3.UnitY * (EyeOverBody + lag);
        Vector3 forward = new(MathF.Sin(bearing) * MathF.Cos(pitch), MathF.Sin(pitch), MathF.Cos(bearing) * MathF.Cos(pitch));
        Vector3 right = Vector3.Normalize(Vector3.Cross(forward, Vector3.UnitY));
        CameraBasis basis = new(Vector3.Transform(forward, tilt), Vector3.Transform(right, tilt), Vector3.Transform(Vector3.Cross(right, forward), tilt));
        Forward = basis.Forward;
        bool below = On(ship.Body) && ship.Within(Eye).Y < CoasterLook.DeckHeight;
        lens = double.Lerp(lens, (below ? HoldFieldOfView : FieldOfView) * Peer, 1 - Math.Exp(-seconds / LensSeconds));
        CameraQueries.TryLookAtPose(Vector3.Zero, basis.Forward, 0, out CameraPose pose);
        return new(pose with { Position = Eye }, CameraBasisMode.Explicit, basis, new(CameraProjectionKind.Perspective, lens, 0, Near, Far), CameraViewports.Full);
    }

    private float EyeOverBody => HalfHeight - EyeBelowCrown;
    /// <summary>A ladder is climbed by the middle of who climbs it.</summary>
    private Vector3 Middle(Ladder on, int at) => on.Feet[at] + Vector3.UnitY * HalfHeight;
    private static Vector3 At(Transform pose, Vector3 local) => pose.Translation + Vector3.Transform(local, pose.Rotation);

    private static float Course(Transform pose)
    {
        Vector3 bow = Vector3.Transform(Vector3.UnitZ, pose.Rotation);
        return MathF.Atan2(bow.X, bow.Z);
    }

    /// <summary>A critically damped spring that covers most of its way in <paramref name="ease"/> seconds.</summary>
    private static void Spring(ref float value, ref float speed, float target, float ease, float seconds)
    {
        float omega = 2 / ease, off = value - target, decay = MathF.Exp(-omega * seconds), carried = (speed + omega * off) * seconds;
        speed = (speed - omega * carried) * decay;
        value = target + (off + carried) * decay;
    }
}
