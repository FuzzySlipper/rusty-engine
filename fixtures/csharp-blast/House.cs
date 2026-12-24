using System.Numerics;
using Rusty.Engine;

namespace CsharpBlast;

/// <summary>
/// The house with blasts, smoke, fire and gravity in it. The Engine runs the front and says what gave way; what is
/// here is what the house does about that: it takes it away, throws its pieces, and lets go of what they held up.
/// </summary>
internal sealed class House : IDisposable
{
    private const ulong Door = 1, FirstTorch = 1;
    private const int Alight = 12;
    private const uint FogRegion = 1, FewestToFall = 12, MostToFall = 20_000;
    private const float FallDensity = 500, StrawSeconds = 120, TorchWatts = 90_000, Reach = 60;
    /// <summary>Loose things fly this many times as far as they would: as one is used to from films.</summary>
    private const float Throws = 3;
    /// <summary>Of air, metres: as the Engine takes them by itself, which keeps up at full speed, and finer to look at its pressure slowly.</summary>
    private const float Cells = 0.5f, FineCells = 0.25f;
    private static readonly SmokeLook Look = new() { Hides = 0.5f, Albedo = new(0.46f, 0.42f, 0.37f) };

    private readonly IEngineContext engine;
    private readonly VoxelSceneMaterialBinding[] looks;
    private readonly VoxelBodyPresentation debris;
    private readonly List<VoxelBody> fallen = [];
    private readonly List<VoxelEdit> edits = [];
    private readonly FirePresentation flames;
    private VoxelScenePresentation scene;
    private bool roofless, isLit = true;

    public House(IEngineContext engine, VoxelSceneMaterialBinding[] looks, bool roofless)
    {
        this.engine = engine;
        this.looks = looks;
        this.roofless = roofless;
        Session = engine.Spatial.CreateSession(new(Plan.Voxel, Plan.ChunkSize, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ConfigureVertexOcclusion(new(Session, 0.7f));
        engine.Voxel.ApplyEdits(new(Session, Plan.Build().Select(voxel => new VoxelEdit(0, VoxelEditKind.Set, voxel.Key, (uint)voxel.Value)).ToArray()));
        scene = Project();
        debris = engine.VoxelBodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(looks) with { Drawing = VoxelBodyDrawing.Automatic, CornerOcclusion = 0.7f });
        World = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.BindWorldCollision(new(World, Session));

        Place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(Session, default, Plan.Width, Plan.Height, Plan.Depth));
        engine.VoxelPlace.SetSolid(Place, new(Door, Plan.Leaf.Middle, Quaternion.Identity, Plan.Leaf.Half, (uint)Stuff.Boards));
        engine.Smoke.Show(Place, FogRegion, Look);

        Fire = engine.Fire.Create(new FireCreateRequest(Session));
        engine.Fire.SetMatters(Fire, FireMatters.Thatch((uint)Stuff.Straw) with { Seconds = StrawSeconds });
        engine.Fire.SetPlaces(Fire, Place);
        foreach ((ulong torch, Vector3 at) in Kindling()) engine.Fire.SetTorch(Fire, torch, at, TorchWatts);
        flames = new(engine, Fire, new FireLook { Session = Session, VoxelSize = Plan.Voxel });

        Blast = engine.Blast.Create(new BlastCreateRequest(Place, World) with { Throws = Throws, CellSize = roofless ? FineCells : Cells });
        engine.Blast.SetMatters(Blast, BlastMatters.Glass((uint)Stuff.Glass) with { Dust = 0 }, BlastMatters.Boards((uint)Stuff.Boards) with { Dust = 0.2f },
            BlastMatters.Boards((uint)Stuff.Roof) with { Dust = 0.2f }, BlastMatters.Brick((uint)Stuff.Brick) with { Dust = 0.5f });
    }

    public SpatialSession Session { get; }
    public DynamicsWorld World { get; }
    public VoxelPlace Place { get; }
    public Fire Fire { get; }
    public Blast Blast { get; }
    public bool DoorStands { get; private set; } = true;
    public int Broken { get; private set; }
    public int Fallen => fallen.Count;

