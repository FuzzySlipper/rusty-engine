# Player options

A game's options menu is the Engine's: it holds the choices, keeps them for the
install, and shows its own options beside the game's. A game declares its
options and its [keys](#keys-the-player-can-change), and reads them.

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
| Mouse speed, Invert mouse up and down | `mouseSpeed`, `mouseInverted` | the game looks through `FpsInput` |
| Stick speed, Invert stick up and down, Swap sticks, Dead zone | `stickSpeed`, `stickInverted`, `sticksSwapped`, `stickDeadZone` | the game looks through `FpsInput` |
| Field of view | `fieldOfView` | `FpsInputConfig.FieldOfViewDegrees` is set |
| Camera motion | `cameraMotion` | `FpsInputConfig.MovesCamera` is set |
| Interface size | `interfaceSize` | the game says so with `Use` |

The Engine notices which sounds a game uses and remembers it, so their levels
are on the title screen from the second start. `options.Use(PlayerOptionPart.Music)`
has one there from the first. A game with its own way of looking shows those
options with `options.Use(PlayerOptionPart.MouseLook)` and reads them from
`options.Look`.

The levels lie over the volumes the game sets ([buses](recorded-audio.md#buses)).

## Keys the player can change

An action is something the player does with a key. The game names it, gives it
the key it starts with, and asks for the action from then on:

```csharp
using Rusty.Engine.Input;

static class Do
{
    public static readonly InputAction Kick =
        new("kick", "Kick", KeyboardControl.KeyG, ControllerButton.Button3) { Group = "Fighting" };

    public static readonly InputAction NextTool = new("nextTool", "Next tool", WheelDirection.Down);
}

input = new FpsInput(engine, FpsInputConfig.Standard, Do.Kick, Do.NextTool);

FpsInputFrame frame = input.Consume(update.Input, (float)update.Facts.HostElapsedSeconds);
if (input.Controls.Pressed(Do.Kick)) Kick();
```

`FpsInput` declares walking, jumping, crouching, sprinting and using by itself;
a binding set to `None` leaves its row out. A game that does not walk in first
person makes `new PlayerControls(engine, ...)` and calls its `Consume` once in
each update.

- **Edges.** `Pressed`, `Held` and `Released` are for one update, and an action
  with two keys is held while either is. `Happened` lists every edge in order,
  so that a tap between two updates counts once. `Amount` is how far a trigger
  is pulled.
- **Dropped is not Released.** When a screen opens, the window loses the
  keyboard, the action's set ends or its key is changed, a held action is
  `Dropped`: a drawn bow is lowered, not shot. It is held again only after a
  new press.
- **Sets.** `Sets = ["foot"]` has an action live only while
  `Controls.Live("foot")` holds; one without sets is always live. Two actions
  can have one key only where no set has both. Walking's own sets are
  `FpsInputConfig.Sets`.
- **Following.** `Follows = Crouch` gives an action the keys of another until
  the player gives it its own.
- **Hold or switch.** `Switching = PlayerActionSwitching.Hold` lets the player
  choose between holding a key and pressing it for on and again for off;
  `FpsInputConfig.CrouchSwitching` and `SprintSwitching` do so for walking. The
  game asks `IsSwitched` and keeps whether it is on.
- **Fixed.** `FixedBecause = "..."` shows an action's key and why it cannot be
  changed. Escape and the controller's Menu button open and close the menu, so
  no action can be given them.
- **Prompts.** `Controls.Label(Do.Kick)` is the key's name on the device the
  player used last.
- **Typed play and tests.** `Controls.Press(Do.Kick)` and `Release` do what the
  key would. `TryBind("kick", "key-t", PlayerBindingClash.Refuse, out refusal)`
  changes a key by name, and the refusal says who has it.

A key in use is not taken silently: the menu names who has it and offers to
take it or to swap. An action new in the game takes no key the player has given
to another.

`Controls` reads physical input, so it needs no binding in the project file.

## Looking and the camera

`FpsInput.IntegrateLook` has the player's mouse and stick choices in it. For
the other two the game says what it has:

```csharp
input = new FpsInput(engine, FpsInputConfig.Standard with { FieldOfViewDegrees = 70, MovesCamera = true });

double fovY = input.FieldOfView(aiming ? 35 : 70); // the camera's FovYDegrees
bob.Amount = input.CameraMotion;
```

`FieldOfView` widens a zoomed view by as much as the normal one, so aiming
still brings things as much closer.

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
every option). For keys it takes `{"bind": {"action", "slot", "control",
"clash"}}`, `{"unbind": {"action", "control"}}`, `{"switch": {"action",
"switched"}}` and `{"forgetKeys": action}`, null for every action. A `bind`
without `"clash": "take"` or `"swap"` changes nothing where another action has
the control; `clash` in the answer then says who. The Engine answers without a product call, so the menu works
while the game is paused.
