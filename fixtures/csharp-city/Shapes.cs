using System.Numerics;
using Rusty.Engine;

namespace CsharpCity;

/// <summary>Gathers faces for one mesh, sorted by the material that draws them.</summary>
internal sealed class Shapes
{
    /// <summary>A texture covers this many metres.</summary>
    private const float TextureMetres = 2;

    private readonly List<Vector3> positions = [], normals = [];
    private readonly List<Vector2> uvs = [];
    private readonly SortedDictionary<uint, List<uint>> indices = [];

    /// <summary>A flat face of three or four corners, anticlockwise from the side it is seen from.</summary>
    public void Face(Surface surface, params ReadOnlySpan<Vector3> corners)
    {
        Vector3 normal = Vector3.Normalize(Vector3.Cross(corners[1] - corners[0], corners[2] - corners[0]));
        Vector3 across = MathF.Abs(normal.X) > 0.7f ? Vector3.UnitZ : Vector3.UnitX;
        Vector3 up = Vector3.Normalize(Vector3.Cross(normal, across));
        uint first = (uint)positions.Count;
        foreach (Vector3 corner in corners)
        {
            positions.Add(corner);
            normals.Add(normal);
            uvs.Add(new Vector2(Vector3.Dot(corner, across), Vector3.Dot(corner, up)) / TextureMetres);
        }
        if (!indices.TryGetValue((uint)surface, out List<uint>? faces)) indices[(uint)surface] = faces = [];
        for (uint corner = 2; corner < corners.Length; corner++) faces.AddRange([first, first + corner - 1, first + corner]);
    }

    public void Box(Surface surface, Vector3 center, Vector3 size)
    {
        Vector3 half = size / 2;
        Vector3 At(float x, float y, float z) => center + new Vector3(x, y, z) * half;
        Face(surface, At(1, -1, 1), At(1, -1, -1), At(1, 1, -1), At(1, 1, 1));
        Face(surface, At(-1, -1, -1), At(-1, -1, 1), At(-1, 1, 1), At(-1, 1, -1));
        Face(surface, At(-1, 1, 1), At(1, 1, 1), At(1, 1, -1), At(-1, 1, -1));
        Face(surface, At(-1, -1, -1), At(1, -1, -1), At(1, -1, 1), At(-1, -1, 1));
        Face(surface, At(-1, -1, 1), At(1, -1, 1), At(1, 1, 1), At(-1, 1, 1));
        Face(surface, At(1, -1, -1), At(-1, -1, -1), At(-1, 1, -1), At(1, 1, -1));
    }

    /// <summary>A round upright shape through rings of a radius at a height, from the ground up.</summary>
    public void Turned(Surface surface, int sides, params ReadOnlySpan<(float Radius, float Height)> rings)
    {
        for (int ring = 1; ring < rings.Length; ring++)
        for (int side = 0; side < sides; side++)
        {
            Vector3 low = At(side, rings[ring - 1]), lowNext = At(side + 1, rings[ring - 1]);
            Vector3 high = At(side, rings[ring]), highNext = At(side + 1, rings[ring]);
            if (rings[ring - 1].Radius == 0) Face(surface, low, highNext, high);
            else if (rings[ring].Radius == 0) Face(surface, low, lowNext, high);
            else Face(surface, low, lowNext, highNext, high);
        }

        Vector3 At(int side, (float Radius, float Height) ring)
        {
            (float sin, float cos) = MathF.SinCos(MathF.Tau * side / sides);
            return new(sin * ring.Radius, ring.Height, cos * ring.Radius);
        }
    }

    /// <summary>The mesh, and how many materials it draws with.</summary>
    public (MeshResourceCreateRequest Mesh, int Parts) Mesh(Func<Surface, Material> material)
    {
        List<uint> all = [];
        List<MeshGroup> groups = [];
        foreach ((uint slot, List<uint> faces) in indices)
        {
            groups.Add(new(slot, (uint)all.Count, (uint)faces.Count));
            all.AddRange(faces);
        }
        return (new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), all.ToArray(), groups.ToArray(),
            groups.Select(group => new MeshMaterialBinding(group.MaterialSlot, material((Surface)group.MaterialSlot))).ToArray()), groups.Count);
    }
}
