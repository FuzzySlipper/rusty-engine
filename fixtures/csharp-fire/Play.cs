using System.Numerics;
using Rusty.Engine;

namespace CsharpFire;

/// <summary>Something that happens in a show, by its second.</summary>
internal readonly record struct Cue(double At, Action Do);

/// <summary>A place to set on fire: what of it burns, what its fire does to it, and where one looks from.</summary>
internal abstract class Play : IDisposable
{
    public const ulong Match = 2;
    protected const float TorchWatts = 25_000;

    public abstract Fire Fire { get; }
    public abstract VoxelPlace? Place { get; }
    public abstract IReadOnlyDictionary<string, (Vector3 Eye, Vector3 Target)> Views { get; }
    public abstract IReadOnlyList<Cue> Show { get; }

    /// <summary>Runs a step of game time and makes the world what the fire says it is.</summary>
    public abstract void Step(float seconds);

    /// <summary>What there is to do once an update.</summary>
    public virtual void Update() { }

    /// <summary>Adds everything that burns, and how far flames can rise there.</summary>
    public abstract void Gather(List<Burning> burning);

    /// <summary>What has burnt off since the last step.</summary>
    public virtual IEnumerable<Vector3> Smoulder() => [];

    /// <summary>Whether something is there that flames go round.</summary>
    public virtual bool Blocks(Vector3 at) => false;

    /// <summary>What is ahead, if anything is near.</summary>
    public abstract Vector3? Aim(Vector3 from, Vector3 along);

    public abstract void Splash(Vector3 at);
    public abstract void Pour(Vector3 at);
    public abstract string Inspect();
    public abstract void Dispose();
}
