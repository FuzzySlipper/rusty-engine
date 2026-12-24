using System.Numerics;
using Rusty.Engine;

/// <summary>
/// The same pillar in a Dynamics world: aimed at, shot in two, and followed as its top falls onto a
/// box and the ground, is shot again where it lies, and comes to rest.
/// </summary>
internal static class Falling
{
    private const uint Concrete = 1;
    private const float CellSize = 0.125f;
    private const float Density = 2000;
    private const float CellMass = Density * CellSize * CellSize * CellSize;
    private const float StepSeconds = 1f / 60;
    private const int MostSteps = 900;
    private static readonly VoxelBodyCell PillarSize = new(10, 24, 10);
    /// <summary>A blow near the top, to pitch it over the way it goes.</summary>
    private static readonly VoxelBodyImpulse Blow = new(new Vector3(0, 2.6f, 0.625f), new Vector3(9000, 0, 0));

    public static void Run(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        IDynamicsService dynamics = engine.Dynamics;
        using SpatialSession ground = Ground(engine);
        using DynamicsWorld world = dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        dynamics.BindWorldCollision(new(world, ground));
        using DynamicsBody box = dynamics.CreateBody(new(world, new DynamicsBodyConfig(
            new Transform(new Vector3(2.2f, 0.25f, 0.6f), Quaternion.Identity, Vector3.One), new Vector3(0.25f), 50,
            default, default, 1)));

        uint[] cells = new uint[PillarSize.X * PillarSize.Y * PillarSize.Z];
        Array.Fill(cells, Concrete);
        VoxelBodyRegion foot = new(default, PillarSize with { Y = 1 });
        using VoxelBody pillar = bodies.Create(new(PillarSize, CellSize, Vector3.Zero, cells, new[] { foot }));
        DynamicsBody standing = bodies.Bind(new(pillar, world, Density));
        Check.Refused(() => bodies.Bind(new(pillar, world, Density)), "a body that is in a world already");
        Check.Refused(() => dynamics.UpdateBody(new(standing, default)), "a mass for a body that weighs what its cells do");
        Check.Near(dynamics.Read(new(standing)).MassProperties.Mass, cells.Length * CellMass, "it weighs what its cells do");

        // Aim, and cut it through where the ray meets it.
        DynamicsRayHit aimed = dynamics.CastRay(new(world, new Vector3(-5, 1.375f, 0.6f), Vector3.UnitX, 20));
        Check.That(aimed.Hit && aimed.VoxelBody == pillar && aimed.Cell == new VoxelBodyCell(0, 11, 4)
            && aimed.Body == standing, "the shot meets the pillar's near side");
        Check.Near(aimed.Distance, 5, "five metres off");
        VoxelBodyBrush[] slab = [VoxelBodyBrush.Box(aimed.Point, new Vector3(2, 0.125f, 2), Quaternion.Identity)];
        VoxelBodyEditResult cut = bodies.Edit(new VoxelBodyEditRequest(pillar, slab) with { Impulses = new[] { Blow } });
        Check.That(cut.DestroyedCount == 200 && cut.Pieces.Length == 1, "two layers went and the top is loose");
        VoxelBodyPiece top = cut.Pieces.Span[0];
        using VoxelBody piece = bodies.Take(top.Body);
        DynamicsBody loose = bodies.TakeDynamicsBody(piece);
        Check.That(top.DynamicsBody == loose && bodies.Read(piece).DynamicsBody == loose, "it is in the same world");
        float mass = top.State.SolidCount * CellMass;
        DynamicsReadout pushed = dynamics.Read(new(loose));
        Check.Near(pushed.MassProperties.Mass, mass, "it took its cells' weight along");
        Check.Near(pushed.LinearVelocity.X, Blow.Impulse.X / mass, "and all of the blow");
        Check.That(dynamics.Read(new(standing)).LinearVelocity == Vector3.Zero, "the stump took none");
        Check.That(!dynamics.CastRay(new(world, new Vector3(-5, 1.375f, 0.6f), Vector3.UnitX, 20)).Hit,
            "the next shot goes through where the cells were");

        // A chip off its corner.
        VoxelBodyBrush Dent(uint x, uint y, uint z) => VoxelBodyBrush.Sphere(
            new Vector3(x + 0.5f, y + 0.5f, z + 0.5f) * CellSize, 0.01f).InBody();
        VoxelBodyCell corner = new(top.Size.X - 1, top.Size.Y - 1, top.Size.Z - 1);
        VoxelBodyEditResult chipped = bodies.Edit(new VoxelBodyEditRequest(piece, new[]
        {
            Dent(corner.X - 1, corner.Y, corner.Z), Dent(corner.X, corner.Y - 1, corner.Z), Dent(corner.X, corner.Y, corner.Z - 1),
        }) with { RubbleBelow = 8 });
        Check.That(chipped.Rubble.Length == 1 && chipped.Rubble.Span[0].SolidCount == 1, "one cell came off");
        Vector3 fromCenter = chipped.Rubble.Span[0].Center - (pushed.Transform.Translation + pushed.MassProperties.CenterOfMass);
        Check.That(Vector3.Distance(chipped.Rubble.Span[0].Velocity,
                pushed.LinearVelocity + Vector3.Cross(pushed.AngularVelocity, fromCenter)) < 0.01f,
            "it flies on as the matter there was moving");

        // It falls, hits the box and the ground, and comes to rest.
        float struck = 0, landed = 0;
        int steps = Settle(dynamics, world, loose, contacts =>
        {
            foreach (DynamicsContact contact in contacts)
            {
                bool ofPiece = contact.First == loose || contact.Second == loose;
                if (ofPiece && contact.Environment) landed = MathF.Max(landed, contact.ImpulseMagnitude);
                if (ofPiece && (contact.First == box || contact.Second == box)) struck = MathF.Max(struck, contact.ImpulseMagnitude);
            }
        });
        VoxelBodyReadout lies = bodies.Read(piece);
        Console.WriteLine($"The top came to rest after {steps} steps at {lies.Transform.Translation}, turned {lies.Transform.Rotation}; "
            + $"hardest blow to the box {struck:F0} N s and to the ground {landed:F0} N s.");
        Check.That(steps < MostSteps && struck > 0 && landed > 0, "it hit the box and the ground and came to rest");
        Check.That(lies.State.PoseRevision > top.State.PoseRevision && lies.Transform.Translation.X > 1, "it fell away from the stump");
        Check.That(bodies.Read(pillar).Transform.Translation == Vector3.Zero, "which still stands");

        // Shot again where it lies: the hit names the cell, whatever way it is turned.
        Vector3 middle = lies.Transform.Translation + Vector3.Transform(
            dynamics.Read(new(loose)).MassProperties.CenterOfMass, lies.Transform.Rotation);
        DynamicsRayHit above = dynamics.CastRay(new(world, middle + new Vector3(0, 5, 0), -Vector3.UnitY, 10));
        Vector3 back = lies.Transform.Translation + Vector3.Transform(above.LocalPoint, lies.Transform.Rotation);
        Check.That(above.VoxelBody == piece && above.Normal.Y > 0.9f && Vector3.Distance(back, above.Point) < 1e-4f,
            "the ray meets the piece's upper side");
        VoxelBodyEditResult again = bodies.Edit(new(piece, VoxelBodyBrush.Sphere(above.Point, 0.3f)));
        Check.That(again.DestroyedCount > 10 && again.After.Present
            && bodies.ReadCells(piece).Span[(int)Index(above.Cell, lies.Size)].MaterialSlot == 0, "the cell it met is gone");
        DynamicsRayHit deeper = dynamics.CastRay(new(world, middle + new Vector3(0, 5, 0), -Vector3.UnitY, 10));
        Check.That(deeper.Distance > above.Distance + 0.2f, "the next shot goes into the hole");
        Check.Near(dynamics.Read(new(loose)).MassProperties.Mass, again.After.SolidCount * CellMass, "it is lighter by what went");

        // The stump's foot goes, so nothing holds it.
        VoxelBodyEditResult freed = bodies.Edit(new(pillar,
            VoxelBodyBrush.Box(new Vector3(0.625f, 0, 0.625f), new Vector3(2, 0.1f, 2), Quaternion.Identity)));
        Check.That(!freed.Before.Moving && freed.After.Moving && freed.Pieces.IsEmpty, "its support went");
        Settle(dynamics, world, standing, _ => { });
        VoxelBodyReadout dropped = bodies.Read(pillar);
        Check.That(MathF.Abs(dropped.Transform.Translation.Y + CellSize) < 0.02f, "it dropped by the layer that went");

        // Out of the world and back, where it was.
        standing.Dispose();
        VoxelBodyReadout outside = bodies.Read(pillar);
        Check.That(outside.DynamicsBody == default && outside.Transform == dropped.Transform, "it stays where it last stood");
        using DynamicsBody returned = bodies.Bind(new(pillar, world, Density));
        Vector3 aside = new(-4, 0, 0);
        bodies.SetPose(new(pillar, new Transform(aside, Quaternion.Identity, Vector3.One)));
        Check.That(dynamics.Read(new(returned)).Transform.Translation == aside, "moving it moves what collides");

        // The last of the piece goes, and its body with it.
        int before = dynamics.ReadWorld(new(world)).Bodies.Length;
        VoxelBodyEditResult finished = bodies.Edit(new(piece, VoxelBodyBrush.Sphere(middle, 10)));
        Check.That(!finished.After.Present && dynamics.ReadWorld(new(world)).Bodies.Length == before - 1,
            "nothing of it is left to collide with");
        loose.Dispose();
        pillar.Dispose();
        Check.That(dynamics.ReadWorld(new(world)).Bodies.Length == before - 2, "nor of the pillar");
    }

