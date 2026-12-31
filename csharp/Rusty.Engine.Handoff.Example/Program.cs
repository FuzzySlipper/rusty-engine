using System.Numerics;
using CsharpHandoff;
using Rusty.Engine;
using Rusty.Engine.Testing;

const float Patience = 90, StopsWithin = 0.001f, LooksWithin = 0.011f, KeepsClear = 0.28f, KeepsApart = 0.55f, Strides = 0.7f;
Formation close = new(new(new(-0.3f, 0, -0.38f), MathF.PI - 1.1f), new(new(0.28f, 0, 0.4f), MathF.PI + 1.9f));

using EngineTestHost host = EngineTestHost.Create();
Dictionary<Scene, (Outcome Outcome, Role Carrier)> expected = new()
{
    [Scenes.Crossing] = (Outcome.Given, Role.Receiver),
    [Scenes.Around] = (Outcome.Given, Role.Receiver),
    [Scenes.SameSide] = (Outcome.Given, Role.Receiver),
    [Scenes.RightAngle] = (Outcome.Given, Role.Receiver),
    [Scenes.OpenLane] = (Outcome.Given, Role.Receiver),
    [Scenes.RoadClosed] = (Outcome.Given, Role.Receiver),
    [Scenes.ClosedOnTheWay] = (Outcome.Given, Role.Receiver),
    [Scenes.Another] = (Outcome.Given, Role.Receiver),
    [Scenes.Late] = (Outcome.Given, Role.Receiver),
    [Scenes.TooLate] = (Outcome.KeptWaiting, Role.Giver),
    [Scenes.Declined] = (Outcome.Declined, Role.Giver),
    [Scenes.OutOfReach] = (Outcome.OutOfReach, Role.Giver),
};
foreach (Scene scene in Scenes.All)
{
    (Outcome outcome, Role carrier) = expected[scene];
    Told first = Run(scene, Formation.Standing);
    Check(scene, first.Outcome == outcome && first.Carrier == carrier, $"came to {first.Outcome}, the {first.Carrier} with it");
    // The same people, the same ground and the same changes of it in the same steps: the same again, to the last bit.
    Told again = Run(scene, Formation.Standing);
    Check(scene, again.Steps.SequenceEqual(first.Steps) && again.Ends == first.Ends, "went another way the second time");
    Console.WriteLine($"{scene.Name}: {first.Outcome} after {first.Seconds:0.0} s, worst search {first.Search / 1000:0.0} ms");
}

Check(Scenes.RoadClosed, Run(Scenes.RoadClosed with { Edits = [] }, Formation.Standing) is { Outcome: Outcome.NoWay, Carrier: Role.Giver }, "did not give up on a road that stays shut");

// Who gave takes, and another two who stand otherwise.
foreach (Scene scene in (Scene[])[Scenes.Crossing, Scenes.SameSide, Scenes.ClosedOnTheWay])
{
    Check(scene, Run(scene with { Giver = scene.Receiver, Receiver = scene.Giver }, Formation.Standing).Outcome == Outcome.Given, "did not come about with the roles reversed");
    Check(scene, Run(scene, close).Outcome == Outcome.Given, "did not come about between two others");
}

// A hold that breaks does not count: it is held for the whole time anew.
Slipping slips = new();
Told slipped = Run(Scenes.RightAngle, Formation.Standing, slips);
Check(Scenes.RightAngle, slipped.Outcome == Outcome.Given && slips.Whole * Play.Step >= new HandoffRules().HoldsFor - Play.Step / 2, $"changed hands {slips.Whole} steps after the hold broke");

// Called off at any time before it changed hands it stays the giver's, and later it is the receiver's for good.
float changed = Run(Scenes.RightAngle, Formation.Standing).Changed;
foreach (float before in (float[])[changed - 1, 1.5f, 0.5f, 0.05f])
    Check(Scenes.RightAngle, Run(Scenes.RightAngle, Formation.Standing, offAt: changed - before) is { Outcome: Outcome.Declined, Carrier: Role.Giver }, $"went on after it was called off {before} s before it was the receiver's");
Check(Scenes.RightAngle, Run(Scenes.RightAngle, Formation.Standing, offAt: changed + 0.05f).Carrier == Role.Receiver, "went back to the giver");
Console.WriteLine("the hand-over keeps to its rules");

