using System.Numerics;
using Rusty.Engine;

namespace CsharpFlood;

/// <summary>Voxels from the first corner up to the second.</summary>
internal readonly record struct Box(int X0, int Y0, int Z0, int X1, int Y1, int Z1)
{
    public Vector3 Low => new Vector3(X0, Y0, Z0) * Plan.Voxel;
    public Vector3 High => new Vector3(X1, Y1, Z1) * Plan.Voxel;
    public Vector3 Middle => (Low + High) / 2;
    public Vector3 Half => (High - Low) / 2;

    public IEnumerable<VoxelAddress> Voxels()
    {
        for (int z = Z0; z < Z1; z++)
            for (int y = Y0; y < Y1; y++)
                for (int x = X0; x < X1; x++)
                    yield return new(x, y, z);
    }
}

/// <summary>What the voxels are, by material slot.</summary>
internal enum Stuff : uint { Concrete = 1, Rock, Hull, Tiles, Plaster, Hazard, Glass, Gate, Iron, Grate }

/// <summary>
/// The waterworks, in voxels of an eighth of a metre: an open tank over a pump hall, a lower hall beside it behind a
/// sluice gate, and a tunnel under the floor, always flooded, that comes up in a cave. The cave has an outlet, shut at
/// first, to a lower yard. An iron rail in the lower hall's floor leads into the water of the pit, but for a grate that
/// lifts out of it. The front is cut open and glazed.
/// </summary>
internal static class Plan
{
    public const float Voxel = 0.125f;
    public const uint ChunkSize = 16;
    public const int Width = 176, Height = 84, Depth = 40;

    /// <summary>Where the works end and the yard outside begins, and how high the yard lies.</summary>
    public const int End = 160, Yard = 10;
    private const int Back = 2, Front = 39;
    private const int LowFloor = 22, HighFloor = 34, Ceiling = 58, Roof = 60, Rim = 80;
    private const int Wall = 64, WallEnd = 66, CaveWall = 122, CaveWallEnd = 128;
    private const int DoorNear = 14, DoorFar = 5, DoorTop = HighFloor + 17, StairDepth = 2, PitSteps = 9;

    public static readonly Box Tank = new(4, Roof, Back, 62, Rim - 2, Front);
    public static readonly Box PumpHall = new(2, HighFloor, Back, Wall, Ceiling, Front);
    public static readonly Box LowHall = new(WallEnd, LowFloor, Back, CaveWall, Ceiling, Front);
    public static readonly Box Cave = new(CaveWallEnd, LowFloor, Back, End - 2, Ceiling - 6, Front);
    /// <summary>The tunnel under the wall to the cave, with the pits that lead down to it.</summary>
    public static readonly Box Tunnel = new(110, 2, 20, 138, 18, Front);
    private static readonly Box PitDown = new(110, 18, 20, 120, LowFloor, Front), PitUp = new(128, 18, 20, 138, LowFloor, Front);
    /// <summary>The doorway between the halls, which a sluice gate shuts.</summary>
    public static readonly Box Doorway = new(Wall, HighFloor, DoorFar, WallEnd, DoorTop, DoorNear);
    /// <summary>A hole in the cave's outer wall, above what the tunnel holds.</summary>
    public static readonly Box Outlet = new(End - 2, LowFloor + 2, 18, End, LowFloor + 8, 30);

    /// <summary>The iron in the lower hall's floor, the grate in it, and what of it reaches under the pit's water.</summary>
    public static readonly Box Rail = new(70, LowFloor - 1, 30, 84, LowFloor, 35), Grate = Rail with { X0 = 84, X1 = 88 };
    private static readonly Box RailOn = Rail with { X0 = 88, X1 = 92 }, RailDown = Rail with { X0 = 90, X1 = 94, Y0 = LowFloor - 2, Y1 = LowFloor - 1 };

    /// <summary>All that lies under the lower hall's and the cave's floor: the tunnel, its pits and their steps.</summary>
    public static readonly Box Under = Tunnel with { X0 = Tunnel.X0 - StairDepth * PitSteps, X1 = Tunnel.X1 + StairDepth * PitSteps, Y1 = LowFloor };

    /// <summary>Steps out of the pits, a voxel each: to the left of the one, to the right of the other.</summary>
    private static readonly Box[] Steps = [.. Enumerable.Range(0, PitSteps).SelectMany(step => (Box[])
    [
        PitDown with { X0 = PitDown.X0 - StairDepth * (step + 1), X1 = PitDown.X0 - StairDepth * step, Y0 = LowFloor - PitSteps + step },
        PitUp with { X0 = PitUp.X1 + StairDepth * step, X1 = PitUp.X1 + StairDepth * (step + 1), Y0 = LowFloor - PitSteps + step },
    ])];

