namespace Rusty.Engine;

/// <summary>
/// A twist joint of a rig by name, as a <see cref="JointTwist"/> names it by index: <see cref="Joint"/> takes
/// <see cref="Share"/> of a roll about the line from <see cref="From"/> to <see cref="To"/>, <see cref="Kind"/> saying
/// whose.
/// </summary>
public sealed record RigTwist(string Joint, string From, string To, float Share, JointTwistKind Kind)
{
    /// <summary>
    /// A rig's twists for one model's joints (<see cref="IAnimationService.ReadJoints"/>), for
    /// <see cref="AnimationPoseRequest.Twists"/>. Throws <see cref="ArgumentException"/> naming a joint the model lacks.
    /// </summary>
    public static JointTwist[] Resolve(ReadOnlySpan<AnimationJointInfo> joints, IReadOnlyList<RigTwist> twists)
    {
        JointTwist[] resolved = new JointTwist[twists.Count];
        for (int i = 0; i < resolved.Length; i++)
        {
            RigTwist twist = twists[i];
            resolved[i] = new(AnimationJoints.IndexOf(joints, twist.Joint), AnimationJoints.IndexOf(joints, twist.From),
                AnimationJoints.IndexOf(joints, twist.To), twist.Share, twist.Kind);
        }
        return resolved;
    }
}

/// <summary>An arm or a leg of a rig by name, as a two-bone reach takes it: the upper arm or thigh, the forearm or calf, and the hand or foot.</summary>
public sealed record RigLimb(string Upper, string Lower, string End);

/// <summary>
/// A hand's digits by name, each joint from its base out: the index, middle, ring and little fingers, the thumb, and the
/// palm bones the four fingers hang from, in the fingers' order (empty on a rig without them).
/// </summary>
public sealed record RigHand(IReadOnlyList<IReadOnlyList<string>> Fingers, IReadOnlyList<string> Thumb, IReadOnlyList<string> Palm);

/// <summary>
/// The full-body humanoid rig new characters are made on, as data: Asset Studio's locked <c>humanoid-v2</c> contract
/// (<c>ue5-core-82</c>), with UE5's joint names and axes. A game names this rig for the characters it made on it;
/// nothing here is looked for in a file. Metres, +Y up, facing +Z, the root at the floor between the feet.
/// </summary>
public static class Ue5HumanoidRig
{
    public const string Root = "root";
    public const string Pelvis = "pelvis";
    public const string Head = "head";

    /// <summary>The gaze joints, at each eye's centre: +Z looks ahead, so yaw turns about Y and pitch about X.</summary>
    public const string LeftEye = "eye_l";
    public const string RightEye = "eye_r";

    /// <summary>Every joint, each after its parent.</summary>
    public static IReadOnlyList<string> Joints { get; } =
    [
        "root", "pelvis", "spine_01", "spine_02", "spine_03", "spine_04", "spine_05", "neck_01", "neck_02", "head",
        "eye_l", "eye_r", "clavicle_l", "upperarm_l", "upperarm_twist_01_l", "upperarm_twist_02_l", "lowerarm_l",
        "lowerarm_twist_01_l", "lowerarm_twist_02_l", "hand_l", "thumb_01_l", "thumb_02_l", "thumb_03_l",
        "index_metacarpal_l", "index_01_l", "index_02_l", "index_03_l", "middle_metacarpal_l", "middle_01_l",
        "middle_02_l", "middle_03_l", "ring_metacarpal_l", "ring_01_l", "ring_02_l", "ring_03_l",
        "pinky_metacarpal_l", "pinky_01_l", "pinky_02_l", "pinky_03_l", "clavicle_r", "upperarm_r",
        "upperarm_twist_01_r", "upperarm_twist_02_r", "lowerarm_r", "lowerarm_twist_01_r", "lowerarm_twist_02_r",
        "hand_r", "thumb_01_r", "thumb_02_r", "thumb_03_r", "index_metacarpal_r", "index_01_r", "index_02_r",
        "index_03_r", "middle_metacarpal_r", "middle_01_r", "middle_02_r", "middle_03_r", "ring_metacarpal_r",
        "ring_01_r", "ring_02_r", "ring_03_r", "pinky_metacarpal_r", "pinky_01_r", "pinky_02_r", "pinky_03_r",
        "thigh_l", "thigh_twist_01_l", "thigh_twist_02_l", "calf_l", "calf_twist_01_l", "calf_twist_02_l",
        "foot_l", "ball_l", "thigh_r", "thigh_twist_01_r", "thigh_twist_02_r", "calf_r", "calf_twist_01_r",
        "calf_twist_02_r", "foot_r", "ball_r",
    ];

