namespace Rusty.Engine.Allocation.Example;

/// <summary>Bytes one call allocates on this thread's managed heap, after the calls that warm it up.</summary>
internal static class Allocation
{
    private const int WarmUpCalls = 8;
    private const int MeasuredCalls = 200;

    internal static void Require(string name, Action call, long returned = 0)
    {
        long bytes = BytesPerCall(call);
        Console.WriteLine($"{name}: {bytes} bytes per call, {returned} of them returned");
        if (bytes != returned) throw new InvalidOperationException($"{name} allocated {bytes} bytes per call; what it returns takes {returned}.");
    }

    internal static long BytesPerCall(Action call)
    {
        for (int index = 0; index < WarmUpCalls; index++) call();
        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int index = 0; index < MeasuredCalls; index++) call();
        return (GC.GetAllocatedBytesForCurrentThread() - before) / MeasuredCalls;
    }
}
