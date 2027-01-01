using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeObjects;

/// <summary>How a surface looks: a picture of the scenes of cubes, and its colour times that.</summary>
internal sealed record Look(string Picture, uint Tint)
{
    /// <summary>The picture's size in cubes.</summary>
    public float Span { get; init; } = 128;
    public float Roughness { get; init; } = 0.8f;
    public float Metalness { get; init; }
    /// <summary>How far tone goes from cube to cube, from patch to patch, and over whole stretches.</summary>
    public Vector3 Tones { get; init; } = new(0.09f, 0.08f, 0.16f);
    /// <summary>The length and height of a patch, in cubes.</summary>
    public Vector2 Patch { get; init; } = new(3, 2);
    public (uint Color, float Intensity) Glow { get; init; }
    public float Alpha { get; init; } = 1;
}

/// <summary>What <see cref="CubeReliefRequest"/> says of a material.</summary>
internal sealed record Cut(string Picture, uint Border, float Wear);

/// <summary>What something is made of: how it looks, how it is cut, and what it is to fire, blasts, knocks and scales.</summary>
internal sealed record Stuff(string Name, Look Look, Matter Matter, Cut? Cut = null);

/// <summary>
/// The surfaces of the house and of the things in it by the names their authors gave them. Those of the things are the names of
/// the Voxel Lab's set in <c>models/home.json</c>, whose colours are only the lab's.
/// </summary>
internal static class Palette
{
    private const uint CharSlot = 1;
    private const float BookWeighs = 600, ClayWeighs = 900, LeafWeighs = 120, WineWeighs = 1_000, PlasterDust = 4;

    /// <summary>Dressed stones, each row half a stone along.</summary>
    private const string Ashlar = """
        ........................
        .#######################
        .#######################
        .#######################
        .#######################
        .#######################
        .#######################
        .#######################
        ........................
        ############.###########
        ############.###########
        ############.###########
        ############.###########
        ############.###########
        ############.###########
        ############.###########
        """;

    /// <summary>A board with a line just inside its edge.</summary>
    private const string Panel = """
        ############
        #..........#
        #.########.#
        #.########.#
        #.########.#
        #.########.#
        #.########.#
        #.########.#
        #.########.#
        #.########.#
        #..........#
        ############
        """;

    /// <summary>A rivet now and then on a band.</summary>
    private const string Rivets = """
        ........
        ..##....
        ..##....
        ........
        """;

    /// <summary>Boards three cubes wide.</summary>
    private const string Slats = """
        #####.
        """;

    private static readonly Cut
        Boarded = new(Boards(8, 64, 0, 36, 18, 50), 0, 0.05f), Slatted = new(Slats, 0, 0.12f), Panelled = new(Panel, 4, 0.05f), Masoned = new(Ashlar, 0, 0.12f),
        Hewn = new(Worn, 0, 0.35f), Riveted = new(Rivets, 0, 0);

    /// <summary>Nothing cut but the edges.</summary>
    private const string Worn = "#";

    private static readonly Matter
        Wood = Quick(Matters.Boards(CharSlot)), Beam = Matters.Timber(CharSlot), Fabric = Quick(Matters.Cloth) with { Knocks = new(0, 3, 40) },
        Book = Fabric with { Weighs = BookWeighs, Knocks = KnockMatters.Boards(0) },
        Leaf = Fabric with { Weighs = LeafWeighs, Knocks = new(0, 2, 5), Splinters = BlastSplinters.Timber with { Colour = new(0.05f, 0.13f, 0.03f, 1) } },
        Blue = Clay(new(0.03f, 0.08f, 0.3f, 1)), Cream = Clay(new(0.7f, 0.6f, 0.42f, 1)), Red = Clay(new(0.4f, 0.12f, 0.05f, 1)),
        Pane = Matters.Glass with { Splinters = BlastSplinters.Glass with { Colour = new(0.28f, 0.36f, 0.36f, 1), Size = 0.014f, Each = 4 } };

    /// <summary>Glazed ware. Its shards are bodies; these are the chips between them.</summary>
    private static Matter Clay(Color chips) => Matters.Pottery with { Weighs = ClayWeighs, Splinters = BlastSplinters.Masonry with { Colour = chips, Size = 0.012f, Dust = null } };

    /// <summary>Boards beside each other, so many half cubes wide and long, each with its joint at a place of its own.</summary>
    private static string Boards(int wide, int length, params int[] joints) => string.Join('\n', Enumerable.Range(0, length).Select(row =>
        string.Concat(joints.Select(joint => row == joint ? new string('.', wide) : new string('#', wide - 1) + '.'))));

    private static readonly Vector2 Along = new(1, 7);

