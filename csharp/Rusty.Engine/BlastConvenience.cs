using System;
using System.Collections.Generic;
using System.Linq;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct BlastCreateRequest
{
    /// <summary>
    /// Blasts in a place that throw the bodies of a world and are heard on <see cref="AudioBus.Sfx"/>. Use <c>with</c> for
    /// harder throws, wider cells, or none of the sound.
    /// </summary>
    public BlastCreateRequest(VoxelPlace Place, DynamicsWorld World)
        : this(Place, World, 1, 0, false, AudioBus.Sfx, 1)
    {
    }
}

/// <summary>
/// Matters to start from, each a table of numbers to change with <c>with</c>. The pressures are of whole things as they
/// are built, not of the bare matter: a door goes at its lock and a pane by its size.
/// </summary>
public static class BlastMatters
{
    /// <summary>Window panes. A voxel of them is far thicker than a pane, so it weighs less than glass.</summary>
    public static BlastMatter Glass(uint slot) => new(slot, 2_500, 100, 2);

    /// <summary>Doors, shutters, partitions and floors of boards.</summary>
    public static BlastMatter Boards(uint slot) => new(slot, 8_000, 300, 8);

    /// <summary>Walls of loose bricks or of plaster on laths.</summary>
    public static BlastMatter Brick(uint slot) => new(slot, 25_000, 1_500, 25);

    /// <summary>Walls of stone in mortar.</summary>
    public static BlastMatter Stone(uint slot) => new(slot, 120_000, 2_300, 15);
}

public static class BlastConvenience
{
    /// <summary>What a kilogram of TNT holds. Black powder has some 3,000,000.</summary>
    public const double TntJoules = 4_200_000;

    /// <summary>So many cubes may fly of each body that a blast or a fire breaks.</summary>
    private const uint FewestCubes = 12;

    /// <summary>Joules of flames for a kilogram of TNT: about half of what its gas gives as it burns in the air.</summary>
    public const float TntFlame = 5_000_000;

    /// <summary>Says what material slots stand. The rest stand whatever comes.</summary>
    public static void SetMatters(this IBlastService blasts, Blast blast, params BlastMatter[] matters) =>
        blasts.SetMatters(new BlastMattersRequest(blast, matters, default));

    /// <summary>
    /// Sets off kilograms of TNT at a point of the session's frame, with <paramref name="smoke"/> grams of smoke and
    /// <paramref name="flame"/> joules of flames for the fires of the place. Its fronts say <paramref name="id"/>.
    /// </summary>
    public static void Detonate(this IBlastService blasts, Blast blast, Vector3 position, float kilograms, float smoke = 0, float flame = 0, ulong id = 0) =>
        blasts.Detonate(new BlastChargesRequest(blast, new[] { new BlastCharge(position, kilograms * TntJoules, smoke, flame, id) }));

    /// <summary>What blasts did at one point of the session's frame.</summary>
    public static BlastSample Sample(this IBlastService blasts, Blast blast, Vector3 point)
    {
        ReadOnlyMemory<Vector3> points = new[] { point };
        return blasts.Sample(new BlastSampleRequest(blast, points)).Span[0];
    }

    /// <summary>How so many kilograms of TNT at a point are heard by each of <paramref name="ears"/>, in their order.</summary>
    public static ReadOnlyMemory<BlastHeard> Hear(this IBlastService blasts, Blast blast, Vector3 position, float kilograms, ReadOnlyMemory<Vector3> ears) =>
        blasts.Hear(new BlastHearRequest(blast, new BlastCharge(position, kilograms * TntJoules, 0, 0, 0), ears));

    /// <summary>
    /// Adds the edits that take the session's voxels that broke away. Solids and pieces of voxel bodies
    /// (<see cref="BreakBodies(ReadOnlyMemory{BlastBreak}, IVoxelBodiesService, Action{VoxelBodyEditResult}, uint)"/>) are not among them; what the product leaves stands again for the next charge.
    /// </summary>
    public static void AddEdits(this ReadOnlyMemory<BlastBreak> breaks, ICollection<VoxelEdit> edits)
    {
        foreach (BlastBreak broken in breaks.Span)
        {
            if (broken.Kind == BlastBreakKind.Voxel)
                edits.Add(new VoxelEdit(0, VoxelEditKind.Clear, broken.Address, 0));
        }
    }

    /// <summary>
    /// Takes the cells out of voxel bodies that broke, as <see cref="AddEdits"/> does the session's voxels: one edit for each
    /// body. <paramref name="then"/> is shown what each edit did, to take the pieces; those of fewer than
    /// <paramref name="rubbleBelow"/> cells are gone. Bodies that went before are passed over.
    /// </summary>
    public static void BreakBodies(this ReadOnlyMemory<BlastBreak> breaks, IVoxelBodiesService bodies, Action<VoxelBodyEditResult>? then = null, uint rubbleBelow = 0) =>
        breaks.BreakBodies(bodies, default, then, rubbleBelow);

