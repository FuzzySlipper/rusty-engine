namespace CsharpVoxelBodies;

/// <summary>Milliseconds one kind of work took, each time it was done.</summary>
internal sealed class Measure(string name)
{
    private readonly List<double> samples = [];

    public double Last { get; private set; }

    public void Add(double milliseconds)
    {
        Last = milliseconds;
        samples.Add(milliseconds);
    }

    public void Clear()
    {
        samples.Clear();
        Last = 0;
    }

    public override string ToString()
    {
        if (samples.Count == 0) return $"{name}: none";
        double[] ordered = [.. samples.Order()];
        double At(double share) => ordered[(int)Math.Round((ordered.Length - 1) * share)];
        return $"{name}: median {At(0.5):F3}, p95 {At(0.95):F3}, worst {ordered[^1]:F3} ms over {ordered.Length}";
    }
}

/// <summary>What the bodies cost the game's own thread.</summary>
internal sealed class Measures
{
    /// <summary>Everything a step's hits took, calls and all.</summary>
    public Measure Hits { get; } = new("hits");
    /// <summary>The Engine's part of that: cells, pieces, then their shapes and masses.</summary>
    public Measure Edits { get; } = new("edits");
    public Measure Solver { get; } = new("solver step");
    /// <summary>Turning an update's edits and moves into drawing work.</summary>
    public Measure Projection { get; } = new("drawing work");

    private Measure[] All => [Hits, Edits, Solver, Projection];

    public void Clear()
    {
        foreach (Measure measure in All) measure.Clear();
    }

    public override string ToString() => string.Join('\n', All.Select(measure => measure.ToString()));
}
