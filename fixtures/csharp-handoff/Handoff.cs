using System.Numerics;
using Rusty.Engine;

namespace CsharpHandoff;

internal enum Role { Giver, Receiver }

/// <summary>How far a hand-over is.</summary>
internal enum Phase
{
    /// <summary>Both are on their way to a place to meet, or one is there and waits for the other.</summary>
    Approaching,
    /// <summary>They cannot come together. Both stand where they stopped; a change of the ground starts them again.</summary>
    Blocked,
    /// <summary>Both stand as they should. The giver holds the thing out, and the receiver reaches unless he or she declines.</summary>
    Offering,
    /// <summary>The thing is the receiver's, and the hands part.</summary>
    Parting,
    /// <summary>
    /// It comes to nothing, or not here: while the outcome is open they look for another place next. Both take their hands back, the
    /// thing still in the giver's.
    /// </summary>
    Withdrawing,
    Leaving,
    Done,
}

internal enum Outcome { Open, Given, Declined, OutOfReach, KeptWaiting, NoWay }

/// <summary>One of the two: where he or she comes from and goes, how fast, and what is particular this time.</summary>
internal sealed record Party(Vector3 From, float Yaw, Vector3 Leaves, float Speed)
{
    public float Braking { get; init; } = 1.6f;
    /// <summary>Seconds before he or she sets out.</summary>
    public float BusyFor { get; init; }
    public bool Willing { get; init; } = true;
    /// <summary>Metres he or she stands too far back.</summary>
    public float StandsOff { get; init; }
}

/// <summary>The times on the clock both sets of hands move by, as the two clips have them.</summary>
internal readonly record struct HandTimes(float Touch, float Change, float Apart)
{
    public static readonly HandTimes Standing = new(1.55f, 1.7833f, 3.15f);
}

/// <summary>What the product holds to be a proper hand-over. No part of it is the Engine's.</summary>
internal sealed record HandoffRules
{
    /// <summary>Seconds the receiver's hand has to have hold of the thing without a break before it is the receiver's.</summary>
    public float HoldsFor { get; init; } = 0.22f;
    /// <summary>Metres the hand may be off and still have hold.</summary>
    public float HoldsWithin { get; init; } = 0.004f;
    /// <summary>Seconds the giver goes on offering to a hand that does not get there.</summary>
    public float OffersFor { get; init; } = 1.2f;
    /// <summary>Seconds one of them stands waiting for the other.</summary>
    public float WaitsFor { get; init; } = 8;
    /// <summary>Seconds they stand where they are while no way is open.</summary>
    public float HopesFor { get; init; } = 40;
    /// <summary>When the receiver says no, on the hands' clock.</summary>
    public float Answers { get; init; } = 0.5f;
    /// <summary>Seconds they still stand there after a no.</summary>
    public float SaysNoFor { get; init; } = 2.2f;
    /// <summary>How far each may be from the stance the hands were fitted for.</summary>
    public float StandsWithin { get; init; } = 0.02f;
    public float LooksWithin { get; init; } = 0.02f;
    /// <summary>Another place has to save this many seconds before two people who know where to meet change it.</summary>
    public float WorthChanging { get; init; } = 1;
    /// <summary>Where their ways lead past one another, one stands until the other is so many metres off.</summary>
    public float LetsPass { get; init; } = 1.5f;
    /// <summary>Seconds the one who goes first may be held up before the other steps aside.</summary>
    public float StandsInTheWay { get; init; } = 0.6f;
    /// <summary>Seconds a walk may take beyond what was reckoned, before the place is given up.</summary>
    public float LateBy { get; init; } = 6;
}

/// <summary>Whether the receiver's hand gets to the thing now, and how far it is off it.</summary>
internal readonly record struct Grip(bool Reaches, float Off);

/// <summary>Feels for the receiver's hand. The game asks the drawn poses; what has no bodies reckons with arms.</summary>
internal interface IHands
{
    Grip Feel(float clock, Stance giver, Stance receiver);
}

/// <summary>Arms that make up for so much and no more.</summary>
internal sealed class ReckonedHands(Formation formation) : IHands
{
    private const float ArmSpares = 0.15f;

    public Grip Feel(float clock, Stance giver, Stance receiver)
    {
        // Where each of them has the middle of the formation, and so the thing.
        Vector3 one = Middle(giver, formation.Giver), other = Middle(receiver, formation.Receiver);
        float past = Vector3.Distance(one, other) - ArmSpares;
        return new(past <= 0, MathF.Max(0, past));
    }

