using System.Numerics;
using Rusty.Engine;

namespace CsharpQuarter;

internal static class Shapes
{
    /// <summary>A cube a metre large with the whole of a material's picture on each side.</summary>
    public static Appearance Block(IEngineContext engine, List<IDisposable> owned, Material material) => Build(engine, owned, [(Vector3.Zero, Vector3.One)], material);

    /// <summary>Boxes in one mesh, by their middle and size, each side with its picture by the metre unless the box is a metre large.</summary>
    public static Appearance Build(IEngineContext engine, List<IDisposable> owned, (Vector3 At, Vector3 Size)[] boxes, Material material)
    {
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<uint> indices = [];
        foreach ((Vector3 middle, Vector3 size) in boxes)
            foreach (Vector3 normal in (Vector3[])[Vector3.UnitX, -Vector3.UnitX, Vector3.UnitY, -Vector3.UnitY, Vector3.UnitZ, -Vector3.UnitZ])
            {
                uint first = (uint)positions.Count;
                Vector3 up = normal.Y != 0 ? Vector3.UnitZ : Vector3.UnitY, right = Vector3.Cross(up, normal);
                Vector2 span = new(MathF.Abs(Vector3.Dot(right, size)), MathF.Abs(Vector3.Dot(up, size)));
                foreach (Vector2 corner in (Vector2[])[new(-1, -1), new(1, -1), new(1, 1), new(-1, 1)])
                {
                    positions.Add(middle + (normal + right * corner.X + up * corner.Y) / 2 * size);
                    normals.Add(normal);
                    uvs.Add(new Vector2((corner.X + 1) / 2, (1 - corner.Y) / 2) * span);
                }
                indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
            }
        MeshResource mesh = engine.Graphics.CreateMeshResource(new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), indices.ToArray(),
            new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, material) }));
        owned.Add(mesh);
        Appearance look = engine.Graphics.CreateMeshAppearance(mesh);
        owned.Add(look);
        return look;
    }
}