Told Run(Scene scene, Formation formation, IHands? hands = null, float offAt = float.PositiveInfinity) => host.Call(engine =>
{
    using Play play = new(engine, scene, formation, HandTimes.Standing, new(), hands ?? new ReckonedHands(formation), Gait.Usual, Gait.Usual);
    Handoff handoff = play.Handoff;
    Walker giver = handoff.Of(Role.Giver), receiver = handoff.Of(Role.Receiver);
    Role carrier = Role.Giver;
    int changes = 0;
    double search = 0;
    float changed = 0;
    Foot[] feet = Feet();
    while (handoff.Phase != Phase.Done && play.Seconds < Patience)
    {
        play.Advance();
        search = Math.Max(search, play.Planner.Effort.Microseconds);
        if (play.Seconds >= offAt)
        {
            handoff.CallOff();
            offAt = float.PositiveInfinity;
        }
        if (handoff.Carrier != carrier)
        {
            (carrier, changes, changed) = (handoff.Carrier, changes + 1, play.Seconds);
            Meeting meeting = handoff.Meeting!;
            Check(scene, Off(giver, meeting.Giver) && Off(receiver, meeting.Receiver), "changed hands while one stood elsewhere");
            Check(scene, handoff.Held >= new HandoffRules().HoldsFor && giver.Still && receiver.Still && giver.Feet.Planted && receiver.Feet.Planted, "changed hands without a hold");
        }
        Check(scene, Vector3.Distance(giver.Now.Position, receiver.Now.Position) > KeepsApart, $"let them walk into one another at {play.Seconds:0.0} s");
        Foot[] now = Feet();
        for (int foot = 0; foot < now.Length; foot++)
        {
            Check(scene, !now[foot].Down || !feet[foot].Down || now[foot].Sole == feet[foot].Sole, $"moved a foot that was on the ground at {play.Seconds:0.0} s");
            Walker whose = foot < 2 ? giver : receiver;
            Check(scene, Vector3.Distance(now[foot].Sole.At, whose.Now.Position) < Strides, $"left a foot behind at {play.Seconds:0.0} s");
        }
        Check(scene, now[0].Down || now[1].Down, "had both the giver's feet off the ground");
        Check(scene, now[2].Down || now[3].Down, "had both the receiver's feet off the ground");
        feet = now;
        // One that is put down close by is not walked into; it was not there before.
        foreach (Barrel barrel in play.Square.Barrels.Values)
            Check(scene, Clear(giver, barrel) && Clear(receiver, barrel), $"let one walk into a barrel at {play.Seconds:0.0} s");
    }
    Check(scene, handoff.Phase == Phase.Done, $"stuck at {handoff.Phase}");
    Check(scene, changes == (handoff.Outcome == Outcome.Given ? 1 : 0), $"changed hands {changes} times");
    return new Told(handoff.Outcome, handoff.Carrier, play.Seconds, [.. handoff.Happenings], (giver.Now.Position, receiver.Now.Position), search, changed);

    Foot[] Feet() => [giver.Feet.Of(0), giver.Feet.Of(1), receiver.Feet.Of(0), receiver.Feet.Of(1)];
});

static bool Off(Walker walker, Stance stop) =>
    Vector3.Distance(walker.Now.Position, stop.At) < StopsWithin && MathF.Abs(Stance.Turn(walker.Now.YawRadians, stop.Yaw)) < LooksWithin;

static bool Clear(Walker walker, Barrel barrel) => Vector3.Distance(walker.Now.Position, barrel.At) - barrel.Radius > KeepsClear;

static void Check(Scene scene, bool holds, string what)
{
    if (!holds) throw new InvalidOperationException($"{scene.Name}: {what}");
}

internal sealed record Told(Outcome Outcome, Role Carrier, float Seconds, Happening[] Steps, (Vector3, Vector3) Ends, double Search, float Changed);

/// <summary>A hand that has hold for a moment, loses it for one step, and then has it for good.</summary>
internal sealed class Slipping : IHands
{
    private const int SlipsAfter = 9;
    private int felt;

    public int Whole => felt - SlipsAfter - 1;

    public Grip Feel(float clock, Stance giver, Stance receiver)
    {
        if (clock >= HandTimes.Standing.Touch) felt++;
        return new(true, felt == SlipsAfter + 1 ? 1 : 0);
    }
}
