using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Heightfields;

namespace CsharpSoftGround;

/// <summary>
/// Crates that fall into the ground and leave their shape in it. They land on what of the soft ground a crate does not press
/// away, so they come to rest part of the way down.
/// </summary>
internal sealed class Crates : IDisposable
{
    /// <summary>The share of the soft ground's depth left under a crate.</summary>
    private const float Left = 0.5f;
    private const float Reach = 64, Mass = 40;
    private const ulong FirstCrate = 9_000;
    private const int Most = 24;
    private static readonly Vector3 Half = new(0.32f, 0.24f, 0.4f);

    private readonly IEngineContext engine;
    private readonly SpatialSession session;
    private readonly HeightfieldCollider floor;
    private readonly HeightfieldColliderStreamer floorStreamer;
    private readonly DynamicsWorld world;
    private readonly List<DynamicsBody> bodies = [];
    private readonly List<AppearanceFact> facts = [];
    private readonly Appearance look;

    public Crates(IEngineContext engine, Appearance look)
    {
        (this.engine, this.look) = (engine, look);
        session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        floor = engine.Spatial.CreateHeightfieldCollider(new(session, Land.Tile, Land.Cell, Reach, default));
        floorStreamer = new(engine.Spatial, floor, new LandSampler(Left));
        engine.Spatial.SetHeightfieldColliderFocuses(new(floor, new HeightfieldColliderFocus[] { new(0, 0) }));
        world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new(0, -9.81f, 0)));
    }

    public IReadOnlyList<AppearanceFact> Facts => facts;

    public void Drop(Vector3 at, Vector3 velocity, float turn)
    {
        if (bodies.Count == Most)
        {
            bodies[0].Dispose();
            bodies.RemoveAt(0);
        }
        Quaternion tumble = Quaternion.CreateFromYawPitchRoll(turn, turn * 0.7f, turn * 1.3f);
        bodies.Add(engine.Dynamics.CreateCuboidBody(new(world, new DynamicsCuboidBodyConfig(new(at, tumble, Vector3.One), Half,
            new DynamicsBodyProperties(Mass, default, velocity, new(turn, 0.4f, -turn), default, 0.1f, 1.5f, 1, 0.9f, 0.05f, uint.MaxValue, uint.MaxValue, true, false, false)))));
    }

    public void Step(float seconds, Tracks tracks)
    {
        facts.Clear();
        if (bodies.Count == 0) return;
        engine.Dynamics.BindWorldCollision(new(world, session));
        ReadOnlySpan<DynamicsBodyFact> now = engine.Dynamics.StepAndRead(new(world, seconds, 1, default, bodies.ToArray())).Bodies.Span;
        for (int index = 0; index < now.Length; index++)
        {
            Transform at = now[index].Readout.Transform;
            float lowest = 0;
            foreach (Vector3 axis in (Vector3[])[Vector3.UnitX * Half.X, Vector3.UnitY * Half.Y, Vector3.UnitZ * Half.Z]) lowest += MathF.Abs(Vector3.Transform(axis, at.Rotation).Y);
            Vector3 middle = at.Translation;
            float sink = Land.Height(middle.X, middle.Z) + Land.Lies(middle.X, middle.Z).Depth - (middle.Y - lowest);
            if (sink > 0 && !now[index].Readout.Sleeping) tracks.Lay(middle, at.Rotation, Half, sink);
            // The board it is drawn as stands on its origin.
            Vector3 foot = middle - Vector3.Transform(Vector3.UnitY * Half.Y, at.Rotation);
            facts.Add(new(FirstCrate + (ulong)index, false, 0, new(foot, at.Rotation, new(Half.X, Half.Y * 2, Half.Z)), look, true, RenderLayer.Scene, ShadowCasting.Cast));
        }
    }

    /// <summary>Its floor comes in tile by tile.</summary>
    public void Update() => floorStreamer.Update();

    public void Clear()
    {
        foreach (DynamicsBody body in bodies) body.Dispose();
        bodies.Clear();
        facts.Clear();
    }

    public void Dispose()
    {
        Clear();
        world.Dispose();
        floorStreamer.Dispose();
        floor.Dispose();
        session.Dispose();
    }
}
