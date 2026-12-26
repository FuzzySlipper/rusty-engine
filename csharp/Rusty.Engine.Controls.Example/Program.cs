using System.Numerics;
using System.Runtime.CompilerServices;
using Rusty.Engine;
using Rusty.Engine.Input;
using Rusty.Engine.Testing;

string saves = Directory.CreateTempSubdirectory("rusty-controls-").FullName;
try
{
    using (EngineTestHost host = EngineTestHost.Create())
    {
        host.Call(Playing.WithTwoKeys);
        host.Call(Playing.Quickly);
        host.Call(Playing.KeyByKey);
        host.Call(Playing.WhenAScreenOpens);
        host.Call(Playing.OnFootAndInABoat);
        host.Call(Playing.WithAKeyThatChangesTheSet);
        host.Call(Playing.Anyhow);
        host.Call(Playing.WithTheWheel);
        host.Call(Playing.WithATriggerInHand);
        host.Call(Playing.ByTheGameItself);
        host.Call(Changing.WhileTheKeyIsHeld);
        host.Call(Changing.ToAKeyInUse);
        host.Call(Walking.AsThePlayerChose);
        host.Call(Walking.WithTheSticksSwapped);
        host.Call(Walking.WithAWiderView);
    }
    using (EngineTestHost host = EngineTestHost.Create(new EngineTestHostOptions { PersistenceRoot = saves }))
    {
        host.Call(Changing.ForGood);
    }
    using (EngineTestHost host = EngineTestHost.Create(new EngineTestHostOptions { PersistenceRoot = saves }))
    {
        host.Call(Changing.AtTheNextStart);
    }
}
finally
{
    Directory.Delete(saves, recursive: true);
}
Console.WriteLine("Keys were pressed, lost, moved to other actions and kept.");

internal static class Do
{
    public static readonly InputAction Kick = new("kick", "Kick", KeyboardControl.KeyG, ControllerButton.Button3)
    {
        SecondKey = PointerButton.Back,
        Sets = ["foot"],
    };
    public static readonly InputAction Row = new("row", "Row", KeyboardControl.KeyG, ControllerButton.Button3) { Sets = ["boat"] };
    public static readonly InputAction Lamp = new("lamp", "Lamp", KeyboardControl.KeyL, ControllerButton.Button7);
    public static readonly InputAction Whistle = new("whistle", "Whistle", KeyboardControl.KeyH);
    public static readonly InputAction Next = new("next", "Next tool", WheelDirection.Down);
    public static readonly InputAction Crouch = new("crouch", "Crouch", KeyboardControl.KeyC)
    {
        Sets = ["foot"],
        Switching = PlayerActionSwitching.Hold,
    };

    public static PlayerControls Declare(IEngineContext engine)
    {
        var controls = new PlayerControls(engine, Kick, Row, Lamp, Next, Crouch);
        controls.Live("foot");
        return controls;
    }
}

internal static class Playing
{
    /// <summary>A game that must know what came first consumes one update's input in pieces.</summary>
    public static void KeyByKey(IEngineContext engine)
    {
        using var input = new FpsInput(engine, FpsInputConfig.Standard, Do.Lamp, Do.Whistle);
        input.Consume([Sent.Down(KeyboardControl.KeyL)], 0);
        Check.That(input.Controls.Pressed(Do.Lamp) && !input.Controls.Held(Do.Whistle));
        input.Consume([Sent.Down(KeyboardControl.KeyH)], 0);
        // Each piece tells its own presses, and what is held stays held.
        Check.That(!input.Controls.Pressed(Do.Lamp) && input.Controls.Held(Do.Lamp) && input.Controls.Pressed(Do.Whistle));
        input.Consume([Sent.Up(KeyboardControl.KeyL)], 0);
        Check.That(input.Controls.Released(Do.Lamp) && !input.Controls.Pressed(Do.Whistle) && input.Controls.Held(Do.Whistle));
    }

    public static void WithTwoKeys(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        controls.Consume([Sent.Down(KeyboardControl.KeyG)]);
        Check.That(controls.Pressed(Do.Kick) && controls.Held(Do.Kick) && !controls.Held(Do.Row));
        controls.Consume([Sent.Down(ControllerButton.Button3)]);
        Check.That(controls.Held(Do.Kick) && !controls.Pressed(Do.Kick));
        // Letting go of the key does not end what the controller holds.
        controls.Consume([Sent.Up(KeyboardControl.KeyG)]);
        Check.That(controls.Held(Do.Kick) && !controls.Released(Do.Kick));
        controls.Consume([Sent.Up(ControllerButton.Button3)]);
        Check.That(!controls.Held(Do.Kick) && controls.Released(Do.Kick));
    }

