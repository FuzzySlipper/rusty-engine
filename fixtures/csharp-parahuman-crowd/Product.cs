using System.Diagnostics;
using System.Globalization;
using System.Numerics;
using System.Text;
using System.Text.Json.Nodes;
using Rusty.Engine;
using Rusty.Engine.Debugging;

namespace CsharpParahumanCrowd;

/// <summary>
/// Twelve seeded parahuman characters from one bundle, walking in a grid.
/// Each body is created fitted to the clip pack's rest, associated by joint
/// names, and its hips travel fitted to its own height. A portrait is one
/// <c>Medium</c> body, close up, whose face the Engine plays. A hero is one
/// <c>Medium</c> body whose cloak is left out of the bake and simulated by
/// <c>SoftBodies</c>, held to its joints.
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
    /// <summary>A portrait's camera: in front of the face, how far below the top of the head it looks, and its field of view.</summary>
    private const float PortraitDistance = .6f, PortraitEyeDrop = .12f, PortraitFieldOfView = 30;
    private static readonly Vector3 CrowdEye = new(0, 1.7f, 6.5f), CrowdTarget = new(0, 1, 0);
    /// <summary>Each character walks a little faster or slower than the last, so their steps fall apart.</summary>
    private const float SpeedSpread = .08f;
    /// <summary>The hero's cloak: its slot, what it weighs, how thick its cloth is and how it bends.</summary>
    private const string CloakSlot = "cloak";
    private const float CloakMass = 1.2f, CloakThickness = .02f;
    private const ulong CloakId = 200;
    private static readonly Vector3 HeroEye = new(1.6f, 1.5f, -2.4f), HeroTarget = new(0, 1.1f, 0);
    private static readonly NpcArchetype[] Archetypes = [NpcArchetype.Townsfolk, NpcArchetype.Guard, NpcArchetype.Adventurer, NpcArchetype.Noble];

    private readonly IEngineContext engine;
    private readonly Camera camera;
    private readonly CharacterBundleHandle bundle;
    private readonly RenderResource pack;
    private readonly Appearance floor;
    private readonly Light sun, sky;
    private readonly List<Walker> walkers = [];
    private string lastBuild = "none";
    private CharacterPortraitRequest? portrait;
    private Hero? hero;

    private sealed record Walker(ulong Seed, CharacterBody Body, Appearance Appearance, Transform Placement)
    {
        public AnimationInstance? Instance { get; set; }
    }

    /// <summary>The hero's soft cloak, made once its instance is posed.</summary>
    private sealed class Hero(DynamicsWorld world)
    {
        public DynamicsWorld World { get; } = world;
        public DynamicsSoftBody? Cloak { get; set; }
        public Material? Material { get; set; }
        public Appearance? Look { get; set; }
        public long Steps { get; set; }
    }

    public Product(ProductCreateContext context)
    {
        engine = context.Engine;
        camera = engine.CameraView.CreateCamera(View(CrowdEye, CrowdTarget, 50));
        engine.CameraView.SetActiveCamera(camera);
        sun = engine.Graphics.CreateLight(new(SunId, false, 0, new(LightKind.Directional, new(1, .95f, .85f), 3, true, Vector3.Zero, Vector3.Normalize(new(.5f, -.8f, -.4f)), false, 0, 0, 0, 0, LightShadowIntent.Requested)));
        sky = engine.Graphics.CreateLight(new(SkyId, false, 0, LightDescriptor.Hemisphere(new(.55f, .7f, 1), new(.3f, .3f, .25f), .6f)));
        floor = engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(.32f, .34f, .3f, 1)));

        using ContentReference clips = engine.Content.OpenReference(new(ClipsPath));
        pack = engine.Animation.OpenAnimationClipPackFromContent(new(clips));
        bundle = engine.Characters.OpenBundle(new(BundlePath));
        Build(FirstSeed, DefaultTextureSize, false);
    }

    private static CameraDescriptor View(Vector3 eye, Vector3 target, float fieldOfView)
    {
        CameraQueries.TryLookAtPose(eye, target, 0, out CameraPose pose);
        return new(pose, CameraBasisMode.Derived, default,
            new(CameraProjectionKind.Perspective, fieldOfView, 0, .05f, 100), CameraViewports.Full);
    }

    [DebugCommand("crowd.build")]
    public string Build(ulong seed, uint textureSize, bool medium)
    {
        Clear();
        engine.CameraView.UpdateCamera(new(camera, View(CrowdEye, CrowdTarget, 50)));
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

    /// <summary>
    /// One <c>Medium</c> body standing in the clip pack's rest, close up, its face played as a
    /// portrait in <paramref name="mood"/>, talking at <paramref name="speech"/>
    /// (0 silent to 1).
    /// </summary>
    [DebugCommand("crowd.portrait")]
    public string Portrait(ulong seed, uint textureSize, string mood, float speech)
    {
        byte[] recipe = engine.Characters.GenerateRecipe(new(bundle, seed, NpcArchetype.Townsfolk, CharacterGender.Seeded)).ToArray();
        return ShowPortrait(seed, recipe, textureSize, mood, speech);
    }

    /// <summary>
    /// One <c>Medium</c> body wearing a tintable 3D beard from the bundle, standing in the clip
    /// pack's rest, close up, exercising slot 0 raw RGBA8 skin, shared piece materials, and
    /// runtime beard tinting.
    /// </summary>
    [DebugCommand("crowd.beard")]
    public string BeardPortrait(ulong seed, uint textureSize, string beardId, string tintHex, string mood, float speech)
    {
        byte[] generated = engine.Characters.GenerateRecipe(new(bundle, seed, NpcArchetype.Townsfolk, CharacterGender.Male)).ToArray();
        var doc = JsonNode.Parse(generated)!.AsObject();
        var wardrobe = doc["wardrobe"]?.AsObject() ?? new JsonObject();
        wardrobe["beard"] = beardId;
        doc["wardrobe"] = wardrobe;
        var faceLayers = doc["faceLayers"]?.AsObject() ?? new JsonObject();
        faceLayers["facialHairColor"] = tintHex;
        doc["faceLayers"] = faceLayers;
        byte[] recipe = Encoding.UTF8.GetBytes(doc.ToJsonString());
        return ShowPortrait(seed, recipe, textureSize, mood, speech);
    }

    private string ShowPortrait(ulong seed, byte[] recipe, uint textureSize, string mood, float speech)
    {
        Clear();
        var watch = Stopwatch.StartNew();
        CharacterBody body = engine.Characters.CreateBody(new(bundle, recipe, CharacterLod.Medium, pack, textureSize, false));
        double createMs = watch.Elapsed.TotalMilliseconds;
        engine.Animation.AssociateAnimationClipPackByJointNames(new(body.Mesh, pack, Producer, License));
        Appearance appearance = engine.Animation.CreateAnimatedMeshAppearance(new(body.Mesh));
        walkers.Add(new(seed, body, appearance, new(Vector3.Zero, Quaternion.Identity, Vector3.One)));
        Publish();
        Walker walker = walkers[0];
        walker.Instance = engine.Animation.CreateInstance(new(appearance, FirstCharacterId));
        float eyeHeight = body.Height - PortraitEyeDrop;
        engine.CameraView.UpdateCamera(new(camera, View(new(0, eyeHeight, PortraitDistance), new(0, eyeHeight, 0), PortraitFieldOfView)));
        portrait = new(walker.Instance, Enum.Parse<CharacterMood>(mood, ignoreCase: true), default, speech, true);
        engine.Characters.SetPortrait(portrait.Value);
        string[] targets = [.. engine.Animation.ReadMorphTargets(body.Mesh).ToArray().Select(target => target.Name)];
        lastBuild = string.Create(CultureInfo.InvariantCulture,
            $"portrait seed {seed}, texture {textureSize}, {portrait.Value.Mood}, speech {speech:F2}: {createMs:F1} ms; targets {string.Join(' ', targets)}");
        return Inspect();
    }

    /// <summary>
    /// Turns character <paramref name="index"/>'s eyes <paramref name="yaw"/> degrees to its
    /// left (negative: right) and <paramref name="pitch"/> degrees up, from its head; the Engine
    /// clamps the look to the bundle's eye limits.
    /// </summary>
    [DebugCommand("crowd.gaze")]
    public string Gaze(int index, float yaw, float pitch)
    {
        if (index < 0 || index >= walkers.Count || walkers[index].Instance is not { } instance) return "no such character";
        engine.Characters.SetGaze(new(instance, yaw, pitch));
        return string.Create(CultureInfo.InvariantCulture, $"character {index}: gaze yaw {yaw:F1}, pitch {pitch:F1}");
    }

    /// <summary>
    /// One <c>Medium</c> adventurer wearing <paramref name="cloakTexture"/> as a soft cloak:
    /// the body is baked without it, and the cloak's fitted surface is simulated by
    /// <c>SoftBodies</c>, held to the body's joints while it walks.
    /// </summary>
    [DebugCommand("crowd.hero")]
    public string ShowHero(ulong seed, uint textureSize, string cloakTexture)
    {
        Clear();
        engine.CameraView.UpdateCamera(new(camera, View(HeroEye, HeroTarget, 40)));
        byte[] generated = engine.Characters.GenerateRecipe(new(bundle, seed, NpcArchetype.Adventurer, CharacterGender.Seeded)).ToArray();
        var doc = JsonNode.Parse(generated)!.AsObject();
        var textures = doc["garmentTextures"]?.AsObject() ?? new JsonObject();
        textures[CloakSlot] = cloakTexture;
        doc["garmentTextures"] = textures;
        byte[] recipe = Encoding.UTF8.GetBytes(doc.ToJsonString());
        var watch = Stopwatch.StartNew();
        CharacterBody body = engine.Characters.CreateBody(
            new CharacterBodyRequest(bundle, recipe, CharacterLod.Medium, pack, textureSize, false) with { SoftSlots = CloakSlot });
        double createMs = watch.Elapsed.TotalMilliseconds;
        engine.Animation.AssociateAnimationClipPackByJointNames(new(body.Mesh, pack, Producer, License));
        engine.Animation.FitAnimationClipTranslation(new(body.Mesh, pack, Walk, Hips,
            new(body.HipsScale, body.HipsScale, body.HipsScale), Vector3.Zero));
        Appearance appearance = engine.Animation.CreateAnimatedMeshAppearance(new(body.Mesh));
        walkers.Add(new(seed, body, appearance, new(Vector3.Zero, Quaternion.Identity, Vector3.One)));
        DynamicsWorld world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.ConfigureSoftBodies(new DynamicsSoftBodySettingsRequest(world));
        hero = new Hero(world);
        Publish();
        Walker walker = walkers[0];
        walker.Instance = engine.Animation.CreateInstance(new(appearance, FirstCharacterId));
        engine.Animation.SetPlayback(new(walker.Instance, AnimationPlaybackKind.Play, Walk, AnimationLoopMode.Repeat,
            1, 1, true, 0, false, 0));
        lastBuild = string.Create(CultureInfo.InvariantCulture,
            $"hero seed {seed}, texture {textureSize}, cloak {cloakTexture}: {createMs:F1} ms, {body.SoftGarments} soft garment(s)");
        return Inspect();
    }

    /// <summary>
    /// Once the hero is posed, its cloak: the body's soft garment as a surface where the body
    /// stands, held to its joints by the offsets the garment carries, drawn in the world with a
    /// material on the bundle's cloak texture.
    /// </summary>
    private void DressHero(Hero dressing)
    {
        Walker walker = walkers[0];
        if (walker.Body.SoftGarments == 0 || walker.Instance is not { } instance) return;
        if (!engine.Animation.ReadJointPose(instance).Reported) return;
        CharacterSoftGarmentResult garment = engine.Characters.ReadSoftGarment(new(walker.Body.Mesh, 0));
        Matrix4x4 placement = Matrix4x4.CreateFromQuaternion(walker.Placement.Rotation) * Matrix4x4.CreateTranslation(walker.Placement.Translation);
        DynamicsSoftBodyJointAttachment[] attachments = garment.Attachments.ToArray();
        dressing.Cloak = engine.Dynamics.CreateSoftBody(garment.Surface(dressing.World, placement, CloakMass) with { ParticleRadius = CloakThickness });
        engine.Dynamics.SetSoftBodyJointAttachments(new(dressing.Cloak, instance, attachments, false));
        dressing.Material = engine.Characters.CreateSoftGarmentMaterial(new(walker.Body.Mesh, 0));
        dressing.Look = engine.Dynamics.CreateSoftBodyAppearance(new(dressing.Cloak, dressing.Material, true));
        Publish();
    }

    /// <summary>The portrait's speech level, 0 silent to 1.</summary>
    [DebugCommand("crowd.speech")]
    public string Speech(float level)
    {
        if (portrait is not { } shown) return "no portrait";
        portrait = shown with { SpeechLevel = level };
        engine.Characters.SetPortrait(portrait.Value);
        return string.Create(CultureInfo.InvariantCulture, $"speech {level:F2}");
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
        if (hero is { } shown)
        {
            text.Append(CultureInfo.InvariantCulture, $"\ncloak: {(shown.Cloak is null ? "waiting for the pose" : "simulated")}, {shown.Steps} steps");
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
        // A soft cloak is drawn in the world: its object stays at the origin.
        if (hero?.Look is { } look) facts.Add(new(CloakId, false, 0, new(Vector3.Zero, Quaternion.Identity, Vector3.One), look, true, RenderLayer.Scene));
        engine.Graphics.PublishSnapshot(facts.ToArray());
    }

    private void Clear()
    {
        portrait = null;
        Hero? goneHero = hero;
        hero = null;
        Publish();
        if (goneHero is not null)
        {
            goneHero.Look?.Dispose();
            goneHero.Material?.Dispose();
            goneHero.Cloak?.Dispose();
            goneHero.World.Dispose();
        }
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
    public ProductUpdateResult Update(ProductUpdate update)
    {
        ProductUpdateFacts facts = update.Facts;
        if (hero is { } shown && facts.AdmittedStepCount > 0)
        {
            if (shown.Cloak is null) DressHero(shown);
            if (shown.Cloak is not null)
            {
                engine.Dynamics.Step(new(shown.World, (float)facts.FixedDeltaSeconds, (uint)facts.AdmittedStepCount, ReadOnlyMemory<DynamicsAction>.Empty));
                shown.Steps += facts.AdmittedStepCount;
            }
        }
        return ProductUpdateResult.None;
    }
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
