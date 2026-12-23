using System.Numerics;
using Rusty.Engine;

/// <summary>
/// A wall drawn from its first shot to its last cell. The product says once what it is made of and shows
/// it; the drawing follows what the wall and its pieces do.
/// </summary>
internal sealed class Showing
{
    private const uint Plaster = 1;
    private const uint Brick = 2;
    private const uint Glass = 3;
    private const uint BurntVariant = 1;
    private const double CellSize = 0.125;
    private const float StepSeconds = 1f / 60;
    private static readonly VoxelBodyCell WallSize = new(24, 16, 2);

    private Material? _plaster;
    private Material? _brick;
    private Material? _soot;
    private Material? _glass;
    private VoxelBodyPresentation? _presentation;
    private VoxelBody? _wall;
    private DynamicsWorld? _world;
    private DynamicsBody? _wallBody;

    /// <summary>The first call builds the wall and shows it.</summary>
    public void Build(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        _plaster = engine.Graphics.CreateMaterial(Painted(new Color(0.9f, 0.88f, 0.8f, 1)));
        _brick = engine.Graphics.CreateMaterial(Painted(new Color(0.6f, 0.25f, 0.2f, 1)));
        _soot = engine.Graphics.CreateMaterial(Painted(new Color(0.05f, 0.05f, 0.05f, 1)));
        _glass = engine.Graphics.CreateMaterial(Painted(new Color(0.7f, 0.85f, 0.9f, 0.3f)) with { AlphaMode = MaterialAlphaMode.Blend });
        uint[] cells = new uint[WallSize.X * WallSize.Y * WallSize.Z];
        for (int index = 0; index < cells.Length; index++)
            cells[index] = index < cells.Length / 2 ? Plaster : Brick;
        // A pane of glass set into the plaster, with brick behind it.
        cells[WallSize.X * 5 + 3] = cells[WallSize.X * 5 + 4] = Glass;
        VoxelBodyRegion foot = new(default, WallSize with { Y = 1 });
        _wall = bodies.Create(new(WallSize, CellSize, Vector3.Zero, cells, new[] { foot }));
        _presentation = bodies.CreatePresentation(Look);
        bodies.Show(new(_presentation, _wall));
        Check.That(bodies.ReadPresentation(_presentation) is { BodyCount: 1, Drawing: VoxelBodyDrawing.Volume }, "the wall is shown");

        _world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        _wallBody = bodies.Bind(new(_wall, _world, 1800));
    }

    /// <summary>Two volleys in one call: a door-sized hole, and the lintel cut loose above it.</summary>
    public void Breach(IEngineContext engine)
    {
        VoxelBodyEditResult hole = Hit(engine, VoxelBodyBrush.Box(new Vector3(1.5f, 0.7f, 0.125f), new Vector3(0.5f, 0.5f, 1), Quaternion.Identity));
        Check.That(hole.Pieces.IsEmpty, "the wall stands around the hole");
        VoxelBodyEditResult cut = Hit(engine,
            VoxelBodyBrush.Box(new Vector3(0.94f, 1.6f, 0.125f), new Vector3(0.0625f, 0.5f, 1), Quaternion.Identity),
            VoxelBodyBrush.Box(new Vector3(2.06f, 1.6f, 0.125f), new Vector3(0.0625f, 0.5f, 1), Quaternion.Identity));
        Check.That(cut.Pieces.Length == 1 && cut.Pieces.Span[0].State.Moving && !cut.After.Moving,
            "the lintel came free, though the wall still stands on its foot");
        Check.That(engine.VoxelBodies.ReadPresentation(_presentation!).BodyCount == 2, "and is shown as the wall is");
    }

    /// <summary>The lintel falls, and the product publishes nothing for it.</summary>
    public void Fall(IEngineContext engine) => engine.Dynamics.Step(new(_world!, StepSeconds, 4, default));

    /// <summary>Another coat of paint, and the wall and its lintel as meshes from here on.</summary>
    public void Repaint(IEngineContext engine)
    {
        engine.VoxelBodies.UpdatePresentation(new(_presentation!,
            Look with { FaceMaterials = default, Drawing = VoxelBodyDrawing.Meshes }));
        Check.That(engine.VoxelBodies.ReadPresentation(_presentation!) is { BodyCount: 2, Drawing: VoxelBodyDrawing.Meshes },
            "both changed over");
        // One more hole, in what is a mesh by now.
        Check.That(Hit(engine, VoxelBodyBrush.Sphere(new Vector3(0.5f, 0.8f, 0.125f), 0.2f)).Changed, "it can still be cut");
    }

    /// <summary>Everything is let go in one call.</summary>
    public void TakeDown(IEngineContext engine)
    {
        Check.That(engine.VoxelBodies.ReadPresentation(_presentation!).BodyCount == 2, "both are shown to the end");
        _presentation!.Dispose();
        _plaster!.Dispose();
        _brick!.Dispose();
        _soot!.Dispose();
        _glass!.Dispose();
        _wallBody!.Dispose();
        _wall!.Dispose();
        _world!.Dispose();
    }

    private VoxelBodyPresentationCreateRequest Look => new VoxelBodyPresentationCreateRequest(
        new VoxelSceneMaterialBinding[] { new(Plaster, _plaster!), new(Brick, _brick!), new(Glass, _glass!) }) with
    {
        // Burnt plaster is black on the side that faces the room.
        FaceMaterials = new[] { new VoxelSceneFaceMaterialBinding(BurntVariant, Plaster, SpatialFace.NegZ, _soot!) },
        SeeThroughSlots = new[] { Glass },
        CornerOcclusion = 1,
    };

    private VoxelBodyEditResult Hit(IEngineContext engine, params VoxelBodyBrush[] brushes) =>
        engine.VoxelBodies.Edit(new VoxelBodyEditRequest(_wall!, brushes) with
        {
            Scorches = new[] { new VoxelBodyScorch(Plaster, BurntVariant) },
        });

    private static MaterialRequest Painted(Color color) => new(color, default, 0.9f, new Color(1, 1, 1, 1), Vector3.Zero, 0, false);
}
