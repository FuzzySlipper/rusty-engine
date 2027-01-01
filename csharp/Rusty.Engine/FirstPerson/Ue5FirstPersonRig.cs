using System.Numerics;
using System.Text.Json;

namespace Rusty.Engine.FirstPerson;

/// <summary>
/// The first-person rig new arms, clips and weapons are made on, as data: Asset Studio's locked <c>first-person-v1</c>
/// contract (<c>fp-view-68</c>). The arms, hands and legs are <see cref="Ue5HumanoidRig"/>'s, hung from a root at the
/// eye that looks along +Z, with joints of their own for the weapons and the camera. Its clips hold the weapon as well
/// as the hands, so the arms play them as they are and the weapon rides its joint.
/// </summary>
public static class Ue5FirstPersonRig
{
    public const string Root = "root";

    /// <summary>The camera's motion over the player's view.</summary>
    public const string Camera = "camera";

    /// <summary>The held weapons: the grip at the joint, the barrel or blade along +Z, its top along +Y.</summary>
    public const string RightWeapon = "weapon_r";
    public const string LeftWeapon = "weapon_l";

    /// <summary>Every joint, each after its parent.</summary>
    public static IReadOnlyList<string> Joints { get; } =
    [
        "root", "camera", "weapon_r", "weapon_l", "pelvis", "spine_05", "clavicle_l", "upperarm_l",
        "upperarm_twist_01_l", "upperarm_twist_02_l", "lowerarm_l", "lowerarm_twist_01_l", "lowerarm_twist_02_l",
        "hand_l", "thumb_01_l", "thumb_02_l", "thumb_03_l", "index_metacarpal_l", "index_01_l", "index_02_l",
        "index_03_l", "middle_metacarpal_l", "middle_01_l", "middle_02_l", "middle_03_l", "ring_metacarpal_l",
        "ring_01_l", "ring_02_l", "ring_03_l", "pinky_metacarpal_l", "pinky_01_l", "pinky_02_l", "pinky_03_l",
        "clavicle_r", "upperarm_r", "upperarm_twist_01_r", "upperarm_twist_02_r", "lowerarm_r",
        "lowerarm_twist_01_r", "lowerarm_twist_02_r", "hand_r", "thumb_01_r", "thumb_02_r", "thumb_03_r",
        "index_metacarpal_r", "index_01_r", "index_02_r", "index_03_r", "middle_metacarpal_r", "middle_01_r",
        "middle_02_r", "middle_03_r", "ring_metacarpal_r", "ring_01_r", "ring_02_r", "ring_03_r",
        "pinky_metacarpal_r", "pinky_01_r", "pinky_02_r", "pinky_03_r", "thigh_l", "calf_l", "foot_l", "ball_l",
        "thigh_r", "calf_r", "foot_r", "ball_r",
    ];

    /// <summary>
    /// The eight twist joints, of <see cref="Ue5HumanoidRig.Twists"/>: each forearm's two follow its hand's roll and each
    /// upper arm's two turn back against its own. The legs have none on this rig. <see cref="Arms"/> has them already; a
    /// product that poses the arms itself resolves them (<see cref="RigTwist.Resolve"/>).
    /// </summary>
    public static IReadOnlyList<RigTwist> Twists { get; } = [.. Ue5HumanoidRig.Twists.Where(twist => Joints.Contains(twist.Joint))];

    /// <summary>
    /// An arms model on this rig and the clips it plays: the rig's joints and twists, its root at the eye and turned to
    /// look along -Z. <paramref name="clip"/> is the clip under every other (an idle, say), from the model or one of its
    /// <paramref name="packs"/>. Arms that also reach for weapons without clips set <see cref="ArmRig.Palm"/> and
    /// <see cref="ArmRig.Grip"/> too.
    /// </summary>
    public static ArmRig Arms(string model, string clip, params ArmClipPack[] packs) =>
        new(model, clip, new Vector3(0, 180, 0), Arm(Ue5HumanoidRig.RightArm, Ue5HumanoidRig.RightHand, RightWeapon),
            Arm(Ue5HumanoidRig.LeftArm, Ue5HumanoidRig.LeftHand, LeftWeapon), DigitFrames.Measured, Vector3.Zero, new HeldShape(HandShape.None))
        {
            FromEye = true,
            Camera = Camera,
            Packs = packs,
        };

    private static ArmJoints Arm(RigLimb arm, RigHand hand, string weapon)
    {
        ArmTwist[] Twists(string from) => [.. Ue5FirstPersonRig.Twists.Where(twist => twist.From == from).Select(twist => new ArmTwist(twist.Joint, twist.Share))];
        return new(arm.Upper, arm.Lower, arm.End, [.. hand.Fingers.Select(finger => finger.ToArray())], [.. hand.Thumb])
        {
            Twist = Twists(arm.Lower),
            UpperTwist = Twists(arm.Upper),
            Weapon = weapon,
        };
    }
}

/// <summary>
/// How a weapon's model hangs on its weapon joint, as the clip file it was solved for says
/// (<see cref="FirstPersonArms.Mount"/>): the joint, and the model's place, turn and scale on it.
/// </summary>
public sealed record WeaponMount(string Joint, Vector3 Position, Quaternion Turn, float Scale)
{
    /// <summary>
    /// The mount in a GLB's <c>asset.extras</c> (<see cref="IAnimationService.ReadAssetExtras"/>, at
    /// <c>firstPerson.weapon</c>), or null when it has none.
    /// </summary>
    public static WeaponMount? Read(ReadOnlyMemory<byte> extras)
    {
        if (extras.IsEmpty) return null;
        using JsonDocument document = JsonDocument.Parse(extras);
        if (!document.RootElement.TryGetProperty("firstPerson", out JsonElement view) || !view.TryGetProperty("weapon", out JsonElement weapon)) return null;
        JsonElement mount = weapon.GetProperty("mount"), at = mount.GetProperty("position"), turn = mount.GetProperty("quaternion");
        return new(weapon.GetProperty("joint").GetString()!, new(at[0].GetSingle(), at[1].GetSingle(), at[2].GetSingle()),
            Quaternion.Normalize(new(turn[0].GetSingle(), turn[1].GetSingle(), turn[2].GetSingle(), turn[3].GetSingle())), mount.GetProperty("scale").GetSingle());
    }

    /// <summary>Where the weapon's model is drawn (camera space) when it is held at a grip and turn, as <see cref="FirstPersonArms.Ride"/> gives them.</summary>
    public Transform Place((Vector3 Grip, Quaternion Look) held)
    {
        Quaternion joint = held.Look * HeldFrames.HalfTurn;
        return new(held.Grip + Vector3.Transform(Position, joint), Quaternion.Normalize(joint * Turn), new Vector3(Scale));
    }
}
