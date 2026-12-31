using System.Numerics;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>What was seen of the hands and the cup, the worst of each, in metres, seconds and radians.</summary>
internal record struct Seen
{
    /// <summary>Between where the receiver's hand holds the cup and where the giver's has it, while both hold it.</summary>
    public float Apart { get; set; }
    /// <summary>What the cup moved by when it changed hands, beyond what it was moving anyway, and by how much its speed changed.</summary>
    public float Jump { get; set; }
    public float SpeedChange { get; set; }
    /// <summary>Between a hand as it was sampled in an update and as it was then drawn.</summary>
    public float Sampled { get; set; }
    /// <summary>What a foot moved that stood flat, what the ball of one moved that was coming up over it, and the farthest one was drawn from where it was put.</summary>
    public float Slid { get; set; }
    public float SlidOverBall { get; set; }
    public float Missed { get; set; }
}

/// <summary>
/// The two of a pair and the cup between them, drawn. The cup is one object that hangs from the right hand of whoever has
/// it; when it changes hands it is hung from the other where it is.
/// </summary>
internal sealed class Company : IDisposable, IHands
{
    private const ulong FirstPerson = 10, CupFact = 20;
    private const string HandJoint = "hand_r";
    /// <summary>Seconds before the touch over which the receiver's hand makes up for how the two stand, those over which it closes the last millimetre, and those after the change over which it is let go to its clip.</summary>
    private const float LeadsFor = 0.7f, ClosesFor = 0.1f, LetsGoFor = 0.3f;
    /// <summary>How fast the cup is set upright once somebody walks with it, in a second.</summary>
    private const float LevelComes = 3;

    private readonly IEngineContext engine;
    private readonly Villager[] people;
    private readonly Pair pair;
    private readonly Appearance cup;
    private readonly Appearance[] looks;
    private readonly Rigid[] mounts;
    private Role holder = Role.Giver;
    private Rigid leftover = Rigid.None, cupWas, cupNow;
    private float sinceChange = float.PositiveInfinity, level, frame;
    private readonly Rigid?[] sampled = [null, null];
    private readonly Foot[,] put = new Foot[2, 2];
    private readonly (Vector3 Ankle, Vector3 Ball, bool Flat, bool Down)[,] stood = new (Vector3, Vector3, bool, bool)[2, 2];
    private Seen seen;
    private bool declined;
    private Vector3 speedWas;

    public Company(IEngineContext engine, Pair pair, Func<string, (Body Body, RenderResource Mesh, Appearance Look)> bodies, Appearance cup)
    {
        (this.engine, this.pair, this.cup) = (engine, pair, cup);
        mounts = [pair.Giver.CupInHand, pair.Receiver.CupInHand];
        // An instance needs its object to be there; both appear where they start, in the first Show.
        engine.Graphics.PublishChanges(new(Enum.GetValues<Role>().Select(role => Fact(role, Villager.Placed(new(Vector3.Zero, 0)), bodies(pair.Of(role).Body).Look, false)).ToArray(), ReadOnlyMemory<ulong>.Empty, ReadOnlyMemory<MeshJointAttachment>.Empty));
        looks = [.. Enum.GetValues<Role>().Select(role => bodies(pair.Of(role).Body).Look)];
        people = [.. Enum.GetValues<Role>().Select(role =>
        {
            (Body body, RenderResource mesh, Appearance look) = bodies(pair.Of(role).Body);
            return new Villager(engine, FirstPerson + (ulong)role, body, mesh, look, role);
        })];
    }

    public Seen Seen => seen;
    public Rigid Cup => cupNow;
    public Villager Of(Role role) => people[(int)role];

    /// <summary>
    /// Feels with the poses of this very moment: the giver's hand says where the cup is, and the receiver's arm whether
    /// it gets there and how far the hand is from it once it has made up for how the two stand.
    /// </summary>
    public Grip Feel(float clock, Stance giver, Stance receiver)
    {
        Rigid thing = Of(Role.Giver).HandAt(clock, giver).Hand * mounts[(int)Role.Giver];
        (Rigid hand, Vector3 shoulder) = Of(Role.Receiver).HandAt(clock, receiver);
        Vector3 to = (thing * mounts[(int)Role.Receiver].Inverse()).At;
        return new(Of(Role.Receiver).Reaches(shoulder, to), Vector3.Distance((Amiss(giver, receiver) * hand).At, to));
    }

