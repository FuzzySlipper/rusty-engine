using System.Numerics;
using CsharpHandoff;
using Rusty.Engine;
using Rusty.Engine.Testing;

const float Patience = 90, StopsWithin = 0.001f, LooksWithin = 0.011f, KeepsClear = 0.28f, Hair = 0.001f, KeepsApart = 0.55f, Strides = 0.7f, Slim = 0.2f;
const int Ways = 8;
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

// Two who stand as close as they can, whichever way they look and lie, step apart and meet. Over so short a way the crowd stops less exactly.
foreach (float apart in (float[])[0.6f, 0.62f, 0.7f])
for (int way = 0; way < Ways; way++)
{
    Vector3 half = Stance.Heading(way * MathF.Tau / Ways) * apart / 2;
    foreach (float turn in (float[])[0, MathF.PI])
    {
        Scene near = Scenes.OpenLane with
        {
            Name = $"{apart} m apart, {way} of {Ways} round, turned {turn:0.0}",
            Giver = Scenes.OpenLane.Giver with { From = -half, Yaw = Stance.YawOf(-half) + turn }, Receiver = Scenes.OpenLane.Receiver with { From = half, Yaw = Stance.YawOf(half) + turn },
        };
        Check(near, Run(near, Formation.Standing, within: new HandoffRules().StandsWithin).Outcome == Outcome.Given, "did not come about between two who began close together");
    }
}

// A barrel put down between them while they offer: the giver keeps the thing, and they meet elsewhere.
foreach (float radius in (float[])[Slim, Barrel.Usual])
foreach ((string when, Func<Handoff, bool> now) in ((string, Func<Handoff, bool>)[])
    [("as they begin", one => one.Phase == Phase.Offering), ("before the touch", one => one.Clock > 1), ("while both hold it", one => one.Held > new HandoffRules().HoldsFor / 2)])
{
    Scene scene = Scenes.OpenLane with { Name = $"A barrel of {radius} m between them {when}" };
    Vector3? was = null;
    bool away = false;
    Told told = Run(scene, Formation.Standing, within: new HandoffRules().StandsWithin, each: play =>
    {
        Handoff handoff = play.Handoff;
        if (was is null && now(handoff))
        {
            was = handoff.Meeting!.Middle;
            play.Square.Put(0, new(was.Value, radius));
        }
        else if (was is Vector3 there && !away)
        {
            Check(scene, handoff.Carrier == Role.Giver && handoff.Held == 0, "went on over it");
            away = handoff.Phase == Phase.Approaching && Vector3.Distance(handoff.Meeting!.Middle, there) > radius;
        }
    });
    Check(scene, away && told.Outcome == Outcome.Given, $"came to {told.Outcome}");
}

// Called off while they take their hands back from a place that is no good any more, it is over: they look for no other.
Told off = Run(Scenes.OpenLane with { Name = "Called off after a barrel" }, Formation.Standing, each: play =>
{
    if (play.Square.Barrels.Count == 0 && play.Handoff.Held > 0) play.Square.Put(0, new(play.Handoff.Meeting!.Middle));
    if (play.Handoff is { Phase: Phase.Withdrawing, Outcome: Outcome.Open, Clock: < 1 }) play.Handoff.CallOff();
});
Check(Scenes.OpenLane, off is { Outcome: Outcome.Declined, Carrier: Role.Giver }, $"called off after a barrel, came to {off.Outcome}");
Console.WriteLine("the hand-over keeps to its rules");

Told Run(Scene scene, Formation formation, IHands? hands = null, float offAt = float.PositiveInfinity, Action<Play>? each = null, float within = StopsWithin) => host.Call(engine =>
{
    using Play play = new(engine, scene, formation, HandTimes.Standing, new(), hands ?? new ReckonedHands(formation), Gait.Usual, Gait.Usual);
    Handoff handoff = play.Handoff;
    Walker giver = handoff.Of(Role.Giver), receiver = handoff.Of(Role.Receiver);
    Role carrier = Role.Giver;
    int changes = 0;
    double search = 0;
    float changed = 0;
    int put = play.Square.Changes;
    Dictionary<(Walker, Barrel), float> room = [];
    Foot[] feet = Feet();
    while (handoff.Phase != Phase.Done && play.Seconds < Patience)
    {
        play.Advance();
        each?.Invoke(play);
        if (play.Square.Changes != put) room.Clear();
        put = play.Square.Changes;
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
            Check(scene, At(giver, meeting.Giver, within) && At(receiver, meeting.Receiver, within), "changed hands while one stood elsewhere");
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
        // Nobody walks into a barrel, and who has one put down against them only gets away from it.
        foreach (Barrel barrel in play.Square.Barrels.Values)
        foreach (Walker walker in (Walker[])[giver, receiver])
        {
            float clear = Vector3.Distance(walker.Now.Position, barrel.At) - barrel.Radius, had = room.GetValueOrDefault((walker, barrel), MathF.Min(clear, KeepsClear));
            Check(scene, clear > had - Hair, $"let one walk into a barrel at {play.Seconds:0.0} s");
            room[(walker, barrel)] = MathF.Min(KeepsClear, MathF.Max(clear, had));
        }
    }
    Check(scene, handoff.Phase == Phase.Done, $"stuck at {handoff.Phase}");
    Check(scene, changes == (handoff.Outcome == Outcome.Given ? 1 : 0), $"changed hands {changes} times");
    return new Told(handoff.Outcome, handoff.Carrier, play.Seconds, [.. handoff.Happenings], (giver.Now.Position, receiver.Now.Position), search, changed);

    Foot[] Feet() => [giver.Feet.Of(0), giver.Feet.Of(1), receiver.Feet.Of(0), receiver.Feet.Of(1)];
});

static bool At(Walker walker, Stance stop, float within) =>
    Vector3.Distance(walker.Now.Position, stop.At) < within && MathF.Abs(Stance.Turn(walker.Now.YawRadians, stop.Yaw)) < LooksWithin
    && MathF.Abs(Stance.Turn(walker.Stance.Yaw, stop.Yaw)) < new HandoffRules().LooksWithin;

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
