using System.Numerics;
using Rusty.Engine;

/// <summary>A character among loose pieces that have not come to rest: it meets them by their cells.</summary>
internal static class Walking
{
    private const uint Concrete = 1;
    private const float CellSize = 0.125f;
    private const float Density = 2400;
    private const float StepSeconds = 1f / 60;
    private const float CharacterMass = 80;
    private const int WalkSteps = 40, SlideSteps = 12;
    private static readonly Vector2 Stay = Vector2.Zero, Forward = new(0, 1);

    /// <summary>
    /// A slab leans away from the character and falls; walking at it, it is stopped by its face until that is no steeper than what it walks up.
    /// </summary>
    public static void IntoOneThatFalls(IEngineContext engine)
    {
        using SpatialSession ground = Falling.Ground(engine);
        using DynamicsWorld world = World(engine, ground);
        Quaternion leans = Quaternion.CreateFromAxisAngle(Vector3.UnitX, -25 * MathF.PI / 180);
        using VoxelBody slab = Loose(engine, world, new(16, 20, 2), new Transform(new Vector3(-1, 0.06f, -1), leans, Vector3.One), default);
        DynamicsBodyReference body = engine.VoxelBodies.Read(slab).DynamicsBody;

        Person person = new(engine, ground, new Vector3(0, 0, 0.6f));
        float walkable = engine.Spatial.DefaultCharacterControllerConfig().Surface.MaximumSlopeRadians;
        int stopped = 0;
        for (int step = 0; step < WalkSteps; step++)
        {
            engine.Dynamics.Step(new(world, StepSeconds, 1, default));
            Quaternion lies = engine.VoxelBodies.Read(slab).Transform.Rotation;
            if (MathF.PI / 2 - 2 * MathF.Atan2(MathF.Abs(lies.X), lies.W) <= walkable) break;
            CharacterStepReceipt receipt = person.Step(Forward, CharacterDynamics.In(world));
            Check.That(engine.VoxelBodies.Read(slab).State.Moving, "it is still loose");
            if (!receipt.BodyTouch.Present) continue;
            stopped++;
            Check.That(receipt.BodyTouchCount == 1 && receipt.BodyTouch.Body == body
                && receipt.BodyTouch.Kind == CharacterBodyTouchKind.Met && receipt.BodyTouch.Normal.Z > 0.5f,
                "it met the slab's face");
            CharacterControllerResult all = engine.Spatial.ReadCharacterController(new(ground));
            Check.That(all.BodyTouches.Length == 1 && all.BodyTouches.Span[0] == receipt.BodyTouch, "the readout tells the same");
        }
        Check.That(stopped > 10 && person.Position.Z > -1, "it did not come through");

        // Whoever leaves the world out meets none of its bodies.
        for (int step = 0; step < WalkSteps; step++) person.Step(Forward, default);
        Check.That(person.Position.Z < -1.5f, "nothing was in its way");
    }

    /// <summary>A slab slides over the ground with a character on it, which presses on it.</summary>
    public static void OnOneThatSlides(IEngineContext engine)
    {
        using SpatialSession ground = Falling.Ground(engine);
        using DynamicsWorld world = World(engine, ground);
        using VoxelBody slab = Loose(engine, world, new(16, 2, 16),
            new Transform(new Vector3(-1, 0.005f, -1), Quaternion.Identity, Vector3.One), new Vector3(1.5f, 0, 0));
        DynamicsBodyReference body = engine.VoxelBodies.Read(slab).DynamicsBody;

        Person person = new(engine, ground, new Vector3(0, 0.26f, 0));
        DynamicsAnchorReaction[] reactions = [default];
        for (int step = 0; step < SlideSteps; step++)
        {
            engine.Dynamics.StepWithReactions(new(world, StepSeconds, 1, default, reactions));
            CharacterStepReceipt receipt = person.Step(Stay, CharacterDynamics.In(world));
            Check.That(receipt.Ground.SourceKind == CharacterCollisionSourceKind.DynamicsBody
                && receipt.Ground.SourceBody == body && receipt.Motion.SupportBody == body, "it stands on the slab");
            if (step == 0) continue;
            Check.That(receipt.Platform.Body == body && receipt.Platform.CarriedDisplacement.X > 0, "which carries it");
            reactions[0] = receipt.BodyTouch.Reaction;
            float weight = CharacterMass * engine.Spatial.DefaultCharacterControllerConfig().Vertical.Gravity * StepSeconds;
            Check.That(reactions[0].Present && MathF.Abs(reactions[0].Impulse.Y + weight) < 0.05f, "it presses on it with its weight");
        }
        Check.That(person.Position.X > 0.1f, "it went along");
    }

