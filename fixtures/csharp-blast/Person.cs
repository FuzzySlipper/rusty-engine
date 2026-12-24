using System.Numerics;
using Rusty.Engine;

namespace CsharpBlast;

/// <summary>Whoever walks about in the house. They are no body of the Dynamics world, so the game pushes them itself.</summary>
internal sealed class Person
{
    private const float WalkSpeed = 3, RunSpeed = 5, EyeBelowCrown = 0.14f, OverFloor = 0.05f;
    /// <summary>What a blast pushes on: cubic metres, square metres they show its wind, and kilograms.</summary>
    private const float Volume = 0.07f, Shows = 0.65f, Mass = 75;
    private const float Throws = 3;

    private readonly IEngineContext engine;
    private readonly CharacterControllerConfig config;
    private readonly BlastExposure exposure = new();
    private CharacterMotion motion;
    private Vector3 middle;
    private float yaw;
    private ulong sequence;

    public Person(IEngineContext engine, Vector3 feet)
    {
        this.engine = engine;
        CharacterControllerConfig standard = engine.Spatial.DefaultCharacterControllerConfig();
        config = standard with { Ground = standard.Ground with { ForwardSpeed = RunSpeed, BackwardSpeed = RunSpeed, StrafeSpeed = RunSpeed } };
        middle = feet + Vector3.UnitY * (config.Shape.StandingHeight / 2 + OverFloor);
        motion = new(Vector3.Zero, Vector3.Zero, false, CharacterStance.Standing, 0, 0, 0, false, 0, Vector3.Zero, Vector3.Zero,
            Quaternion.Identity, Vector3.Zero, middle.Y, middle.Y, 0, 0);
    }

    public Vector3 Eye => middle + Vector3.UnitY * (config.Shape.StandingHeight / 2 - EyeBelowCrown);
    public Transform Pose => new(middle, Quaternion.CreateFromAxisAngle(Vector3.UnitY, -yaw), Vector3.One);

    /// <summary>The last front that came by, and how long ago.</summary>
    public (BlastHit Hit, float Since) Struck { get; private set; } = (default, float.PositiveInfinity);

    public void Step(House house, Vector2 planar, float facing, bool run, bool jump, float seconds)
    {
        yaw = facing;
        exposure.Step(engine.Blast, house.Blast, middle);
        Vector3 push = exposure.Push(Volume, Shows) * (Throws / Mass);
        Struck = exposure.TryTake(out BlastHit hit) ? (hit, 0) : Struck with { Since = Struck.Since + seconds };
        CharacterControllerCommand command = new(default, planar * (run ? 1 : WalkSpeed / RunSpeed), yaw, jump, false, false, Vector3.Zero, push, seconds, ++sequence);
        CharacterStepReceipt step = engine.Spatial.ProposeCharacterStep(new(default, house.Session, middle, motion, default,
            ReadOnlyMemory<CharacterObstacle>.Empty, ReadOnlyMemory<CharacterMeshInstance>.Empty, config, command));
        (middle, motion) = (step.Transform.Translation, step.Motion);
    }
}
