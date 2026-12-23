namespace CsharpRockfall;

/// <summary>Milliseconds one kind of work took, each time it was done.</summary>
internal sealed class Measure(string name)
{
    private readonly List<double> samples = [];

    public void Add(double milliseconds) => samples.Add(milliseconds);

    public void Clear() => samples.Clear();

    public override string ToString()
    {
        if (samples.Count == 0) return $"{name}: none";
        double[] ordered = [.. samples.Order()];
        double At(double share) => ordered[(int)Math.Round((ordered.Length - 1) * share)];
        return FormattableString.Invariant($"{name}: median {At(0.5):F2}, p95 {At(0.95):F2}, worst {ordered[^1]:F2} ms over {ordered.Length}");
    }
}

/// <summary>What the rockfall costs the game's own thread.</summary>
internal sealed class Measures
{
    public Measure Blasts { get; } = new("blast, all of it");
    public Measure Detaches { get; } = new("detach, with the cliff's new surface");
    public Measure Binds { get; } = new("its shape in the world");
    public Measure Cracks { get; } = new("cut into pieces, with their shapes");
    public Measure Solver { get; } = new("solver step");
    public Measure Drawing { get; } = new("drawing work of an update");

    private Measure[] All => [Blasts, Detaches, Binds, Cracks, Solver, Drawing];

    public void Clear()
    {
        foreach (Measure measure in All) measure.Clear();
    }

    public override string ToString() => string.Join('\n', All.Select(measure => measure.ToString()));
}