    /// <summary>What is there from the start, still: the tank's water, and what fills the tunnel to just under the floor.</summary>
    public static readonly Box[] Still =
        [Tank with { Y1 = Rim - 6 }, .. ((Box[])[Tunnel, PitDown, PitUp, .. Steps]).Select(box => box with { Y1 = Math.Min(box.Y1, LowFloor - 1) })];

    /// <summary>What the holes, once shot, are cut from. The rest is too hard.</summary>
    public static bool Breaks(Stuff stuff) => stuff is Stuff.Concrete;

    /// <summary>Later boxes are cut from, or built into, the earlier ones.</summary>
    private static readonly (Box Box, Stuff? Stuff)[] Built =
    [
        (new(0, 0, 0, End, Ceiling, Front), Stuff.Rock),
        (new(End, 0, 0, Width, Yard, Front), Stuff.Rock),
        (new(0, HighFloor - 4, 0, WallEnd, Roof, Front), Stuff.Hull),
        (new(0, HighFloor - 2, 0, Wall, HighFloor, Front), Stuff.Tiles),
        (new(0, Ceiling, 0, End, Roof, Front), Stuff.Concrete),
        (PumpHall, null),
        (new(Wall, HighFloor, 0, WallEnd, Roof, Front), Stuff.Concrete),
        (new(2, HighFloor, Back, 3, HighFloor + 1, Front), Stuff.Hazard),
        // The lower hall, its floor and its back wall.
        (new(WallEnd, LowFloor - 4, 0, CaveWall, LowFloor, Front), Stuff.Tiles),
        (new(WallEnd, LowFloor, 0, CaveWall, Roof, Back), Stuff.Plaster),
        (LowHall, null),
        (Cave, null),
        (Tunnel, null),
        (PitDown, null),
        (PitUp, null),
        .. Steps.Select(step => (step, (Stuff?)null)),
        (Outlet, null),
        (Rail, Stuff.Iron),
        (Grate, null),
        (RailOn, Stuff.Iron),
        (RailDown, Stuff.Iron),
        // The tank.
        (new(2, Roof, 0, Wall, Rim, Front), Stuff.Hull),
        (Tank, null),
        (Doorway, null),
    ];

    public static Dictionary<VoxelAddress, Stuff> Build()
    {
        Dictionary<VoxelAddress, Stuff> voxels = [];
        foreach ((Box box, Stuff? stuff) in Built)
            foreach (VoxelAddress at in box.Voxels())
                if (stuff is { } made) voxels[at] = made;
                else voxels.Remove(at);
        // Stairs from the doorway down into the lower hall.
        for (int step = 0; step < HighFloor - LowFloor; step++)
            foreach (VoxelAddress at in new Box(WallEnd + step * StairDepth, LowFloor, Back, WallEnd + (step + 1) * StairDepth, HighFloor - step, DoorNear + 2).Voxels())
                voxels[at] = Stuff.Hull;
        // The cave's walls are rough: lumps on the back wall and the ceiling.
        foreach (VoxelAddress at in Cave.Voxels())
        {
            float back = at.Z - Cave.Z0, top = Cave.Y1 - 1 - at.Y, side = Cave.X1 - 1 - at.X;
            float lump = 7 * Lumps(at.X, at.Y, at.Z);
            if ((MathF.Min(back, top) < lump || side < lump / 2) && !NearOutlet(at)) voxels[at] = Stuff.Rock;
        }
        // The front: glass before the rooms, and the works cut through elsewhere.
        for (int x = 0; x < Width; x++)
            for (int y = 0; y < Rim; y++)
                if (voxels.TryGetValue(new(x, y, Front - 1), out Stuff cut)) voxels[new(x, y, Front)] = cut;
                else if (x < End && (y < Roof || x < Wall)) voxels[new(x, y, Front)] = Stuff.Glass;
        return voxels;
    }

    private static bool NearOutlet(VoxelAddress at) =>
        at.X > Cave.X1 - 8 && at.Y >= Outlet.Y0 - 2 && at.Y < Outlet.Y1 + 2 && at.Z >= Outlet.Z0 - 2 && at.Z < Outlet.Z1 + 2;

    /// <summary>Smooth from 0 to 1, and different every metre or so.</summary>
    private static float Lumps(float x, float y, float z) =>
        (MathF.Sin(x * 0.41f + 1.3f * MathF.Sin(z * 0.23f)) + MathF.Sin(y * 0.53f + 1.1f * MathF.Sin(x * 0.19f)) + MathF.Sin(z * 0.37f + y * 0.21f) + 3) / 6;
}
