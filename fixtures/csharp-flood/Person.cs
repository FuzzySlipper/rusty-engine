using System.Numerics;
using Rusty.Engine;

namespace CsharpFlood;

/// <summary>Whoever is in the works on their own feet: walks, wades, swims and dives, and the current carries them.</summary>
internal sealed class Person
{
    private const float WalkSpeed = 3, RunSpeed = 5, SwimSpeed = 2, SwimAcceleration = 8, WaterDrag = 2, Buoyancy = 1.05f;
    /// <summary>Deeper than this at the feet, one swims.</summary>
    private const float WadeDepth = 0.8f;
    private const float EyeBelowCrown = 0.14f, OverFloor = 0.05f;
    private const ulong GateEntity = 1, GrateEntity = 2, FirstCrate = 10;

    private readonly IEngineContext engine;
    private readonly CharacterControllerConfig config;
    private CharacterMotion motion;
    private Vector3 middle;
    private float yaw;
    private ulong sequence;

    public Person(IEngineContext engine)
    {
        this.engine = engine;
        CharacterControllerConfig standard = engine.Spatial.DefaultCharacterControllerConfig();
        config = standard with { Ground = standard.Ground with { ForwardSpeed = RunSpeed, BackwardSpeed = RunSpeed, StrafeSpeed = RunSpeed } };
    }

    public Vector3 Feet => middle - Vector3.UnitY * (config.Shape.StandingHeight / 2 - OverFloor);
    public Vector3 Eye => middle + Vector3.UnitY * (config.Shape.StandingHeight / 2 - EyeBelowCrown);
    public bool Swims { get; private set; }

    /// <summary>How they stand, or lie in the water, about their middle.</summary>
    public (Vector3 Middle, Quaternion Turn) Pose
    {
        get
        {
            const float prone = 1.2f;
            return (middle, Quaternion.CreateFromYawPitchRoll(-yaw, Swims ? -prone : 0, 0));
        }
    }

    public void PutAt(Vector3 feet)
    {
        middle = feet + Vector3.UnitY * (config.Shape.StandingHeight / 2 + OverFloor);
        motion = new(Vector3.Zero, Vector3.Zero, false, CharacterStance.Standing, 0, 0, 0, false, 0, Vector3.Zero, Vector3.Zero,
            Quaternion.Identity, Vector3.Zero, middle.Y, middle.Y, 0, 0);
    }

    /// <param name="planar">To the right and ahead, by where they look.</param>
    /// <param name="rise">Up or down through the water.</param>
    public void Step(Works works, Crates crates, Vector2 planar, float rise, float facing, bool run, bool jump, float seconds)
    {
        PlaceWaterSample water = engine.PlaceWater.Sample(works.Place, Feet);
        yaw = facing;
        Swims = water.Wet && water.Depth > WadeDepth;
        CharacterMovementRequest movement = Swims ? water.Swimming(Feet, rise, SwimSpeed, SwimAcceleration, WaterDrag, 1, Buoyancy) : default;
        static CharacterObstacle Met(ulong entity, VoxelPlaceSolid solid) =>
            new(entity, new(solid.Center, solid.Rotation, Vector3.One), -solid.HalfExtents, solid.HalfExtents, true, default, default);
        List<CharacterObstacle> met = [Met(GateEntity, works.Gate), Met(GrateEntity, works.Grate)];
        ulong entity = FirstCrate;
        foreach ((Transform at, DynamicsReadout moves) in crates.Read())
            met.Add(new(entity++, at with { Scale = Vector3.One }, at.Scale / -2, at.Scale / 2, true, moves.LinearVelocity, moves.AngularVelocity));
        CharacterControllerCommand command = new(movement, planar * (run || Swims ? 1 : WalkSpeed / RunSpeed), yaw, jump && !Swims, false, false,
            water.Wet ? water.Velocity : default, Vector3.Zero, seconds, ++sequence);
        CharacterStepReceipt step = engine.Spatial.ProposeCharacterStep(new(default, works.Session, middle, motion, default,
            met.ToArray(), ReadOnlyMemory<CharacterMeshInstance>.Empty, config, command));
        (middle, motion) = (step.Transform.Translation, step.Motion);
    }
}
