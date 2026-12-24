using System.Numerics;
using Rusty.Engine;

namespace CsharpSkirmish;

/// <summary>How somebody stands.</summary>
internal enum Pose { Aims, Loads, Stands, StridesLeft, StridesRight }

/// <summary>Every mesh there is but the trees', and which object shows which.</summary>
internal sealed class Look
{
    private readonly IEngineContext engine;
    private readonly Dictionary<Stuff, Material> materials;
    private readonly Dictionary<(Stuff Coat, Pose Pose), Appearance> men = [];
    private readonly List<AppearanceFact> changed = [];
    private readonly List<ulong> gone = [];

    internal Look(IEngineContext engine)
    {
        this.engine = engine;
        Color white = new(1, 1, 1, 1);
        Material Paint(float r, float g, float b, float roughness, float metal = 0, float glow = 0) => engine.Graphics.CreateMaterial(
            new MaterialRequest(new Color(r, g, b, 1), default, roughness, white, new Vector3(1, 0.28f, 0.05f), glow, false) with { Metalness = metal });
        materials = new()
        {
            [Stuff.Red] = Paint(0.2f, 0.012f, 0.01f, 0.9f), [Stuff.Blue] = Paint(0.012f, 0.022f, 0.075f, 0.9f), [Stuff.White] = Paint(0.42f, 0.4f, 0.35f, 0.9f),
            [Stuff.Grey] = Paint(0.09f, 0.085f, 0.08f, 0.9f), [Stuff.Black] = Paint(0.012f, 0.011f, 0.01f, 0.55f), [Stuff.Skin] = Paint(0.36f, 0.19f, 0.12f, 0.7f),
            [Stuff.Wood] = Paint(0.09f, 0.045f, 0.02f, 0.75f), [Stuff.Steel] = Paint(0.5f, 0.5f, 0.51f, 0.35f, 1), [Stuff.Bronze] = Paint(0.5f, 0.31f, 0.11f, 0.4f, 1),
            [Stuff.Horse] = Paint(0.055f, 0.026f, 0.014f, 0.55f), [Stuff.Stone] = Paint(0.17f, 0.15f, 0.12f, 0.95f), [Stuff.Water] = Paint(0.012f, 0.018f, 0.016f, 0.06f),
            [Stuff.Coal] = Paint(0.02f, 0.012f, 0.01f, 0.9f, 0, 5),
        };
        foreach (Stuff coat in (Stuff[])[Stuff.Red, Stuff.Blue, Stuff.White])
        foreach (Pose pose in Enum.GetValues<Pose>())
            men[(coat, pose)] = Of(Shape(coat, pose));
    }

