using System.Numerics;

namespace Rusty.Engine.Interaction;

/// <summary>Product identity plus incarnation; reuse of an identity must change its revision.</summary>
public readonly record struct InteractionTarget(ulong Id, ulong Revision);
public enum InteractionVisibility { Unknown, Visible, Occluded }
public enum InteractionAvailability { Available, Unavailable, Locked, Invalid }
public enum InteractionRoute { Unknown, Reachable, Unreachable }
public enum InteractionReason { Ready, NoCandidate, OutsideQuery, OutOfReach, VisibilityUnknown, Occluded, Unavailable, Locked, InvalidTarget, StaleTarget }

/// <summary>Call-local product facts. ReachDistance is interaction distance in world units;
/// Route is separate evidence about walking, never inferred from line of sight.</summary>
public readonly record struct InteractionCandidate(
    InteractionTarget Target, string Label, Vector3 Point, float ReachDistance,
    InteractionVisibility Visibility, InteractionAvailability Availability,
    float Priority = 0, InteractionRoute Route = InteractionRoute.Unknown);

/// <summary>Reticle or free-cursor ray. Cone angles are radians and distances are world units.
/// Release bounds must contain acquisition bounds. Higher priority wins, then weighted
/// angular/distance score, then stable ID/revision. DistanceOrigin optionally separates
/// player reach from an offset free-cursor ray origin. Weights are nonnegative.
/// AimMargin, in units of the score (radians with the weights left out), puts aim first: whatever
/// is Ready and scores best in the acquisition bounds wins, and only among those within the margin
/// of it do the selected target, then priority, then the score decide. Without it the selected
/// target holds inside the release bounds and priority comes before aim.</summary>
public readonly record struct InteractionQuery(
    Vector3 Origin, Vector3 Direction, float AcquireAngleRadians, float ReleaseAngleRadians,
    float MaximumDistance, float ReleaseDistance, float AngularWeight = 1, float DistanceWeight = 0, Vector3? DistanceOrigin = null,
    float? AimMargin = null);

public readonly record struct InteractionObservation(
    InteractionCandidate Candidate, float Distance, float AngleRadians, bool WithinAcquisition,
    bool WithinRelease, InteractionReason Reason, bool Selected);

/// <summary>Copied query facts. Selection never implies activation or a walking route.</summary>
public sealed record InteractionReadout(InteractionTarget? Selected, InteractionReason Reason,
    IReadOnlyList<InteractionObservation> Candidates);

/// <summary>What Update or Preview selects and why, when the caller keeps the list of observations.</summary>
public readonly record struct InteractionPick(InteractionTarget? Selected, InteractionReason Reason);

/// <summary>Optional product-held sticky focus. No registry, spatial state, input loop or effects.</summary>
public sealed class InteractionFocus
{
    private readonly Comparison<InteractionObservation> _rank;
    // What _rank reads: the query in hand, and the score up to which its candidates count as equally aimed at.
    private InteractionQuery _query;
    private double _level;

    public InteractionFocus() => _rank = Rank;

    public InteractionTarget? Selected { get; private set; }
    public void Clear() => Selected = null;

    /// <summary>Updates ordinary human focus. Cycle direction is -1, 0 or +1; cycling is explicit, and
    /// with an AimMargin goes round the targets within it.</summary>
    public InteractionReadout Update(ReadOnlySpan<InteractionCandidate> candidates, InteractionQuery query, int cycleDirection = 0)
    {
        InteractionReadout readout = Preview(candidates, query, cycleDirection);
        Selected = readout.Selected;
        return readout;
    }

    /// <summary>The same, writing the readout's candidates over a list the caller keeps: it allocates
    /// only when the list has to grow.</summary>
    public InteractionPick Update(ReadOnlySpan<InteractionCandidate> candidates, InteractionQuery query,
        List<InteractionObservation> observations, int cycleDirection = 0)
    {
        InteractionPick pick = Preview(candidates, query, observations, cycleDirection);
        Selected = pick.Selected;
        return pick;
    }

