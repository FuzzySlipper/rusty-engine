using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.VegetationTiles;

namespace CsharpSoftGround;

/// <summary>
/// Dry grass on both edges of the lane. Its material sinks under snow, and so it is trodden down where the ground is.
/// </summary>
internal sealed class Grass : IDisposable, IVegetationSampler
{
    private const uint Layer = 1, TileCells = 32;
    private const double TileMetres = 16;
    private const float Density = 11, Reach = 60, Fade = 12, Blade = 0.42f;
    private const int Blades = 11, Points = 3;
    /// <summary>The middles of the two edges down z, and how far the grass goes to either side.</summary>
    private static readonly (float Middle, float Half)[] Edges = [(-0.4f, 1.5f), (-13.4f, 1.8f)];

    private readonly IEngineContext engine;
    private readonly Material paint;
    private readonly MeshResource mesh;
    private readonly Appearance look;
    private readonly VegetationField field;
    private readonly VegetationStreamer streamer;

    public Grass(IEngineContext engine, Camera camera)
    {
        this.engine = engine;
        paint = engine.Graphics.CreateMaterial(new MaterialRequest(new(0.40f, 0.36f, 0.17f, 1), default, 0.9f, new(1, 1, 1, 1), Vector3.Zero, 0, true) with
        {
            WindBend = 0.07f, WindFlutter = 0.05f, SinksUnderSnow = true,
        });
        mesh = engine.Graphics.CreateMeshResource(Tuft(paint));
        look = engine.Graphics.CreateMeshAppearance(mesh);
        field = engine.Vegetation.Create(new VegetationFieldCreateRequest(default, TileMetres, TileCells, VegetationFocus.Following(camera)));
        engine.Vegetation.SetLayer(new VegetationLayerRequest(field, Layer, look, paint, Density, Reach) with
        {
            Grounds = VegetationLayerRequest.Ground(0), Seed = 5, Fade = Fade, ScaleMin = 0.6f, ScaleMax = 1.25f,
            TintLow = new(0.75f, 0.8f, 0.7f), TintHigh = new(1.2f, 1.1f, 0.95f), Align = 0.3f, CastsShadows = true,
        });
        streamer = new VegetationStreamer(engine.Vegetation, field, this);
        engine.CameraView.SetWind(new(new(0.8f, 0.3f), 0.5f, 0.6f));
    }

    public void Update() => streamer.Update();

    public void Dispose()
    {
        streamer.Dispose();
        field.Dispose();
        look.Dispose();
        mesh.Dispose();
        paint.Dispose();
    }

    public void Sample(VegetationTileRequest tile, VegetationTileSamples samples)
    {
        for (int j = -1; j <= TileCells + 1; j++)
            for (int i = -1; i <= TileCells + 1; i++)
            {
                (float x, float z) = ((float)(tile.OriginX + i * tile.CellSize), (float)(tile.OriginZ + j * tile.CellSize));
                samples.SetHeight(i, j, Land.Height(x, z));
                if (i < 0 || j < 0 || i > TileCells || j > TileCells) continue;
                float share = 0;
                foreach ((float middle, float half) in Edges) share = MathF.Max(share, Land.Ease(half, half * 0.4f, MathF.Abs(z - middle)));
                samples.SetCover(i, j, share * Land.Patches(x, z));
            }
    }

    /// <summary>Blades that lean out from one root, their tips weighted for the wind.</summary>
    private static MeshResourceCreateRequest Tuft(Material material)
    {
        const float Width = 0.011f, Turn = 2.399963f;
        List<Vector3> positions = [], normals = [];
        List<Color> colors = [];
        List<uint> indices = [];
        for (int blade = 0; blade < Blades; blade++)
        {
            float angle = blade * Turn, far = (blade + 1f) / Blades, tall = Blade * (1 - 0.35f * far);
            Vector3 along = new(MathF.Cos(angle), 0, MathF.Sin(angle)), across = new Vector3(-along.Z, 0, along.X) * Width;
            uint first = (uint)positions.Count;
            for (int point = 0; point < Points; point++)
            {
                float t = point / (Points - 1f);
                Vector3 middle = along * (0.05f * far + 0.22f * far * t * t) + Vector3.UnitY * tall * t;
                Vector3 wide = across * (1 - 0.85f * t), normal = Vector3.Normalize(Vector3.UnitY + along * 0.4f);
                positions.AddRange([middle - wide, middle + wide]);
                normals.AddRange([normal, normal]);
                colors.AddRange([new(1, 1, 1, t), new(1, 1, 1, t)]);
            }
            for (uint at = first; at < first + 2 * (Points - 1); at += 2) indices.AddRange([at, at + 1, at + 3, at, at + 3, at + 2]);
        }
        return new MeshResourceCreateRequest(positions.ToArray(), normals.ToArray(), new Vector2[positions.Count], colors.ToArray(),
            indices.ToArray(), new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) });
    }
}
