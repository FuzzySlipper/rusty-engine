using System.Numerics;
using CsharpForest;
using CsharpVoyage;
using Rusty.Engine;
using Rusty.Engine.VegetationTiles;

namespace CsharpCoastline;

/// <summary>
/// The woods and the stripped trees at the top of the beach: one field about the camera, a layer for each
/// species, whose trunks stand in the way of whoever walks and whatever rolls.
/// </summary>
internal sealed class Woodland : IDisposable
{
    private const double TileMetres = 128;
    private const uint TileCells = 32, MaximumCopies = 1_000_000;
    private const float Reach = 2_400, FadeShare = 0.12f, Spacing = 6, ViewHeight = 1080, NoBand = 10;
    private const float MiddlePixels = 420, CardPixels = 130, FarPixels = 40;
    private const float AnyTexels = 1_000_000, CardTexels = 48;
    private const float TrunkRadius = 0.32f, TrunkHeight = 6, TrunkReach = 60;
    private static readonly Vector3 TintLow = new(0.82f, 0.86f, 0.8f), TintHigh = new(1.12f, 1.08f, 1);

    private readonly IEngineContext engine;
    private readonly Species[] species;
    private readonly VegetationField field;
    private readonly VegetationStreamer streamer;

    internal Woodland(IEngineContext engine, SpatialSession session, Camera camera)
    {
        this.engine = engine;
        species = Species.All(engine);
        Snag = new(engine.Graphics);
        field = engine.Vegetation.Create(new VegetationFieldCreateRequest(session, TileMetres, TileCells, VegetationFocus.Following(camera)));
        streamer = new(engine.Vegetation, field, new Woods(Spacing));
        foreach (Species kind in species)
        {
            engine.Vegetation.SetLayer(Layer(kind.Key, kind.Own) with { TintLow = TintLow, TintHigh = TintHigh, ColliderRadius = kind.Key == Land.Shrub ? 0 : TrunkRadius });
            VegetationLod[] levels =
            [
                VegetationLod.MeshAt(kind.Middle, VegetationLod.Shown(MiddlePixels, ViewHeight)),
                VegetationLod.ImpostorAt(kind.Own, VegetationLod.Shown(CardPixels, ViewHeight), VegetationCards.Standard),
                VegetationLod.ImpostorAt(kind.Own, VegetationLod.Shown(FarPixels, ViewHeight), VegetationCards.Far),
            ];
            VegetationCaster[] casters =
            [
                VegetationCaster.Mesh(kind.Shadow, AnyTexels) with { Material = kind.ShadowPaint },
                VegetationCaster.ImpostorOf(kind.Own, CardTexels, VegetationCards.Far),
            ];
            engine.Vegetation.SetLayerDetail(new VegetationLayerDetailRequest(field, kind.Key, levels, NoBand) with { Casters = casters });
        }
        engine.Vegetation.SetLayer(Layer(Land.Snag, Snag.Look) with { TintLow = Vector3.One, TintHigh = Vector3.One, ColliderRadius = SnagLook.FootRadius });
    }

    internal SnagLook Snag { get; }

    internal void Update() => streamer.Update();
    internal VegetationReadout Read() => engine.Vegetation.Read(field);
    internal void Show(bool shown) => engine.Vegetation.SetVisible(new(field, shown));

    /// <summary>Takes away the tree with its foot nearest a place, within a radius, and says what it was.</summary>
    internal (Appearance Look, Bole Bole, VegetationCopy Tree)? Fell(Vector2 place, float radius)
    {
        const double Foot = 0.05;
        Standing nearest = Land.Trees(place.X - radius, place.Y - radius, 2 * radius, Spacing)
            .Where(tree => tree.Species != Land.Shrub && !felled.Contains((tree.X, tree.Z)))
            .OrderBy(tree => Vector2.DistanceSquared(new(tree.X, tree.Z), place)).FirstOrDefault();
        if (nearest.Species == 0) return null;
        ReadOnlySpan<VegetationCopy> trees = engine.Vegetation.RemoveCopies(new(field, nearest.Species, nearest.X, nearest.Z, Foot)).Span;
        if (trees.Length == 0) return null;
        felled.Add((nearest.X, nearest.Z));
        return nearest.Species == Land.Snag ? (Snag.Look, Bole.Snag, trees[0]) : (species.First(kind => kind.Key == nearest.Species).Own, Bole.Of(nearest.Species), trees[0]);
    }

