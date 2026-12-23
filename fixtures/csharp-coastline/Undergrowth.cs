using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.VegetationTiles;

namespace CsharpCoastline;

/// <summary>What grows low about whoever walks: marram at the top of the beach, grass on the turf, bracken under the trees.</summary>
internal sealed class Undergrowth : IDisposable
{
    internal const uint Bare = 0, Turf = 1, Litter = 2, Dune = 3;
    private const uint GrassLayer = 1, BrackenLayer = 2, MarramLayer = 3, MaximumCopies = 400_000, TileCells = 16;
    private const double TileMetres = 16;
    private const float GrassDensity = 16, GrassReach = 58, BrackenDensity = 0.75f, BrackenReach = 85, MarramDensity = 1.6f, MarramReach = 110, FadeShare = 0.2f;
    private const float ThinFrom = 9, ThinShare = 0.22f, ThinGrowth = 1.9f;

    private readonly IEngineContext engine;
    private readonly VegetationField field;
    private readonly VegetationStreamer streamer;

    internal Undergrowth(IEngineContext engine, Camera camera)
    {
        this.engine = engine;
        field = engine.Vegetation.Create(new VegetationFieldCreateRequest(default, TileMetres, TileCells, VegetationFocus.Following(camera)));
        Material Green(float r, float g, float b, float bend) => engine.Graphics.CreateMaterial(
            new MaterialRequest(Color.FromSrgb(r, g, b), default, 0.85f, new(1, 1, 1, 1), Vector3.Zero, 0, true) with { WindBend = bend, WindFlutter = bend / 2 });
        Layer(GrassLayer, Turf, Tuft(Green(0.55f, 0.60f, 0.27f, 0.10f), 8, 0.30f, 0.008f, 0.20f), GrassDensity, GrassReach);
        Layer(BrackenLayer, Litter, Bracken(Green(0.42f, 0.55f, 0.20f, 0.05f)), BrackenDensity, BrackenReach);
        Layer(MarramLayer, Dune, Tuft(Green(0.70f, 0.71f, 0.46f, 0.16f), 17, 0.74f, 0.007f, 0.42f), MarramDensity, MarramReach);
        streamer = new(engine.Vegetation, field, new Floor());
    }

    internal void Update() => streamer.Update();
    internal void Show(bool shown) => engine.Vegetation.SetVisible(new(field, shown));

