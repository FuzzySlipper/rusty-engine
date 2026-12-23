using System.Numerics;
using Rusty.Engine;

namespace CsharpCity;

/// <summary>What a face of a building or a prop is made of. Each building picks its own colour of each.</summary>
internal enum Surface : uint { Stone, Lower, Upper, Timber, Roof, Glass, Door, Lamp, Leaf }

/// <summary>
/// The few materials every building and prop shares: five textures in some fifty colours. A town of
/// hundreds of meshes in few materials is what Dagger's cities draw.
/// </summary>
internal sealed class Palette : IDisposable
{
    private static readonly Vector3 WindowGlow = new(1, 0.66f, 0.3f), LampGlow = new(1, 0.72f, 0.4f);
    private const float WindowGlowIntensity = 1.1f, LampGlowIntensity = 7;
    private static readonly uint[] StoneTints = [0xb8b2a6, 0xa49f96, 0xc2b8a4, 0x98979a];
    private static readonly uint[] WallTints = [0xe8dcc2, 0xd9c39a, 0xc9d0c4, 0xe3c6ae, 0xb9c4cf, 0xd6b17c, 0xefe9da, 0xc79f86];
    private static readonly uint[] BrickTints = [0xd08a6c, 0xc07860, 0xd8a078, 0xb48474, 0xc89a80, 0xd4aa8c];
    private static readonly uint[] BoardTints = [0xc8a47c, 0xb08e6c, 0x9cb0a4, 0xc4b49c, 0xb08870, 0xaebac4];
    private static readonly uint[] TimberTints = [0x705640, 0x846a50, 0x605248, 0x90806c];
    private static readonly uint[] RoofTints = [0xbc7050, 0x94796c, 0x7c8694, 0xa88468, 0xa06450, 0x7c8a70, 0xc4865e, 0x70737e];
    private static readonly uint[] DoorTints = [0x8a6446, 0x4c8272, 0xa84c44, 0x4c6c9c, 0x9c8648, 0x6c564c];
    private static readonly uint[] LeafTints = [0x5c7a3c, 0x4a6c40, 0x748848, 0x3e5c38];
    private static readonly uint[] GlassTints = [0x2c3a48, 0x38424a];

    private readonly List<IDisposable> owned = [];
    private readonly IGraphicsService graphics;
    private readonly Material[] stone, plaster, brick, boards, timber, roof, door, glass, leaf;
    private readonly Material lamp;

    public Palette(IGraphicsService graphics)
    {
        this.graphics = graphics;
        stone = Tinted("stone.png", StoneTints, 0.9f);
        plaster = Tinted("plaster.png", WallTints, 0.92f);
        brick = Tinted("brick.png", BrickTints, 0.88f);
        boards = Tinted("boards.png", BoardTints, 0.85f);
        timber = Tinted("boards.png", TimberTints, 0.8f);
        roof = Tinted("shingles.png", RoofTints, 0.86f);
        door = Tinted("boards.png", DoorTints, 0.7f);
        leaf = Tinted("plaster.png", LeafTints, 0.95f);
        glass = [.. GlassTints.Select(tint => Keep(graphics.CreateMaterial(Glass(tint, false))))];
        lamp = Keep(graphics.CreateMaterial(Lamp(false)));
    }

    public int Count => stone.Length + plaster.Length + brick.Length + boards.Length + timber.Length + roof.Length + door.Length + glass.Length + leaf.Length + 1;

    /// <summary>Lights the windows and the lamps' glass, or puts them out.</summary>
    public void Glow(bool lit)
    {
        for (int index = 0; index < glass.Length; index++) graphics.UpdateMaterial(new(glass[index], Glass(GlassTints[index], lit)));
        graphics.UpdateMaterial(new(lamp, Lamp(lit)));
    }

    /// <summary>One building's materials.</summary>
    public Func<Surface, Material> Choose(Random random)
    {
        Material[] walls = [.. plaster, .. brick, .. boards];
        Material[] chosen =
        [
            Pick(stone), Pick(walls), Pick(walls), Pick(timber), Pick(roof), Pick(glass), Pick(door), lamp, Pick(leaf),
        ];
        return surface => chosen[(int)surface];

        Material Pick(Material[] from) => from[random.Next(from.Length)];
    }

    public void Dispose()
    {
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
    }

