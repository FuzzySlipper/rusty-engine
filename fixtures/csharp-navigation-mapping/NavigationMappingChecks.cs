using System;
using System.Collections.Generic;
using System.Numerics;
using Rusty.Engine;

namespace SdkPackageConsumer;

internal static class NavigationMappingChecks
{
    private const double CellSize = 0.5;
    private const uint ChunkSize = 8;
    private const ulong GridId = 93;
    private const uint MaximumCells = 64;
    private const uint MaximumVisited = 32;
    private const int FloorCells = 3;
    private const float FootClearance = 0.02f;
    private const float StandTolerance = 1e-4f;
    private const ulong NoisyFloorAsset = 9_301;
    private const ulong NoisyFloorInstance = 9_302;
    private const float NoisyFloorLength = 4;
    // Each 0.5-unit column is a few nanometres higher than the last, as
    // mesh floors are after float rounding.
    private const float NoisyFloorRise = 1.0e-5f;

    // A 26 by 13 m floor under a wall at z = 6 with gaps of 0.8, 1.4 and 2.5 m,
    // for agents of radius 0.3, 0.6 and 1 on one-metre cells.
    private const ulong GappedWallAsset = 9_303;
    private const ulong GappedWallInstance = 9_304;
    private const float GappedLength = 26;
    private const float GappedDepth = 13;
    private const float GappedWallZ = 6.2f;
    private const float GappedWallHeight = 4;
    private static readonly (float From, float To)[] WallRuns = [(0, 3.1f), (3.9f, 9.8f), (11.2f, 17.3f), (19.8f, GappedLength)];
    private static readonly (ulong Grid, float Radius, float Height, long Column)[] GapAgents =
        [(1, 0.3f, 1.6f, 3), (2, 0.6f, 2.4f, 10), (3, 1, 3.2f, 18)];

    private const int WallColumn = 3;
    private const int WallRow = 7;

    internal static void Run(IEngineContext engine)
    {
        CheckFloor(engine, new VoxelAddress(-21, -5, 35));
        CheckFloor(engine, new VoxelAddress(37, 4, -29));
        CheckNoisyMeshFloor(engine);
        CheckPolicyAndExplanations(engine);
        CheckSeveralAgentSizes(engine);
    }