    internal Appearance Of(Shapes shapes) => engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(shapes.Mesh(materials)));

    internal Appearance Man(Stuff coat, Pose pose) => men[(coat, pose)];

    internal void Put(ulong id, Appearance look, Vector3 at, float yaw = 0) => Put(id, look, at, Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw));

    internal void Put(ulong id, Appearance look, Vector3 at, Quaternion turn) =>
        changed.Add(new(id, false, 0, new Transform(at, turn, Vector3.One), look, true, RenderLayer.Scene));

    internal void Take(ulong id) => gone.Add(id);

    /// <summary>What was put and taken since the last time is shown at once.</summary>
    internal void Publish()
    {
        if (changed.Count + gone.Count == 0) return;
        engine.Graphics.PublishChanges(new(changed.ToArray(), gone.ToArray(), ReadOnlyMemory<MeshJointAttachment>.Empty));
        changed.Clear();
        gone.Clear();
    }

    /// <summary>A man of 1.75 metres facing −z.</summary>
    private static Shapes Shape(Stuff coat, Pose pose)
    {
        Shapes man = new();
        bool strides = pose is Pose.StridesLeft or Pose.StridesRight;
        foreach (float side in (float[])[-1, 1])
        {
            float ahead = strides ? (pose == Pose.StridesLeft ? -side : side) : pose == Pose.Aims ? -0.35f * side : 0.05f * side;
            Vector3 hip = new(0.09f * side, 0.86f, 0), knee = new(0.1f * side, 0.47f, -0.2f * ahead - (strides ? 0.1f : 0)), foot = new(0.1f * side, 0.1f + (strides ? 0.12f * MathF.Max(-ahead, 0) : 0), 0.42f * ahead);
            if (!strides) (knee.Z, foot.Z) = (0.5f * ahead * 0.4f, ahead * 0.4f);
            man.Limb(Stuff.Grey, 8, (hip, 0.095f), (knee, 0.065f), (foot, 0.05f));
            man.Limb(Stuff.Black, 8, (Vector3.Lerp(knee, foot, 0.35f), 0.068f), (foot - Vector3.UnitY * 0.06f, 0.058f));
            man.Box(Stuff.Black, foot + new Vector3(0, -0.06f, -0.05f), new(0.09f, 0.07f, 0.26f));
        }
        float lean = strides ? -0.09f : 0;
        Vector3 Up(float height) => new(0, height, lean * (height - 0.9f) / 0.6f);
        man.Limb(coat, 12, (Up(0.7f), 0.2f), (Up(0.98f), 0.155f), (Up(1.2f), 0.18f), (Up(1.38f), 0.175f), (Up(1.46f), 0.1f), (Up(1.5f), 0.065f));
        if (coat != Stuff.White)
        {
            man.Limb(Stuff.White, 12, (Up(0.96f), 0.163f), (Up(1.01f), 0.163f));
            foreach (float way in (float[])[-1, 1])
                man.Box(Stuff.White, Up(1.2f) + new Vector3(0, 0, way * 0.176f), new(0.055f, 0.46f, 0.012f), Quaternion.CreateFromAxisAngle(Vector3.UnitZ, 0.6f * way));
            man.Box(Stuff.Black, Up(0.92f) + new Vector3(0.17f, 0, 0.1f), new(0.09f, 0.17f, 0.2f));
        }
        man.Limb(Stuff.Skin, 8, (Up(1.46f), 0.055f), (Up(1.56f), 0.055f));
        man.Ball(Stuff.Skin, Up(1.62f), 0.1f, 1.15f);
        if (coat == Stuff.White) man.Limb(Stuff.Grey, 12, (Up(1.67f), 0.16f), (Up(1.685f), 0.16f), (Up(1.69f), 0.105f), (Up(1.77f), 0.09f));
        else man.Limb(Stuff.Black, 12, (Up(1.66f), 0.112f), (Up(1.88f), 0.128f)).Box(Stuff.Black, Up(1.67f) + new Vector3(0, 0, -0.12f), new(0.17f, 0.015f, 0.09f))
            .Box(Stuff.Bronze, Up(1.77f) + new Vector3(0, 0, -0.12f), new(0.07f, 0.09f, 0.02f));

        (Vector3 right, Vector3 left) = pose switch
        {
            Pose.Aims => (new Vector3(0.1f, 1.37f, -0.2f), new Vector3(0.02f, 1.36f, -0.62f)),
            Pose.Loads => (new(0.08f, 1.5f, -0.34f), new(-0.08f, 1.08f, -0.33f)),
            Pose.StridesLeft => (new(0.24f, 1.05f, -0.3f), new(-0.24f, 1.0f, 0.22f)),
            Pose.StridesRight => (new(0.24f, 1.0f, 0.22f), new(-0.24f, 1.05f, -0.3f)),
            _ => (new(0.25f, 0.88f, -0.04f), new(-0.25f, 0.88f, -0.04f)),
        };
        foreach ((Vector3 hand, float side) in ((Vector3, float)[])[(right, 1), (left, -1)])
        {
            Vector3 shoulder = Up(1.4f) + new Vector3(0.18f * side, 0, 0), elbow = (shoulder + hand) / 2 + new Vector3(0.09f * side, pose == Pose.Stands ? 0 : -0.1f, 0.04f);
            man.Limb(coat, 8, (shoulder, 0.07f), (elbow, 0.055f), (Vector3.Lerp(elbow, hand, 0.85f), 0.045f));
            man.Ball(Stuff.Skin, hand, 0.045f);
        }
        if (coat != Stuff.White && pose is Pose.Aims or Pose.Loads)
        {
            (Vector3 butt, Vector3 along) = pose == Pose.Aims ? (new Vector3(0.11f, 1.4f, 0.12f), -Vector3.UnitZ) : (new Vector3(-0.08f, 0.06f, -0.34f), Vector3.Normalize(new(0.05f, 1, -0.02f)));
            Vector3 drop = pose == Pose.Aims ? -Vector3.UnitY * 0.05f : Vector3.UnitZ * 0.05f;
            man.Limb(Stuff.Wood, 6, (butt + drop, 0.045f), (butt + along * 0.32f, 0.024f), (butt + along * 1.1f, 0.019f));
            man.Limb(Stuff.Steel, 6, (butt + along * 0.35f - drop * 0.35f, 0.014f), (butt + along * Line.MuzzleReach - drop * 0.35f, 0.012f));
        }
        return man;
    }
}
