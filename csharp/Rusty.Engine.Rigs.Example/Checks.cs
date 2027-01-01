using System.Numerics;
using Rusty.Engine;

static class Checks
{
    public static Transform Unplaced { get; } = new(Vector3.Zero, Quaternion.Identity, Vector3.One);

    /// <summary>Half a turn about +Y: from the rig's +Z to the camera's -Z.</summary>
    public static Quaternion HalfTurn { get; } = new(0, 1, 0, 0);

    public static float Radians(float degrees) => degrees * MathF.PI / 180;

    /// <summary>The turn between two turns (degrees).</summary>
    public static float Apart(Quaternion a, Quaternion b)
    {
        Quaternion between = Quaternion.Inverse(a) * b;
        return 2 * MathF.Atan2(new Vector3(between.X, between.Y, between.Z).Length(), MathF.Abs(between.W)) * 180 / MathF.PI;
    }

    public static Quaternion Local(JointPose[] poses, uint parent, uint joint) =>
        Quaternion.Normalize(Quaternion.Inverse(poses[parent].Model.Rotation) * poses[joint].Model.Rotation);

    /// <summary>The line from a joint to another below it, in the first's own frame.</summary>
    public static Vector3 Line(JointPose[] poses, uint from, uint to) =>
        Vector3.Normalize(Vector3.Transform(poses[to].Model.Translation - poses[from].Model.Translation, Quaternion.Inverse(poses[from].Model.Rotation)));

    public static void Require(bool held, string message)
    {
        if (!held) throw new InvalidOperationException(message);
    }
}
