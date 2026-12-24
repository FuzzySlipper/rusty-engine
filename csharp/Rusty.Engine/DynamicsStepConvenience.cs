using System;

namespace Rusty.Engine;

public readonly partial record struct DynamicsStepAndReadRequest
{
    /// <summary>A step in which no character gives a body anything.</summary>
    public DynamicsStepAndReadRequest(DynamicsWorld World, float StepSeconds, uint Steps,
        ReadOnlyMemory<DynamicsAction> Actions, ReadOnlyMemory<DynamicsBody> Bodies)
        : this(World, StepSeconds, Steps, Actions, Bodies, ReadOnlyMemory<DynamicsAnchorReaction>.Empty)
    {
    }
}
