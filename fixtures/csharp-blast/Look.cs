using System.Numerics;
using Rusty.Engine;

namespace CsharpBlast;

/// <summary>What the house and everything in it look like, but for what a blast throws up.</summary>
internal sealed class Look : IDisposable
{
    private const ulong DoorId = 1, GroundId = 2, FirstPerson = 40, FirstLamp = 30, FirstLoose = 100, FirstGrenade = 180, FirstPiece = 200, FirstTile = 1_000;
    private const ulong SunId = 1, SkyId = 2, FirstLampLight = 10;
    private const uint SunShadowResolution = 2048;
    private const float Tile = 16, SkyLight = 0.5f, BloomFrom = 1.2f, BloomStrength = 0.1f, FogReach = 40;
    private const float LampIntensity = 7, LampRange = 7, FlameTall = 0.13f, FlameWide = 0.05f;
    private static readonly Color White = new(1, 1, 1, 1), Clay = new(0.5f, 0.21f, 0.13f, 1), Deal = new(0.55f, 0.36f, 0.19f, 1), Grass = new(0.1f, 0.1f, 0.06f, 1);
    /// <summary>Those of the dummies, as the readout has them, and of whoever walks about.</summary>
    private static readonly Color[] Shirts = [new(0.55f, 0.06f, 0.05f, 1), new(0.6f, 0.25f, 0.03f, 1), new(0.05f, 0.3f, 0.1f, 1), new(0.05f, 0.14f, 0.45f, 1), new(0.35f, 0.33f, 0.3f, 1)];
    private static readonly Vector3 LampColour = new(1, 0.72f, 0.42f);

    /// <summary>A flame on a wall of each room.</summary>
    public static readonly Vector3[] Lamps =
        [new Vector3(27, Plan.Floor + 15, 57) * Plan.Voxel, new Vector3(97, Plan.Floor + 15, 27) * Plan.Voxel, new Vector3(132.5f, Plan.Floor + 15, 40) * Plan.Voxel];

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Dictionary<Kind, Appearance> kinds;
    private readonly Dictionary<Stuff, Appearance> stuffs;
    private readonly Appearance door, ground, grenade, trousers, head, flame;
    private readonly Appearance[] shirts;
    private readonly Light[] lamps;
    private readonly Random flicker = new(3);