    public static IReadOnlyList<Stuff> All { get; } =
    [
        new("char", new("bark", 0x2C2826) { Roughness = 0.95f, Tones = new(0.4f, 0.2f, 0.2f) }, Matters.Char),

        // The house, in voxels of 6.25 cm.
        new("floor", new("planks", 0xD8C4B0) { Roughness = 0.7f, Tones = new(0.08f, 0.14f, 0.2f), Patch = Along }, Wood, Boarded),
        new("boards", new("planks", 0xE8D4C0) { Roughness = 0.85f, Tones = new(0.1f, 0.14f, 0.2f), Patch = Along }, Wood, Boarded),
        new("timber", new("timber", 0xC8B4A4) { Roughness = 0.88f, Tones = new(0.14f, 0.12f, 0.18f), Patch = new(1, 5) }, Beam, Hewn),
        // The loft's, which a charge or some shots go through.
        new("post", new("timber", 0xC8B4A4) { Roughness = 0.88f, Tones = new(0.14f, 0.12f, 0.18f), Patch = new(1, 5) }, Wood, Hewn),
        new("plaster", new("plaster", 0xF4EEE4) { Roughness = 0.94f, Tones = new(0.05f, 0.07f, 0.16f), Patch = new(4, 1) }, Matters.Brick with { Breaks = BlastMatters.Brick(0) with { Dust = PlasterDust } }),
        new("stone", new("ashlar", 0xD8D0C8) { Roughness = 0.93f, Tones = new(0.12f, 0.12f, 0.2f) }, Matters.Stone, Masoned),
        new("window", new("snow", 0xA8C4C0) { Roughness = 0.08f, Alpha = 0.2f, Tones = default }, Pane),

        // The things in it, in cubes of their own.
        new("oak", new("planks", 0xFFE8C8) { Roughness = 0.6f, Patch = Along }, Wood, Slatted),
        new("oak_dark", new("timber", 0xE8C8A8) { Roughness = 0.7f, Patch = Along }, Wood, Hewn),
        new("pine", new("ochre", 0xFFE0A8) { Roughness = 0.8f, Patch = Along }, Wood, Slatted),
        new("pine_dark", new("ochre", 0xC09868) { Roughness = 0.8f, Patch = Along }, Wood, Hewn),
        new("walnut", new("timber", 0x9C705C) { Roughness = 0.45f, Patch = Along }, Wood, Panelled),
        new("walnut_dark", new("timber", 0x684C40) { Roughness = 0.5f, Patch = Along }, Wood),
        new("iron", new("dark", 0xC8C0BC) { Roughness = 0.5f, Metalness = 0.6f }, Matters.Iron, Riveted),
        new("brass", new("sand", 0xD8A860) { Roughness = 0.3f, Metalness = 0.85f, Tones = new(0.1f, 0.08f, 0.1f) }, Matters.Iron),
        new("cloth_red", new("snow", 0x9C2820) { Roughness = 0.97f, Tones = new(0.16f, 0.1f, 0.1f) }, Fabric),
        new("glaze_blue", new("snow", 0x28509C) { Roughness = 0.16f, Tones = new(0.12f, 0.08f, 0.12f) }, Blue),
        new("glaze_cream", new("snow", 0xF0E0C0) { Roughness = 0.2f, Tones = new(0.06f, 0.05f, 0.1f) }, Cream),
        new("terracotta", new("strata", 0xFFB490) { Roughness = 0.85f }, Red),
        new("apple_red", new("snow", 0xC82C1C) { Roughness = 0.35f, Tones = new(0.2f, 0.1f, 0.1f) }, Matters.Earth),
        new("apple_green", new("snow", 0x8CB030) { Roughness = 0.35f, Tones = new(0.2f, 0.1f, 0.1f) }, Matters.Earth),
        new("glass_green", new("snow", 0x2C6838) { Roughness = 0.06f, Tones = new(0.1f, 0.05f, 0.1f) }, Pane),
        new("wine", new("snow", 0x501020) { Roughness = 0.1f }, Pane with { Weighs = WineWeighs }),
        new("cork", new("sand", 0xD8B490) { Roughness = 0.95f }, Wood),
        new("paper", new("snow", 0xF0E4C8) { Roughness = 0.95f }, Fabric),
        new("shade_lit", new("snow", 0xF4DCB0) { Roughness = 0.9f, Glow = (0xFFB870, 0.9f) }, Fabric),
        new("shade_dark", new("snow", 0xB09C80) { Roughness = 0.95f }, Fabric),
        new("lamp_glass", new("snow", 0xFFE4B8) { Roughness = 0.3f, Glow = (0xFFB460, 2.2f) }, Pane),
        new("lamp_glass_dark", new("snow", 0x706A60) { Roughness = 0.15f }, Pane),
        new("book_red", new("snow", 0x8C2418) { Roughness = 0.8f }, Book),
        new("book_green", new("snow", 0x285838) { Roughness = 0.8f }, Book),
        new("book_blue", new("snow", 0x284474) { Roughness = 0.8f }, Book),
        new("book_ochre", new("snow", 0xB07C24) { Roughness = 0.8f }, Book),
        new("book_black", new("snow", 0x302A28) { Roughness = 0.7f }, Book),
        new("clock_face", new("snow", 0xF4ECD0) { Roughness = 0.4f }, Cream),
        new("canvas", new("snow", 0xD8CCB0) { Roughness = 0.9f }, Fabric),
        new("soil", new("earth", 0x8C7868) { Roughness = 1, Tones = new(0.3f, 0.2f, 0.1f) }, Matters.Earth),
        new("stem", new("leaf", 0x7C7440) { Roughness = 0.9f }, Wood),
        new("leaf", new("leaf", 0x4C8C38) { Tones = new(0.4f, 0.14f, 0.2f) }, Leaf),
        new("leaf_light", new("leaf", 0x98C04C) { Tones = new(0.4f, 0.14f, 0.2f) }, Leaf),
        new("oil", new("dark", 0x000000), Matters.Oil),
    ];

