using System.Numerics;
using Rusty.Engine;

namespace CsharpSoftGround;

internal enum Of { Coat, Trousers, Skin, Hide, Mane, Wood }

/// <summary>The walkers as they are drawn: round limbs from joint to joint, and boards.</summary>
internal sealed class Figures : IDisposable
{
    private const ulong FirstLimb = 10_000;
    private static readonly (Of Of, Vector3 Colour, float Roughness)[] Stuffs =
    [
        (Of.Coat, new(0.16f, 0.07f, 0.05f), 0.9f), (Of.Trousers, new(0.045f, 0.055f, 0.075f), 0.95f), (Of.Skin, new(0.52f, 0.32f, 0.23f), 0.7f),
        (Of.Hide, new(0.16f, 0.075f, 0.035f), 0.55f), (Of.Mane, new(0.02f, 0.015f, 0.012f), 0.8f), (Of.Wood, new(0.21f, 0.13f, 0.07f), 0.85f),
    ];

    private readonly List<IDisposable> owned = [];
    private readonly Appearance[] looks;
    private readonly List<AppearanceFact> facts = [];

    public Figures(IEngineContext engine)
    {
        Color white = new(1, 1, 1, 1);
        looks = [.. Stuffs.Select(stuff =>
        {
            Material material = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(stuff.Colour.X, stuff.Colour.Y, stuff.Colour.Z, 1), default, stuff.Roughness, white, Vector3.Zero, 0, false)));
            return Keep(engine.Graphics.CreateMeshAppearance(Keep(engine.Graphics.CreateMeshResource(stuff.Of == Of.Wood ? Board(material) : Limb(material)))));
        })];
    }

    public Appearance Wood => looks[(int)Of.Wood];

    /// <summary>What the walkers look like now, valid until the next call.</summary>
    public IReadOnlyList<AppearanceFact> Draw(Man man, Horse horse)
    {
        facts.Clear();
        Dress(man);
        Dress(horse);
        return facts;
    }

    public void Dispose()
    {
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    private T Keep<T>(T thing) where T : IDisposable
    {
        owned.Add(thing);
        return thing;
    }

    private void Dress(Man man)
    {
        Vector3 up = Vector3.UnitY, ahead = man.Toward, right = Vector3.Cross(ahead, up), chest = man.Hips + up * 0.5f + ahead * 0.05f;
        void Limb(Vector3 from, Vector3 to, float thick, Of of, float deep = 0) => Add(from, to, thick, deep > 0 ? deep : thick, of, ahead);
        Limb(man.Hips - up * 0.1f, chest + up * 0.08f, 0.19f, Of.Coat, 0.125f);
        Limb(chest, chest + up * 0.17f, 0.06f, Of.Skin);
        Limb(chest + up * 0.12f + ahead * 0.02f, chest + up * 0.38f + ahead * 0.03f, 0.1f, Of.Skin);
        Limb(chest + up * 0.27f, chest + up * 0.41f + ahead * 0.02f, 0.115f, Of.Trousers);
        for (int at = 0; at < 2; at++)
        {
            float side = at * 2 - 1, swing = -side * man.Swing;
            Foot foot = man.Feet[at];
            Vector3 hip = man.Hips + right * side * 0.09f;
            Vector3 heel = foot.At + up * (0.09f + foot.Rolls * 0.1f) + foot.Toward * (foot.Rolls * 0.05f - 0.07f), knee = Joint(hip, heel, 0.44f, ahead);
            Limb(hip, knee, 0.082f, Of.Trousers);
            Limb(knee, heel, 0.062f, Of.Trousers);
            Limb(heel - foot.Toward * 0.05f, foot.At + up * 0.045f + foot.Toward * 0.13f, 0.05f, Of.Mane);
            Vector3 shoulder = chest + right * side * 0.21f, hand = shoulder - up * 0.52f + ahead * swing * 0.22f + right * side * 0.05f, elbow = Joint(shoulder, hand, 0.285f, -ahead);
            Limb(shoulder, elbow, 0.055f, Of.Coat);
            Limb(elbow, hand, 0.045f, Of.Coat);
            Limb(hand, hand + (hand - elbow) * 0.3f, 0.036f, Of.Skin);
        }
    }

    private void Dress(Horse horse)
    {
        Vector3 up = Vector3.UnitY, ahead = horse.Toward, right = Vector3.Cross(ahead, up), middle = horse.Middle;
        Vector3 neck = middle + ahead * 0.72f + up * 0.18f, poll = neck + ahead * 0.52f + up * 0.62f;
        void Limb(Vector3 from, Vector3 to, float thick, Of of, float deep = 0) => Add(from, to, thick, deep > 0 ? deep : thick, of, ahead);
        Limb(middle - ahead * 0.98f, middle + ahead * 0.92f, 0.29f, Of.Hide, 0.33f);
        Limb(neck - ahead * 0.1f, poll, 0.13f, Of.Hide, 0.2f);
        Limb(neck + up * 0.16f, poll + up * 0.1f, 0.05f, Of.Mane, 0.16f);
        Limb(poll + up * 0.04f, poll + ahead * 0.42f - up * 0.42f, 0.09f, Of.Hide, 0.115f);
        Limb(middle - ahead * 0.96f + up * 0.18f, middle - ahead * 1.12f - up * 0.62f, 0.07f, Of.Mane);
        for (int at = 0; at < 4; at++)
        {
            bool front = at % 2 == 1;
            Foot foot = horse.Feet[at];
            Vector3 hip = middle + ahead * (front ? 0.6f : -0.7f) + right * (at < 2 ? -0.17f : 0.17f) - up * 0.1f;
            Vector3 fetlock = foot.At + up * (0.13f + foot.Rolls * 0.05f) - foot.Toward * 0.03f, knee = Joint(hip, fetlock, 0.5f, front ? ahead : -ahead);
            Limb(hip, knee, front ? 0.1f : 0.13f, Of.Hide);
            Limb(knee, fetlock, 0.055f, Of.Hide);
            Limb(fetlock + up * 0.02f, foot.At, 0.066f, Of.Mane);
        }
        Vector3 along = horse.CartToward, across = Vector3.Cross(along, up), axle = (horse.Wheels[0] + horse.Wheels[1]) / 2, bed = axle + up * 0.22f;
        Vector3 back = bed - along * 1.15f, front2 = bed + along * 1.05f;
        foreach (float side in (float[])[-1, 1])
        {
            Limb(bed + across * side * 0.42f + along * 0.8f, middle + right * side * 0.36f + ahead * 0.45f, 0.03f, Of.Wood);
            for (float rise = 0; rise < 0.5f; rise += 0.2f) Limb(back + across * side * 0.56f + up * rise, front2 + across * side * 0.56f + up * rise, 0.03f, Of.Wood, 0.06f);
        }
        for (int board = -3; board <= 3; board++) Limb(back + across * board * 0.16f, front2 + across * board * 0.16f, 0.076f, Of.Wood, 0.02f);
        Limb(horse.Wheels[0] - across * 0.08f, horse.Wheels[1] + across * 0.08f, 0.04f, Of.Mane);
        const int spokes = 10;
        const float felloe = 0.035f, rim = Horse.WheelRadius - felloe;
        foreach (Vector3 wheel in horse.Wheels)
        {
            Vector3 On(float spoke)
            {
                (float sin, float cos) = MathF.SinCos(spoke / spokes * MathF.Tau - horse.Turned);
                return wheel + (along * cos + up * sin) * rim;
            }
            for (int spoke = 0; spoke < spokes; spoke++)
            {
                Limb(wheel, On(spoke), 0.02f, Of.Wood);
                Limb(On(spoke), On(spoke + 0.5f), 0.04f, Of.Wood, felloe);
                Limb(On(spoke + 0.5f), On(spoke + 1), 0.04f, Of.Wood, felloe);
            }
        }
    }

    /// <summary>A limb from one place to another, its first thickness across the walker's way.</summary>
    private void Add(Vector3 from, Vector3 to, float across, float deep, Of of, Vector3 toward)
    {
        Vector3 y = Vector3.Normalize(to - from), x = Vector3.Cross(y, toward);
        x = x.LengthSquared() > 1e-6f ? Vector3.Normalize(x) : Vector3.Normalize(Vector3.Cross(toward, Vector3.UnitY));
        Vector3 z = Vector3.Cross(x, y);
        Quaternion turn = Quaternion.CreateFromRotationMatrix(new(x.X, x.Y, x.Z, 0, y.X, y.Y, y.Z, 0, z.X, z.Y, z.Z, 0, 0, 0, 0, 1));
        facts.Add(new(FirstLimb + (ulong)facts.Count, false, 0, new(from, turn, new(across, (to - from).Length(), deep)), looks[(int)of], true, RenderLayer.Scene, ShadowCasting.Cast));
    }

    /// <summary>Where a joint between two places bends, <paramref name="bone"/> long either side.</summary>
    private static Vector3 Joint(Vector3 a, Vector3 b, float bone, Vector3 bends)
    {
        Vector3 along = Vector3.Normalize(b - a), aside = Vector3.Normalize(bends - along * Vector3.Dot(bends, along));
        return (a + b) / 2 + aside * MathF.Sqrt(MathF.Max(bone * bone - (b - a).LengthSquared() / 4, 0));
    }

    /// <summary>A round limb from y 0 to 1, of radius 1: a superellipse turned about, so a short one is as round as a long one.</summary>
    private static MeshResourceCreateRequest Limb(Material material)
    {
        const int round = 20, rings = 16;
        const float square = 3.2f;
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<uint> indices = [];
        for (int ring = 0; ring <= rings; ring++)
        {
            (float sin, float cos) = MathF.SinCos((ring / (float)rings - 0.5f) * MathF.PI);
            float y = MathF.CopySign(MathF.Pow(MathF.Abs(sin), 2 / square), sin), r = MathF.Pow(MathF.Max(cos, 0), 2 / square);
            Vector2 lean = Vector2.Normalize(new(MathF.Pow(r, square - 1), MathF.CopySign(2 * MathF.Pow(MathF.Abs(y), square - 1), y)));
            for (int turn = 0; turn <= round; turn++)
            {
                (float s, float c) = MathF.SinCos(turn / (float)round * MathF.Tau);
                positions.Add(new(c * r, 0.5f + 0.5f * y, s * r));
                normals.Add(new(c * lean.X, lean.Y, s * lean.X));
                uvs.Add(new(turn / (float)round, ring / (float)rings));
                if (ring == rings || turn == round) continue;
                uint a = (uint)(ring * (round + 1) + turn), above = a + round + 1;
                indices.AddRange([a, above, a + 1, a + 1, above, above + 1]);
            }
        }
        return Mesh(positions, normals, uvs, indices, material);
    }

    /// <summary>A board from y 0 to 1, 1 to either side.</summary>
    private static MeshResourceCreateRequest Board(Material material)
    {
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<uint> indices = [];
        foreach (Vector3 normal in (Vector3[])[Vector3.UnitX, -Vector3.UnitX, Vector3.UnitY, -Vector3.UnitY, Vector3.UnitZ, -Vector3.UnitZ])
        {
            uint first = (uint)positions.Count;
            Vector3 up = normal.Y != 0 ? Vector3.UnitZ : Vector3.UnitY, right = Vector3.Cross(up, normal);
            foreach (Vector2 corner in (Vector2[])[new(-1, -1), new(1, -1), new(1, 1), new(-1, 1)])
            {
                Vector3 at = normal + right * corner.X + up * corner.Y;
                positions.Add(at with { Y = (at.Y + 1) / 2 });
                normals.Add(normal);
                uvs.Add((corner + Vector2.One) / 2);
            }
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
        return Mesh(positions, normals, uvs, indices, material);
    }

    private static MeshResourceCreateRequest Mesh(List<Vector3> positions, List<Vector3> normals, List<Vector2> uvs, List<uint> indices, Material material) =>
        new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), indices.ToArray(), new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) });
}
