using System.Numerics;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>
/// One of the two as drawn: walks where its feet are put, stands as the hands' clip was made for, and carries. Everything
/// it plays is given a time by the product, so that what is sampled in a step is what is drawn in it.
/// </summary>
internal sealed class Villager : IDisposable
{
    public const string Walk = "Walk", Give = "Give", Take = "Take", Refuse = "Refuse";
    private const string RightHand = "hand_r", Producer = "extract-content.py", Licence = "local";
    private const string OfTheRight = "_r", Shoulder = "clavicle_";
    private static readonly string[] Arm = [Shoulder, "upperarm_", "lowerarm_", "hand_", "thumb_", "index_", "middle_", "ring_", "pinky_"];
    private static readonly string[] UpperBody = ["spine_", "neck_", "head", .. Arm];
    private const float ClavicleShare = 0.4f;
    /// <summary>How fast an arm takes up or lets go of a carry, and a refusal comes and goes, in a second.</summary>
    private const float ArmComes = 4, RefusalComes = 5;
    /// <summary>The part of an arm's whole length that a hand is led to at the most.</summary>
    private const float ArmStretches = 0.985f;
    /// <summary>The part of a leg's whole length that the hip may be off the ankle; the body goes lower before it is more.</summary>
    private const float LegStretches = 0.996f;
    /// <summary>The metres over which a walking body begins to go down before a leg is too short, so that it does not begin at once.</summary>
    private const float GoesDownOver = 0.06f;
    /// <summary>The height at which the toes have come off the ground.</summary>
    private const float ToesFree = 0.02f;
    /// <summary>The heel behind the ankle, as a part of what the ball is before it.</summary>
    private const float HeelBehind = 0.35f;

    private readonly IEngineContext engine;
    private readonly AnimationInstance instance;
    private readonly AnimationLayerSet layers = new();
    private readonly Leg[] legs;
    private readonly TwoBoneIk[] chains = new TwoBoneIk[3];
    private readonly JointOverride[] turns = new JointOverride[5];
    private readonly string handClip;
    private readonly uint handClipIndex, refusal;
    private readonly float refusalSeconds, armLength;
    private readonly uint upperArm, lowerArm, hand;
    private readonly AnimationJointWeight[] arm, upper;
    private readonly JointPose[] joints;
    private float carries, refuses, refused = float.PositiveInfinity;
    private Vector3 shoulder, elbow;

