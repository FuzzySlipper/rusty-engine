using System.Runtime.CompilerServices;
using Rusty.Engine;
using Rusty.Engine.Options;
using Rusty.Engine.Testing;

string saves = Directory.CreateTempSubdirectory("rusty-options-").FullName;
try
{
    using (EngineTestHost host = EngineTestHost.Create(new EngineTestHostOptions { PersistenceRoot = saves }))
    {
        host.Call(Choosing.InOnePlace);
        host.Call(Choosing.ByName);
        host.Call(Choosing.AnotherGame);
    }
    using (EngineTestHost host = EngineTestHost.Create(new EngineTestHostOptions { PersistenceRoot = saves }))
    {
        host.Call(Choosing.AtTheNextStart);
    }
    using (EngineTestHost host = EngineTestHost.Create())
    {
        host.Call(Choosing.WhereNothingIsKept);
    }
}
finally
{
    Directory.Delete(saves, recursive: true);
}
Console.WriteLine("A game's options were declared, read, changed, typed, kept and put back.");

internal enum Difficulty { Easy, Normal, Hard }

internal static class My
{
    public static readonly RangeOption ViewDistance =
        new("viewDistance", "View distance", minimum: 768, maximum: 2048, step: 128, start: 1536) { Unit = "m", Tab = "video" };

    public static readonly ToggleOption Subtitles = new("subtitles", "Subtitles", start: true);

    public static readonly ChoiceOption<Difficulty> Difficulty = new(
        "difficulty", "Difficulty", start: global::Difficulty.Normal,
        (global::Difficulty.Easy, "Story"), (global::Difficulty.Normal, "Normal"), (global::Difficulty.Hard, "Deadly"));

    public static PlayerOptions Declare(IEngineContext engine) => new(engine, ViewDistance, Subtitles, Difficulty);
}

internal static class Choosing
{
    public static void InOnePlace(IEngineContext engine)
    {
        using PlayerOptions options = My.Declare(engine);
        Check.That(options.Get(My.ViewDistance) == 1536 && options.Get(My.Subtitles));
        Check.That(options.Get(My.Difficulty) == Difficulty.Normal && !options.IsChosen(My.Difficulty));

        ulong before = options.Revision;
        options.Set(My.ViewDistance, 1024);
        options.Set(My.Difficulty, Difficulty.Hard);
        Check.That(options.Revision > before);
        Check.That(options.Get(My.ViewDistance) == 1024 && options.Get(My.Difficulty) == Difficulty.Hard);
    }

    public static void ByName(IEngineContext engine)
    {
        using PlayerOptions options = My.Declare(engine);
        options.Use(PlayerOptionPart.Music);
        string[] names = [.. options.All.ToArray().Select(entry => entry.Name)];
        Check.That(names.SequenceEqual(["soundVolume", "musicVolume", "viewDistance", "subtitles", "difficulty"]));

        Check.That(options.TryChange("subtitles", "off", out _) && !options.Get(My.Subtitles));
        Check.That(options.TryChange("musicVolume", "40", out _));
        Check.That(!options.TryChange("difficulty", "Nightmare", out string refusal));
        Check.That(refusal == "difficulty takes one of Easy, Normal, Hard");
    }

    /// <summary>A game that turns into another has other options, and comes back to its own.</summary>
    public static void AnotherGame(IEngineContext engine)
    {
        ToggleOption headlights = new("headlights", "Headlights", start: false);
        using (PlayerOptions racing = new(engine, headlights))
        {
            Check.That(racing.All.Span[0].Name == "headlights");
        }
        using PlayerOptions options = My.Declare(engine);
        Check.That(options.Get(My.Difficulty) == Difficulty.Hard);
    }

    public static void AtTheNextStart(IEngineContext engine)
    {
        using PlayerOptions options = My.Declare(engine);
        Check.That(options.Get(My.ViewDistance) == 1024 && !options.Get(My.Subtitles));
        options.Reset(My.ViewDistance);
        Check.That(options.Get(My.ViewDistance) == 1536 && !options.Get(My.Subtitles));
        options.ResetAll();
        Check.That(options.Get(My.Subtitles) && options.Get(My.Difficulty) == Difficulty.Normal);
    }

    /// <summary>A test starts with the game's own, whatever somebody chose on this machine.</summary>
    public static void WhereNothingIsKept(IEngineContext engine)
    {
        using PlayerOptions options = My.Declare(engine);
        Check.That(options.Get(My.ViewDistance) == 1536);
        options.Set(My.ViewDistance, 2048);
        Check.That(options.Get(My.ViewDistance) == 2048);
    }
}

internal static class Check
{
    public static void That(bool held, [CallerArgumentExpression(nameof(held))] string what = "")
    {
        if (!held)
        {
            throw new InvalidOperationException($"This does not hold: {what}");
        }
    }
}
