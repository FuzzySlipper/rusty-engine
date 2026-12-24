using System.Numerics;
using Rusty.Engine;

namespace CsharpGarments;

/// <summary>Someone in the skirt and the cloak, drawn from <c>wearer.glb</c> and posed by its clips.</summary>
internal sealed class Wearer : IDisposable
{
    private readonly IEngineContext engine;
    private readonly Dictionary<string, (uint Index, float Duration)> clips = [];
    private readonly AnimationInstance instance;
    private readonly Appearance look;
    private readonly ulong id;

    public Wearer(IEngineContext engine, RenderResource mesh, ulong id)
    {
        this.engine = engine;
        this.id = id;
        look = engine.Animation.CreateAnimatedMeshAppearance(new(mesh));
        instance = engine.Animation.CreateInstance(new(look, id));
        ReadOnlySpan<AnimationClipInfo> listed = engine.Animation.ReadClips(mesh).Span;
        for (int index = 0; index < listed.Length; index++) clips[listed[index].Id] = ((uint)index, listed[index].DurationSeconds);
    }

    /// <summary>The pose of <paramref name="now"/>, with what is left of the clip before it laid over.</summary>
    public void Pose((string Clip, float Time) now, (string Clip, float Time) before, float beforeWeight)
    {
        engine.Animation.SetPlayback(new(instance, AnimationPlaybackKind.Sample, now.Clip, AnimationLoopMode.Repeat, 1, 1, false, 0, false, Along(now)));
        AnimationClipLayer[] layers = beforeWeight <= 0 ? [] : [new(clips[before.Clip].Index, Along(before), true, beforeWeight, false, 0, 0, 0)];
        engine.Animation.SetLayers(new(instance, layers, ReadOnlyMemory<AnimationJointWeight>.Empty));
    }

    public AppearanceFact At(Vector3 place, Quaternion facing) =>
        new(id, false, 0, new Transform(place, facing, Vector3.One), look, true, RenderLayer.Scene);

    private float Along((string Clip, float Time) at)
    {
        float along = at.Time / clips[at.Clip].Duration;
        return Route.Loops(at.Clip) ? along % 1 : MathF.Min(along, 1);
    }

    public void Dispose()
    {
        instance.Dispose();
        look.Dispose();
    }
}
