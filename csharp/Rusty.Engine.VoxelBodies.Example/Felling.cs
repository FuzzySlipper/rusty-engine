using System.Numerics;
using Rusty.Engine;

/// <summary>
/// A tree of a voxel scene: taken out as a body, sawn, dropped onto the ground and a box, and put
/// back into the scene as voxels where its two halves came to lie.
/// </summary>
internal static class Felling
{
    private const uint Soil = 1;
    private const uint Bark = 2;
    private const uint Moss = 3;
    private const float VoxelSize = 0.5f;
    private const float WoodDensity = 600;
    private const float StepSeconds = 1f / 60;
    private const int MostSteps = 1200;
    /// <summary>Two voxels wide and twelve high, on the soil.</summary>
    private static readonly VoxelBodySceneRegion Trunk = new(new VoxelAddress(0, 0, 0), new VoxelAddress(2, 12, 2));

    /// <summary>A section of a scene of cubes goes out and comes back without loss.</summary>
    public static void TakeAndReturn(IEngineContext engine)
    {
        using SpatialSession scene = engine.Spatial.CreateSession(new(VoxelSize, 16, VoxelSurfaceMode.GreedyCubes));
        VoxelEdit[] built = [.. Box(new(-3, 0, -3), new(3, 2, 3), Soil),
            .. Enumerable.Range(0, 4).Select(turns => new VoxelEdit(
                VoxelCellState.Encode((uint)turns, (uint)turns + 1), VoxelEditKind.Set, new VoxelAddress(turns - 2, 2, 0), Moss))];
        engine.Voxel.ApplyEdits(new(scene, built));
        VoxelReadout[] before = Read();

        // Across chunk borders, with some voxels turned and in another variant.
        VoxelBodyDetachReceipt taken = engine.VoxelBodies.Detach(new(scene, new VoxelBodySceneRegion(new(-2, 1, -2), new(2, 3, 2))));
        Check.That(taken.State.SolidCount == 20 && taken.ReconstructedCount == 0, "a slab and what stands on it, all of them cubes");
        Check.That(engine.Voxel.ReadScene(new(scene)).SolidVoxelCount == (ulong)(built.Length - 20), "they are the scene's no more");
        VoxelBodySettleResult back = engine.VoxelBodies.Settle(new(taken.Body, scene));
        Check.That(back.Settled && back.Placed.Length == 20 && back.Blocked.IsEmpty, "all of it is back");
        Check.That(Read().SequenceEqual(before), "and every voxel is what it was");

        VoxelReadout[] Read() => [.. built.Select(edit => engine.Voxel.Read(new(scene, edit.Address)))];
    }

