using System.Numerics;
using CsharpForest;
using Rusty.Engine;
using Rusty.Engine.Heightfields;
using Rusty.Engine.VegetationTiles;

namespace CsharpFire;

/// <summary>
/// A dry field in the wind, evening. Its grass is ground the fire asks for; its trees are voxels of half a metre that are
/// there to burn and are not drawn. What burnt off is drawn as ash, and a tree whose crown is gone as its bare wood.
/// </summary>
internal sealed class Field : Play
{
    public const uint FirstTree = 100;
    private const uint GroundIndex = 0, Earth = 1, DryGrass = 2, GreenGrass = 3, Spilt = 4, Leaves = 5, Trunk = 6, Burnt = 7;
    private const uint MostTufts = 300_000;
    private const ulong Sun = 1, Sky = 2, FirstStump = 1000, FirstOil = 2000;
    private const float GrassReach = 130, TreeReach = 1_500, RedrawEvery = 0.2f, OilHalf = 0.7f;
    private const double WoodTile = 128;
    private static readonly Vector3 Blows = new(2.6f, 0, 0.4f);
    private static readonly HeightfieldRing[] Rings = [new(Land.Cell, 110), new(4, 400), new(32, 2_000)];

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Land land = new();
    private readonly SpatialSession session;
    private readonly Heightfield ground;
    private readonly VegetationField growth, wood;
    private readonly HeightfieldStreamer groundStreamer;
    private readonly VegetationStreamer growthStreamer, woodStreamer;
    private readonly Appearance[] bare;
    private readonly Appearance oil;
    private readonly Dictionary<VoxelAddress, int> crowns = [];
    private readonly int[] left = new int[Land.Trees.Length], whole = new int[Land.Trees.Length];
    private readonly HashSet<(int, int)> burntTiles = [];
    private readonly List<AppearanceFact> facts = [];
    private readonly List<VoxelEdit> edits = [];
    private readonly List<Vector3> smoulders = [];
    private float sinceDrawn;
    private int bared, across;

