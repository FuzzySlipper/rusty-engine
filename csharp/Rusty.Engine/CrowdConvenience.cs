using System;
using System.Collections.Generic;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct CrowdBody
{
    /// <summary>A grown person at a point, walking at 1.4 m a second. Use <c>with</c> for another.</summary>
    public CrowdBody(ulong Id, Vector3 Position, float YawRadians = 0)
        : this(Id, Position, YawRadians, Radius: 0.3f, Length: 0, Height: 1.8f, Speed: 1.4f, Weight: 1, Room: 0.2f, Narrows: 0.6f, Acceleration: 2, GridId: 0, Leaps: false, CrowdMover.Crowd)
    {
    }
}

public readonly partial record struct CrowdGoal
{
    /// <summary>Stays where it stands, steps aside for who cannot get by, and comes back.</summary>
    public static CrowdGoal Stand(ulong id) => new() { Id = id, Aim = CrowdAim.Stand };

    /// <summary>
    /// Goes to a point, and is there within so many metres of it or as near as others leave room. One that goes there for
    /// another body names it with <paramref name="whom"/>: it neither goes round that one nor brakes for it, and still does not
    /// walk into it. With <paramref name="atFullSpeed"/> it does not slow down before the point as people do, but brakes
    /// only as late as its <see cref="CrowdBody.Acceleration"/> allows.
    /// </summary>
    public static CrowdGoal Go(ulong id, Vector3 to, float within = 0.3f, ulong whom = 0, bool atFullSpeed = false) =>
        new() { Id = id, Aim = CrowdAim.Go, Point = to, Distance = within, Whom = whom, AtFullSpeed = atFullSpeed };

    /// <summary>
    /// Goes to whichever of the points set with <see cref="CrowdConvenience.SetPoints"/> under a number has the shortest way,
    /// by what ways cost now, and changes its mind on the way when that is another.
    /// </summary>
    public static CrowdGoal GoToNearest(ulong id, ulong points, float within = 0.3f) =>
        new() { Id = id, Aim = CrowdAim.Nearest, Whom = points, Distance = within };

    /// <summary>Goes to a point as <see cref="Go"/> says and turns to a yaw there.</summary>
    public static CrowdGoal GoAndFace(ulong id, Vector3 to, float yawRadians, float within = 0.3f, ulong whom = 0, bool atFullSpeed = false) =>
        Go(id, to, within, whom, atFullSpeed) with { Faces = true, YawRadians = yawRadians };

    /// <summary>
    /// Keeps a place so many metres behind another, along the way that one went, and to the right of it. Rows and files
    /// of these are a company.
    /// </summary>
    public static CrowdGoal Follow(ulong id, ulong whom, float back, float right = 0) =>
        new() { Id = id, Aim = CrowdAim.Follow, Whom = whom, Distance = back, Right = right };

    /// <summary>Goes where another body of the crowd has at least so many metres to come.</summary>
    public static CrowdGoal Flee(ulong id, ulong whom, float distance) =>
        new() { Id = id, Aim = CrowdAim.Flee, Whom = whom, Distance = distance };

    /// <summary>Goes at least so many metres from a point, as one walks.</summary>
    public static CrowdGoal Flee(ulong id, Vector3 from, float distance) =>
        new() { Id = id, Aim = CrowdAim.Flee, Point = from, Distance = distance };
}

public readonly partial record struct CrowdDangersRequest
{
    /// <summary>
    /// The smoke, the water and the fires of a place, worth what a frightened person makes of them: a metre through smoke
    /// of a tenth of a gram a cubic metre, in which one sees some ten metres, is worth a detour of 10 metres, one in
    /// the glare of 2.5 kilowatts a square metre, which hurts within a minute, 30, and one knee-deep in water 10. Over 1.2
    /// metres nobody walks. Use <c>with</c> for others.
    /// </summary>
    public CrowdDangersRequest(Crowd Crowd, ReadOnlyMemory<VoxelPlace> Places, ReadOnlyMemory<Fire> Fires = default)
        : this(Crowd, Places, Fires, SmokeMetres: 100, GlareMetres: 5, WaterMetres: 20, WadesMetres: 1.2f)
    {
    }
}

public static class CrowdConvenience
{
    /// <summary>Has everybody go round the smoke and the water of a place and the glare of a fire.</summary>
    public static void SetDangers(this ICrowdService crowds, Crowd crowd, VoxelPlace place, Fire fire) =>
        crowds.SetDangers(new CrowdDangersRequest(crowd, new[] { place }, new[] { fire }));