    public static void Quickly(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        controls.Consume([
            Sent.Down(KeyboardControl.KeyG), Sent.Down(KeyboardControl.KeyL), Sent.Up(KeyboardControl.KeyG),
            Sent.Down(KeyboardControl.KeyG), Sent.Up(KeyboardControl.KeyG),
        ]);
        Check.That(controls.Pressed(Do.Kick) && controls.Released(Do.Kick) && !controls.Held(Do.Kick));
        ActionEvent[] happened = controls.Happened.ToArray();
        Check.That(happened.SequenceEqual([
            new(Do.Kick, ActionEdge.Pressed), new(Do.Lamp, ActionEdge.Pressed), new(Do.Kick, ActionEdge.Released),
            new(Do.Kick, ActionEdge.Pressed), new(Do.Kick, ActionEdge.Released),
        ]));
        controls.Consume([]);
        Check.That(!controls.Pressed(Do.Kick) && controls.Held(Do.Lamp) && controls.Happened.IsEmpty);
    }

    public static void WhenAScreenOpens(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        controls.Consume([Sent.Down(KeyboardControl.KeyG)]);
        controls.Consume([Sent.Down(KeyboardControl.KeyL), Sent.Up(KeyboardControl.KeyL), Sent.Cleared]);
        Check.That(controls.Dropped(Do.Kick) && !controls.Released(Do.Kick) && !controls.Held(Do.Kick));
        Check.That(!controls.Pressed(Do.Lamp) && !controls.Released(Do.Lamp));
        Check.That(controls.Happened.ToArray().SequenceEqual([new ActionEvent(Do.Kick, ActionEdge.Dropped)]));
        // The key is still down as the screen closes, and waits for a new press.
        controls.Consume([Sent.Key(KeyboardControl.KeyG, InputEdge.Held)]);
        Check.That(!controls.Held(Do.Kick) && controls.Happened.IsEmpty);
        controls.Consume([Sent.Up(KeyboardControl.KeyG), Sent.Down(KeyboardControl.KeyG)]);
        Check.That(controls.Pressed(Do.Kick) && !controls.Released(Do.Kick));
        // What was let go before the screen opened was let go.
        controls.Consume([Sent.Up(KeyboardControl.KeyG), Sent.Cleared]);
        Check.That(controls.Released(Do.Kick) && !controls.Dropped(Do.Kick));
    }

    public static void OnFootAndInABoat(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        controls.Consume([Sent.Down(KeyboardControl.KeyG), Sent.Down(KeyboardControl.KeyL)]);
        controls.Live("boat");
        Check.That(!controls.Held(Do.Kick) && controls.Held(Do.Lamp));
        controls.Consume([]);
        Check.That(controls.Dropped(Do.Kick) && !controls.Held(Do.Row) && controls.Held(Do.Lamp));
        controls.Consume([Sent.Up(KeyboardControl.KeyG), Sent.Down(KeyboardControl.KeyG)]);
        Check.That(controls.Pressed(Do.Row) && !controls.Pressed(Do.Kick));
    }

    public static void WithAKeyThatChangesTheSet(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        var told = new List<ActionEvent>();
        controls.OnEdge = change =>
        {
            told.Add(change);
            if (change.Action == Do.Lamp)
            {
                controls.Live(change.Edge == ActionEdge.Pressed ? "boat" : "foot");
            }
        };
        // Crouched, the lamp puts the player into the boat, where G rows.
        controls.Consume([Sent.Down(KeyboardControl.KeyC), Sent.Down(KeyboardControl.KeyL), Sent.Down(KeyboardControl.KeyG)]);
        Check.That(controls.Pressed(Do.Row) && !controls.Pressed(Do.Kick) && controls.Dropped(Do.Crouch));
        Check.That(told.SequenceEqual([
            new(Do.Crouch, ActionEdge.Pressed), new(Do.Lamp, ActionEdge.Pressed), new(Do.Crouch, ActionEdge.Dropped), new(Do.Row, ActionEdge.Pressed),
        ]) && told.SequenceEqual(controls.Happened.ToArray()));
        // A screen that opens lets go of the lamp too.
        controls.Consume([Sent.Cleared]);
        Check.That(controls.LiveSet == "foot" && controls.Dropped(Do.Lamp) && controls.Dropped(Do.Row));
        // One that opens in the same update leaves nothing of it, and the player on foot.
        controls.Consume([]);
        told.Clear();
        controls.Consume([Sent.Down(KeyboardControl.KeyC), Sent.Down(KeyboardControl.KeyL), Sent.Cleared]);
        Check.That(controls.Happened.IsEmpty && !controls.Dropped(Do.Crouch) && !controls.Held(Do.Lamp));
        Check.That(told[^1] == new ActionEvent(Do.Lamp, ActionEdge.Dropped) && controls.LiveSet == "foot");
        controls.Consume([Sent.Down(KeyboardControl.KeyG)]);
        Check.That(controls.Pressed(Do.Kick) && !controls.Pressed(Do.Row));
    }

