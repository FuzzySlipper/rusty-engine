using System.Numerics;
using Rusty.Engine;

namespace CsharpCubeLook;

/// <summary>What a cube can be made of. The value is its material slot.</summary>
internal enum Stuff : ushort
{
    Air,
    // The foundry hall.
    Panel, PanelWorn, Olive, OliveWorn, Steel, SteelWorn, Dark, DarkWorn, Ochre, OchreWorn, Pipe, PipeWorn, Rust, Floor, FloorWorn, Tread,
    Hazard, Concrete, Black, Copper, Red, Blue, Yellow, Lamp, Screen, Slime, RedGlow, AmberGlow, GreenGlow, White,
    // The pillar cave.
    Rock, RockWorn, RockDark, RockMossy, Umber, Sand, Earth, Moss, Blade, BladeTip, Vine, VineTip, Ore, CapRed, CapStem, Coral, CoralTip,
    Snow, Ice, Strata, StrataWorn, PineLeaf, FarRock,
    // The cottage in the woods.
    Turf, TurfBlade, TurfTip, Cobble, CobbleLight, Brick, BrickWorn, Mortar, Plaster, Timber, TimberWorn, Planks, PlanksWorn, Shingle, ShingleDark, ShingleWorn,
    Bark, BarkWorn, Leaf, LeafLight, LeafDark, Bush, Glass, WindowGlow, Flower, FlowerBlue, Thatch, Pumpkin,
}

/// <summary>How a material looks, and how it breaks.</summary>
/// <param name="Picture">Its texture, by name.</param>
internal sealed record Look(string Picture)
{
    public const float Stone = 1_900;

    /// <summary>Times the picture, as a screen shows it.</summary>
    public uint Tint { get; init; } = 0xFFFFFF;
    /// <summary>The picture's size in cubes.</summary>
    public float Span { get; init; } = 128;
    public float Roughness { get; init; } = 0.85f;
    public float Metalness { get; init; }
    /// <summary>How far tone goes from cube to cube, from patch to patch, and over whole stretches.</summary>
    public (float Cube, float Patch, float Stretch) Tones { get; init; } = (0.12f, 0.10f, 0.20f);
    public Vector2 Patch { get; init; } = new(3, 1);
    public float Stretch { get; init; } = 40;
    /// <summary>What dark cubes and light cubes lean to.</summary>
    public (uint Dark, uint Light) Lean { get; init; } = (0xE6E8F4, 0xFFF6E4);
    /// <summary>What gathers in corners, and how much of it.</summary>
    public (uint Color, float Amount) Grime { get; init; } = (0x1C1712, 0.55f);
    /// <summary>Single cubes of another colour: their share, and how far they keep together.</summary>
    public (uint Color, float Share, float Clump) Odd { get; init; }
    public (uint Color, float Intensity) Glow { get; init; }
    /// <summary>The picture itself glows, in its own colours.</summary>
    public bool GlowsAsPictured { get; init; }
    /// <summary>How far a glow wavers from cube to cube, and how fast.</summary>
    public (float Share, float Rate) Flicker { get; init; }
    public float Grain { get; init; } = 0.10f;
    /// <summary>What a blast needs to break it.</summary>
    public float Strength { get; init; } = 1;
    /// <summary>Kilograms a cubic metre: stone's, if it says nothing.</summary>
    public float Density { get; init; } = Stone;
    /// <summary>One walks through it, and it holds nothing up.</summary>
    public bool Soft { get; init; }
    /// <summary>What it breaks as.</summary>
    public Matter Breaks { get; init; } = Matters.Stone;
    /// <summary>What an outer edge of it wears to.</summary>
    public Stuff Worn { get; init; }
}

/// <summary>Every material, by what it is.</summary>
internal static class Palette
{
    private const float Wood = 650, Leaves = 60, Snow = 250;