    /// <summary>
    /// As <see cref="BreakBodies(ReadOnlyMemory{BlastBreak}, IVoxelBodiesService, Action{VoxelBodyEditResult}, uint)"/>, with
    /// what a fire did to bodies since (<see cref="FireConvenience.BurnBodies"/>) in the same edits. One after the other would
    /// lose what the second did to a piece that the first broke off, which is another body then. What is in
    /// <paramref name="shatters"/> comes apart about what the blasts broke.
    /// </summary>
    /// <remarks>With <paramref name="debris"/> what goes of them flies off: that many cubes of all the bodies together.</remarks>
    public static void BreakBodies(this ReadOnlyMemory<BlastBreak> breaks, IVoxelBodiesService bodies, ReadOnlyMemory<FireChange> burnt,
        Action<VoxelBodyEditResult>? then = null, uint rubbleBelow = 0, ReadOnlyMemory<VoxelBodyShatter> shatters = default,
        VoxelDebris debris = default, ReadOnlyMemory<VoxelDebrisMatter> debrisMatters = default)
    {
        // Plain loops: a query is compiled for the structs it is first used with, in the update in which something breaks.
        Dictionary<VoxelBodyReference, List<VoxelBodyBrush>>? broke = null;
        Dictionary<VoxelBodyReference, List<VoxelDebrisHit>>? blown = null;
        int all = 0;
        foreach (BlastBreak broken in breaks.Span)
        {
            if (broken.Kind != BlastBreakKind.Body) continue;
            broke ??= [];
            VoxelBodyReference body = new(broken.Id);
            if (!broke.TryGetValue(body, out List<VoxelBodyBrush>? brushes)) broke[body] = brushes = [];
            // Boxes, because voxels that broke side by side leave nothing between them.
            brushes.Add(VoxelBodyBrush.Box(broken.Position, new Vector3(broken.Size / 2), Quaternion.Identity));
            if (debris.Most == 0) continue;
            all++;
            blown ??= [];
            if (!blown.TryGetValue(body, out List<VoxelDebrisHit>? hits)) blown[body] = hits = [];
            hits.Add(new(broken.Velocity));
        }
        if (FireConvenience.CellsOfBodies(burnt) is { } burns)
        {
            List<VoxelBodyCellEdit> goes = [], chars = [];
            List<VoxelDebrisHit> burning = [];
            foreach (Dictionary<VoxelBodyCell, uint> cells in burns.Values) all += cells.Count;
            foreach ((VoxelBodyReference body, Dictionary<VoxelBodyCell, uint> cells) in burns)
            {
                goes.Clear();
                chars.Clear();
                List<VoxelBodyBrush>? brushes = null;
                broke?.Remove(body, out brushes);
                // An edit's brushes leave the cells it names alone, so what chars where the blast is does so before.
                foreach ((VoxelBodyCell cell, uint slot) in cells) (brushes is not null && slot != 0 ? chars : goes).Add(new(cell, slot, 0));
                if (chars.Count > 0) bodies.Edit(new VoxelBodyEditRequest(body, chars.ToArray()) with { Split = false });
                burning.Clear();
                if (debris.Most > 0)
                {
                    burning.AddRange(Enumerable.Repeat(VoxelDebrisHit.Burnt, goes.Count));
                    if (brushes is not null) burning.AddRange(blown![body]);
                }
                Edit(new VoxelBodyEditRequest(body, goes.ToArray()) with
                {
                    Brushes = brushes?.ToArray(), Shatters = brushes is null ? default : shatters, DebrisHits = burning.ToArray(),
                });
            }
        }
        if (broke is null) return;
        foreach ((VoxelBodyReference body, List<VoxelBodyBrush> brushes) in broke)
            Edit(new VoxelBodyEditRequest(body, brushes.ToArray()) with { Shatters = shatters, DebrisHits = blown?[body].ToArray() });

        void Edit(VoxelBodyEditRequest edit)
        {
            edit = edit with { RubbleBelow = rubbleBelow };
            if (debris.Most > 0)
            {
                // Each has its share of what is to fly, and one that is hardly hit still some.
                float share = (edit.Brushes.Length + edit.Cells.Length) / (float)Math.Max(all, 1);
                edit = edit with { Debris = debris with { Most = Math.Max((uint)(debris.Most * share), Math.Min(debris.Most, FewestCubes)) }, DebrisMatters = debrisMatters };
            }
            VoxelBodyEditResult result = bodies.Edit(edit);
            if (result.Before.Present) then?.Invoke(result);
        }
    }
}

/// <summary>What the front of one charge did to someone, once it had passed.</summary>
/// <param name="Charge">The charge's <c>Id</c>.</param>
/// <param name="Peak">The highest pressure over the outside's, or over what an earlier charge had left there, Pa.</param>
/// <param name="Impulse">All of the pressure added up, Pa·s.</param>
/// <param name="Direction">Which way it ran.</param>
/// <param name="Gust">The fastest wind until then, m/s. Through a doorway it grows for longer: see <see cref="BlastExposure.Here"/>.</param>
/// <param name="Before">
/// The peak it was told with before, if this is the same front once more, which grew after it was told; else 0. Only one
/// that is told sooner than <see cref="BlastExposure.Settles"/> comes again, and what it does then is what it does beyond that.
/// </param>
public readonly record struct BlastHit(ulong Charge, float Peak, float Impulse, Vector3 Direction, float Gust, float Before = 0);

