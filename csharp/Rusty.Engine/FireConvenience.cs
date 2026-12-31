using System;
using System.Collections.Generic;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct FireCreateRequest
{
    /// <summary>
    /// A fire over the session's voxels. Use <c>with</c> for open ground beside them, another seed or
    /// <see cref="FireStepping.Product"/>.
    /// </summary>
    public FireCreateRequest(SpatialSession Session)
        : this(Session, 1, false, FireStepping.Updates)
    {
    }
}

/// <summary>
/// Matters to start from, each a table of numbers to change with <c>with</c>. The burning times are for looking at: a
/// real beam burns for an hour.
/// </summary>
public static class FireMatters
{
    /// <summary>Dry grass and stubble, a cover on open ground: a quick front that wind drives.</summary>
    public static FireMatter Grass(uint slot) => new()
    {
        MaterialSlot = slot, Ignites = 300, Skin = 110, Sheds = 40, Power = 350_000, Seconds = 14, Grows = 1,
        Sustains = 1.2f, Creeps = 0.04f, Smoke = 5, Holds = 0.6f,
    };

    /// <summary>
    /// Boards and beams. They char to voxels of <paramref name="charSlot"/>, which <see cref="Char"/> says the rest
    /// of, and burn away.
    /// </summary>
    public static FireMatter Timber(uint slot, uint charSlot) => new()
    {
        MaterialSlot = slot, Ignites = 330, Skin = 2_500, Sheds = 10, Power = 200_000, Seconds = 120, Grows = 8,
        Sustains = 1, Smoke = 1.5f, Holds = 1, Chars = true, CharSlot = charSlot,
    };

    /// <summary>Timber half burnt: it catches again as soon and leaves nothing.</summary>
    public static FireMatter Char(uint slot) => Timber(slot, slot) with { Chars = false, CharSlot = 0 };

    /// <summary>Thatch, straw and hay: soon alight, long smouldering, a lot of smoke.</summary>
    public static FireMatter Thatch(uint slot) => new()
    {
        MaterialSlot = slot, Ignites = 280, Skin = 400, Sheds = 25, Power = 300_000, Seconds = 45, Grows = 3,
        Sustains = 1.2f, Creeps = 0.002f, Smoke = 6, Holds = 2,
    };

    /// <summary>Curtains, carpets and bedding.</summary>
    public static FireMatter Cloth(uint slot) => new()
    {
        MaterialSlot = slot, Ignites = 310, Skin = 700, Sheds = 15, Power = 250_000, Seconds = 30, Grows = 3,
        Sustains = 1.1f, Creeps = 0.002f, Smoke = 4, Holds = 1.5f,
    };

    /// <summary>Spilt oil, a cover: fire runs along it.</summary>
    public static FireMatter Oil(uint slot) => new()
    {
        MaterialSlot = slot, Ignites = 180, Skin = 200, Sheds = 10, Power = 900_000, Seconds = 40, Grows = 1,
        Sustains = 3, Creeps = 0.1f, Smoke = 20,
    };

    /// <summary>Windows. They do not burn: hot on one side they crack, and fall out piece by piece. That lets air in.</summary>
    public static FireMatter Glass(uint slot) => new() { MaterialSlot = slot, Ignites = 120, Skin = 9_000, Sheds = 20, Breaks = true };
}

public static class FireConvenience
{
    /// <summary>The cover of a column of open ground where nothing grows or lies.</summary>
    public const uint Bare = uint.MaxValue;

    /// <summary>Says how material slots burn.</summary>
    public static void SetMatters(this IFireService fires, Fire fire, params FireMatter[] matters) =>
        fires.SetMatters(new FireMattersRequest(fire, matters, default));

    /// <summary>
    /// Gives a fire weather of its own, which it keeps: the wind in metres a second, and rain in millimetres an hour.
    /// One that burns in a voxel place has the place's without this.
    /// </summary>
    public static void SetWeather(this IFireService fires, Fire fire, Vector3 wind, float rain = 0) =>
        fires.SetWeather(new FireWeatherRequest(fire, wind, rain));

    /// <summary>
    /// Has a fire made with <see cref="FireStepping.Product"/> burn on by so many seconds, after all that was done before this
    /// call. What is read of it next is how it then is. The same steps with the same calls between them come out the same,
    /// however many an update makes.
    /// </summary>
    public static void Step(this IFireService fires, Fire fire, double seconds) =>
        fires.Step(new FireStepRequest(fire, seconds));

