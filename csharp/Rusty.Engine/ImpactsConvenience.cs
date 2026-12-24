using System;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct ImpactMaterial
{
    /// <summary>
    /// A material that sounds as <paramref name="Sound"/> does. <c>with</c> makes it higher or lower, longer or
    /// duller, or hollow; what is not set is as the sound has it.
    /// </summary>
    public ImpactMaterial(uint Id, ImpactSound Sound)
        : this(Id, Sound, 0, 0, 0, 0, 0, 0, 0, false, 0)
    {
    }
}

public readonly partial record struct ImpactSoundsRequest
{
    /// <summary>Materials on the effects bus, with the Engine's own loudness, reach and limits.</summary>
    /// <param name="Materials">What there is to sound.</param>
    /// <param name="Voxels">Which voxel material slots sound as which of them.</param>
    /// <param name="Hits">Hits the product recorded, beside the Engine's own.</param>
    public ImpactSoundsRequest(
        ReadOnlyMemory<ImpactMaterial> Materials, ReadOnlyMemory<ImpactVoxel> Voxels = default, ReadOnlyMemory<ImpactHit> Hits = default)
        : this(Materials, Voxels, Hits, AudioBus.Sfx, 0, 0, 0, 0)
    {
    }
}

public static class ImpactsConvenience
{
    /// <summary>Hears a world's contacts from its next step on.</summary>
    /// <param name="environment">What its terrain and meshes sound as where no voxel says (0: silent).</param>
    /// <param name="bodies">What its bodies sound as where neither <c>SetBody</c> nor their voxels say (0: silent).</param>
    public static void Listen(this IImpactsService service, DynamicsWorld world, uint environment = 0, uint bodies = 0) =>
        service.SetWorld(new ImpactWorldRequest(world, true, environment, bodies));

    /// <summary>Hears nothing more of a world.</summary>
    public static void Ignore(this IImpactsService service, DynamicsWorld world) =>
        service.SetWorld(new ImpactWorldRequest(world, false, 0, 0));

    /// <summary>Says what one body sounds as.</summary>
    public static void SetBody(this IImpactsService service, DynamicsBodyReference body, uint material) =>
        service.SetBody(new ImpactBodyRequest(body, material));

    /// <summary>Makes no sound of what a body touches: the product plays its own. <c>Read</c> still says what it touches.</summary>
    public static void Silence(this IImpactsService service, DynamicsBodyReference body) =>
        service.SetBody(new ImpactBodyRequest(body, 0));

    /// <summary>
    /// Makes no sound of what <c>Read</c> gave of two bodies in this call: the product plays its own. Other contacts of
    /// the two sound as ever.
    /// </summary>
    public static void LeaveOut(this IImpactsService service, DynamicsWorld world, Impact impact) =>
        service.LeaveOut(new ImpactLeaveOutRequest(world, impact.Kind, impact.First, impact.Second));

    /// <summary>
    /// One blow no solver sees, of a thing of <paramref name="mass"/> kilograms at <paramref name="speed"/> metres a
    /// second, against another material or nothing.
    /// </summary>
    public static void Strike(
        this IImpactsService service, Vector3 at, uint material, float mass, float speed, uint against = 0) =>
        service.Strike(new ImpactStrikesRequest(new[] { new ImpactStrike(at, material, against, mass, 0, speed) }));
}
