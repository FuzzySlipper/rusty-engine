using System.Numerics;
using Rusty.Engine;

/// <summary>
/// A 30 m coaster that floats, rolls and is driven through a gale. Its hull and the dry hold inside it
/// come from one form.
/// </summary>
internal static class Vessel
{
    private const ulong Seed = 12;
    private const float SeaDepth = 60;
    private const float Gravity = 9.81f;
    private const float StepSeconds = 1f / 60;
    private const int Second = 60;

    private const float Beam = 8;
    private const float Depth = 4.4f;
    private const float Length = 30;
    private const float Draft = 1.8f;
    /// <summary>The centre of mass over the keel: laden low.</summary>
    private const float MassHeight = 1.9f;
    /// <summary>How far from the axis a ship's weight lies as it rolls, a share of its beam, and as it pitches, a share of its length.</summary>
    private const float RollGyration = 0.38f;
    private const float PitchGyration = 0.25f;
    private const float Planking = 0.2f;
    /// <summary>The engine's push in newtons, along the keel.</summary>
    private const float Thrust = 40_000;

    private const ulong Drawn = 1;
    private static readonly HullForm Hull = new(Vector3.Zero, new(Beam / 2, Depth / 2, Length / 2), Bow: 0.1f, Stern: 0.75f, Floor: 0.6f);
    private const float BarrelRadius = 0.36f, BarrelLength = 1, BarrelMass = 90;
    /// <summary>A place low in the hold, and one as low outside the hull.</summary>
    private static readonly Vector3 Hold = new(0, -1.6f, -2);
    private static readonly Vector3 Overboard = new(Beam, -1.6f, -2);

    public static void Voyage(IEngineContext engine)
    {
        HullDisplacement laden = Hull.At(Draft);
        float mass = DynamicsOceanEntry.SeaWaterDensity * laden.Volume;
        DynamicsHullCell[] cells = Hull.Cells(along: 12, up: 2, across: 3);
        Check.Near(cells.Sum(cell => 8 * cell.HalfExtents.X * cell.HalfExtents.Y * cell.HalfExtents.Z), Hull.Volume,
            1e-4f * Hull.Volume, "the cells fill the form");
        Check.Near(Hull.At(Depth).Volume, Hull.Volume, 1e-4f * Hull.Volume, "a hull wholly under displaces all of it");

        using Ocean ocean = engine.Ocean.Create(new OceanCreateRequest(Seed, SeaDepth, engine.Ocean.PresetConditions(OceanPreset.RoughSea)));
        using DynamicsWorld world = engine.Dynamics.CreateWorld(new DynamicsWorldConfig(new Vector3(0, -Gravity, 0)));
        // She is hollow: what is loose in her hold rolls about in it.
        using DynamicsBody vessel = engine.Dynamics.CreateBody(world,
            new Transform(new Vector3(0, Depth / 2 - Draft, 0), Quaternion.Identity, Vector3.One),
            new BodyShape().Planks(Hull, Planking), Properties(mass, Laden(mass, laden.Center)));
        DynamicsHullReceipt hull = engine.Dynamics.SetHull(vessel, cells, DynamicsHullDrag.Ship);
        Check.Near(hull.Volume, Hull.Volume, 1e-3f * Hull.Volume, "the Engine floats the same hull");
        engine.Dynamics.SetWater(new DynamicsWaterRequest(world, ocean, new[] { vessel }));

        // Three minutes of gale: it displaces its weight, and lies in no sea so far that it does not come back.
        DynamicsStepRequest step = new(world, StepSeconds, 1, ReadOnlyMemory<DynamicsAction>.Empty);
        double submerged = 0;
        float list = 0, heave = 0;
        DynamicsReadout ship = default;
        for (int now = 0; now < 180 * Second; now++)
        {
            engine.Dynamics.Step(step);
            ship = engine.Dynamics.Read(new DynamicsReadRequest(vessel));
            submerged += ship.Water.SubmergedFraction;
            list = MathF.Max(list, MathF.Abs(MathF.Asin(Vector3.Transform(Vector3.UnitX, ship.Transform.Rotation).Y)));
            heave = MathF.Max(heave, MathF.Abs(ship.Transform.Translation.Y));
        }
        float mean = (float)(submerged / (180 * Second));
        Console.WriteLine($"In the gale the coaster heaved up to {heave:F1} m and rolled up to {float.RadiansToDegrees(list):F0} degrees; "
            + $"{mean:P1} of its hull was under water, and its weight asks for {laden.Volume / Hull.Volume:P1}.");
        Check.Near(mean, laden.Volume / Hull.Volume, 0.02f, "it displaces its weight");
        Check.That(list < 0.7f && heave > 1, "it rides the gale upright");

        Run(engine, step, vessel);
        Carry(engine, step, vessel);
        KeepDry(engine, ocean, world, vessel);
    }

