namespace Rusty.Engine.Input;

/// <summary>
/// The player's keys for a game's actions, and what they do in an update. The Engine keeps the
/// keys the player chose, and the options menu changes them; the game asks for actions:
/// <code>
/// static readonly InputAction Kick = new("kick", "Kick", KeyboardControl.KeyG, ControllerButton.Button3);
/// controls = new PlayerControls(engine, Kick, Jump);
/// controls.Consume(input);
/// if (controls.Pressed(Kick)) ...
/// </code>
/// An action with two keys is held while either is. A game that turns into another disposes
/// its controls and makes others.
/// </summary>
public sealed class PlayerControls : IDisposable
{
    /// <summary>How far a wheel turns, in pixels, before a touchpad's small scrolls make a notch.</summary>
    private const float WheelNotch = 40;
    /// <summary>How far a stick moves before it says that the player has the controller in hand.</summary>
    private const float StickInUse = 0.3f;

    private readonly IPlayerOptionsService service;
    private readonly PlayerOptionSet set;
    private readonly InputAction[] actions;
    private readonly Dictionary<InputAction, int> places = [];
    private readonly ActionState[] states;
    private readonly List<ActionEvent> happened = [];
    /// <summary>What came between two updates: a set that ended, or an action the game did itself.</summary>
    private readonly List<ActionEvent> waiting = [];
    private readonly Dictionary<ControllerButton, float> buttonValues = [];
    private Binding[] bindings = [];
    private ulong revision;
    private string? live;
    private float wheel;

    public PlayerControls(IEngineContext engine, params ReadOnlySpan<InputAction> actions)
    {
        service = engine.PlayerOptions;
        set = service.CreateSet(default);
        this.actions = [.. actions];
        states = new ActionState[actions.Length];
        for (int place = 0; place < actions.Length; place++)
        {
            places.Add(actions[place], place);
            service.DeclareAction(actions[place].Declaration(set));
        }
        ReadBindings();
    }

    /// <summary>
    /// Every press and release of the update in the order in which they came, so that a tap
    /// between two updates loses nothing.
    /// </summary>
    public ReadOnlySpan<ActionEvent> Happened => System.Runtime.InteropServices.CollectionsMarshal.AsSpan(happened);

    /// <summary>Whether the player last used the controller, for a prompt to name its buttons.</summary>
    public bool OnController { get; private set; }

    /// <summary>The set whose actions hold now, beside those that are always live.</summary>
    public string? LiveSet => live;

    public bool Pressed(InputAction action) => states[PlaceOf(action)].Pressed;

    public bool Held(InputAction action) => states[PlaceOf(action)].Held;

    /// <summary>The player let go. An action that was taken from them is <see cref="Dropped"/> instead.</summary>
    public bool Released(InputAction action) => states[PlaceOf(action)].Released;

    /// <summary>It was taken from the player, who has not let go (<see cref="ActionEdge.Dropped"/>).</summary>
    public bool Dropped(InputAction action) => states[PlaceOf(action)].Dropped;

    /// <summary>How far it is pressed, from 0 to 1: a trigger as far as it is pulled, a key all the way.</summary>
    public float Amount(InputAction action)
    {
        int place = PlaceOf(action);
        float amount = states[place].ByGame ? 1 : 0;
        foreach (Binding binding in bindings)
        {
            if (binding.Action == place && binding.Engaged)
            {
                amount = MathF.Max(amount, buttonValues.GetValueOrDefault(binding.Control.ControllerButton, 1));
            }
        }
        return amount;
    }

    /// <summary>
    /// Whether the player would rather press it once for on and once for off. The game keeps
    /// whether it is on: a body that has no room to stand up stays down, whatever was pressed.
    /// </summary>
    public bool IsSwitched(InputAction action) => states[PlaceOf(action)].Switched;

    /// <summary>
    /// What a player calls the action's key on the device they have in hand, or on the other one
    /// where it has none there; empty where it has none.
    /// </summary>
    public string Label(InputAction action) => Label(action, OnController) is { Length: > 0 } label ? label : Label(action, !OnController);

