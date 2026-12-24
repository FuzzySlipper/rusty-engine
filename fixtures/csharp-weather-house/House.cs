using System.Numerics;
using Rusty.Engine;

namespace CsharpWeatherHouse;

/// <summary>The cottage as a voxel place with its weather: the fire and its flue, two doors, the holes in the roof, and what comes in by them.</summary>
internal sealed class House : IDisposable
{
    private const uint FogRegion = 1;
    private const ulong FirstDoor = 1, HearthId = 1, FlueId = 1;
    private const float FireWatts = 45_000, FireSmoke = 0.8f, Radiant = 0.3f, DoorSeconds = 0.8f, Reach = 60, HoleRadius = 0.9f;
    /// <summary>The wind rises and falls by such a share, and is told to the place so often.</summary>
    private const float Gusts = 0.2f, WeatherEvery = 0.5f;
    private static readonly SmokeLook Look = new() { Albedo = new(0.66f, 0.67f, 0.7f) };

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    private readonly VoxelScenePresentation walls;
    private readonly Dictionary<VoxelAddress, Of> voxels = Plan.Build();
    private readonly HashSet<VoxelAddress> holes = [];
    private readonly float[] open = new float[2];
    private float time, told = -WeatherEvery;

    public House(IEngineContext engine, Look look)
    {
        this.engine = engine;
        session = engine.Spatial.CreateSession(new(Plan.Voxel, Plan.ChunkSize, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ApplyEdits(new(session, voxels.Select(voxel => new VoxelEdit(0, VoxelEditKind.Set, voxel.Key, (uint)voxel.Value)).ToArray()));
        // What stands behind glass is drawn, as glass hides nothing.
        engine.Voxel.ConfigureMaterialOcclusion(new(session, new VoxelMaterialOcclusion[] { new((uint)Of.Glass, false) }));
        walls = engine.VoxelScenePresentation.ProjectScene(new(session, look.Walls));
        Place = engine.VoxelPlace.Create(new VoxelPlaceCreateRequest(session, default, Plan.Width, Plan.Height, Plan.Depth));
        engine.VoxelPlace.SetSolids(new(Place, Doors.ToArray(), default));
        engine.Smoke.SetMaterials(new(Place, Plan.Heat));
        engine.Smoke.SetShaft(Place, new(FlueId, Plan.FlueFrom, Plan.FlueTo, Plan.Flue, 0));
        engine.Smoke.Show(Place, FogRegion, Look);
        engine.PlaceWater.Present(Place, look.Water, look.Water, new[] { (uint)Of.Glass });
    }

    public VoxelPlace Place { get; }
    public bool Burning { get; private set; }

    /// <summary>Metres a second and the way it goes, kelvin the house is kept warmer than outside, and millimetres an hour.</summary>
    public float Wind { get; set; }
    public float Way { get; set; }
    public float Warmth { get; set; }
    public float Rain { get; set; }

    /// <summary>The wind with its gusts.</summary>
    public Vector3 Blows => new Vector3(MathF.Cos(Way), 0, MathF.Sin(Way)) * Wind * (1 + Gusts * (MathF.Sin(time * 0.9f) + MathF.Sin(time * 2.3f)) / 2);

    /// <summary>Which doors should stand open: the front one, and the back one.</summary>
    public bool[] Wanted { get; } = new bool[2];

    public IEnumerable<VoxelPlaceSolid> Doors
    {
        get
        {
            Box[] shut = [Plan.FrontDoor, Plan.BackDoor];
            for (int door = 0; door < shut.Length; door++)
            {
                // Hinged at its far side, and swinging inwards.
                Box leaf = shut[door];
                Vector3 hinge = leaf.Middle with { Z = leaf.Low.Z };
                Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, open[door] * (door == 0 ? 1 : -1) * MathF.PI / 2);
                Vector3 half = leaf.Half with { X = Plan.Voxel / 4 };
                yield return new(FirstDoor + (ulong)door, hinge + Vector3.Transform(leaf.Middle - hinge, turn), turn, half, (uint)Of.Door);
            }
        }
    }

    public void Burn(bool lit)
    {
        Burning = lit;
        if (lit) engine.Smoke.SetSource(Place, new(HearthId, Plan.Fire.Middle, Plan.Fire.Half, FireWatts, FireSmoke, Radiant));
        else engine.Smoke.RemoveSource(Place, HearthId);
    }

    /// <summary>Fills both rooms with smoke at once.</summary>
    public void Fill(float grams)
    {
        foreach (Box room in (Box[])[Plan.Hall, Plan.Chamber])
            engine.Smoke.Puff(Place, new(room.Middle, room.Half, grams / 2, 0));
    }

    public void Step(float seconds)
    {
        time += seconds;
        if (time - told >= WeatherEvery)
        {
            told = time;
            engine.VoxelPlace.SetWeather(Place, Blows, Warmth, Rain);
        }
        bool moved = false;
        for (int door = 0; door < open.Length; door++)
        {
            float wanted = Wanted[door] ? 1 : 0, most = seconds / DoorSeconds;
            if (open[door] == wanted) continue;
            open[door] += Math.Clamp(wanted - open[door], -most, most);
            moved = true;
        }
        if (moved) engine.VoxelPlace.SetSolids(new(Place, Doors.ToArray(), default));
    }

    /// <summary>Shoots a hole into the roof or a wall ahead. The weather finds it by itself.</summary>
    public int Shoot(Vector3 from, Vector3 along)
    {
        SpatialHit hit = engine.Spatial.PickVoxel(new(session, from, along, Reach));
        return hit.Present ? Break(from + along * (float)hit.Distance) : 0;
    }

    public int Break(Vector3 middle)
    {
        const float radius = HoleRadius / Plan.Voxel;
        middle /= Plan.Voxel;
        VoxelEdit[] cut = [.. voxels
            .Where(voxel => voxel.Value is Of.Boards or Of.Stone && voxel.Key.Y >= Plan.FrontDoor.Y0)
            .Where(voxel => Vector3.Distance(new Vector3(voxel.Key.X, voxel.Key.Y, voxel.Key.Z) + new Vector3(0.5f), middle) <= radius && holes.Add(voxel.Key))
            .Select(voxel => new VoxelEdit(0, VoxelEditKind.Clear, voxel.Key, 0))];
        Edit(cut);
        return cut.Length;
    }

    /// <summary>Closes every hole again.</summary>
    public void Mend()
    {
        Edit([.. holes.Select(at => new VoxelEdit(0, VoxelEditKind.Set, at, (uint)voxels[at]))]);
        holes.Clear();
    }

    public void Dispose()
    {
        engine.PlaceWater.Hide(Place);
        Place.Dispose();
        walls.Dispose();
        session.Dispose();
    }

    private void Edit(VoxelEdit[] edits)
    {
        if (edits.Length == 0) return;
        engine.Voxel.ApplyEdits(new(session, edits));
        engine.VoxelScenePresentation.RefreshScene(walls);
    }
}
