using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Debugging;
namespace CsharpVideoPlayback;
public sealed class Product(ProductCreateContext context) : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private VideoPlaybackHandle active;
    [DebugCommand("video.proof.play")]
    public string Play()
    {
        active = PlayFile("proof.webm");
        return $"playback={active.Value}";
    }
    [DebugCommand("video.proof.fail")]
    public string Fail()
    {
        active = PlayFile("invalid.webm");
        return $"playback={active.Value}";
    }
    private VideoPlaybackHandle PlayFile(string path)
    {
        using ContentReference clip = context.Engine.Content.OpenReference(new(path));
        return context.Engine.Video.PlayFromContent(new(clip));
    }
    [DebugCommand("video.proof.skip")]
    public void Skip() => context.Engine.Video.Skip(active);
    [DebugCommand("diagnostics.proof")]
    public string Diagnostics()
    {
        using AudioClip unknownClip = new(new(ulong.MaxValue), static () => { });
        AudioSourceDescriptor source = new(unknownClip, AudioBus.Ambient, 1, 1, false,
            0, 1, AudioRolloff.Linear, 0, AudioEmitterKind.Global2d, Vector3.Zero, 0, Vector3.Zero);
        Check(() => context.Engine.Audio.CreateVoice(source), "Audio", "CSHARP_AUDIO_CLIP_HANDLE");
        Check(() => context.Engine.Graphics.OpenResource(new("missing.png", TextureFilter.Nearest, TextureWrap.Clamp)), "Graphics", "CSHARP_RENDER_RESOURCE_UNKNOWN");
        return "diagnostics validated";
    }
    private void Check(Action action, string service, string expectedCode)
    {
        try { action(); }
        catch (EngineCallException error)
        {
            if (error.Service != service || error.Diagnostics.IsEmpty)
                throw new InvalidOperationException("Engine reason was lost", error);
            EngineDiagnostic diagnostic = error.Diagnostics.Span[0];
            if (diagnostic.Code != expectedCode || string.IsNullOrWhiteSpace(diagnostic.Message)
                || !error.Message.Contains(diagnostic.Code, StringComparison.Ordinal))
                throw new InvalidOperationException("Engine reason was not copied", error);
            Console.WriteLine($"FIXTURE_NATIVE_REASON {service}: {error.Message}");
            context.Engine.Diagnostics.Publish(new(DiagnosticsSeverity.Info, DiagnosticsDisposition.Accepted,
                "diagnostics-fixture", "FIXTURE_NATIVE_REASON", error.Message, service));
            return;
        }
        throw new InvalidOperationException("Deliberately missing resource was accepted");
    }
    [DebugCommand("video.proof.inspect")]
    public string Inspect()
    {
        VideoRealizationResult readout = context.Engine.Video.ReadRealization();
        List<string> facts = [];
        foreach (VideoRealizationFact fact in readout.Facts.Span) facts.Add(fact.ToString());
        return $"active={active.Value};evicted={readout.EvictedFactCount};facts={string.Join(";", facts)}";
    }
    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);
    public void Start() { }
    public ProductUpdateResult Update(ProductUpdate update) => ProductUpdateResult.None;
    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }
    public void Dispose() { }
}
