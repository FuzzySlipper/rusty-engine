using System.Numerics;
using Rusty.Engine;

namespace CsharpVoyage;

/// <summary>
/// Gathers faces for one mesh, sorted by the material that draws them, and for the body it is drawn on what is
/// solid of it.
/// </summary>
internal sealed class Shapes(BodyShape? body = null)
{
    private readonly List<Vector3> positions = [], normals = [];
    private readonly List<Vector2> uvs = [];
    private readonly SortedDictionary<uint, List<uint>> indices = [];

    /// <summary>A flat four-sided face, its corners anticlockwise from the side it is seen from.</summary>
    public void Face(uint material, Vector3 a, Vector3 b, Vector3 c, Vector3 d)
    {
        // A face that narrows to an edge still has two corners apart to take a normal from.
        Vector3 normal = Vector3.Cross(c - a, d - b);
        if (normal.LengthSquared() < 1e-10f) return;
        normal = Vector3.Normalize(normal);
        uint first = (uint)positions.Count;
        positions.AddRange([a, b, c, d]);
        normals.AddRange([normal, normal, normal, normal]);
        // Planks run along the hull.
        Vector3 along = MathF.Abs(normal.Z) > 0.7f ? Vector3.UnitX : Vector3.UnitZ, up = MathF.Abs(normal.Y) > 0.7f ? Vector3.UnitX : Vector3.UnitY;
        foreach (Vector3 corner in (Vector3[])[a, b, c, d]) uvs.Add(new(Vector3.Dot(corner, along), Vector3.Dot(corner, up)));
        Of(material).AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
    }

    public void Box(uint material, Vector3 center, Vector3 half) => Box(material, center, half, Quaternion.Identity);

    public void Box(uint material, Vector3 center, Vector3 half, Quaternion turn)
    {
        Vector3 At(float x, float y, float z) => center + Vector3.Transform(new Vector3(x, y, z) * half, turn);
        Face(material, At(1, -1, 1), At(1, -1, -1), At(1, 1, -1), At(1, 1, 1));
        Face(material, At(-1, -1, -1), At(-1, -1, 1), At(-1, 1, 1), At(-1, 1, -1));
        Face(material, At(-1, 1, 1), At(1, 1, 1), At(1, 1, -1), At(-1, 1, -1));
        Face(material, At(-1, -1, -1), At(1, -1, -1), At(1, -1, 1), At(-1, -1, 1));
        Face(material, At(-1, -1, 1), At(1, -1, 1), At(1, 1, 1), At(-1, 1, 1));
        Face(material, At(1, -1, -1), At(-1, -1, -1), At(-1, 1, -1), At(1, 1, -1));
    }

    /// <summary>A box to run into as well.</summary>
    public void Solid(uint material, Vector3 center, Vector3 half) => Solid(material, center, half, Quaternion.Identity);

    public void Solid(uint material, Vector3 center, Vector3 half, Quaternion turn)
    {
        Box(material, center, half, turn);
        body?.Box(center, half, turn);
    }

    /// <summary>A post to run into as well.</summary>
    public void SolidPost(uint material, Vector3 foot, float height, float radius, float topRadius, int sides = 12)
    {
        Post(material, foot, height, radius, topRadius, sides);
        body?.Cylinder(foot, foot + Vector3.UnitY * height, (radius + topRadius) / 2);
    }

    /// <summary>A round upright post, narrowing from its foot to its top and closed at both.</summary>
    public void Post(uint material, Vector3 foot, float height, float radius, float topRadius, int sides = 12)
    {
        Vector3 top = foot + Vector3.UnitY * height;
        for (int side = 0; side < sides; side++)
        {
            (float sin, float cos) = MathF.SinCos(MathF.Tau * side / sides);
            (float nextSin, float nextCos) = MathF.SinCos(MathF.Tau * (side + 1) / sides);
            Vector3 from = new(sin, 0, cos), to = new(nextSin, 0, nextCos);
            Face(material, foot + from * radius, foot + to * radius, top + to * topRadius, top + from * topRadius);
            Face(material, top, top + from * topRadius, top + to * topRadius, top);
            Face(material, foot, foot + to * radius, foot + from * radius, foot);
        }
    }

    public MeshResourceCreateRequest Mesh(params Material[] materials)
    {
        List<uint> all = [];
        List<MeshGroup> groups = [];
        foreach ((uint material, List<uint> faces) in indices)
        {
            groups.Add(new(material, (uint)all.Count, (uint)faces.Count));
            all.AddRange(faces);
        }
        return new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), all.ToArray(), groups.ToArray(),
            groups.Select(group => new MeshMaterialBinding(group.MaterialSlot, materials[group.MaterialSlot])).ToArray());
    }

    private List<uint> Of(uint material)
    {
        if (!indices.TryGetValue(material, out List<uint>? faces)) indices[material] = faces = [];
        return faces;
    }
}
