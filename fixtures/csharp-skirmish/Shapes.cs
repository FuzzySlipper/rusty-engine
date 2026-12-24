using System.Numerics;
using Rusty.Engine;

namespace CsharpSkirmish;

/// <summary>What men, guns and huts are made of.</summary>
internal enum Stuff : uint { Red, Blue, White, Grey, Black, Skin, Wood, Steel, Bronze, Horse, Stone, Water, Coal }

/// <summary>One mesh of round limbs and boxes, sorted by what they are made of.</summary>
internal sealed class Shapes
{
    private readonly List<Vector3> positions = [], normals = [];
    private readonly SortedDictionary<Stuff, List<uint>> indices = [];

    /// <summary>A round limb through points, each as thick as its radius, closed at both ends.</summary>
    internal Shapes Limb(Stuff stuff, int sides, params ReadOnlySpan<(Vector3 At, float Radius)> line)
    {
        Vector3 ahead = Vector3.Normalize(line[^1].At - line[0].At);
        Vector3 side = Vector3.Normalize(Vector3.Cross(ahead, MathF.Abs(ahead.Y) > 0.8f ? Vector3.UnitX : Vector3.UnitY));
        Vector3 other = Vector3.Cross(ahead, side);
        List<uint> faces = Of(stuff);
        uint first = (uint)positions.Count, row = (uint)sides;
        for (int ring = 0; ring < line.Length; ring++)
        {
            (Vector3 At, float Radius) before = line[Math.Max(ring - 1, 0)], after = line[Math.Min(ring + 1, line.Length - 1)];
            // Leaning out where it widens toward its start.
            float slope = (before.Radius - after.Radius) / MathF.Max(Vector3.Distance(before.At, after.At), 1e-4f);
            for (int step = 0; step < sides; step++)
            {
                (float sin, float cos) = MathF.SinCos(MathF.Tau * step / sides);
                Vector3 outward = side * cos + other * sin;
                positions.Add(line[ring].At + outward * line[ring].Radius);
                normals.Add(Vector3.Normalize(outward + ahead * slope));
            }
        }
        for (uint ring = 0; ring + 1 < line.Length; ring++)
        for (uint step = 0; step < row; step++)
        {
            uint a = first + ring * row + step, b = first + ring * row + (step + 1) % row;
            faces.AddRange([a, b, b + row, a, b + row, a + row]);
        }
        Cap(line[0], -ahead, first, false);
        Cap(line[^1], ahead, first + (uint)(line.Length - 1) * row, true);
        return this;

        void Cap((Vector3 At, float Radius) end, Vector3 normal, uint rim, bool front)
        {
            uint centre = (uint)positions.Count;
            positions.Add(end.At);
            normals.Add(normal);
            for (uint step = 0; step < row; step++)
            {
                positions.Add(positions[(int)(rim + step)]);
                normals.Add(normal);
            }
            for (uint step = 0; step < row; step++)
            {
                uint a = centre + 1 + step, b = centre + 1 + (step + 1) % row;
                faces.AddRange(front ? [centre, a, b] : [centre, b, a]);
            }
        }
    }

    internal Shapes Ball(Stuff stuff, Vector3 at, float radius, float tall = 1)
    {
        Span<(Vector3, float)> rings = stackalloc (Vector3, float)[7];
        for (int ring = 0; ring < rings.Length; ring++)
        {
            float angle = MathF.PI * (ring + 0.35f) / (rings.Length - 0.3f);
            rings[ring] = (at - Vector3.UnitY * MathF.Cos(angle) * radius * tall, MathF.Sin(angle) * radius);
        }
        return Limb(stuff, 12, rings);
    }

    internal Shapes Box(Stuff stuff, Vector3 centre, Vector3 size) => Box(stuff, centre, size, Quaternion.Identity);

    internal Shapes Box(Stuff stuff, Vector3 centre, Vector3 size, Quaternion turn)
    {
        List<uint> faces = Of(stuff);
        foreach (Vector3 axis in (Vector3[])[Vector3.UnitX, Vector3.UnitY, Vector3.UnitZ])
        foreach (float way in (float[])[-1, 1])
        {
            Vector3 normal = axis * way, up = axis == Vector3.UnitY ? Vector3.UnitZ : Vector3.UnitY, right = Vector3.Cross(up, normal);
            uint first = (uint)positions.Count;
            foreach ((float x, float y) in ((float, float)[])[(-1, -1), (1, -1), (1, 1), (-1, 1)])
            {
                positions.Add(centre + Vector3.Transform((normal + right * x + up * y) * size / 2, turn));
                normals.Add(Vector3.Transform(normal, turn));
            }
            faces.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
        return this;
    }

    /// <summary>A spoked wheel standing along z, its hub at <paramref name="hub"/>.</summary>
    internal Shapes Wheel(Vector3 hub, float radius, int spokes)
    {
        const int Rim = 20;
        Vector3 At(int step) => hub + radius * new Vector3(0, MathF.Cos(MathF.Tau * step / Rim), MathF.Sin(MathF.Tau * step / Rim));
        for (int step = 0; step < Rim; step++)
            Box(Stuff.Wood, (At(step) + At(step + 1)) / 2, new(0.07f, 0.08f, Vector3.Distance(At(step), At(step + 1)) * 1.12f),
                Quaternion.CreateFromAxisAngle(Vector3.UnitX, MathF.Tau * (step + 0.5f) / Rim));
        for (int spoke = 0; spoke < spokes; spoke++)
        {
            (float sin, float cos) = MathF.SinCos(MathF.Tau * spoke / spokes);
            Limb(Stuff.Wood, 6, (hub, 0.03f), (hub + radius * new Vector3(0, cos, sin), 0.022f));
        }
        return Limb(Stuff.Wood, 10, (hub - Vector3.UnitX * 0.12f, 0.08f), (hub + Vector3.UnitX * 0.12f, 0.08f));
    }

    internal MeshResourceCreateRequest Mesh(IReadOnlyDictionary<Stuff, Material> materials)
    {
        List<uint> all = [];
        List<MeshGroup> groups = [];
        foreach ((Stuff stuff, List<uint> faces) in indices)
        {
            groups.Add(new((uint)stuff, (uint)all.Count, (uint)faces.Count));
            all.AddRange(faces);
        }
        return new(positions.ToArray(), normals.ToArray(), new Vector2[positions.Count], all.ToArray(), groups.ToArray(),
            indices.Keys.Select(stuff => new MeshMaterialBinding((uint)stuff, materials[stuff])).ToArray());
    }

    private List<uint> Of(Stuff stuff)
    {
        if (!indices.TryGetValue(stuff, out List<uint>? faces)) indices[stuff] = faces = [];
        return faces;
    }
}
