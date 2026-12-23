using System.Numerics;
using Rusty.Engine;

namespace CsharpVoyage;

/// <summary>
/// The buoys that mark the way out: small bodies floated by their own shape, each moored to the bed by a
/// slack line, red to the west of the channel and green to the east.
/// </summary>
internal sealed class ChannelBuoys : IDisposable
{
    private const ulong FirstId = 100;
    private const float Radius = 0.75f, HalfHeight = 0.55f, Mass = 1450, KeelHeight = -0.75f, Slack = 1.25f;
    private const float WaterDrag = 0.9f, WaterSpinDrag = 1.6f;
    private static readonly Vector2[] Places = [new(-42, 150), new(42, 150), new(-46, 40), new(46, 40), new(-60, -90), new(60, -90)];

    private readonly IEngineContext engine;
    private readonly DynamicsBody[] bodies;
    private readonly Appearance red, green;
    private readonly Transform[] poses;

    public ChannelBuoys(IEngineContext engine, DynamicsWorld world)
    {
        this.engine = engine;
        red = Look(new(0.62f, 0.09f, 0.07f), new(6, 0.3f, 0.1f));
        green = Look(new(0.07f, 0.38f, 0.20f), new(0.2f, 5, 1));
        DynamicsMassPolicy low = new(DynamicsMassPolicyKind.Explicit, new DynamicsExplicitMassProperties(
            new(0, KeelHeight, 0), new Vector3(0.55f, 0.35f, 0.55f) * Mass, Quaternion.Identity));
        bodies = Places.Select(place => engine.Dynamics.CreateCapsuleBody(new(world, new(new(new(place.X, 0, place.Y), Quaternion.Identity, Vector3.One),
            HalfHeight, Radius, new DynamicsBodyProperties(Mass, low, Vector3.Zero, Vector3.Zero, default, 0, 0, 1, 0.4f, 0.1f, uint.MaxValue, uint.MaxValue, true, false, false))))).ToArray();
        poses = new Transform[bodies.Length];
        for (int i = 0; i < bodies.Length; i++)
        {
            float bed = Coastline.Height(Places[i].X, Places[i].Y);
            engine.Dynamics.SetFixedTether(new(world, bodies[i], new(0, -HalfHeight - Radius, 0), new(Places[i].X, bed, Places[i].Y),
                new DynamicsTetherConfig(FirstId + (ulong)i, -bed * Slack, -bed * Slack, 0, false)));
        }
        Follow();
    }

    /// <summary>Drag for a body without a hull is its water entry's.</summary>
    public static DynamicsOceanEntry Water(Ocean ocean) => new(ocean) { LinearDrag = WaterDrag, AngularDrag = WaterSpinDrag };

    public IEnumerable<DynamicsBody> Bodies => bodies;

    public void Follow()
    {
        for (int i = 0; i < bodies.Length; i++) poses[i] = engine.Dynamics.Read(new(bodies[i])).Transform;
    }

    public IEnumerable<AppearanceFact> Facts() => poses.Select((pose, i) =>
        new AppearanceFact(FirstId + (ulong)i, false, 0, pose, i % 2 == 0 ? red : green, true, RenderLayer.Scene, ShadowCasting.Cast));

    public void Dispose()
    {
        foreach (DynamicsBody body in bodies) body.Dispose();
    }

    private Appearance Look(Vector3 paint, Vector3 light)
    {
        Color white = new(1, 1, 1, 1);
        Material coat = engine.Graphics.CreateMaterial(new(new(paint.X, paint.Y, paint.Z, 1), default, 0.45f, white, Vector3.Zero, 0, false));
        Material iron = engine.Graphics.CreateMaterial(new(Color.FromSrgb(0.2f, 0.2f, 0.2f), default, 0.5f, white, Vector3.Zero, 0, false));
        Material lamp = engine.Graphics.CreateMaterial(new(new(0, 0, 0, 1), default, 1, white, light, 1, false));
        Shapes shape = new();
        shape.Post(0, new(0, -HalfHeight - Radius, 0), Radius * 0.6f, Radius * 0.3f, Radius, 20);
        shape.Post(0, new(0, -HalfHeight - Radius * 0.4f, 0), 2 * HalfHeight + Radius * 0.6f, Radius, Radius, 20);
        for (int leg = 0; leg < 4; leg++)
        {
            (float sin, float cos) = MathF.SinCos(MathF.Tau * (leg + 0.5f) / 4);
            shape.Box(1, new(sin * 0.32f, HalfHeight + 0.95f, cos * 0.32f), new(0.03f, 0.8f, 0.03f));
        }
        shape.Box(0, new(0, HalfHeight + 1.8f, 0), new(0.36f, 0.05f, 0.36f));
        shape.Post(2, new(0, HalfHeight + 1.85f, 0), 0.22f, 0.09f, 0.07f, 10);
        return engine.Graphics.CreateMeshAppearance(engine.Graphics.CreateMeshResource(shape.Mesh(coat, iron, lamp)));
    }
}