    /// <summary>What a character stands on breaks before the step in which it was to feel that: nothing is left to push.</summary>
    public static void OnOneThatGoes(IEngineContext engine)
    {
        using SpatialSession ground = Falling.Ground(engine);
        using DynamicsWorld world = World(engine, ground);
        Transform at = new(new Vector3(-1, 0.005f, -1), Quaternion.Identity, Vector3.One);
        Person person = new(engine, ground, new Vector3(0, 0.26f, 0));
        DynamicsAnchorReaction push;
        using (VoxelBody slab = Loose(engine, world, new(16, 2, 16), at, default))
        {
            engine.Dynamics.Step(new(world, StepSeconds, 1, default));
            push = person.Step(Stay, CharacterDynamics.In(world)).BodyTouch.Reaction;
            Check.That(push.Present && push.Impulse.Y < 0, "it presses on the slab");
        }
        DynamicsStepReceipt receipt = engine.Dynamics.StepWithReactions(new(world, StepSeconds, 1, default, new[] { push }));
        Check.That(receipt.BodyCount == 0, "the world goes on without the slab");
    }

    private static DynamicsWorld World(IEngineContext engine, SpatialSession ground)
    {
        DynamicsWorld world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.BindWorldCollision(new(world, ground));
        return world;
    }

    private static VoxelBody Loose(IEngineContext engine, DynamicsWorld world, VoxelBodyCell size, Transform at, Vector3 velocity)
    {
        uint[] cells = new uint[size.X * size.Y * size.Z];
        Array.Fill(cells, Concrete);
        VoxelBody body = engine.VoxelBodies.Create(new(size, CellSize, at.Translation, cells));
        engine.VoxelBodies.SetPose(new(body, at));
        engine.VoxelBodies.Bind(new(body, world, new VoxelBodyProperties(Density) with { LinearVelocity = velocity }));
        return body;
    }

    private sealed class Person
    {
        private readonly IEngineContext engine;
        private readonly SpatialSession ground;
        private readonly CharacterControllerConfig config;
        private CharacterMotion motion;
        private ulong sequence;

        public Person(IEngineContext engine, SpatialSession ground, Vector3 feet)
        {
            this.engine = engine;
            this.ground = ground;
            config = engine.Spatial.DefaultCharacterControllerConfig();
            Position = feet + Vector3.UnitY * (config.Shape.StandingHeight / 2 + config.Shape.ContactSkin);
            motion = new CharacterMotion() with { FallOriginY = Position.Y, PeakY = Position.Y };
        }

        public Vector3 Position { get; private set; }

        public CharacterStepReceipt Step(Vector2 intent, CharacterDynamics dynamics)
        {
            CharacterControllerCommand command = new(intent, 0, false, false, false, Vector3.Zero, Vector3.Zero, StepSeconds, ++sequence);
            CharacterStepReceipt receipt = engine.Spatial.ProposeCharacterStep(new CharacterStepRequest(
                ground, Position, motion, default, default, default, config, command) with { Dynamics = dynamics });
            Position = receipt.Transform.Translation;
            motion = receipt.Motion;
            return receipt;
        }
    }
}
