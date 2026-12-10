using System.Diagnostics;
using System.Globalization;
using System.Numerics;
using System.Text;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpParahumanCrowd;

/// <summary>
/// Twelve seeded parahuman characters from one bundle, walking in a grid.
/// Each body is created fitted to the clip pack's rest, associated by joint
/// names, and its hips travel fitted to its own height.
/// </summary>
public sealed class Product : IEngineProduct, IDebugCommandModuleSource, IDebugCommandModule
{
    private const string BundlePath = "parahuman/manifest.json";
    private const string ClipsPath = "mage.clips.glb";
    private const string Producer = "Quaternius UAL1 retargeted", License = "CC0-1.0";
    private const string Walk = "walk", Hips = "mixamorig:Hips";
    private const int Columns = 4, Rows = 3;
    private const float Spacing = 1.2f;
    private const ulong FloorId = 1, SunId = 2, SkyId = 3, FirstCharacterId = 100;
    private const float FloorHalfSize = 12, FloorThickness = .2f;
    private const ulong FirstSeed = 1;
    private const uint DefaultTextureSize = 256;
    /// <summary>Each character walks a little faster or slower than the last, so their steps fall apart.</summary>
    private const float SpeedSpread = .08f;
    private static readonly NpcArchetype[] Archetypes = [NpcArchetype.Townsfolk, NpcArchetype.Guard, NpcArchetype.Adventurer, NpcArchetype.Noble];

    private readonly IEngineContext engine;
    private readonly Camera camera;
    private readonly CharacterBundleHandle bundle;
    private readonly RenderResource pack;
    private readonly Appearance floor;
    private readonly Light sun, sky;
    private readonly List<Walker> walkers = [];
    private string lastBuild = "none";

    private sealed record Walker(ulong Seed, CharacterBody Body, Appearance Appearance, Transform Placement)
    {
        public AnimationInstance? Instance { get; set; }
    }

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        CameraQueries.TryLookAtPose(new(0, 1.7f, 6.5f), new(0, 1, 0), 0, out CameraPose cameraPose);
        camera = engine.CameraView.CreateCamera(new(cameraPose, CameraBasisMode.Derived, default,
            new(CameraProjectionKind.Perspective, 50, 0, .05f, 100), CameraViewports.Full));
        engine.CameraView.SetActiveCamera(camera);
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new(LightKind.Directional, new(1, .95f, .85f), 3, true, Vector3.Zero, Vector3.Normalize(new(.5f, -.8f, -.4f)), false, 0, 0, 0, 0, LightShadowIntent.Requested)));
        sky = engine.Graphics.CreateLight(new(SkyId, false, 0, LightDescriptor.Hemisphere(new(.55f, .7f, 1), new(.3f, .3f, .25f), .6f)));
        floor = engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(.32f, .34f, .3f, 1)));

        using ContentReference clips = engine.Content.OpenReference(new(ClipsPath));
        pack = engine.Animation.OpenAnimationClipPackFromContent(new(clips));
        bundle = engine.Characters.OpenBundle(new(BundlePath));
        Build(FirstSeed, DefaultTextureSize, false);
    }

    [DebugCommand("crowd.build")]
    public string Build(ulong seed, uint textureSize, bool medium)
    {
        Clear();
        var watch = Stopwatch.StartNew();
        for (int index = 0; index < Columns * Rows; index++)
        {
            ulong characterSeed = seed + (ulong)index;
            byte[] recipe = engine.Characters.GenerateRecipe(new(bundle, characterSeed, Archetypes[index % Archetypes.Length], CharacterGender.Seeded)).ToArray();
            CharacterBody body = engine.Characters.CreateBody(new(bundle, recipe,
                medium ? CharacterLod.Medium : CharacterLod.Low, pack, textureSize, false));
            engine.Animation.AssociateAnimationClipPackByJointNames(new(body.Mesh, pack, Producer, License));
            engine.Animation.FitAnimationClipTranslation(new(body.Mesh, pack, Walk, Hips,
                new(body.HipsScale, body.HipsScale, body.HipsScale), Vector3.Zero));
            Appearance appearance = engine.Animation.CreateAnimatedMeshAppearance(new(body.Mesh));
            int column = index % Columns, row = index / Columns;
            var at = new Vector3((column - (Columns - 1) / 2f) * Spacing, 0, -row * Spacing);
            walkers.Add(new(characterSeed, body, appearance, new(at, Quaternion.Identity, Vector3.One)));
        }
        double createMs = watch.Elapsed.TotalMilliseconds;
        Publish();
        for (int index = 0; index < walkers.Count; index++)
        {
            Walker walker = walkers[index];
            walker.Instance = engine.Animation.CreateInstance(new(walker.Appearance, FirstCharacterId + (ulong)index));
            engine.Animation.SetPlayback(new(walker.Instance, AnimationPlaybackKind.Play, Walk, AnimationLoopMode.Repeat,
                1 + SpeedSpread * (index % 3 - 1), 1, true, 0, false, index / (float)walkers.Count));
        }
        lastBuild = string.Create(CultureInfo.InvariantCulture,
            $"seeds {seed}..{seed + (ulong)walkers.Count - 1}, texture {textureSize}, {(medium ? "Medium" : "Low")}: {createMs:F1} ms for {walkers.Count} bodies");
        return Inspect();
    }

    [DebugCommand("crowd.inspect")]
    public string Inspect()
    {
        var text = new StringBuilder(lastBuild);
        foreach (Walker walker in walkers)
        {
            text.Append(CultureInfo.InvariantCulture,
                $"\nseed {walker.Seed}: key {walker.Body.RecipeKey:x16}, height {walker.Body.Height:F3} m, hips scale {walker.Body.HipsScale:F3}");
        }
        return text.ToString();
    }

    private void Publish()
    {
        var facts = new List<AppearanceFact>
        {
            new(FloorId, false, 0, new(new(0, -FloorThickness / 2, 0), Quaternion.Identity, new(FloorHalfSize * 2, FloorThickness, FloorHalfSize * 2)), floor, true, RenderLayer.Scene),
        };
        for (int index = 0; index < walkers.Count; index++)
        {
            facts.Add(new(FirstCharacterId + (ulong)index, false, 0, walkers[index].Placement, walkers[index].Appearance, true, RenderLayer.Scene));
        }
        engine.Graphics.PublishSnapshot(facts.ToArray());
    }

    private void Clear()
    {
        foreach (Walker walker in walkers) walker.Instance?.Dispose();
        List<Walker> gone = [.. walkers];
        walkers.Clear();
        Publish();
        foreach (Walker walker in gone)
        {
            walker.Appearance.Dispose();
            walker.Body.Mesh.Dispose();
        }
    }

    public void RegisterDebugCommands(IDebugCommandModuleRegistrar registrar) => registrar.Register(this);
    public void Start() { }
    public ProductUpdateResult Update(ProductUpdate update) => ProductUpdateResult.None;
    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }

    public void Dispose()
    {
        Clear();
        engine.Graphics.PublishSnapshot(ReadOnlySpan<AppearanceFact>.Empty);
        floor.Dispose();
        sun.Dispose();
        sky.Dispose();
        pack.Dispose();
        engine.Characters.CloseBundle(bundle);
        camera.Dispose();
    }
}
