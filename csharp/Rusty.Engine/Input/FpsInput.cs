using System.Numerics;

namespace Rusty.Engine.Input;

/// <summary>Physical controls selected by an FPS product. These are product policy, not runtime input mappings.</summary>
public readonly record struct FpsInputBindings(
    KeyboardControl ForwardKey,
    KeyboardControl BackwardKey,
    KeyboardControl RightKey,
    KeyboardControl LeftKey,
    KeyboardControl JumpKey,
    KeyboardControl CrouchKey,
    KeyboardControl SprintKey,
    KeyboardControl UseKey,
    ControllerButton JumpButton,
    ControllerButton CrouchButton,
    ControllerButton SprintButton,
    ControllerButton UseButton,
    ControllerAxis MoveHorizontalAxis,
    ControllerAxis MoveVerticalAxis,
    ControllerAxis LookHorizontalAxis,
    ControllerAxis LookVerticalAxis,
    bool InvertMoveVerticalAxis)
{
    /// <summary>WASD and common standard-gamepad layout (left stick move, right stick look).</summary>
    public static FpsInputBindings Standard => new(
        KeyboardControl.KeyW, KeyboardControl.KeyS, KeyboardControl.KeyD, KeyboardControl.KeyA,
        KeyboardControl.Space, KeyboardControl.ControlLeft, KeyboardControl.ShiftLeft, KeyboardControl.KeyE,
        ControllerButton.Button0, ControllerButton.Button1, ControllerButton.Button10, ControllerButton.Button2,
        ControllerAxis.Axis0, ControllerAxis.Axis1, ControllerAxis.Axis2, ControllerAxis.Axis3,
        InvertMoveVerticalAxis: true);
}

/// <summary>FPS input tuning. Pointer sensitivity is radians per pointer unit; controller sensitivity is radians per second at full stick deflection.</summary>
public sealed record FpsInputConfig(
    FpsInputBindings Bindings,
    RadialDeadzone MoveDeadzone,
    RadialDeadzone LookDeadzone,
    LookConfig PointerLookConfig,
    float ControllerHorizontalRadiansPerSecond,
    float ControllerVerticalRadiansPerSecond,
    bool InvertControllerHorizontal,
    bool InvertControllerVertical)
{
    /// <summary>
    /// The sets of <see cref="FpsInput.Controls"/> in which the player walks; none where they always do.
    /// </summary>
    public IReadOnlyList<string> Sets { get; init; } = [];

    /// <summary>
    /// How wide the game's view is, as the camera's <c>FovYDegrees</c>. The player can then widen it
    /// (<see cref="FpsInput.FieldOfView"/>); 0 leaves that out of the options menu.
    /// </summary>
    public float FieldOfViewDegrees { get; init; }

    /// <summary>
    /// The view moves of itself, in a head bob, a shake or a sway. The player can then turn that
    /// down (<see cref="FpsInput.CameraMotion"/>).
    /// </summary>
    public bool MovesCamera { get; init; }

    /// <summary>Lets the player choose between holding crouch and switching it, if the game does both.</summary>
    public PlayerActionSwitching CrouchSwitching { get; init; }

    /// <summary>Lets the player choose between holding sprint and switching it, if the game does both.</summary>
    public PlayerActionSwitching SprintSwitching { get; init; }

    /// <summary>Conservative defaults with radians explicitly named; products should retain an explicit selected configuration.</summary>
    public static FpsInputConfig Standard { get; } = new(
        FpsInputBindings.Standard,
        RadialDeadzone.Standard,
        RadialDeadzone.Standard,
        new LookConfig(0.002f, 0.002f, -MathF.PI / 2f + 0.0001f, MathF.PI / 2f - 0.0001f, MathF.PI, false, true, true),
        ControllerHorizontalRadiansPerSecond: MathF.PI * 0.6f,
        ControllerVerticalRadiansPerSecond: MathF.PI * 0.6f,
        InvertControllerHorizontal: false,
        InvertControllerVertical: true);
}

