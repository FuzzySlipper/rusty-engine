using System.Numerics;
using Rusty.Engine;

/// <summary>
/// A game saved while a boulder falls, and loaded into scenes and worlds of its own: the boulder is
/// the one it was, by its surface, its fall and the rock it becomes.
/// </summary>
internal static class Saving
{
    private const uint Stone = 1;
    private const float Voxel = 0.25f;
    private const uint Chunk = 32;
    private const float Weight = 2000;
    private const float StepSeconds = 1f / 60;
    /// <summary>
    /// How fast the boulder is pushed, in metres a second. So it lands the same way if its state differs in
    /// the last digit, as a loaded one's does. Pushed much slower, or a little faster, it strikes the rock on
    /// an edge, and that digit decides which way it goes.
    /// </summary>
    private const float Throw = 1.76f;
    private static readonly VoxelBodySceneRegion Head = new(new(-8, 8, -8), new(8, 24, 8));

    /// <summary>What the product keeps of a body: all that is needed to make it again.</summary>
    private sealed record SavedBody(VoxelBodyReadout Stands, ReadOnlyMemory<VoxelBodyCellValue> Cells, VoxelBodySurfaceResult Surface)
    {
        public static SavedBody Of(IVoxelBodiesService bodies, VoxelBodyReference body) =>
            new(bodies.Read(body), bodies.ReadCells(body), bodies.ReadSurface(body));

        public VoxelBody Load(IVoxelBodiesService bodies, SpatialSession rock) => bodies.Create(new(Stands, Cells, Surface, rock));

        public bool IsSameAs(SavedBody other) => Stands.Transform == other.Stands.Transform
            && Cells.Span.SequenceEqual(other.Cells.Span)
            && Surface.Densities.Span.SequenceEqual(other.Surface.Densities.Span)
            && Surface.Crossings.Span.SequenceEqual(other.Surface.Crossings.Span);
    }

    /// <summary>What the product keeps of a chunk of the rock.</summary>
    private sealed record SavedChunk(VoxelChunkIdentity Chunk, ReadOnlyMemory<uint> Slots, ReadOnlyMemory<float> Densities,
        ReadOnlyMemory<VoxelBodyCrossing> Crossings)
    {
        public static SavedChunk Of(IVoxelService voxel, SpatialSession rock, VoxelChunkIdentity chunk)
        {
            VoxelDensityReadRequest box = new(rock, new(chunk.X * Saving.Chunk, chunk.Y * Saving.Chunk, chunk.Z * Saving.Chunk),
                Saving.Chunk, Saving.Chunk, Saving.Chunk);
            VoxelDensitySample[] samples = voxel.ReadDensities(box).ToArray();
            return new(chunk, samples.Select(sample => sample.MaterialSlot).ToArray(), samples.Select(sample => sample.Density).ToArray(),
                voxel.ReadCrossings(box));
        }

        public void Load(IVoxelService voxel, SpatialSession rock) => voxel.ApplyResidency(new(default, rock,
            new[]
            {
                new VoxelResidencyOperation(VoxelResidencyOperationKind.Admit, Chunk, 0, (uint)Slots.Length, 0, (uint)Densities.Length,
                    0, (uint)Crossings.Length),
            }, Slots, Densities, false, Crossings));
    }

