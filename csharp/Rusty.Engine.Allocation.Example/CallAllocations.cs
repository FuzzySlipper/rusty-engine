using System.Numerics;
using Rusty.Engine.Testing;

namespace Rusty.Engine.Allocation.Example;

/// <summary>Calls a product makes every update, with and without their streams filled.</summary>
internal static class CallAllocations
{
    private const int RowCount = 32;
    private const int RouteCells = 31;
    private const float StepSeconds = 1.0f / 60.0f;

    internal static void PublishChanges(IEngineContext engine)
    {
        using Appearance cube = engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(1, 1, 1, 1)));
        AppearanceFact[] facts = [.. Enumerable.Range(1, RowCount).Select(id => new AppearanceFact(
            (ulong)id, false, 0, new(new Vector3(id, 0, 0), Quaternion.Identity, Vector3.One), cube, true, RenderLayer.Scene))];
        AppearanceChangesRequest none = new(default, default, default);
        AppearanceChangesRequest moved = new(facts, default, default);
        Allocation.Require($"PublishSnapshot, {RowCount} facts", () => engine.Graphics.PublishSnapshot(facts));
        Allocation.Require("PublishChanges, nothing changed", () => engine.Graphics.PublishChanges(none));
        Allocation.Require($"PublishChanges, {RowCount} upserts", () => engine.Graphics.PublishChanges(moved));
        engine.Graphics.PublishSnapshot([]);
    }

    internal static void CastRay(IEngineContext engine)
    {
        using SpatialSession session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        SpatialEntityCollider[] entities = [.. Enumerable.Range(1, RowCount).Select(id => new SpatialEntityCollider(
            (ulong)id, new(id, -1, -1), new(id + 0.5f, 1, 1), 1, 1, true, false, false))];
        ulong[] ignored = [1, 2];
        SpatialRaycastRequest world = new(session, Vector3.Zero, Vector3.UnitX, 100, new(1, 1), default, default, default);
        SpatialRaycastRequest among = world with { Entities = entities, IgnoredEntities = ignored };
        SpatialHit hit = engine.Spatial.CastRay(among);
        if (!hit.Present || hit.Entity != 3) throw new InvalidOperationException($"The ray past two ignored boxes met {hit}.");
        Allocation.Require("CastRay, no entities", () => engine.Spatial.CastRay(world));
        Allocation.Require($"CastRay, {RowCount} entities", () => engine.Spatial.CastRay(among));
    }

    /// <summary>A step's waypoint costs nothing however long its route; <c>EvaluateNavigationStep</c> returns the route.</summary>
    internal static void EvaluateNavigationWaypoint(IEngineContext engine)
    {
        using SpatialSession session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        PlanarNavCell[] row = [.. Enumerable.Range(0, RouteCells).Select(x => new PlanarNavCell(x, 0, 0))];
        engine.Spatial.ReplaceNavigation(new(session, new PlanarNavConfig(1, 1, 16, 0), row));
        foreach (int cells in new[] { 2, RouteCells })
        {
            NavigationStepRequest request = new(session, new(0.5f), new(cells - 0.5f, 0.5f, 0.5f), 0.5f, RouteCells * 2);
            NavigationStepResult step = engine.Spatial.EvaluateNavigationStep(request);
            NavigationWaypointReadout waypoint = engine.Spatial.EvaluateNavigationWaypoint(request);
            if (waypoint.Outcome != NavigationPathOutcome.Reached || waypoint.PathCells != cells || step.Path.Length != cells
                || waypoint.NextWaypoint != step.NextWaypoint || waypoint.NextPathCell != step.NextPathCell)
                throw new InvalidOperationException($"The step to {cells} cells away answered {step}, and its waypoint {waypoint}.");
            Allocation.Require($"EvaluateNavigationWaypoint, {cells} cells", () => engine.Spatial.EvaluateNavigationWaypoint(request));
        }

        const ulong Barrier = 42;
        engine.Spatial.SetNavigationArea(session, NavigationArea.Closed(Barrier, new(10, -1, -1), new(12, 2, 2)));
        ulong[] ignored = [Barrier];
        NavigationStepRequest blocked = new(session, new(0.5f), new(RouteCells - 0.5f, 0.5f, 0.5f), 0.5f, RouteCells * 2);
        NavigationStepRequest through = blocked with { IgnoredAreas = ignored };
        if (engine.Spatial.EvaluateNavigationWaypoint(blocked).Outcome != NavigationPathOutcome.NoPath)
            throw new InvalidOperationException("The closed area did not block the default search.");
        NavigationWaypointReadout ignoredWaypoint = engine.Spatial.EvaluateNavigationWaypoint(through);
        if (ignoredWaypoint.Outcome != NavigationPathOutcome.Reached || ignoredWaypoint.PathCells != RouteCells)
            throw new InvalidOperationException($"The search leaving out area {Barrier} answered {ignoredWaypoint}.");
        Allocation.Require("EvaluateNavigationWaypoint, leaving out an area", () => engine.Spatial.EvaluateNavigationWaypoint(through));
    }

    /// <summary>A crowd the product steps walks in this host too, where no time is admitted, and a step makes no memory.</summary>
    internal static void StepCrowd(IEngineContext engine)
    {
        const ulong Walker = 1;
        using SpatialSession session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        PlanarNavCell[] row = [.. Enumerable.Range(0, RouteCells).Select(x => new PlanarNavCell(x, 0, 0))];
        engine.Spatial.ReplaceNavigation(new(session, new PlanarNavConfig(1, 1, 16, 0), row));
        using Crowd crowd = engine.Crowd.Create(session, CrowdStepping.Product);
        engine.Crowd.SetBody(crowd, new CrowdBody(Walker, new Vector3(0.5f, 0, 0.5f)));
        engine.Crowd.SetGoal(crowd, CrowdGoal.Go(Walker, new Vector3(5.5f, 0, 0.5f)));
        for (int step = 0; step < 300; step++) engine.Crowd.Step(crowd, StepSeconds);
        CrowdWalker walker = engine.Crowd.ReadWalkers(crowd).Span[0];
        if (walker.State != CrowdState.Stands || walker.Position.X < 5) throw new InvalidOperationException($"After five seconds of steps the walker is {walker}.");
        Allocation.Require("Crowd.Step", () => engine.Crowd.Step(crowd, StepSeconds));
        const ulong Barrier = 99;
        engine.Spatial.SetNavigationArea(session, NavigationArea.Closed(Barrier, new(8, -1, -1), new(10, 2, 2)));
        ulong[] ignored = [Barrier];
        Allocation.Require("Crowd.SetIgnoredAreas", () => engine.Crowd.SetIgnoredAreas(crowd, Walker, ignored));
        engine.Crowd.SetIgnoredAreas(crowd, Walker, default);
        engine.Spatial.RemoveNavigationAreas(session, ignored);
        AttackInCrowd(engine, crowd);
    }

    /// <summary>One that goes for a body and comes at full speed is there without slowing down, and one that does neither is not.</summary>
    private static void AttackInCrowd(IEngineContext engine, Crowd crowd)
    {
        const ulong Player = 2, Wolf = 3;
        const float Speed = 3;
        Vector3 start = new(8.5f, 0.5f, 0.5f), player = new(18.5f, 0.5f, 0.5f), reach = player - new Vector3(2.1f, 0, 0);
        engine.Crowd.SetBody(crowd, new CrowdBody(Player, player) with { Mover = CrowdMover.Product });
        CrowdBody wolf = new CrowdBody(Wolf, start) with { Speed = Speed, Acceleration = 30 };
        float SlowestNear(CrowdGoal goal)
        {
            engine.Crowd.Remove(crowd, Wolf);
            engine.Crowd.SetBody(crowd, wolf);
            engine.Crowd.SetGoal(crowd, goal);
            float slowest = Speed;
            for (int step = 0; step < 300; step++)
            {
                engine.Crowd.Step(crowd, StepSeconds);
                CrowdWalker walker = engine.Crowd.ReadWalkers(crowd).Find(Wolf)!.Value;
                if (walker.State == CrowdState.Stands) return Vector3.Distance(walker.Position, reach) <= goal.Distance ? slowest : 0;
                if (Vector3.Distance(walker.Position, reach) < 2) slowest = Math.Min(slowest, walker.Velocity.X);
            }
            return 0;
        }
        float attacks = SlowestNear(CrowdGoal.Go(Wolf, reach, whom: Player, atFullSpeed: true)), walks = SlowestNear(CrowdGoal.Go(Wolf, reach));
        if (attacks < Speed * 0.95f || walks > Speed * 0.5f)
            throw new InvalidOperationException($"Over the last two metres the attacker is no slower than {attacks} m/s, and one that only goes there {walks} m/s.");
    }

    internal static void StepAndRead(IEngineContext engine)
    {
        using DynamicsWorld world = engine.Dynamics.CreateWorld(new(new Vector3(0, -9.81f, 0)));
        DynamicsBody[] bodies = [.. Enumerable.Range(0, RowCount).Select(index => engine.Dynamics.CreateBody(new(world, new DynamicsBodyConfig(
            new(new Vector3(index * 2, 0, 0), Quaternion.Identity, Vector3.One), new Vector3(0.5f), 1.0f,
            new DynamicsMassPolicy(DynamicsMassPolicyKind.DeriveFromShapeAndMass, default), default, 0.0f))))];
        DynamicsAction[] actions = [.. bodies.Select(body => new DynamicsAction(body, Vector3.UnitX, default, default, default, true))];
        DynamicsStepAndReadRequest quiet = new(world, StepSeconds, 1, default, default);
        DynamicsStepAndReadRequest pushed = new(world, StepSeconds, 1, actions, bodies);
        long facts = Allocation.BytesPerCall(() => GC.KeepAlive(new DynamicsBodyFact[RowCount]));
        Allocation.Require("StepAndRead, no actions or bodies", () => engine.Dynamics.StepAndRead(quiet));
        Allocation.Require($"StepAndRead, {RowCount} actions and bodies", () => engine.Dynamics.StepAndRead(pushed), returned: facts);
        DynamicsBodyFact[] room = new DynamicsBodyFact[RowCount];
        Allocation.Require($"StepAndRead, {RowCount} bodies into the caller's room", () => engine.Dynamics.StepAndRead(pushed, room));
        foreach (DynamicsBody body in bodies) body.Dispose();
    }

    /// <summary>Answers in the caller's room: no new memory, the plain call's answer, and new memory only for a list that does not fit.</summary>
    internal static void AnswerInRoom(IEngineContext engine)
    {
        using SpatialSession session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        SpatialLightPoint[] points = [.. Enumerable.Range(1, RowCount).Select(id => new SpatialLightPoint(new Vector3(id, 0, 0)))];
        LightDescriptor[] lights = [new(LightKind.Point, Vector3.One, 5, true, Vector3.Zero, -Vector3.UnitY, true, 20, 2, 0, 0, default, 0, 0, false, default)];
        SpatialLightRequest lit = new(session, points, lights, default, 60);
        SpatialLightSample[] samples = new SpatialLightSample[RowCount + 1];
        ReadOnlyMemory<SpatialLightSample> plain = engine.Spatial.SampleLight(lit);
        ReadOnlyMemory<SpatialLightSample> kept = engine.Spatial.SampleLight(lit, samples);
        ReadOnlyMemory<SpatialLightSample> grown = engine.Spatial.SampleLight(lit, samples.AsMemory(0, RowCount - 1));
        if (!kept.Span.SequenceEqual(plain.Span) || !kept.Span.Overlaps(samples) || !grown.Span.SequenceEqual(plain.Span) || grown.Span.Overlaps(samples))
            throw new InvalidOperationException("SampleLight answered otherwise in the caller's room than in its own.");
        Allocation.Require($"SampleLight, {RowCount} points into the caller's room", () => engine.Spatial.SampleLight(lit, samples));

        Vector3[] hearers = [.. points.Select(point => point.Position)];
        AudioArrival[] arrivals = new AudioArrival[RowCount];
        if (!engine.Audio.QueryArrival(session, Vector3.Zero, 20, hearers, arrivals: arrivals).Arrivals.Span.Overlaps(arrivals))
            throw new InvalidOperationException("QueryArrival left the caller's room empty.");
        Allocation.Require($"QueryArrival, {RowCount} points into the caller's room", () => engine.Audio.QueryArrival(session, Vector3.Zero, 20, hearers, arrivals: arrivals));
    }

    private sealed class FixedLight : EngineFake, ISpatialService
    {
        public ReadOnlyMemory<SpatialLightSample> SampleLight(SpatialLightRequest request) => new SpatialLightSample[RowCount];
    }

    /// <summary>A service of the product's own that knows only the plain call answers the one with room by it.</summary>
    internal static void AnswerFromOwnService()
    {
        ISpatialService own = new FixedLight();
        if (own.SampleLight(default, new SpatialLightSample[1]).Length != RowCount) throw new InvalidOperationException("The product's own SampleLight was not asked.");
    }

    internal static void PublishOverlaySet(IEngineContext engine)
    {
        OverlayItem[] labels = [.. Enumerable.Range(1, RowCount).Select(id => default(OverlayItem) with
        {
            Shape = OverlayShape.Label, A = new(id, 0, 0), Rotation = Quaternion.Identity, Size = 1, Color = new(1, 1, 1, 1), Text = $"label {id}",
        })];
        OverlaySetRequest named = new("allocation.labels", labels, Array.Empty<LandmarkPair>());
        Allocation.Require($"PublishOverlaySet, {RowCount} labels", () => engine.Graphics.PublishOverlaySet(named));
        engine.Graphics.PublishOverlaySet(named with { Items = default });
    }
}
