namespace Rusty.Engine.Options;

/// <summary>
/// One option of the game's own, which the options menu shows and the Engine keeps for the
/// install. Declare each once, as a <c>static readonly</c> field, and give them to
/// <see cref="PlayerOptions"/>.
/// </summary>
/// <param name="name">What the player's choice is kept under. Renaming it forgets the choice.</param>
/// <param name="label">What the menu calls it.</param>
public abstract class PlayerOption(string name, string label)
{
    /// <summary>The tab the game's own options are on when they name none.</summary>
    public const string GameTab = "game";

    public string Name { get; } = name;
    public string Label { get; } = label;

    /// <summary>What the menu says about it while it is selected.</summary>
    public string Description { get; init; } = "";

    /// <summary>
    /// The tab it is on: <c>game</c>, <c>video</c>, <c>sound</c>, <c>controls</c>, or one the
    /// game's page adds.
    /// </summary>
    public string Tab { get; init; } = GameTab;

    /// <summary>The heading it is under, if any.</summary>
    public string Group { get; init; } = "";

    /// <summary>What it is before the player chooses, as the Engine holds it.</summary>
    internal abstract double StartValue { get; }

    internal abstract PlayerOptionRequest Declaration(PlayerOptionSet set);

    internal virtual IEnumerable<(string Name, string Label)> Choices => [];

    internal PlayerOptionRequest Declaration(
        PlayerOptionSet set, PlayerOptionKind kind, string unit = "", double minimum = 0, double maximum = 0, double step = 0) =>
        new(set, kind, Name, Label, Description, Tab, Group, unit, minimum, maximum, step, StartValue);
}

/// <summary>A number the player moves between two others in steps, or types.</summary>
public sealed class RangeOption(string name, string label, float minimum, float maximum, float step, float start)
    : PlayerOption(name, label)
{
    public float Minimum { get; } = minimum;
    public float Maximum { get; } = maximum;
    public float Step { get; } = step;
    public float Start { get; } = start;

    /// <summary>What it counts in, such as <c>m</c> or <c>%</c>.</summary>
    public string Unit { get; init; } = "";

    internal override double StartValue => Start;

    internal override PlayerOptionRequest Declaration(PlayerOptionSet set) =>
        Declaration(set, PlayerOptionKind.Range, Unit, Minimum, Maximum, Step);
}

/// <summary>On or off.</summary>
public sealed class ToggleOption(string name, string label, bool start) : PlayerOption(name, label)
{
    public bool Start { get; } = start;

    internal override double StartValue => Start ? 1 : 0;

    internal override PlayerOptionRequest Declaration(PlayerOptionSet set) => Declaration(set, PlayerOptionKind.Toggle);
}

/// <summary>
/// One of a few values, each with its words. A choice is kept by its value's name
/// (<c>ToString</c>), so the list may grow and change its order; renaming a value forgets it.
/// </summary>
public sealed class ChoiceOption<T>(string name, string label, T start, params (T Value, string Label)[] values)
    : PlayerOption(name, label)
    where T : notnull
{
    public T Start { get; } = start;
    public IReadOnlyList<(T Value, string Label)> Values { get; } = values;

    internal override double StartValue => PlaceOf(Start);

    internal int PlaceOf(T value)
    {
        int place = Array.FindIndex(values, choice => EqualityComparer<T>.Default.Equals(choice.Value, value));
        return place >= 0 ? place : throw new ArgumentException($"{value} is not one of the choices of {Name}.");
    }

    internal override IEnumerable<(string Name, string Label)> Choices =>
        values.Select(choice => (NameOf(choice.Value), choice.Label));

    internal static string NameOf(T value) => value.ToString() ?? "";

    internal override PlayerOptionRequest Declaration(PlayerOptionSet set) => Declaration(set, PlayerOptionKind.Choice);
}
