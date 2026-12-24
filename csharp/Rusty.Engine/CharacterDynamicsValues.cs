namespace Rusty.Engine;

public readonly partial record struct DynamicsWorldReference
{
    public DynamicsWorldReference(DynamicsWorld world) : this(world.Handle.Value) { }

    /// <summary>A handle names its world wherever a reference is taken.</summary>
    public static implicit operator DynamicsWorldReference(DynamicsWorld world) => new(world);
}

public readonly partial record struct CharacterDynamics
{
    /// <summary>The <see cref="SolidMass"/> of <see cref="In"/>, in kilograms.</summary>
    public const float DefaultSolidMass = 20;

    /// <summary>
    /// A character among all the bodies of a world. Those of 20 kg and more stop it and hold it up;
    /// it goes through what is lighter and its receipt says so.
    /// </summary>
    public static CharacterDynamics In(DynamicsWorld world) =>
        new(world, uint.MaxValue, default, DefaultSolidMass);
}

public readonly partial record struct CharacterBodyTouch
{
    /// <summary>The body.</summary>
    public DynamicsBodyReference Body => Anchor.Body;

    /// <summary>
    /// What the character gives the body, for <c>Dynamics.StepWithReactions</c>. Leave it out and the
    /// body does not feel the character; <c>with</c> another impulse makes a kick of it.
    /// </summary>
    public DynamicsAnchorReaction Reaction => new(Present, Anchor, Impulse);
}
