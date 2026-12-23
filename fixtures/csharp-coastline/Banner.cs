using System.Numerics;
using CsharpVoyage;
using Rusty.Engine;

namespace CsharpCoastline;

/// <summary>A flag in the ship's own world, its hoist held by a mast that rolls with her or by one ashore.</summary>
internal sealed class Banner : IDisposable
{
    private const uint Columns = 15, Rows = 9, ExtraSubsteps = 3;
    private const float Cell = 0.115f, Mass = 0.35f, Thickness = 0.02f;

    private readonly IEngineContext engine;
    private readonly DynamicsSoftBody cloth;
    private readonly ulong id;
    private readonly Appearance look;

    private Banner(IEngineContext engine, DynamicsWorld world, ulong id, Material dye, Vector3 head, Vector3 along, Vector3 down, DynamicsBody? mast)
    {
        (this.engine, this.id) = (engine, id);
        DynamicsSoftBodyRequest shape = DynamicsSoftBodyRequest.Cloth(world, head, along * Cell, down * Cell, Columns, Rows, Mass)
            with { ParticleRadius = Thickness, ExtraSubsteps = ExtraSubsteps, CollisionMask = 0 };
        uint[] hoist = [.. Enumerable.Range(0, (int)Rows).Select(row => shape.ClothParticle(0, (uint)row))];
        cloth = engine.Dynamics.CreateSoftBody(mast is null ? shape with { Pinned = hoist } : shape);
        if (mast is not null) engine.Dynamics.SetSoftBodyBodyAttachments(new(cloth, hoist.Select(particle => new DynamicsSoftBodyBodyAttachment(particle, mast)).ToArray()));
        look = engine.Dynamics.CreateSoftBodyAppearance(new(cloth, dye, true));
    }

    internal static Material Dye(IGraphicsService graphics)
    {
        Color white = new(1, 1, 1, 1);
        return graphics.CreateMaterial(new MaterialRequest(white, graphics.OpenResource(new("flag.png", TextureFilter.Linear, TextureWrap.Clamp)).Handle, 0.8f, white, Vector3.Zero, 0, false));
    }

    /// <summary>At the head of a ship's mast.</summary>
    internal static Banner Aloft(IEngineContext engine, DynamicsWorld world, ulong id, Material dye, Coaster ship)
    {
        Vector3 head = new(0.12f, CoasterLook.DeckHeight + 8.75f, 7.9f);
        return new(engine, world, id, dye, ship.Aboard(head), Vector3.Transform(Vector3.UnitX, ship.Pose.Rotation), Vector3.Transform(-Vector3.UnitY, ship.Pose.Rotation), ship.Body);
    }

    internal static Banner Ashore(IEngineContext engine, DynamicsWorld world, ulong id, Material dye, Vector3 head) =>
        new(engine, world, id, dye, head, Vector3.UnitX, -Vector3.UnitY, null);

    internal void Blow(Vector2 wind) => engine.Dynamics.SetSoftBodyForces(DynamicsSoftBodyForcesRequest.Blowing(cloth, new(wind.X, 0, wind.Y)));

    /// <summary>How far its longest thread is stretched over its rest length.</summary>
    internal float Stretch => engine.Dynamics.ReadSoftBody(cloth).MaxStretch;

    /// <summary>Its vertices are in the world.</summary>
    internal AppearanceFact Fact() => new(id, false, 0, new(Vector3.Zero, Quaternion.Identity, Vector3.One), look, true, RenderLayer.Scene, ShadowCasting.Cast);

    public void Dispose()
    {
        look.Dispose();
        cloth.Dispose();
    }
}