/// <summary>One FPS product input readout. PointerDelta remains in pointer units; ControllerLookRadians is already time-integrated radians.</summary>
public readonly record struct FpsInputFrame(
    Vector2 Movement,
    bool JumpHeld,
    bool JumpPressed,
    bool CrouchHeld,
    bool SprintHeld,
    bool UseHeld,
    bool UsePressed,
    Vector2 PointerDelta,
    Vector2 ControllerLookRadians);

/// <summary>
/// Walking and looking from keyboard, mouse and controller. Made with the engine, its keys, its look speeds and the
/// game's own <see cref="Controls"/> are the player's to change in the options menu; made without, it has the
/// configuration's and nothing is offered.
/// </summary>
public sealed class FpsInput : IDisposable
{
    private const string MovementGroup = "Movement";
    /// <summary>What a stick keeps to move in, however far the player sets its dead zone.</summary>
    private const float SmallestReach = 0.05f;

    private readonly IPlayerOptionsService? service;
    private readonly PlayerOptionSet? parts;
    private readonly PlayerControls? controls;
    private PlayerLookReadout look = new() { MouseSpeed = 1, StickSpeed = 1, StickDeadZone = -1, CameraMotion = 1 };

    /// <summary>
    /// Takes the player's keys and look choices. <paramref name="actions"/> are the game's own, which the menu shows
    /// after walking; ask <see cref="Controls"/> for them.
    /// </summary>
    public FpsInput(IEngineContext engine, FpsInputConfig? config = null, params ReadOnlySpan<InputAction> actions)
        : this(config)
    {
        FpsInputBindings bindings = Config.Bindings;
        Forward = Walking("forward", "Forward", bindings.ForwardKey);
        Back = Walking("back", "Back", bindings.BackwardKey);
        Left = Walking("left", "Left", bindings.LeftKey);
        Right = Walking("right", "Right", bindings.RightKey);
        Jump = Walking("jump", "Jump", bindings.JumpKey, bindings.JumpButton);
        Crouch = Walking("crouch", "Crouch", bindings.CrouchKey, bindings.CrouchButton, Config.CrouchSwitching);
        Sprint = Walking("sprint", "Sprint", bindings.SprintKey, bindings.SprintButton, Config.SprintSwitching);
        Use = Walking("use", "Use", bindings.UseKey, bindings.UseButton);
        InputAction?[] walking = [Forward, Back, Left, Right, Jump, Crouch, Sprint, Use];
        controls = new PlayerControls(engine, [.. walking.OfType<InputAction>(), .. actions]);

        service = engine.PlayerOptions;
        parts = service.CreateSet(default);
        Offer(PlayerOptionPart.MouseLook);
        Offer(PlayerOptionPart.StickLook);
        Offer(PlayerOptionPart.StickDeadZone, Config.LookDeadzone.InnerRadius * 100);
        if (Config.FieldOfViewDegrees > 0)
        {
            Offer(PlayerOptionPart.FieldOfView, Config.FieldOfViewDegrees);
        }
        if (Config.MovesCamera)
        {
            Offer(PlayerOptionPart.CameraMotion);
        }
        look = service.ReadLook();
    }

    public FpsInput(FpsInputConfig? config = null, PhysicalInputState? physical = null)
    {
        Config = config ?? FpsInputConfig.Standard;
        Physical = physical ?? new PhysicalInputState();
        ValidateConfig(Config);
    }

    public FpsInputConfig Config { get; }
    public PhysicalInputState Physical { get; }

    /// <summary>The player's keys, for walking and for the game's own actions.</summary>
    public PlayerControls Controls => controls
        ?? throw new InvalidOperationException("These controls were made without the engine, so they have no actions.");

    /// <summary>Walking's own actions, for a prompt or another action that follows one; none where its bindings have no key.</summary>
    public InputAction? Forward { get; }
    public InputAction? Back { get; }
    public InputAction? Left { get; }
    public InputAction? Right { get; }
    public InputAction? Jump { get; }
    public InputAction? Crouch { get; }
    public InputAction? Sprint { get; }
    public InputAction? Use { get; }

