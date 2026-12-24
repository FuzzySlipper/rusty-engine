using System;
using System.Collections.Generic;
using System.Numerics;

namespace Rusty.Engine;

/// <summary>
/// What one body collides as when a single box, ball or capsule is not enough: shapes placed in the body's
/// space, added one after another. The body may be hollow.
/// </summary>
public sealed class BodyShape
{
    private readonly List<DynamicsPart> parts = [];
    private readonly List<Vector3> points = [];

    /// <summary>The shapes added so far.</summary>
    public int Count => parts.Count;

    public BodyShape Box(Vector3 center, Vector3 halfExtents) => Box(center, halfExtents, Quaternion.Identity);

    public BodyShape Box(Vector3 center, Vector3 halfExtents, Quaternion rotation) =>
        Add(new(DynamicsPartShape.Box, center, rotation, halfExtents, 0, 0, 0, 0));

    public BodyShape Sphere(Vector3 center, float radius) =>
        Add(new(DynamicsPartShape.Sphere, center, Quaternion.Identity, default, 0, radius, 0, 0));

    /// <summary>A pole with round ends, whose centres are <paramref name="from"/> and <paramref name="to"/>.</summary>
    public BodyShape Capsule(Vector3 from, Vector3 to, float radius) => Along(DynamicsPartShape.Capsule, from, to, radius);

    /// <summary>A pole that ends flat at <paramref name="from"/> and at <paramref name="to"/>: a log, a mast, a barrel.</summary>
    public BodyShape Cylinder(Vector3 from, Vector3 to, float radius) => Along(DynamicsPartShape.Cylinder, from, to, radius);

    /// <summary>
    /// The convex hull of <paramref name="corners"/>: the smallest shape without dents that holds them all.
    /// A curved or hollow thing takes several.
    /// </summary>
    public BodyShape Convex(params ReadOnlySpan<Vector3> corners)
    {
        var first = (uint)points.Count;
        points.AddRange(corners);
        return Add(new(DynamicsPartShape.Convex, default, Quaternion.Identity, default, 0, 0, first, (uint)corners.Length));
    }

    /// <summary>The body: these shapes with <paramref name="properties"/>, its origin at <paramref name="transform"/>.</summary>
    public DynamicsCreateCompoundBodyRequest Request(DynamicsWorld world, Transform transform, DynamicsBodyProperties properties) =>
        new(world, transform, parts.ToArray(), points.ToArray(), properties);

    private BodyShape Along(DynamicsPartShape shape, Vector3 from, Vector3 to, float radius)
    {
        Vector3 along = to - from;
        float length = along.Length();
        // The shortest turn from the shape's own axis; straight down is half a turn about any level one.
        Quaternion turn = length > 0 && along.Y > -(1 - Straight) * length
            ? Quaternion.Normalize(new(Vector3.Cross(Vector3.UnitY, along / length), 1 + along.Y / length))
            : new(length > 0 ? Vector3.UnitX : default, length > 0 ? 0 : 1);
        return Add(new(shape, (from + to) / 2, turn, default, length / 2, radius, 0, 0));
    }

    private BodyShape Add(DynamicsPart part)
    {
        parts.Add(part);
        return this;
    }

    private const float Straight = 1e-6f;
}

public static class BodyShapeConvenience
{
    /// <summary>Creates one body made of the shapes of <paramref name="shape"/>.</summary>
    public static DynamicsBody CreateBody(this IDynamicsService dynamics, DynamicsWorld world, Transform transform,
        BodyShape shape, DynamicsBodyProperties properties) =>
        dynamics.CreateCompoundBody(shape.Request(world, transform, properties));
}