    public static void Run(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        IDynamicsService dynamics = engine.Dynamics;
        using SpatialSession forest = engine.Spatial.CreateSession(new(VoxelSize, 16, VoxelSurfaceMode.GreedyCubes));
        VoxelEdit[] planted = [.. Box(new(-24, -2, -24), new(24, 0, 24), Soil), .. Box(Trunk.Min, Trunk.Max, Bark),
            new VoxelEdit(VoxelCellState.Encode(1, 5), VoxelEditKind.Set, new VoxelAddress(1, 4, 0), Moss)];
        ulong voxels = engine.Voxel.ApplyEdits(new(forest, planted)).SolidVoxelCount;
        using DynamicsWorld world = dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        dynamics.BindWorldCollision(new(world, forest));
        using DynamicsBody box = dynamics.CreateBody(new(world, new DynamicsBodyConfig(
            new Transform(new Vector3(3.5f, 0.25f, 0.5f), Quaternion.Identity, Vector3.One), new Vector3(0.25f), 40,
            default, default, 1)));

        // Only the wood of a region that takes in some soil. What is not there is not taken.
        VoxelBodySceneRegion around = new(new VoxelAddress(-3, -1, -3), new VoxelAddress(5, 12, 5));
        VoxelBodyDetachRequest wood = new VoxelBodyDetachRequest(forest, around) with { MaterialSlots = new[] { Bark, Moss } };
        VoxelBodyDetachReceipt felled = bodies.Detach(wood);
        Check.That(felled.State.SolidCount == 48 && felled.State.Moving && felled.ReconstructedCount == 0, "the trunk, and no soil");
        Check.That(felled.Scene.ChangedVoxels == 48 && felled.Scene.SolidVoxelCount == voxels - 48, "it left the scene in the same call");
        Check.That(bodies.Detach(wood).Body == default, "there is no second one to take");
        using VoxelBody trunk = bodies.Take(felled.Body);
        VoxelBodyReadout stood = bodies.Read(trunk);
        VoxelBodyCell mossy = new(1, 4, 0);
        Check.That(stood.AddressOf(default) == Trunk.Min && stood.Transform.Translation == Vector3.Zero
            && bodies.ReadCells(trunk).Span[(int)(mossy.X + stood.Size.X * (mossy.Y + stood.Size.Y * mossy.Z))]
                == new VoxelBodyCellValue(Moss, VoxelCellState.Encode(1, 5)), "every voxel is where it was, turns and variant included");

        // The scene the world collides with has a trunk no more, so the body does not start inside one.
        dynamics.BindWorldCollision(new(world, forest));
        DynamicsBody falling = bodies.Bind(new(trunk, world, WoodDensity));
        VoxelBodyEditResult sawn = bodies.Edit(new VoxelBodyEditRequest(trunk,
            VoxelBodyBrush.Box(new Vector3(0.5f, 3.25f, 0.5f), new Vector3(1, 0.2f, 1), Quaternion.Identity)) with
        {
            Impulses = new[] { new VoxelBodyImpulse(new Vector3(0, 5.5f, 0.5f), new Vector3(1800, 0, 0)) },
        });
        Check.That(sawn.DestroyedCount == 4 && sawn.Pieces.Length == 1, "sawn in two");
        VoxelBodyReference[] logs = [trunk, sawn.Pieces.Span[0].Body];
        // The stump end gets a push of its own.
        dynamics.ApplyPointImpulse(new(falling, new Vector3(0.5f, 2.9f, 0), new Vector3(0, 0, 900)));

        float struck = 0;
        int step = 0;
        bool resting = false;
        while (!resting && step++ < MostSteps)
        {
            dynamics.Step(new(world, StepSeconds, 1, default));
            DynamicsWorldResult now = dynamics.ReadWorld(new(world));
            foreach (DynamicsContact contact in now.Contacts.Span)
            {
                bool onBox = contact.First == box || contact.Second == box;
                if (onBox && !contact.Environment) struck = MathF.Max(struck, contact.ImpulseMagnitude);
            }
            resting = now.Bodies.ToArray().All(body => body.Readout.Sleeping);
        }
        Check.That(resting && struck > 0, "a log hit the box and all came to rest");

        // Back into the scene, where they lie.
        uint placed = 0;
        foreach (VoxelBodyReference log in logs)
        {
            VoxelBodyReadout lies = bodies.Read(log);
            VoxelBodySettleResult settled = bodies.Settle(new(log, forest));
            Check.That(settled.Placed.Length + settled.Blocked.Length == lies.State.SolidCount, "every cell has a place or a voxel in its way");
            if (!settled.Settled)
            {
                Check.That(!settled.Blocked.IsEmpty && bodies.Read(log).State == lies.State, "it is a body as before");
                settled = bodies.Settle(new(log, forest, DropBlocked: true));
            }
            Console.WriteLine($"A log of {lies.State.SolidCount} cells settled after {step} steps from {lies.Transform.Translation} "
                + $"to {settled.Transform.Translation}, {settled.Blocked.Length} of its cells blocked.");
            Check.That(settled.Settled && settled.Scene.ChangedVoxels == settled.Placed.Length && !bodies.Read(log).State.Present,
                "its cells are the scene's and it is a body no more");
            placed += (uint)settled.Placed.Length;
            Check.That(engine.Voxel.ReadScene(new(forest)).SolidVoxelCount == voxels - 48 + placed, "the scene has them once");
            foreach (VoxelBodySceneCell cell in settled.Placed.Span)
            {
                VoxelReadout voxel = engine.Voxel.Read(new(forest, cell.Address));
                Check.That(voxel.MaterialSlot == cell.Value.MaterialSlot, "as the result says");
            }
            Check.That(!bodies.Settle(new(log, forest)).Settled, "a body that is gone settles nowhere");
        }
        Check.That(dynamics.ReadWorld(new(world)).Bodies.Length == 1, "only the box is left to move");

        // A ball dropped on the settled wood stops on top of it.
        dynamics.BindWorldCollision(new(world, forest));
        VoxelAddress top = Highest(engine, forest);
        Vector3 above = new Vector3(top.X + 0.5f, top.Y + 4, top.Z + 0.5f) * VoxelSize;
        using DynamicsBody ball = dynamics.CreateBody(new(world, new DynamicsBodyConfig(
            new Transform(above, Quaternion.Identity, Vector3.One), new Vector3(0.1f), 1, default, default, 1)));
        dynamics.Step(new(world, StepSeconds, 120, default));
        Check.Near(dynamics.Read(new(ball)).Transform.Translation.Y, (top.Y + 1) * VoxelSize + 0.1f, "the settled wood holds it up");
    }

