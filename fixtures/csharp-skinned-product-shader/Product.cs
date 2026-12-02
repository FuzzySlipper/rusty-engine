using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpSkinnedProductShader;

/// <summary>
/// Two skinned chains (32 joints, swaying) share one product-shader material
/// (content/chain.wgsl) that reads <c>material.parameters[4..7]</c> and its
/// second texture. Each chain's band of light moves at its own pace through
/// its instance's own value, set every update. The material asks for its
/// skinned variants (<c>MaterialShader.Skinned</c>), so once its preparation
/// batch is done the chains draw in the very frame they are shown.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private static readonly ulong[] ChainIds = [11_329_001, 11_329_002];
    private static readonly Vector3[] ChainPlaces = [new(-0.6f, 0, 0), new(0.6f, 0, 0)];
    /// <summary>Seconds each chain's band takes from root to tip.</summary>
    private static readonly float[] BandSeconds = [1.5f, 2.6f];
    private const string Clip = "sway";
    private static readonly Vector4 RootColour = new(0.1f, 0.25f, 0.6f, 0);
    private static readonly Vector4 TipColour = new(0.55f, 0.15f, 0.45f, 0);
    /// <summary>x: stripes along the chain.</summary>
    private static readonly Vector4 Stripes = new(8, 0, 0, 0);
    /// <summary>The band's colour, and w its half-width along the chain.</summary>
    private static readonly Vector4 Band = new(1.6f, 1.3f, 0.4f, 0.08f);
    private const float BandBrightness = 1;

    private readonly IEngineContext engine;
    private readonly RenderResource stripes;
    private readonly RenderResource chainResource;
    private readonly Appearance chain;
    private RenderResource shader;
    private Material material;
    /// <summary>The batch the material's variants are made in.</summary>
    private ulong batch;
    /// <summary>How many times <c>chain.rebuild</c> made the shader anew, each under its own keyword.</summary>
    private int rebuilds;
    private AnimationInstance[] instances = [];
    private bool wanted = true;
    private ulong shownStep;

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        CameraQueries.TryLookAtPose(new(0, 1.0f, 3.6f), new(0, 0.95f, 0), 0, out CameraPose pose);
        Camera camera = engine.CameraView.CreateCamera(new(pose, CameraBasisMode.Derived, default,
            new(CameraProjectionKind.Perspective, 50, 0, .05f, 100), CameraViewports.Full));
        engine.CameraView.SetActiveCamera(camera);
        stripes = engine.Graphics.OpenResource(new RenderResourceRequest("stripes.png", TextureFilter.Nearest, TextureWrap.Repeat)).Handle;
        (shader, material, batch) = CreateMaterial("", skinned: true);
        using var source = engine.Content.OpenReference(new("chain.glb"));
        chainResource = engine.Animation.OpenAnimatedMeshFromContent(new(source));
        chain = engine.Animation.CreateAnimatedMeshAppearance(new(chainResource));
        engine.Animation.UpdateAnimatedMeshMaterials(new(chain, new MeshMaterialBinding[] { new(0, material) }));
    }

    public ProductUpdateResult Update(ProductUpdate update)
    {
        ulong step = update.Facts.SimulationStep;
        bool prepared = engine.Graphics.ReadResourcePreparation().CompletedBatch >= batch;
        if (wanted && instances.Length == 0 && prepared)
        {
            Show(step);
        }
        double seconds = step * update.Facts.FixedDeltaSeconds;
        for (int index = 0; index < instances.Length; index++)
        {
            float along = (float)(seconds / BandSeconds[index] % 1.0);
            engine.Animation.SetInstanceParameter(new(instances[index], new Vector4(along, BandBrightness, 0, 0)));
        }
        return ProductUpdateResult.None;
    }

    /// <summary>
    /// The chains' material over the shader opened with <paramref name="keyword"/> (none: the
    /// shader as written), and the preparation batch its variants are made in.
    /// </summary>
    private (RenderResource Shader, Material Material, ulong Batch) CreateMaterial(string keyword, bool skinned)
    {
        RenderResource opened = engine.Graphics.OpenResource(new RenderResourceRequest("chain.wgsl") { ShaderKeywords = keyword }).Handle;
        Material created = engine.Graphics.CreateMaterial(new MaterialRequest(new Color(1, 1, 1, 1), default(RenderResourceReference), 1, new Color(1, 1, 1, 1), Vector3.Zero, 0, true)
            with
            {
                Unlit = true,
                Shader = new MaterialShader(opened, default, default, default, default, default, stripes)
                    with
                    {
                        Parameter4 = RootColour,
                        Parameter5 = TipColour,
                        Parameter6 = Stripes,
                        Parameter7 = Band,
                        Skinned = skinned,
                    },
            });
        return (opened, created, engine.Graphics.ReadResourcePreparation().LastBatch);
    }

    private void Show(ulong step)
    {
        engine.Graphics.PublishSnapshot([.. ChainIds.Select((id, index) =>
            new AppearanceFact(id, false, 0, new(ChainPlaces[index], Quaternion.Identity, Vector3.One), chain, true, RenderLayer.Scene))]);
        instances = [.. ChainIds.Select(id => engine.Animation.CreateInstance(new(chain, id)))];
        foreach (AnimationInstance instance in instances)
        {
            engine.Animation.SetPlayback(new(instance, AnimationPlaybackKind.Play, Clip, AnimationLoopMode.Repeat, 1, 1, true, 0, false, 0));
        }
        shownStep = step;
    }

    private void Hide()
    {
        foreach (AnimationInstance instance in instances)
        {
            instance.Dispose();
        }
        instances = [];
        engine.Graphics.PublishSnapshot([]);
    }

    public void Start() { }
    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        Hide();
        chain.Dispose();
        material.Dispose();
        chainResource.Dispose();
        stripes.Dispose();
        shader.Dispose();
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);

    /// <summary>
    /// Show (true) or remove (false) the two chains; shown again, they are
    /// made anew in the next update and draw in its frame.
    /// </summary>
    [DebugCommand("chain.show")]
    public string ShowChains(bool shown)
    {
        wanted = shown;
        if (!shown && instances.Length > 0)
        {
            Hide();
        }
        return Status();
    }

    /// <summary>
    /// Remove the chains and make their material anew over the shader opened under a keyword
    /// not used before, so its variants are compiled cold, asking for its skinned variants
    /// (true) or not (false). The chains are shown again in the first update after its batch
    /// is done: with true they draw in that update's frame, with false they wait for the
    /// skinned variants a few frames more.
    /// </summary>
    [DebugCommand("chain.rebuild")]
    public string Rebuild(bool skinned)
    {
        Hide();
        RenderResource oldShader = shader;
        Material oldMaterial = material;
        rebuilds++;
        (shader, material, batch) = CreateMaterial($"REBUILD_{rebuilds}", skinned);
        engine.Animation.UpdateAnimatedMeshMaterials(new(chain, new MeshMaterialBinding[] { new(0, material) }));
        oldMaterial.Dispose();
        oldShader.Dispose();
        wanted = true;
        return $"skinned={skinned} " + Status();
    }

    /// <summary>The step the chains were last shown at and the material's preparation.</summary>
    [DebugCommand("chain.status")]
    public string Status()
    {
        ResourcePreparationReadout preparation = engine.Graphics.ReadResourcePreparation();
        return $"shown={instances.Length > 0} shownStep={shownStep} batch={batch} completed={preparation.CompletedBatch} pending={preparation.PendingResources}";
    }
}