    private static Vector3 Middle(Stance stands, Stance fitted) =>
        stands.At - Vector3.Transform(fitted.At, Quaternion.CreateFromAxisAngle(Vector3.UnitY, fitted.Yaw - stands.Yaw));
}

/// <summary>Something that happened, by the step it happened in.</summary>
internal readonly record struct Happening(int Step, string What)
{
    public override string ToString() => $"{Step}: {What}";
}

/// <summary>
/// Two people of a crowd who meet to pass one thing. It owns where they meet, who waits for whom, whether they agree, the
/// clock their hands move by and whose the thing is. It moves nobody and draws nothing.
/// </summary>
internal sealed class Handoff
{
    /// <summary>How much of its pace the hands' clock gains or loses in a second, and the seconds before a halt over which it slows.</summary>
    private const float PaceGathers = 8, SlowsOver = 0.06f;

    private readonly Square square;
    private readonly MeetingPlanner planner;
    private readonly Formation formation;
    private readonly HandTimes times;
    private readonly HandoffRules rules;
    private readonly IHands hands;
    private readonly Party[] parties;
    private readonly Walker[] walkers;
    private readonly List<Vector3> failed = [];
    private readonly List<Happening> happenings = [];
    private readonly bool[] waits = new bool[2];
    private int changes, changedAt;
    private bool lingers;
    private float inPhase, inPlace, alone, held;

    public Handoff(Square square, MeetingPlanner planner, Formation formation, HandTimes times, HandoffRules rules, IHands hands,
        Party giver, Party receiver, Walker first, Walker second)
    {
        (this.square, this.planner, this.formation, this.times, this.rules, this.hands) = (square, planner, formation, times, rules, hands);
        (parties, walkers, changes) = ([giver, receiver], [first, second], square.Changes);
        foreach (Role role in Enum.GetValues<Role>())
        {
            Party party = parties[(int)role];
            walkers[(int)role].Appear(party.From, party.Yaw, party.Speed, party.Braking);
            waits[(int)role] = party.BusyFor > 0;
        }
    }

    public Phase Phase { get; private set; }
    public Outcome Outcome { get; private set; }
    /// <summary>Whose the thing is. It changes once at the most.</summary>
    public Role Carrier { get; private set; } = Role.Giver;
    public Meeting? Meeting { get; private set; }
    /// <summary>The clock both sets of hands move by, and how fast it runs: 1 forwards, 0 while they wait, -1 back.</summary>
    public float Clock { get; private set; }
    public float Pace { get; private set; }
    public Grip Grip { get; private set; } = new(false, float.PositiveInfinity);
    /// <summary>Seconds the receiver has had hold of the thing.</summary>
    public float Held => held;
    public int Steps { get; private set; }
    public IReadOnlyList<Happening> Happenings => happenings;
    public Walker Of(Role role) => walkers[(int)role];
    public Party PartyOf(Role role) => parties[(int)role];

    /// <summary>One step of the simulation, after the crowd's own.</summary>
    public void Step(ReadOnlySpan<CrowdWalker> crowd, float seconds)
    {
        Steps++;
        inPhase += seconds;
        inPlace += seconds;
        foreach (Walker walker in walkers)
        foreach (CrowdWalker one in crowd)
            if (one.Id == walker.Id) walker.Step(one, seconds);
        bool changed = square.Changes != changes;
        changes = square.Changes;
        if (changed) changedAt = Steps;
        // Who had something put down on them is out of it only once the crowd goes by the new ground.
        bool settled = Steps == changedAt + Square.CrowdTakesOver + 1;
        switch (Phase)
        {
            case Phase.Approaching: Approach(changed, seconds); break;
            case Phase.Blocked:
                if (changed || settled) Seek();
                else if (inPhase > rules.HopesFor) End(Outcome.NoWay);
                break;
            case Phase.Offering: Offer(changed, seconds); break;
            case Phase.Parting:
                Run(times.Apart, 1, seconds);
                if (Clock >= times.Apart) Leave();
                break;
            case Phase.Withdrawing:
                Run(0, -1, seconds);
                if (Outcome == Outcome.Open)
                {
                    if (Clock <= 0) Seek();
                }
                else if (Clock <= 0 && (Outcome != Outcome.Declined || inPhase >= rules.SaysNoFor)) Leave();
                break;
            case Phase.Leaving:
                // A way that was shut when they left may have opened.
                if (changed || lingers && Vector3.Distance(walkers[0].Now.Position, walkers[1].Now.Position) > rules.LetsPass) SendAway(false);
                if (lingers && Of(Carrier).Now.HeldSeconds > rules.StandsInTheWay) Of(1 - Carrier).MakeWay();
                if (!lingers && walkers.All(one => one.Going is Going.IsThere)) Enter(Phase.Done, "both are gone");
                break;
        }
    }