    /// <summary>What is in a body's way stays, and is named.</summary>
    public static void SettleOntoOthers(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        using SpatialSession scene = engine.Spatial.CreateSession(new(VoxelSize, 16, VoxelSurfaceMode.GreedyCubes));
        engine.Voxel.ApplyEdits(new(scene, Box(new(-4, -2, -4), new(4, 0, 4), Soil).ToArray()));
        uint[] cells = new uint[2 * 6 * 2];
        Array.Fill(cells, Bark);
        using VoxelBody post = bodies.Create(new(new VoxelBodyCell(2, 6, 2), VoxelSize, Vector3.Zero, cells));
        // A quarter turn, a little askew, and two voxels deep into the soil.
        Quaternion askew = Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI / 2 + 0.2f);
        bodies.SetPose(new(post, new Transform(new Vector3(0.1f, -1.1f, 0.9f), askew, Vector3.One)));

        VoxelBodySettleResult kept = bodies.Settle(new(post, scene));
        Check.That(!kept.Settled && kept.Blocked.Length == 8 && kept.Placed.Length == 16 && kept.Scene == default
            && bodies.Read(post).State.SolidCount == 24, "it stays a body, and the scene as it was");
        Check.That(kept.Blocked.ToArray().All(cell => cell.Address.Y < 0 && engine.Voxel.Read(new(scene, cell.Address)).MaterialSlot == Soil),
            "the soil is in the way of its foot");
        VoxelBodySettleResult planted = bodies.Settle(new(post, scene, DropBlocked: true));
        Check.That(planted.Settled && planted.Scene.ChangedVoxels == 16 && planted.Blocked.Span.SequenceEqual(kept.Blocked.Span),
            "the rest went in without it");
        Check.That(planted.Placed.ToArray().All(cell => VoxelCellState.QuarterTurns(cell.Value.State) == 1), "turned as it stood");

