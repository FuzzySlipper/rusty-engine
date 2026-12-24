using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>Whoever plays, on their own feet: walks, wades, swims, and is pushed by a blast.</summary>
internal sealed class Visitor
{
    private const float WalkSpeed = 3, RunSpeed = 5.5f, SwimSpeed = 2, SwimAcceleration = 8, WaterDrag = 2, Buoyancy = 1.05f, WadeDepth = 0.8f, EyeBelowCrown = 0.14f, OverFloor = 0.05f;
    private const float Volume = 0.07f, Shows = 0.65f, Mass = 75, Throws = 2.5f;
    private const ulong FirstThing = 1_000;

    private readonly IEngineContext engine;
    private readonly CharacterControllerConfig config;
    private readonly BlastExposure exposure = new();
    private CharacterMotion motion;
    private Vector3 middle;
    private ulong sequence;

    public Visitor(IEngineContext engine, Vector3 feet)
    {
        this.engine = engine;
        CharacterControllerConfig standard = engine.Spatial.DefaultCharacterControllerConfig();
        config = standard with { Ground = standard.Ground with { ForwardSpeed = RunSpeed, BackwardSpeed = RunSpeed, StrafeSpeed = RunSpeed } };
        PutAt(feet);
    }

    public Vector3 Eye => middle + Vector3.UnitY * (config.Shape.StandingHeight / 2 - EyeBelowCrown);
    public Vector3 Feet => middle - Vector3.UnitY * (config.Shape.StandingHeight / 2 + OverFloor);
    public bool Under { get; private set; }
    /// <summary>The last front that came by, and how long ago.</summary>
    public (BlastHit Hit, float Since) Struck { get; private set; } = (default, float.PositiveInfinity);

    public void PutAt(Vector3 feet)
    {
        middle = feet + Vector3.UnitY * (config.Shape.StandingHeight / 2 + OverFloor);
        motion = new(Vector3.Zero, Vector3.Zero, false, CharacterStance.Standing, 0, 0, 0, false, 0, Vector3.Zero, Vector3.Zero, Quaternion.Identity, Vector3.Zero, middle.Y, middle.Y, 0, 0);
    }

    public void Step(Quarter quarter, Things things, Vector2 planar, float rise, float facing, bool run, bool jump, float seconds)
    {
        const float near = 3;
        ReadOnlySpan<PlaceWaterSample> water = engine.PlaceWater.Sample(new(quarter.Place, new[] { Feet, Eye })).Span;
        Under = water[1].Wet;
        bool swims = water[0].Wet && water[0].Depth > WadeDepth;
        exposure.Step(engine.Blast, quarter.Blast, middle);
        Vector3 push = exposure.Push(Volume, Shows) * (Throws / Mass);
        Struck = exposure.TryTake(out BlastHit hit) ? (hit, 0) : Struck with { Since = Struck.Since + seconds };
        List<CharacterObstacle> met = [];
        ulong entity = FirstThing;
        void Met(VoxelPlaceSolid solid) => met.Add(new(entity++, new(solid.Center, solid.Rotation, Vector3.One), -solid.HalfExtents, solid.HalfExtents, true, default, default));
        Met(quarter.Gate);
        for (int door = 0; door < Plan.Doors.Length; door++)
            if (!quarter.Gone[door] && Vector3.Distance(Plan.Doors[door].Shut.Middle, middle) < near) Met(quarter.Leaf(door));
        foreach (Thing thing in things.All)
            if (thing.Kind is not (Kind.Plank or Kind.Brick or Kind.Grenade) && Vector3.DistanceSquared(thing.At.Translation, middle) < near * near)
                met.Add(new(entity++, thing.At with { Scale = Vector3.One }, thing.At.Scale / -2, thing.At.Scale / 2, true, default, default));
        CharacterMovementRequest movement = swims ? water[0].Swimming(Feet, rise, SwimSpeed, SwimAcceleration, WaterDrag, 1, Buoyancy) : default;
        CharacterControllerCommand command = new(movement, planar * (run || swims ? 1 : WalkSpeed / RunSpeed), facing, jump && !swims, false, false, water[0].Wet ? water[0].Velocity : default, push, seconds, ++sequence);
        CharacterStepReceipt step = engine.Spatial.ProposeCharacterStep(new(default, quarter.Session, middle, motion, default, met.ToArray(), ReadOnlyMemory<CharacterMeshInstance>.Empty, config, command));
        (middle, motion) = (step.Transform.Translation, step.Motion);
    }
}
