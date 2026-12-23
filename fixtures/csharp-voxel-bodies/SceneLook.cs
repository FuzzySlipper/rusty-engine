using System.Numerics;
using Rusty.Engine;

namespace CsharpVoxelBodies;

/// <summary>Which way of drawing each kind of body has.</summary>
internal readonly record struct DrawingChoice(string Name, VoxelBodyDrawing Structure, VoxelBodyDrawing Debris)
{
    /// <summary>
    /// Every way the Engine has for all of the bodies, then every pair of two ways: one for what still
    /// stands and the other for what came loose.
    /// </summary>
    public static DrawingChoice[] All { get; } =
    [
        .. from drawing in Enum.GetValues<VoxelBodyDrawing>() select new DrawingChoice(Label(drawing), drawing, drawing),
        .. from structure in Enum.GetValues<VoxelBodyDrawing>()
           from debris in Enum.GetValues<VoxelBodyDrawing>()
           where structure != debris
           select new DrawingChoice($"{Label(structure)}, debris {Label(debris)}", structure, debris),
    ];

    private static string Label(VoxelBodyDrawing drawing) => drawing.ToString().ToLowerInvariant();
}

/// <summary>The corridor's materials, lights and sky, and the presentation of each way of drawing.</summary>
internal sealed class SceneLook : IDisposable
{
    private const ulong FirstLight = 1;
    private const uint SunShadowResolution = 2048, LampShadowResolution = 1024;
    private static readonly Color White = new(1, 1, 1, 1);

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Dictionary<VoxelBodyDrawing, VoxelBodyPresentation> presentations = [];

    public SceneLook(IEngineContext engine, SceneFile scene)
    {
        this.engine = engine;
        Dictionary<string, RenderResource> pictures = [];
        VoxelSceneMaterialBinding[] bindings = [.. scene.Materials.Select(entry =>
        {
            if (!pictures.TryGetValue(entry.Picture, out RenderResource? picture))
                pictures[entry.Picture] = picture = Keep(Picture(entry.Picture, TextureWrap.Repeat));
            return new VoxelSceneMaterialBinding(entry.Slot, Keep(engine.Graphics.CreateMaterial(Surface(entry, picture))));
        })];
        foreach (VoxelBodyDrawing drawing in Enum.GetValues<VoxelBodyDrawing>())
        {
            VoxelBodyPresentation presentation = presentations[drawing] = Keep(engine.VoxelBodies.CreatePresentation(
                new VoxelBodyPresentationCreateRequest(bindings) with { Drawing = drawing, CornerOcclusion = scene.CornerOcclusion }));
            // Never seen: it has the drawing's shaders made now, so the first piece drawn this way
            // does not miss its first frames.
            VoxelBody first = Keep(engine.VoxelBodies.Create(new VoxelBodyCreateRequest(
                new VoxelBodyCell(1, 1, 1), scene.CellSize, Vector3.Zero, new uint[] { scene.Materials[0].Slot })));
            engine.VoxelBodies.Show(new VoxelBodyShowRequest(presentation, first) with { Visible = false });
        }
        for (int index = 0; index < scene.Lights.Length; index++)
            Keep(engine.Graphics.CreateLight(new(FirstLight + (ulong)index, false, 0, Light(scene.Lights[index]))));
        Dust = Keep(Picture("textures/dust.png", TextureWrap.Clamp));
        engine.CameraView.SetSkyBackground(Keep(Picture("textures/sky.png", TextureWrap.Repeat)));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, scene.Exposure));
        engine.CameraView.SetBloom(new(scene.Bloom[0], scene.Bloom[1]));
    }

    public RenderResource Dust { get; }

    public VoxelBodyPresentation Presentation(VoxelBodyDrawing drawing) => presentations[drawing];

    /// <summary>What turning the last update's edits and moves into drawing work took, for all of them.</summary>
    public float ProjectionMicroseconds => engine.VoxelBodies.ReadPresentation(presentations.Values.First()).ProjectionMicroseconds;

    /// <summary>A mesh of coloured boxes, about the prop's centre.</summary>
    public Appearance Prop(PropFile prop)
    {
        Material material = Keep(engine.Graphics.CreateMaterial(
            new MaterialRequest(White, default(RenderResourceReference), prop.Roughness, White, Vector3.Zero, 0, false)));
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<Color> colors = [];
        List<uint> indices = [];
        foreach (PartFile part in prop.Parts)
        {
            Vector3 center = part.Center.Vector(), half = part.HalfExtents.Vector();
            foreach (Vector3 normal in (Vector3[])[Vector3.UnitX, -Vector3.UnitX, Vector3.UnitY, -Vector3.UnitY, Vector3.UnitZ, -Vector3.UnitZ])
            {
                uint first = (uint)positions.Count;
                Vector3 across = normal.X != 0 ? Vector3.UnitY : Vector3.UnitX, up = Vector3.Cross(normal, across);
                foreach (Vector2 corner in (Vector2[])[new(-1, -1), new(1, -1), new(1, 1), new(-1, 1)])
                {
                    positions.Add(center + half * (normal + across * corner.X + up * corner.Y));
                    normals.Add(normal);
                    uvs.Add((corner + Vector2.One) / 2);
                    colors.Add(new(part.Color[0], part.Color[1], part.Color[2], 1));
                }
                indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
            }
        }
        MeshResource mesh = Keep(engine.Graphics.CreateMeshResource(new(
            positions.ToArray(), normals.ToArray(), uvs.ToArray(), colors.ToArray(), indices.ToArray(),
            new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) })));
        return Keep(engine.Graphics.CreateMeshAppearance(mesh));
    }

    public Appearance Ball(Color color) => Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Sphere, false, color)));

    public void Dispose()
    {
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
    }

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }

    private RenderResource Picture(string path, TextureWrap wrap) =>
        engine.Graphics.OpenResource(new(path, TextureFilter.Linear, wrap)).Handle;

    /// <summary>
    /// A voxel face's texture coordinate runs in cells, so a picture repeats once every
    /// <c>TileCells</c>; on a side face it hangs from <c>TileTop</c>.
    /// </summary>
    private static MaterialRequest Surface(MaterialFile entry, RenderResource picture) =>
        new MaterialRequest(White, picture, entry.Roughness, White, entry.Emission.Vector(), entry.EmissionIntensity, false) with
        {
            Metalness = entry.Metalness,
            TextureScale = new(1 / entry.TileCells[0], 1 / entry.TileCells[1]),
            TextureOffset = new(0, entry.TileTop / entry.TileCells[1]),
        };

    private static LightDescriptor Light(LightFile light)
    {
        Vector3 color = light.Color.Vector();
        LightKind kind = light.Kind switch
        {
            "directional" => LightKind.Directional,
            "point" => LightKind.Point,
            "spot" => LightKind.Spot,
            _ => LightKind.Hemisphere,
        };
        if (kind == LightKind.Hemisphere) return LightDescriptor.Hemisphere(color, light.Ground!.Vector(), light.Intensity);
        return new LightDescriptor(kind, color, light.Intensity, true, light.Position?.Vector() ?? Vector3.Zero,
            light.Direction?.Vector() ?? -Vector3.UnitY, true, light.Range, 2, light.OuterAngle, light.Penumbra,
            light.Shadow ? LightShadowIntent.Requested : LightShadowIntent.Disabled) with
        {
            ShadowResolution = kind == LightKind.Directional ? SunShadowResolution : LampShadowResolution,
        };
    }
}