    private static readonly Look
        Panel = new("panel") { Breaks = Matters.Iron, Roughness = 0.62f, Tones = (0.09f, 0.07f, 0.22f), Worn = Stuff.PanelWorn, Strength = 2 },
        Olive = new("olive") { Breaks = Matters.Iron, Roughness = 0.66f, Tones = (0.12f, 0.10f, 0.24f), Worn = Stuff.OliveWorn, Strength = 2 },
        Steel = new("steel") { Breaks = Matters.Iron, Roughness = 0.5f, Metalness = 0.2f, Tones = (0.10f, 0.08f, 0.22f), Worn = Stuff.SteelWorn, Strength = 2.5f },
        Dark = new("dark") { Breaks = Matters.Iron, Roughness = 0.55f, Metalness = 0.15f, Tones = (0.13f, 0.10f, 0.22f), Worn = Stuff.DarkWorn, Strength = 2.5f },
        Ochre = new("ochre") { Breaks = Matters.Iron, Roughness = 0.6f, Tones = (0.11f, 0.09f, 0.24f), Worn = Stuff.OchreWorn, Strength = 2 },
        Pipe = new("pipe") { Breaks = Matters.Iron, Roughness = 0.42f, Metalness = 0.35f, Tones = (0.12f, 0.08f, 0.2f), Worn = Stuff.PipeWorn, Strength = 2 },
        Floor = new("floor") { Breaks = Matters.Iron, Roughness = 0.55f, Metalness = 0.12f, Tones = (0.13f, 0.12f, 0.26f), Worn = Stuff.FloorWorn, Strength = 4 },
        Rock = new("rock") { Roughness = 0.94f, Tones = (0.16f, 0.14f, 0.22f), Patch = new(3, 2), Lean = (0xD8DCEC, 0xFFF4E2),
            Grime = (0x2A2624, 0.6f), Odd = (0xB8862E, 0.004f, 1), Worn = Stuff.RockWorn, Strength = 2 },
        Strata = new("strata") { Roughness = 0.95f, Tones = (0.18f, 0.16f, 0.2f), Patch = new(6, 1), Worn = Stuff.StrataWorn, Strength = 2 },
        Brick = new("ashlar") { Roughness = 0.93f, Tones = (0.14f, 0.12f, 0.22f), Odd = (0x6E7A4A, 0.03f, 1), Worn = Stuff.BrickWorn, Strength = 2.5f },
        Timber = new("timber") { Breaks = Matters.Timber(0), Roughness = 0.88f, Tones = (0.14f, 0.12f, 0.18f), Patch = new(1, 5), Worn = Stuff.TimberWorn, Strength = 1.5f, Density = Wood },
        Planks = new("planks") { Breaks = Matters.Timber(0), Roughness = 0.88f, Tones = (0.12f, 0.10f, 0.2f), Patch = new(1, 6), Worn = Stuff.PlanksWorn, Strength = 1.2f, Density = Wood },
        Shingle = new("shingle") { Breaks = Matters.Timber(0), Tint = 0xD8D0CC, Roughness = 0.92f, Tones = (0.16f, 0.10f, 0.2f), Patch = new(3, 3), Odd = (0x5E6440, 0.03f, 1), Worn = Stuff.ShingleWorn, Density = Wood },
        Bark = new("bark") { Breaks = Matters.Timber(0), Roughness = 0.95f, Tones = (0.24f, 0.18f, 0.2f), Patch = new(1, 5), Odd = (0x66743A, 0.04f, 1), Worn = Stuff.BarkWorn, Density = Wood },
        Foliage = new("leaf") { Breaks = Matters.Thatch, Tint = 0x6E9A42, Roughness = 0.8f, Tones = (0.62f, 0.18f, 0.3f), Patch = new(2, 2), Stretch = 26,
            Lean = (0x98BC98, 0xFFEE8C), Grime = (0x14200C, 0.7f), Strength = 0.3f, Soft = true, Density = Leaves },
        Grass = new("turf") { Breaks = Matters.Earth, Roughness = 0.9f, Tones = (0.34f, 0.16f, 0.34f), Patch = new(2, 1), Stretch = 60,
            Lean = (0xA0C0A4, 0xFFF0A8), Grime = (0x10180A, 0.7f), Strength = 0.4f };