    /// <summary>
    /// How much of the view's own movement the player wants, from 0 to 1: scale a head bob
    /// (<see cref="FirstPerson.HeadBob.Amount"/>), a shake or a sway by it.
    /// </summary>
    public float CameraMotion => look.CameraMotion;

    /// <summary>
    /// How wide to draw a view the game wants <paramref name="degrees"/> wide: as wide as the player chose for its
    /// normal view, and narrowed or widened from there as far as the game's own would be, so that zooming in brings
    /// things as much closer.
    /// </summary>
    public float FieldOfView(float degrees)
    {
        if (look.FieldOfViewDegrees <= 0 || Config.FieldOfViewDegrees <= 0)
        {
            return degrees;
        }
        float wider = HalfWidth(look.FieldOfViewDegrees) / HalfWidth(Config.FieldOfViewDegrees);
        return float.RadiansToDegrees(2 * MathF.Atan(HalfWidth(degrees) * wider));
    }

    /// <summary>
    /// Consumes raw physical facts then reads the selected FPS controls for this update.
    /// Pass the update's simulation seconds, or its <see cref="ProductUpdateFacts.HostElapsedSeconds"/>
    /// when look must keep its speed while gameplay time holds or slows the world.
    /// </summary>
    public FpsInputFrame Consume(ReadOnlySpan<ProductInputEvent> events, float simulationDeltaSeconds)
    {
        Physical.Consume(events);
        controls?.Consume(events);
        look = service?.ReadLook() ?? look;
        return Read(simulationDeltaSeconds);
    }

    /// <summary>Reads retained controls. Controller look is integrated by the supplied seconds; pointer input is not.</summary>
    public FpsInputFrame Read(float simulationDeltaSeconds)
    {
        FpsInputBindings bindings = Config.Bindings;
        Vector2 keyboardMovement = new(
            Axis(Held(Right, bindings.RightKey), Held(Left, bindings.LeftKey)),
            Axis(Held(Forward, bindings.ForwardKey), Held(Back, bindings.BackwardKey)));
        Vector2 moving = new(Physical.Axis(bindings.MoveHorizontalAxis), Physical.Axis(bindings.MoveVerticalAxis));
        Vector2 looking = new(Physical.Axis(bindings.LookHorizontalAxis), Physical.Axis(bindings.LookVerticalAxis));
        if (look.SticksSwapped)
        {
            (moving, looking) = (looking, moving);
        }
        moving.Y *= bindings.InvertMoveVerticalAxis ? -1f : 1f;
        Vector2 controllerLook = AnalogInput.ApplyRadialDeadzone(looking, DeadZone(Config.LookDeadzone));
        Vector2 controllerLookRadians = new(
            controllerLook.X * Config.ControllerHorizontalRadiansPerSecond * look.StickSpeed * simulationDeltaSeconds,
            controllerLook.Y * Config.ControllerVerticalRadiansPerSecond * look.StickSpeed * simulationDeltaSeconds);

        return new FpsInputFrame(
            AnalogInput.CombineMovement(keyboardMovement, AnalogInput.ApplyRadialDeadzone(moving, DeadZone(Config.MoveDeadzone))),
            Held(Jump, bindings.JumpKey, bindings.JumpButton),
            Pressed(Jump, bindings.JumpKey, bindings.JumpButton),
            Held(Crouch, bindings.CrouchKey, bindings.CrouchButton),
            Held(Sprint, bindings.SprintKey, bindings.SprintButton),
            Held(Use, bindings.UseKey, bindings.UseButton),
            Pressed(Use, bindings.UseKey, bindings.UseButton),
            Physical.PointerDelta,
            controllerLookRadians);
    }

    /// <summary>Takes walking and the game's actions off the options menu. What the player chose stays kept.</summary>
    public void Dispose()
    {
        controls?.Dispose();
        parts?.Dispose();
    }

    private InputAction? Walking(
        string name, string label, KeyboardControl key, ControllerButton button = ControllerButton.None, PlayerActionSwitching switching = default) =>
        key == KeyboardControl.None && button == ControllerButton.None
            ? null
            : new InputAction(name, label, key, button) { Group = MovementGroup, Sets = Config.Sets, Switching = switching };

