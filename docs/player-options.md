# Player options

A game's options menu is the Engine's: it holds the choices, keeps them for the
install, and shows its own options beside the game's. A game declares its
options and its [keys](#keys-the-player-can-change), reads them, and puts
[the menu](#the-menu) on its page with one call.

`rusty demo impacts` has every part of it, and `rusty demo board` a game's own
look without the parts that game does not have. **Esc** opens it in both.

## The menu

```js
import { addOptionsMenu } from '@rusty-engine/options-menu';

export function mountProductUi(root, context) {
  const menu = addOptionsMenu(root, { context });
  return { dispose: () => menu.dispose() };
}
```

The page's import map has the package; nothing is installed or copied. Escape
and a controller's Menu button open and close it. The game stands while it is
open (`pauses: false` leaves it running), and a page opened meanwhile, in
whichever tab or browser, has it open too. `menu.open('controls')` opens it at a tab, for a
title screen's button.

A tab, a heading and an option are there when the game has them: no Controls
tab without a key to change, no Controller column where no action starts with a
controller button, no Sound tab without a sound, no clouds under Video in a
game that never drew one. So a game leaves nothing out by hand
that it does not have.

What a game changes, each by the name of an option, an action, a heading or a
tab:

| Option of `addOptionsMenu` | Does |
| --- | --- |
| `hide: ['Shadows', 'interfaceVolume']` | leaves out options, keys and whole headings |
| `labels: { game: 'Play', soundVolume: 'Loudness' }` | other words |
| `place: { fieldOfView: 'game' }` | another tab, for an option or a heading |
| `order: ['Display', 'vsync']` | what comes first |
| `tabs: ['sound', 'video', own]` | which tabs, in which order |
| `title`, `buttons: [{ label, press }]` | the heading, and buttons at the foot, such as Save and Leave |
| `onOpen`, `onClose` | called as it opens and closes, for a game that holds its own world (`pauses: false`) |

A tab of the game's own is drawn by the game:

```js
const about = {
  id: 'about',
  label: 'How to play',
  when: () => playing, // left out while false, as the menu opens; always there without it
  mount(host) {
    host.append(drawHelp());
    return () => { /* the player left the tab */ };
  },
};
addOptionsMenu(root, { context, tabs: ['game', 'video', 'sound', 'controls', about] });
```

**Look.** CSS properties on the page's root colour and shape it:
`--rusty-options-background`, `-raised` (rows and buttons), `-lit` (the one the
player is at), `-text`, `-muted`, `-accent`, `-on-accent`, `-border`,
`-warning`, `-radius`, `-font`, `-heading-font`, `-backdrop` and `-layer`.
Classes under `rusty-options` take what is left.

**In a menu of the game's own.** `mountOptionsMenu(host, { context, onClose })`
draws the same tabs into an element, for a game with its own pause screen.

**Without a mouse.** Arrows, Tab, a stick or the pad go from row to row; `[`
and `]` or the shoulder buttons change the tab. The line at the foot names the
keys of the device the player used last. A game's own screens get the same from
[`@rusty-engine/screen-navigation`](#moving-round-a-games-own-screens).

**Prompts.** `readPlayerOptions(context)` has the page follow the options:
`label('kick')` is the name of the key a prompt shows, and `subscribe` tells
of changes. Pass it to `addOptionsMenu` as `options` to share it.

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
| Sound in the background | `backgroundSound` | the game has a window and plays any sound |
| Frame rate in the background | `backgroundFrameRate`: `30`, `60` (the start) or `full` | the game has a window |
| Mouse speed, Invert mouse up and down | `mouseSpeed`, `mouseInverted` | the game looks through `FpsInput` |
| Stick speed, Invert stick up and down, Swap sticks, Dead zone | `stickSpeed`, `stickInverted`, `sticksSwapped`, `stickDeadZone` | the game looks through `FpsInput` |
| Field of view | `fieldOfView` | `FpsInputConfig.FieldOfViewDegrees` is set |
| Camera motion | `cameraMotion` | `FpsInputConfig.MovesCamera` is set |
| Interface size, Text size, Stronger contrast | `interfaceSize`, `textSize`, `strongerContrast` | the game says so with `Use`, for [each its screens follow](#easier-to-read) |
| The renderer's settings and presets, under Video | [by their own names](renderer-settings.md#video-options) | always; one about fog, clouds, voxel volumes, garments, scenes of cubes, height fields, a backdrop or splat characters once the game has drawn it |

The Engine notices which sounds a game uses and what it draws, and remembers it,
so their options are on the title screen from the second start. `options.Use(PlayerOptionPart.Music)`
has one there from the first. A game with its own way of looking shows those
options with `options.Use(PlayerOptionPart.MouseLook)` and reads them from
`options.Look`.

The levels lie over the volumes the game sets ([buses](recorded-audio.md#buses)).

### Easier to read

Three choices reach every screen of the page, the menu's and the game's, and are
there once the game says that its own screens follow them:

```csharp
options.Use(PlayerOptionPart.InterfaceSize);
options.Use(PlayerOptionPart.TextSize);
options.Use(PlayerOptionPart.StrongerContrast);
```

```css
.bag { width: 30rem; padding: 1rem; font-size: calc(1rem * var(--rusty-text-scale, 1)); }
.bag h2 { font-size: 1.4em; }
html[data-rusty-contrast="stronger"] .bag { color: #fff; background: #000; border-color: #b8b8b8; }
```

- **Interface size** scales the `rem`: sizes in `rem` follow, those in `px` do not.
- **Text size** is `--rusty-text-scale` on the root, 1 to 2, over the interface
  size. Set it once on a screen, have the text inside in `em`, and let a box that
  holds text grow or wrap. Both sizes stop where the window has no more room for
  a screen of 40 by 24 rem, the interface before its text; what the player chose
  is kept, and is back with the room.
- **Stronger contrast** is `data-rusty-contrast="stronger"` on the root, and not
  there without it. The menu then has colours of its own in place of the game's.

A page has them from `readPlayerOptions(context)` or the menu, whichever is first.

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
each update. Either may have an update's input in pieces instead, in their
order: `Pressed` and `Released` then tell of the last piece.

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
  `FpsInputConfig.Sets`. A key that itself changes the set, such as one that is
  held for a row of others, calls `Live` from `Controls.OnEdge`: a second key
  in the same update is then read by the new set.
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
  player used last. `Controls.All` lists every action with all its keys by name
  (`Controls`) and as a player calls them (`ControlLabels`), and its sets.
- **Sticks.** A stick's direction is no key of an action. A list the player goes
  through takes the left stick beside its keys, as the menu does.
- **Typed play and tests.** `Controls.Press(Do.Kick)` and `Release` do what the
  key would. `TryBind("kick", "key-t", PlayerBindingClash.Refuse, out refusal)`
  changes a key by name, and the refusal says who has it. `TryResetKeys("kick",
  out refusal)` puts an action back, `ResetAllKeys` every one.

A key in use is not taken silently: the menu names who has it and offers to
take it, or to swap where the other can have the key given up for it. An action
put back whose key another has by now asks to put that one back too; until then
nothing changes. An action new in the game takes no key the player has given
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

`engine.options` and `engine.options.change CHANGE` do so in
[live debug](playtest-inspection.md), with the menu's own changes
([below](#where-choices-are-kept)).

## Moving round a game's own screens

```js
import { mountScreenNavigation } from '@rusty-engine/screen-navigation';

const navigation = mountScreenNavigation(context, { switchesMode: true });
navigation.register({ name: 'bag', root: bag, isOpen: () => !bag.hidden, back: closeBag });
addOptionsMenu(root, { context, navigation });
```

The topmost open screen has every key. A direction goes to the nearest button,
link, field or `tabindex` that way; Enter or the controller's A presses it;
Escape or B calls `back`. `tab` and `page` take the shoulder buttons and
triggers, `button` any other, and `hints` is where the line that names the keys
is drawn. Call `refresh` when a screen has opened or closed. `switchesMode`
gives the page the keys while a screen is open, for a game that does not
[switch the mode](csharp-product-style.md#game-ui-and-diagnostic-ui) itself.

A slider or a map that uses a direction itself cancels the `rusty-direction`
event it gets first, and one that has something to leave before its screen
closes cancels `rusty-back`. `html[data-rusty-input]` is `pointer`, `keys` or
`controller`, for a style that shows where the player is.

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
"switched"}}` and `{"forgetKeys": action}`, a list, or null for every action. A `bind`
without `"clash": "take"` or `"swap"` changes nothing where another action has
the control; `clash` in the answer then says who, and in `swap` what they would
get, null where one of them cannot have it. `forgetKeys` answers so too, with
all that would have to go back together in `reset`. `{"preset": id}` lays one of
the picture's presets over the choices. The Engine answers without a product
call, so the menu works while the game is paused.
