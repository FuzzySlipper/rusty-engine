using Rusty.Engine;
using Rusty.Engine.FirstPerson;
using Rusty.Engine.Input;
using Rusty.Engine.Options;

namespace CsharpImpacts;

/// <summary>What the player does here beside walking and looking, and what they can change about the yard.</summary>
internal static class Player
{
    private const string Hands = "Hands", Yard = "The yard";

    public static readonly InputAction Throw = new("throw", "Throw", PointerButton.Primary, ControllerButton.Button7) { Group = Hands };
    public static readonly InputAction Push = new("push", "Push what is near", PointerButton.Secondary, ControllerButton.Button6) { Group = Hands };
    public static readonly InputAction Hammer = new("hammer", "Hammer", KeyboardControl.KeyF, ControllerButton.Button3) { Group = Hands };
    public static readonly InputAction Next = new("nextThing", "Next thing to throw", WheelDirection.Down, ControllerButton.Button5) { Group = Hands };
    public static readonly InputAction Previous = new("previousThing", "Thing before", WheelDirection.Up, ControllerButton.Button4) { Group = Hands };
    public static readonly InputAction IronBalls = new("ironBalls", "Iron balls at the wall", KeyboardControl.KeyB) { Group = Yard };
    public static readonly InputAction WallWhole = new("wallWhole", "The wall whole again", KeyboardControl.KeyR) { Group = Yard };

    public static InputAction[] Actions => [Throw, Push, Hammer, Next, Previous, IronBalls, WallWhole];

    public static readonly RangeOption ThrowSpeed = new("throwSpeed", "Strength of a throw", minimum: 4, maximum: 20, step: 1, start: 9)
    {
        Unit = "m/s",
        Description = "How fast a thing leaves the hand. What meets something fast enough breaks.",
    };
    public static readonly ToggleOption Breaks = new("breaks", "Things break", start: true);

    /// <summary>A calm gait: some two centimetres at a walk.</summary>
    public static readonly HeadBobTuning Bob = new(
        Walk: new BobGait(StepMetres: 0.75f, Rise: 0.022f, Sway: 0.012f, RollDegrees: 0.15f),
        Sprint: new BobGait(StepMetres: 1.15f, Rise: 0.04f, Sway: 0.022f, RollDegrees: 0.3f),
        BlendSeconds: 0.18f,
        Landing: new BobLanding(MetresPerSpeed: 0.02f, Softest: 3, Deepest: 0.12f, Seconds: 0.35f, Down: 0.3f));
}
