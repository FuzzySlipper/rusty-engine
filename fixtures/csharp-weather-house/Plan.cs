using System.Numerics;
using Rusty.Engine;

namespace CsharpWeatherHouse;

/// <summary>What the cottage is of, by material slot.</summary>
internal enum Of : uint { Stone = 1, Boards = 2, Turf = 3, Glass = 4, Door = 5 }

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

/// <summary>
/// A cottage of two rooms on a lawn, in voxels of an eighth of a metre: a door at each end, a hearth whose flue goes up
/// through the stack, and a pitched roof. Its floor lies a step under its doorsills. The wall towards the viewer is
/// glass, which is in the place and not drawn. The place goes on for some metres of open air around it.
/// </summary>
internal static class Plan
{
    public const float Voxel = 0.125f;
    public const uint ChunkSize = 16;
    public const int Width = 128, Height = 64, Depth = 72, Lawn = 4;

    private const int West = 32, East = 80, Back = 12, Front = 52, Thick = 2, Floor = 2, Eaves = 24, Ridge = (Back + Front) / 2, Between = 58;

    public static readonly Box FrontDoor = new(West, Lawn, 28, West + Thick, 20, 36);
    public static readonly Box BackDoor = new(East - Thick, Lawn, 18, East, 20, 26);
    public static readonly Box Hall = new(West + Thick, Floor, Back + Thick, Between, Eaves, Front - Thick);
    public static readonly Box Chamber = new(Between + 1, Floor, Back + Thick, East - Thick, Eaves, Front - Thick);
    private static readonly Box Doorway = new(Between, Floor, 36, Between + 1, 18, 44);
    private static readonly Box Stack = new(40, Eaves, 16, 48, 44, 24);
    private static readonly Box Breast = new(39, Floor, Back + Thick, 49, Eaves, 24);
    /// <summary>The fireplace, whose mouth is lower and narrower than it is, which keeps the smoke in.</summary>
    private static readonly Box Hearth = new(41, Floor + 1, 17, 47, 11, 23), Mouth = new(42, Floor + 1, 23, 46, 8, 24);
    public static readonly Box Fire = new(42, Floor + 1, 18, 46, Floor + 4, 22);
    /// <summary>A window without glass beside the front door. A house with nothing open has no air to give its chimney.</summary>
    private static readonly Box Window = new(West, 11, 40, West + Thick, 15, 44);
    /// <summary>A sunken bath a voxel deep.</summary>
    private static readonly Box Bath = new(63, 1, 22, 73, Floor, 34);

    /// <summary>From the top of the hearth to over the stack.</summary>
    public static readonly Vector3 FlueFrom = new Vector3(44, 9.5f, 20) * Voxel, FlueTo = new Vector3(44, 45, 20) * Voxel;
    public const float Flue = 0.18f;

    /// <summary>A spot in the roof of the chamber.</summary>
    public static readonly Vector3 Aloft = new Vector3(68, 31, 28) * Voxel;

    /// <summary>The way out of either door, for who looks at the draught there.</summary>
    public static readonly Vector3 AtFront = FrontDoor.Middle + new Vector3(0.4f, 0, 0), AtBack = BackDoor.Middle - new Vector3(0.4f, 0, 0);

    public static Dictionary<VoxelAddress, Of> Build()
    {
        Dictionary<VoxelAddress, Of> voxels = [];
        void Fill(Box box, Of of) { foreach (VoxelAddress at in box.Voxels()) voxels[at] = of; }
        void Clear(Box box) { foreach (VoxelAddress at in box.Voxels()) voxels.Remove(at); }
        Fill(new(0, 0, 0, Width, Lawn, Depth), Of.Turf);
        Fill(new(West, 0, Back, East, Eaves, Front), Of.Stone);
        Fill(new(West, Floor, Front - Thick, East, Eaves, Front), Of.Glass);
        Clear(Hall);
        Clear(Chamber);
        Clear(Doorway);
        Clear(FrontDoor);
        Clear(BackDoor);
        Clear(Window);
        // The gables and the roof, a voxel up for every two along.
        for (int z = Back; z < Front; z++)
        {
            int up = Eaves + (Front - Ridge - (z < Ridge ? Ridge - 1 - z : z - Ridge)) / 2;
            Fill(new(West, Eaves, z, West + Thick, up, z + 1), Of.Stone);
            Fill(new(East - Thick, Eaves, z, East, up, z + 1), Of.Stone);
            Fill(new(Between, Eaves, z, Between + 1, up, z + 1), Of.Stone);
            Fill(new(West, up, z, East, up + Thick, z + 1), Of.Boards);
        }
        Fill(Breast, Of.Stone);
        Fill(Stack, Of.Stone);
        Clear(Hearth);
        Clear(Mouth);
        Clear(Bath);
        return voxels;
    }

    public static readonly SmokeMaterial[] Heat = [new((uint)Of.Boards, Conductivity: 0.15f, HeatCapacity: 800_000), new((uint)Of.Door, Conductivity: 0.15f, HeatCapacity: 800_000)];
}
