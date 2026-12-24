using System.Numerics;
using Rusty.Engine;

/// <summary>A beam that drops into water which was set before there was a beam, and is cut through where it floats.</summary>
internal static class Floating
{
    private const uint Wood = 1;
    private const float CellSize = 0.125f, Density = 500, Surface = 2, StepSeconds = 1f / 60;
    private const int Steps = 1200;
    private static readonly VoxelBodyCell Size = new(32, 4, 4);

    public static void Run(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        IDynamicsService dynamics = engine.Dynamics;
        using DynamicsWorld world = dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        dynamics.SetWater(new DynamicsWaterRequest(world, new[] { DynamicsWaterPlane.Still(new(-50), new(50), Surface) }));

        uint[] cells = new uint[Size.X * Size.Y * Size.Z];
        Array.Fill(cells, Wood);
        using VoxelBody beam = bodies.Create(new(Size, CellSize, new Vector3(0, Surface + 0.5f, 0), cells));
        using DynamicsBody whole = bodies.Bind(new(beam, world, Density));
        Pass(dynamics, world);
        Check.That(Afloat(whole), "the beam floats, which came after the water");

        Vector3 middle = Middle(dynamics.Read(new(whole)));
        VoxelBodyEditResult cut = bodies.Edit(new VoxelBodyEditRequest(beam,
            VoxelBodyBrush.Box(middle, new Vector3(0.125f, 2, 2), Quaternion.Identity)));
        Check.That(cut.Pieces.Length == 1, "it is in two");
        using VoxelBody piece = bodies.Take(cut.Pieces.Span[0].Body);
        using DynamicsBody half = bodies.TakeDynamicsBody(piece);
        Pass(dynamics, world);
        Check.That(Afloat(whole) && Afloat(half), "both halves float");
        Console.WriteLine($"A beam cut through afloat: its halves lie at {Middle(dynamics.Read(new(whole)))} and {Middle(dynamics.Read(new(half)))}.");

        // Half as dense as water, it lies with its middle at the surface, give or take how it is turned.
        bool Afloat(DynamicsBody body) => MathF.Abs(Middle(dynamics.Read(new(body))).Y - Surface) < CellSize;
    }

    private static Vector3 Middle(DynamicsReadout body) =>
        body.Transform.Translation + Vector3.Transform(body.MassProperties.CenterOfMass, body.Transform.Rotation);

    private static void Pass(IDynamicsService dynamics, DynamicsWorld world)
    {
        for (int step = 0; step < Steps; step++) dynamics.Step(new(world, StepSeconds, 1, default));
    }
}