    public static IReadOnlyDictionary<Stuff, Look> All { get; } = new Dictionary<Stuff, Look>
    {
        [Stuff.Panel] = Panel,
        [Stuff.PanelWorn] = Panel with { Tint = 0xFFFFF0, Roughness = 0.5f, Tones = (0.26f, 0.12f, 0.1f), Lean = (0xC8A890, 0xFFFFF4), Odd = (0x7C8078, 0.4f, 0) },
        [Stuff.Olive] = Olive,
        [Stuff.OliveWorn] = Olive with { Tint = 0xFFFFF0, Tones = (0.34f, 0.12f, 0.1f), Odd = (0x5C6254, 0.4f, 0) },
        [Stuff.Steel] = Steel,
        [Stuff.SteelWorn] = Steel with { Roughness = 0.4f, Metalness = 0.35f, Tones = (0.24f, 0.1f, 0.1f), Odd = (0x7A8290, 0.5f, 0) },
        [Stuff.Dark] = Dark,
        [Stuff.DarkWorn] = Dark with { Roughness = 0.42f, Metalness = 0.3f, Tones = (0.3f, 0.1f, 0.1f), Odd = (0x50565F, 0.5f, 0) },
        [Stuff.Ochre] = Ochre,
        [Stuff.OchreWorn] = Ochre with { Tones = (0.26f, 0.1f, 0.1f), Odd = (0x7E766A, 0.4f, 0) },
        [Stuff.Pipe] = Pipe,
        [Stuff.PipeWorn] = Pipe with { Roughness = 0.34f, Tones = (0.3f, 0.1f, 0.1f), Odd = (0x9A5A2C, 0.16f, 0.8f) },
        [Stuff.Rust] = new("rust") { Breaks = Matters.Iron, Roughness = 0.9f, Tones = (0.26f, 0.14f, 0.2f), Strength = 1.5f },
        [Stuff.Floor] = Floor,
        [Stuff.FloorWorn] = Floor with { Roughness = 0.4f, Tones = (0.24f, 0.1f, 0.1f), Odd = (0x82868C, 0.35f, 0) },
        [Stuff.Tread] = new("tread") { Breaks = Matters.Iron, Span = 64, Roughness = 0.45f, Metalness = 0.3f, Tones = (0.08f, 0.06f, 0.2f), Grain = 0.05f, Strength = 4 },
        [Stuff.Hazard] = new("hazard") { Breaks = Matters.Iron, Span = 48, Roughness = 0.6f, Tones = (0.12f, 0.05f, 0.18f), Strength = 2 },
        [Stuff.Concrete] = new("rock") { Tint = 0xB4AEA6, Roughness = 0.96f, Tones = (0.2f, 0.14f, 0.18f), Patch = new(2, 2), Strength = 1.6f },
        [Stuff.Black] = new("dark") { Breaks = Matters.Iron, Tint = 0x38383C, Roughness = 0.9f, Tones = (0.2f, 0.1f, 0.1f), Strength = 1.5f },
        [Stuff.Copper] = new("pipe") { Breaks = Matters.Iron, Tint = 0xFFA468, Roughness = 0.34f, Metalness = 0.85f, Tones = (0.2f, 0.1f, 0.15f), Odd = (0x4E9A82, 0.06f, 1) },
        [Stuff.Red] = new("steel") { Breaks = Matters.Iron, Tint = 0xFF4A38, Roughness = 0.5f, Tones = (0.16f, 0.1f, 0.2f) },
        [Stuff.Blue] = new("steel") { Breaks = Matters.Iron, Tint = 0x4A92FF, Roughness = 0.5f, Tones = (0.16f, 0.1f, 0.2f) },
        [Stuff.Yellow] = new("ochre") { Breaks = Matters.Iron, Tint = 0xFFE070, Roughness = 0.5f, Tones = (0.16f, 0.1f, 0.2f) },
        [Stuff.White] = new("plaster") { Tint = 0xF6F8FF, Roughness = 0.6f, Tones = (0.08f, 0.06f, 0.1f) },
        [Stuff.Lamp] = new("lamp") { Breaks = Matters.Glass, Span = 16, Roughness = 0.4f, Tones = (0.03f, 0, 0.05f), Glow = (0xFFF0D8, 2.6f), GlowsAsPictured = true, Grime = (0, 0), Strength = 0.5f },
        [Stuff.Screen] = new("screen") { Breaks = Matters.Glass, Span = 32, Roughness = 0.25f, Tones = (0, 0, 0), Glow = (0xFFFFFF, 2.6f), GlowsAsPictured = true, Grime = (0, 0), Grain = 0, Strength = 0.5f },
        [Stuff.Slime] = new("slime") { Breaks = Matters.Earth, Span = 64, Roughness = 0.2f, Tones = (0.2f, 0.1f, 0.2f), Glow = (0xFFFFFF, 2.2f), GlowsAsPictured = true, Flicker = (0.35f, 1.3f), Grime = (0, 0) },
        [Stuff.RedGlow] = new("lamp") { Breaks = Matters.Glass, Span = 16, Tint = 0xFF3018, Glow = (0xFF2810, 6), Tones = (0.1f, 0, 0), Grime = (0, 0), Strength = 0.5f },
        [Stuff.AmberGlow] = new("lamp") { Breaks = Matters.Glass, Span = 16, Tint = 0xFFA020, Glow = (0xFF9A28, 6), Tones = (0.1f, 0, 0), Grime = (0, 0), Strength = 0.5f },
        [Stuff.GreenGlow] = new("lamp") { Breaks = Matters.Glass, Span = 16, Tint = 0x50FF40, Glow = (0x48FF38, 5), Tones = (0.1f, 0, 0), Grime = (0, 0), Strength = 0.5f },

        [Stuff.Rock] = Rock,
        [Stuff.RockWorn] = Rock with { Tint = 0xFFFAF0, Tones = (0.26f, 0.1f, 0.12f) },
        [Stuff.RockDark] = Rock with { Tint = 0x8C8890, Tones = (0.2f, 0.14f, 0.22f) },
        [Stuff.RockMossy] = Rock with { Picture = "mossy", Odd = (0x94A040, 0.16f, 1) },
        [Stuff.Umber] = new("earth") { Breaks = Matters.Earth, Tint = 0xA89488, Roughness = 0.96f, Tones = (0.24f, 0.18f, 0.24f), Patch = new(3, 3), Strength = 2 },
        [Stuff.Sand] = new("sand") { Breaks = Matters.Earth, Roughness = 0.97f, Tones = (0.16f, 0.10f, 0.22f), Patch = new(3, 1), Odd = (0xF0C880, 0.03f, 1), Strength = 1 },
        [Stuff.Earth] = new("earth") { Breaks = Matters.Earth, Roughness = 0.97f, Tones = (0.26f, 0.18f, 0.2f), Patch = new(3, 2), Strength = 1 },
        [Stuff.Moss] = Grass with { Picture = "moss", Tones = (0.28f, 0.14f, 0.3f), Lean = (0x98BCB4, 0xF0F0A8) },
        [Stuff.Blade] = Grass with { Soft = true, Picture = "moss", Tint = 0xE0ECD8, Tones = (0.4f, 0, 0.3f) },
        [Stuff.BladeTip] = Grass with { Soft = true, Picture = "turf", Tint = 0xFFFFD8, Tones = (0.45f, 0, 0.3f) },
        [Stuff.Vine] = Foliage with { Tint = 0x6C7E1E, Tones = (0.5f, 0.1f, 0.2f) },
        [Stuff.VineTip] = Foliage with { Tint = 0xA4B830, Tones = (0.4f, 0.1f, 0.2f) },
        [Stuff.Ore] = new("sand") { Breaks = Matters.Iron, Tint = 0xFFC040, Roughness = 0.35f, Metalness = 0.6f, Tones = (0.3f, 0, 0.1f), Strength = 2 },
        [Stuff.CapRed] = new("sand") { Breaks = Matters.Thatch, Soft = true, Tint = 0xF02414, Roughness = 0.5f, Tones = (0.24f, 0, 0.1f), Odd = (0xFFF0E0, 0.10f, 0), Strength = 0.3f },
        [Stuff.CapStem] = new("snow") { Breaks = Matters.Thatch, Soft = true, Tint = 0xF4E4CC, Tones = (0.12f, 0, 0.1f), Strength = 0.3f },
        [Stuff.Coral] = new("ice") { Breaks = Matters.Glass, Soft = true, Tint = 0x2C5A9C, Roughness = 0.6f, Tones = (0.5f, 0, 0.2f), Glow = (0x1040C0, 0.05f), Strength = 0.3f },
        [Stuff.CoralTip] = new("ice") { Breaks = Matters.Glass, Soft = true, Tint = 0x58A0D8, Roughness = 0.6f, Tones = (0.45f, 0, 0.2f), Glow = (0x2A86FF, 0.18f), Strength = 0.3f },
        [Stuff.Snow] = new("snow") { Breaks = Matters.Earth, Roughness = 0.8f, Tones = (0.05f, 0.04f, 0.08f), Lean = (0xC4D8FA, 0xFFFFFF), Grime = (0x7890B8, 0.4f), Strength = 0.6f, Density = Snow },
        [Stuff.Ice] = new("ice") { Breaks = Matters.Glass, Roughness = 0.12f, Tones = (0.10f, 0.10f, 0.2f), Patch = new(7, 5), Lean = (0x90C0F0, 0xFFFFFF), Grime = (0x2A5A90, 0.4f) },
        [Stuff.Strata] = Strata,
        [Stuff.StrataWorn] = Strata with { Tint = 0xFFF0DC, Tones = (0.28f, 0.1f, 0.1f) },
        [Stuff.PineLeaf] = Foliage with { Tint = 0x2E5A40, Tones = (0.5f, 0.1f, 0.2f), Odd = (0xF4F8FF, 0.2f, 1) },
        [Stuff.FarRock] = Rock with { Tint = 0x989CB0, Tones = (0.2f, 0.16f, 0.2f) },

        [Stuff.Turf] = Grass,
        [Stuff.TurfBlade] = Grass with { Soft = true, Tint = 0xC4D6A0, Tones = (0.5f, 0, 0.34f) },
        [Stuff.TurfTip] = Grass with { Soft = true, Tint = 0xFFF8A8, Tones = (0.42f, 0, 0.34f) },
        [Stuff.Cobble] = new("cobble") { Tint = 0xE0D8CC, Roughness = 0.95f, Tones = (0.5f, 0.24f, 0.24f), Patch = new(2, 2), Odd = (0x6E8040, 0.04f, 1), Strength = 2 },
        [Stuff.CobbleLight] = new("cobble") { Tint = 0xFFF6E4, Roughness = 0.95f, Tones = (0.42f, 0.2f, 0.16f), Patch = new(2, 1), Strength = 2 },
        [Stuff.Brick] = Brick,
        [Stuff.BrickWorn] = Brick with { Tint = 0xFFFAEA, Tones = (0.2f, 0.06f, 0.1f) },
        [Stuff.Mortar] = Brick with { Tint = 0xB4AC9C, Grime = (0x4A443A, 0.5f), Tones = (0.2f, 0.1f, 0.2f), Worn = Stuff.Air },
        [Stuff.Plaster] = new("plaster") { Roughness = 0.94f, Tones = (0.07f, 0.08f, 0.2f), Patch = new(4, 1), Lean = (0xE0D8D0, 0xFFF8E8), Strength = 1 },
        [Stuff.Timber] = Timber,
        [Stuff.TimberWorn] = Timber with { Tint = 0xFFF0DC, Tones = (0.28f, 0.1f, 0.1f) },
        [Stuff.Planks] = Planks,
        [Stuff.PlanksWorn] = Planks with { Tint = 0xFFF4E0, Tones = (0.24f, 0.1f, 0.1f) },
        [Stuff.Shingle] = Shingle,
        [Stuff.ShingleDark] = Shingle with { Tint = 0x9C9088 },
        [Stuff.ShingleWorn] = Shingle with { Tint = 0xFFF4EA, Tones = (0.22f, 0.1f, 0.1f) },
        [Stuff.Bark] = Bark,
        [Stuff.BarkWorn] = Bark with { Tint = 0xFFF0E0, Tones = (0.36f, 0.1f, 0.1f) },
        [Stuff.Leaf] = Foliage,
        [Stuff.LeafLight] = Foliage with { Tint = 0xA8BC50 },
        [Stuff.LeafDark] = Foliage with { Tint = 0x48703A },
        [Stuff.Bush] = Foliage with { Tint = 0x4C8A48, Tones = (0.5f, 0.2f, 0.3f) },
        [Stuff.Glass] = new("ice") { Breaks = Matters.Glass, Tint = 0x2A363C, Roughness = 0.08f, Tones = (0.1f, 0, 0.3f), Strength = 0.3f },
        [Stuff.WindowGlow] = new("lamp") { Breaks = Matters.Glass, Span = 16, Tint = 0xFFC060, Glow = (0xFFA848, 1.8f), Tones = (0.2f, 0, 0.2f), Grime = (0, 0), Strength = 0.3f },
        [Stuff.Flower] = new("sand") { Breaks = Matters.Thatch, Soft = true, Tint = 0xFFE24A, Tones = (0.3f, 0, 0), Strength = 0.2f },
        [Stuff.FlowerBlue] = new("snow") { Breaks = Matters.Thatch, Soft = true, Tint = 0x9484D8, Tones = (0.3f, 0, 0), Strength = 0.2f },
        [Stuff.Pumpkin] = new("sand") { Breaks = Matters.Thatch, Tint = 0xF08A34, Roughness = 0.6f, Tones = (0.2f, 0, 0.2f), Strength = 0.3f },
        [Stuff.Thatch] = new("turf") { Breaks = Matters.Thatch, Tint = 0xFFD8A0, Tones = (0.3f, 0.2f, 0.2f), Patch = new(1, 6), Density = Leaves },
    };