    /// <summary>What a player calls the action's first key, or its controller button; empty where it has none.</summary>
    public string Label(InputAction action, bool onController)
    {
        int place = PlaceOf(action);
        foreach (Binding binding in bindings)
        {
            if (binding.Action == place && binding.OnController == onController)
            {
                return binding.Label;
            }
        }
        return "";
    }

    /// <summary>
    /// The actions of this set hold from now on, beside those that are always live. What is held
    /// in both sets stays held; what the new set lacks is dropped; what only it has waits for a
    /// new press.
    /// </summary>
    public void Live(string? set)
    {
        if (live == set)
        {
            return;
        }
        live = set;
        for (int place = 0; place < actions.Length; place++)
        {
            if (!IsLive(place))
            {
                Drop(place, waiting);
            }
        }
    }

    /// <summary>
    /// Presses an action as a key would, for a script, a test or a game played by typing. The
    /// next <see cref="Consume"/> has it, and it is held until <see cref="Release"/>.
    /// </summary>
    public void Press(InputAction action) => waiting.Add(new ActionEvent(action, ActionEdge.Pressed));

    public void Release(InputAction action) => waiting.Add(new ActionEvent(action, ActionEdge.Released));

    /// <summary>
    /// Called with each edge as it comes, before the rest of the update's input is taken in. A
    /// key that changes the set calls <see cref="Live"/> here, so that a second key in the same
    /// update is read by the new set. Every press is followed by its end, also one that
    /// <see cref="Happened"/> forgets because the game lost the keyboard in the same update.
    /// </summary>
    public Action<ActionEvent>? OnEdge { get; set; }

    /// <summary>Takes in an update's input, once in each update.</summary>
    public void Consume(ReadOnlySpan<ProductInputEvent> events)
    {
        happened.Clear();
        for (int place = 0; place < states.Length; place++)
        {
            states[place] = states[place] with { Pressed = false, Released = false, Dropped = false };
        }
        TakeWaiting();
        if (service.Read().Revision != revision)
        {
            int before = happened.Count;
            ReadBindings();
            Tell(before);
        }
        foreach (ProductInputEvent input in events)
        {
            if (input.Kind == InputEventKind.Clear)
            {
                Forget();
                continue;
            }
            int before = happened.Count;
            Take(input);
            Tell(before);
        }
    }

    private void Tell(int from)
    {
        // What a call adds is told as it is taken in.
        int end = happened.Count;
        for (int at = from; at < end; at++)
        {
            if (OnEdge is null)
            {
                return;
            }
            OnEdge(happened[at]);
            TakeWaiting();
        }
    }

    /// <summary>Lets go of everything, as when the game loses the keyboard.</summary>
    public void DropAll() => DropAll(waiting);

    /// <summary>
    /// Gives an action a key by their names (<c>key-g</c>, <c>mouse-back</c>, <c>wheel-up</c>,
    /// <c>button-3</c>), as the menu does. The refusal says who has it, or why not.
    /// </summary>
    public bool TryBind(string action, string control, PlayerBindingClash clash, out string refusal, uint slot = 0) =>
        Try(service => service.Bind(new PlayerBindRequest(action, control, slot, clash)), out refusal);

    /// <summary>Takes a key from an action.</summary>
    public bool TryUnbind(string action, string control, out string refusal) =>
        Try(service => service.Unbind(new PlayerUnbindRequest(action, control)), out refusal);

    /// <summary>Has an action held or switched, where the game leaves that to the player.</summary>
    public bool TrySwitch(string action, bool switched, out string refusal) =>
        Try(service => service.SwitchAction(new PlayerActionSwitchRequest(action, switched)), out refusal);

    /// <summary>Every action the menu has with its keys, for a list or a command.</summary>
    public ReadOnlyMemory<PlayerActionEntry> All => service.ReadActions();