    /// <summary>A barrel laid in the hold rolls from side to side with her, and stays in.</summary>
    private static void Carry(IEngineContext engine, DynamicsStepRequest step, DynamicsBody vessel)
    {
        Transform at = engine.Dynamics.Read(new DynamicsReadRequest(vessel)).Transform;
        Vector3 along = Vector3.UnitZ * (BarrelLength / 2);
        using DynamicsBody barrel = engine.Dynamics.CreateBody(step.World, at with { Translation = Place(at, new(0, BarrelRadius - Depth / 2 + Planking, 0)) },
            new BodyShape().Cylinder(-along, along, BarrelRadius), Properties(BarrelMass, default));
        Vector3 inside = default;
        float port = 0, starboard = 0, rolled = 0;
        for (int now = 0; now < 60 * Second; now++)
        {
            engine.Dynamics.Step(step);
            at = engine.Dynamics.Read(new DynamicsReadRequest(vessel)).Transform;
            Vector3 place = Vector3.Transform(engine.Dynamics.Read(new DynamicsReadRequest(barrel)).Transform.Translation - at.Translation,
                Quaternion.Conjugate(at.Rotation));
            if (now > 0) rolled += MathF.Abs(place.X - inside.X);
            inside = place;
            (port, starboard) = (MathF.Max(port, inside.X), MathF.Min(starboard, inside.X));
            Check.That(MathF.Abs(inside.X) < Beam / 2 - Planking && MathF.Abs(inside.Z) < Length / 2 - Planking
                && inside.Y > Planking - Depth / 2 && inside.Y < Depth / 2, $"the barrel is in the hold after {now} steps, at {inside}");
        }
        Console.WriteLine($"The barrel in its hold rolled {rolled:F0} m in a minute, from {starboard:F1} m to {port:F1} m across it.");
        Check.That(rolled > 5 && port - starboard > 1, "the barrel rolls about");
    }

    /// <summary>The engine drives it along its keel, not across it.</summary>
    private static void Run(IEngineContext engine, DynamicsStepRequest step, DynamicsBody vessel)
    {
        DynamicsReadout ship = engine.Dynamics.Read(new DynamicsReadRequest(vessel));
        float along = 0, across = 0;
        for (int now = 0; now < 60 * Second; now++)
        {
            Vector3 bow = Vector3.Transform(Vector3.UnitZ, ship.Transform.Rotation);
            engine.Dynamics.Step(step with
            {
                Actions = new[] { new DynamicsAction(vessel, bow * Thrust, default, default, default, true) },
            });
            ship = engine.Dynamics.Read(new DynamicsReadRequest(vessel));
            along += Vector3.Dot(ship.LinearVelocity, bow) * StepSeconds;
            across += Vector3.Dot(ship.LinearVelocity, Vector3.Transform(Vector3.UnitX, ship.Transform.Rotation)) * StepSeconds;
        }
        Console.WriteLine($"Under way for a minute it made {along:F0} m along its keel and {across:F0} m across it.");
        Check.That(along > 100 && MathF.Abs(across) < 0.4f * along, "it goes where its bow points");
    }

    /// <summary>The hold is dry wherever the drawn hull is, however high the water stands outside.</summary>
    private static void KeepDry(IEngineContext engine, Ocean ocean, DynamicsWorld world, DynamicsBody vessel)
    {
        using Appearance planks = engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(0.4f, 0.3f, 0.2f, 1)));
        engine.Ocean.SetDryVolumes(Drawn, Hull.Inside(Planking));
        int swamped = 0;
        for (int now = 0; now < 20 * Second; now++)
        {
            DynamicsStepAndReadResult stepped = engine.Dynamics.StepAndRead(
                new(world, StepSeconds, 1, ReadOnlyMemory<DynamicsAction>.Empty, new[] { vessel }));
            Transform at = stepped.Bodies.Span[0].Readout.Transform;
            engine.Graphics.PublishSnapshot([new AppearanceFact(Drawn, false, 0, at, planks, true, RenderLayer.Scene, ShadowCasting.Cast)]);
            // The world steps faster than this host's clock runs, so its waves are ahead of it.
            ReadOnlySpan<OceanSample> water = engine.Ocean.Sample(new OceanSampleRequest(ocean,
                new[] { Place(at, Hold), Place(at, Overboard) }, stepped.WaterAhead)).Span;
            Check.That(water[0] is { Dry: true, Wet: false, Submerged: false }, "the hold is dry");
            Check.That(!water[1].Dry, "the sea outside is not");
            swamped += water[0].Surface > Place(at, Hold).Y ? 1 : 0;
        }
        Check.That(swamped > 10 * Second, $"the hold lies under the sea's surface, and did for {swamped} steps");
        engine.Graphics.PublishSnapshot([]);
        engine.Ocean.SetDryVolumes(Drawn);
    }

    private static Vector3 Place(Transform at, Vector3 local) => at.Translation + Vector3.Transform(local, at.Rotation);

    private static DynamicsBodyProperties Properties(float mass, DynamicsMassPolicy policy) => new(mass, policy, default, default, default,
        0, 0, 1, 0.5f, 0, uint.MaxValue, uint.MaxValue, true, false, false);

    private static DynamicsMassPolicy Laden(float mass, Vector3 buoyancy)
    {
        float roll = mass * RollGyration * Beam * RollGyration * Beam;
        float pitch = mass * PitchGyration * Length * PitchGyration * Length;
        return new(DynamicsMassPolicyKind.Explicit, new DynamicsExplicitMassProperties(
            buoyancy with { Y = MassHeight - Depth / 2 }, new Vector3(pitch, pitch, roll), Quaternion.Identity));
    }
}
