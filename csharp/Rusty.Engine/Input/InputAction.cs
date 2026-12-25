namespace Rusty.Engine
{
    /// <summary>A key, a mouse button, a notch of the wheel or a controller button, as an action has it.</summary>
    public readonly partial record struct ActionControl
    {
        public static implicit operator ActionControl(KeyboardControl key) => new() { Keyboard = key };
        public static implicit operator ActionControl(PointerButton button) => new() { PointerButton = button };
        public static implicit operator ActionControl(WheelDirection wheel) => new() { Wheel = wheel };
        public static implicit operator ActionControl(ControllerButton button) => new() { ControllerButton = button };
    }
}

namespace Rusty.Engine.Input
{
    /// <summary>
    /// Something the player does with a key: what the game starts it with, and what the options
    /// menu needs to let the player change it. Declare each once, as a <c>static readonly</c>
    /// field, and give them to <see cref="PlayerControls"/> or <see cref="FpsInput"/>.
    /// </summary>
    /// <param name="name">What the player's keys are kept under. Renaming it forgets them.</param>
    /// <param name="label">What the menu and a prompt call it.</param>
    /// <param name="key">The key, mouse button or wheel direction it starts with, if any.</param>
    /// <param name="button">The controller button it starts with, if any.</param>
    public sealed class InputAction(
        string name, string label, ActionControl key = default, ControllerButton button = ControllerButton.None)
    {
        public string Name { get; } = name;
        public string Label { get; } = label;
        public ActionControl Key { get; } = key;
        public ControllerButton Button { get; } = button;

        /// <summary>A second key, mouse button or wheel direction it starts with.</summary>
        public ActionControl SecondKey { get; init; }

        /// <summary>The heading it is under in the menu.</summary>
        public string Group { get; init; } = "";

        /// <summary>
        /// The sets it is live in, such as <c>foot</c> and <c>boat</c>; none for one that always
        /// is. Two actions can have one key only where no set has both.
        /// </summary>
        public IReadOnlyList<string> Sets { get; init; } = [];

        /// <summary>
        /// The action whose keys it has until the player gives it its own, such as crouching for
        /// diving.
        /// </summary>
        public InputAction? Follows { get; init; }

        /// <summary>Why the player cannot change its keys, in words for the menu.</summary>
        public string FixedBecause { get; init; } = "";

        /// <summary>
        /// Lets the player choose between holding it and pressing it once for on and once for
        /// off, and says which it starts as (<see cref="PlayerControls.IsSwitched"/>).
        /// </summary>
        public PlayerActionSwitching Switching { get; init; }

        internal PlayerActionRequest Declaration(PlayerOptionSet set) => new(
            set, Name, Label, Group, string.Join('\n', Sets), Follows?.Name ?? "", FixedBecause, Switching, Key, SecondKey, Button);
    }

    /// <summary>What became of an action.</summary>
    public enum ActionEdge
    {
        Pressed,
        /// <summary>The player let go.</summary>
        Released,
        /// <summary>
        /// It was taken from the player: a screen opened, the window lost the keyboard, its set
        /// ended or its key was changed. What letting go would do does not happen.
        /// </summary>
        Dropped,
    }

    public readonly record struct ActionEvent(InputAction Action, ActionEdge Edge);
}