    public static void Run(IEngineContext engine)
    {
        IVoxelBodiesService bodies = engine.VoxelBodies;
        IDynamicsService dynamics = engine.Dynamics;
        // Loaded into the rock it broke from, saved and loaded too, it becomes the rock that the piece itself does.
        using SpatialSession rock = Rock(engine);
        using SpatialSession other = engine.Spatial.CreateSession(new(Voxel, Chunk, VoxelSurfaceMode.DualContouring));
        VoxelDensitySample[] whole = Samples(engine, rock);
        VoxelBodyReference broken = bodies.Detach(new(rock, Head)).Body;
        SavedChunk[] chunks = Chunks(engine, rock);
        foreach (SavedChunk chunk in chunks) chunk.Load(engine.Voxel, other);
        Check.That(chunks.Zip(Chunks(engine, other)).All(two => two.First.Slots.Span.SequenceEqual(two.Second.Slots.Span)
            && two.First.Densities.Span.SequenceEqual(two.Second.Densities.Span)
            && two.First.Crossings.Span.SequenceEqual(two.Second.Crossings.Span)), "the rock is the one that was saved");
        Check.That(chunks.Any(chunk => !chunk.Crossings.IsEmpty), "with its cuts and the break");
        SavedBody fresh = SavedBody.Of(bodies, broken);
        Check.That(fresh.Surface.Densities.Length == fresh.Cells.Length && !fresh.Surface.Crossings.IsEmpty, "it has a surface, and a break");
        VoxelBody loaded = fresh.Load(bodies, other);
        Check.That(SavedBody.Of(bodies, loaded).IsSameAs(fresh), "it is the piece that was saved");
        Check.That(bodies.Settle(new(broken, rock)).Settled && bodies.Settle(new(loaded, other)).Settled, "both are back in their holes");
        VoxelDensitySample[] healed = Samples(engine, rock);
        Check.That(healed.SequenceEqual(Samples(engine, other)), "and both rocks are the same");
        Check.That(healed.Select(sample => sample.MaterialSlot).SequenceEqual(whole.Select(sample => sample.MaterialSlot)), "whole again");

        // Saved in its fall, a bite out of it, and loaded into another world.
        using VoxelBody boulder = bodies.Take(bodies.Detach(new(rock, Head)).Body);
        bodies.Edit(new(boulder, VoxelBodyBrush.Sphere(new Vector3(0.9f, 3.6f, 0.4f), 0.6f, 1)));
        using DynamicsWorld world = World(engine, rock);
        DynamicsBody falling = bodies.Bind(new(boulder, world, Weight));
        float mass = Weight * bodies.Read(boulder).State.SolidCount * Voxel * Voxel * Voxel;
        dynamics.ApplyPointImpulse(new(falling, new Vector3(0, 4, 0), new Vector3(Throw * mass, 0, 0)));
        dynamics.Step(new(world, StepSeconds, 45, default));
        SavedBody saved = SavedBody.Of(bodies, boulder);
        DynamicsReadout moving = dynamics.Read(new(falling));

        using DynamicsWorld later = World(engine, rock);
        using VoxelBody again = saved.Load(bodies, rock);
        bodies.Bind(new(again, later, new VoxelBodyProperties(Weight) with
        {
            LinearVelocity = moving.LinearVelocity,
            AngularVelocity = moving.AngularVelocity,
        }));
        dynamics.Step(new(world, StepSeconds, 40, default));
        dynamics.Step(new(later, StepSeconds, 40, default));
        Transform one = bodies.Read(boulder).Transform, two = bodies.Read(again).Transform;
        float apart = Vector3.Distance(one.Translation, two.Translation);
        Console.WriteLine($"A boulder loaded in its fall was {apart * 1000:F2} mm from the one saved, 40 steps on and {Vector3.Distance(saved.Stands.Transform.Translation, one.Translation):F2} m further.");
        Check.That(apart < 0.1f * Voxel, "it fell as the one it was saved from");
    }

    private static DynamicsWorld World(IEngineContext engine, SpatialSession rock)
    {
        DynamicsWorld world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -9.81f, 0)));
        engine.Dynamics.BindWorldCollision(new(world, rock));
        return world;
    }

    /// <summary>A boulder on a pillar, all of one surface.</summary>
    private static SpatialSession Rock(IEngineContext engine)
    {
        SpatialSession rock = engine.Spatial.CreateSession(new(Voxel, Chunk, VoxelSurfaceMode.DualContouring));
        const VoxelDensityOperation Add = VoxelDensityOperation.Add;
        engine.Voxel.ApplyDensityEdits(new(rock, new[]
        {
            VoxelDensityEdit.Box(new(-16, -1, -16), new(16, 0, 16), Add, Stone),
            VoxelDensityEdit.Box(new(-0.4f, -0.5f, -0.4f), new(0.4f, 2.2f, 0.4f), Add, Stone),
            VoxelDensityEdit.Sphere(new(0, 3, 0), 1.2f, Add, Stone),
        }, default, default));
        return rock;
    }

    /// <summary>Every chunk of the rock.</summary>
    private static SavedChunk[] Chunks(IEngineContext engine, SpatialSession rock) =>
        (from x in Enumerable.Range(-2, 4) from y in Enumerable.Range(-1, 2) from z in Enumerable.Range(-2, 4)
         select SavedChunk.Of(engine.Voxel, rock, new(x, y, z))).ToArray();

    /// <summary>The voxels around the boulder and its pillar.</summary>
    private static VoxelDensitySample[] Samples(IEngineContext engine, SpatialSession rock) =>
        engine.Voxel.ReadDensities(new(rock, new(-10, -2, -10), 20, 28, 20)).ToArray();
}