        using VoxelBody small = bodies.Create(new(new VoxelBodyCell(1, 1, 1), VoxelSize / 2, Vector3.Zero, new[] { Bark }));
        Check.Refused(() => bodies.Settle(new(small, scene)), "a cell of half a voxel");
    }

    /// <summary>
    /// A boulder on a pillar of sculpted rock comes off with the surface it has, rolls down, is shot
    /// where a ray meets that surface, and what is left becomes rock again.
    /// </summary>
    public static void BreakRock(IEngineContext engine)
    {
        const float Voxel = 0.25f;
        const float Weight = 2000;
        IVoxelBodiesService bodies = engine.VoxelBodies;
        IDynamicsService dynamics = engine.Dynamics;
        using SpatialSession rock = engine.Spatial.CreateSession(new(Voxel, 32, VoxelSurfaceMode.DualContouring));
        const VoxelDensityOperation Add = VoxelDensityOperation.Add;
        engine.Voxel.ApplyDensityEdits(new(rock, new[]
        {
            VoxelDensityEdit.Box(new(-16, -1, -16), new(16, 0, 16), Add, Soil),
            VoxelDensityEdit.Box(new(-0.4f, -0.5f, -0.4f), new(0.4f, 2.2f, 0.4f), Add, Soil),
            VoxelDensityEdit.Sphere(new(0, 3, 0), 1.2f, Add, Soil),
        }, default, default));
        VoxelBodySceneRegion head = new(new(-8, 8, -8), new(8, 24, 8));
        VoxelBodyDetachReceipt taken = bodies.Detach(new(rock, head));
        Check.That(taken.State.SolidCount > 300 && taken.ReconstructedCount == taken.State.SolidCount, "a boulder, all of it with its surface");
        using VoxelBody boulder = bodies.Take(taken.Body);
        using DynamicsWorld world = dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        dynamics.BindWorldCollision(new(world, rock));
        DynamicsBody falling = bodies.Bind(new(boulder, world, Weight));
        float mass = Weight * taken.State.SolidCount * Voxel * Voxel * Voxel;
        dynamics.ApplyPointImpulse(new(falling, new Vector3(0, 4, 0), new Vector3(2 * mass, 0, 0)));
        dynamics.Step(new(world, StepSeconds, 300, default));

        Transform lies = bodies.Read(boulder).Transform;
        Vector3 above = lies.Translation + Vector3.Transform(new Vector3(1.5f), lies.Rotation);
        DynamicsRayHit hit = dynamics.CastRay(new(world, above + 5 * Vector3.UnitY, -Vector3.UnitY, 20));
        Check.That(hit.VoxelBody == boulder && hit.Point.Y is > 1.5f and < 3, "it lies on the ground, as high as it is round");
        VoxelBodyEditResult shot = bodies.Edit(new(boulder, VoxelBodyBrush.Sphere(hit.Point, 0.5f, 1)));
        Check.That(shot.After.SolidCount < shot.Before.SolidCount && shot.Pieces.Length == 0, "a bite out of it");
        dynamics.Step(new(world, StepSeconds, 60, default));

        VoxelBodyReadout left = bodies.Read(boulder);
        VoxelBodySettleResult back = bodies.Settle(new(boulder, rock, DropBlocked: true));
        Check.That(back.Settled && back.Placed.Length + back.Blocked.Length > 0.9 * left.State.SolidCount, "it is rock again");
        Check.That(Vector3.Distance(back.Transform.Translation, left.Transform.Translation) < 0.1f * Voxel, "where it lay");
        VoxelDensitySample sample = engine.Voxel.ReadDensities(new(rock, back.Placed.Span[0].Address, 1, 1, 1)).Span[0];
        Check.That(sample.Density < 0 && sample.Density != -0.5f, "with a surface between its voxels");
    }

    /// <summary>
    /// A tree far from the origin of the world, which moves while the tree falls: it comes to lie among
    /// the voxels it stood on, by addresses that never changed.
    /// </summary>
    public static void FellFarOut(IEngineContext engine)
    {
        const int Height = 6;
        const float Weight = 100;
        IVoxelBodiesService bodies = engine.VoxelBodies;
        IDynamicsService dynamics = engine.Dynamics;
        VoxelAddress root = new(100_003, 0, -50_002);
        using SpatialSession forest = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        MoveOrigin(engine, forest, new(100_000, 0, -50_000));
        engine.Voxel.ApplyEdits(new(forest, new[]
        {
            Box(new(root.X - 12, -2, root.Z - 12), new(root.X + 12, 0, root.Z + 12), Soil),
            Box(root, new(root.X + 1, Height, root.Z + 1), Bark),
        }.SelectMany(edits => edits).ToArray()));
        using DynamicsWorld world = dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));

        VoxelBodyDetachReceipt felled = bodies.Detach(new(forest, Enumerable.Range(0, Height).Select(y => root with { Y = y }).ToArray()));
        dynamics.BindWorldCollision(new(world, forest));
        using VoxelBody trunk = bodies.Take(felled.Body);
        DynamicsBody falling = bodies.Bind(new(trunk, world, Weight));
        VoxelBodyReadout stood = bodies.Read(trunk);
        Check.That(stood.AddressOf(default) == root && stood.Transform.Translation == new Vector3(3, 0, -2), "it stands by the origin it has now");
        dynamics.ApplyPointImpulse(new(falling, new Vector3(3, Height, -1.5f), new Vector3(Weight * Height, 0, 0)));
        dynamics.Step(new(world, StepSeconds, 30, default));

        Transform before = bodies.Read(trunk).Transform;
        dynamics.RebaseWorldOrigin(new(world, forest, MoveOrigin(engine, forest, new(100_016, 0, -50_000))));
        Vector3 after = bodies.Read(trunk).Transform.Translation;
        Check.That(before.Rotation.Z < -0.05f && Vector3.Distance(after, before.Translation - new Vector3(16, 0, 0)) < 1e-3f,
            "halfway over it is where it was, from the new origin");
        for (int step = 0; step < MostSteps && !dynamics.Read(new(falling)).Sleeping; step++) dynamics.Step(new(world, StepSeconds, 1, default));

        VoxelBodySettleResult lies = bodies.Settle(new(trunk, forest));
        Check.That(lies.Settled && lies.Placed.Length == Height, "all of it is the scene's again");
        Check.That(lies.Placed.ToArray().All(cell => cell.Address.Y == 0 && Math.Abs(cell.Address.X - root.X) < 2 * Height
            && Math.Abs(cell.Address.Z - root.Z) < 2 && engine.Voxel.Read(new(forest, cell.Address)).MaterialSlot == Bark),
            "a log along the ground beside where it stood");
    }

    private static WorldOriginCommitReceipt MoveOrigin(IEngineContext engine, SpatialSession session, VoxelAddress to)
    {
        using WorldOriginPrepared prepared = engine.WorldOrigin.Prepare(new(session, to.X, to.Y, to.Z, Array.Empty<WorldOriginEntityRow>()));
        return engine.WorldOrigin.Commit(new(prepared));
    }

    private static VoxelAddress Highest(IEngineContext engine, SpatialSession session) =>
        (from x in Enumerable.Range(-24, 48)
         from y in Enumerable.Range(0, 12)
         from z in Enumerable.Range(-24, 48)
         let address = new VoxelAddress(x, y, z)
         where engine.Voxel.Read(new(session, address)).MaterialSlot != 0
         orderby y descending
         select address).First();

    private static IEnumerable<VoxelEdit> Box(VoxelAddress min, VoxelAddress max, uint slot)
    {
        for (long z = min.Z; z < max.Z; z++)
            for (long y = min.Y; y < max.Y; y++)
                for (long x = min.X; x < max.X; x++)
                    yield return new VoxelEdit(VoxelEditKind.Set, new VoxelAddress(x, y, z), slot);
    }
}
