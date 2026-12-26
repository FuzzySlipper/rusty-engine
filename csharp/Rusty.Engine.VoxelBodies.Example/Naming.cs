using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>A material that is named once is that to the ear, to a shock, to the eye and on the scales.</summary>
internal static class Naming
{
    private const uint Wood = 3, Char = 4, Rail = 7, Oil = 9, Glass = 11, Crate = 100;

    public static void Run()
    {
        MatterTable matters = new() { [Rail] = Matters.Iron, [Wood] = Matters.Boards(Char), [Char] = Matters.Char, [Oil] = Matters.Oil };
        Check.That(matters.Conducting is [Rail], "a shock runs through iron only");
        Check.That(matters.Splinters(Wood) == BlastSplinters.Timber && matters.Splinters(1) == BlastSplinters.Masonry, "wood splinters, and what is not named breaks as stone");
        Check.That(matters.Weights is [{ MaterialSlot: Wood, Density: 300 }, { MaterialSlot: Char, Density: 200 }, { MaterialSlot: Rail, Density: 7_800 }], "it weighs what a blast takes it for, or what it says itself, and oil says nothing");
        ImpactSoundsRequest heard = matters.Sounds(new ImpactMaterial(Crate, ImpactSound.Wood) with { Hollow = 1 });
        Check.That(heard.Voxels.ToArray() is [{ MaterialSlot: Wood, Material: Wood }, { MaterialSlot: Char, Material: Char }, { MaterialSlot: Rail, Material: Rail }], "each slot sounds as itself, and oil does not");
        Check.That(heard.Materials.ToArray().Select(sound => (sound.Id, sound.Sound)).SequenceEqual([(Wood, ImpactSound.Wood), (Char, ImpactSound.Wood), (Rail, ImpactSound.Metal), (Crate, ImpactSound.Wood)]), "with what is no voxel beside them");

        // Two pieces of a window crack, a metre apart, and a board burns away.
        matters[Glass] = Matters.Glass;
        FireChange cracked = new() { MaterialSlot = Glass, Size = 0.125f, Event = FireEvent.Broke };
        Ears ears = new();
        matters.Crack(ears, new[]
        {
            cracked, cracked with { Position = new(0.1f, 0, 0) }, cracked with { Position = Vector3.UnitX },
            new FireChange { MaterialSlot = Wood, Event = FireEvent.Burnt },
        });
        Check.That(ears.Heard.Select(strike => (strike.At, strike.Material)).SequenceEqual([(Vector3.Zero, Glass), (Vector3.UnitX, Glass)]), "each piece of glass is heard once");

        // Water takes two voxels of the window and a door out, and something of no matter.
        ears.Heard.Clear();
        BlastBreak gone = new(BlastBreakKind.Voxel, Glass, default, 0, default, 0.125f, new(6, 0, 0));
        matters.Crack(ears, new[]
        {
            gone, gone with { Position = new(0.1f, 0, 0), Velocity = Vector3.UnitX }, gone with { MaterialSlot = 1 },
            gone with { Kind = BlastBreakKind.Solid, MaterialSlot = Wood, Position = Vector3.UnitX, Size = 0, Velocity = Vector3.UnitX },
        });
        Check.That(ears.Heard is [{ Material: Glass, Speed: 6, Size: > 0.15f and < 0.16f }, { Material: Wood, Speed: 4, Size: 0.5f }], "a blow for the panes, by their size and speed, and one for the door");
    }

    private sealed class Ears : EngineFake, IImpactsService
    {
        public List<ImpactStrike> Heard { get; } = [];

        void IImpactsService.Strike(ImpactStrikesRequest request) => Heard.AddRange(request.Strikes.Span);
    }
}