    /// <summary>Calls the whole of it off, whenever it is not yet done. The thing stays whose it is.</summary>
    public void CallOff()
    {
        if (Phase is Phase.Approaching or Phase.Blocked or Phase.Offering || Phase == Phase.Withdrawing && Outcome == Outcome.Open) End(Outcome.Declined);
    }

    private void Approach(bool changed, float seconds)
    {
        if (Meeting is null || changed) Seek();
        if (Meeting is null) return;
        foreach (Role role in Enum.GetValues<Role>())
        {
            if (!waits[(int)role] || inPhaseOf(role) < 0) continue;
            waits[(int)role] = false;
            Send(role, Meeting);
        }
        bool first = Stands(Role.Giver), second = Stands(Role.Receiver);
        if (first && second)
        {
            Enter(Phase.Offering, $"both stand, the giver {Off(Role.Giver)} and the receiver {Off(Role.Receiver)} off");
            (Clock, Pace, held) = (0, 0, 0);
            return;
        }
        alone = first || second ? alone + seconds : 0;
        if (alone > rules.WaitsFor) End(Outcome.KeptWaiting);
        else if (inPlace > MathF.Max(Meeting.GiverSeconds, Meeting.ReceiverSeconds) + rules.LateBy && !(first || second))
        {
            // The ground says there is a way, and yet they do not get there: another place, then.
            failed.Add(Meeting.Middle);
            Tell("they do not get there");
            Meeting = null;
            Seek();
        }

        float inPhaseOf(Role role) => Steps * seconds - parties[(int)role].BusyFor;
    }

    /// <summary>Finds where to meet from where both are now, and keeps to the place they had unless it is lost or much worse.</summary>
    private void Seek()
    {
        Comer giver = Of(Role.Giver).Comer, receiver = Of(Role.Receiver).Comer;
        Meeting? kept = Meeting is null ? null : planner.Look(formation, giver, receiver, Meeting.Middle, Meeting.Turn);
        Meeting? found = planner.Find(formation, giver, receiver, failed);
        if (kept is not null && (found is null || found.Cost + rules.WorthChanging > kept.Cost))
        {
            Meeting = kept;
            return;
        }
        (Meeting, inPlace, alone) = (found, 0, 0);
        if (found is null)
        {
            foreach (Walker walker in walkers) walker.Stop();
            if (Phase != Phase.Blocked) Enter(Phase.Blocked, "there is no way to one another");
            return;
        }
        if (Phase != Phase.Approaching) Enter(Phase.Approaching, "a way is open");
        Tell($"they will meet at {found.Middle.X:0.000}, {found.Middle.Z:0.000}, turned {found.Turn:0.000}");
        foreach (Role role in Enum.GetValues<Role>())
            if (!waits[(int)role]) Send(role, found);
    }

    private void Send(Role role, Meeting meeting)
    {
        (Stance stop, Route way) = role == Role.Giver ? (meeting.Giver, meeting.GiverWay) : (meeting.Receiver, meeting.ReceiverWay);
        if (parties[(int)role].StandsOff is > 0 and float back) stop = stop with { At = stop.At - stop.Ahead * back };
        Of(role).GoTo(stop, planner.SetsOut(way, Of(role).Stance.Yaw), Of(1 - role).Id);
    }

    /// <summary>Whether one of them stands where he or she meant to, as the body is and not as it was told.</summary>
    private bool Stands(Role role)
    {
        Walker walker = Of(role);
        Stance fitted = role == Role.Giver ? Meeting!.Giver : Meeting!.Receiver;
        return walker.Going == Going.IsThere && walker.Still && walker.Feet.Planted && Vector3.Distance(walker.Now.Position, walker.To) < rules.StandsWithin
            && MathF.Abs(Stance.Turn(walker.Stance.Yaw, fitted.Yaw)) < rules.LooksWithin;
    }

