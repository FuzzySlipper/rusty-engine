using System.Numerics;
using Rusty.Engine;

namespace CsharpVoyage;

/// <summary>A place and a course on the chart: metres east and south-to-north, and the bow's bearing in radians from +z toward +x.</summary>
internal readonly record struct Berth(Vector2 Place, float Course);

/// <summary>
/// A 30 m coaster in the Dynamics world: a laden body floated by its hull's cells, pushed by a screw and
/// turned by a rudder. The waves do the rest.
/// </summary>
internal sealed class Coaster : IDisposable
{
    /// <summary>Ids for each ship: its hull, the lantern in its hold, and the barrels.</summary>
    public static readonly ulong Ids = 2 + (ulong)Barrels.Count;
    private const float MassHeight = 1.9f, RollGyration = 0.38f, PitchGyration = 0.25f;
    private const int Along = 12, Up = 2, Across = 3;
    private const float Thrust = 62_000, AsternShare = 0.5f, ThrottlePerSecond = 0.35f, RudderPerSecond = 0.9f;
    /// <summary>The rudder's turning moment for each metre a second squared of water past it, and from the screw's wash.</summary>
    private const float RudderMoment = 52_000, WashMoment = 420_000;
    private const float Friction = 0.5f;
    private const float CourseGain = 1.6f, CourseDamping = 7;
    private static readonly HullDisplacement Laden = CoasterLook.Hull.At(CoasterLook.Draft);
    private static readonly float Mass = DynamicsOceanEntry.SeaWaterDensity * Laden.Volume;

    private readonly IEngineContext engine;
    private readonly ulong firstId;
    private readonly Barrels barrels;
    private Vector2 lanternSwing, lanternSpeed;
    private Vector3 lastVelocity;

    public Coaster(IEngineContext engine, DynamicsWorld world, ulong firstId, CoasterLook look, Berth berth)
    {
        this.engine = engine;
        this.firstId = firstId;
        float roll = Mass * Squared(RollGyration * CoasterLook.Beam), pitch = Mass * Squared(PitchGyration * CoasterLook.Length);
        DynamicsMassPolicy laden = new(DynamicsMassPolicyKind.Explicit, new DynamicsExplicitMassProperties(
            Laden.Center with { Y = MassHeight - CoasterLook.Depth / 2 }, new Vector3(pitch, pitch, roll), Quaternion.Identity));
        Body = engine.Dynamics.CreateBody(world, At(berth), look.Body, new DynamicsBodyProperties(Mass, laden, default, default, default,
            0, 0, 1, Friction, 0, uint.MaxValue, uint.MaxValue, true, false, false));
        engine.Dynamics.SetHull(Body, CoasterLook.Hull.Cells(Along, Up, Across), DynamicsHullDrag.Ship);
        engine.Ocean.SetDryVolumes(firstId, CoasterLook.Hull.Inside(CoasterLook.Planking));
        Pose = At(berth);
        barrels = new(engine, world, firstId + 2, Pose);
    }

    public DynamicsBody Body { get; }
    /// <summary>What is loose aboard, for the world to read with her.</summary>
    public IEnumerable<DynamicsBody> Cargo => barrels.Bodies;
    /// <summary>Each barrel's place in the ship.</summary>
    public IEnumerable<Vector3> CargoAboard => barrels.Aboard(Pose);
    public Transform Pose { get; private set; }
    public Vector3 Velocity { get; private set; }
    public Vector3 Turning { get; private set; }
    public float Submerged { get; private set; }
    /// <summary>The engine's telegraph from −1, full astern, to 1, full ahead, and the rudder from −1, to starboard, to 1, to port.</summary>
    public float Throttle { get; private set; }
    public float Rudder { get; private set; }

    public Vector3 Bow => Vector3.Transform(Vector3.UnitZ, Pose.Rotation);
    public float Course => MathF.Atan2(Bow.X, Bow.Z);
    public float Speed => Vector3.Dot(Velocity, Bow);
    /// <summary>How far it lies over, in radians: to starboard above zero.</summary>
    public float Roll => MathF.Asin(float.Clamp(Vector3.Transform(Vector3.UnitX, Pose.Rotation).Y, -1, 1));
    public float Pitch => MathF.Asin(float.Clamp(Bow.Y, -1, 1));

    public Vector3 Aboard(Vector3 local) => Pose.Translation + Vector3.Transform(local, Pose.Rotation);
    /// <summary>A place in the world as the ship has it.</summary>
    public Vector3 Within(Vector3 place) => Vector3.Transform(place - Pose.Translation, Quaternion.Conjugate(Pose.Rotation));

