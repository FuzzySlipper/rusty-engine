using System.Numerics;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>
/// One of the two as drawn: walks as the crowd moves it, stands as the hands' clip was made for, and carries. Everything
/// it plays is given a time by the product, so that what is sampled in a step is what is drawn in it.
/// </summary>
internal sealed class Villager : IDisposable
{
    public const string Walk = "Walk", Give = "Give", Take = "Take", Refuse = "Refuse";
    private const string RightHand = "hand_r", Producer = "extract-content.py", Licence = "local";
    private const string OfTheRight = "_r", Shoulder = "clavicle_";
    private static readonly string[] Arm = [Shoulder, "upperarm_", "lowerarm_", "hand_", "thumb_", "index_", "middle_", "ring_", "pinky_"];
    private static readonly string[] UpperBody = ["spine_", "neck_", "head", .. Arm];
    private static readonly Transform Origin = new(Vector3.Zero, Quaternion.Identity, Vector3.One);
    private const float ClavicleShare = 0.4f;
    /// <summary>How fast the walk comes and goes as the body gains and loses speed, and an arm takes up or lets go of a carry, in a second.</summary>
    private const float WalkComes = 9, ArmComes = 4, RefusalComes = 5;
    /// <summary>The part of an arm's whole length that a hand is led to at the most.</summary>
    private const float ArmStretches = 0.985f;

    private readonly IEngineContext engine;
    private readonly AnimationInstance instance;
    private readonly AnimationLayerSet layers = new();
    private readonly Body body;
    private readonly string handClip;
    private readonly uint handClipIndex, refusal;
    private readonly float refusalSeconds, armLength;
    private readonly uint upperArm, lowerArm, hand;
    private readonly AnimationJointWeight[] arm, upper;
    private readonly JointPose[] joints;
    private float phase, walks, carries, refuses, refused = float.PositiveInfinity;

    public Villager(IEngineContext engine, ulong objectId, Body body, RenderResource mesh, Appearance look, Role role)
    {
        (this.engine, this.body, ObjectId) = (engine, body, objectId);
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
        engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfClip(instance, handClip, 0, Origin, false, false), joints);
        armLength = Vector3.Distance(joints[upperArm].World.Translation, joints[lowerArm].World.Translation) + Vector3.Distance(joints[lowerArm].World.Translation, joints[hand].World.Translation);
    }

    public ulong ObjectId { get; }
    public AnimationInstance Instance => instance;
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

    public void SayNo() => refused = 0;

    /// <summary>Lays the clips for this moment over one another and says where that puts the right hand.</summary>
    public void Pose(CrowdWalker now, float clock, bool carrying, float seconds)
    {
        Placement = Placed(new(now.Position, now.YawRadians));
        float speed = now.Velocity.Length();
        phase = (phase + speed * seconds / body.Stride) % 1;
        walks = Toward(walks, MathF.Min(1, speed / (body.Stride / body.WalkSeconds) * 2), WalkComes * seconds);
        carries = Toward(carries, carrying ? 1 : 0, ArmComes * seconds);
        refused += seconds;
        refuses = Toward(refuses, refused < refusalSeconds - 1 / RefusalComes ? 1 : 0, RefusalComes * seconds);
        engine.Animation.SetPlayback(new(instance, AnimationPlaybackKind.Sample, Walk, AnimationLoopMode.Repeat, 1, 1, false, 0, false, phase));
        layers.Clear();
        layers.Override(handClipIndex, clock, 1 - Ease(walks), normalized: false);
        layers.Override(handClipIndex, clock, Ease(carries), arm, normalized: false);
        if (refuses > 0) layers.Override(refusal, MathF.Min(refused, refusalSeconds), Ease(refuses), upper, normalized: false);
        engine.Animation.SetLayers(layers.ToRequest(instance));
        engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfCurrentPlayback(instance, Placement, false), joints);
        Hand = Rigid.Of(joints[hand].World);
    }

    /// <summary>Leads the right hand to a place, as far as the arm goes, by so much of the way.</summary>
    public void Lead(Rigid to, float part)
    {
        if (part <= 0)
        {
            engine.Animation.SetPose(new(instance, ReadOnlyMemory<TwoBoneIk>.Empty, ReadOnlyMemory<JointOverride>.Empty));
            return;
        }
        Vector3 shoulder = joints[upperArm].World.Translation, elbow = joints[lowerArm].World.Translation;
        Rigid aim = Rigid.Mix(Hand, to, part);
        Vector3 along = aim.At - shoulder;
        if (along.Length() > armLength * ArmStretches) aim = aim with { At = shoulder + Vector3.Normalize(along) * armLength * ArmStretches };
        Hand = aim;
        engine.Animation.SetPose(new(instance, new TwoBoneIk[] { new(upperArm, lowerArm, hand, PoseSpace.World, aim.At, elbow, 1) },
            new JointOverride[] { JointOverride.Orient(hand, PoseSpace.World, aim.Turn) }));
    }

    /// <summary>The right hand as the Engine has it in this update, everything applied.</summary>
    public Rigid SampledHand()
    {
        engine.Animation.SampleJointPose(AnimationPoseSampleRequest.OfCurrentPlayback(instance, Placement), joints);
        return Rigid.Of(joints[hand].World);
    }

    /// <summary>The right hand as it was drawn for the update before, once it was.</summary>
    public Rigid? DrawnHand()
    {
        AnimationJointPoseResult drawn = engine.Animation.ReadJointPose(instance);
        return drawn.Reported ? Rigid.Of(drawn.Joints.Span[(int)hand].World) : null;
    }

    public void Dispose() => instance.Dispose();

    // The bodies face +z; a yaw of 0 looks along -z.
    public static Rigid Root(Stance stands) => new(stands.At, Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI - stands.Yaw));
    public static Transform Placed(Stance stands) => new(stands.At, Root(stands).Turn, Vector3.One);

    public static void Associate(IAnimationService animation, RenderResource mesh, RenderResource pack) =>
        animation.AssociateAnimationClipPackByJointNames(new(mesh, pack, Producer, Licence));

    public static float Ease(float part) => part * part * (3 - 2 * part);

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
}