/// <summary>
/// Keeps count of what blasts do to something that is not a body of the Dynamics world, such as a character: the push
/// it gets in each step, and the front of each charge as it comes. What a front does to anyone is the product's.
/// </summary>
/// <param name="tells">
/// Seconds a front is felt before it is told, <see cref="Settles"/> at most. After 0.01 s most have their peak and about half
/// their push. Some that come from afar grow a good deal after that, as an echo runs into them, and are then told again.
/// </param>
public sealed class BlastExposure(float tells = BlastExposure.Settles)
{
    /// <summary>Seconds a front is felt before it is told of: its peak is over, and most of its push.</summary>
    public const float Settles = 0.03f;

    /// <summary>
    /// Seconds between a front's coming to two places side by side, at most: fronts of one charge that are closer
    /// than this in time are the same one. Two at one place are farther apart.
    /// </summary>
    private const float Same = 0.008f;

    /// <summary>How many times its peak a front has to come to for it to be told again.</summary>
    private const float Grows = 1.25f;

    private readonly Vector3[] _points = new Vector3[3];
    private readonly Queue<BlastHit> _passed = new();
    private BlastSample _was;
    private Vector3 _heave;
    private Vector3 _drag;
    private bool _known;

    // The front that waits, as it is where it was met, how many had come there with it, and in which round.
    private bool _waits;
    private BlastFront _front;
    private uint _fronts;
    private uint _round;

    /// <summary>The peak it was told with while it still waits, or 0.</summary>
    private float _told;

    /// <summary>What there is where it is now.</summary>
    public BlastSample Here => _was;

    /// <summary>Follows it to <paramref name="point"/>, once a step.</summary>
    public void Step(IBlastService blasts, Blast blast, Vector3 point)
    {
        // Pushes add up at a place, so what it got is what was added where it was.
        Vector3 left = _known ? _points[1] : point;
        if (!_waits) _points[2] = left;
        (_points[0], _points[1]) = (left, point);
        ReadOnlySpan<BlastSample> samples = blasts.Sample(new BlastSampleRequest(blast, _points)).Span;
        (BlastSample there, BlastSample here) = (samples[0], samples[1]);
        bool forgotten = there.Round != _was.Round;
        (_heave, _drag) = !_known ? (Vector3.Zero, Vector3.Zero)
            : forgotten ? (there.Heave, there.Drag)
            : (there.Heave - _was.Heave, there.Drag - _was.Drag);
        if (_waits) Follow(samples[2]);
        long came = !_known ? 0 : forgotten ? there.Fronts : (long)there.Fronts - _was.Fronts;
        // Of more than two at once the first are lost.
        if (came > 1) Meet(there.Before, there.Fronts - 1, there.Round, left);
        if (came > 0) Meet(there.Front, there.Fronts, there.Round, left);
        // One that runs the other way is already here, and not yet where it was.
        if (_known && here.Fronts > 0 && here.Front.Since < Same) Meet(here.Front, here.Fronts, here.Round, point);
        _was = here;
        _known = true;
    }

    /// <summary>Reads the front that waits again, where it was met.</summary>
    private void Follow(BlastSample met)
    {
        if (met.Round != _round || met.Fronts > _fronts + 1) End();
        else _front = met.Fronts == _fronts ? met.Front : met.Before;
    }

    /// <summary>Another front came, unless it is the one that waits, come to the next place.</summary>
    private void Meet(BlastFront front, uint fronts, uint round, Vector3 point)
    {
        if (_waits && front.Charge == _front.Charge && MathF.Abs(front.Since - _front.Since) < Same) return;
        if (_waits) End();
        (_waits, _told, _front, _fronts, _round, _points[2]) = (true, 0, front, fronts, round, point);
    }

    private void End()
    {
        if (_told == 0 || _front.Peak > _told * Grows) _passed.Enqueue(Told());
        _waits = false;
    }

    /// <summary>
    /// The push of the last step on something of so many cubic metres that shows the wind so many square metres, N·s.
    /// By its mass, that is a change of velocity.
    /// </summary>
    public Vector3 Push(float volume, float area) => _heave * volume + _drag * area;

    /// <summary>A front that came by, each once and in turn, as soon as it has done most of what it does.</summary>
    public bool TryTake(out BlastHit hit)
    {
        if (_waits && _front.Since >= Settles) End();
        if (_passed.TryDequeue(out hit)) return true;
        if (!_waits || _told > 0 || _front.Since < tells) return false;
        hit = Told();
        _told = _front.Peak;
        return true;
    }

    private BlastHit Told() => new(_front.Charge, _front.Peak, _front.Impulse, _front.Direction, _front.Gust, _told);
}