    private Material[] Tinted(string texture, uint[] tints, float roughness)
    {
        RenderResource picture = Keep(graphics.OpenResource(new(texture, TextureFilter.NearestMipmapped, TextureWrap.Repeat)).Handle);
        return [.. tints.Select(tint => Keep(graphics.CreateMaterial(new MaterialRequest(Tint(tint), picture, roughness, White, Vector3.Zero, 0, false))))];
    }

    private static MaterialRequest Glass(uint tint, bool lit) => Plain(tint, 0.15f, WindowGlow, lit ? WindowGlowIntensity : 0);

    private static MaterialRequest Lamp(bool lit) => Plain(0xffe0b0, 0.5f, LampGlow, lit ? LampGlowIntensity : 0);

    private static MaterialRequest Plain(uint tint, float roughness, Vector3 glow, float intensity) =>
        new(Tint(tint), default(RenderResourceReference), roughness, White, glow, intensity, false);

    private static readonly Color White = new(1, 1, 1, 1);

    private static Color Tint(uint rgb)
    {
        static float Linear(uint channel) => MathF.Pow((channel & 0xff) / 255f, 2.2f);
        return new(Linear(rgb >> 16), Linear(rgb >> 8), Linear(rgb), 1);
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}

/// <summary>Houses and what stands about them, each a mesh of its own from a seeded random. A house faces +z.</summary>
internal static class Buildings
{
    private const float BaseHeight = 0.45f, StoreyHeight = 2.7f, Jetty = 0.25f, Beam = 0.18f, Eaves = 0.45f;
    private const float WindowWidth = 0.9f, WindowHeight = 1.2f, WindowSpacing = 2.2f;
    private const float DoorWidth = 1.1f, DoorHeight = 2.1f;

    public static Shapes House(Random random)
    {
        Shapes house = new();
        float width = 7 + 3.5f * random.NextSingle(), depth = 7 + 2 * random.NextSingle();
        int storeys = 1 + random.Next(3);
        house.Box(Surface.Stone, new(0, BaseHeight / 2, 0), new(width + 0.3f, BaseHeight, depth + 0.3f));
        float floor = BaseHeight;
        for (int storey = 0; storey < storeys; storey++)
        {
            Surface wall = storey == 0 ? Surface.Lower : Surface.Upper;
            Vector3 size = new(width + Jetty * 2 * storey, StoreyHeight, depth);
            Vector3 middle = new(0, floor + StoreyHeight / 2, 0);
            house.Box(wall, middle, size);
            foreach (float x in (float[])[-1, 1])
            foreach (float z in (float[])[-1, 1])
                house.Box(Surface.Timber, middle + new Vector3(x, 0, z) * (size with { Y = 0 }) / 2, new(Beam, StoreyHeight, Beam));
            house.Box(Surface.Timber, middle with { Y = floor + StoreyHeight }, new(size.X + Beam, Beam, size.Z + Beam));
            Windows(house, middle, size, storey == 0);
            floor += StoreyHeight;
        }
        house.Box(Surface.Door, new(0, BaseHeight + DoorHeight / 2, depth / 2 + 0.04f), new(DoorWidth, DoorHeight, 0.12f));
        house.Box(Surface.Timber, new(0, BaseHeight + DoorHeight + 0.1f, depth / 2 + 0.25f), new(DoorWidth + 0.6f, 0.12f, 0.6f));
        house.Box(Surface.Stone, new(0, BaseHeight / 4, depth / 2 + 0.5f), new(DoorWidth + 0.4f, BaseHeight / 2, 0.8f));
        Roof(house, floor, width + Jetty * 2 * (storeys - 1), depth, 0.75f + 0.5f * random.NextSingle(), random.Next(3) == 0);
        float chimney = (random.Next(2) * 2 - 1) * width * 0.3f;
        house.Box(Surface.Stone, new(chimney, floor + depth * 0.35f, -depth * 0.2f), new(0.8f, depth * 0.7f, 0.8f));
        return house;
    }

