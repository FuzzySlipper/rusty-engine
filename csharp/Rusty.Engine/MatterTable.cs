using System;
using System.Collections.Generic;
using System.Linq;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>
/// One material as all that acts on voxels knows it: fire, blasts, water, heat, shocks, the ear and what it weighs. <see cref="Matters"/> has some
/// to start from. The slots in its parts are filled in by the <see cref="MatterTable"/> it is put into.
/// </summary>
public sealed record Matter
{
    /// <summary>How it burns, or cracks in the heat. As it is by default, it does neither.</summary>
    public FireMatter Burns { get; init; }

    /// <summary>What pressure it stands, of a blast and of the water of a place. As it is by default, any.</summary>
    public BlastMatter Breaks { get; init; }

    /// <summary>What knocks do to it as a voxel body: its own fall, or what runs into it. As it is by default, nothing.</summary>
    public KnockMatter Knocks { get; init; }

    /// <summary>Kilograms a cubic metre of what falls of it, where that is not the density of <see cref="Breaks"/>.</summary>
    public float? Weighs { get; init; }

    /// <summary>
    /// How its voxels fly off as cubes, where an edit has <see cref="VoxelUpkeepRules.Debris"/>. As it is by default, as those
    /// of a material that nothing is said about.
    /// </summary>
    public VoxelDebrisMatter Debris { get; init; } = new(0);

    /// <summary>The bits and dust that <see cref="BlastPresentation"/> has fly of it when it breaks.</summary>
    public BlastSplinters Splinters { get; init; } = BlastSplinters.Masonry;

    /// <summary>How it takes up warmth and passes it on. As it is by default, as stone does.</summary>
    public SmokeMaterial Warms { get; init; }

    /// <summary>What it sounds like when something hits it, or nothing.</summary>
    public ImpactMaterial? Sounds { get; init; }

    /// <summary>Whether a shock runs through it.</summary>
    public bool Conducts { get; init; }
}

/// <summary>What a blow does to a material, for <see cref="VoxelUpkeepRules.Knocks"/>. <see cref="KnockMatters"/> has some to start from.</summary>
/// <param name="Stands">How fast a blow it stands, in metres per second, of the 12 that are told apart; 0 for whatever comes. What falls a metre lands at 4.4.</param>
/// <param name="Toughness">Joules that break a litre of it, or crack one if it is brittle. What is of large cells is heavier than the thing it shows, and falls harder.</param>
/// <param name="Shard">How wide its shards are, in metres, if it is brittle; 0 for what is only bitten into. A blow too weak for one shard does nothing.</param>
public readonly record struct KnockMatter(uint MaterialSlot, float Stands, float Toughness, float Shard = 0)
{
    private const float LitresInCubicMetre = 1000;

    internal bool Breaks => Stands > 0 && Toughness > 0;

    /// <summary>How far a blow of so many joules reaches into it, in metres: the ball it breaks.</summary>
    public float Reach(float energy) => MathF.Cbrt(energy / Toughness / LitresInCubicMetre * 3 / (4 * MathF.PI));
}

/// <summary>Knocks to start from, each a table of numbers to change with <c>with</c>.</summary>
public static class KnockMatters
{
    /// <summary>Panes, bottles and lamps: a fall from a table breaks them, and one on the grass does not.</summary>
    public static KnockMatter Glass(uint slot) => new(slot, 2.5f, 0.6f, 0.09f);

    /// <summary>Vases, jugs and plates.</summary>
    public static KnockMatter Pottery(uint slot) => new(slot, 3, 1, 0.12f);

    /// <summary>Planks and furniture: a fall from a roof takes a corner off.</summary>
    public static KnockMatter Boards(uint slot) => new(slot, 6, 100);

    /// <summary>Beams and posts.</summary>
    public static KnockMatter Timber(uint slot) => new(slot, 8, 250);

    public static KnockMatter Brick(uint slot) => new(slot, 6, 150);
    public static KnockMatter Stone(uint slot) => new(slot, 9, 400);
}

/// <summary>
/// Whole materials to start from. Change one with <c>with</c>: <c>oak with { Burns = oak.Burns with { Seconds = 60 } }</c>.
/// Their numbers for fire and blasts are those of <see cref="FireMatters"/> and <see cref="BlastMatters"/>.
/// </summary>
public static class Matters
{
    private static readonly SmokeMaterial Wooden = new(0, Conductivity: 0.15f, HeatCapacity: 800_000);