    /// <summary>How far one of them, as he or she is seen, is from the stance the hands were fitted for.</summary>
    private string Off(Role role)
    {
        Stance fitted = role == Role.Giver ? Meeting!.Giver : Meeting!.Receiver, stands = Of(role).Stance;
        return $"{Vector3.Distance(stands.At, fitted.At) * 1000:0.0} mm and {float.RadiansToDegrees(MathF.Abs(Stance.Turn(stands.Yaw, fitted.Yaw))):0.00} degrees";
    }

    private void Offer(bool changed, float seconds)
    {
        // Something was put down where they reach or stand, or one of them was moved.
        if (changed && !planner.Free(Meeting!.Giver, Meeting.Receiver) || !Stands(Role.Giver) || !Stands(Role.Receiver))
        {
            Lose();
            return;
        }
        if (!parties[(int)Role.Receiver].Willing && Clock >= rules.Answers)
        {
            End(Outcome.Declined);
            return;
        }
        Run(times.Change, 1, seconds);
        Grip = hands.Feel(Clock, Of(Role.Giver).Stance, Of(Role.Receiver).Stance);
        // Before the touch the fingers are not closed yet. A break of the hold starts it again.
        held = Clock >= times.Touch && Grip.Reaches && Grip.Off <= rules.HoldsWithin ? held + seconds : 0;
        if (held >= rules.HoldsFor)
        {
            Carrier = Role.Receiver;
            Outcome = Outcome.Given;
            Enter(Phase.Parting, $"it is the receiver's, at {Clock:0.000} s of the hands");
        }
        else if (inPhase > times.Change + rules.OffersFor) End(Outcome.OutOfReach);
    }

    /// <summary>The place is no good any more. The giver keeps the thing, and once their hands are back they look for another.</summary>
    private void Lose()
    {
        (Meeting, held, Grip) = (null, 0, new(false, float.PositiveInfinity));
        foreach (Walker walker in walkers) walker.Stop();
        Enter(Phase.Withdrawing, "they cannot stay there");
    }

    /// <summary>Runs the hands' clock towards a time and halts it there.</summary>
    private void Run(float until, float pace, float seconds)
    {
        float left = MathF.Abs(until - Clock);
        // Before the end of a motion there is nothing to halt for; the hold is what the clock stops at.
        if (Phase == Phase.Offering) pace *= MathF.Min(1, left / SlowsOver);
        Pace += Math.Clamp(pace - Pace, -PaceGathers * seconds, PaceGathers * seconds);
        Clock = Phase == Phase.Withdrawing ? MathF.Max(until, Clock + Pace * seconds) : MathF.Min(until, Clock + Pace * seconds);
    }

    private void End(Outcome outcome)
    {
        Outcome = outcome;
        bool reached = Phase is Phase.Offering or Phase.Withdrawing;
        foreach (Walker walker in walkers)
            if (walker.Going is not Going.IsThere) walker.Stop();
        Enter(Phase.Withdrawing, outcome switch
        {
            Outcome.Declined => "it is declined",
            Outcome.OutOfReach => "the hand does not reach",
            Outcome.KeptWaiting => "one has waited long enough",
            _ => "no way opened",
        });
        if (!reached) (Clock, Pace) = (0, 0);
    }

    private void Leave()
    {
        Enter(Phase.Leaving, $"they part, the {(Carrier == Role.Giver ? "giver" : "receiver")} with it");
        SendAway(true);
    }

    /// <summary>Sends both off. Where their ways lead past one another, the one who has the thing goes first.</summary>
    private void SendAway(bool inTurn)
    {
        Route?[] ways = [.. Enum.GetValues<Role>().Select(role => planner.Way(Of(role).Now.Position, parties[(int)role].Leaves))];
        lingers = inTurn && ways is [Route one, Route other] && !planner.Apart(one, other);
        foreach (Role role in Enum.GetValues<Role>())
        {
            Walker walker = Of(role);
            if (lingers && role != Carrier || walker.Going is Going.IsThere && walker.To == parties[(int)role].Leaves) continue;
            if (ways[(int)role] is Route way) walker.GoTo(way.Points[^1], planner.SetsOut(way, walker.Stance.Yaw));
            else walker.Stop();
        }
    }

    private void Enter(Phase phase, string what)
    {
        (Phase, inPhase) = (phase, 0);
        Tell(what);
    }

    private void Tell(string what) => happenings.Add(new(Steps, what));
}