    /// <summary>Holds a flame to what is at a point, or moves the one with its id.</summary>
    public static void SetTorch(this IFireService fires, Fire fire, ulong id, Vector3 position, float watts = 3_000) =>
        fires.SetTorches(new FireTorchesRequest(fire, new[] { new FireTorch(id, position, watts) }, default));

    /// <summary>Takes the torch with <paramref name="id"/> away. What it lit burns on.</summary>
    public static void RemoveTorch(this IFireService fires, Fire fire, ulong id) =>
        fires.SetTorches(new FireTorchesRequest(fire, default, new[] { id }));

    /// <summary>Gives heat and smoke to these voxel places and burns in their air.</summary>
    public static void SetPlaces(this IFireService fires, Fire fire, params VoxelPlace[] places) =>
        fires.SetPlaces(new FirePlacesRequest(fire, places));

    /// <summary>
    /// Lets voxel bodies burn. Those detached from the fire's session, and the pieces of those it has, need no saying.
    /// </summary>
    public static void SetBodies(this IFireService fires, Fire fire, params VoxelBodyReference[] bodies) =>
        fires.SetBodies(new FireBodiesRequest(fire, bodies, default));

    /// <summary>Fills a box with flames at once.</summary>
    public static void Flare(this IFireService fires, Fire fire, Vector3 center, Vector3 halfExtents, float joules) =>
        fires.Flare(new FireFlaresRequest(fire, new[] { new FireFlare(center, halfExtents, joules) }));

    /// <summary>Puts out the flames in a box and leaves millimetres of <paramref name="water"/> on what is there.</summary>
    public static void Wet(this IFireService fires, Fire fire, Vector3 center, Vector3 halfExtents, float water) =>
        fires.Wet(new FireSplashesRequest(fire, new[] { new FireSplash(center, halfExtents, water) }));

    /// <summary>Lays oil, straw or a carpet on what is solid in a box and has air over it.</summary>
    public static void Cover(this IFireService fires, Fire fire, Vector3 center, Vector3 halfExtents, uint materialSlot, float amount = 1) =>
        fires.Cover(new FireCoversRequest(fire, new[] { new FireCover(center, halfExtents, materialSlot, amount) }));

    /// <summary>
    /// What of a fire is in these bodies now, as bytes for a save, waiting until its worker has written it. A product that
    /// would not wait calls <see cref="IFireService.BeginCapture"/> and reads it with <c>Wait</c> false in a later update.
    /// Changes that <see cref="IFireService.ReadChanges(Fire)"/> gives in the same update, after this, belong to it: make them
    /// so in what is saved beside it.
    /// </summary>
    public static FireCaptureResult CaptureBodies(this IFireService fires, Fire fire, params VoxelBodyReference[] bodies) =>
        fires.Capture(new FireCaptureRequest(fire, bodies, default));

    /// <summary>The same of the session's voxels: those of a box from <paramref name="corner"/>, <paramref name="size"/> voxels large.</summary>
    public static FireCaptureResult CaptureVoxels(this IFireService fires, Fire fire, VoxelAddress corner, VoxelBodyCell size) =>
        fires.Capture(new FireCaptureRequest(fire, default, new[] { new FireVoxelBox(corner, size) }));

    /// <summary>The same of bodies and boxes together.</summary>
    public static FireCaptureResult Capture(this IFireService fires, FireCaptureRequest request)
    {
        fires.BeginCapture(request);
        FireCaptureResult captured = fires.ReadCapture(new FireCaptureReadRequest(request.Fire, true));
        return captured.Ready ? captured : throw new TimeoutException("The fire's worker did not answer.");
    }

    /// <summary>What was captured of one body or box, to keep.</summary>
    public static ReadOnlyMemory<byte> BytesOf(this FireCaptureResult captured, FireCapturedPart part) =>
        captured.Bytes.Slice((int)part.First, (int)part.Length);

    /// <summary>
    /// Has a body in the fire (<see cref="SetBodies"/>) burn on as what was captured of it, or of another of as many cells.
    /// Cells where nothing that burns is any more are left out, and counted.
    /// </summary>
    public static FireRestoreResult RestoreBody(this IFireService fires, Fire fire, VoxelBodyReference body, ReadOnlyMemory<byte> captured) =>
        fires.Restore(new FireRestoreRequest(fire, body, default, captured));