    private static readonly Dictionary<string, uint> Slots = All.Select((stuff, at) => (stuff.Name, Slot: (uint)at + 1)).ToDictionary();

    public static uint Slot(string name) => Slots[name];

    /// <summary>What it all is to the solvers.</summary>
    public static MatterTable Matter()
    {
        MatterTable table = new();
        foreach (Stuff stuff in All) table[Slot(stuff.Name)] = stuff.Matter;
        return table;
    }

    /// <summary>A room burns in a minute or two here, for whoever watches.</summary>
    private static Matter Quick(Matter matter) => matter with
    {
        Burns = matter.Burns with { Seconds = MathF.Min(matter.Burns.Seconds, 45), Grows = MathF.Min(matter.Burns.Grows, 4) },
        Breaks = matter.Breaks with { Dust = matter.Breaks.Dust * 0.2f },
    };
}

/// <summary>
/// The palette as the Engine draws it: one material a slot, for the house and for the things alike, and the pictures that some
/// of the things show.
/// </summary>
internal sealed class Paints : IDisposable
{
    private const float PictureRoughness = 0.75f;
    private static readonly Color White = new(1, 1, 1, 1);
    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Dictionary<string, RenderResource> hung = [];

    /// <param name="cuts">Whether the surfaces are cut (cube relief).</param>
    public Paints(IEngineContext engine, bool cuts = true)
    {
        this.engine = engine;
        RenderResource shader = Keep(engine.Graphics.OpenResource(new RenderResourceRequest("shaders/cubes.wgsl")).Handle);
        Dictionary<string, RenderResource> pictures = [];
        List<VoxelSceneMaterialBinding> bindings = [];
        foreach (Stuff stuff in Palette.All)
        {
            Look look = stuff.Look;
            uint slot = Palette.Slot(stuff.Name);
            if (!pictures.TryGetValue(look.Picture, out RenderResource? picture))
                pictures[look.Picture] = picture = Keep(engine.Graphics.OpenResource(new($"textures/{look.Picture}.png", TextureFilter.NearestMipmapped, TextureWrap.Repeat)).Handle);
            Vector3 tint = Linear(look.Tint);
            MaterialRequest request = look.Alpha < 1
                ? new(new(tint.X, tint.Y, tint.Z, look.Alpha), default(RenderResourceReference), look.Roughness, White, default, 0, false, MaterialAlphaMode.Blend, 0)
                : new MaterialRequest(White, picture, look.Roughness, new(tint.X, tint.Y, tint.Z, 1), Linear(look.Glow.Color), look.Glow.Intensity, false) with
                {
                    Metalness = look.Metalness,
                    TextureScale = new(1 / look.Span),
                    Shader = new MaterialShader(shader, new Vector4(look.Tones, slot * 97), new Vector4(Linear(0xE6E8F4), 0), new Vector4(Linear(0xFFF6E4), 0),
                        new Vector4(Linear(0x1C1712), look.Glow.Intensity > 0 ? 0 : 0.5f)) with
                    {
                        Parameter5 = new Vector4(look.Patch, 40, 0),
                        Parameter6 = new Vector4(-0.6f, 0, 0, 0.08f),
                    },
                };
            Material material = Keep(engine.Graphics.CreateMaterial(request));
            if (cuts && stuff.Cut is { } cut) engine.Graphics.SetCubeRelief(new(material, cut.Picture, cut.Border, cut.Wear));
            bindings.Add(new(slot, material));
        }
        Bindings = [.. bindings];
    }

    public VoxelSceneMaterialBinding[] Bindings { get; }

    /// <summary>A painting, poster, label or dial by its name, for <see cref="CubeObjects.SetPictures"/>, which lays it over its place.</summary>
    public MaterialRequest Picture(string name)
    {
        if (!hung.TryGetValue(name, out RenderResource? picture))
            hung[name] = picture = Keep(engine.Graphics.OpenResource(new($"pictures/{name}.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle);
        return new(White, picture, PictureRoughness, White, default, 0, false);
    }

    public static Vector3 Linear(uint color) => new(Decode(color >> 16), Decode(color >> 8), Decode(color));

    public void Dispose()
    {
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
    }

    private static float Decode(uint part)
    {
        float value = (part & 255) / 255f;
        return value <= 0.04045f ? value / 12.92f : MathF.Pow((value + 0.055f) / 1.055f, 2.4f);
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
