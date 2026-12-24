using System.Numerics;
using Rusty.Engine;

namespace CsharpBlast;

/// <summary>
/// The house with blasts, smoke, fire and gravity in it. The Engine runs the front and says what gave way, and the SDK's
/// <see cref="VoxelUpkeep"/> takes that away and lets go of what it held up.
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
    private readonly FirePresentation flames;
    private readonly VoxelUpkeep kept;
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
        // Walls muffle a bang, and it comes round corners.
        engine.Audio.SetAcousticSpace(Session);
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
        kept = new(engine, Session, World)
        {
            Scene = scene, Drawn = debris, Place = Place, Fire = Fire, Blast = Blast,
            Rules = new() { Ground = new[] { VoxelBodySceneRegion.Below(Plan.Floor) }, IgnoredSlots = new[] { (uint)Stuff.Front }, SmallestBody = FewestToFall, MostVoxels = MostToFall, Body = new(FallDensity) },
        };
    }

    public SpatialSession Session { get; }
    public DynamicsWorld World { get; }
    public VoxelPlace Place { get; }
    public Fire Fire { get; }
    public Blast Blast { get; }
    public bool DoorStands { get; private set; } = true;
    public int Broken { get; private set; }
    public int Fallen => kept.Bodies.Count;

    /// <summary>Whether it is drawn without its roof, to look in from above.</summary>
    public bool Roofless
    {
        get => roofless;
        set
        {
            if (roofless == value) return;
            roofless = value;
            scene.Dispose();
            kept.Scene = scene = Project();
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
        ReadOnlyMemory<BlastBreak> breaks = kept.Follow().Broken;
        Broken += breaks.Length;
        foreach (BlastBreak broken in breaks.Span) DoorStands &= broken.Kind != BlastBreakKind.Solid;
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
        kept.Dispose();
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

    private VoxelScenePresentation Project() => engine.VoxelScenePresentation.ProjectScene(new(Session,
        looks.Select(look => roofless && look.MaterialSlot == (uint)Stuff.Roof ? look with { Material = looks[^1].Material } : look).ToArray()));
}