    public Look(IEngineContext engine)
    {
        this.engine = engine;
        Material boards = Surface("boards", 0.75f, 1 / Tile, White);
        Walls =
        [
            Of(Stuff.Earth, Surface("ground", 0.95f, 1 / (2 * Tile), Grass)), Of(Stuff.Stone, Surface("stone", 0.95f, 1 / Tile, White)), Of(Stuff.Brick, Surface("brick", 0.9f, 1 / Tile, Clay)),
            Of(Stuff.Boards, boards), Of(Stuff.Roof, boards), Of(Stuff.Straw, Plain(new(0.55f, 0.42f, 0.16f, 1), 1)),
            Of(Stuff.Glass, Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0.55f, 0.75f, 0.8f, 0.3f), default(RenderResourceReference), 0.08f, White, Vector3.Zero, 0, false, MaterialAlphaMode.Blend, 0)))),
            // Last, for what else is not to be drawn.
            Of(Stuff.Front, Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0, 0, 0, 0), default(RenderResourceReference), 1, White, Vector3.Zero, 0, false, MaterialAlphaMode.Mask, 0.5f)))),
        ];
        Appearance planks = Shapes.Block(engine, owned, Surface("planks", 0.8f, 1, Deal)), wood = Shapes.Block(engine, owned, Surface("boards", 0.75f, 1, White));
        kinds = new()
        {
            [Kind.Crate] = planks, [Kind.Cask] = wood, [Kind.Stool] = wood, [Kind.Book] = Shapes.Block(engine, owned, Surface("cloth", 0.9f, 1, White)),
            [Kind.Pot] = Primitive(PrimitiveGeometry.Sphere, new(0.42f, 0.16f, 0.07f, 1)),
        };
        door = planks;
        stuffs = new() { [Stuff.Boards] = wood, [Stuff.Roof] = wood, [Stuff.Brick] = Shapes.Block(engine, owned, Plain(new(0.36f, 0.13f, 0.08f, 1), 0.95f)) };
        ground = Primitive(PrimitiveGeometry.Cube, Grass);
        grenade = Primitive(PrimitiveGeometry.Sphere, new(0.05f, 0.07f, 0.04f, 1));
        trousers = Primitive(PrimitiveGeometry.Sphere, new(0.05f, 0.055f, 0.075f, 1));
        shirts = [.. Shirts.Select(colour => Primitive(PrimitiveGeometry.Sphere, colour))];
        head = Primitive(PrimitiveGeometry.Sphere, new(0.62f, 0.4f, 0.28f, 1));
        flame = Shapes.Block(engine, owned, Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0, 0, 0, 1), default(RenderResourceReference), 1, White, LampColour, 12, false))));

        engine.CameraView.SetSkyBackground(Keep(engine.Graphics.OpenResource(new("sunset.png", TextureFilter.Linear, TextureWrap.Repeat)).Handle));
        engine.CameraView.SetSkyLight(new(SkyLight));
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, 1.1f));
        engine.CameraView.SetBloom(new(BloomFrom, BloomStrength));
        // No mist but the smoke and the dust.
        engine.CameraView.SetVolumetricFog(new(0, new(0.6f), 0.2f, 0, 0, FogReach, 1));
        Keep(engine.Graphics.CreateLight(new(SkyId, false, 0, LightDescriptor.Hemisphere(new(0.5f, 0.58f, 0.75f), new(0.3f, 0.26f, 0.22f), 0.8f))));
        // Low, from behind the house, in by its windows.
        Keep(engine.Graphics.CreateLight(new(SunId, false, 0, new LightDescriptor(LightKind.Directional, new(1, 0.8f, 0.55f), 3, true, Vector3.Zero,
            Vector3.Normalize(new(0.45f, -0.5f, 0.75f)), true, 0, 2, 0, 0, LightShadowIntent.Requested) with { ShadowResolution = SunShadowResolution })));
        lamps = [.. Lamps.Select((_, at) => Keep(engine.Graphics.CreateLight(Lamp(at, true))))];
    }

    public VoxelSceneMaterialBinding[] Walls { get; }

    public void Publish(House house, Things things, Person? person, bool[] lit, PressureMap? map)
    {
        const float wide = 60, thick = 1;
        List<AppearanceFact> facts =
        [
            new(DoorId, false, 0, things.Door, door, true, RenderLayer.Scene),
            Fact(GroundId, ground, new(Plan.Width * Plan.Voxel / 2, Plan.Floor * Plan.Voxel - thick / 2 - 0.02f, 0), new(wide, thick, wide)) with { ShadowCasting = ShadowCasting.None },
        ];
        ulong id = FirstPerson;
        int shirt = 0;
        foreach (Someone someone in things.People) Stand(facts, ref id, engine.Dynamics.Read(new(someone.Body)).Transform, shirts[shirt++]);
        if (person is not null) Stand(facts, ref id, person.Pose, shirts[shirt]);
        id = FirstLoose;
        foreach ((Kind kind, Transform at) in things.Loose) facts.Add(new(id++, false, 0, at, kinds[kind], true, RenderLayer.Scene));
        id = FirstGrenade;
        foreach (Transform at in things.Grenades) facts.Add(new(id++, false, 0, at, grenade, true, RenderLayer.Scene));
        id = FirstPiece;
        foreach ((Stuff stuff, Transform at) in things.Pieces) facts.Add(new(id++, false, 0, at, stuffs[stuff], true, RenderLayer.Scene));
        for (int at = 0; at < Lamps.Length; at++)
        {
            if (lit[at]) facts.Add(Fact(FirstLamp + (ulong)at, flame, Lamps[at], new(FlameWide, FlameTall, FlameWide)) with { ShadowCasting = ShadowCasting.None });
            engine.Graphics.UpdateLight(new(lamps[at], Lamp(at, lit[at])));
        }
        map?.Draw(facts, FirstTile);
        engine.Graphics.PublishSnapshot(facts.ToArray());
    }

    public void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    /// <summary>Limbs of someone who stands: where, from their middle, and how large.</summary>
    private static readonly (Vector3 At, Vector3 Size)[] Legs = [(new(-0.1f, -0.45f, 0), new(0.17f, 0.9f, 0.2f)), (new(0.1f, -0.45f, 0), new(0.17f, 0.9f, 0.2f))],
        Upper = [(new(0, 0.26f, 0), new(0.42f, 0.72f, 0.27f)), (new(-0.24f, 0.2f, 0), new(0.12f, 0.68f, 0.14f)), (new(0.24f, 0.2f, 0), new(0.12f, 0.68f, 0.14f))];
    private static readonly (Vector3 At, Vector3 Size)[] Head = [(new(0, 0.73f, 0), new(0.21f, 0.27f, 0.23f))];

    private void Stand(List<AppearanceFact> facts, ref ulong id, Transform at, Appearance shirt)
    {
        foreach ((Appearance look, (Vector3 At, Vector3 Size)[] parts) in ((Appearance, (Vector3, Vector3)[])[])[(trousers, Legs), (shirt, Upper), (head, Head)])
            foreach ((Vector3 part, Vector3 size) in parts)
                facts.Add(new(id++, false, 0, new(at.Translation + Vector3.Transform(part, at.Rotation), at.Rotation, size), look, true, RenderLayer.Scene));
    }

    private LightRequest Lamp(int at, bool lit) => new(FirstLampLight + (ulong)at, false, 0,
        new(LightKind.Point, LampColour, LampIntensity * (0.92f + 0.08f * flicker.NextSingle()), lit, Lamps[at] + new Vector3(0, 0.12f, 0), -Vector3.UnitY, true, LampRange, 2, 0, 0, LightShadowIntent.Requested));

    private static VoxelSceneMaterialBinding Of(Stuff stuff, Material material) => new((uint)stuff, material);

    private Material Surface(string picture, float roughness, float scale, Color tint)
    {
        RenderResource texture = Keep(engine.Graphics.OpenResource(new(picture + ".png", TextureFilter.Linear, TextureWrap.Repeat)).Handle);
        return Keep(engine.Graphics.CreateMaterial(new MaterialRequest(tint, texture, roughness, White, Vector3.Zero, 0, false) with { TextureScale = new(scale) }));
    }

    private Material Plain(Color colour, float roughness) =>
        Keep(engine.Graphics.CreateMaterial(new MaterialRequest(colour, default(RenderResourceReference), roughness, White, Vector3.Zero, 0, false)));

    private Appearance Primitive(PrimitiveGeometry shape, Color colour) => Keep(engine.Graphics.CreatePrimitive(new(shape, false, colour)));

    private static AppearanceFact Fact(ulong id, Appearance look, Vector3 at, Vector3 size) =>
        new(id, false, 0, new Transform(at, Quaternion.Identity, size), look, true, RenderLayer.Scene);

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}

internal static class Shapes
{
    /// <summary>A cube a metre large with the whole of a material's picture on each side.</summary>
    public static Appearance Block(IEngineContext engine, List<IDisposable> owned, Material material)
    {
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<uint> indices = [];
        foreach (Vector3 normal in (Vector3[])[Vector3.UnitX, -Vector3.UnitX, Vector3.UnitY, -Vector3.UnitY, Vector3.UnitZ, -Vector3.UnitZ])
        {
            uint first = (uint)positions.Count;
            Vector3 up = normal.Y != 0 ? Vector3.UnitZ : Vector3.UnitY, right = Vector3.Cross(up, normal);
            foreach (Vector2 corner in (Vector2[])[new(-1, -1), new(1, -1), new(1, 1), new(-1, 1)])
            {
                positions.Add((normal + right * corner.X + up * corner.Y) / 2);
                normals.Add(normal);
                uvs.Add(new((corner.X + 1) / 2, (1 - corner.Y) / 2));
            }
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
        MeshResource mesh = engine.Graphics.CreateMeshResource(new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), indices.ToArray(),
            new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) }));
        owned.Add(mesh);
        Appearance look = engine.Graphics.CreateMeshAppearance(mesh);
        owned.Add(look);
        return look;
    }
}
