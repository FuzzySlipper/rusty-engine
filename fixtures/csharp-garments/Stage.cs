using System.Numerics;
using Rusty.Engine;

namespace CsharpGarments;

/// <summary>What she walks on: a tiled floor, a seat, and stairs up to a landing, as one mesh.</summary>
internal sealed class Stage : IDisposable
{
    private const uint Floor = 0, Tile = 1, Stone = 2, Wood = 3;
    private const int Tiles = 24;
    private const float TileSide = 1, FloorDepth = .2f, SeatHeight = .44f, SeatSide = .5f, LandingLength = 6;
    private static readonly Color[] Colours =
        [new(.30f, .32f, .34f, 1), new(.38f, .40f, .42f, 1), new(.46f, .43f, .38f, 1), new(.24f, .13f, .06f, 1)];

    private readonly List<Vector3> positions = [], normals = [];
    private readonly List<uint>[] faces = [[], [], [], []];
    private readonly Material[] materials;
    private readonly MeshResource mesh;

    public Appearance Look { get; }

    public Stage(IGraphicsService graphics)
    {
        materials = [.. Colours.Select(colour => graphics.CreateMaterial(new MaterialRequest(colour, default, .8f, new(1, 1, 1, 1), Vector3.Zero, 0, false)))];
        for (int x = -Tiles; x < Tiles; x++)
        for (int z = -Tiles; z < Tiles; z++)
            Box((x + z) % 2 == 0 ? Floor : Tile, new Vector3(x + .5f, -FloorDepth / 2, z + .5f) * new Vector3(TileSide, 1, TileSide), new(TileSide, FloorDepth, TileSide), 0);
        Box(Wood, Route.Seat.At + Vector3.UnitY * SeatHeight / 2, new(SeatSide, SeatHeight, SeatSide), Route.Seat.Yaw);
        (Vector3 at, float yaw) = Route.Stairs;
        Vector3 along = new(MathF.Sin(yaw), 0, MathF.Cos(yaw));
        for (int step = 0; step < Route.Steps; step++)
        {
            float length = (Route.Steps - step) * Route.Tread + LandingLength;
            Box(Stone, at + along * (step * Route.Tread + length / 2) + Vector3.UnitY * ((step + .5f) * Route.Rise), new(Route.StairsWidth, Route.Rise, length), yaw);
        }
        List<uint> all = [];
        List<MeshGroup> groups = [];
        for (uint slot = 0; slot < faces.Length; slot++)
        {
            groups.Add(new(slot, (uint)all.Count, (uint)faces[slot].Count));
            all.AddRange(faces[slot]);
        }
        mesh = graphics.CreateMeshResource(new(positions.ToArray(), normals.ToArray(), new Vector2[positions.Count], all.ToArray(), groups.ToArray(),
            materials.Select((material, slot) => new MeshMaterialBinding((uint)slot, material)).ToArray()));
        Look = graphics.CreateMeshAppearance(mesh);
    }

    private void Box(uint slot, Vector3 middle, Vector3 size, float yaw)
    {
        Quaternion turn = Quaternion.CreateFromAxisAngle(Vector3.UnitY, yaw);
        foreach (Vector3 outward in (ReadOnlySpan<Vector3>)[Vector3.UnitX, -Vector3.UnitX, Vector3.UnitY, -Vector3.UnitY, Vector3.UnitZ, -Vector3.UnitZ])
        {
            Vector3 across = MathF.Abs(outward.Y) > 0 ? Vector3.UnitX : Vector3.UnitY, up = Vector3.Cross(outward, across);
            uint first = (uint)positions.Count;
            foreach ((float a, float b) in (ReadOnlySpan<(float, float)>)[(-1, -1), (1, -1), (1, 1), (-1, 1)])
            {
                positions.Add(middle + Vector3.Transform((outward + a * across + b * up) * size / 2, turn));
                normals.Add(Vector3.Transform(outward, turn));
            }
            faces[slot].AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
    }

    public void Dispose()
    {
        Look.Dispose();
        mesh.Dispose();
        foreach (Material material in materials) material.Dispose();
    }
}