    /// <summary>The same for voxels, the lowest of the box now at <paramref name="corner"/>.</summary>
    public static FireRestoreResult RestoreVoxels(this IFireService fires, Fire fire, VoxelAddress corner, ReadOnlyMemory<byte> captured) =>
        fires.Restore(new FireRestoreRequest(fire, default, corner, captured));

    /// <summary>Fire at one point of the session's frame.</summary>
    public static FireSample Sample(this IFireService fires, Fire fire, Vector3 point)
    {
        ReadOnlyMemory<Vector3> points = new[] { point };
        return fires.Sample(new FireSampleRequest(fire, points)).Span[0];
    }

    /// <summary>
    /// Adds the edits that make the session's voxels what the fire says they are: charred ones of their new slot, burnt
    /// and broken ones gone or of what remains. A product that wants some of them otherwise leaves those out. What happened
    /// to bodies (<see cref="BurnBodies"/>) and to solids of places (<see cref="FireChange.Panel"/>) is not among them.
    /// </summary>
    public static void AddEdits(this ReadOnlyMemory<FireChange> changes, ICollection<VoxelEdit> edits)
    {
        foreach (FireChange change in changes.Span)
        {
            if (!IsOfSession(change)) continue;
            edits.Add(change.Solid
                ? new VoxelEdit(0, VoxelEditKind.Set, change.Address, change.MaterialSlot)
                : new VoxelEdit(0, VoxelEditKind.Clear, change.Address, 0));
        }
    }

    /// <summary>Whether a voxel of the session is another now.</summary>
    internal static bool IsOfSession(FireChange change) =>
        !change.Ground && change.Body.Value == 0 && change.Panel.Place == 0 && Turns(change);

    /// <summary>What flies of a voxel that the fire took.</summary>
    internal static VoxelDebrisHit Debris(FireEvent took) => took == FireEvent.Broke ? VoxelDebrisHit.Drops : VoxelDebrisHit.Burnt;

    /// <summary>
    /// Makes voxel bodies what the fire says they are, as <see cref="AddEdits"/> does the session's voxels: one edit for
    /// each that changed, which breaks it where it burnt through. <paramref name="then"/> is shown what each edit did, to
    /// take and draw the pieces, which burn on by themselves; pieces of fewer than <paramref name="rubbleBelow"/> cells
    /// are gone. Bodies that went before are passed over. Where a blast breaks bodies too, make both so in one with
    /// <see cref="BlastConvenience.BreakBodies(ReadOnlyMemory{BlastBreak}, IVoxelBodiesService, ReadOnlyMemory{FireChange}, Action{VoxelBodyEditResult}, uint, ReadOnlyMemory{VoxelBodyShatter}, VoxelDebris, ReadOnlyMemory{VoxelDebrisMatter})"/>.
    /// </summary>
    public static void BurnBodies(this ReadOnlyMemory<FireChange> changes, IVoxelBodiesService bodies, Action<VoxelBodyEditResult>? then = null, uint rubbleBelow = 0) =>
        default(ReadOnlyMemory<BlastBreak>).BreakBodies(bodies, changes, then, rubbleBelow);

    /// <summary>The material that each cell of a body is to have, 0 for none.</summary>
    internal static Dictionary<VoxelBodyReference, Dictionary<VoxelBodyCell, uint>>? CellsOfBodies(ReadOnlyMemory<FireChange> changes)
    {
        Dictionary<VoxelBodyReference, Dictionary<VoxelBodyCell, uint>>? burnt = null;
        foreach (FireChange change in changes.Span)
        {
            if (change.Body.Value == 0 || !Turns(change)) continue;
            burnt ??= [];
            if (!burnt.TryGetValue(change.Body, out Dictionary<VoxelBodyCell, uint>? cells)) burnt[change.Body] = cells = [];
            // Of what happened to a cell the last holds.
            cells[change.BodyCell] = change.Solid ? change.MaterialSlot : 0;
        }
        return burnt;
    }

    /// <summary>Whether what is there is another thing after it.</summary>
    private static bool Turns(FireChange change) => change.Event is FireEvent.Charred or FireEvent.Burnt or FireEvent.Broke;
}
