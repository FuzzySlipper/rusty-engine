using System.Numerics;
using Rusty.Engine;
using Rusty.Engine.Testing;

/// <summary>
/// A pillar whose drawing is left to the Engine: meshes while it stands, its top a volume as it falls,
/// and meshes again once it lies. Neither change is one the product sees in its physics.
/// </summary>
internal sealed class Resting
{
    private const uint Concrete = 1;
    private const double CellSize = 0.125;
    private const float Density = 2000;
    private const float StepSeconds = 1f / 60;
    private const int MostSteps = 900;
    private static readonly VoxelBodyCell PillarSize = new(8, 24, 8);
    private static readonly VoxelBodyCell GroundSize = new(64, 2, 64);

    private Material? _concrete;
    private VoxelBodyPresentation? _presentation;
    private DynamicsWorld? _world;
    private VoxelBody? _ground;
    private VoxelBody? _pillar;
    private VoxelBody? _top;
    private DynamicsBody? _loose;
    private VoxelBodyReadout _lies;

    /// <summary>The pillar and the ground it falls on, each standing on its own support.</summary>
    public void Build(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        _concrete = engine.Graphics.CreateMaterial(new(new Color(0.6f, 0.6f, 0.6f, 1), default, 0.9f, new Color(1, 1, 1, 1),
            Vector3.Zero, 0, false));
        _presentation = bodies.CreatePresentation(new VoxelBodyPresentationCreateRequest(
            new VoxelSceneMaterialBinding[] { new(Concrete, _concrete) }) with { Drawing = VoxelBodyDrawing.Automatic });
        _world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        _ground = Standing(engine, GroundSize, new Vector3(-4, -0.25f, -4));
        _pillar = Standing(engine, PillarSize, Vector3.Zero);
    }

    /// <summary>What stands is meshes; the top is cut off with a blow that pitches it over.</summary>
    public void Cut(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        Check.That(bodies.ReadPresentation(_presentation!) is { BodyCount: 2, MeshedCount: 2, WaitingCount: 0 },
            "both stand, and are meshes");
        VoxelBodyBrush slab = VoxelBodyBrush.Box(new Vector3(0.5f, 1.0625f, 0.5f), new Vector3(1, 0.0625f, 1), Quaternion.Identity);
        VoxelBodyEditResult cut = bodies.Edit(new VoxelBodyEditRequest(_pillar!, slab) with
        {
            Impulses = new[] { new VoxelBodyImpulse(new Vector3(0, 2.8f, 0.5f), new Vector3(4000, 0, 0)) },
        });
        Check.That(cut.Pieces.Length == 1, "the top is loose");
        _top = bodies.Take(cut.Pieces.Span[0].Body);
        _loose = bodies.TakeDynamicsBody(_top);
    }

    /// <summary>One step of its fall. Returns whether it sleeps.</summary>
    public bool Fall(IEngineContext engine)
    {
        VoxelBodyPresentationReadout drawn = engine.VoxelBodies.ReadPresentation(_presentation!);
        Check.That(drawn is { BodyCount: 3, MeshedCount: 2 }, "what falls is a volume beside what stands");
        engine.Dynamics.Step(new(_world!, StepSeconds, 1, default));
        _lies = engine.VoxelBodies.Read(_top!);
        return engine.Dynamics.Read(new(_loose!)).Sleeping;
    }

    /// <summary>A step of its rest. Returns whether it is meshes.</summary>
    public bool Rest(IEngineContext engine)
    {
        engine.Dynamics.Step(new(_world!, StepSeconds, 1, default));
        DynamicsReadout loose = engine.Dynamics.Read(new(_loose!));
        VoxelBodyReadout lies = engine.VoxelBodies.Read(_top!);
        Check.That(loose.Sleeping && lies == _lies, "it sleeps on where it lies, the body it was");
        return engine.VoxelBodies.ReadPresentation(_presentation!).MeshedCount == 3;
    }

    /// <summary>A push that keeps it moving. Returns whether it is a volume again.</summary>
    public bool Shove(IEngineContext engine)
    {
        DynamicsAction push = new(_loose!, new Vector3(0, 0, 30000), default, default, default, true);
        engine.Dynamics.Step(new(_world!, StepSeconds, 1, new[] { push }));
        return engine.VoxelBodies.ReadPresentation(_presentation!).MeshedCount == 2;
    }

    /// <summary>Everything is let go in one call.</summary>
    public void TakeDown(IEngineContext engine)
    {
        _presentation!.Dispose();
        _concrete!.Dispose();
        _loose!.Dispose();
        _top!.Dispose();
        _pillar!.Dispose();
        _ground!.Dispose();
        _world!.Dispose();
    }

    /// <summary>Makes <paramref name="step"/> once a call until it holds. Returns the calls that took.</summary>
    public static int Until(EngineTestHost host, Func<IEngineContext, bool> step, string what)
    {
        for (int calls = 1; calls <= MostSteps; calls++)
        {
            bool holds = false;
            host.Call(engine => { holds = step(engine); });
            if (holds) return calls;
        }
        throw new InvalidOperationException($"Not in {MostSteps} calls: {what}.");
    }

    private VoxelBody Standing(IEngineContext engine, VoxelBodyCell size, Vector3 at)
    {
        uint[] cells = new uint[size.X * size.Y * size.Z];
        Array.Fill(cells, Concrete);
        VoxelBodyRegion foot = new(default, size with { Y = 1 });
        VoxelBody body = engine.VoxelBodies.Create(new(size, CellSize, at, cells, new[] { foot }));
        engine.VoxelBodies.Bind(new(body, _world!, Density));
        engine.VoxelBodies.Show(new(_presentation!, body));
        return body;
    }
}
