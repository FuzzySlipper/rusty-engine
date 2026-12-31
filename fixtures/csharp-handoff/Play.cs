using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>A scene that is played: the square, the crowd of two and what passes between them, one step at a time.</summary>
internal sealed class Play : IDisposable
{
    public const float Step = 1f / 60;
    private const ulong Giver = 1, Receiver = 2;

    private readonly IEngineContext engine;
    private readonly Crowd crowd;
    private readonly CrowdWalker[] walkers = new CrowdWalker[2];
    private int edits;

    public Play(IEngineContext engine, Scene scene, Formation formation, HandTimes times, HandoffRules rules, IHands hands, Gait giver, Gait receiver)
    {
        (this.engine, Scene) = (engine, scene);
        Square = new(engine);
        for (int id = 0; id < scene.Barrels.Length; id++) Square.Put(id, scene.Barrels[id]);
        crowd = engine.Crowd.Create(Square.Session, CrowdStepping.Product);
        Planner = new(engine, Square, new MeetingTaste());
        Handoff = new(Square, Planner, formation, times, rules, hands, scene.Giver, scene.Receiver, new(engine, crowd, Giver, giver), new(engine, crowd, Receiver, receiver));
    }

    public Scene Scene { get; }
    public Square Square { get; }
    public MeetingPlanner Planner { get; }
    public Handoff Handoff { get; }
    public float Seconds => Handoff.Steps * Step;

    public void Advance()
    {
        while (edits < Scene.Edits.Length && Scene.Edits[edits].At <= Seconds)
        {
            Edit edit = Scene.Edits[edits++];
            if (edit.Barrel is Barrel barrel) Square.Put(edit.Id, barrel);
            else Square.Take(edit.Id);
        }
        engine.Crowd.Step(crowd, Step);
        Handoff.Step(engine.Crowd.ReadWalkers(crowd, walkers).Span, Step);
    }

    public void Dispose()
    {
        crowd.Dispose();
        Square.Dispose();
    }
}
