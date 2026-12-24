using Rusty.Engine;

/// <summary>A material that is named once is that to the ear, to a shock, to the eye and on the scales.</summary>
internal static class Naming
{
    private const uint Wood = 3, Char = 4, Rail = 7, Oil = 9, Crate = 100;

    public static void Run()
    {
        MatterTable matters = new() { [Rail] = Matters.Iron, [Wood] = Matters.Boards(Char), [Char] = Matters.Char, [Oil] = Matters.Oil };
        Check.That(matters.Conducting is [Rail], "a shock runs through iron only");
        Check.That(matters.Splinters(Wood) == BlastSplinters.Timber && matters.Splinters(1) == BlastSplinters.Masonry, "wood splinters, and what is not named breaks as stone");
        Check.That(matters.Weights is [{ MaterialSlot: Wood, Density: 300 }, { MaterialSlot: Char, Density: 200 }, { MaterialSlot: Rail, Density: 7_800 }], "it weighs what a blast takes it for, or what it says itself, and oil says nothing");
        ImpactSoundsRequest heard = matters.Sounds(new ImpactMaterial(Crate, ImpactSound.Wood) with { Hollow = 1 });
        Check.That(heard.Voxels.ToArray() is [{ MaterialSlot: Wood, Material: Wood }, { MaterialSlot: Char, Material: Char }, { MaterialSlot: Rail, Material: Rail }], "each slot sounds as itself, and oil does not");
        Check.That(heard.Materials.ToArray().Select(sound => (sound.Id, sound.Sound)).SequenceEqual([(Wood, ImpactSound.Wood), (Char, ImpactSound.Wood), (Rail, ImpactSound.Metal), (Crate, ImpactSound.Wood)]), "with what is no voxel beside them");
    }
}