    // Slots are the table's to fill in. Wood is light and clatters, glass sprays in small bits that slide, stone drops and lies,
    // iron rings and rolls on, and what is soft falls where it was.
    private static readonly VoxelDebrisMatter Planks = new(0) { Bounce = 0.32f, Friction = 0.45f, Halves = 0.25f };
    private static readonly VoxelDebrisMatter Panes = new(0) { Speed = 1.3f, Bounce = 0.3f, Friction = 0.3f, Halves = 0.85f };
    private static readonly VoxelDebrisMatter Rock = new(0) { Speed = 0.85f, Bounce = 0.2f, Friction = 0.7f, Halves = 0.3f };
    private static readonly VoxelDebrisMatter Metal = new(0) { Bounce = 0.45f, Friction = 0.35f, Halves = 0.15f };
    private static readonly VoxelDebrisMatter Soil = new(0) { Speed = 0.6f, Bounce = 0.05f, Friction = 1, Halves = 0.5f };
    private static readonly VoxelDebrisMatter Fluff = new(0) { Speed = 0.5f, Seconds = 0.75f, Bounce = 0.02f, Friction = 1, Halves = 0.3f };
    private static readonly VoxelDebrisMatter Cinder = new(0) { Speed = 0.7f, Seconds = 0.75f, Bounce = 0.12f, Friction = 0.8f, Halves = 0.6f };

    /// <summary>Beams and posts, which stand what a wall of bricks does. They char to voxels of <paramref name="charSlot"/>.</summary>
    public static Matter Timber(uint charSlot) => Boards(charSlot) with { Breaks = BlastMatters.Brick(0) with { Density = 600, Dust = 2 }, Knocks = KnockMatters.Timber(0) };

    /// <summary>Floors, panels, shutters and furniture. They char to voxels of <paramref name="charSlot"/>.</summary>
    public static Matter Boards(uint charSlot) => new()
    {
        Burns = FireMatters.Timber(0, charSlot), Breaks = BlastMatters.Boards(0), Splinters = BlastSplinters.Timber, Warms = Wooden, Sounds = new(0, ImpactSound.Wood),
        Knocks = KnockMatters.Boards(0), Debris = Planks,
    };

    /// <summary>What timber and boards char to: weak, and it burns on until nothing is left.</summary>
    public static Matter Char { get; } = new()
    {
        Burns = FireMatters.Char(0), Breaks = BlastMatters.Boards(0) with { Pressure = 3_000, Density = 200 },
        Splinters = BlastSplinters.Timber with { Colour = new(0.03f, 0.027f, 0.025f, 1) }, Warms = new(0, 0.1f, 300_000), Sounds = new(0, ImpactSound.Wood),
        Knocks = KnockMatters.Boards(0) with { Stands = 3, Toughness = 30 }, Debris = Cinder,
    };

    /// <summary>Thatch, straw and hay.</summary>
    public static Matter Thatch { get; } = new()
    {
        Burns = FireMatters.Thatch(0), Breaks = new(0, 4_000, 100, 4), Splinters = BlastSplinters.Timber with { Colour = new(0.5f, 0.36f, 0.12f, 1) },
        Warms = new(0, 0.07f, 200_000), Sounds = new(0, ImpactSound.Earth), Debris = Fluff,
    };

    /// <summary>Curtains, carpets and bedding.</summary>
    public static Matter Cloth { get; } = new()
    {
        Burns = FireMatters.Cloth(0), Breaks = new(0, 4_000, 150, 1), Splinters = BlastSplinters.Timber with { Colour = new(0.4f, 0.36f, 0.3f, 1) },
        Warms = new(0, 0.06f, 300_000), Sounds = new(0, ImpactSound.Earth), Debris = Fluff,
    };

    /// <summary>Spilt oil, a cover that is no voxel.</summary>
    public static Matter Oil { get; } = new() { Burns = FireMatters.Oil(0) };

    /// <summary>Walls of loose bricks or of plaster on laths.</summary>
    public static Matter Brick { get; } = new() { Breaks = BlastMatters.Brick(0), Warms = new(0, 0.7f, 1_400_000), Sounds = new(0, ImpactSound.Brick), Knocks = KnockMatters.Brick(0), Debris = Rock };

