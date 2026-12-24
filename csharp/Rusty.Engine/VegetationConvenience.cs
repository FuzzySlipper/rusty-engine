using System;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct VegetationFieldCreateRequest
{
    /// <summary>
    /// A field over <paramref name="Session"/>'s world (<c>default</c>: the scene's own space) in
    /// square tiles of <paramref name="TileSize"/> metres sampled <paramref name="TileCells"/> cells a
    /// side, centred on <paramref name="Focus"/>, placing at most 64 tile layers a call. Use
    /// <c>with</c> to grow it in <see cref="RenderLayer.Backdrop"/> at an <c>Origin</c> and
    /// <c>Scale</c>, as a backdrop heightfield stands.
    /// </summary>
    public VegetationFieldCreateRequest(OptionalSpatialSession Session, double TileSize, uint TileCells, VegetationFocus Focus)
        : this(Session, TileSize, TileCells, 64, Focus)
    {
    }

    /// <summary>
    /// A field in the scene as above, placing at most <paramref name="PlacementsPerCall"/> tile
    /// layers at once on the Engine's workers.
    /// </summary>
    public VegetationFieldCreateRequest(
        OptionalSpatialSession Session,
        double TileSize,
        uint TileCells,
        uint PlacementsPerCall,
        VegetationFocus Focus)
        : this(Session, TileSize, TileCells, PlacementsPerCall, Focus, RenderLayer.Scene, Vector3.Zero, 1f)
    {
    }
}

public readonly partial record struct VegetationFocus
{
    /// <summary>Centre the tiles on where <paramref name="camera"/> stands, measured as each call finishes.</summary>
    public static VegetationFocus Following(Camera camera) => new(camera, 0, 0, 0);

    /// <summary>Centre the tiles on a point of the field, in its own units (world metres in the scene).</summary>
    public static VegetationFocus At(double x, double y, double z) => new(default, x, y, z);
}

public readonly partial record struct VegetationLayerRequest
{
    /// <summary>
    /// Grow <paramref name="Appearance"/> drawn with <paramref name="Material"/>,
    /// <paramref name="Density"/> copies per square metre on ground class 0, on tiles within
    /// <paramref name="Reach"/> metres of the focus: upright, full size and untinted on ground up
    /// to 35 degrees steep, shrinking away over the last quarter of the reach, however near,
    /// casting no shadows, colliding with nothing, at most 65,536 copies. Use <c>with</c> to vary the rest; a voxel scene
    /// scatter with the same key, seed and density grows the same spots, so its fade-out band can
    /// be this layer's <c>Near</c> and <c>NearFade</c>.
    /// </summary>
    public VegetationLayerRequest(VegetationField Field, uint Layer, Appearance Appearance, OptionalMaterial Material, float Density, float Reach)
        : this(Field, Layer, Appearance, Material, Density, 1, 35f, 0f, 1f, 1f, Vector3.One, Vector3.One, 0, Reach, Reach * 0.25f,
            0f, 0f, 65_536, false, 0f, 0f, 0f)
    {
    }

    /// <summary>The bit for ground class <paramref name="ground"/> (0 to 63), to combine into <c>Grounds</c>.</summary>
    public static ulong Ground(uint ground)
    {
        ArgumentOutOfRangeException.ThrowIfGreaterThan(ground, 63u);
        return 1UL << (int)ground;
    }
}

public readonly partial record struct VegetationTileRequest
{
    /// <summary>Height samples along the tile's side: its vertices and one more each side.</summary>
    public int HeightSide => (int)TileCells + 3;

    /// <summary>Ground classes and cover weights along the tile's side: its vertices.</summary>
    public int Side => (int)TileCells + 1;

    /// <summary>The world x of the tile's vertex column <paramref name="i"/> (−1 to <c>TileCells + 1</c>).</summary>
    public double SampleX(int i) => OriginX + (i * CellSize);

    /// <summary>The world z of the tile's vertex row <paramref name="j"/> (−1 to <c>TileCells + 1</c>).</summary>
    public double SampleZ(int j) => OriginZ + (j * CellSize);
}

public readonly partial record struct VegetationLod
{
    /// <summary>From <paramref name="start"/> metres, copies draw <paramref name="appearance"/> with its mesh's own materials.</summary>
    public static VegetationLod Mesh(Appearance appearance, float start) => new(appearance, default(OptionalMaterial), start, 0f, VegetationCards.None);

    /// <summary>
    /// Where a copy has shrunk to <paramref name="size"/> (<see cref="Shown"/>), it draws
    /// <paramref name="appearance"/> with its mesh's own materials.
    /// </summary>
    public static VegetationLod MeshAt(Appearance appearance, float size) => new(appearance, default(OptionalMaterial), 0f, size, VegetationCards.None);

    /// <summary>
    /// Where a copy has shrunk to <paramref name="size"/> (<see cref="Shown"/>), it draws as
    /// <paramref name="cards"/> of <paramref name="appearance"/> (with its mesh's own materials).
    /// </summary>
    public static VegetationLod ImpostorAt(Appearance appearance, float size, VegetationCards cards) =>
        new(appearance, default(OptionalMaterial), 0f, size, cards);

    /// <summary>
    /// The size at which a copy's reach from its foot (a tree's height) fills
    /// <paramref name="pixels"/> of a view <paramref name="viewHeight"/> pixels high.
    /// </summary>
    public static float Shown(float pixels, float viewHeight) => pixels / viewHeight;

    /// <summary>
    /// From <paramref name="start"/> metres, copies draw as <see cref="VegetationCards.Standard"/>
    /// cards of <paramref name="appearance"/> (with its mesh's own materials).
    /// </summary>
    public static VegetationLod ImpostorOf(Appearance appearance, float start) => ImpostorOf(appearance, start, VegetationCards.Standard);

    /// <summary>
    /// From <paramref name="start"/> metres, copies draw as <paramref name="cards"/> of
    /// <paramref name="appearance"/> (with its mesh's own materials).
    /// </summary>
    public static VegetationLod ImpostorOf(Appearance appearance, float start, VegetationCards cards) =>
        new(appearance, default(OptionalMaterial), start, 0f, cards);
}