    /// <summary>What Update would select from these facts, by the same acquisition, retention and
    /// ranking; Selected does not change. Ordinary use still goes through Update and UseFocused.</summary>
    public InteractionReadout Preview(ReadOnlySpan<InteractionCandidate> candidates, InteractionQuery query, int cycleDirection = 0)
    {
        List<InteractionObservation> rows = [];
        InteractionPick pick = Preview(candidates, query, rows, cycleDirection);
        return new(pick.Selected, pick.Reason, rows.AsReadOnly());
    }

    /// <summary>The same, writing the readout's candidates over a list the caller keeps: it allocates
    /// only when the list has to grow.</summary>
    public InteractionPick Preview(ReadOnlySpan<InteractionCandidate> candidates, InteractionQuery query,
        List<InteractionObservation> observations, int cycleDirection = 0)
    {
        if (cycleDirection is < -1 or > 1) throw new ArgumentOutOfRangeException(nameof(cycleDirection));
        Evaluate(candidates, query, observations);
        InteractionTarget? first = null, held = null;
        int eligible = 0, current = -1;
        bool heldLevel = false;
        foreach (InteractionObservation row in observations)
        {
            if (row.Reason != InteractionReason.Ready) continue;
            bool level = IsLevel(Score(row)), isSelected = row.Candidate.Target == Selected;
            if (isSelected && held is null) (held, heldLevel) = (Selected, level);
            if (!row.WithinAcquisition || !level) continue;
            if (isSelected && current < 0) current = eligible;
            first ??= row.Candidate.Target;
            eligible++;
        }
        InteractionTarget? next = held is not null && (heldLevel || eligible == 0) ? held : first;
        if (cycleDirection != 0 && eligible > 0)
        {
            int chosen = current < 0 ? (cycleDirection > 0 ? 0 : eligible - 1)
                : (current + cycleDirection + eligible) % eligible;
            foreach (InteractionObservation row in observations)
                if (row.Reason == InteractionReason.Ready && row.WithinAcquisition && IsLevel(Score(row)) && chosen-- == 0)
                {
                    next = row.Candidate.Target;
                    break;
                }
        }
        return Pick(observations, next);
    }

    /// <summary>Read-only agent or UI query; does not acquire, switch, aim or use a target.</summary>
    public InteractionReadout Observe(ReadOnlySpan<InteractionCandidate> candidates, InteractionQuery query)
        => Readout(candidates, query, includeOutside: false);

    /// <summary>Lists all supplied candidates, including off-reticle/out-of-range rejection facts.
    /// Unlike Observe, this is for discovery; it does not change selection or broaden use eligibility.</summary>
    public InteractionReadout Inspect(ReadOnlySpan<InteractionCandidate> candidates, InteractionQuery query)
        => Readout(candidates, query, includeOutside: true);

    /// <summary>Explicit target-ID assistance removes only the need to aim a ray at the object.
    /// Fresh identity, availability, visibility, reach and query range still apply. It does not turn the camera.</summary>
    public static InteractionReason RevalidateTarget(InteractionTarget target, ReadOnlySpan<InteractionCandidate> current, InteractionQuery query)
        => Revalidate(target, current, query with { AcquireAngleRadians = MathF.PI, ReleaseAngleRadians = MathF.PI, ReleaseDistance = query.MaximumDistance });

    /// <summary>Rechecks freshly supplied facts at use time. The product then invokes its ordinary
    /// action path only on Ready. Never use a previously returned observation as authorization.</summary>
    public static InteractionReason Revalidate(InteractionTarget target, ReadOnlySpan<InteractionCandidate> current, InteractionQuery query)
    {
        bool identityPresent = false;
        foreach (InteractionCandidate candidate in current)
        {
            if (candidate.Target.Id != target.Id) continue;
            identityPresent = true;
            if (candidate.Target != target) continue;
            InteractionObservation row = EvaluateOne(candidate, query);
            return row.WithinRelease ? row.Reason : InteractionReason.OutsideQuery;
        }
        return identityPresent ? InteractionReason.StaleTarget : InteractionReason.InvalidTarget;
    }

    private InteractionReadout Readout(ReadOnlySpan<InteractionCandidate> candidates, InteractionQuery query, bool includeOutside)
    {
        List<InteractionObservation> rows = [];
        Evaluate(candidates, query, rows, includeOutside);
        InteractionPick pick = Pick(rows, Selected);
        return new(pick.Selected, pick.Reason, rows.AsReadOnly());
    }

