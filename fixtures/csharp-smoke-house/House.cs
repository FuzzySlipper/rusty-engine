using System.Numerics;
using Rusty.Engine;

namespace CsharpSmokeHouse;

/// <summary>The house as a voxel place with smoke in it: its fire, its door, its shutter and the holes shot in it.</summary>
internal sealed class House : IDisposable
{
    /// <summary>A small wood fire: watts, and grams of smoke a second.</summary>
    private const float FireWatts = 250_000, FireSmoke = 0.4f;

    private const ulong DoorSolid = 1, ShutterSolid = 2, FirstPane = 10, Hearth = 1;
    private const uint FogRegion = 1;
    /// <summary>The share of a fire's heat that shines: a third or so of flames'.</summary>
    private const float Radiant = 0.3f;
    private const float DoorSeconds = 1.2f, HoleRadius = 0.27f, Reach = 60;
    private static readonly SmokeLook Look = new() { Albedo = new(0.62f, 0.62f, 0.64f), Emission = new(0.05f, 0.055f, 0.065f) };

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation walls;
    private readonly HashSet<VoxelAddress> holes = [];
    private float doorOpen, doorWanted;

    public House(IEngineContext engine, VoxelSceneMaterialBinding[] looks)
    {
        this.engine = engine;
        session = engine.Spatial.CreateSession(new(Plan.Voxel, Plan.ChunkSize, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ApplyEdits(new(session, Plan.Build()));
        walls = engine.VoxelScenePresentation.ProjectScene(new(session, looks));
        Place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(session, default, Plan.Width, Plan.Height, Plan.Depth));
        engine.VoxelPlace.SetSolids(new(Place,
            Plan.Panes.Select((pane, at) => Solid(FirstPane + (ulong)at, pane, Plan.Glass)).ToArray(), default));
        engine.VoxelPlace.SetSolid(Place, Door);
        VentOpen = false;
        engine.Smoke.SetMaterials(new(Place, Plan.Heat));
        engine.Smoke.Show(Place, FogRegion, Look);
    }

    public VoxelPlace Place { get; }
    public bool Burning { get; private set; }

    /// <summary>From 0, shut, to 1.</summary>
    public float DoorOpen => doorOpen;

    /// <summary>The door, hinged at the end of its doorway and swinging into the passage.</summary>
    public VoxelPlaceSolid Door
    {
        get
        {
            Box leaf = Plan.Doorway;
            Vector3 hinge = leaf.Middle with { Z = leaf.High.Z };
            Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, -doorOpen * MathF.PI / 2);
            return new(DoorSolid, hinge + Vector3.Transform(leaf.Middle - hinge, turn), turn, leaf.Half, Plan.Wood);
        }
    }

    public bool VentOpen
    {
        get;
        set
        {
            field = value;
            if (value) engine.VoxelPlace.RemoveSolid(Place, ShutterSolid);
            else engine.VoxelPlace.SetSolid(Place, Solid(ShutterSolid, Plan.Vent, Plan.Wood));
        }
    }

    public void Burn(bool lit)
    {
        Burning = lit;
        if (lit) engine.Smoke.SetSource(Place, new(Hearth, Plan.Fire.Middle, Plan.Fire.Half, FireWatts, FireSmoke, Radiant));
        else engine.Smoke.RemoveSource(Place, Hearth);
    }

    public void OpenDoor(bool open) => doorWanted = open ? 1 : 0;
    public bool DoorWanted => doorWanted > 0;

    public void Step(float seconds)
    {
        if (doorOpen == doorWanted) return;
        float most = seconds / DoorSeconds;
        doorOpen += Math.Clamp(doorWanted - doorOpen, -most, most);
        engine.VoxelPlace.SetSolid(Place, Door);
    }

    /// <summary>Shoots a hole into the wall ahead. The smoke finds it by itself.</summary>
    public int Shoot(Vector3 from, Vector3 along)
    {
        SpatialHit hit = engine.Spatial.PickVoxel(new(session, from, along, Reach));
        if (!hit.Present) return 0;
        Vector3 middle = (from + along * (float)hit.Distance) / Plan.Voxel;
        const float radius = HoleRadius / Plan.Voxel;
        List<VoxelEdit> cut = [];
        foreach (VoxelAddress at in Plan.Partition.Voxels())
        {
            if (Vector3.Distance(new Vector3(at.X, at.Y, at.Z) + new Vector3(0.5f), middle) > radius) continue;
            if (Plan.Doorway.Voxels().Contains(at) || !holes.Add(at)) continue;
            cut.Add(new(0, VoxelEditKind.Clear, at, 0));
        }
        Edit(cut);
        return cut.Count;
    }

    /// <summary>Closes every hole again.</summary>
    public void Mend()
    {
        Edit([.. holes.Select(at => new VoxelEdit(0, VoxelEditKind.Set, at, Plan.SlotOf(at)))]);
        holes.Clear();
    }

    public void Dispose()
    {
        Place.Dispose();
        walls.Dispose();
        session.Dispose();
    }

    private void Edit(List<VoxelEdit> edits)
    {
        if (edits.Count == 0) return;
        engine.Voxel.ApplyEdits(new(session, edits.ToArray()));
        engine.VoxelScenePresentation.RefreshScene(walls);
    }

    private static VoxelPlaceSolid Solid(ulong id, Box box, uint slot) => new(id, box.Middle, Quaternion.Identity, box.Half, slot);
}
