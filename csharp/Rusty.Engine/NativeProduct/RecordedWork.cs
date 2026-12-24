using System.Collections.Concurrent;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.ExceptionServices;

namespace Rusty.Engine.NativeProduct;

/// <summary>What <see cref="RecordedWork"/> asks about, as <c>take_in_work</c> numbers it.</summary>
internal enum WorkKind : uint
{
    Job = 1,
    HeightfieldTile = 2,
    VegetationTile = 3,
    /// <summary>How many tiles are sampled at once follows the machine's processors.</summary>
    Processors = 4,
}

/// <summary>
/// Which finished work the update takes in. It is whichever has finished, except in a replayed
/// session (<c>rusty dev --replay</c>), where it is what the recorded update took in.
/// </summary>
internal static unsafe class RecordedWork
{
    /// <summary>How long a replay waits for work the recorded update had.</summary>
    internal static readonly TimeSpan Patience = TimeSpan.FromSeconds(20);

    private static delegate* unmanaged[Cdecl]<uint, ulong, ulong> s_takeIn;

    /// <summary>Null when the session is neither recorded nor replayed.</summary>
    internal static void Begin(delegate* unmanaged[Cdecl]<uint, ulong, ulong> takeIn) => s_takeIn = takeIn;

    /// <summary>The work to take in, given the oldest finished; 0 is none.</summary>
    internal static ulong TakeIn(WorkKind kind, ulong finished) =>
        s_takeIn is null ? finished : s_takeIn((uint)kind, finished);

    internal static int ProcessorCount => (int)TakeIn(WorkKind.Processors, (ulong)Environment.ProcessorCount);
}

/// <summary>Results of work off the update, or what it threw, in the order they came.</summary>
internal sealed class FinishedWork<T>(WorkKind kind)
{
    private readonly ConcurrentQueue<(ulong Number, T Work, ExceptionDispatchInfo? Failure)> finished = new();
    // What a replayed session finished before the recorded one had.
    private readonly SortedDictionary<ulong, (T Work, ExceptionDispatchInfo? Failure)> early = [];
    private ulong asked;

    /// <summary>A number for work about to start.</summary>
    internal ulong Ask() => ++asked;

    /// <summary>From a worker: the work has finished, or thrown.</summary>
    internal void Finish(ulong number, T work, ExceptionDispatchInfo? failure = null) =>
        finished.Enqueue((number, work, failure));

    /// <summary>On the update: the next work to take in, if there is one.</summary>
    internal bool TryTake([MaybeNullWhen(false)] out T work, out ExceptionDispatchInfo? failure)
    {
        ulong oldest = early.Count != 0 ? early.Keys.First() : finished.TryPeek(out var next) ? next.Number : 0;
        ulong taken = RecordedWork.TakeIn(kind, oldest);
        long started = Environment.TickCount64;
        while (taken != 0)
        {
            if (early.Remove(taken, out var kept))
            {
                (work, failure) = kept;
                return true;
            }

            if (finished.TryDequeue(out var arrived))
            {
                if (arrived.Number == taken)
                {
                    (work, failure) = (arrived.Work, arrived.Failure);
                    return true;
                }

                early.Add(arrived.Number, (arrived.Work, arrived.Failure));
                continue;
            }

            if (Environment.TickCount64 - started > RecordedWork.Patience.TotalMilliseconds) break;
            Thread.Sleep(0);
        }

        (work, failure) = (default, null);
        return false;
    }

    internal void Clear()
    {
        finished.Clear();
        early.Clear();
    }
}