    /// <summary>What each material weighs in a loose piece.</summary>
    public static VoxelBodyWeight[] Weights { get; } = [.. All.Select(of => new VoxelBodyWeight((uint)of.Key, of.Value.Density))];

    /// <summary>How the cubes of each fly off.</summary>
    public static VoxelDebrisMatter[] Debris { get; } = [.. All.Select(of => of.Value.Breaks.Debris with { MaterialSlot = (uint)of.Key })];

    /// <summary>What each material's outer edges wear to; itself where they don't.</summary>
    public static ushort[] Wear { get; } = [.. Enum.GetValues<Stuff>().Select(stuff =>
        (ushort)(All.TryGetValue(stuff, out Look? look) && look.Worn != Stuff.Air ? look.Worn : stuff))];
}

/// <summary>How far a tree leans in the wind, a metre of its height; how far its leaves flutter; and below what height it stays stiff.</summary>
internal readonly record struct Sway(float Bend, float Flutter, float Bow);

/// <summary>The palette as the Engine draws it: one material a slot, for chunks and loose pieces alike.</summary>
internal sealed class Paints : IDisposable
{
    private static readonly Color White = new(1, 1, 1, 1);

    private readonly List<IDisposable> owned = [];
    private readonly Dictionary<Stuff, MaterialRequest> requests = [];
    private readonly IEngineContext engine;

