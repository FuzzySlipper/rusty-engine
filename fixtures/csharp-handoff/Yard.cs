using System.Numerics;
using CsharpCity;
using Rusty.Engine;

namespace CsharpHandoff;

/// <summary>What the square looks like: paving, houses behind it, and a barrel wherever the square has one.</summary>
internal sealed class Yard : IDisposable
{
    private const ulong FirstStill = 1000, FirstBarrel = 100;
    private const float Paved = 24, Tile = 2, HouseRow = 11, HouseStep = 9;
    private const int HousesASide = 5, Seed = 13, BarrelSides = 20;
    private static readonly Color PavingColor = new(0.42f, 0.39f, 0.35f, 1), CupColor = new(0.62f, 0.2f, 0.12f, 1);

    private readonly IEngineContext engine;
    private readonly List<IDisposable> owned = [];
    private readonly Appearance barrel;
    private readonly HashSet<int> shown = [];

    public Yard(IEngineContext engine, float cupRadius, float cupHeight)
    {
        this.engine = engine;
        Random random = new(Seed);
        Palette palette = Keep(new Palette(engine.Graphics));
        List<AppearanceFact> still = [];
        RenderResource stone = Keep(engine.Graphics.OpenResource(new("stone.png", TextureFilter.NearestMipmapped, TextureWrap.Repeat)).Handle);
        Material paving = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(PavingColor, stone, 0.95f, new(1, 1, 1, 1), Vector3.Zero, 0, false)));
        Shapes ground = new();
        for (float x = -Paved; x < Paved; x += Tile)
        for (float z = -Paved; z < Paved; z += Tile)
            ground.Face(Surface.Stone, new(x, 0, z + Tile), new(x + Tile, 0, z + Tile), new(x + Tile, 0, z), new(x, 0, z));
        Place(Make(ground, _ => paving), Vector3.Zero, 0);
        for (int index = 0; index < HousesASide; index++)
        {
            float along = (index - HousesASide / 2) * HouseStep;
            Place(Make(Buildings.House(random), palette.Choose(random)), new(along, 0, -HouseRow), 0);
            Place(Make(Buildings.House(random), palette.Choose(random)), new(-HouseRow - 6, 0, along), MathF.PI / 2);
            Place(Make(Buildings.House(random), palette.Choose(random)), new(HouseRow + 6, 0, along), -MathF.PI / 2);
        }
        engine.Graphics.PublishSnapshot(still.ToArray());

        const float round = Barrel.Usual, belly = 0.86f;
        float high = new Barrel(Vector3.Zero).Height;
        Shapes staves = new();
        staves.Turned(Surface.Timber, BarrelSides, (round * belly, 0), (round * 0.96f, high * 0.25f), (round, high * 0.5f), (round * 0.96f, high * 0.75f), (round * belly, high), (round * 0.78f, high), (round * 0.78f, high - 0.03f), (0, high - 0.03f));
        foreach (float at in (float[])[0.14f, 0.34f, 0.66f, 0.86f])
            staves.Turned(Surface.Glass, BarrelSides, (round * 0.9f, high * (at - 0.03f)), (round * 1.01f, high * (at - 0.03f)), (round * 1.01f, high * (at + 0.03f)), (round * 0.9f, high * (at + 0.03f)));
        barrel = Make(staves, palette.Choose(random));

        Material clay = Keep(engine.Graphics.CreateMaterial(new MaterialRequest(CupColor, default, 0.45f, new(1, 1, 1, 1), Vector3.Zero, 0, true)));
        float half = cupHeight / 2;
        Shapes mug = new();
        mug.Turned(Surface.Lower, BarrelSides, (0, -half), (cupRadius * 0.9f, -half), (cupRadius, -half * 0.8f), (cupRadius * 0.97f, half), (cupRadius * 0.85f, half), (cupRadius * 0.82f, -half * 0.8f), (0, -half * 0.8f));
        Cup = Make(mug, _ => clay);

        void Place(Appearance look, Vector3 at, float turn) =>
            still.Add(new(FirstStill + (ulong)still.Count, false, 0, new Transform(at, Quaternion.CreateFromAxisAngle(Vector3.UnitY, turn), Vector3.One), look, true, RenderLayer.Scene));
    }

    public Appearance Cup { get; }

    /// <summary>Shows the barrels there are and takes the others away.</summary>
    public void Show(IReadOnlyDictionary<int, Barrel> barrels)
    {
        ulong[] gone = [.. shown.Where(id => !barrels.ContainsKey(id)).Select(id => FirstBarrel + (ulong)id)];
        shown.Clear();
        shown.UnionWith(barrels.Keys);
        engine.Graphics.PublishChanges(new(barrels.Select(one => new AppearanceFact(FirstBarrel + (ulong)one.Key, false, 0,
            new Transform(one.Value.At, Quaternion.CreateFromAxisAngle(Vector3.UnitY, one.Key), new(one.Value.Radius / Barrel.Usual)), barrel, true, RenderLayer.Scene)).ToArray(), gone, ReadOnlyMemory<MeshJointAttachment>.Empty));
    }

    public void Dispose()
    {
        for (int index = owned.Count - 1; index >= 0; index--) owned[index].Dispose();
    }

    private Appearance Make(Shapes shapes, Func<Surface, Material> material) =>
        Keep(engine.Graphics.CreateMeshAppearance(Keep(engine.Graphics.CreateMeshResource(shapes.Mesh(material).Mesh))));

    private T Keep<T>(T resource) where T : IDisposable
    {
        owned.Add(resource);
        return resource;
    }
}
