namespace Rusty.Engine;

public static class OceanShowConvenience
{
    /// <summary>
    /// Draws the ocean in the scene, in place of any other shown before, as clear temperate water.
    /// </summary>
    public static void Show(this IOceanService oceans, Ocean ocean) =>
        oceans.Show(ocean, oceans.PresetLook(OceanWater.Temperate));

    /// <summary>Draws the ocean in the scene with <paramref name="look"/>, or changes the look it has.</summary>
    public static void Show(this IOceanService oceans, Ocean ocean, OceanLook look) =>
        oceans.Show(new OceanShowRequest(ocean, look));
}