    /// <summary>Everything felled stands again.</summary>
    internal void Restore()
    {
        const double Everywhere = 1e6;
        felled.Clear();
        foreach (uint key in species.Select(kind => kind.Key).Append(Land.Snag)) engine.Vegetation.RestoreCopies(new(field, key, 0, 0, Everywhere));
    }

    private readonly HashSet<(float X, float Z)> felled = [];

    private VegetationLayerRequest Layer(uint key, Appearance look) => new VegetationLayerRequest(field, key, look, default(OptionalMaterial), 0, Reach) with
    {
        Fade = Reach * FadeShare,
        MaximumInstances = MaximumCopies,
        CastsShadows = true,
        ColliderHeight = TrunkHeight,
        ColliderReach = TrunkReach,
    };

    public void Dispose()
    {
        streamer.Dispose();
        field.Dispose();
    }
}

/// <summary>A pine the storms have stripped: a grey trunk with the stubs of its boughs, broken off at the top.</summary>
internal sealed class SnagLook
{
    internal const float Height = 13, FootRadius = 0.34f, TopRadius = 0.13f;
    private const float StubFoot = 0.055f, StubTip = 0.022f;
    private const int Sides = 14, Rings = 16, StubCount = 13;
    private const float BarkRoughness = 0.9f, BarkRepeats = 2, Wobble = 0.05f;

    internal Appearance Look { get; }
    /// <summary>The trunk once its stubs have snapped off.</summary>
    internal Appearance Bare { get; }
    /// <summary>A stub by itself, a metre long about its middle, its thick end below.</summary>
    internal Appearance Stick { get; }

    /// <summary>What is left of its boughs: each from the middle of the trunk out to where it broke off.</summary>
    internal static readonly Limb[] Stubs = Enumerable.Range(0, StubCount).Select(stub =>
    {
        float up = 0.24f + 0.72f * stub / StubCount, turn = stub * 2.4f, reach = 0.35f + 0.55f * MathF.Abs(MathF.Sin(stub * 5.1f));
        Vector3 out_ = new(MathF.Sin(turn), 0.28f, MathF.Cos(turn)), from = new(0, up * Height, 0);
        return new Limb(from, from + out_ * (float.Lerp(FootRadius, TopRadius, up) + reach) + Vector3.UnitY * 0.06f, StubTip);
    }).ToArray();

    internal SnagLook(IGraphicsService graphics)
    {
        Color white = new(1, 1, 1, 1);
        RenderResource Bark(string file, TextureColorSpace space) =>
            graphics.OpenResource(new RenderResourceRequest(file, TextureFilter.Linear, TextureWrap.Repeat) with { ColorSpace = space }).Handle;
        Material bark = graphics.CreateMaterial(new MaterialRequest(Color.FromSrgb(0.92f, 0.90f, 0.86f), Bark("pine-bark.png", TextureColorSpace.Srgb), BarkRoughness, white, Vector3.Zero, 0, false)
            with { NormalMap = Bark("pine-bark-normal.png", TextureColorSpace.Linear), NormalScale = 1 });
        Vector3[] trunk = Enumerable.Range(0, Rings + 1).Select(ring =>
        {
            float up = ring / (float)Rings;
            return new Vector3(Wobble * MathF.Sin(up * 9), up * Height, Wobble * MathF.Cos(up * 7) - Wobble);
        }).ToArray();
        Appearance Of(Tubes tubes) => graphics.CreateMeshAppearance(graphics.CreateMeshResource(tubes.Mesh(bark)));
        Tubes whole = new(), bare = new(), stick = new();
        foreach (Tubes tubes in (Tubes[])[whole, bare]) tubes.Add(trunk, up => float.Lerp(FootRadius, TopRadius, up), Sides, BarkRepeats);
        foreach (Limb stub in Stubs)
            whole.Add([stub.From, Vector3.Lerp(stub.From, stub.To, 0.6f) - Vector3.UnitY * 0.03f, stub.To], along => float.Lerp(StubFoot, StubTip, along), 7, 1);
        stick.Add([Vector3.UnitY * -0.5f, Vector3.Zero, Vector3.UnitY * 0.5f], along => float.Lerp(StubFoot, StubTip, along), 7, 1);
        (Look, Bare, Stick) = (Of(whole), Of(bare), Of(stick));
    }
}