    public Field(IEngineContext engine, Camera camera)
    {
        this.engine = engine;
        Color white = new(1, 1, 1, 1);
        Keep(engine.Graphics.CreateLight(new(Sun, false, 0, new(LightKind.Directional, new(1, 0.66f, 0.4f), 2.6f, true, Vector3.Zero,
            Vector3.Normalize(new(-0.8f, -0.32f, -0.5f)), false, 0, 0, 0, 0, LightShadowIntent.Requested) { ShadowResolution = 2048 })));
        Keep(engine.Graphics.CreateLight(new(Sky, false, 0, LightDescriptor.Hemisphere(new(0.36f, 0.42f, 0.62f), new(0.2f, 0.16f, 0.12f), 0.9f))));
        engine.CameraView.SetSkyBackground(Keep(engine.Graphics.OpenResource(new("dusk.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle));
        engine.CameraView.SetFog(new(FogMode.ExponentialSquared, new(0.5f, 0.36f, 0.3f, 1), 0, 0, 0.0022f));
        engine.CameraView.SetWind(new(new(Blows.X, Blows.Z), 0.9f, 0.5f));

        session = engine.Spatial.CreateSession(new(Land.Cell, Land.Tile, VoxelSurfaceMode.GreedyCubes));
        Plant();
        Material earth = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(white, default, 0.95f, white, Vector3.Zero, 0, false)));
        ground = Keep(engine.Heightfield.Create(new HeightfieldCreateRequest(Land.Tile, Rings, new HeightfieldMaterial[] { new(GroundIndex, earth) },
            RenderLayer.Scene, Vector3.Zero, 1, HeightfieldFocus.Following(camera)) with { Water = Brook(white) }));
        groundStreamer = Keep(new HeightfieldStreamer(engine.Heightfield, ground, new DrawnLand(land), 24));
        growth = Keep(engine.Vegetation.Create(new VegetationFieldCreateRequest(default, Land.Tile * Land.Cell, Land.Tile, VegetationFocus.Following(camera))));
        growthStreamer = Keep(new VegetationStreamer(engine.Vegetation, growth, new Growth(land), null, 32));
        Grow(white);
        // The trees are seen from far off. In the grass's field of small tiles they would have it hold every tile as far as that,
        // and choose among all of them again each time a tile burns.
        wood = Keep(engine.Vegetation.Create(new VegetationFieldCreateRequest(default, WoodTile, Land.Tile, VegetationFocus.Following(camera))));
        woodStreamer = Keep(new VegetationStreamer(engine.Vegetation, wood, new Wood(), null, 32));
        Species[] species = Species.All(engine);
        foreach (Species kind in species)
            engine.Vegetation.SetLayer(new VegetationLayerRequest(wood, FirstTree + kind.Key, kind.Own, default(OptionalMaterial), 0, TreeReach) with { CastsShadows = true });
        Material charred = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(0.05f, 0.045f, 0.04f, 1), default, 0.95f, white, Vector3.Zero, 0, false)));
        bare = [.. species.Select(kind => kind.Bare(engine, charred))];
        oil = Keep(engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Sphere, false, new Color(0.01f, 0.008f, 0.012f, 1))));

        Fire = engine.Fire.Create(new FireCreateRequest(session) with { OpenGround = true });
        engine.Fire.SetMatters(Fire,
            FireMatters.Grass(DryGrass) with { Seconds = 9 }, FireMatters.Oil(Spilt),
            FireMatters.Grass(GreenGrass) with { Skin = 900, Sustains = 0.4f, Creeps = 0, Holds = 2 },
            FireMatters.Grass(Leaves) with { Skin = 260, Seconds = 18, Creeps = 0.02f, Smoke = 8 },
            FireMatters.Timber(Trunk, Burnt) with { Remains = FireRemains.Same });
        engine.Fire.SetWeather(Fire, Blows);
    }

    public override Fire Fire { get; }
    public override VoxelPlace? Place => null;

    public override IReadOnlyDictionary<string, (Vector3 Eye, Vector3 Target)> Views { get; } = new Dictionary<string, (Vector3, Vector3)>
    {
        ["wide"] = (Land.On(30, 48, 14), Land.On(10, -6)),
        ["path"] = (Land.On(23, 14, 2.2f), Land.On(12, -4, 0.5f)),
        ["front"] = (Land.On(2, -26, 3), Land.On(0, 0, 0.5f)),
        ["trees"] = (Land.On(52, 24, 6), Land.On(38, -8, 3)),
    };

    public override IReadOnlyList<Cue> Show =>
    [
        new(1, () => engine.Fire.SetTorch(Fire, Match, Land.On(-26, -2, 0.1f), TorchWatts)),
        new(4, () => engine.Fire.RemoveTorch(Fire, Match)),
        // Once the path has stopped it, a trail of oil across.
        new(95, () => { for (float x = -4; x <= 5; x += OilHalf) Pour(Land.On(Land.PathAt(-3) + x, -3)); }),
        new(98, () => engine.Fire.SetTorch(Fire, Match, Land.On(Land.PathAt(-3) - 3.5f, -3, 0.1f), TorchWatts)),
        new(101, () => engine.Fire.RemoveTorch(Fire, Match)),
    ];

    public override void Step(float seconds)
    {
        foreach (FireTile tile in engine.Fire.ReadWanted(Fire).ToArray()) Give(tile);
        Follow();
        sinceDrawn += seconds;
    }

    public override void Update()
    {
        if (sinceDrawn >= RedrawEvery)
        {
            // Every tile of the ground is one of the fire's, and only those that lost grass are made again.
            const double inside = 0.01, side = Land.Tile * Land.Cell;
            foreach ((int x, int z) in burntTiles)
            {
                engine.Heightfield.Invalidate(new(ground, x * side + inside, z * side + inside, (x + 1) * side - inside, (z + 1) * side - inside));
                engine.Vegetation.Invalidate(new(growth, x * side + inside, z * side + inside, (x + 1) * side - inside, (z + 1) * side - inside));
            }
            burntTiles.Clear();
            sinceDrawn = 0;
        }
        groundStreamer.Update();
        growthStreamer.Update();
        woodStreamer.Update();
        engine.Graphics.PublishSnapshot(facts.ToArray());
    }

    public override void Gather(List<Burning> burning)
    {
        foreach (FireSpot spot in engine.Fire.ReadBurning(Fire).Span) burning.Add(new(spot.Position, spot.Watts));
    }

    public override IEnumerable<Vector3> Smoulder() => smoulders;

    public override Vector3? Aim(Vector3 from, Vector3 along)
    {
        for (float far = 0.5f; far < 60; far += 0.25f)
            if ((from + along * far) is { } at && at.Y < Land.Height(at.X, at.Z) + 0.1f) return Land.On(at.X, at.Z, 0.1f);
        return null;
    }

    public override void Splash(Vector3 at) => engine.Fire.Wet(Fire, at, new(1.5f, 1, 1.5f), 2);

    public override void Pour(Vector3 at)
    {
        engine.Fire.Cover(Fire, at, new(OilHalf / 2, 1, OilHalf / 2), Spilt);
        facts.Add(Thing(FirstOil + (ulong)facts.Count, oil, new(at with { Y = Land.Height(at.X, at.Z) + 0.02f }, Quaternion.Identity, new(OilHalf * 1.5f, 0.02f, OilHalf * 1.5f))));
    }

    public override string Inspect() => $"field: {bared * Land.Cell * Land.Cell:F0} m2 burnt off, {across * Land.Cell * Land.Cell:F0} of it across the track, {left.Where((now, at) => now < 0).Count()} of {left.Length} trees gone";

    public override void Dispose()
    {
        engine.Graphics.PublishSnapshot([]);
        engine.CameraView.ClearSkyBackground(default);
        engine.CameraView.SetWind(default);
        engine.CameraView.SetFog(default);
        Fire.Dispose();
        for (int at = owned.Count - 1; at >= 0; at--) owned[at].Dispose();
        session.Dispose();
    }

    private void Give(FireTile tile)
    {
        float[] heights = new float[Land.Tile * Land.Tile];
        uint[] covers = new uint[heights.Length];
        for (int j = 0; j < Land.Tile; j++)
            for (int i = 0; i < Land.Tile; i++)
            {
                float x = (tile.X * Land.Tile + i + 0.5f) * Land.Cell, z = (tile.Z * Land.Tile + j + 0.5f) * Land.Cell;
                heights[j * Land.Tile + i] = Land.Height(x, z);
                covers[j * Land.Tile + i] = land.At(x, z) switch { Grows.Dry => DryGrass, Grows.Green => GreenGrass, _ => FireConvenience.Bare };
            }
        engine.Fire.SetGround(new(Fire, tile, heights, new[] { Earth }, covers));
    }

    private void Follow()
    {
        ReadOnlyMemory<FireChange> changes = engine.Fire.ReadChanges(Fire);
        edits.Clear();
        smoulders.Clear();
        changes.AddEdits(edits);
        foreach (FireChange change in changes.Span)
        {
            if (change.Ground && change.Event == FireEvent.Bared)
            {
                (float x, float z) = ((change.Address.X + 0.5f) * Land.Cell, (change.Address.Z + 0.5f) * Land.Cell);
                land.Burn(x, z);
                if ((bared & 1) == 0) smoulders.Add(Land.On(x, z, 0.03f));
                bared++;
                if (x > Land.PathAt(z)) across++;
                burntTiles.Add(((int)Math.Floor(change.Address.X / (double)Land.Tile), (int)Math.Floor(change.Address.Z / (double)Land.Tile)));
            }
            else if (change.Event == FireEvent.Burnt && crowns.Remove(change.Address, out int tree) && left[tree] > 0 && --left[tree] < whole[tree] / 2) Strip(tree);
        }
        if (edits.Count > 0) engine.Voxel.ApplyEdits(new(session, edits.ToArray()));
    }

    /// <summary>Half its crown is gone: what stands there now is black wood.</summary>
    private void Strip(int index)
    {
        left[index] = -1;
        Tree tree = Land.Trees[index];
        engine.Vegetation.RemoveCopies(new(wood, FirstTree + tree.Species, tree.X, tree.Z, 0.3));
        facts.Add(Thing(FirstStump + (ulong)index, bare[tree.Species - 1],
            new(Land.On(tree.X, tree.Z, -0.1f), Quaternion.CreateFromAxisAngle(Vector3.UnitY, tree.Yaw), new(tree.Scale))));
    }

    /// <summary>Stands the trees in the session as what of them can burn: a trunk, and a crown with gaps in it.</summary>
    private void Plant()
    {
        const float dense = 0.55f;
        Dictionary<VoxelAddress, uint> voxels = [];
        for (int index = 0; index < Land.Trees.Length; index++)
        {
            Tree tree = Land.Trees[index];
            Vector3 foot = Land.On(tree.X, tree.Z), middle = foot + new Vector3(0, tree.Trunk, 0);
            int reach = (int)MathF.Ceiling(tree.Crown / Land.Cell) + 1;
            VoxelAddress centre = Address(middle);
            for (int z = -reach; z <= reach; z++)
                for (int y = -reach; y <= reach; y++)
                    for (int x = -reach; x <= reach; x++)
                    {
                        VoxelAddress at = new(centre.X + x, centre.Y + y, centre.Z + z);
                        Vector3 point = new Vector3(at.X + 0.5f, at.Y + 0.5f, at.Z + 0.5f) * Land.Cell;
                        bool grows = 0.5f + 0.5f * Land.Unit((int)(at.X * 31 + at.Y * 17), (int)(at.Z * 13 - at.Y * 7)) < dense;
                        if (Vector3.Distance(point, middle) > tree.Crown || !grows || !voxels.TryAdd(at, Leaves)) continue;
                        crowns[at] = index;
                        whole[index]++;
                    }
            left[index] = whole[index];
            for (float up = 0.1f; up < tree.Trunk; up += Land.Cell)
            {
                VoxelAddress at = Address(foot + new Vector3(0, up + 0.3f, 0));
                voxels[at] = Trunk;
                if (crowns.Remove(at, out _)) { whole[index]--; left[index]--; }
            }
        }
        engine.Voxel.ApplyEdits(new(session, voxels.Select(voxel => new VoxelEdit(0, VoxelEditKind.Set, voxel.Key, voxel.Value)).ToArray()));
    }

    private Material Brook(Color white)
    {
        RenderResource Picture(string name) => Keep(engine.Graphics.OpenResource(new(name, TextureFilter.Linear, TextureWrap.Repeat, TextureColorSpace.Linear)).Handle);
        RenderResource ripples = Picture("ripples.png");
        return Keep(engine.Graphics.CreateMaterial(new MaterialRequest(new(1, 1, 1, 0.4f), default, 0.06f, white, Vector3.Zero, 0, true, MaterialAlphaMode.Blend, 0) with
        {
            NormalMap = ripples, NormalScale = 0.18f,
            Water = new(new(0.16f, 0.2f, 0.13f, 1), new(0.03f, 0.05f, 0.04f, 1), 0.6f, 0.08f, 0.7f, new(0.05f, 0.01f), new(0.08f, 0.02f), new(-0.02f, 0.03f), 2, Picture("foam.png"), ripples),
        }));
    }

    private void Grow(Color white)
    {
        RenderResource blades = Keep(engine.Graphics.OpenResource(new("blades.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle);
        Material leaf = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(white, blades, 0.9f, white, Vector3.Zero, 0, true, MaterialAlphaMode.Mask, 0.4f) with
        {
            WindBend = 0.12f, WindFlutter = 0.05f, Foliage = new(true, new(0.5f, 0.45f, 0.25f)),
        }));
        Appearance tall = Tuft(leaf, 0.75f, 0.62f, 4), low = Tuft(leaf, 0.5f, 0.14f, 3);
        void Layer(Grows on, Appearance look, float density, Vector3 from, Vector3 to, float reach) =>
            engine.Vegetation.SetLayer(new VegetationLayerRequest(growth, (uint)on, look, default(OptionalMaterial), density, reach) with
            {
                Grounds = VegetationLayerRequest.Ground((uint)on), Seed = 100 + (uint)on, Fade = reach * 0.3f, TintLow = from, TintHigh = to, ScaleMin = 0.7f, ScaleMax = 1.25f, Align = 0.4f, SlopeLimitDegrees = 60, MaximumInstances = MostTufts,
            });
        Layer(Grows.Dry, tall, 6, new(1, 0.74f, 0.34f), new(1.5f, 1.2f, 0.62f), GrassReach);
        Layer(Grows.Green, tall, 8, new(0.22f, 0.34f, 0.09f), new(0.4f, 0.58f, 0.17f), GrassReach);
        Layer(Grows.Ash, low, 4, new(0.02f, 0.02f, 0.02f), new(0.07f, 0.06f, 0.055f), 60);
    }

    /// <summary>A tuft of grass: cards that cross at its foot and lean out.</summary>
    private Appearance Tuft(Material leaf, float width, float height, int cards)
    {
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<Color> colours = [];
        List<uint> indices = [];
        for (int card = 0; card < cards; card++)
        {
            (float sin, float cos) = MathF.SinCos(card * MathF.PI / cards + 0.3f);
            Vector3 along = new Vector3(cos, 0, sin) * width / 2, lean = new Vector3(-sin, 0, cos) * height * 0.25f * (card % 2 == 0 ? 1 : -1);
            uint first = (uint)positions.Count;
            positions.AddRange([-along, along, along + lean + new Vector3(0, height, 0), -along + lean + new Vector3(0, height, 0)]);
            uvs.AddRange([new(0, 1), new(1, 1), new(1, 0), new(0, 0)]);
            for (int corner = 0; corner < 4; corner++)
            {
                normals.Add(Vector3.UnitY);
                float up = corner < 2 ? 0.45f : 1;
                colours.Add(new(up, up, up, 1));
            }
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
        MeshResource mesh = Keep(engine.Graphics.CreateMeshResource(new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), colours.ToArray(), indices.ToArray(),
            new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, leaf) })));
        return Keep(engine.Graphics.CreateMeshAppearance(mesh));
    }

    private static VoxelAddress Address(Vector3 at) =>
        new((long)MathF.Floor(at.X / Land.Cell), (long)MathF.Floor(at.Y / Land.Cell), (long)MathF.Floor(at.Z / Land.Cell));

    private static AppearanceFact Thing(ulong id, Appearance look, Transform at) => new(id, false, 0, at, look, true, RenderLayer.Scene);

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