    /// <summary>Whether it is drawn without its roof, to look in from above.</summary>
    public bool Roofless
    {
        get => roofless;
        set
        {
            if (roofless == value) return;
            roofless = value;
            scene.Dispose();
            scene = Project();
        }
    }

    /// <summary>Draws what burns. Once the straw does by itself, the torches it was lit with go.</summary>
    public void Burn(float seconds)
    {
        flames.Update(seconds);
        if (!isLit || engine.Fire.ReadBurning(Fire).Length < Alight) return;
        isLit = false;
        foreach ((ulong torch, _) in Kindling()) engine.Fire.RemoveTorch(Fire, torch);
    }

    /// <summary>Makes the house what the blast says it is, and gives what broke.</summary>
    public ReadOnlyMemory<BlastBreak> Follow()
    {
        ReadOnlyMemory<BlastBreak> breaks = engine.Blast.ReadBreaks(Blast);
        if (breaks.IsEmpty) return breaks;
        Broken += breaks.Length;
        edits.Clear();
        breaks.AddEdits(edits);
        foreach (BlastBreak broken in breaks.Span)
            if (broken.Kind == BlastBreakKind.Solid && broken.Id == Door)
            {
                DoorStands = false;
                engine.VoxelPlace.RemoveSolid(Place, Door);
            }
        if (edits.Count == 0) return breaks;
        List<VoxelAddress[]> falls = Loosened();
        engine.Voxel.ApplyEdits(new(Session, edits.ToArray()));
        foreach (VoxelAddress[] piece in falls) Fall(piece);
        engine.Dynamics.BindWorldCollision(new(World, Session));
        engine.VoxelScenePresentation.RefreshScene(scene);
        return breaks;
    }

    /// <summary>Where a line of sight meets the house.</summary>
    public Vector3? Aim(Vector3 from, Vector3 along)
    {
        SpatialHit hit = engine.Spatial.PickVoxel(new(Session, from, along, Reach));
        return hit.Present ? from + along * (float)hit.Distance : null;
    }

    public void Dispose()
    {
        foreach (VoxelBody body in fallen) body.Dispose();
        Blast.Dispose();
        flames.Dispose();
        Fire.Dispose();
        Place.Dispose();
        debris.Dispose();
        scene.Dispose();
        World.Dispose();
        Session.Dispose();
    }

    /// <summary>A torch in each voxel on top of the straw, so that it burns before anything goes off.</summary>
    private static IEnumerable<(ulong Torch, Vector3 At)> Kindling()
    {
        Box top = Plan.Straw with { Y0 = Plan.Straw.Y1 - 1 };
        return top.Voxels().Select((at, index) => (FirstTorch + (ulong)index, (new Vector3(at.X, at.Y, at.Z) + new Vector3(0.5f)) * Plan.Voxel));
    }

    /// <summary>What hangs on nothing once the edits are made. Crumbs go with them.</summary>
    private List<VoxelAddress[]> Loosened()
    {
        VoxelLooseResult loose = engine.Voxel.FindLoose(
            new VoxelLooseRequest(Session, edits.Select(edit => edit.Address).ToArray(), VoxelBodySceneRegion.Below(Plan.Floor))
                with { IgnoredSlots = new[] { (uint)Stuff.Front }, MostVoxels = MostToFall });
        List<VoxelAddress[]> falls = [];
        foreach (VoxelLoosePiece piece in loose.Pieces.Span)
        {
            if (piece.Count >= FewestToFall) falls.Add(loose.VoxelsOf(piece).ToArray());
            else foreach (VoxelAddress at in loose.VoxelsOf(piece).Span) edits.Add(new(0, VoxelEditKind.Clear, at, 0));
        }
        return falls;
    }

    private void Fall(VoxelAddress[] piece)
    {
        VoxelBody body = engine.VoxelBodies.Take(engine.VoxelBodies.Detach(new(Session, piece)).Body);
        engine.VoxelBodies.Bind(new(body, World, FallDensity));
        engine.VoxelBodies.Show(new(debris, body));
        fallen.Add(body);
    }

    private VoxelScenePresentation Project() => engine.VoxelScenePresentation.ProjectScene(new(Session,
        looks.Select(look => roofless && look.MaterialSlot == (uint)Stuff.Roof ? look with { Material = looks[^1].Material } : look).ToArray()));
}
