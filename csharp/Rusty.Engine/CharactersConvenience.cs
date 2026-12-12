using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct CharacterSoftGarmentResult
{
    /// <summary>
    /// This garment as a <see cref="DynamicsSoftBodyRequest.Surface"/> in <paramref name="world"/>
    /// weighing <paramref name="mass"/> kg: its particles placed by <paramref name="placement"/>
    /// (the body instance's placement, as its rest stands there) with their texture coordinates
    /// and triangles. Hold it to the body with
    /// <c>new DynamicsSoftBodyJointAttachmentsRequest(softBody, instance, Attachments, false)</c>,
    /// whose offsets are already in their joints' frames.
    /// </summary>
    public DynamicsSoftBodyRequest Surface(DynamicsWorld world, Matrix4x4 placement, float mass)
    {
        ReadOnlySpan<CharacterSoftParticle> particles = Particles.Span;
        var positions = new Vector3[particles.Length];
        var uvs = new Vector2[particles.Length];
        for (int index = 0; index < particles.Length; index++)
        {
            positions[index] = Vector3.Transform(particles[index].Position, placement);
            uvs[index] = particles[index].Uv;
        }
        ReadOnlySpan<CharacterSoftTriangle> triangles = Triangles.Span;
        var indices = new uint[triangles.Length * 3];
        for (int index = 0; index < triangles.Length; index++)
        {
            indices[index * 3] = triangles[index].A;
            indices[index * 3 + 1] = triangles[index].B;
            indices[index * 3 + 2] = triangles[index].C;
        }
        return DynamicsSoftBodyRequest.Surface(world, positions, uvs, indices, mass);
    }
}