    /// <summary>Walls of stone in mortar.</summary>
    public static Matter Stone { get; } = new()
    {
        Breaks = BlastMatters.Stone(0), Splinters = BlastSplinters.Masonry with { Colour = new(0.4f, 0.39f, 0.37f, 1) }, Sounds = new(0, ImpactSound.Stone),
        Knocks = KnockMatters.Stone(0), Debris = Rock,
    };

    /// <summary>Vases, jugs and plates, which fall to shards.</summary>
    public static Matter Pottery { get; } = new()
    {
        Breaks = new(0, 5_000, 1_900, 2), Splinters = BlastSplinters.Masonry with { Colour = new(0.5f, 0.27f, 0.16f, 1) }, Warms = new(0, 1, 1_800_000), Sounds = new(0, ImpactSound.Glass),
        Knocks = KnockMatters.Pottery(0), Debris = Panes with { Speed = 1, Halves = 0.5f },
    };

    /// <summary>Ground, which stands any blast.</summary>
    public static Matter Earth { get; } = new() { Weighs = 1_600, Splinters = BlastSplinters.Masonry with { Colour = new(0.18f, 0.12f, 0.07f, 1) }, Sounds = new(0, ImpactSound.Earth), Debris = Soil };

    public static Matter Glass { get; } = new()
    {
        Burns = FireMatters.Glass(0), Breaks = BlastMatters.Glass(0), Splinters = BlastSplinters.Glass, Warms = new(0, 1, 2_000_000), Sounds = new(0, ImpactSound.Glass),
        Knocks = KnockMatters.Glass(0), Debris = Panes,
    };

    /// <summary>Posts, girders and gratings, which stand any blast and lead heat and shocks.</summary>
    public static Matter Iron { get; } = new() { Weighs = 7_800, Warms = new(0, 45, 3_500_000), Sounds = new(0, ImpactSound.Metal), Conducts = true, Debris = Metal };
}

/// <summary>
/// A product's materials by voxel slot, told to all that acts on voxels at once, so that none is forgotten by one of them.
/// <code>
/// var matters = new MatterTable { [Wood] = Matters.Boards(Char), [Char] = Matters.Char, [Pane] = Matters.Glass };
/// matters.Tell(engine, place, fire, blast);
/// engine.Impacts.SetSounds(matters.Sounds());
/// kept.Rules = kept.Rules with { Weights = matters.Weights, Knocks = matters.Knocks, Debris = new(400), DebrisMatters = matters.Debris };
/// </code>
/// The services' own tables stay for a product that uses one of them, or wants something else of one.
/// </summary>
public sealed class MatterTable
{
    /// <summary>A piece that cracks off sounds as if it hit something at so many metres a second.</summary>
    private const float PieceMetres = 0.5f, CrackSpeed = 4;

    private readonly SortedDictionary<uint, Matter> _matters = [];

    public Matter this[uint slot]
    {
        get => _matters[slot];
        set => _matters[slot] = value;
    }

    /// <summary>The slots through which a shock runs, for <see cref="VoxelPlaceShockRequest"/>.</summary>
    public uint[] Conducting => [.. _matters.Where(matter => matter.Value.Conducts).Select(matter => matter.Key)];

    /// <summary>
    /// What voxel bodies of them weigh, for <see cref="VoxelUpkeepRules.Weights"/> and <see cref="VoxelBodyBindRequest.Weights"/>.
    /// A matter that says nothing of it is not among them and weighs what the body's properties say.
    /// </summary>
    public VoxelBodyWeight[] Weights => [.. _matters.Select(matter => new VoxelBodyWeight(matter.Key, matter.Value.Weighs ?? matter.Value.Breaks.Density)).Where(weight => weight.Density > 0)];

    /// <summary>What knocks do to voxel bodies of them, for <see cref="VoxelUpkeepRules.Knocks"/>.</summary>
    public KnockMatter[] Knocks => [.. _matters.Select(matter => matter.Value.Knocks with { MaterialSlot = matter.Key })];

    /// <summary>How their voxels fly off as cubes, for <see cref="VoxelUpkeepRules.DebrisMatters"/> and the requests of edits.</summary>
    public VoxelDebrisMatter[] Debris => [.. _matters.Select(matter => matter.Value.Debris with { MaterialSlot = matter.Key })];

