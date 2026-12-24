using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

/// <summary>What things that move look like.</summary>
internal enum Kind { Crate, Cask, Keg, Sack, Cart, Door, Grenade, Lamp, LampLit, Plank, Brick, Fuse, FuseBurnt, Torch, Bolt }

/// <summary>What the quarter is made of and stands in, and the shapes of what moves in it.</summary>
internal sealed class Look : IDisposable
{
    private const float BloomFrom = 1.2f, BloomStrength = 0.1f, Exposure = 1.15f, FogReach = 70;
    /// <summary>Half of the light is gone after so many metres of the canal, red first.</summary>
    private const float ClearMetres = 1.6f, Bends = 0.3f, Ripples = 0.3f;
    private static readonly Color White = new(1, 1, 1, 1);

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Dictionary<Kind, Appearance> kinds;
    private readonly Dictionary<string, RenderResource> pictures = [];

    public Look(IEngineContext engine)
    {
        this.engine = engine;
        // Metres that a picture spans go into voxels: a face's coordinates run in those.
        Material Wall(string picture, int colour, float metres, float roughness = 0.92f, float metalness = 0) =>
            Surface(picture, colour, 1 / (metres * Plan.PerMetre), roughness, metalness);
        Walls =
        [
            new((uint)Stuff.Earth, Wall("ground", 0x5A4634, 3, 1)), new((uint)Stuff.Cobble, Wall("stone", 0x8E8A84, 1.6f, 0.85f)), new((uint)Stuff.Stone, Wall("stone", 0xA39C8E, 2.4f)),
            new((uint)Stuff.Brick, Wall("brick", 0xA4553C, 1.6f)), new((uint)Stuff.Plaster, Wall("plaster", 0xE6DCC4, 3)), new((uint)Stuff.Ochre, Wall("plaster", 0xDDB06A, 3)),
            new((uint)Stuff.Rose, Wall("plaster", 0xC98672, 3)), new((uint)Stuff.Timber, Wall("planks", 0x5A3B26, 1)), new((uint)Stuff.Boards, Wall("planks", 0x9A714A, 1.5f)),
            new((uint)Stuff.Shingle, Wall("shingles", 0x9C5442, 1.6f)), new((uint)Stuff.Thatch, Wall("planks", 0xB89A58, 0.7f, 1)), new((uint)Stuff.Straw, Wall("planks", 0xD8B45C, 0.6f, 1)),
            new((uint)Stuff.Cloth, Wall("plaster", 0xD9D2C0, 2, 1)), new((uint)Stuff.Red, Wall("plaster", 0xA83A32, 2, 1)), new((uint)Stuff.Char, Wall("charred", 0xFFFFFF, 2)),
            new((uint)Stuff.Glass, Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0.55f, 0.72f, 0.7f, 0.35f), default(RenderResourceReference), 0.08f, White, Vector3.Zero, 0, false, MaterialAlphaMode.Blend, 0)))),
            new((uint)Stuff.Iron, Wall("iron", 0xFFFFFF, 2, 0.5f, 0.6f)),
        ];
        RenderResource foam = Data("foam"), ripples = Data("ripples");
        MaterialWater water = new(Color.FromSrgbHex(0x3F6A5E), Color.FromSrgbHex(0x173230), 2, 0.1f, 0.8f, new(0.02f, 0), new(0.04f, 0.015f), new(-0.02f, 0.03f), 2.5f, foam, ripples,
            new(0.4f, 0.62f, 0.5f, 1), ClearMetres, Bends);
        Water = Clear(0.06f, 0.6f, true, water);
        Falls = Clear(0.3f, 0.8f, false, new MaterialWater(new(0.32f, 0.45f, 0.42f, 1), new(0.06f, 0.15f, 0.14f, 1), 2, 0, 1, default, new(0, 0.9f), new(0, 0.6f), 2, default, ripples,
            new(0.4f, 0.62f, 0.5f, 1), ClearMetres, Bends));

        Material deal = Thing("planks", 0xA97F52), oak = Thing("planks", 0x6E4A2C), iron = Thing("iron", 0xFFFFFF), red = Thing("planks", 0x8E2C22), glow = Glow(0xFFC070, 9), spark = Glow(0xFFB040, 30);
        Appearance Box(Material of) => Shapes.Block(engine, owned, of);
        // A cask is a box of a metre with its corners off and two hoops, scaled to size.
        (Vector3, Vector3)[] cask = [(Vector3.Zero, new(1, 1, 0.62f)), (Vector3.Zero, new(0.62f, 1, 1)), (Vector3.Zero, new(0.84f, 1, 0.84f))];
        kinds = new()
        {
            [Kind.Crate] = Box(deal), [Kind.Cask] = Shapes.Build(engine, owned, cask, oak), [Kind.Keg] = Shapes.Build(engine, owned, cask, red),
            [Kind.Sack] = Box(Thing("plaster", 0xB59E78)), [Kind.Door] = Box(Thing("planks", 0x4E3522)), [Kind.Grenade] = Primitive(PrimitiveGeometry.Sphere, 0x202420),
            [Kind.Lamp] = Box(iron), [Kind.LampLit] = Box(glow), [Kind.Plank] = Box(deal), [Kind.Brick] = Box(Thing("plaster", 0x9A4F38)),
            [Kind.Fuse] = Box(Thing("plaster", 0x3A332C)), [Kind.FuseBurnt] = Box(spark), [Kind.Torch] = Box(oak), [Kind.Bolt] = Box(Glow(0xC8D8FF, 90)),
            // A cart, a metre being half its body's size each way.
            [Kind.Cart] = Shapes.Build(engine, owned,
            [
                (new(0, 0, 0), new(1.2f, 0.1f, 2)), (new(-0.57f, 0.22f, 0), new(0.06f, 0.36f, 2)), (new(0.57f, 0.22f, 0), new(0.06f, 0.36f, 2)), (new(0, 0.22f, -0.97f), new(1.2f, 0.36f, 0.06f)),
                (new(-0.7f, -0.05f, 0.1f), new(0.1f, 0.9f, 0.4f)), (new(-0.7f, -0.05f, 0.1f), new(0.1f, 0.4f, 0.9f)), (new(-0.7f, -0.05f, 0.1f), new(0.1f, 0.7f, 0.7f)),
                (new(0.7f, -0.05f, 0.1f), new(0.1f, 0.9f, 0.4f)), (new(0.7f, -0.05f, 0.1f), new(0.1f, 0.4f, 0.9f)), (new(0.7f, -0.05f, 0.1f), new(0.1f, 0.7f, 0.7f)),
                (new(-0.4f, 0, 1.5f), new(0.07f, 0.07f, 1.1f)), (new(0.4f, 0, 1.5f), new(0.07f, 0.07f, 1.1f)),
            ], oak),
        };
        Around = Surroundings();
        engine.CameraView.SetToneMapping(new(ToneMappingOperator.AcesFilmic, Exposure));
        engine.CameraView.SetBloom(new(BloomFrom, BloomStrength));
        // No mist but the smoke and the dust.
        engine.CameraView.SetVolumetricFog(new(0, new(0.6f), 0.2f, 0, 0, FogReach, 1));
    }

    public VoxelSceneMaterialBinding[] Walls { get; }
    public Material Water { get; }
    public Material Falls { get; }
    /// <summary>The town and the canal past the quarter's edge.</summary>
    public (Appearance Look, bool Casts)[] Around { get; }

    public Appearance this[Kind kind] => kinds[kind];

    public RenderResource Picture(string name, TextureWrap wrap = TextureWrap.Repeat)
    {
        if (!pictures.TryGetValue(name, out RenderResource? picture))
            pictures[name] = picture = Keep(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, wrap)).Handle);
        return picture;
    }

    public void Dispose()
    {
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
    }

    /// <summary>Streets, more canal, and plain houses in rows on every side, so that the quarter does not stand in a field.</summary>
    private (Appearance, bool)[] Surroundings()
    {
        const float far = 90, w = Plan.Width * Plan.Voxel, d = Plan.Depth * Plan.Voxel, deep = 2, low = Plan.Street - deep / 2 - 0.01f;
        static (Vector3, Vector3) From(float x0, float y0, float z0, float x1, float y1, float z1) => (new((x0 + x1) / 2, (y0 + y1) / 2, (z0 + z1) / 2), new(x1 - x0, y1 - y0, z1 - z0));
        List<(Vector3, Vector3)> streets = [], walls = [], roofs = [];
        float from = Plan.Canal.Low.Z, to = Plan.Canal.High.Z, top = low + deep / 2, bottom = Plan.Bed;
        foreach ((float x0, float x1) in ((float, float)[])[(-far, 0), (w, w + far)])
        {
            streets.Add(From(x0, bottom, -far, x1, top, from));
            streets.Add(From(x0, bottom, to, x1, top, d + far));
            streets.Add(From(x0, bottom - 1, from, x1, bottom, to));
        }
        streets.Add(From(0, bottom, -far, w, top, 0));
        streets.Add(From(0, bottom, d, w, top, d + far));
        Random chance = new(12502);
        void House(float x, float z, float wide, float along)
        {
            float high = Plan.Street + 5 + 3.5f * chance.NextSingle();
            walls.Add(From(x, Plan.Street - 0.2f, z, x + wide, high, z + along));
            for (int step = 0; step < 6; step++)
            {
                float inset = step * 0.5f / 6;
                roofs.Add(wide > along ? From(x - 0.2f, high + step * 0.45f, z + along * inset, x + wide + 0.2f, high + step * 0.45f + 0.45f, z + along * (1 - inset))
                    : From(x + wide * inset, high + step * 0.45f, z - 0.2f, x + wide * (1 - inset), high + step * 0.45f + 0.45f, z + along + 0.2f));
            }
        }
        for (float x = -60; x < w + 60; )
        {
            float wide = 7 + 5 * chance.NextSingle();
            // Streets lead on where the quarter's own come out.
            if (x + wide < 16 || x > 22) House(x, -13 - 2 * chance.NextSingle(), wide, 9);
            if (x + wide < 0 || x > w) { House(x, 20.5f, wide, 9.5f); House(x, 2, wide, 8); }
            House(x, d + 5 + 2 * chance.NextSingle(), wide, 9);
            x += wide + (chance.Next(4) == 0 ? 2.5f : 0.05f);
        }
        return [(Shapes.Build(engine, owned, [.. streets], Surface("stone", 0x77736C, 0.6f, 0.9f, 0)), false), (Shapes.Build(engine, owned, [.. walls], Surface("plaster", 0xC9B898, 0.3f, 0.95f, 0)), true),
            (Shapes.Build(engine, owned, [.. roofs], Surface("shingles", 0x7E4638, 0.6f, 0.95f, 0)), true)];
    }

    /// <summary>Water past the edge, as the Engine draws only the place's own.</summary>
    public Appearance WaterBeyond()
    {
        const float far = 90, w = Plan.Width * Plan.Voxel;
        List<Vector3> positions = [];
        List<uint> indices = [];
        foreach ((float x0, float x1) in ((float, float)[])[(-far, 0), (w, w + far)])
        {
            uint first = (uint)positions.Count;
            positions.AddRange([new(x0, Plan.Water, Plan.Canal.Low.Z), new(x0, Plan.Water, Plan.Canal.High.Z), new(x1, Plan.Water, Plan.Canal.High.Z), new(x1, Plan.Water, Plan.Canal.Low.Z)]);
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
        MeshResource mesh = Keep(engine.Graphics.CreateMeshResource(new(positions.ToArray(), positions.Select(_ => Vector3.UnitY).ToArray(), positions.Select(at => new Vector2(at.X, at.Z)).ToArray(),
            indices.ToArray(), new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, Water) })));
        return Keep(engine.Graphics.CreateMeshAppearance(mesh));
    }

    private Material Clear(float roughness, float alpha, bool bothSides, MaterialWater water) =>
        Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(1, 1, 1, alpha), default(RenderResourceReference), roughness, White, Vector3.Zero, 0,
            bothSides, MaterialAlphaMode.Blend, 0) with { NormalMap = water.RippleTexture, NormalScale = Ripples, Water = water }));

    private Material Thing(string picture, int colour) => Surface(picture, colour, 1, 0.85f, 0);

    private Material Surface(string picture, int colour, float scale, float roughness, float metalness) =>
        Keep(engine.Graphics.CreateMaterial(new MaterialRequest(Color.FromSrgbHex(colour), Picture(picture), roughness, White, Vector3.Zero, 0, false) with { Metalness = metalness, TextureScale = new(scale) }));

    private Material Glow(int colour, float strength)
    {
        Color of = Color.FromSrgbHex(colour);
        return Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0, 0, 0, 1), default(RenderResourceReference), 1, White, new(of.R, of.G, of.B), strength, false)));
    }

    private RenderResource Data(string name) => Keep(engine.Graphics.OpenResource(new(name + ".png", TextureFilter.Linear, TextureWrap.Repeat, TextureColorSpace.Linear)).Handle);

    private Appearance Primitive(PrimitiveGeometry shape, int colour) => Keep(engine.Graphics.CreatePrimitive(new(shape, false, Color.FromSrgbHex(colour))));

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