    /// <summary>Every press that is told ends once, and the set is the one of what is held.</summary>
    public static void Anyhow(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        InputAction[] all = [Do.Kick, Do.Row, Do.Lamp, Do.Crouch];
        KeyboardControl[] keys = [KeyboardControl.KeyG, KeyboardControl.KeyL, KeyboardControl.KeyC];
        HashSet<InputAction> down = [];
        controls.OnEdge = change =>
        {
            Check.That(change.Edge == ActionEdge.Pressed ? down.Add(change.Action) : down.Remove(change.Action));
            if (change.Action == Do.Lamp)
            {
                controls.Live(change.Edge == ActionEdge.Pressed ? "boat" : "foot");
            }
        };
        var random = new Random(1);
        for (int update = 0; update < 5000; update++)
        {
            var events = new ProductInputEvent[random.Next(6)];
            for (int at = 0; at < events.Length; at++)
            {
                KeyboardControl key = keys[random.Next(keys.Length)];
                events[at] = random.Next(8) == 0 ? Sent.Cleared : random.Next(2) == 0 ? Sent.Down(key) : Sent.Up(key);
            }
            if (random.Next(20) == 0)
            {
                controls.DropAll();
            }
            bool[] before = Array.ConvertAll(all, controls.Held);
            controls.Consume(events);
            for (int place = 0; place < all.Length; place++)
            {
                InputAction action = all[place];
                ActionEdge[] edges = [.. controls.Happened.ToArray().Where(change => change.Action == action).Select(change => change.Edge)];
                Check.That(controls.Held(action) == down.Contains(action));
                Check.That(controls.Held(action) == (edges.Length > 0 ? edges[^1] == ActionEdge.Pressed : before[place]));
                Check.That(controls.Pressed(action) == edges.Contains(ActionEdge.Pressed));
                Check.That(controls.Released(action) == edges.Contains(ActionEdge.Released));
                Check.That(controls.Dropped(action) == edges.Contains(ActionEdge.Dropped));
            }
            Check.That(controls.LiveSet == (controls.Held(Do.Lamp) ? "boat" : "foot"));
        }
    }

    public static void WithTheWheel(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        controls.Consume([Sent.Wheel(53)]);
        Check.That(controls.Pressed(Do.Next) && controls.Released(Do.Next) && !controls.Held(Do.Next));
        int notches = 0;
        for (int scroll = 0; scroll < 20; scroll++)
        {
            controls.Consume([Sent.Wheel(5)]);
            notches += controls.Pressed(Do.Next) ? 1 : 0;
        }
        Check.That(notches == 2);
        controls.Consume([Sent.Wheel(-53)]);
        Check.That(!controls.Pressed(Do.Next));
    }

    public static void WithATriggerInHand(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        Check.That(!controls.OnController && controls.Label(Do.Lamp) == "L");
        controls.Consume([Sent.Pulled(ControllerButton.Button7, .6f), Sent.Down(ControllerButton.Button7)]);
        Check.That(controls.Amount(Do.Lamp) == .6f && controls.Label(Do.Lamp) == "RT");
        // The wheel is on no controller button, so its own name does.
        Check.That(controls.Label(Do.Next) == "Wheel down");
        controls.Consume([Sent.Down(KeyboardControl.KeyL)]);
        Check.That(controls.Amount(Do.Lamp) == 1 && !controls.Pressed(Do.Lamp));
        controls.Consume([Sent.Stick(ControllerAxis.Axis0, .1f)]);
        Check.That(!controls.OnController);
        controls.Consume([Sent.Stick(ControllerAxis.Axis0, .8f)]);
        Check.That(controls.OnController);
        controls.Consume([Sent.Moved(3, 0)]);
        Check.That(!controls.OnController);
    }

