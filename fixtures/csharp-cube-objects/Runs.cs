namespace CsharpCubeObjects;

/// <summary>Numbers as a save has them: how many follow each other, and what they are.</summary>
internal static class Runs
{
    public static uint[] Of(ReadOnlySpan<uint> values)
    {
        List<uint> runs = [];
        foreach (uint value in values)
            if (runs.Count > 0 && runs[^1] == value) runs[^2]++;
            else runs.AddRange([1, value]);
        return [.. runs];
    }

    public static void Fill(ReadOnlySpan<uint> runs, Span<uint> values)
    {
        for (int run = 0, at = 0; run < runs.Length; at += (int)runs[run], run += 2) values.Slice(at, (int)runs[run]).Fill(runs[run + 1]);
    }
}