    /// <summary>
    /// Puts an action's keys back to the game's own. Where the player has given one of them to
    /// another action, the refusal says to which; with <paramref name="others"/> that one goes back too.
    /// </summary>
    public bool TryResetKeys(string action, out string refusal, bool others = false) =>
        Try(service => service.ForgetAction(new PlayerActionForgetRequest(action, others)), out refusal);

    /// <summary>Puts every key back to the game's own, and leaves the options as they are.</summary>
    public void ResetAllKeys() => service.ForgetAction(new PlayerActionForgetRequest("", false));

    /// <summary>Takes the actions off the menu. The keys the player chose stay kept.</summary>
    public void Dispose() => set.Dispose();

    private bool Try(Action<IPlayerOptionsService> change, out string refusal)
    {
        try
        {
            change(service);
        }
        catch (EngineCallException refused) when (refused.Diagnostics.Length > 0)
        {
            refusal = refused.Diagnostics.Span[0].Message;
            return false;
        }
        refusal = "";
        return true;
    }

    private int PlaceOf(InputAction action) =>
        places.TryGetValue(action, out int place)
            ? place
            : throw new ArgumentException($"{action.Name} is not one of these controls' actions.", nameof(action));

    private bool IsLive(int place) =>
        actions[place].Sets is { Count: 0 } || (live is not null && actions[place].Sets.Contains(live));

    private void TakeWaiting()
    {
        // What is told of one may change the set for the next, or add to them.
        while (waiting.Count > 0)
        {
            ActionEvent change = waiting[0];
            waiting.RemoveAt(0);
            int before = happened.Count;
            int place = places[change.Action];
            switch (change.Edge)
            {
                case ActionEdge.Pressed when IsLive(place):
                    states[place] = states[place] with { ByGame = true };
                    Settle(place);
                    break;
                case ActionEdge.Released:
                    states[place] = states[place] with { ByGame = false };
                    Settle(place);
                    break;
                case ActionEdge.Dropped:
                    states[place] = states[place] with { Dropped = true };
                    happened.Add(change);
                    break;
            }
            Tell(before);
        }
    }

    /// <summary>The keys as the player has them now. A key that an action keeps stays held.</summary>
    private void ReadBindings()
    {
        revision = service.Read().Revision;
        Binding[] before = bindings;
        PlayerBinding[] read = service.ReadBindings(new PlayerActionsReadRequest(set)).ToArray();
        bindings = Array.ConvertAll(read, now => new Binding((int)now.Action, now.Control, now.Label)
        {
            Engaged = Array.Exists(before, was => was.Action == now.Action && was.Control == now.Control && was.Engaged),
        });
        foreach (PlayerActionEntry entry in service.ReadActions().Span)
        {
            int place = Array.FindIndex(actions, action => action.Name == entry.Name);
            if (place >= 0)
            {
                states[place] = states[place] with { Switched = entry.Switching == PlayerActionSwitching.Switch };
            }
        }
        for (int place = 0; place < states.Length; place++)
        {
            if (states[place].Held && !IsEngaged(place))
            {
                Drop(place, happened);
            }
        }
    }

    private void Take(ProductInputEvent input)
    {
        switch (input.Kind)
        {
            case InputEventKind.Key:
                OnController = false;
                Take(input.Keyboard, input.Edge);
                break;
            case InputEventKind.PointerButton:
                OnController = false;
                Take(input.PointerButton, input.Edge);
                break;
            case InputEventKind.PointerDelta:
                OnController = false;
                break;
            case InputEventKind.Wheel:
                OnController = false;
                Turn(input.Y);
                break;
            case InputEventKind.ControllerButton:
                OnController = true;
                Take(input.ControllerButton, input.Edge);
                break;
            case InputEventKind.ControllerButtonValue:
                buttonValues[input.ControllerButton] = input.X;
                break;
            case InputEventKind.ControllerAxis:
                OnController |= MathF.Abs(input.X) > StickInUse;
                break;
        }
    }

