using System.Globalization;

namespace Rusty.Engine.Options;

/// <summary>
/// The options a game gives its player. The menu shows them beside the Engine's own, the
/// Engine keeps what the player chose for the install, and the game reads the values here.
/// <code>
/// static readonly RangeOption ViewDistance = new("viewDistance", "View distance", 768, 2048, 128, start: 1536) { Unit = "m" };
/// options = new PlayerOptions(engine, ViewDistance, Subtitles);
/// float distance = options.Get(ViewDistance);
/// </code>
/// A game that turns into another disposes its options and makes others: what the player
/// chose stays kept.
/// </summary>
public sealed class PlayerOptions : IDisposable
{
    private readonly IPlayerOptionsService service;
    private readonly PlayerOptionSet set;
    private readonly Dictionary<PlayerOption, uint> places = [];

    public PlayerOptions(IEngineContext engine, params ReadOnlySpan<PlayerOption> options)
    {
        service = engine.PlayerOptions;
        set = service.CreateSet(default);
        foreach (PlayerOption option in options)
        {
            service.Declare(option.Declaration(set));
            foreach ((string name, string label) in option.Choices)
            {
                service.DeclareChoice(new PlayerOptionChoiceRequest(set, name, label));
            }
            places.Add(option, (uint)places.Count);
        }
    }

    /// <summary>
    /// Grows with every change of any option, the Engine's too, so that a game which builds
    /// something from an option knows when to look again.
    /// </summary>
    public ulong Revision => service.Read().Revision;

    /// <summary>Every option the menu has, the Engine's too, with its value.</summary>
    public ReadOnlyMemory<PlayerOptionEntry> All => service.ReadEntries();

    /// <summary>
    /// Shows the Engine's options for a part of it that the game uses.
    /// <paramref name="start"/> is the game's own value where the part has one, such as its
    /// field of view. Sounds show themselves once the game has played one, and at every later
    /// start; <see cref="Input.FpsInput"/> shows its own.
    /// </summary>
    public void Use(PlayerOptionPart part, double start = 0) => service.UsePart(new PlayerOptionPartRequest(set, part, start));

    /// <summary>
    /// What the player chose about looking, for a game that does not look through
    /// <see cref="Input.FpsInput"/>.
    /// </summary>
    public PlayerLookReadout Look => service.ReadLook();

    public float Get(RangeOption option) => (float)Read(option).Value;

    public bool Get(ToggleOption option) => Read(option).Value != 0;

    public T Get<T>(ChoiceOption<T> option) where T : notnull => option.Values[(int)Read(option).Value].Value;

    /// <summary>Whether the player chose it; false while it is what the game starts with.</summary>
    public bool IsChosen(PlayerOption option) => Read(option).Chosen;

    /// <summary>Chooses for the player, as the menu does.</summary>
    public void Set(RangeOption option, float value) => Change(option, value.ToString(CultureInfo.InvariantCulture));

    public void Set(ToggleOption option, bool value) => Change(option, value ? "on" : "off");

    public void Set<T>(ChoiceOption<T> option, T value) where T : notnull => Change(option, ChoiceOption<T>.NameOf(value));

    /// <summary>
    /// Changes any option by its name, the Engine's too, from what somebody typed: a number,
    /// <c>on</c> or <c>off</c>, or a choice's name. The refusal says what it takes.
    /// </summary>
    public bool TryChange(string name, string value, out string refusal)
    {
        try
        {
            service.Change(new PlayerOptionChangeRequest(name, value));
        }
        catch (EngineCallException refused) when (refused.Diagnostics.Length > 0)
        {
            refusal = refused.Diagnostics.Span[0].Message;
            return false;
        }
        refusal = "";
        return true;
    }

    /// <summary>Puts one option back to what the game starts with.</summary>
    public void Reset(PlayerOption option) => service.Forget(new PlayerOptionForgetRequest(option.Name));

    /// <summary>Puts every option back, the Engine's too. The player's keys stay.</summary>
    public void ResetAll() => service.Forget(new PlayerOptionForgetRequest(""));

    /// <summary>Takes these options off the menu. What the player chose stays kept.</summary>
    public void Dispose() => set.Dispose();

    private void Change(PlayerOption option, string value) =>
        service.Change(new PlayerOptionChangeRequest(option.Name, value));

    private PlayerOptionReadout Read(PlayerOption option) =>
        places.TryGetValue(option, out uint place)
            ? service.ReadOption(new PlayerOptionReadRequest(set, place))
            : throw new ArgumentException($"{option.Name} was not declared with these options.", nameof(option));
}