    public Villager(IEngineContext engine, ulong objectId, Body body, RenderResource mesh, Appearance look, Role role)
    {
        (this.engine, ObjectId) = (engine, objectId);
        ReadOnlySpan<AnimationJointInfo> rig = engine.Animation.ReadJoints(mesh).Span;
        ReadOnlySpan<AnimationClipInfo> clips = engine.Animation.ReadClips(mesh).Span;
        handClip = role == Role.Giver ? Give : Take;
        (handClipIndex, refusal) = (AnimationClips.IndexOf(clips, handClip), AnimationClips.IndexOf(clips, Refuse));
        refusalSeconds = clips[(int)refusal].DurationSeconds;
        (upperArm, lowerArm, hand) = (AnimationJoints.IndexOf(rig, "upperarm_r"), AnimationJoints.IndexOf(rig, "lowerarm_r"), AnimationJoints.IndexOf(rig, RightHand));
        arm = Weights(rig, Arm, OfTheRight);
        upper = Weights(rig, UpperBody, string.Empty);
        joints = new JointPose[rig.Length];
        instance = engine.Animation.CreateInstance(new(look, objectId));
        engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfClip(instance, handClip, 0, Placed(new(Vector3.Zero, 0)), false, false), joints);
        armLength = Vector3.Distance(joints[upperArm].World.Translation, joints[lowerArm].World.Translation) + Vector3.Distance(joints[lowerArm].World.Translation, joints[hand].World.Translation);
        legs = [new(rig, "_l", joints), new(rig, "_r", joints)];
        Gait = new(body.Stride, body.WalkSeconds, body.Lifts, body.Lands, [legs[0].Stands, legs[1].Stands], [InTheWalk(0, body), InTheWalk(1, body)]);
    }

    public ulong ObjectId { get; }
    public AnimationInstance Instance => instance;
    public Gait Gait { get; }
    public Rigid Hand { get; private set; }
    public Transform Placement { get; private set; }

    /// <summary>The right hand and the shoulder as the clip for the hands has them, wherever the body stands.</summary>
    public (Rigid Hand, Vector3 Shoulder) HandAt(float clock, Stance stands)
    {
        engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfClip(instance, handClip, clock, Placed(stands), false, false), joints);
        return (Rigid.Of(joints[hand].World), joints[upperArm].World.Translation);
    }

    /// <summary>Whether the hand can be led to a point from a shoulder.</summary>
    public bool Reaches(Vector3 shoulder, Vector3 point) => Vector3.Distance(shoulder, point) <= armLength * ArmStretches;

    /// <summary>Where the ankle of a foot was put, left first.</summary>
    public Vector3 FootOf(int side) => legs[side].Foot.At;

    public void SayNo() => refused = 0;

    /// <summary>Lays the clips for this moment over one another, sets the legs to where the feet are, and says where that puts the right hand.</summary>
    public void Pose(Walker walker, float clock, bool carrying, float seconds)
    {
        Steps feet = walker.Feet;
        Placement = Placed(walker.Stance);
        carries = Toward(carries, carrying ? 1 : 0, ArmComes * seconds);
        refused += seconds;
        refuses = Toward(refuses, refused < refusalSeconds - 1 / RefusalComes ? 1 : 0, RefusalComes * seconds);
        engine.Animation.SetPlayback(new(instance, AnimationPlaybackKind.Sample, Walk, AnimationLoopMode.Repeat, 1, 1, false, 0, false, feet.Phase));
        layers.Clear();
        layers.Override(handClipIndex, clock, 1 - Ease(feet.Walks), normalized: false);
        layers.Override(handClipIndex, clock, Ease(carries), arm, normalized: false);
        if (refuses > 0) layers.Override(refusal, MathF.Min(refused, refusalSeconds), Ease(refuses), upper, normalized: false);
        engine.Animation.SetLayers(layers.ToRequest(instance));
        engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfCurrentPlayback(instance, Placement, false), joints);

        // The one leg takes over from the other as softly as each begins.
        float softness = GoesDownOver * Ease(feet.Walks), left = legs[0].Set(feet.Of(0), softness, joints), right = legs[1].Set(feet.Of(1), softness, joints);
        float lower = right + Softly(left - right, softness);
        // The legs are as long as they are: where a step is wide the body goes down for it.
        Vector3 down = -Vector3.UnitY * lower;
        Placement = Placement with { Translation = Placement.Translation + down };
        for (int side = 0; side < legs.Length; side++)
        {
            Leg leg = legs[side];
            Vector3 knee = (joints[leg.Hip].World.Translation + down + leg.Foot.At) / 2 + Stance.Heading(walker.Stance.Yaw) + Stance.Heading(feet.Of(side).Sole.Yaw);
            chains[side] = new(leg.Hip, leg.Knee, leg.Ankle, PoseSpace.World, leg.Foot.At, knee, 1);
            turns[side * 2] = JointOverride.Orient(leg.Ankle, PoseSpace.World, leg.Foot.Turn);
            turns[side * 2 + 1] = JointOverride.Orient(leg.Ball, PoseSpace.World, leg.Toes);
        }
        Hand = Rigid.Of(joints[hand].World);
        Hand = Hand with { At = Hand.At + down };
        (shoulder, elbow) = (joints[upperArm].World.Translation + down, joints[lowerArm].World.Translation + down);
    }

    /// <summary>Leads the right hand to a place, as far as the arm goes, or leaves it to its clip.</summary>
    public void Lead(Rigid? to)
    {
        int arms = 0;
        if (to is Rigid aim)
        {
            Vector3 along = aim.At - shoulder;
            if (along.Length() > armLength * ArmStretches) aim = aim with { At = shoulder + Vector3.Normalize(along) * armLength * ArmStretches };
            Hand = aim;
            chains[legs.Length] = new(upperArm, lowerArm, hand, PoseSpace.World, aim.At, elbow, 1);
            turns[legs.Length * 2] = JointOverride.Orient(hand, PoseSpace.World, aim.Turn);
            arms = 1;
        }
        engine.Animation.SetPose(new(instance, chains.AsMemory(0, legs.Length + arms), turns.AsMemory(0, legs.Length * 2 + arms)));
    }

    /// <summary>The right hand as the Engine has it in this update, everything applied.</summary>
    public Rigid SampledHand()
    {
        engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfCurrentPlayback(instance, Placement), joints);
        return Rigid.Of(joints[hand].World);
    }

    /// <summary>The right hand and the balls and ankles of both feet as they were drawn for the update before, once they were.</summary>
    public (Rigid Hand, Vector3[] Balls, Vector3[] Ankles)? Drawn()
    {
        AnimationJointPoseResult drawn = engine.Animation.ReadJointPose(instance);
        if (!drawn.Reported) return null;
        ReadOnlySpan<JointPose> all = drawn.Joints.Span;
        return (Rigid.Of(all[(int)hand].World), [all[(int)legs[0].Ball].World.Translation, all[(int)legs[1].Ball].World.Translation],
            [all[(int)legs[0].Ankle].World.Translation, all[(int)legs[1].Ankle].World.Translation]);
    }

    public void Dispose() => instance.Dispose();

    // The bodies face +z; a yaw of 0 looks along -z.
    public static Rigid Root(Stance stands) => new(stands.At, Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI - stands.Yaw));
    public static Transform Placed(Stance stands) => new(stands.At, Root(stands).Turn, Vector3.One);

    public static void Associate(IAnimationService animation, RenderResource mesh, RenderResource pack) =>
        animation.AssociateAnimationClipPackByJointNames(new(mesh, pack, Producer, Licence));

    public static float Ease(float part) => part * part * (3 - 2 * part);

    /// <summary>A foot in the middle of the time the walking clip has it on the ground.</summary>
    private Print InTheWalk(int side, Body body)
    {
        float down = body.Lifts[side] + (body.Lifts[side] < body.Lands[side] ? 1 : 0);
        engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfClip(instance, Walk, (body.Lands[side] + down) / 2 % 1, Placed(new(Vector3.Zero, 0)), true, false), joints);
        return legs[side].PrintIn(joints);
    }

    /// <summary>What is above 0 of a number, but rising from so much below 0 on.</summary>
    private static float Softly(float over, float softness) => over >= softness ? over : over <= -softness ? 0 : (over + softness) * (over + softness) / (4 * softness);

    private static float Toward(float from, float to, float by) => from + Math.Clamp(to - from, -by, by);

    /// <summary>The joints of a part of the body, on one side or both. A shoulder is shared with what the trunk does.</summary>
    private static AnimationJointWeight[] Weights(ReadOnlySpan<AnimationJointInfo> rig, string[] parts, string side)
    {
        List<AnimationJointWeight> all = [];
        for (int index = 0; index < rig.Length; index++)
        {
            string id = rig[index].Id;
            if (id.EndsWith(side, StringComparison.Ordinal) && parts.Any(part => id.StartsWith(part, StringComparison.Ordinal)))
                all.Add(new((uint)index, side.Length > 0 && id.StartsWith(Shoulder, StringComparison.Ordinal) ? ClavicleShare : 1));
        }
        return [.. all];
    }

    /// <summary>One leg of a rig, and its foot as it stands flat in the clip for the hands.</summary>
    private sealed class Leg
    {
        private readonly Rigid ankleIn, ballIn;
        private readonly float length;

        public Leg(ReadOnlySpan<AnimationJointInfo> rig, string side, JointPose[] standing)
        {
            (Hip, Knee, Ankle, Ball) = (AnimationJoints.IndexOf(rig, "thigh" + side), AnimationJoints.IndexOf(rig, "calf" + side), AnimationJoints.IndexOf(rig, "foot" + side), AnimationJoints.IndexOf(rig, "ball" + side));
            Print print = PrintIn(standing);
            Rigid sole = Root(new(print.At, print.Yaw));
            (ankleIn, ballIn) = (sole.Inverse() * Rigid.Of(standing[Ankle].World), sole.Inverse() * Rigid.Of(standing[Ball].World));
            length = Vector3.Distance(standing[Hip].World.Translation, standing[Knee].World.Translation) + Vector3.Distance(standing[Knee].World.Translation, standing[Ankle].World.Translation);
            Stands = print;
        }

        public uint Hip { get; }
        public uint Knee { get; }
        public uint Ankle { get; }
        public uint Ball { get; }
        public Print Stands { get; }
        public Rigid Foot { get; private set; }
        public Quaternion Toes { get; private set; }

        /// <summary>Under the ankle, and from there to the ball.</summary>
        public Print PrintIn(JointPose[] pose)
        {
            Vector3 ankle = pose[Ankle].World.Translation, ball = pose[Ball].World.Translation - ankle;
            return new(ankle with { Y = 0 }, Stance.YawOf(ball));
        }

        /// <summary>Rolls the foot over its heel or its ball, and says how much too high the hip is for it.</summary>
        public float Set(Foot foot, float softness, JointPose[] pose)
        {
            Rigid sole = Root(new(foot.Sole.At + Vector3.UnitY * foot.Lift, foot.Sole.Yaw));
            Vector3 over = foot.Roll > 0 ? Vector3.UnitZ * (-ballIn.At.Z * HeelBehind) : ballIn.At;
            Quaternion roll = Quaternion.CreateFromAxisAngle(Vector3.UnitX, -foot.Roll);
            Foot = sole * new Rigid(over, roll) * new Rigid(-over, Quaternion.Identity) * ankleIn;
            // The toes stay on the ground under a foot that rises over them.
            float free = foot.Roll > 0 ? 1 : MathF.Min(1, foot.Lift / ToesFree);
            Toes = Quaternion.Normalize(sole.Turn * Quaternion.Slerp(Quaternion.Identity, roll, free) * ballIn.Turn);
            Vector3 hip = pose[Hip].World.Translation, along = hip - Foot.At;
            float across = along.X * along.X + along.Z * along.Z, most = length * LegStretches;
            return Softly(along.Y - MathF.Sqrt(MathF.Max(0, most * most - across)), softness);
        }
    }
}
