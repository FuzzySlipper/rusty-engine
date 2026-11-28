using System.Numerics;
using System.Text.Json;
using System.Text.Json.Serialization;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpPuppets;

/// <summary>
/// Catchlight `.clm` puppets, a trial feature: puppet-studio's poselock-trio hero read from bundle
/// bytes and drawn by the Engine into a texture per appearance, shown through the sprite path. Two
/// hero billboards stand in the scene, one facing and one mirrored by a negative x scale, and a
/// third is a portrait on the Ui layer placed in the lower left of the viewport. Each loops `idle`;
/// `puppets.attack` plays `attack` once on one and returns it to `idle` when it completes, and
/// `puppets.param` sets a named param over the clip.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const ulong FloorId = 1, FacingId = 2, MirroredId = 3, PortraitId = 4;
    private const string HeroPath = "puppets/hero_sword.clm";
    private const string IdleClip = "idle", AttackClip = "attack";
    // The hero's bounds are about 930 units tall; a figure about 1.8 m.
    private const float MetresPerUnit = 1.8f / 930;
    private const uint TextureWidth = 832, TextureHeight = 1024;
    private const float HeroSpacing = 1.1f;
    private const float FloorHalfSize = 4, FloorThickness = .1f;
    private static readonly Color White = new(1, 1, 1, 1);
    private static readonly Color FloorColor = new(.28f, .3f, .27f, 1);
    private static readonly Color Background = new(.42f, .5f, .62f, 1);
    private static readonly Vector3 Eye = new(0, 1.25f, 4.6f), Target = new(0, .95f, 0);
    // The portrait's lower-left rectangle, in shares of the viewport.
    private static readonly Vector2 PortraitMinimum = new(.02f, .03f), PortraitSize = new(.24f, .42f);
    private const int CreateDisposeRounds = 50;

    private readonly IEngineContext engine;
    private readonly PuppetResource hero;
    private readonly PuppetResourceInfo info;
    private readonly string[] clips, parameters;
    private readonly Appearance floor;
    private readonly Dictionary<string, Shown> shown = [];
    private readonly Camera camera;

    private sealed record Shown(ulong Id, Appearance Appearance, PuppetPlayback Playback, RenderLayer Layer, Vector3 Position)
    {
        public bool Attacking { get; set; }
    }

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        info = engine.Puppets.CreatePuppetResource(new PuppetResourceCreateRequest(ReadContent(HeroPath)));
        hero = info.Resource;
        clips = [.. engine.Puppets.ReadPuppetClips(hero).ToArray().Select(name => name.Name)];
        parameters = [.. engine.Puppets.ReadPuppetParameters(hero).ToArray().Select(name => name.Name)];
        engine.CameraView.SetBackgroundColor(new SetBackgroundColorRequest(Background));
        floor = engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, FloorColor));
        Show("facing", FacingId, 1, RenderLayer.Scene, new Vector3(-HeroSpacing, 0, 0));
        Show("mirrored", MirroredId, -1, RenderLayer.Scene, new Vector3(HeroSpacing, 0, 0));
        Shown portrait = Show("portrait", PortraitId, 1, RenderLayer.Ui, Vector3.Zero);
        engine.Graphics.SetSpriteViewport(new SpriteViewportUpdateRequest(
            portrait.Appearance, true, PortraitMinimum, PortraitSize, new Vector2(0, 0), SpriteViewportFit.Contain));
        Publish();
        camera = engine.CameraView.CreateCamera(CameraDescriptor());
        engine.CameraView.SetActiveCamera(camera);
    }

    /// <summary>The bytes of a content file, as a product reads a bundle entry.</summary>
    private byte[] ReadContent(string path)
    {
        using ContentReference reference = engine.Content.OpenReference(new ContentOpenRequest(path));
        ulong length = engine.Content.ReadReferenceInfo(reference).Span[0].ByteLength;
        return engine.Content.ReadBytes(new ContentReadBytesRequest(reference, 0, checked((uint)length))).ToArray();
    }

    private Shown Show(string name, ulong id, float facing, RenderLayer layer, Vector3 position)
    {
        // Standing on the lowest point any clip draws, below the puppet's origin.
        Vector2 feet = new(0, info.Bounds.Y);
        Appearance appearance = engine.Puppets.CreatePuppetAppearance(new PuppetAppearanceRequest(
            hero, feet, new Vector2(facing * MetresPerUnit, MetresPerUnit),
            layer == RenderLayer.Ui ? BillboardMode.None : BillboardMode.Cylindrical,
            SpriteSizeMode.World,
            layer == RenderLayer.Ui ? SpriteDepthPolicy.DepthTestOff : SpriteDepthPolicy.Default,
            White, TextureWidth, TextureHeight));
        PuppetPlayback playback = engine.Puppets.CreatePuppetPlayback(
            new PuppetPlaybackCreateRequest(appearance, IdleClip, PuppetPlaybackLoopMode.Loop, 1));
        Shown entry = new(id, appearance, playback, layer, position);
        shown[name] = entry;
        return entry;
    }

    private void Publish()
    {
        List<AppearanceFact> facts =
        [
            new(FloorId, false, 0, new Transform(new Vector3(0, -FloorThickness / 2, 0), Quaternion.Identity,
                new Vector3(FloorHalfSize * 2, FloorThickness, FloorHalfSize * 2)), floor, true, RenderLayer.Scene),
        ];
        foreach (Shown entry in shown.Values)
        {
            facts.Add(new(entry.Id, false, 0, new Transform(entry.Position, Quaternion.Identity, Vector3.One),
                entry.Appearance, true, entry.Layer));
        }
        engine.Graphics.PublishSnapshot(facts.ToArray());
    }

    public void Start() { }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        foreach (Shown entry in shown.Values)
        {
            PuppetPlaybackReadout readout = engine.Puppets.AdvancePuppetPlayback(new PuppetPlaybackAdvanceRequest(entry.Playback));
            // A finished attack goes back to idle.
            if (!entry.Attacking || readout.State != PuppetPlaybackState.Completed) continue;
            entry.Attacking = false;
            Play(entry, IdleClip, PuppetPlaybackLoopMode.Loop);
        }
        return ProductUpdateResult.None;
    }

    private void Play(Shown entry, string clip, PuppetPlaybackLoopMode mode) =>
        engine.Puppets.ControlPuppetPlayback(new PuppetPlaybackControlRequest(entry.Playback, PuppetPlaybackControl.Play, clip, mode, 1));

    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        foreach (Shown entry in shown.Values)
        {
            entry.Playback.Dispose();
            entry.Appearance.Dispose();
        }
        floor.Dispose();
        hero.Dispose();
    }

    private static CameraDescriptor CameraDescriptor()
    {
        CameraQueries.TryLookAtPose(Eye, Target, 0, out CameraPose pose);
        return new CameraDescriptor(pose, CameraBasisMode.Derived, default,
            new CameraProjection(CameraProjectionKind.Perspective, 45, 0, .05, 100), CameraViewports.Full, 0);
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    [DebugCommand("puppets.observe", Description = "Read-only: the hero's bounds, clips and params, and each puppet's playback (state, clip time, attacking).")]
    public string Observe() => JsonSerializer.Serialize(new PuppetFacts(
        [info.Bounds.X, info.Bounds.Y, info.Bounds.Z, info.Bounds.W], clips, parameters,
        shown.ToDictionary(pair => pair.Key, pair =>
        {
            PuppetPlaybackReadout readout = engine.Puppets.ReadPuppetPlayback(pair.Value.Playback);
            return new PlaybackFacts(readout.State.ToString(), readout.Time, pair.Value.Attacking);
        })), PuppetJsonContext.Default.PuppetFacts);

    [DebugCommand("puppets.attack", Description = "Play attack once on a puppet (facing, mirrored or portrait) at a speed (1 as authored); it returns to idle when the clip completes.")]
    public string Attack(string puppet, float speed)
    {
        Shown entry = Find(puppet);
        engine.Puppets.ControlPuppetPlayback(new PuppetPlaybackControlRequest(entry.Playback, PuppetPlaybackControl.Play, AttackClip, PuppetPlaybackLoopMode.Once, speed));
        entry.Attacking = true;
        return Observe();
    }

    [DebugCommand("puppets.param", Description = "Set a puppet's (facing, mirrored or portrait) named param to a value; a clip that keys it plays over it.")]
    public string Param(string puppet, string name, float value)
    {
        engine.Puppets.SetPuppetParameter(new PuppetParameterRequest(Find(puppet).Appearance, name, value));
        return Observe();
    }

    [DebugCommand("puppets.pause", Description = "Pause (true) or resume (false) a puppet's playback: facing, mirrored or portrait.")]
    public string PausePuppet(string puppet, bool paused)
    {
        Shown entry = Find(puppet);
        engine.Puppets.ControlPuppetPlayback(new PuppetPlaybackControlRequest(entry.Playback,
            paused ? PuppetPlaybackControl.Pause : PuppetPlaybackControl.Resume, "", PuppetPlaybackLoopMode.Loop, 1));
        return Observe();
    }

    [DebugCommand("puppets.cycle", Description = "Create and dispose a puppet resource, an appearance of it and its playback 50 times in this call, publishing nothing; the renderer's puppet textures (gpu.puppets) should not grow.")]
    public string Cycle()
    {
        for (int round = 0; round < CreateDisposeRounds; round++)
        {
            PuppetResourceInfo created = engine.Puppets.CreatePuppetResource(new PuppetResourceCreateRequest(ReadContent(HeroPath)));
            Appearance appearance = engine.Puppets.CreatePuppetAppearance(new PuppetAppearanceRequest(
                created.Resource, Vector2.Zero, new Vector2(MetresPerUnit, MetresPerUnit), BillboardMode.Cylindrical,
                SpriteSizeMode.World, SpriteDepthPolicy.Default, White, TextureWidth, TextureHeight));
            PuppetPlayback playback = engine.Puppets.CreatePuppetPlayback(
                new PuppetPlaybackCreateRequest(appearance, AttackClip, PuppetPlaybackLoopMode.Once, 1));
            playback.Dispose();
            appearance.Dispose();
            created.Resource.Dispose();
        }
        return $"{CreateDisposeRounds} rounds";
    }

    private Shown Find(string puppet) => shown.TryGetValue(puppet, out Shown? entry)
        ? entry
        : throw new ArgumentException($"no puppet `{puppet}`: facing, mirrored or portrait");
}

internal sealed record PlaybackFacts(string State, double Time, bool Attacking);

internal sealed record PuppetFacts(float[] Bounds, string[] Clips, string[] Parameters, Dictionary<string, PlaybackFacts> Puppets);

[JsonSerializable(typeof(PuppetFacts))]
internal sealed partial class PuppetJsonContext : JsonSerializerContext;