    private static void Windows(Shapes house, Vector3 middle, Vector3 size, bool ground)
    {
        int across = (int)(size.X / WindowSpacing);
        for (int index = 0; index < across; index++)
        {
            float x = (index - (across - 1) / 2f) * WindowSpacing;
            foreach (int side in (int[])[-1, 1])
            {
                // The door has the middle of the front.
                if (ground && side == 1 && MathF.Abs(x) < (DoorWidth + WindowWidth) / 2 + 0.2f) continue;
                Vector3 at = middle + new Vector3(x, 0.1f, side * size.Z / 2);
                house.Box(Surface.Glass, at, new(WindowWidth, WindowHeight, 0.06f));
                house.Box(Surface.Timber, at - Vector3.UnitY * WindowHeight / 2, new(WindowWidth + 0.3f, 0.12f, 0.3f));
                house.Box(Surface.Timber, at + Vector3.UnitY * WindowHeight / 2, new(WindowWidth + 0.2f, 0.1f, 0.16f));
                house.Box(Surface.Timber, at, new(0.07f, WindowHeight, 0.1f));
            }
        }
    }

    private static void Roof(Shapes house, float eaves, float width, float depth, float pitch, bool toStreet)
    {
        // The ridge runs along the street, or toward it.
        float length = (toStreet ? depth : width) / 2 + Eaves, half = (toStreet ? width : depth) / 2, reach = half + Eaves;
        float ridge = eaves + half * pitch, foot = eaves - Eaves * pitch;
        Vector3 At(float along, float y, float across) => toStreet ? new(-across, y, along) : new(along, y, across);
        house.Face(Surface.Roof, At(-length, foot, reach), At(length, foot, reach), At(length, ridge, 0), At(-length, ridge, 0));
        house.Face(Surface.Roof, At(length, foot, -reach), At(-length, foot, -reach), At(-length, ridge, 0), At(length, ridge, 0));
        // Its underside, which shows from the street.
        house.Face(Surface.Timber, At(-length, ridge - 0.12f, 0), At(length, ridge - 0.12f, 0), At(length, foot - 0.12f, reach), At(-length, foot - 0.12f, reach));
        house.Face(Surface.Timber, At(length, ridge - 0.12f, 0), At(-length, ridge - 0.12f, 0), At(-length, foot - 0.12f, -reach), At(length, foot - 0.12f, -reach));
        float gable = length - Eaves;
        house.Face(Surface.Upper, At(gable, eaves, half), At(gable, eaves, -half), At(gable, ridge, 0));
        house.Face(Surface.Upper, At(-gable, eaves, -half), At(-gable, eaves, half), At(-gable, ridge, 0));
    }

    /// <summary>One of the things that stand about: barrels, crates, stacked wood, fences, troughs, benches, bushes in tubs.</summary>
    public static Shapes Prop(int kind, Random random)
    {
        Shapes prop = new();
        float scale = 0.8f + 0.5f * random.NextSingle();
        switch (kind % PropKinds)
        {
            case 0:
                prop.Turned(Surface.Door, 12, (0.26f * scale, 0), (0.34f * scale, 0.45f * scale), (0.27f * scale, 0.9f * scale), (0, 0.88f * scale));
                prop.Turned(Surface.Timber, 12, (0.345f * scale, 0.28f * scale), (0.355f * scale, 0.34f * scale), (0, 0.34f * scale));
                break;
            case 1:
                prop.Box(Surface.Timber, new(0, 0.35f * scale, 0), new(0.7f * scale));
                prop.Box(Surface.Door, new(0, 0.35f * scale, 0), new(0.74f * scale, 0.5f * scale, 0.6f * scale));
                break;
            case 2:
                for (int log = 0; log < 9; log++)
                    prop.Box(Surface.Timber, new((log % 3 - 1) * 0.3f, 0.14f + log / 3 * 0.27f, 0.05f * (log % 2)), new(0.25f, 0.24f, 1.2f * scale));
                break;
            case 3:
                for (int post = -2; post <= 2; post++) prop.Box(Surface.Timber, new(post * 0.5f, 0.5f, 0), new(0.1f, 1, 0.08f));
                foreach (float rail in (float[])[0.35f, 0.75f]) prop.Box(Surface.Upper, new(0, rail, 0.05f), new(2.3f, 0.12f, 0.05f));
                break;
            case 4:
                prop.Box(Surface.Stone, new(0, 0.25f, 0), new(1.4f * scale, 0.5f, 0.6f));
                prop.Box(Surface.Door, new(0, 0.49f, 0), new(1.2f * scale, 0.05f, 0.4f));
                break;
            case 5:
                prop.Box(Surface.Timber, new(0, 0.45f, 0), new(1.5f * scale, 0.08f, 0.4f));
                foreach (int leg in (int[])[-1, 1]) prop.Box(Surface.Stone, new(leg * 0.55f * scale, 0.21f, 0), new(0.15f, 0.42f, 0.35f));
                break;
            case 6:
                prop.Box(Surface.Door, new(0, 0.2f, 0), new(0.6f, 0.4f, 0.6f));
                prop.Turned(Surface.Leaf, 9, (0.2f, 0.4f), (0.45f * scale, 0.75f), (0.38f * scale, 1.1f * scale), (0, 1.5f * scale));
                break;
            default:
                prop.Turned(Surface.Upper, 9, (0.3f * scale, 0), (0.33f * scale, 0.35f), (0.16f * scale, 0.6f), (0, 0.72f));
                break;
        }
        return prop;
    }