    public static void ByTheGameItself(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        controls.Press(Do.Kick);
        controls.Press(Do.Lamp);
        controls.Release(Do.Lamp);
        controls.Press(Do.Row);
        controls.Consume([]);
        Check.That(controls.Pressed(Do.Kick) && controls.Held(Do.Kick) && !controls.Pressed(Do.Row));
        Check.That(controls.Pressed(Do.Lamp) && controls.Released(Do.Lamp) && !controls.Held(Do.Lamp));
        controls.Consume([]);
        Check.That(controls.Held(Do.Kick));
        controls.DropAll();
        controls.Consume([]);
        Check.That(controls.Dropped(Do.Kick) && !controls.Held(Do.Kick));
    }
}

internal static class Changing
{
    public static void WhileTheKeyIsHeld(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        controls.Consume([Sent.Down(KeyboardControl.KeyG), Sent.Down(KeyboardControl.KeyL)]);
        Check.That(controls.TryBind("kick", "key-t", PlayerBindingClash.Refuse, out _));
        controls.Consume([]);
        Check.That(controls.Dropped(Do.Kick) && !controls.Held(Do.Kick) && controls.Held(Do.Lamp));
        controls.Consume([Sent.Up(KeyboardControl.KeyG), Sent.Down(KeyboardControl.KeyT)]);
        Check.That(controls.Pressed(Do.Kick) && controls.Label(Do.Kick) == "T");
        controls.ResetAllKeys();
    }

    public static void ToAKeyInUse(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        Check.That(!controls.TryBind("kick", "key-l", PlayerBindingClash.Refuse, out string refusal) && refusal == "L is already used for Lamp");
        Check.That(!controls.TryBind("kick", "escape", PlayerBindingClash.Take, out _));
        Check.That(!controls.TryBind("kick", "hyper", PlayerBindingClash.Take, out refusal) && refusal == "there is no key or button hyper");
        Check.That(controls.TryBind("kick", "key-c", PlayerBindingClash.Swap, out _));
        controls.Consume([Sent.Down(KeyboardControl.KeyG)]);
        Check.That(controls.Pressed(Do.Crouch) && !controls.Pressed(Do.Kick) && controls.Label(Do.Kick) == "C");
        Check.That(controls.TryUnbind("crouch", "key-g", out _));
        controls.Consume([]);
        Check.That(controls.Dropped(Do.Crouch) && controls.Label(Do.Crouch) == "");
        controls.ResetAllKeys();
        Check.That(controls.TryBind("kick", "key-c", PlayerBindingClash.Swap, out _));
        Check.That(!controls.TryResetKeys("kick", out refusal) && refusal == "G is already used for Crouch");
        Check.That(controls.TryResetKeys("kick", out _, others: true));
        controls.Consume([]);
        Check.That(controls.Label(Do.Kick) == "G" && controls.Label(Do.Crouch) == "C");
        // The lamp is lit everywhere, and rowing has G too, so the lamp cannot have it in exchange.
        Check.That(!controls.TryBind("kick", "key-l", PlayerBindingClash.Swap, out refusal) && refusal == "Lamp cannot have G instead");
        Check.That(controls.TryBind("kick", "key-l", PlayerBindingClash.Take, out _));
        controls.Consume([]);
        Check.That(controls.Label(Do.Lamp, onController: false) == "" && controls.Label(Do.Kick) == "L");
        controls.ResetAllKeys();
        controls.Consume([]);
        Check.That(controls.Label(Do.Kick) == "G" && controls.Label(Do.Lamp) == "L");
    }

    public static void ForGood(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        Check.That(!controls.IsSwitched(Do.Crouch) && !controls.TrySwitch("kick", true, out _));
        Check.That(controls.TrySwitch("crouch", true, out _) && controls.TryBind("lamp", "button-0", PlayerBindingClash.Refuse, out _));
    }

    public static void AtTheNextStart(IEngineContext engine)
    {
        using PlayerControls controls = Do.Declare(engine);
        Check.That(controls.IsSwitched(Do.Crouch));
        PlayerActionEntry crouch = controls.All.ToArray().Single(entry => entry.Name == "crouch");
        Check.That((crouch.Sets, crouch.Controls, crouch.ControlLabels) == ("foot", "key-c", "C"));
        Check.That(controls.Label(Do.Lamp, onController: true) == "A" && controls.Label(Do.Lamp, onController: false) == "L");
    }
}

internal static class Walking
{
    private const float Step = 1 / 60f;

