using System.Diagnostics;
using System.Runtime.CompilerServices;

namespace Rusty.Engine;

/// <summary>Told of every Engine service call a product makes, while it is <see cref="EngineCalls.Listener"/>.</summary>
public interface IEngineCallListener
{
    /// <summary>
    /// One call has come back from the Engine, accepted or refused, and its caller does not have the
    /// answer yet. Called on the caller's thread, so on several at once where several games run in one
    /// process, as in tests. An Engine service cannot be called from here: the answer still lies in the
    /// Engine's memory, which the next call would replace.
    /// </summary>
    /// <param name="service">The service, as <see cref="EngineCallException.Service"/> names it.</param>
    /// <param name="operation">The method. A handle's <c>Dispose</c> is the operation that gives it back.</param>
    /// <param name="began">The <see cref="Stopwatch"/> tick at which the Engine was entered.</param>
    /// <param name="ended">The tick at which it was left.</param>
    void Called(string service, string operation, long began, long ended);
}

/// <summary>
/// Which Engine calls a product makes and how long each takes, for its developer tools
/// (docs/runtime-profiling.md, "Each Engine call"). The time is the Engine's own: copying a request's
/// text and lists to it and its answer back is the caller's, and falls outside.
/// </summary>
public static class EngineCalls
{
    private const long NotTimed = 0;

    private static IEngineCallListener? s_listener;
    /// <summary>The listener as calls see it. It stays while it is being told, so that no call gets past <see cref="Start"/> then.</summary>
    private static IEngineCallListener? s_told;
    /// <summary>Whether this thread is telling the listener. Another thread's calls are another game's, and go on.</summary>
    [ThreadStatic]
    private static bool s_telling;

    /// <summary>
    /// Who is told of each call in this process; null, as at the start, for nobody. One that throws is reported to the
    /// error stream and told no more; the call it was told of goes on. Set from inside
    /// <see cref="IEngineCallListener.Called"/>, it counts from the next call on.
    /// </summary>
    public static IEngineCallListener? Listener
    {
        get => s_listener;
        set
        {
            lock (Changing.Lock)
            {
                s_listener = value;
                if (!s_telling) s_told = value;
            }
        }
    }

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    internal static long Begin() => s_told is null ? NotTimed : Start();

    [MethodImpl(MethodImplOptions.AggressiveInlining)]
    internal static void End(string service, string operation, long began)
    {
        if (began != NotTimed) Tell(service, operation, began, Stopwatch.GetTimestamp());
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static long Start()
    {
        if (s_telling) throw new InvalidOperationException("An Engine service was called from IEngineCallListener.Called, while the call it was told of still had its answer in the Engine's memory.");
        return Stopwatch.GetTimestamp();
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static void Tell(string service, string operation, long began, long ended)
    {
        IEngineCallListener? listener = s_listener;
        if (listener is null) return;
        s_telling = true;
        try
        {
            listener.Called(service, operation, began, ended);
        }
        catch (Exception error)
        {
            lock (Changing.Lock)
            {
                if (s_listener == listener) s_listener = null;
            }
            Console.Error.WriteLine($"The Engine call listener failed at {service}.{operation} and is told no more: {error}");
        }
        finally
        {
            s_telling = false;
            if (s_told != s_listener)
            {
                lock (Changing.Lock) s_told = s_listener;
            }
        }
    }

    /// <summary>
    /// Held to change who listens, never while the listener is told. In a class of its own, so that a
    /// call with nobody listening does not have to see whether it was made.
    /// </summary>
    private static class Changing
    {
        internal static readonly Lock Lock = new();
    }
}