    /// <summary>The spine, neck and head from the lowest up; the pelvis is below it.</summary>
    public static IReadOnlyList<string> Spine { get; } =
        ["spine_01", "spine_02", "spine_03", "spine_04", "spine_05", "neck_01", "neck_02", Head];

    public static RigLimb LeftArm { get; } = new("upperarm_l", "lowerarm_l", "hand_l");
    public static RigLimb RightArm { get; } = new("upperarm_r", "lowerarm_r", "hand_r");
    public static RigLimb LeftLeg { get; } = new("thigh_l", "calf_l", "foot_l");
    public static RigLimb RightLeg { get; } = new("thigh_r", "calf_r", "foot_r");

    /// <summary>The toes' joints, under each foot.</summary>
    public const string LeftBall = "ball_l";
    public const string RightBall = "ball_r";

    public static RigHand LeftHand { get; } = Hand("l");
    public static RigHand RightHand { get; } = Hand("r");

    /// <summary>The morph targets every face on this rig has.</summary>
    public static IReadOnlyList<string> FaceMorphs { get; } =
        ["blink_L", "blink_R", "mouth_open", "mouth_oh", "mouth_smile", "mouth_frown", "brow_up", "brow_furrow"];

    /// <summary>
    /// The sixteen twist joints. Forearm and calf twists follow the hand's or foot's roll, 01 the nearer to it; upper arm
    /// and thigh twists turn back against the limb that carries them, 01 the nearer to the body.
    /// </summary>
    public static IReadOnlyList<RigTwist> Twists { get; } =
    [
        .. Chain("upperarm_l", "lowerarm_l", "upperarm_twist", "l", -0.8f, -0.2f, JointTwistKind.Counter),
        .. Chain("upperarm_r", "lowerarm_r", "upperarm_twist", "r", -0.8f, -0.2f, JointTwistKind.Counter),
        .. Chain("lowerarm_l", "hand_l", "lowerarm_twist", "l", 0.8f, 0.2f, JointTwistKind.Follow),
        .. Chain("lowerarm_r", "hand_r", "lowerarm_twist", "r", 0.8f, 0.2f, JointTwistKind.Follow),
        .. Chain("thigh_l", "calf_l", "thigh_twist", "l", -1f, -0.5f, JointTwistKind.Counter),
        .. Chain("thigh_r", "calf_r", "thigh_twist", "r", -1f, -0.5f, JointTwistKind.Counter),
        .. Chain("calf_l", "foot_l", "calf_twist", "l", 1f, 0.5f, JointTwistKind.Follow),
        .. Chain("calf_r", "foot_r", "calf_twist", "r", 1f, 0.5f, JointTwistKind.Follow),
    ];

    private static RigTwist[] Chain(string from, string to, string joint, string side, float first, float second, JointTwistKind kind) =>
        [new($"{joint}_01_{side}", from, to, first, kind), new($"{joint}_02_{side}", from, to, second, kind)];

    private static RigHand Hand(string side)
    {
        string[] fingers = ["index", "middle", "ring", "pinky"];
        string[] Digit(string name) => [$"{name}_01_{side}", $"{name}_02_{side}", $"{name}_03_{side}"];
        return new([.. fingers.Select(Digit)], Digit("thumb"), [.. fingers.Select(finger => $"{finger}_metacarpal_{side}")]);
    }
}