    public Paints(IEngineContext engine)
    {
        this.engine = engine;
        RenderResource shader = Keep(engine.Graphics.OpenResource(new RenderResourceRequest("shaders/cubes.wgsl")).Handle);
        Dictionary<string, RenderResource> pictures = [];
        List<VoxelSceneMaterialBinding> bindings = [];
        foreach ((Stuff stuff, Look look) in Palette.All)
        {
            if (!pictures.TryGetValue(look.Picture, out RenderResource? picture))
                pictures[look.Picture] = picture = Keep(engine.Graphics.OpenResource(
                    new($"textures/{look.Picture}.png", TextureFilter.NearestMipmapped, TextureWrap.Repeat)).Handle);
            Vector3 glow = Linear(look.Glow.Color);
            MaterialRequest request = new MaterialRequest(White, picture, look.Roughness, Opaque(look.Tint), glow, look.Glow.Intensity, false) with
            {
                Metalness = look.Metalness,
                TextureScale = new(1 / look.Span),
                Shader = new MaterialShader(shader,
                    new Vector4(look.Tones.Cube, look.Tones.Patch, look.Tones.Stretch, (float)stuff * 97),
                    new Vector4(Linear(look.Lean.Dark), 0),
                    new Vector4(Linear(look.Lean.Light), 0),
                    new Vector4(Linear(look.Grime.Color), look.Grime.Amount)) with
                {
                    Parameter4 = new Vector4(Linear(look.Odd.Color), look.Odd.Share),
                    Parameter5 = new Vector4(look.Patch, look.Stretch, look.Odd.Clump),
                    Parameter6 = new Vector4(-0.6f, look.Flicker.Share, look.Flicker.Rate, look.Grain),
                },
            };
            if (look.GlowsAsPictured) request = request with { EmissionMap = picture };
            requests[stuff] = request;
            Material material = Keep(engine.Graphics.CreateMaterial(request));
            if (Cuts.All.TryGetValue(stuff, out Cut? cut)) engine.Graphics.SetCubeRelief(new(material, cut.Picture, cut.Border, cut.Wear));
            bindings.Add(new((uint)stuff, material));
        }
        Bindings = [.. bindings];
    }

    public VoxelSceneMaterialBinding[] Bindings { get; }

    /// <summary>
    /// What a tree of cubes is painted with. Bark and leaves lean alike, or the crown would part from its trunk.
    /// </summary>
    public VoxelSceneMaterialBinding[] Swaying(Sway sway, List<IDisposable> keeper)
    {
        List<VoxelSceneMaterialBinding> bindings = [];
        foreach (Stuff stuff in (Stuff[])[Stuff.Bark, Stuff.Leaf, Stuff.LeafLight, Stuff.LeafDark])
        {
            Material material = engine.Graphics.CreateMaterial(requests[stuff] with { WindBend = sway.Bend, WindFlutter = sway.Flutter, WindBow = sway.Bow });
            keeper.Add(material);
            bindings.Add(new((uint)stuff, material));
        }
        return [.. bindings];
    }

    public static Vector3 Linear(uint color) => new(Decode(color >> 16), Decode(color >> 8), Decode(color));

    public static Color Opaque(uint color) => new(Decode(color >> 16), Decode(color >> 8), Decode(color), 1);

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