    /// <summary>What flies of a slot, for <see cref="BlastLook.Splinters"/>.</summary>
    public BlastSplinters Splinters(uint slot) => _matters.TryGetValue(slot, out Matter? matter) ? matter.Splinters : BlastSplinters.Masonry;

    /// <summary>Tells each that is given what the materials are to it, in place of what it was told before.</summary>
    public void Tell(IEngineContext engine, VoxelPlace? place = null, Fire? fire = null, Blast? blast = null)
    {
        BlastMatter[] breaks = [.. _matters.Where(matter => matter.Value.Breaks != default).Select(matter => matter.Value.Breaks with { MaterialSlot = matter.Key })];
        if (place is not null)
        {
            engine.PlaceWater.SetMatters(place, breaks);
            engine.Smoke.SetMaterials(new(place, _matters.Where(matter => matter.Value.Warms != default).Select(matter => matter.Value.Warms with { MaterialSlot = matter.Key }).ToArray()));
        }
        if (fire is not null)
            engine.Fire.SetMatters(fire, [.. _matters.Where(matter => matter.Value.Burns != default).Select(matter => matter.Value.Burns with { MaterialSlot = matter.Key })]);
        if (blast is not null)
            engine.Blast.SetMatters(blast, breaks);
    }

    /// <summary>
    /// The sound of what a fire's heat cracked (<see cref="FireEvent.Broke"/>), where <see cref="Sounds"/> says what it sounds
    /// like: a blow for each half metre of it.
    /// </summary>
    public void Crack(IImpactsService impacts, ReadOnlyMemory<FireChange> changes)
    {
        Dictionary<(uint, Vector3), (float, float)>? pieces = null;
        foreach (FireChange change in changes.Span)
            if (change.Event == FireEvent.Broke) Gather(ref pieces, change.MaterialSlot, change.Position, change.Size, CrackSpeed);
        Strike(impacts, pieces);
    }

    /// <summary>
    /// The sound of what gives way without a bang to hear it by, as under water (<see cref="VoxelUpkeepResult.Pressed"/>): a
    /// blow for each half metre of it, and one for a door.
    /// </summary>
    public void Crack(IImpactsService impacts, ReadOnlyMemory<BlastBreak> breaks)
    {
        Dictionary<(uint, Vector3), (float, float)>? pieces = null;
        foreach (BlastBreak broken in breaks.Span)
            Gather(ref pieces, broken.MaterialSlot, broken.Position, broken.Kind == BlastBreakKind.Solid ? PieceMetres : broken.Size, MathF.Max(broken.Velocity.Length(), CrackSpeed));
        Strike(impacts, pieces);
    }

    /// <summary>Adds something so large to the half metre it is in, by its volume and the fastest of it.</summary>
    private void Gather(ref Dictionary<(uint, Vector3), (float Volume, float Speed)>? pieces, uint slot, Vector3 position, float size, float speed)
    {
        if (!_matters.TryGetValue(slot, out Matter? matter) || matter.Sounds is null) return;
        pieces ??= [];
        (uint, Vector3) piece = (slot, Vector3.Round(position / PieceMetres) * PieceMetres);
        (float volume, float fastest) = pieces.GetValueOrDefault(piece);
        pieces[piece] = (volume + size * size * size, MathF.Max(fastest, speed));
    }

    private static void Strike(IImpactsService impacts, Dictionary<(uint, Vector3), (float Volume, float Speed)>? pieces)
    {
        if (pieces is null) return;
        impacts.Strike(new(pieces.Select(piece =>
            new ImpactStrike(piece.Key.Item2, piece.Key.Item1, 0, 0, MathF.Cbrt(piece.Value.Volume), piece.Value.Speed)).ToArray()));
    }

    /// <summary>
    /// What voxels sound like, for <see cref="IImpactsService.SetSounds"/>, by their slots as numbers. <paramref name="others"/>
    /// are what is not made of voxels, by numbers of their own.
    /// </summary>
    public ImpactSoundsRequest Sounds(params ImpactMaterial[] others)
    {
        ImpactMaterial[] heard = [.. _matters.Where(matter => matter.Value.Sounds is not null).Select(matter => matter.Value.Sounds!.Value with { Id = matter.Key })];
        return new((ImpactMaterial[])[.. heard, .. others], heard.Select(sound => new ImpactVoxel(sound.Id, sound.Id)).ToArray());
    }
}