    /// <summary>Steps until the body sleeps. Returns how many steps that took.</summary>
    private static int Settle(IDynamicsService dynamics, DynamicsWorld world, DynamicsBody body, ContactsReader read)
    {
        for (int step = 1; step <= MostSteps; step++)
        {
            dynamics.Step(new(world, StepSeconds, 1, default));
            read(dynamics.ReadWorld(new(world)).Contacts.Span);
            if (dynamics.Read(new(body)).Sleeping) return step;
        }
        return MostSteps;
    }

    private delegate void ContactsReader(ReadOnlySpan<DynamicsContact> contacts);

    /// <summary>Ground a metre thick with its top at zero.</summary>
    /// <summary>Ground with its top at 0.</summary>
    public static SpatialSession Ground(IEngineContext engine)
    {
        SpatialSession session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        VoxelEdit[] slab = (from x in Enumerable.Range(-12, 24)
                            from z in Enumerable.Range(-12, 24)
                            select new VoxelEdit(VoxelEditKind.Set, new VoxelAddress(x, -1, z), Concrete)).ToArray();
        engine.Voxel.ApplyEdits(new(session, slab));
        return session;
    }

    private static uint Index(VoxelBodyCell cell, VoxelBodyCell size) => cell.X + size.X * (cell.Y + size.Y * cell.Z);
}