    public static void AsThePlayerChose(IEngineContext engine)
    {
        using var input = new FpsInput(engine, FpsInputConfig.Standard with { Sets = ["foot"] }, Do.Kick);
        input.Controls.Live("foot");
        FpsInputFrame frame = input.Consume([Sent.Down(KeyboardControl.KeyW), Sent.Moved(10, 10), Sent.Down(KeyboardControl.KeyG)], Step);
        Check.That(frame.Movement == Vector2.UnitY && input.Controls.Pressed(Do.Kick));
        LookState own = input.IntegrateLook(default, frame).After;

        using var options = new Rusty.Engine.Options.PlayerOptions(engine);
        Check.That(options.TryChange("mouseSpeed", "200", out _) && options.TryChange("mouseInverted", "on", out _));
        Check.That(input.Controls.TryBind("forward", "arrow-up", PlayerBindingClash.Refuse, out _));
        frame = input.Consume([Sent.Moved(10, 10), Sent.Down(KeyboardControl.ArrowUp)], Step);
        LookState chosen = input.IntegrateLook(default, frame).After;
        Check.That(frame.Movement == Vector2.UnitY);
        Check.That(Near(chosen.YawRadians, 2 * own.YawRadians) && Near(chosen.PitchRadians, -2 * own.PitchRadians));
        // In the boat nobody walks.
        input.Controls.Live("boat");
        Check.That(input.Consume([], Step).Movement == Vector2.Zero);
        options.ResetAll();
        input.Controls.ResetAllKeys();
    }

    public static void WithTheSticksSwapped(IEngineContext engine)
    {
        using var input = new FpsInput(engine);
        ProductInputEvent[] pushed = [Sent.Stick(ControllerAxis.Axis1, -1), Sent.Stick(ControllerAxis.Axis2, 1)];
        FpsInputFrame frame = input.Consume(pushed, Step);
        Check.That(frame.Movement == Vector2.UnitY && frame.ControllerLookRadians.X > 0);
        using var options = new Rusty.Engine.Options.PlayerOptions(engine);
        Check.That(options.TryChange("sticksSwapped", "on", out _));
        frame = input.Consume([], Step);
        Check.That(frame.Movement == Vector2.UnitX && frame.ControllerLookRadians.Y < 0);
        Check.That(options.TryChange("stickDeadZone", "50", out _));
        frame = input.Consume([Sent.Stick(ControllerAxis.Axis2, .45f)], Step);
        Check.That(frame.Movement == Vector2.Zero);
        options.ResetAll();
    }

    public static void WithAWiderView(IEngineContext engine)
    {
        using var input = new FpsInput(engine, FpsInputConfig.Standard with { FieldOfViewDegrees = 70, MovesCamera = true });
        using var options = new Rusty.Engine.Options.PlayerOptions(engine);
        input.Consume([], Step);
        Check.That(input.FieldOfView(70) == 70 && input.CameraMotion == 1);
        Check.That(options.TryChange("fieldOfView", "100", out _) && options.TryChange("cameraMotion", "0", out _));
        input.Consume([], Step);
        Check.That(MathF.Abs(input.FieldOfView(70) - 100) < .01f && input.CameraMotion == 0);
        Check.That(input.FieldOfView(35) is > 35 and < 60);
        options.ResetAll();
    }

    private static bool Near(float one, float other) => MathF.Abs(one - other) < 1e-4f;
}

internal static class Sent
{
    public static ProductInputEvent Cleared => new() { Kind = InputEventKind.Clear };

    public static ProductInputEvent Key(KeyboardControl key, InputEdge edge) => new() { Kind = InputEventKind.Key, Keyboard = key, Edge = edge };

    public static ProductInputEvent Down(KeyboardControl key) => Key(key, InputEdge.Pressed);

    public static ProductInputEvent Up(KeyboardControl key) => Key(key, InputEdge.Released);

    public static ProductInputEvent Down(ControllerButton button) =>
        new() { Kind = InputEventKind.ControllerButton, ControllerButton = button, Edge = InputEdge.Pressed };

    public static ProductInputEvent Up(ControllerButton button) =>
        new() { Kind = InputEventKind.ControllerButton, ControllerButton = button, Edge = InputEdge.Released };

    public static ProductInputEvent Pulled(ControllerButton button, float value) =>
        new() { Kind = InputEventKind.ControllerButtonValue, ControllerButton = button, X = value };

    public static ProductInputEvent Stick(ControllerAxis axis, float value) =>
        new() { Kind = InputEventKind.ControllerAxis, ControllerAxis = axis, X = value };

    public static ProductInputEvent Wheel(float down) => new() { Kind = InputEventKind.Wheel, Y = down };

    public static ProductInputEvent Moved(float x, float y) => new() { Kind = InputEventKind.PointerDelta, X = x, Y = y };
}

internal static class Check
{
    public static void That(bool held, [CallerArgumentExpression(nameof(held))] string what = "", [CallerLineNumber] int line = 0)
    {
        if (!held)
        {
            throw new InvalidOperationException($"line {line}: {what}");
        }
    }
}