    // Each agent's grid routes through only the gaps it fits, a grid replaced or
    // cleared leaves the others answering, and a request naming no grid reads the
    // one published last.
    private static void CheckSeveralAgentSizes(IEngineContext engine)
    {
        using SpatialSession session = engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));
        List<Vector3> vertices = [new(0, 0, 0), new(GappedLength, 0, 0), new(0, 0, GappedDepth), new(GappedLength, 0, GappedDepth)];
        List<Triangle> triangles = [new(0, 2, 1), new(1, 2, 3)];
        foreach ((float from, float to) in WallRuns)
        {
            uint at = (uint)vertices.Count;
            vertices.AddRange([new(from, 0, GappedWallZ), new(to, 0, GappedWallZ), new(from, GappedWallHeight, GappedWallZ), new(to, GappedWallHeight, GappedWallZ)]);
            triangles.AddRange([new(at, at + 2, at + 1), new(at + 1, at + 2, at + 3)]);
        }
        engine.Spatial.ApplyCollisionResidency(new CollisionResidencyRequest(
            session,
            new[] { new StaticMeshAsset(GappedWallAsset, default, 0, (uint)vertices.Count, 0, (uint)triangles.Count) },
            vertices.ToArray(),
            triangles.ToArray(),
            new[] { new StaticMeshInstance(GappedWallInstance, GappedWallAsset, new Transform(Vector3.Zero, Quaternion.Identity, Vector3.One)) },
            ReadOnlyMemory<ulong>.Empty,
            ReadOnlyMemory<ulong>.Empty));
        CollisionNavigationReplaceReceipt Publish((ulong Grid, float Radius, float Height, long Column) agent)
        {
            CollisionNavigationConfig defaults = engine.Spatial.DefaultCollisionNavigationConfig();
            CollisionNavigationConfig config = defaults with
            {
                GridId = agent.Grid,
                Character = defaults.Character with
                {
                    Shape = defaults.Character.Shape with
                    {
                        Radius = agent.Radius,
                        StandingHeight = agent.Height,
                        CrouchedHeight = (agent.Radius * 2 + agent.Height) / 2,
                    },
                },
            };
            return engine.Spatial.ReplaceCollisionNavigation(new(session, new(0, -1, 0), new(GappedLength, 5, GappedDepth), config));
        }
        long? Crossing(ulong grid)
        {
            NavigationStepResult step = engine.Spatial.EvaluateNavigationStep(
                new(session, new(3.5f, FootClearance, 2.5f), new(3.5f, FootClearance, 10.5f), 1000, 4096, grid));
            if (step.Outcome != NavigationPathOutcome.Reached) return null;
            foreach (PlanarNavCell cell in step.Path.Span)
                if (cell.Z == 6) return cell.X;
            return null;
        }
        foreach (var agent in GapAgents) Publish(agent);
        foreach (var agent in GapAgents)
            Require(Crossing(agent.Grid) == agent.Column, $"grid {agent.Grid} crossed at {Crossing(agent.Grid)}, not {agent.Column}");
        ReadOnlySpan<NavigationGridInfo> grids = engine.Spatial.ReadNavigationGrids(new(session)).Span;
        Require(grids.Length == 3 && grids[0].GridId == 1 && grids[2].Latest && grids[2].AgentRadius == 1 && grids[2].MaxX == 25,
            $"the session read {grids.Length} grids");

        CollisionNavigationReplaceReceipt again = Publish(GapAgents[1]);
        Require(again.DerivedColumnCount == 0, $"a grid published again derived {again.DerivedColumnCount} columns");
        Require(Crossing(0) == GapAgents[1].Column, "a request naming no grid did not read the grid published last");
        Require(Crossing(1) == GapAgents[0].Column && Crossing(3) == GapAgents[2].Column, "replacing one grid moved another");

        engine.Spatial.ClearNavigation(new(session, 1));
        Require(Crossing(1) is null && Crossing(3) == GapAgents[2].Column, "clearing one grid did not leave the others");
        engine.Spatial.ClearNavigation(new(session));
        Require(engine.Spatial.ReadNavigationGrids(new(session)).Length == 0, "clearing every grid left one");
    }

    // A 0.2-unit body on half-unit cells that steps and drops one cell.
    private static CollisionNavigationConfig Config(IEngineContext engine)
    {
        CollisionNavigationConfig defaults = engine.Spatial.DefaultCollisionNavigationConfig();
        CharacterControllerConfig body = defaults.Character with
        {
            Shape = defaults.Character.Shape with { Radius = 0.1f, StandingHeight = 0.4f, CrouchedHeight = 0.3f },
            Surface = defaults.Character.Surface with
            {
                MaximumStepHeight = (float)CellSize,
                MaximumSlopeRadians = 45 * MathF.PI / 180,
            },
        };
        return defaults with
        {
            GridId = GridId,
            CellSize = CellSize,
            ChunkSize = ChunkSize,
            MaximumCells = MaximumCells,
            Character = body,
            MaximumDrop = CellSize,
            VerticalSearchCells = 1,
        };
    }

    // A row of floor with a wall two cells high across it: the route needs a
    // one-unit step up and drop down, and every refusal says why.
    private static void CheckPolicyAndExplanations(IEngineContext engine)
    {
        using SpatialSession session = engine.Spatial.CreateSession(new(CellSize, ChunkSize, VoxelSurfaceMode.GreedyCubes));
        var edits = new VoxelEdit[WallRow + 1 + 2];
        for (int x = 0; x <= WallRow; x++)
            edits[x] = new(VoxelEditKind.Set, new(x, 0, 0), 1);
        edits[WallRow + 1] = new(VoxelEditKind.Set, new(WallColumn, 1, 0), 1);
        edits[WallRow + 2] = new(VoxelEditKind.Set, new(WallColumn, 2, 0), 1);
        Require(engine.Voxel.ApplyEdits(new(session, edits)).Status == VoxelEditStatus.Accepted, "wall admission failed");
        Vector3 worldMin = new(0, -1, 0), worldMax = new((WallRow + 1) * (float)CellSize, 3, (float)CellSize);
        Vector3 west = new(0.25f, 0.5f, 0.25f), east = new(WallRow * (float)CellSize + 0.25f, 0.5f, 0.25f);
        CollisionNavigationConfig config = Config(engine);
        engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config));

        NavigationStepResult blocked = engine.Spatial.EvaluateNavigationStep(new(session, west, east, (float)CellSize, MaximumVisited));
        // The wall leaves the floors in separate components: NoPath without a
        // search, from the west floor's cell nearest the goal.
        Require(blocked.Outcome == NavigationPathOutcome.NoPath && blocked.Visited == 0 && blocked.NearestPresent
                && blocked.NearestCell == new PlanarNavCell(WallColumn - 1, 1, 0) && blocked.Nearest.X == 1.25f,
            $"NoPath across the wall was not answered from the components: {blocked}");
        PlanarNavCell beforeWall = new(WallColumn - 1, 1, 0), wallTop = new(WallColumn, 3, 0);
        CollisionNavigationEdgeReadout tooHigh = engine.Spatial.ExplainCollisionNavigationEdge(new(session, beforeWall, wallTop));
        Require(tooHigh.Outcome == CollisionNavigationEdgeOutcome.NotNeighbor && !tooHigh.Admitted && tooHigh.ToY == 1.5,
            $"a two-cell rise was not explained: {tooHigh}");
        CollisionNavigationColumnResult wall = engine.Spatial.ExplainCollisionNavigationColumn(new(session, WallColumn, 0));
        Require(wall.Samples.Length == 1 && !wall.BudgetExhausted
                && wall.Samples.Span[0].Outcome == CollisionNavigationSampleOutcome.Support && wall.Samples.Span[0].StandingY == 1.5
                && wall.Samples.Span[0].Stand == new Vector3(WallColumn * (float)CellSize + 0.25f, 1.5f, 0.25f),
            "the wall column was not explained as one support on its top");

        // Searching two levels finds the wall top without climbing it.
        config = config with { VerticalSearchCells = 2 };
        engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config));
        CollisionNavigationEdgeReadout searched = engine.Spatial.ExplainCollisionNavigationEdge(new(session, beforeWall, wallTop));
        Require(searched.Outcome == CollisionNavigationEdgeOutcome.RiseOverStep && !searched.Admitted,
            $"a deeper search changed the step: {searched}");

        // The body's own jump (a 1.2-unit peak) clears the wall it cannot step.
        engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config with { JumpLedges = true, MaximumDrop = 1 }));
        CollisionNavigationEdgeReadout jumped = engine.Spatial.ExplainCollisionNavigationEdge(new(session, beforeWall, wallTop));
        Require(jumped.Outcome == CollisionNavigationEdgeOutcome.JumpTraversable && jumped.Admitted,
            $"the wall was not a jump: {jumped}");
        NavigationStepResult over = engine.Spatial.EvaluateNavigationStep(new(session, west, east, (float)CellSize, MaximumVisited));
        bool jumps = false, drops = false;
        foreach (NavigationPathEdge edge in over.Edges.Span)
        {
            jumps |= edge.Kind == NavigationEdgeKind.Jump;
            drops |= edge.Kind == NavigationEdgeKind.Drop;
        }
        Require(over.Outcome == NavigationPathOutcome.Reached && over.Edges.Length == over.Path.Length && jumps && drops,
            $"the route over the wall did not report its jump and drop: {over}");

        // A one-unit step and drop cross the wall.
        config = config with
        {
            Character = config.Character with { Surface = config.Character.Surface with { MaximumStepHeight = 1 } },
            MaximumDrop = 1,
        };
        engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config));
        Require(engine.Spatial.EvaluateNavigationStep(new(session, west, east, (float)CellSize, MaximumVisited)).Outcome == NavigationPathOutcome.Reached,
            "a step and drop of one unit did not cross the wall");
        CollisionNavigationEdgeReadout step = engine.Spatial.ExplainCollisionNavigationEdge(new(session, beforeWall, wallTop));
        Require(step.Outcome == CollisionNavigationEdgeOutcome.Traversable && step.Admitted, $"the step was not admitted: {step}");

        // A start a fifth of a unit above the floor stands on it only within the snap.
        Vector3 hovering = west + new Vector3(0, 0.2f, 0);
        Require(engine.Spatial.EvaluateNavigationStep(new(session, hovering, east, (float)CellSize, MaximumVisited)).Outcome == NavigationPathOutcome.StartNotWalkable,
            "a start beyond the default snap stood on the floor");
        engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config with { SnapAbove = 0.25 }));
        Require(engine.Spatial.EvaluateNavigationStep(new(session, hovering, east, (float)CellSize, MaximumVisited)).Outcome == NavigationPathOutcome.Reached,
            "a start within the snap did not stand on the floor");
    }

    private static void CheckNoisyMeshFloor(IEngineContext engine)
    {
        using SpatialSession session = engine.Spatial.CreateSession(new(CellSize, ChunkSize, VoxelSurfaceMode.GreedyCubes));
        Vector3[] vertices =
        [
            new(0, 0, 0), new(0, 0, 1),
            new(NoisyFloorLength, NoisyFloorRise, 0), new(NoisyFloorLength, NoisyFloorRise, 1),
        ];
        Triangle[] triangles = [new(0, 1, 2), new(2, 1, 3)];
        engine.Spatial.ApplyCollisionResidency(new CollisionResidencyRequest(
            session,
            new[] { new StaticMeshAsset(NoisyFloorAsset, default, 0, (uint)vertices.Length, 0, (uint)triangles.Length) },
            vertices,
            triangles,
            new[] { new StaticMeshInstance(NoisyFloorInstance, NoisyFloorAsset, new Transform(Vector3.Zero, Quaternion.Identity, Vector3.One)) },
            ReadOnlyMemory<ulong>.Empty,
            ReadOnlyMemory<ulong>.Empty));
        engine.Spatial.ReplaceCollisionNavigation(new(session, new(0, -1, 0), new(NoisyFloorLength, 2, 1), Config(engine)));

        Vector3 west = new(0.25f, FootClearance, 0.25f);
        Vector3 east = new(NoisyFloorLength - 0.25f, FootClearance, 0.25f);
        NavigationStepResult rising = engine.Spatial.EvaluateNavigationStep(new(session, west, east, (float)CellSize, MaximumVisited));
        Require(rising.Outcome == NavigationPathOutcome.Reached && rising.Path.Length == 8,
            $"a floor rising by float noise was not level: {rising.Outcome}");
        NavigationStepResult falling = engine.Spatial.EvaluateNavigationStep(new(session, east, west, (float)CellSize, MaximumVisited));
        Require(falling.Outcome == NavigationPathOutcome.Reached && falling.Path.Length == 8,
            $"a floor falling by float noise was not level: {falling.Outcome}");
    }

    private static void CheckFloor(IEngineContext engine, VoxelAddress first)
    {
        using SpatialSession session = engine.Spatial.CreateSession(new(CellSize, ChunkSize, VoxelSurfaceMode.GreedyCubes));
        var edits = new VoxelEdit[FloorCells];
        for (int index = 0; index < FloorCells; index++)
            edits[index] = new(VoxelEditKind.Set, new(first.X + index, first.Y, first.Z), 1);
        VoxelEditReceipt edit = engine.Voxel.ApplyEdits(new(session, edits));
        Require(edit.Status == VoxelEditStatus.Accepted, "floor admission failed");

        float supportY = (float)((first.Y + 1) * CellSize);
        Vector3 firstSupport = new((float)((first.X + 0.5) * CellSize), supportY, (float)((first.Z + 0.5) * CellSize));
        Vector3 lastSupport = firstSupport + new Vector3((float)((FloorCells - 1) * CellSize), 0, 0);
        // Deliberately nonzero and not aligned to either a cell or chunk boundary.
        Vector3 worldMin = firstSupport - new Vector3(0.35f, 1, 0.35f);
        Vector3 worldMax = lastSupport + new Vector3(0.35f, 2, 0.35f);
        CollisionNavigationConfig config = Config(engine);
        CollisionNavigationReplaceReceipt projection = engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config));
        Require(projection.WalkableCellCount == FloorCells, "unexpected reported walkable count");
        CollisionNavigationReplaceReceipt republished = engine.Spatial.ReplaceCollisionNavigation(new(session, worldMin, worldMax, config));
        Require(republished.DerivedColumnCount == 0 && republished.ReusedColumnCount == projection.DerivedColumnCount
                && republished.ProjectionHash == projection.ProjectionHash,
            "an unchanged republication derived columns again");

        ulong accepted = 0;
        for (int index = 0; index < FloorCells; index++)
        {
            Vector3 support = firstSupport + new Vector3((float)(index * CellSize), 0, 0);
            PlanarNavCell cell = CellAtSupport(support);
            Require(cell == new PlanarNavCell(first.X + index, first.Y + 1, first.Z), "world mapping lost signed coordinates");
            NavigationPathResult self = engine.Spatial.RequestNavigationPath(new(session, cell, cell, MaximumVisited));
            Require(self.Outcome == NavigationPathOutcome.Reached && self.Path.Length == 1,
                "reported walkable cell cannot be queried using world-aligned coordinates");
            accepted++;
        }
        Require(accepted == projection.WalkableCellCount, "queryable cells disagree with receipt count");

        PlanarNavCell start = CellAtSupport(firstSupport);
        PlanarNavCell goal = CellAtSupport(lastSupport);
        NavigationPathResult route = engine.Spatial.RequestNavigationPath(new(session, start, goal, MaximumVisited));
        Require(route.Outcome == NavigationPathOutcome.Reached && route.Path.Length == FloorCells,
            "world-aligned endpoints did not produce a multi-cell path");
        PlanarNavCell middle = route.Path.Span[1];
        Require(middle == new PlanarNavCell(first.X + 1, first.Y + 1, first.Z),
            "returned path cell changed coordinate space");

        PlanarNavCell relative = CellAtSupport(firstSupport - worldMin);
        NavigationPathResult wrongOrigin = engine.Spatial.RequestNavigationPath(new(session, relative, relative, MaximumVisited));
        Require(wrongOrigin.Outcome == NavigationPathOutcome.StartNotWalkable,
            "fixture did not reproduce the publication-box-relative mapping error");

        Vector3 clearance = new(0, FootClearance, 0);
        NavigationStepResult step = engine.Spatial.EvaluateNavigationStep(new(session,
            firstSupport + clearance, lastSupport + clearance, (float)CellSize, MaximumVisited));
        Require(step.Outcome == NavigationPathOutcome.Reached && step.Path.Length == FloorCells
            && step.NextPathCell == middle && step.NextWaypoint.X > firstSupport.X
            && Vector3.Distance(step.Start, firstSupport) < StandTolerance,
            "world-position query failed to resolve support and advance toward the next cell");
    }

    private static PlanarNavCell CellAtSupport(Vector3 support) => new(
        (long)Math.Floor((double)support.X / CellSize),
        (long)Math.Floor((double)support.Y / CellSize),
        (long)Math.Floor((double)support.Z / CellSize));

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException($"Navigation mapping: {message}");
    }
}
