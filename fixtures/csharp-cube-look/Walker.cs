using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeLook;

/// <summary>Whoever walks a scene, by the Engine's character steps; or flies, for a look from anywhere.</summary>
internal sealed class Walker
{
    private const float WalkSpeed = 3.2f, RunShare = 1.8f, FlySpeed = 6, StepHeight = 0.34f, SnapDistance = 0.3f, EyeBelowCrown = 0.14f, EyeEase = 0.07f, Clearance = 0.02f;

    private readonly IEngineContext engine;
    private readonly CharacterControllerConfig config;
    private CharacterMotion motion;
    private Vector3 body;
    private float height;
    private ulong sequence;

    public Walker(IEngineContext engine, CubeWorld world, Vector3 eye)
    {
        this.engine = engine;
        CharacterControllerConfig standard = engine.Spatial.DefaultCharacterControllerConfig();
        config = standard with
        {
            Ground = standard.Ground with { ForwardSpeed = WalkSpeed, BackwardSpeed = WalkSpeed, StrafeSpeed = WalkSpeed },
            Surface = standard.Surface with { MaximumStepHeight = StepHeight, FloorSnapDistance = SnapDistance },
        };
        PlaceEye(world, eye);
    }

    public bool Flies { get; set; }
    public Vector3 Eye => new(body.X, height + EyeOverBody, body.Z);

    private float EyeOverBody => config.Shape.StandingHeight / 2 - EyeBelowCrown;

    /// <summary>Puts the walker on the ground under a place, or right there when flying.</summary>
    public void PlaceEye(CubeWorld world, Vector3 eye)
    {
        float ground = world.GroundUnder(eye, config.Shape.Radius) + Clearance + config.Shape.StandingHeight / 2;
        body = eye with { Y = Flies ? eye.Y - EyeOverBody : ground };
        height = body.Y;
        motion = new(Vector3.Zero, Vector3.Zero, false, CharacterStance.Standing, 0, 0, 0, false, 0, Vector3.Zero, Vector3.Zero,
            Quaternion.Identity, Vector3.Zero, body.Y, body.Y, 0, 0);
    }

    public void Step(SpatialSession session, Vector2 planar, LookReceipt facing, float yaw, bool run, bool jump, float seconds)
    {
        float pace = run ? RunShare : 1;
        if (Flies)
        {
            body += (facing.Forward * planar.Y + facing.Right * planar.X) * (FlySpeed * pace * seconds);
            height = body.Y;
            return;
        }
        CharacterControllerConfig now = config with
        {
            Ground = config.Ground with { ForwardSpeed = WalkSpeed * pace, BackwardSpeed = WalkSpeed * pace, StrafeSpeed = WalkSpeed * pace },
        };
        CharacterStepReceipt step = engine.Spatial.ProposeCharacterStep(new(default, session, body, motion, default,
            ReadOnlyMemory<CharacterObstacle>.Empty, ReadOnlyMemory<CharacterMeshInstance>.Empty, now,
            new CharacterControllerCommand(planar, yaw, jump, false, false, Vector3.Zero, Vector3.Zero, seconds, ++sequence)));
        (body, motion) = (step.Transform.Translation, step.Motion);
        // The eye takes small steps softly, and keeps up with a fall.
        height = motion.Grounded ? float.Lerp(height, body.Y, 1 - MathF.Exp(-seconds / EyeEase)) : body.Y;
    }
}