    /// <summary>Marks a target's rows as selected, if it can be, and says why nothing is otherwise.</summary>
    private static InteractionPick Pick(List<InteractionObservation> rows, InteractionTarget? selected)
    {
        InteractionTarget? live = null;
        InteractionReason? acquired = null;
        for (int i = 0; i < rows.Count; i++)
        {
            InteractionObservation row = rows[i];
            if (row.WithinAcquisition) acquired ??= row.Reason;
            if (row.Candidate.Target != selected || !row.WithinRelease || row.Reason != InteractionReason.Ready) continue;
            rows[i] = row with { Selected = true };
            live = selected;
        }
        return new(live, live.HasValue ? InteractionReason.Ready
            : rows.Count == 0 ? InteractionReason.NoCandidate
            : acquired ?? InteractionReason.OutsideQuery);
    }

    /// <summary>Writes the candidates' observations over the rows, best first.</summary>
    private void Evaluate(ReadOnlySpan<InteractionCandidate> candidates, InteractionQuery query, List<InteractionObservation> rows, bool includeOutside = false)
    {
        rows.Clear();
        _query = query;
        double best = double.PositiveInfinity;
        foreach (InteractionCandidate candidate in candidates)
        {
            InteractionObservation row = EvaluateOne(candidate, query);
            if (includeOutside || row.WithinRelease) rows.Add(row);
            if (row.WithinAcquisition && row.Reason == InteractionReason.Ready) best = Math.Min(best, Score(row));
        }
        // With a margin and nothing to select, the score alone ranks: the reason given is that of what is aimed at best.
        _level = query.AimMargin is not { } margin ? double.PositiveInfinity
            : double.IsPositiveInfinity(best) ? double.NegativeInfinity : best + margin;
        rows.Sort(_rank);
    }

    private double Score(in InteractionObservation row) => _query.AngularWeight * (double)row.AngleRadians + _query.DistanceWeight * (double)row.Distance;

    /// <summary>Whether a score counts as equally well aimed at as the best. Without a margin every score does.</summary>
    private bool IsLevel(double score) => !(score > _level);

    private int Rank(InteractionObservation a, InteractionObservation b)
    {
        double scoreA = Score(a), scoreB = Score(b);
        bool level = IsLevel(scoreA);
        if (level != IsLevel(scoreB)) return level ? -1 : 1;
        int priority = level ? b.Candidate.Priority.CompareTo(a.Candidate.Priority) : 0;
        if (priority != 0) return priority;
        int score = scoreA.CompareTo(scoreB);
        if (score != 0) return score;
        int id = a.Candidate.Target.Id.CompareTo(b.Candidate.Target.Id);
        return id != 0 ? id : a.Candidate.Target.Revision.CompareTo(b.Candidate.Target.Revision);
    }

    private static InteractionObservation EvaluateOne(InteractionCandidate candidate, InteractionQuery query)
    {
        Vector3 offset = candidate.Point - query.Origin;
        float distance = Vector3.Distance(candidate.Point, query.DistanceOrigin ?? query.Origin);
        float angle = offset.LengthSquared() == 0 ? 0 : MathF.Acos(Math.Clamp(Vector3.Dot(Vector3.Normalize(offset), Vector3.Normalize(query.Direction)), -1, 1));
        bool acquire = distance <= query.MaximumDistance && angle <= query.AcquireAngleRadians;
        bool release = distance <= query.ReleaseDistance && angle <= query.ReleaseAngleRadians;
        InteractionReason reason = candidate.Availability switch
        {
            InteractionAvailability.Invalid => InteractionReason.InvalidTarget,
            InteractionAvailability.Locked => InteractionReason.Locked,
            InteractionAvailability.Unavailable => InteractionReason.Unavailable,
            _ => candidate.Visibility switch
            {
                InteractionVisibility.Occluded => InteractionReason.Occluded,
                InteractionVisibility.Unknown => InteractionReason.VisibilityUnknown,
                _ => distance <= candidate.ReachDistance ? InteractionReason.Ready : InteractionReason.OutOfReach,
            },
        };
        if (!release) reason = InteractionReason.OutsideQuery;
        return new(candidate, distance, angle, acquire, release, reason, false);
    }
}