    /// <summary>
    /// What a wheel sends at once is one notch, and a touchpad's many small scrolls make one
    /// together. Up is negative, as a page scrolls.
    /// </summary>
    private void Turn(float by)
    {
        if (MathF.Sign(by) != MathF.Sign(wheel))
        {
            wheel = 0;
        }
        wheel += by;
        if (MathF.Abs(wheel) < WheelNotch)
        {
            return;
        }
        WheelDirection direction = wheel < 0 ? WheelDirection.Up : WheelDirection.Down;
        wheel = 0;
        Take(direction, InputEdge.Pressed);
        Take(direction, InputEdge.Released);
    }

    private void Take(ActionControl control, InputEdge edge)
    {
        for (int index = 0; index < bindings.Length; index++)
        {
            ref Binding binding = ref bindings[index];
            if (binding.Control != control)
            {
                continue;
            }
            // A key that was down before the game had the keyboard waits for a new press.
            if (edge == InputEdge.Pressed && IsLive(binding.Action))
            {
                binding.Engaged = true;
            }
            else if (edge == InputEdge.Released)
            {
                binding.Engaged = false;
            }
            Settle(binding.Action);
        }
    }

    /// <summary>An action is held from its first key to its last.</summary>
    private void Settle(int place)
    {
        ActionState state = states[place];
        bool held = IsEngaged(place);
        if (held == state.Held)
        {
            return;
        }
        states[place] = state with { Held = held, Pressed = state.Pressed || held, Released = state.Released || !held };
        happened.Add(new ActionEvent(actions[place], held ? ActionEdge.Pressed : ActionEdge.Released));
    }

    private bool IsEngaged(int place) =>
        states[place].ByGame || Array.Exists(bindings, binding => binding.Action == place && binding.Engaged);

    private void DropAll(List<ActionEvent> into)
    {
        for (int place = 0; place < states.Length; place++)
        {
            Drop(place, into);
        }
    }

    /// <summary>
    /// The game has lost the keyboard: what was held is dropped, and a press that came with it in
    /// one update is forgotten with what ended it. <see cref="OnEdge"/>, which has been told of
    /// that press, is told that it is dropped too.
    /// </summary>
    private void Forget()
    {
        InputAction[] held = Array.FindAll(actions, action => states[places[action]].Held);
        HashSet<InputAction> pressed = [];
        happened.RemoveAll(change =>
        {
            if (change.Edge == ActionEdge.Pressed)
            {
                pressed.Add(change.Action);
            }
            return pressed.Contains(change.Action);
        });
        for (int place = 0; place < states.Length; place++)
        {
            InputAction action = actions[place];
            states[place] = states[place] with
            {
                Pressed = false,
                Released = happened.Contains(new ActionEvent(action, ActionEdge.Released)),
                Dropped = happened.Contains(new ActionEvent(action, ActionEdge.Dropped)),
                Held = states[place].Held && !pressed.Contains(action),
            };
        }
        DropAll(happened);
        buttonValues.Clear();
        wheel = 0;
        foreach (InputAction action in held)
        {
            OnEdge?.Invoke(new ActionEvent(action, ActionEdge.Dropped));
            TakeWaiting();
        }
    }

    private void Drop(int place, List<ActionEvent> into)
    {
        for (int index = 0; index < bindings.Length; index++)
        {
            if (bindings[index].Action == place)
            {
                bindings[index].Engaged = false;
            }
        }
        ActionState state = states[place];
        states[place] = state with { Held = false, ByGame = false, Dropped = state.Dropped || (state.Held && into == happened) };
        if (state.Held)
        {
            into.Add(new ActionEvent(actions[place], ActionEdge.Dropped));
        }
    }

    private struct Binding(int action, ActionControl control, string label)
    {
        public readonly int Action = action;
        public readonly ActionControl Control = control;
        public readonly string Label = label;
        /// <summary>Pressed while its action was live, and not let go since.</summary>
        public bool Engaged;

        public readonly bool OnController => Control.ControllerButton != ControllerButton.None;
    }

    private readonly record struct ActionState
    {
        public bool Held { get; init; }
        public bool Pressed { get; init; }
        public bool Released { get; init; }
        public bool Dropped { get; init; }
        public bool ByGame { get; init; }
        public bool Switched { get; init; }
    }
}