    /// <summary>From where the giver would stand by the receiver, had both stood as they were fitted, to where the giver stands.</summary>
    private Rigid Amiss(Stance giver, Stance receiver)
    {
        Formation fitted = pair.Formation;
        Rigid ideal = Villager.Root(receiver) * Villager.Root(fitted.Receiver).Inverse() * Villager.Root(fitted.Giver);
        return Villager.Root(giver) * ideal.Inverse();
    }

    /// <summary>Draws both and the cup as the hand-over has them now.</summary>
    public void Show(Handoff handoff, float seconds)
    {
        Compare();
        frame = seconds;
        bool changes = handoff.Carrier != holder;
        sinceChange = changes ? 0 : sinceChange + seconds;
        Villager giver = Of(Role.Giver), receiver = Of(Role.Receiver);
        if (handoff.Outcome == Outcome.Declined && !declined)
        {
            declined = true;
            receiver.SayNo();
        }
        foreach (Role role in Enum.GetValues<Role>())
            Of(role).Pose(handoff.Of(role), handoff.Clock, handoff.Carrier == role, seconds);
        bool hands = handoff.Phase is Phase.Offering or Phase.Parting or Phase.Withdrawing;
        level = Math.Clamp(level + (hands ? -LevelComes : LevelComes) * seconds, 0, 1);
        // The cup is where the giver's hand has it until it is the receiver's.
        if (holder == Role.Giver)
        {
            Steady(giver, mounts[(int)Role.Giver]);
            Rigid thing = giver.Hand * mounts[(int)Role.Giver];
            float untilTouch = handoff.Phase is Phase.Offering or Phase.Withdrawing ? pair.Times.Touch - handoff.Clock : pair.Times.Touch;
            if (changes) untilTouch = 0;
            Rigid clip = receiver.Hand, near = Rigid.Mix(Rigid.None, Amiss(handoff.Of(Role.Giver).Stance, handoff.Of(Role.Receiver).Stance), By(untilTouch, LeadsFor)) * clip;
            receiver.Lead(untilTouch < LeadsFor ? Rigid.Mix(near, thing * mounts[(int)Role.Receiver].Inverse(), By(untilTouch, ClosesFor)) : null);
            if (changes)
            {
                // It is hung from the other hand as it is there, and the hand keeps what it was led by for a moment.
                leftover = clip.Inverse() * receiver.Hand;
                mounts[(int)Role.Receiver] = receiver.Hand.Inverse() * thing;
                holder = Role.Receiver;
            }
        }
        else
        {
            giver.Lead(null);
            float stays = 1 - Math.Clamp(sinceChange / LetsGoFor, 0, 1);
            if (stays > 0) receiver.Lead(receiver.Hand * Rigid.Mix(Rigid.None, leftover, Villager.Ease(stays)));
            else Steady(receiver, mounts[(int)Role.Receiver]);
        }
        Rigid mount = mounts[(int)holder];
        AppearanceFact held = new(CupFact, true, Of(holder).ObjectId, new Transform(mount.At, mount.Turn, Vector3.One), cup, true, RenderLayer.Scene);
        engine.Graphics.PublishChanges(new(new[] { Fact(Role.Giver, giver.Placement, looks[0], true), Fact(Role.Receiver, receiver.Placement, looks[1], true), held },
            ReadOnlyMemory<ulong>.Empty, new MeshJointAttachment[] { new(CupFact, HandJoint) }));
        Measure(handoff, changes, seconds);
    }

    public void Dispose()
    {
        foreach (Villager one in people) one.Dispose();
        engine.Graphics.PublishChanges(new(ReadOnlyMemory<AppearanceFact>.Empty, new[] { CupFact, FirstPerson, FirstPerson + 1 }, ReadOnlyMemory<MeshJointAttachment>.Empty));
    }

