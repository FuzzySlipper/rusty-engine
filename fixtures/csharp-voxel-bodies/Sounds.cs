using Rusty.Engine;

namespace CsharpVoxelBodies;

/// <summary>What the hall sounds like as it breaks and falls, and how that flies: its cells say what they are, and so do the pieces of it.</summary>
internal static class Sounds
{
    private const uint Concrete = 1, Steel = 2, Panel = 3, Glass = 4;
    private const float SteelMetalness = 0.5f;

    public static void Set(IImpactsService impacts, SceneFile scene) => impacts.SetSounds(new ImpactSoundsRequest(
        new ImpactMaterial[]
        {
            new(Concrete, ImpactSound.Stone),
            // Plate and bar in concrete, which lets neither ring.
            new ImpactMaterial(Steel, ImpactSound.Metal) with { Ring = 0.5f },
            new(Panel, ImpactSound.Wood),
            new(Glass, ImpactSound.Glass),
        },
        scene.Materials.Select(material => new ImpactVoxel(material.Slot, Of(material))).ToArray()));

    /// <summary>Hears a hall, without the walker, whose capsule has no sound, and the drone, which flies.</summary>
    public static void Listen(IImpactsService impacts, DynamicsWorld world, DynamicsBodyReference walker, DynamicsBodyReference drone)
    {
        impacts.Listen(world, bodies: Panel);
        impacts.Silence(walker);
        impacts.Silence(drone);
    }

    /// <summary>What a material breaks as.</summary>
    public static Matter Matter(MaterialFile material) => Of(material) switch
    {
        Steel => Matters.Iron,
        Panel => Matters.Boards(material.Slot),
        Glass => Matters.Glass,
        _ => Matters.Stone,
    };

    private static uint Of(MaterialFile material) => material switch
    {
        { EmissionIntensity: > 1 } => Glass,
        { Metalness: > SteelMetalness } => Steel,
        { Name: "olive panel" or "service panel" or "hazard border" or "striped cover" or "ceiling" or "insulation" } => Panel,
        _ => Concrete,
    };
}
