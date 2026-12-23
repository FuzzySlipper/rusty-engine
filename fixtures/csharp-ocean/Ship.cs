using System.Numerics;
using Rusty.Engine;

namespace CsharpOcean;

/// <summary>
/// An open 18 m boat that floats by its hull. The hull it floats by, the planks it is drawn with and the
/// dry space inside it all come from one form.
/// </summary>
internal sealed class Ship : IDisposable
{
    private const float Beam = 5.6f, Depth = 3.4f, Length = 18, Draft = 1.3f, Planking = 0.18f;
    private const float RollGyration = 0.38f, PitchGyration = 0.25f, MassHeight = 1.2f;
    private const float Gravity = 9.81f;
    private const int Stations = 24, Strakes = 6;
    private static readonly HullForm Hull = new(Vector3.Zero, new(Beam / 2, Depth / 2, Length / 2), Bow: 0.08f, Stern: 0.7f, Floor: 0.6f);

    private readonly IEngineContext engine;
    private readonly DynamicsWorld world;
    private readonly DynamicsBody body;
    private readonly Appearance planks;
    private readonly ulong objectId;

    public Ship(IEngineContext engine, Ocean ocean, ulong objectId, Vector3 at, Quaternion heading, Material wood)
    {
        this.engine = engine;
        this.objectId = objectId;
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -Gravity, 0)));
        HullDisplacement laden = Hull.At(Draft);
        float mass = DynamicsOceanEntry.SeaWaterDensity * laden.Volume;
        float roll = mass * MathF.Pow(RollGyration * Beam, 2), pitch = mass * MathF.Pow(PitchGyration * Length, 2);
        body = engine.Dynamics.CreateBody(new DynamicsCreateBodyRequest(world, new DynamicsBodyConfig(
            new Transform(at with { Y = at.Y + Depth / 2 - Draft }, heading, Vector3.One), Hull.HalfExtents, mass,
            new DynamicsMassPolicy(DynamicsMassPolicyKind.Explicit, new DynamicsExplicitMassProperties(
                laden.Center with { Y = MassHeight - Depth / 2 }, new Vector3(pitch, pitch, roll), Quaternion.Identity)), default, GravityScale: 1)));
        engine.Dynamics.SetHull(body, Hull.Cells(along: 9, up: 2, across: 3), DynamicsHullDrag.Ship);
        engine.Dynamics.SetWater(new DynamicsWaterRequest(world, ocean, new[] { body }));
        planks = engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(Planks(wood)));
        engine.Ocean.SetDryVolumes(objectId, Hull.Inside(Planking));
        Transform = new(at, heading, Vector3.One);
    }

    public Transform Transform { get; private set; }

    /// <summary>Where a place in the ship's own space is now.</summary>
    public Vector3 Place(Vector3 local) => Transform.Translation + Vector3.Transform(local, Transform.Rotation);

    public AppearanceFact Sail(float seconds, uint steps)
    {
        if (steps > 0)
        {
            DynamicsStepAndReadResult stepped = engine.Dynamics.StepAndRead(
                new(world, seconds, steps, ReadOnlyMemory<DynamicsAction>.Empty, new[] { body }));
            Transform = stepped.Bodies.Span[0].Readout.Transform;
        }
        return new(objectId, false, 0, Transform, planks, true, RenderLayer.Scene);
    }

    public void Dispose()
    {
        engine.Ocean.SetDryVolumes(objectId);
        body.Dispose();
        world.Dispose();
    }

    /// <summary>The outside of the form, the inside of its planking, and the gunwale between them.</summary>
    private static MeshResourceCreateRequest Planks(Material wood)
    {
        List<Vector3> positions = [], normals = [];
        List<Vector2> uvs = [];
        List<uint> indices = [];
        void Quad(Vector3 a, Vector3 b, Vector3 c, Vector3 d)
        {
            Vector3 normal = Vector3.Cross(b - a, d - a) + Vector3.Cross(c - b, a - b);
            if (normal.LengthSquared() < 1e-9f) return;
            uint first = (uint)positions.Count;
            positions.AddRange([a, b, c, d]);
            normals.AddRange(Enumerable.Repeat(Vector3.Normalize(normal), 4));
            uvs.AddRange([new(a.Z, a.Y), new(b.Z, b.Y), new(c.Z, c.Y), new(d.Z, d.Y)]);
            indices.AddRange([first, first + 1, first + 2, first, first + 2, first + 3]);
        }

        OceanDryVolume inside = Hull.Inside(Planking);
        Vector3 Outer(float side, float y, float z) => On(Hull.Center, Hull.HalfExtents, Hull.Stern, Hull.Bow, Hull.Floor, side, y, z);
        Vector3 Inner(float side, float y, float z) =>
            On(inside.Center, inside.HalfExtents, inside.Ends.X, inside.Ends.Y, inside.Floor, side, y, z);
        for (int s = 0; s < Stations; s++)
        {
            float z = 2f * s / Stations - 1, next = 2f * (s + 1) / Stations - 1;
            for (int r = 0; r < Strakes; r++)
            {
                float y = 2f * r / Strakes - 1, up = 2f * (r + 1) / Strakes - 1;
                Quad(Outer(1, y, next), Outer(1, y, z), Outer(1, up, z), Outer(1, up, next));
                Quad(Outer(-1, y, z), Outer(-1, y, next), Outer(-1, up, next), Outer(-1, up, z));
                Quad(Inner(1, y, z), Inner(1, y, next), Inner(1, up, next), Inner(1, up, z));
                Quad(Inner(-1, y, next), Inner(-1, y, z), Inner(-1, up, z), Inner(-1, up, next));
            }
            Quad(Outer(-1, -1, z), Outer(1, -1, z), Outer(1, -1, next), Outer(-1, -1, next));
            Quad(Inner(-1, -1, next), Inner(1, -1, next), Inner(1, -1, z), Inner(-1, -1, z));
            foreach (float side in (float[])[1, -1])
            {
                Vector3 a = Outer(side, 1, z), b = Outer(side, 1, next), c = Inner(side, 1, next), d = Inner(side, 1, z);
                if (side > 0) Quad(a, d, c, b);
                else Quad(a, b, c, d);
            }
        }
        foreach (float end in (float[])[-1, 1])
        {
            for (int r = 0; r < Strakes; r++)
            {
                float y = 2f * r / Strakes - 1, up = 2f * (r + 1) / Strakes - 1;
                Quad(Outer(-end, y, end), Outer(end, y, end), Outer(end, up, end), Outer(-end, up, end));
                Quad(Inner(end, y, end), Inner(-end, y, end), Inner(-end, up, end), Inner(end, up, end));
            }
            Quad(Outer(-end, 1, end), Outer(end, 1, end), Inner(end, 1, end), Inner(-end, 1, end));
        }
        return new(positions.ToArray(), normals.ToArray(), uvs.ToArray(), indices.ToArray(),
            new MeshGroup[] { new(0, 0, (uint)indices.Count) }, new MeshMaterialBinding[] { new(0, wood) });
    }

    /// <summary>A place on a form's side: <paramref name="y"/> and <paramref name="z"/> run from -1 to 1 up and along it.</summary>
    private static Vector3 On(Vector3 center, Vector3 half, float stern, float bow, float floor, float side, float y, float z)
    {
        float width = (1 - (1 - (z > 0 ? bow : stern)) * z * z) * float.Lerp(floor, 1, 0.5f * y + 0.5f);
        return center + half * new Vector3(side * width, y, z);
    }
}