    private static float By(float left, float over) => Villager.Ease(1 - Math.Clamp(left / over, 0, 1));

    /// <summary>Turns the hand until what it holds stands upright.</summary>
    private void Steady(Villager one, Rigid mount)
    {
        if (level <= 0)
        {
            one.Lead(null);
            return;
        }
        Quaternion turn = one.Hand.Turn * mount.Turn;
        Vector3 up = Vector3.Transform(Vector3.UnitY, turn), axis = Vector3.Cross(up, Vector3.UnitY);
        Quaternion upright = axis.LengthSquared() < 1e-8f ? Quaternion.Identity
            : Quaternion.CreateFromAxisAngle(Vector3.Normalize(axis), MathF.Atan2(axis.Length(), up.Y) * Villager.Ease(level));
        one.Lead(one.Hand with { Turn = Quaternion.Normalize(upright * one.Hand.Turn) });
    }

    private void Measure(Handoff handoff, bool changes, float seconds)
    {
        foreach (Role role in Enum.GetValues<Role>())
        {
            sampled[(int)role] = Of(role).SampledHand();
            for (int side = 0; side < 2; side++) put[(int)role, side] = handoff.Of(role).Feet.Of(side);
        }
        (cupWas, cupNow) = (cupNow, sampled[(int)holder]!.Value * mounts[(int)holder]);
        Vector3 speed = seconds > 0 ? (cupNow.At - cupWas.At) / seconds : Vector3.Zero;
        if (handoff.Held > 0 && handoff.Phase == Phase.Offering || changes)
        {
            Rigid other = sampled[(int)Role.Giver]!.Value * mounts[(int)Role.Giver], one = sampled[(int)Role.Receiver]!.Value * pair.Receiver.CupInHand;
            seen.Apart = MathF.Max(seen.Apart, Vector3.Distance(one.At, other.At));
        }
        if (changes)
        {
            Rigid giversCup = sampled[(int)Role.Giver]!.Value * mounts[(int)Role.Giver];
            seen.Jump = Vector3.Distance(giversCup.At, cupNow.At);
        }
        // The update after the change is the first whose motion is all the receiver's.
        if (sinceChange > 0 && sinceChange <= seconds * 1.5f) seen.SpeedChange = Vector3.Distance(speed, speedWas);
        speedWas = speed;
    }

    /// <summary>Holds what the update before sampled, and where it put the feet, against what was drawn of it.</summary>
    private void Compare()
    {
        if (frame <= 0) return;
        foreach (Role role in Enum.GetValues<Role>())
        {
            if (sampled[(int)role] is not Rigid said || Of(role).Drawn() is not (Rigid hand, Vector3[] balls, Vector3[] ankles)) continue;
            seen.Sampled = MathF.Max(seen.Sampled, Vector3.Distance(said.At, hand.At));
            for (int side = 0; side < balls.Length; side++)
            {
                Foot foot = put[(int)role, side];
                if (foot.Down) seen.Missed = MathF.Max(seen.Missed, Vector3.Distance(Of(role).FootOf(side), ankles[side]));
                ref (Vector3 Ankle, Vector3 Ball, bool Flat, bool Down) since = ref stood[(int)role, side];
                bool over = foot.Down && foot.Roll <= 0;
                if (over && since.Down) seen.SlidOverBall = MathF.Max(seen.SlidOverBall, Across(since.Ball, balls[side]));
                if (foot.Flat && since.Flat) seen.Slid = MathF.Max(seen.Slid, Across(since.Ankle, ankles[side]));
                since = (foot.Flat && since.Flat ? since.Ankle : ankles[side], over && since.Down ? since.Ball : balls[side], foot.Flat, over);
            }
        }

        static float Across(Vector3 one, Vector3 other) => Vector2.Distance(new(one.X, one.Z), new(other.X, other.Z));
    }

    private static AppearanceFact Fact(Role role, Transform place, Appearance look, bool visible) => new(FirstPerson + (ulong)role, false, 0, place, look, visible, RenderLayer.Scene);
}