    private void Offer(PlayerOptionPart part, double start = 0) => service!.UsePart(new PlayerOptionPartRequest(parts!, part, start));

    private bool Held(InputAction? action, KeyboardControl key, ControllerButton button = ControllerButton.None) =>
        controls is null ? Physical.Held(key) || Physical.Held(button) : action is not null && controls.Held(action);

    private bool Pressed(InputAction? action, KeyboardControl key, ControllerButton button) =>
        controls is null ? Physical.Pressed(key) || Physical.Pressed(button) : action is not null && controls.Pressed(action);

    private RadialDeadzone DeadZone(RadialDeadzone own) =>
        look.StickDeadZone < 0 ? own : own with { InnerRadius = MathF.Min(look.StickDeadZone, own.OuterRadius - SmallestReach) };

    private static float HalfWidth(float degrees) => MathF.Tan(float.DegreesToRadians(degrees) / 2);

    /// <summary>
    /// Applies pointer and controller look separately through <see cref="Look.IntegrateClamped"/>.
    /// Pointer sensitivity remains radians per pointer unit; right-stick values remain radians per second before frame integration.
    /// </summary>
    public LookReceipt IntegrateLook(LookState state, FpsInputFrame frame)
    {
        LookConfig pointerLook = Config.PointerLookConfig with
        {
            HorizontalRadiansPerUnit = Config.PointerLookConfig.HorizontalRadiansPerUnit * look.MouseSpeed,
            VerticalRadiansPerUnit = Config.PointerLookConfig.VerticalRadiansPerUnit * look.MouseSpeed,
            InvertVertical = Config.PointerLookConfig.InvertVertical != look.MouseInverted,
        };
        LookReceipt pointer = Look.IntegrateClamped(new LookRequest(state, frame.PointerDelta, pointerLook));
        LookConfig controllerLookConfig = new(
            1f, 1f,
            Config.PointerLookConfig.MinimumPitchRadians,
            Config.PointerLookConfig.MaximumPitchRadians,
            Config.PointerLookConfig.MaximumDeltaRadians,
            Config.InvertControllerHorizontal,
            Config.InvertControllerVertical != look.StickInverted,
            Config.PointerLookConfig.WrapYaw);
        return Look.IntegrateClamped(new LookRequest(pointer.After, frame.ControllerLookRadians, controllerLookConfig)) with { Before = state };
    }

    private static float Axis(bool positive, bool negative) => positive == negative ? 0f : positive ? 1f : -1f;

    private static void ValidateConfig(FpsInputConfig config)
    {
        ValidateDeadzone(config.MoveDeadzone);
        ValidateDeadzone(config.LookDeadzone);
        if (Look.Diagnose(new LookRequest(default, Vector2.Zero, config.PointerLookConfig)) != LookDiagnostic.Accepted)
        {
            throw new ArgumentOutOfRangeException(nameof(config), "Pointer look configuration must be accepted by Look.");
        }
        if (!float.IsFinite(config.ControllerHorizontalRadiansPerSecond)
            || !float.IsFinite(config.ControllerVerticalRadiansPerSecond)
            || config.ControllerHorizontalRadiansPerSecond < 0f
            || config.ControllerVerticalRadiansPerSecond < 0f)
        {
            throw new ArgumentOutOfRangeException(nameof(config), "Controller look sensitivity must be finite radians per second and non-negative.");
        }
    }

    private static void ValidateDeadzone(RadialDeadzone deadzone)
    {
        if (!float.IsFinite(deadzone.InnerRadius) || !float.IsFinite(deadzone.OuterRadius) || !float.IsFinite(deadzone.Exponent)
            || deadzone.InnerRadius < 0f || deadzone.InnerRadius >= deadzone.OuterRadius || deadzone.OuterRadius > 1f || deadzone.Exponent <= 0f)
        {
            throw new ArgumentOutOfRangeException(nameof(deadzone), "Dead zone inner radius must be below outer in [0, 1], and exponent must be positive.");
        }
    }
}
