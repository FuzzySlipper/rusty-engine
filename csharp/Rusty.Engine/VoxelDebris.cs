using System;
using System.Collections.Generic;
using System.Numerics;

namespace Rusty.Engine;

public readonly partial record struct VoxelDebris
{
    /// <summary>
    /// Has up to <paramref name="Most"/> of the voxels that go in one edit fly off as the cubes they were, and drop, roll and lie
    /// there for a few seconds. Change how with <c>with</c>: <c>with { Share = 0.5f }</c> has every other one fly, and
    /// <c>with { Share = 4 }</c> four half cubes for each.
    /// </summary>
    public VoxelDebris(uint Most) : this(Most, 1, 2.5f, 0.5f, default, new(0, -9.81f, 0), 4, 14) { }

    /// <summary>Nothing flies: what goes is gone.</summary>
    public static VoxelDebris None => default;
}

public readonly partial record struct VoxelDebrisMatter
{
    /// <summary>A material that flies as those without a row do. Change what is otherwise with <c>with</c>.</summary>
    public VoxelDebrisMatter(uint MaterialSlot) : this(MaterialSlot, 1, 1, 1, 0.25f, 0.6f, 0) { }
}

public readonly partial record struct VoxelDebrisHit
{
    /// <summary>What the hit took flies as the edit has it, and faster by <paramref name="Push"/>.</summary>
    public VoxelDebrisHit(Vector3 Push) : this(Push, 1, 1) { }

    /// <summary>What it took is gone, as what is taken away with care.</summary>
    public static VoxelDebrisHit None => default;

    /// <summary>It drops from where it was, as what crumbles.</summary>
    public static VoxelDebrisHit Drops { get; } = new(default, 1, 0.35f);

    /// <summary>What burnt away: some of what is left of it drops.</summary>
    public static VoxelDebrisHit Burnt { get; } = new(default, 0.2f, 0.2f);
}

public readonly partial record struct VoxelDebrisSettings
{
    /// <summary>What a game has that says nothing of it: all that its edits ask for, and 4,096 cubes at once.</summary>
    public static VoxelDebrisSettings Default { get; } = new(1, 4_096);
}

public readonly partial record struct VoxelEditTransaction
{
    /// <summary>
    /// Edits a session's voxels. With <c>with { Debris = new(200) }</c> those that it clears fly off as the cubes they were.
    /// </summary>
    public VoxelEditTransaction(SpatialSession Session, ReadOnlyMemory<VoxelEdit> Edits) : this(Session, Edits, default, default, default) { }
}

public static class VoxelDebrisConvenience
{
    /// <summary>
    /// How what a blast broke flies, for <see cref="VoxelEditTransaction.DebrisHits"/>: a hit for each of the edits that
    /// <see cref="BlastConvenience.AddEdits"/> gives, in their order.
    /// </summary>
    public static void AddDebris(this ReadOnlyMemory<BlastBreak> breaks, ICollection<VoxelDebrisHit> hits)
    {
        foreach (BlastBreak broken in breaks.Span)
            if (broken.Kind == BlastBreakKind.Voxel) hits.Add(new(broken.Velocity));
    }

    /// <summary>
    /// How what a fire took flies, for <see cref="VoxelEditTransaction.DebrisHits"/>: a hit for each of the edits that
    /// <see cref="FireConvenience.AddEdits"/> gives, in their order. What cracked in the heat drops, and of what burnt away
    /// little is left.
    /// </summary>
    public static void AddDebris(this ReadOnlyMemory<FireChange> changes, ICollection<VoxelDebrisHit> hits)
    {
        foreach (FireChange change in changes.Span)
            if (FireConvenience.IsOfSession(change)) hits.Add(FireConvenience.Debris(change.Event));
    }
}
