using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.VegetationTiles;

namespace CsharpForest;

/// <summary>How the forest's trees are drawn over the distance.</summary>
public enum Detail
{
    /// <summary>
    /// Their own meshes at every distance, what the others are judged against; of a set too heavy for that, as far as
    /// <see cref="Lightness.OwnMetres"/>, then cards.
    /// </summary>
    Meshes,
    /// <summary>Their own meshes, then from a distance the nearest baked view on a card.</summary>
    NearestView,
    /// <summary>By size on screen: own mesh, a lighter one, then cards that turn smoothly.</summary>
    Sizes,
}

/// <summary>What the trees cast shadows as.</summary>
public enum Casting { None, AsDrawn, BySize }

/// <summary>
/// The woods: one field of tiles about the camera, a layer for each species, its trees the land's.
/// </summary>
internal sealed class Forest : IDisposable
{
    private const double TileMetres = 128;
    private const uint TileCells = 32, MaximumCopies = 1_000_000;
    private const float DefaultReach = 2_500, FadeShare = .12f;
    private const double DefaultSpacing = 6.5;
    internal const float ViewHeight = 1080;
    private const float NearestViewMetres = 120, NearestViewBand = 10;
    private static readonly VegetationCards NearestView = new(8, 64, 0, false, false);
    // Casters: the opaque mesh while the tree covers more of the shadow map than this, then cards.
    private const float AnyTexels = 1_000_000;
    private static readonly Vector3 TintLow = new(.82f, .86f, .8f), TintHigh = new(1.12f, 1.08f, 1);

    private readonly IEngineContext engine;
    private readonly Species[] species;
    private readonly VegetationField field;
    private VegetationStreamer streamer;

    internal Forest(IEngineContext engine, Species[] species, Lightness light, Camera camera)
    {
        (this.engine, this.species) = (engine, species);
        (ShadowCardTexels, OwnMetres) = (light.ShadowCardTexels, light.OwnMetres);
        (ClosePixels, MiddlePixels, CardPixels, FarPixels, Card) = (light.ClosePixels, light.MiddlePixels, light.CardPixels, light.FarPixels, light.Card);
        field = engine.Vegetation.Create(new VegetationFieldCreateRequest(default, TileMetres, TileCells, VegetationFocus.Following(camera)));
        streamer = new(engine.Vegetation, field, new Woods(Spacing));
        Grow();
    }

    internal double Spacing { get; private set; } = DefaultSpacing;
    internal float Reach { get; private set; } = DefaultReach;
    internal Detail Detail { get; private set; } = Detail.Sizes;
    internal Casting Casting { get; private set; } = Casting.BySize;
    internal VegetationCards Card { get; private set; }
    internal float OwnMetres { get; }
    internal float ClosePixels { get; private set; }
    internal float ShadowCardTexels { get; private set; }
    internal float MiddlePixels { get; private set; }
    internal float CardPixels { get; private set; }
    internal float FarPixels { get; private set; }

    internal void Update() => streamer.Update();
    internal VegetationReadout Read() => engine.Vegetation.Read(field);
    internal void Show(bool shown) => engine.Vegetation.SetVisible(new(field, shown));

    internal void Draw(Detail detail)
    {
        Detail = detail;
        Grow();
    }

    internal void Cast(Casting casting, float cardTexels)
    {
        (Casting, ShadowCardTexels) = (casting, cardTexels);
        Grow();
    }

    internal void Size(float close, float middle, float card, float far, VegetationCards cards)
    {
        (ClosePixels, MiddlePixels, CardPixels, FarPixels, Card) = (close, middle, card, far, cards);
        Grow();
    }

    /// <summary>Plants the woods again, a tree at most every <paramref name="spacing"/> metres, out to a reach.</summary>
    internal void Plant(double spacing, float reach)
    {
        Reach = reach;
        if (spacing != Spacing)
        {
            Spacing = spacing;
            streamer.Dispose();
            streamer = new(engine.Vegetation, field, new Woods(spacing));
            double everywhere = 1e6;
            engine.Vegetation.Invalidate(new(field, -everywhere, -everywhere, everywhere, everywhere));
        }

        Grow();
    }

    /// <summary>Takes away the trees with their feet within <paramref name="radius"/> metres of a place, for good.</summary>
    internal List<(Species Species, VegetationCopy Tree)> Fell(double x, double z, double radius)
    {
        List<(Species, VegetationCopy)> felled = [];
        foreach (Species kind in species)
            foreach (VegetationCopy tree in engine.Vegetation.RemoveCopies(new(field, kind.Key, x, z, radius)).Span)
                felled.Add((kind, tree));
        return felled;
    }

