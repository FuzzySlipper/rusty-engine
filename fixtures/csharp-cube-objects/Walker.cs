using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeObjects;

/// <summary>Whoever walks the house, by the Engine's character steps among its things: they push what they walk against, and it stands in their way.</summary>
internal sealed class Walker
{
    private const float WalkSpeed = 2.6f, RunShare = 1.8f, Radius = 0.25f, StepHeight = 0.3f, SnapDistance = 0.25f, EyeBelowCrown = 0.14f, EyeEase = 0.07f, Weight = 80;
    /// <summary>Kilograms from which a thing stops them. A chair does; a bottle on the floor is stepped through.</summary>
    private const float Notices = 6;
    /// <summary>How near is there, on a way that they are sent.</summary>
    private const float Arrives = 0.12f;

    private readonly IEngineContext engine;
    private readonly CharacterControllerConfig config;
    private CharacterMotion motion;
    private Vector3 body;
    private float height;
    private ulong sequence;

    public Walker(IEngineContext engine, Vector3 feet)
    {
        this.engine = engine;
        CharacterControllerConfig standard = engine.Spatial.DefaultCharacterControllerConfig();
        config = standard with
        {
            Shape = standard.Shape with { Radius = Radius },
            Ground = standard.Ground with { ForwardSpeed = WalkSpeed, BackwardSpeed = WalkSpeed, StrafeSpeed = WalkSpeed },
            Surface = standard.Surface with { MaximumStepHeight = StepHeight, FloorSnapDistance = SnapDistance },
            ExternalMotion = standard.ExternalMotion with { AuthoredMass = Weight },
        };
        Stand(feet);
    }

    public Vector3 Eye => new(body.X, height + config.Shape.StandingHeight / 2 - EyeBelowCrown, body.Z);

    /// <summary>Where they are sent, until they are there.</summary>
    public Vector2? Goes { get; set; }

    /// <summary>What they gave to the things they walked against, for the next step of the world.</summary>
    public DynamicsAnchorReaction[] Pushes { get; private set; } = [];

    public void Stand(Vector3 feet)
    {
        body = feet + new Vector3(0, config.Shape.StandingHeight / 2 + 0.02f, 0);
        (height, Goes, Pushes) = (body.Y, null, []);
        motion = new(Vector3.Zero, Vector3.Zero, false, CharacterStance.Standing, 0, 0, 0, false, 0, Vector3.Zero, Vector3.Zero,
            Quaternion.Identity, Vector3.Zero, body.Y, body.Y, 0, 0);
    }

    /// <summary>One step, after the world's: they meet what moves where it now is.</summary>
    public void Step(SpatialSession session, DynamicsWorld world, Vector2 planar, float yaw, bool run, bool jump, float seconds)
    {
        if (Goes is { } there)
        {
            Vector2 way = there - new Vector2(body.X, body.Z);
            if (way.Length() < Arrives) Goes = null;
            else (planar, yaw) = (Vector2.UnitY, MathF.Atan2(way.X, -way.Y));
        }
        float pace = WalkSpeed * (run ? RunShare : 1);
        CharacterControllerConfig now = config with { Ground = config.Ground with { ForwardSpeed = pace, BackwardSpeed = pace, StrafeSpeed = pace } };
        CharacterStepReceipt step = engine.Spatial.ProposeCharacterStep(new(default, session, body, motion, default,
            ReadOnlyMemory<CharacterObstacle>.Empty, ReadOnlyMemory<CharacterMeshInstance>.Empty, CharacterDynamics.In(world) with { SolidMass = Notices }, now,
            new CharacterControllerCommand(planar, yaw, jump, false, false, Vector3.Zero, Vector3.Zero, seconds, ++sequence)));
        (body, motion) = (step.Transform.Translation, step.Motion);
        Pushes = step.BodyTouchCount == 0 ? [] : [.. engine.Spatial.ReadCharacterController(new(session)).BodyTouches.ToArray().Select(touch => touch.Reaction)];
        // The eye takes small steps softly, and keeps up with a fall.
        height = motion.Grounded ? float.Lerp(height, body.Y, 1 - MathF.Exp(-seconds / EyeEase)) : body.Y;
    }
}