/// <summary>A bough, or what is left of one, in metres from the foot of its tree.</summary>
internal readonly record struct Limb(Vector3 From, Vector3 To, float Radius);

/// <summary>Round limbs along lines, closed at their ends.</summary>
internal sealed class Tubes
{
    private readonly List<Vector3> positions = [], normals = [];
    private readonly List<Vector2> uvs = [];
    private readonly List<uint> indices = [];

    internal void Add(Vector3[] line, Func<float, float> radius, int sides, float repeats)
    {
        uint first = (uint)positions.Count;
        Vector3 side = Vector3.Normalize(Vector3.Cross(line[1] - line[0], new(0.31f, 0.2f, 0.93f)));
        float along = 0;
        for (int ring = 0; ring < line.Length; ring++)
        {
            Vector3 ahead = Vector3.Normalize(line[Math.Min(ring + 1, line.Length - 1)] - line[Math.Max(ring - 1, 0)]);
            side = Vector3.Normalize(side - ahead * Vector3.Dot(side, ahead));
            Vector3 other = Vector3.Cross(ahead, side);
            if (ring > 0) along += Vector3.Distance(line[ring], line[ring - 1]);
            for (int step = 0; step <= sides; step++)
            {
                (float sin, float cos) = MathF.SinCos(MathF.Tau * step / sides);
                Vector3 out_ = side * cos + other * sin;
                positions.Add(line[ring] + out_ * radius(ring / (float)(line.Length - 1)));
                normals.Add(out_);
                uvs.Add(new(repeats * step / sides, along * 0.5f));
            }
        }
        uint row = (uint)sides + 1;
        for (uint ring = 0; ring < line.Length - 1; ring++)
        for (uint step = 0; step < sides; step++)
        {
            uint at = first + ring * row + step;
            indices.AddRange([at, at + 1, at + row + 1, at, at + row + 1, at + row]);
        }
        Cap(line[0], Vector3.Normalize(line[0] - line[1]), first, sides, repeats, false);
        Cap(line[^1], Vector3.Normalize(line[^1] - line[^2]), first + ((uint)line.Length - 1) * row, sides, repeats, true);
    }

    private void Cap(Vector3 middle, Vector3 out_, uint rim, int sides, float repeats, bool top)
    {
        uint centre = (uint)positions.Count;
        positions.Add(middle);
        normals.Add(out_);
        uvs.Add(new(repeats / 2, 0));
        for (int step = 0; step <= sides; step++)
        {
            positions.Add(positions[(int)rim + step]);
            normals.Add(out_);
            (float sin, float cos) = MathF.SinCos(MathF.Tau * step / sides);
            uvs.Add(new(0.5f + 0.2f * cos, 0.5f + 0.2f * sin));
        }
        for (uint step = 0; step < sides; step++)
            indices.AddRange(top ? [centre, centre + 1 + step, centre + 2 + step] : [centre, centre + 2 + step, centre + 1 + step]);
    }

    internal MeshResourceCreateRequest Mesh(Material material) => new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), indices.ToArray(),
        new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) });
}