    /// <summary>Lets what was felled about a place grow again; how many fellings that undid.</summary>
    internal uint Restore(double x, double z, double radius) =>
        (uint)species.Sum(kind => engine.Vegetation.RestoreCopies(new(field, kind.Key, x, z, radius)).Restored);

    private void Grow()
    {
        foreach (Species kind in species)
        {
            engine.Vegetation.SetLayer(new VegetationLayerRequest(field, kind.Key, kind.Own, default(OptionalMaterial), 0, Reach) with
            {
                Fade = Reach * FadeShare,
                TintLow = TintLow,
                TintHigh = TintHigh,
                MaximumInstances = MaximumCopies,
                CastsShadows = Casting != Casting.None,
            });
            VegetationLod[] levels = Detail switch
            {
                Detail.Sizes when ClosePixels > 0 =>
                [
                    VegetationLod.MeshAt(kind.Close, VegetationLod.Shown(ClosePixels, ViewHeight)),
                    VegetationLod.MeshAt(kind.Middle, VegetationLod.Shown(MiddlePixels, ViewHeight)),
                    VegetationLod.ImpostorAt(kind.Own, VegetationLod.Shown(CardPixels, ViewHeight), Card),
                ],
                Detail.Sizes =>
                [
                    VegetationLod.MeshAt(kind.Middle, VegetationLod.Shown(MiddlePixels, ViewHeight)),
                    VegetationLod.ImpostorAt(kind.Own, VegetationLod.Shown(CardPixels, ViewHeight), Card),
                    VegetationLod.ImpostorAt(kind.Own, VegetationLod.Shown(FarPixels, ViewHeight), VegetationCards.Far),
                ],
                Detail.NearestView => [VegetationLod.ImpostorOf(kind.Own, MathF.Min(NearestViewMetres, OwnMetres), NearestView)],
                Detail.Meshes when OwnMetres < Reach => [VegetationLod.ImpostorOf(kind.Own, OwnMetres, Card)],
                _ => [],
            };
            VegetationCaster[] casters = Casting == Casting.BySize
                ?
                [
                    VegetationCaster.Mesh(kind.Shadow, AnyTexels) with { Material = kind.ShadowPaint },
                    VegetationCaster.ImpostorOf(kind.Own, ShadowCardTexels, VegetationCards.Far),
                ]
                : [];
            engine.Vegetation.SetLayerDetail(new VegetationLayerDetailRequest(field, kind.Key, levels, NearestViewBand) with { Casters = casters });
        }
    }

    public void Dispose()
    {
        streamer.Dispose();
        field.Dispose();
    }
}

/// <summary>
/// The species side by side on a level plot, each row one species drawn every way there is, all at the
/// same distance whatever its size: its own mesh, the lighter one, then cards.
/// </summary>
internal sealed class Plot : IDisposable
{
    private const double Spacing = 26;
    private const double TileMetres = 256;
    private const uint TileCells = 32, KeysPerSpecies = 16, Kinds = 4;
    private const float Reach = 2_000, FromHere = .01f, NoBand = 0;
    internal static readonly string[] Ways = ["own mesh", "lighter mesh", "near cards", "standard cards", "far cards", "nearest view"];
    private static readonly VegetationCards NearestView = new(8, 64, 0, false, false);

    private readonly VegetationField field;
    private readonly VegetationStreamer streamer;

    internal Plot(IEngineContext engine, Species[] species)
    {
        field = engine.Vegetation.Create(new VegetationFieldCreateRequest(default, TileMetres, TileCells,
            VegetationFocus.At(Land.PlotX, 0, Land.PlotZ)));
        foreach (Species kind in species)
            for (uint way = 0; way < Ways.Length; way++)
            {
                uint key = Key(kind, way);
                engine.Vegetation.SetLayer(new VegetationLayerRequest(field, key, way == 1 ? kind.Middle : kind.Own, default(OptionalMaterial), 0, Reach)
                    with { CastsShadows = true });
                VegetationCards cards = way switch
                {
                    2 => VegetationCards.Near,
                    3 => VegetationCards.Standard,
                    4 => VegetationCards.Far,
                    5 => NearestView,
                    _ => VegetationCards.None,
                };
                if (cards != VegetationCards.None)
                    engine.Vegetation.SetLayerDetail(new(field, key, new[] { VegetationLod.ImpostorOf(kind.Own, FromHere, cards) }, NoBand));
            }

        streamer = new(engine.Vegetation, field, new Rows(species));
    }