    /// <summary>The points of a number, for <see cref="CrowdGoal.GoToNearest"/>, instead of those it had.</summary>
    public static void SetPoints(this ICrowdService crowds, Crowd crowd, ulong id, ReadOnlyMemory<Vector3> points) =>
        crowds.SetPoints(new CrowdPointsRequest(crowd, id, points));

    /// <summary>
    /// <see cref="NavigationAreaKind.Dear"/> and <see cref="NavigationAreaKind.Closed"/> navigation areas that a body takes no
    /// notice of, instead of those it left out before. May be changed while the body walks.
    /// </summary>
    public static void SetIgnoredAreas(this ICrowdService crowds, Crowd crowd, ulong id, ReadOnlyMemory<ulong> areas) =>
        crowds.SetIgnoredAreas(new CrowdIgnoredAreasRequest(crowd, id, areas));

    /// <summary>
    /// A crowd over the navigation grids of a session. It is stepped after each update by the time that admitted, or with
    /// <see cref="CrowdStepping.Product"/> only by <see cref="Step"/>.
    /// </summary>
    public static Crowd Create(this ICrowdService crowds, SpatialSession session, CrowdStepping stepping = CrowdStepping.Updates) =>
        crowds.Create(new CrowdCreateRequest(session, stepping));

    /// <summary>
    /// Steps a crowd made with <see cref="CrowdStepping.Product"/> by so many seconds, in this call: what is read next is where
    /// everybody then is. The same steps with the same goals between them come out the same, however many an update makes.
    /// </summary>
    public static void Step(this ICrowdService crowds, Crowd crowd, float seconds) =>
        crowds.Step(new CrowdStepRequest(crowd, seconds));

    /// <summary>Adds bodies, or changes those that are there where they stand.</summary>
    public static void SetBodies(this ICrowdService crowds, Crowd crowd, ReadOnlyMemory<CrowdBody> bodies) =>
        crowds.SetBodies(new CrowdBodiesRequest(crowd, bodies, default));

    /// <summary>Adds a body, or changes it where it stands.</summary>
    public static void SetBody(this ICrowdService crowds, Crowd crowd, CrowdBody body) =>
        crowds.SetBodies(crowd, new[] { body });

    /// <summary>Takes bodies out of the crowd.</summary>
    public static void Remove(this ICrowdService crowds, Crowd crowd, params ulong[] ids) =>
        crowds.SetBodies(new CrowdBodiesRequest(crowd, default, ids));

    /// <summary>Says what bodies are after, until it is said again.</summary>
    public static void SetGoals(this ICrowdService crowds, Crowd crowd, ReadOnlyMemory<CrowdGoal> goals) =>
        crowds.SetGoals(new CrowdGoalsRequest(crowd, goals));

    /// <summary>Says what one body is after, until it is said again.</summary>
    public static void SetGoal(this ICrowdService crowds, Crowd crowd, CrowdGoal goal) =>
        crowds.SetGoals(crowd, new[] { goal });

    /// <summary>Says where a body the product moves is now, each update it moves.</summary>
    public static void Place(this ICrowdService crowds, Crowd crowd, ulong id, Vector3 position, Vector3 velocity, float yawRadians) =>
        crowds.Place(new CrowdPlacesRequest(crowd, new[] { new CrowdPlace(id, position, velocity, yawRadians) }));

    /// <summary>
    /// Says where somebody looks: up to <paramref name="near"/> metres from there everybody thinks each step, beyond
    /// <paramref name="far"/> every eighth, and there they do not go round one another.
    /// </summary>
    public static void SetFocus(this ICrowdService crowds, Crowd crowd, Vector3 point, float near, float far) =>
        crowds.SetFocus(new CrowdFocusRequest(crowd, new[] { point }, near, far));

    /// <summary>One body as the last step left it, if it is in the crowd.</summary>
    public static CrowdWalker? Find(this ReadOnlyMemory<CrowdWalker> walkers, ulong id)
    {
        ReadOnlySpan<CrowdWalker> all = walkers.Span;
        int low = 0, high = all.Length - 1;
        while (low <= high)
        {
            int middle = (low + high) >>> 1;
            if (all[middle].Id == id) return all[middle];
            if (all[middle].Id < id) low = middle + 1;
            else high = middle - 1;
        }
        return null;
    }
}