    private void Layer(uint key, uint ground, MeshResourceCreateRequest mesh, float density, float reach)
    {
        Appearance look = engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(mesh));
        engine.Vegetation.SetLayer(new VegetationLayerRequest(field, key, look, default(OptionalMaterial), density, reach) with
        {
            Grounds = VegetationLayerRequest.Ground(ground),
            Seed = key,
            Fade = reach * FadeShare,
            ScaleMin = 0.65f,
            ScaleMax = 1.35f,
            TintLow = new(0.75f, 0.82f, 0.7f),
            TintHigh = new(1.2f, 1.1f, 0.95f),
            Align = 0.3f,
            MaximumInstances = MaximumCopies,
        });
        engine.Vegetation.SetLayerDetail(new VegetationLayerDetailRequest(field, key, ReadOnlyMemory<VegetationLod>.Empty, 0,
            new VegetationThinningPoint[] { new(ThinFrom, 1), new(reach, ThinShare) }, ThinGrowth));
    }

    /// <summary>Blades from one root, each leaning its own way and bent at its middle.</summary>
    private static MeshResourceCreateRequest Tuft(Material material, int blades, float height, float width, float spread)
    {
        Leaves leaves = new();
        for (int blade = 0; blade < blades; blade++)
        {
            float turn = blade * 2.4f, tall = height * (0.65f + 0.35f * MathF.Abs(MathF.Sin(blade * 3.7f))), lean = spread * (0.35f + 0.65f * (blade % 4) / 3);
            Vector3 out_ = new(MathF.Sin(turn), 0, MathF.Cos(turn)), side = new Vector3(out_.Z, 0, -out_.X) * width, root = out_ * (0.12f * spread);
            Vector3 middle = root + out_ * (lean * 0.35f) + Vector3.UnitY * (tall * 0.62f), tip = root + out_ * lean + Vector3.UnitY * tall;
            leaves.Blade(root, middle, tip, side, height);
        }
        return leaves.Mesh(material);
    }

    /// <summary>Arching fronds, each a stalk with leaflets that shorten toward its tip.</summary>
    private static MeshResourceCreateRequest Bracken(Material material)
    {
        const int Fronds = 7, Pairs = 9;
        const float Reach = 0.72f, Height = 0.62f, Leaflet = 0.20f;
        Leaves leaves = new();
        for (int frond = 0; frond < Fronds; frond++)
        {
            float turn = MathF.Tau * frond / Fronds + 0.35f * MathF.Sin(frond * 4.1f), size = 0.75f + 0.25f * MathF.Cos(frond * 2.7f);
            Vector3 out_ = new(MathF.Sin(turn), 0, MathF.Cos(turn)), side = new(out_.Z, 0, -out_.X);
            Vector3 On(float along) => size * (out_ * (Reach * along) + Vector3.UnitY * (Height * (1.75f * along - 1.05f * along * along)));
            leaves.Blade(On(0), On(0.5f), On(1), side * 0.008f, Height);
            for (int pair = 0; pair < Pairs; pair++)
            {
                float along = 0.24f + 0.72f * pair / Pairs, length = size * Leaflet * MathF.Sin(MathF.PI * (0.25f + 0.72f * (1 - along)));
                Vector3 from = On(along), ahead = Vector3.Normalize(On(along + 0.05f) - from);
                foreach (int hand in (ReadOnlySpan<int>)[-1, 1])
                    leaves.Leaflet(from, from + (side * hand + ahead * 0.35f - Vector3.UnitY * 0.15f) * length, ahead * (length * 0.2f), Height);
            }
        }
        return leaves.Mesh(material);
    }

    public void Dispose()
    {
        streamer.Dispose();
        field.Dispose();
    }

    /// <summary>What grows on each metre of the ground, thinned at its edges and trodden away along the path.</summary>
    private sealed class Floor : IVegetationSampler
    {
        private const float Trodden = 0.5f, Untrodden = 1.5f, PatchScale = 9, DuneLow = 1.7f, DuneHigh = 3.4f, DuneScale = 6;

        public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
        {
            for (int j = -1; j <= (int)tile.TileCells + 1; j++)
            for (int i = -1; i <= (int)tile.TileCells + 1; i++)
                samples.SetHeight(i, j, Land.Height((float)tile.SampleX(i), (float)tile.SampleZ(j)));
            for (int j = 0; j <= (int)tile.TileCells; j++)
            for (int i = 0; i <= (int)tile.TileCells; i++)
            {
                float x = (float)tile.SampleX(i), z = (float)tile.SampleZ(j), height = samples.Height(i, j);
                Cover cover = Cover.At(x, z, height);
                float patch = 0.5f + 0.5f * Land.Noise(x / PatchScale, z / PatchScale, 2), foot = Land.Smooth(Trodden, Untrodden, Land.ToPath(x, z));
                float dune = Land.Smooth(DuneLow, DuneLow + 0.5f, height) * Land.Smooth(DuneHigh + 0.6f, DuneHigh, height) * (1 - cover.Rock)
                    * Land.Smooth(0.5f, 0.68f, 0.5f + 0.5f * Land.Noise(x / DuneScale, z / DuneScale, 2));
                (uint ground, float share) = dune > 0.25f ? (Dune, dune) : cover.Litter > cover.Turf ? (Litter, cover.Litter * Land.Smooth(0.42f, 0.62f, patch))
                    : cover.Turf > 0.3f ? (Turf, cover.Turf * (0.45f + 0.55f * patch)) : (Bare, 0);
                samples.SetGround(i, j, ground);
                samples.SetCover(i, j, share * foot);
            }
        }
    }

    /// <summary>Thin leaves, lit as the ground they grow from is, dark at the root and loose at the tip.</summary>
    private sealed class Leaves
    {
        private const float RootShade = 0.6f;
        private readonly List<Vector3> positions = [], normals = [];
        private readonly List<Color> colors = [];
        private readonly List<uint> indices = [];

        internal void Blade(Vector3 root, Vector3 middle, Vector3 tip, Vector3 side, float height)
        {
            uint first = (uint)positions.Count;
            foreach (Vector3 at in (ReadOnlySpan<Vector3>)[root - side, root + side, middle - side * 0.8f, middle + side * 0.8f, tip]) Point(at, height);
            indices.AddRange([first, first + 1, first + 3, first, first + 3, first + 2, first + 2, first + 3, first + 4]);
        }

        internal void Leaflet(Vector3 from, Vector3 tip, Vector3 half, float height)
        {
            uint first = (uint)positions.Count;
            foreach (Vector3 at in (ReadOnlySpan<Vector3>)[from - half, from + half, tip]) Point(at, height);
            indices.AddRange([first, first + 1, first + 2]);
        }

        private void Point(Vector3 at, float height)
        {
            float up = float.Clamp(at.Y / height, 0, 1), shade = float.Lerp(RootShade, 1, up);
            positions.Add(at);
            normals.Add(Vector3.Normalize(new(at.X, height, at.Z)));
            colors.Add(new(shade, shade, shade, up));
        }

        internal MeshResourceCreateRequest Mesh(Material material) => new(positions.ToArray(), normals.ToArray(), new Vector2[positions.Count], colors.ToArray(),
            indices.ToArray(), new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) });
    }
}