    public const int PropKinds = 8;

    /// <summary>A post with a lit lantern, whose flame is at <see cref="LampFlame"/>.</summary>
    public static Shapes LampPost()
    {
        Shapes post = new();
        post.Turned(Surface.Stone, 8, (0.24f, 0), (0.2f, 0.4f), (0, 0.45f));
        post.Turned(Surface.Timber, 8, (0.08f, 0.3f), (0.06f, 3.1f), (0, 3.1f));
        post.Box(Surface.Lamp, LampFlame, new(0.26f, 0.34f, 0.26f));
        post.Turned(Surface.Timber, 6, (0.26f, 3.5f), (0, 3.75f));
        return post;
    }

    public static readonly Vector3 LampFlame = new(0, 3.3f, 0);

    /// <summary>A shop sign, hanging from its origin and swinging about x.</summary>
    public static Shapes Sign()
    {
        Shapes sign = new();
        sign.Box(Surface.Door, new(0, -0.5f, 0), new(0.08f, 0.7f, 0.9f));
        sign.Box(Surface.Timber, new(0, -0.08f, 0), new(0.12f, 0.12f, 1));
        return sign;
    }

    /// <summary>What the walker carries: a lantern on a stick.</summary>
    public static Shapes Rig()
    {
        Shapes rig = new();
        rig.Box(Surface.Timber, new(0, -0.18f, 0), new(0.03f, 0.4f, 0.03f));
        rig.Box(Surface.Lamp, new(0, 0.08f, 0), new(0.09f, 0.12f, 0.09f));
        rig.Box(Surface.Door, new(0, 0.16f, 0), new(0.12f, 0.03f, 0.12f));
        return rig;
    }

    /// <summary>The market's well, under its own roof.</summary>
    public static Shapes Well()
    {
        Shapes well = new();
        well.Turned(Surface.Stone, 14, (1.3f, 0), (1.2f, 0.9f), (0.95f, 0.9f), (0.95f, 0.2f), (0, 0.2f));
        foreach (int side in (int[])[-1, 1]) well.Box(Surface.Timber, new(side * 1.1f, 1.5f, 0), new(0.16f, 3, 0.16f));
        well.Box(Surface.Timber, new(0, 2.2f, 0), new(2.2f, 0.14f, 0.14f));
        well.Turned(Surface.Roof, 4, (2.1f, 2.9f), (0, 4.2f));
        return well;
    }

    /// <summary>A market stall under an awning.</summary>
    public static Shapes Stall()
    {
        Shapes stall = new();
        stall.Box(Surface.Lower, new(0, 0.5f, 0), new(2.6f, 1, 0.9f));
        for (int x = -1; x <= 1; x += 2)
        for (int z = -1; z <= 1; z += 2)
            stall.Box(Surface.Timber, new(x * 1.35f, z > 0 ? 1.1f : 1.3f, z * 0.7f), new(0.09f, z > 0 ? 2.2f : 2.6f, 0.09f));
        stall.Face(Surface.Door, new(-1.6f, 2.15f, 1.1f), new(1.6f, 2.15f, 1.1f), new(1.6f, 2.65f, -0.9f), new(-1.6f, 2.65f, -0.9f));
        stall.Face(Surface.Door, new(-1.6f, 2.63f, -0.9f), new(1.6f, 2.63f, -0.9f), new(1.6f, 2.13f, 1.1f), new(-1.6f, 2.13f, 1.1f));
        return stall;
    }
}