    internal void Update() => streamer.Update();
    /// <summary>Where a species (0 to 3) stands drawn one way (0 to 5), in metres aside of the plot's middle.</summary>
    internal static Vector3 At(double species, double way) =>
        new((float)((way - ((Ways.Length - 1) / 2.0)) * Spacing), 0, (float)((species - ((Kinds - 1) / 2.0)) * Spacing));

    private static uint Key(Species species, uint way) => (species.Key * KeysPerSpecies) + way;

    public void Dispose()
    {
        streamer.Dispose();
        field.Dispose();
    }

    private sealed class Rows(Species[] species) : IVegetationSampler
    {
        public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
        {
            for (int j = -1; j <= (int)tile.TileCells + 1; j++)
            for (int i = -1; i <= (int)tile.TileCells + 1; i++)
                samples.SetHeight(i, j, (float)Land.Height(tile.SampleX(i), tile.SampleZ(j)));
            double size = tile.TileCells * tile.CellSize;
            for (int row = 0; row < species.Length; row++)
            for (uint way = 0; way < Ways.Length; way++)
            {
                Vector3 at = At(row, way);
                double x = Land.PlotX + at.X - tile.OriginX, z = Land.PlotZ + at.Z - tile.OriginZ;
                if (x < 0 || x >= size || z < 0 || z >= size) continue;
                Vector3 foot = new((float)x, (float)Land.Height(x + tile.OriginX, z + tile.OriginZ) - Woods.Sink, (float)z);
                samples.Records.Add(new(Key(species[row], way), foot, 0, 1));
            }
        }
    }
}

/// <summary>Felled trees: each turns about its foot, away from who felled it, until it lies on the ground.</summary>
internal sealed class Falling(IEngineContext engine)
{
    private const ulong FirstId = 10_000;
    private const int MostHeld = 64;
    private const float Gravity = 9.81f, StartTurn = .02f, StartSpeed = .06f, Bounce = .12f, RestSpeed = .05f;
    private readonly Dictionary<ulong, Trunk> trunks = [];
    private ulong next = FirstId;

    private sealed class Trunk
    {
        internal required Species Species;
        internal required VegetationCopy Tree;
        internal required Vector3 Axis;
        internal required float Lies;
        internal float Turn = StartTurn, Speed = StartSpeed;
    }

    internal void Fell(Species species, VegetationCopy tree, Vector2 away)
    {
        if (trunks.Count >= MostHeld) return;
        away = away.LengthSquared() > 0 ? Vector2.Normalize(away) : Vector2.UnitY;
        double reach = species.Reach * tree.Scale;
        double rise = Land.Height(tree.X + (away.X * reach), tree.Z + (away.Y * reach)) - tree.Y;
        trunks[next++] = new()
        {
            Species = species,
            Tree = tree,
            Axis = new(away.Y, 0, -away.X),
            Lies = (MathF.PI / 2) - (float)Math.Atan2(rise, reach),
        };
    }

    internal void Step(float seconds)
    {
        if (trunks.Count == 0) return;
        List<AppearanceFact> facts = [];
        foreach ((ulong id, Trunk trunk) in trunks)
        {
            trunk.Speed += 1.5f * Gravity / (trunk.Species.Reach * trunk.Tree.Scale) * MathF.Sin(trunk.Turn) * seconds;
            trunk.Turn += trunk.Speed * seconds;
            if (trunk.Turn >= trunk.Lies)
            {
                trunk.Turn = trunk.Lies;
                trunk.Speed = trunk.Speed > RestSpeed ? -trunk.Speed * Bounce : 0;
            }

            Quaternion turn = Quaternion.CreateFromAxisAngle(trunk.Axis, trunk.Turn) * trunk.Tree.Rotation;
            facts.Add(new(id, false, 0, new Transform(new((float)trunk.Tree.X, (float)trunk.Tree.Y, (float)trunk.Tree.Z), turn,
                new(trunk.Tree.Scale)), trunk.Species.Own, true, RenderLayer.Scene));
        }

        engine.Graphics.PublishChanges(new(facts.ToArray(), ReadOnlyMemory<ulong>.Empty, ReadOnlyMemory<MeshJointAttachment>.Empty));
    }

    internal void Clear()
    {
        engine.Graphics.PublishChanges(new(ReadOnlyMemory<AppearanceFact>.Empty, trunks.Keys.ToArray(), ReadOnlyMemory<MeshJointAttachment>.Empty));
        trunks.Clear();
    }
}