public readonly partial record struct VegetationCards
{
    /// <summary>The level draws its mesh.</summary>
    public static VegetationCards None => default;

    /// <summary>
    /// Cards for trees from about 64 pixels high down: smooth to turn round, about 9 MiB for each
    /// mesh and set of materials.
    /// </summary>
    public static VegetationCards Standard => new(12, 64, 30, true, false);

    /// <summary>
    /// Cards near enough to look at, to about 128 pixels high, meeting the ground at the mesh's own
    /// depth: about 36 MiB for each mesh and set of materials.
    /// </summary>
    public static VegetationCards Near => new(16, 96, 30, true, true);

    /// <summary>
    /// Cards for trees of 32 pixels and less, and for the shadows of distant ones: about 4 MiB for
    /// each mesh and set of materials.
    /// </summary>
    public static VegetationCards Far => new(8, 64, 30, true, false);
}

public readonly partial record struct VegetationCaster
{
    /// <summary>
    /// Copies whose reach covers at most <paramref name="texels"/> texels of a shadow map cast as
    /// <paramref name="appearance"/> with its mesh's own materials.
    /// </summary>
    public static VegetationCaster Mesh(Appearance appearance, float texels) =>
        new(appearance, default(OptionalMaterial), texels, VegetationCards.None);

    /// <summary>
    /// Copies whose reach covers at most <paramref name="texels"/> texels of a shadow map cast as
    /// <paramref name="cards"/> of <paramref name="appearance"/>, facing the light.
    /// </summary>
    public static VegetationCaster ImpostorOf(Appearance appearance, float texels, VegetationCards cards) =>
        new(appearance, default(OptionalMaterial), texels, cards);
}

public readonly partial record struct VegetationLayerDetailRequest
{
    /// <summary>
    /// <paramref name="Layer"/>'s farther levels, crossfading over <paramref name="LodBand"/> metres
    /// before each one's start, with no thinning.
    /// </summary>
    public VegetationLayerDetailRequest(VegetationField Field, uint Layer, ReadOnlyMemory<VegetationLod> Lods, float LodBand)
        : this(Field, Layer, Lods, LodBand, ReadOnlyMemory<VegetationThinningPoint>.Empty, 1f)
    {
    }

    /// <summary>
    /// <paramref name="Layer"/>'s farther levels and thinning, casting shadows as the level each copy
    /// draws at. A level that starts at a size crossfades over the last quarter of it.
    /// </summary>
    public VegetationLayerDetailRequest(
        VegetationField Field,
        uint Layer,
        ReadOnlyMemory<VegetationLod> Lods,
        float LodBand,
        ReadOnlyMemory<VegetationThinningPoint> Thinning,
        float MaxScale)
        : this(Field, Layer, Lods, LodBand, 0.25f, ReadOnlyMemory<VegetationCaster>.Empty, Thinning, MaxScale)
    {
    }
}

public readonly partial record struct FoliageMeshRequest
{
    /// <summary>
    /// A middle level of <paramref name="source"/>: its leaf cards, on slot
    /// <paramref name="leaves"/>, on branches of a fifth of the triangles. <c>with { Deferred = true }</c>
    /// makes it on a worker, for a plant made while the game runs; <c>rusty asset lighten</c> makes it
    /// with the content of a plant the product ships.
    /// </summary>
    public static FoliageMeshRequest Middle(MeshResource source, uint leaves) =>
        new(source, new[] { leaves }, 1f, 0.2f, 0f, false);

    /// <summary>
    /// What <paramref name="source"/> casts shadows as (<see cref="VegetationCaster"/>), drawn with
    /// one opaque material: a quarter of its leaf cards, on slot <paramref name="leaves"/>, each
    /// shrunk to the share <paramref name="cover"/> of it that its leaves fill. Made as <see cref="Middle"/> is.
    /// </summary>
    public static FoliageMeshRequest Shadow(MeshResource source, uint leaves, float cover) =>
        new(source, new[] { leaves }, 0.25f, 0.2f, cover, false);
}

public readonly partial record struct OptionalMaterial
{
    /// <summary>The material; <c>default</c> is none.</summary>
    public static implicit operator OptionalMaterial(Material material) => new(material);
}
