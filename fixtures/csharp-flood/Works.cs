using System.Numerics;
using Rusty.Engine;

namespace CsharpFlood;

/// <summary>The waterworks as a voxel place with water in it: its gate, its outlet, its main and the holes shot in it.</summary>
internal sealed class Works : IDisposable
{
    /// <summary>Cubic metres a second from the burst main.</summary>
    public const float MainRate = 0.6f;

    private const ulong GateSolid = 1, ShutterSolid = 2, GrateSolid = 3, Main = 1;
    private const float GateSeconds = 2.5f, GrateSeconds = 0.6f, GrateSwing = 1.66f, HoleRadius = 0.27f, Reach = 60;

    private readonly IEngineContext engine;
    private readonly VoxelScenePresentation walls;
    private readonly Dictionary<VoxelAddress, Stuff> voxels = Plan.Build();
    private readonly HashSet<VoxelAddress> holes = [];
    private float gateOpen, gateWanted, grateUp = 1, grateWanted = 1;

    public Works(IEngineContext engine, Look look, Saved? saved = null)
    {
        this.engine = engine;
        if (saved is not null)
        {
            holes = [.. saved.Holes];
            (gateOpen, gateWanted) = (saved.Gate, saved.Gate);
            (grateUp, grateWanted) = (saved.Grate, saved.Grate);
        }
        Session = engine.Spatial.CreateSession(new(Plan.Voxel, Plan.ChunkSize, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ApplyEdits(new(Session, voxels.Where(voxel => !holes.Contains(voxel.Key))
            .Select(voxel => new VoxelEdit(0, VoxelEditKind.Set, voxel.Key, (uint)voxel.Value)).ToArray()));
        // What stands behind glass is drawn, as glass hides nothing.
        engine.Voxel.ConfigureMaterialOcclusion(new(Session, new VoxelMaterialOcclusion[] { new((uint)Stuff.Glass, false) }));
        walls = engine.VoxelScenePresentation.ProjectScene(new(Session, look.Walls));
        Place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(Session, default, Plan.Width, Plan.Height, Plan.Depth)
            with { OpenSlots = new[] { (uint)Stuff.Grate } });
        engine.VoxelPlace.SetSolid(Place, Gate);
        engine.VoxelPlace.SetSolid(Place, Grate);
        OutletOpen = saved?.Outlet ?? false;
        if (saved is null)
            engine.PlaceWater.Fill(new(Place, Plan.Still.Select(box => new PlaceWaterBox(box.Middle, box.Half)).ToArray()));
        else
            engine.PlaceWater.Restore(new(Place, saved.Water));
        MainOpen = saved?.Main ?? false;
        engine.PlaceWater.Present(Place, look.Water, look.Falls, new[] { (uint)Stuff.Glass }, look.Side);
    }

    public SpatialSession Session { get; }
    public VoxelPlace Place { get; }

    /// <summary>The sluice gate, which slides up into the wall.</summary>
    public VoxelPlaceSolid Gate
    {
        get
        {
            Box shut = Plan.Doorway;
            Vector3 up = new(0, gateOpen * shut.Half.Y * 2, 0);
            return new(GateSolid, shut.Middle + up, Quaternion.Identity, shut.Half, (uint)Stuff.Gate);
        }
    }

    public bool GateWanted
    {
        get => gateWanted > 0;
        set => gateWanted = value ? 1 : 0;
    }

    /// <summary>The grate in the iron rail, which swings up on its far edge. Water goes through it.</summary>
    public VoxelPlaceSolid Grate
    {
        get
        {
            Box laid = Plan.Grate;
            Vector3 hinge = new(laid.High.X, laid.High.Y, laid.Middle.Z);
            Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitZ, -grateUp * GrateSwing);
            return new(GrateSolid, hinge + Vector3.Transform(laid.Middle - hinge, turn), turn, laid.Half, (uint)Stuff.Grate);
        }
    }

    public bool GrateLaid
    {
        get => grateWanted == 0;
        set => grateWanted = value ? 0 : 1;
    }

    public bool OutletOpen
    {
        get;
        set
        {
            field = value;
            if (value) engine.VoxelPlace.RemoveSolid(Place, ShutterSolid);
            else engine.VoxelPlace.SetSolid(Place, new(ShutterSolid, Plan.Outlet.Middle, Quaternion.Identity, Plan.Outlet.Half, (uint)Stuff.Gate));
        }
    }

    /// <summary>A burst main under the pump hall's ceiling.</summary>
    public bool MainOpen
    {
        get;
        set
        {
            field = value;
            if (value) engine.PlaceWater.SetSource(Place, new(Main, MainMouth, default, MainRate));
            else engine.PlaceWater.RemoveSource(Place, Main);
        }
    }

    public static Vector3 MainMouth { get; } = new Vector3(8, Plan.PumpHall.Y1 - 4, 8) * Plan.Voxel;

    public void Step(float seconds)
    {
        if (Moves(ref gateOpen, gateWanted, seconds / GateSeconds)) engine.VoxelPlace.SetSolid(Place, Gate);
        if (Moves(ref grateUp, grateWanted, seconds / GrateSeconds)) engine.VoxelPlace.SetSolid(Place, Grate);
    }

    private static bool Moves(ref float at, float wanted, float most)
    {
        if (at == wanted) return false;
        at += Math.Clamp(wanted - at, -most, most);
        return true;
    }

    /// <summary>What is shot at along a line, how far off, and whether it breaks.</summary>
    public SpatialHit Aim(Vector3 from, Vector3 along) => engine.Spatial.PickVoxel(new(Session, from, along, Reach));

    /// <summary>Breaks a hole into the concrete about a point. The water finds it by itself.</summary>
    public int Break(Vector3 at)
    {
        Vector3 middle = at / Plan.Voxel;
        const float radius = HoleRadius / Plan.Voxel;
        (int X, int Y, int Z) low = ((int)(middle.X - radius), (int)(middle.Y - radius), (int)(middle.Z - radius));
        const int across = (int)(radius * 2) + 2;
        List<VoxelEdit> cut = [];
        foreach (VoxelAddress voxel in new Box(low.X, low.Y, low.Z, low.X + across, low.Y + across, low.Z + across).Voxels())
        {
            if (Vector3.Distance(new Vector3(voxel.X, voxel.Y, voxel.Z) + new Vector3(0.5f), middle) > radius) continue;
            if (!voxels.TryGetValue(voxel, out Stuff stuff) || !Plan.Breaks(stuff) || !holes.Add(voxel)) continue;
            cut.Add(new(0, VoxelEditKind.Clear, voxel, 0));
        }
        Edit(cut);
        return cut.Count;
    }

    /// <summary>Closes every hole again.</summary>
    public void Mend()
    {
        Edit([.. holes.Select(at => new VoxelEdit(0, VoxelEditKind.Set, at, (uint)voxels[at]))]);
        holes.Clear();
    }

    /// <summary>What it takes to build the works again as they are now.</summary>
    public Saved Save() => new([.. holes], gateOpen, grateUp, OutletOpen, MainOpen, engine.PlaceWater.Save(Place).ToArray());

    public void Dispose()
    {
        Place.Dispose();
        walls.Dispose();
        Session.Dispose();
    }

    private void Edit(List<VoxelEdit> edits)
    {
        if (edits.Count == 0) return;
        engine.Voxel.ApplyEdits(new(Session, edits.ToArray()));
        engine.VoxelScenePresentation.RefreshScene(walls);
    }

    internal sealed record Saved(VoxelAddress[] Holes, float Gate, float Grate, bool Outlet, bool Main, PlaceWaterSaved[] Water);
}