    /// <summary>Moves the telegraph and the rudder toward where the hands on them want them.</summary>
    public void Handle(float throttle, float rudder, float seconds)
    {
        Throttle = Toward(Throttle, float.Clamp(throttle, -1, 1), ThrottlePerSecond * seconds);
        Rudder = Toward(Rudder, float.Clamp(rudder, -1, 1), RudderPerSecond * seconds);
    }

    /// <summary>Steers for a course as a helmsman does: against the swing, not against each wave.</summary>
    public void Steer(float course, float throttle, float seconds)
    {
        float off = MathF.IEEERemainder(course - Course, MathF.Tau);
        Handle(throttle, CourseGain * off - CourseDamping * Turning.Y, seconds);
    }

    /// <summary>What the screw and the rudder do to it during the coming step.</summary>
    public DynamicsAction Drive()
    {
        float push = Throttle * Thrust * (Throttle < 0 ? AsternShare : 1);
        float moment = Rudder * (RudderMoment * Speed * MathF.Abs(Speed) + WashMoment * MathF.Max(Throttle, 0));
        // A capsized or beached screw turns in air.
        float bite = float.Clamp(Submerged * 6, 0, 1);
        return new(Body, Bow * push * bite, Vector3.UnitY * moment * bite, default, default, true);
    }

    public void Follow(DynamicsReadout readout, ReadOnlySpan<DynamicsBodyFact> cargo, float seconds)
    {
        barrels.Follow(cargo);
        Pose = readout.Transform;
        Velocity = readout.LinearVelocity;
        Turning = readout.AngularVelocity;
        Submerged = readout.Water.SubmergedFraction;
        SwingLantern(seconds);
    }

    public void PutAt(Berth berth, float speed = 0)
    {
        Transform at = At(berth);
        Vector3 bow = Vector3.Transform(Vector3.UnitZ, at.Rotation);
        engine.Dynamics.Reset(new(Body, at, bow * speed, default, false));
        (Pose, Velocity, Turning, Rudder) = (at, bow * speed, default, 0);
        (lanternSwing, lanternSpeed, lastVelocity) = (default, default, Velocity);
        barrels.Stow(Pose, Velocity);
    }

    /// <summary>The ship, what rolls about in its hold, and the lantern hanging plumb there.</summary>
    public IEnumerable<AppearanceFact> Facts(CoasterLook look)
    {
        foreach (AppearanceFact barrel in barrels.Facts(look.Barrel)) yield return barrel;
        yield return new(firstId, false, 0, Pose, look.Ship, true, RenderLayer.Scene, ShadowCasting.Cast);
        Transform hung = new(Aboard(CoasterLook.LanternHook), LanternTurn(), Vector3.One);
        yield return new(firstId + 1, false, 0, hung, look.Lantern, true, RenderLayer.Scene, ShadowCasting.None);
    }

    public Vector3 LanternFlame => Aboard(CoasterLook.LanternHook) + Vector3.Transform(new(0, -CoasterLook.LanternDrop - 0.1f, 0), LanternTurn());

    public void Dispose()
    {
        engine.Ocean.SetDryVolumes(firstId);
        barrels.Dispose();
        Body.Dispose();
    }

    private Quaternion LanternTurn() =>
        Quaternion.CreateFromAxisAngle(Vector3.UnitX, -lanternSwing.Y) * Quaternion.CreateFromAxisAngle(Vector3.UnitZ, lanternSwing.X)
        * Quaternion.CreateFromAxisAngle(Vector3.UnitY, Course);

    /// <summary>A pendulum in the scene's axes, driven by how its hook is flung about.</summary>
    private void SwingLantern(float seconds)
    {
        const float gravity = 9.81f, length = CoasterLook.LanternDrop + 0.1f, drag = 0.9f, furthest = 1.1f;
        Vector3 hook = Velocity + Vector3.Cross(Turning, Vector3.Transform(CoasterLook.LanternHook, Pose.Rotation));
        Vector3 flung = (hook - lastVelocity) / seconds;
        lastVelocity = hook;
        Vector2 pull = -new Vector2(flung.X, flung.Z) / length - lanternSwing * ((gravity + flung.Y) / length) - lanternSpeed * drag;
        lanternSpeed += pull * seconds;
        lanternSwing = Vector2.Clamp(lanternSwing + lanternSpeed * seconds, new(-furthest), new(furthest));
    }

    private static Transform At(Berth berth) => new(new Vector3(berth.Place.X, CoasterLook.Depth / 2 - CoasterLook.Draft, berth.Place.Y),
        Quaternion.CreateFromAxisAngle(Vector3.UnitY, berth.Course), Vector3.One);

    private static float Toward(float from, float to, float most) => from + float.Clamp(to - from, -most, most);
    private static float Squared(float value) => value * value;
}
