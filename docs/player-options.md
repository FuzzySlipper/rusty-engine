# Player options

A game's options menu is the Engine's: it holds the choices, keeps them for the
install, and shows its own options beside the game's. A game declares its
options and reads them.

## A game's own options

```csharp
using Rusty.Engine.Options;

static class My
{
    public static readonly RangeOption ViewDistance =
        new("viewDistance", "View distance", minimum: 768, maximum: 2048, step: 128, start: 1536)
        { Unit = "m", Tab = "video", Description = "How far the land is drawn." };

    public static readonly ToggleOption Subtitles = new("subtitles", "Subtitles", start: true);

    public static readonly ChoiceOption<Difficulty> Difficulty =
        new("difficulty", "Difficulty", start: Difficulty.Normal,
            (Difficulty.Easy, "Story"), (Difficulty.Normal, "Normal"), (Difficulty.Hard, "Deadly"));
}

options = new PlayerOptions(engine, My.ViewDistance, My.Subtitles, My.Difficulty);
float distance = options.Get(My.ViewDistance);
```

- `Get` reads the value as of the start of the call. `Revision` grows with
  every change, for a game that builds something from an option.
- `Tab` is `game` unless the option says otherwise; `Group` puts it under a
  heading.
- A name is what a choice is kept under: renaming it forgets the choice. A kept
  value that no longer fits is passed over with a warning
  (`ENGINE_PLAYER_OPTION_KEPT`), and the game's own holds. A number goes to the
  nearest step within the range.
- `Dispose` takes the options off the menu, for a game that turns into another.
  What the player chose stays kept.

## What the Engine adds

| Option | Name | There when |
| --- | --- | --- |
| Overall | `soundVolume` | the game plays any sound |
| Music, Effects, Ambience, Interface | `musicVolume`, `effectsVolume`, `ambienceVolume`, `interfaceVolume` | the game plays a sound on that bus |

The Engine notices what a game uses and remembers it, so these are on the title
screen from the second start. `options.Use(PlayerOptionPart.Music)` has them
there from the first.

The levels lie over the volumes the game sets ([buses](recorded-audio.md#buses)).

## By name

`options.All` lists every option with its range or choices and its value, the
Engine's too. `options.TryChange("musicVolume", "40", out string refusal)`
changes one as the menu does; the refusal says what it takes. That serves
commands, scripts and a game played by typing.

## Where choices are kept

`engine-player-options.json` under the persistence root holds only what the
player changed. Without a persistence root nothing is kept, so in a test
(`EngineTestHost`) every option is what the game starts with. A name nobody
declares now stays in the file.

The page reads and changes options at
`/__rusty/product/runtime/player-options` (`GET`, and `POST` of
`{"choose": {"id", "value"}}` or `{"forget": id}`, a list of ids, or null for
every option). The Engine answers without a product call, so the menu works
while the game is paused.
