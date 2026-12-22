namespace Rusty.Engine;

public readonly record struct InputBinding(ulong InstanceId, ulong Generation, ulong ControlRevision);

public readonly record struct InputContext(ReadOnlyMemory<byte> Value);

public readonly record struct InputSequence(ulong Value);

/// <summary>One intent the project declares, by its id and the kind of value it carries.</summary>
public readonly record struct ProductInputDescriptor(
    ReadOnlyMemory<byte> Id,
    InputValueKind ValueKind,
    ReadOnlyMemory<byte> PayloadContract);

/// <summary>One physical control and the intent it raises.</summary>
public readonly record struct ProductInputMapping(
    ReadOnlyMemory<byte> Id,
    ReadOnlyMemory<byte> Intent,
    InputTriggerKind TriggerKind,
    InputEdge Edge,
    InputAxis Axis,
    KeyboardControl Keyboard,
    PointerButton PointerButton,
    ControllerButton ControllerButton,
    ControllerAxis ControllerAxis,
    ReadOnlyMemory<KeyboardControl> Chord,
    InputContext Context);

/// <summary>The input the project declares, as the product starts with it.</summary>
public sealed class ProductInputConfiguration
{
    public ProductInputConfiguration(InputBinding binding, InputContext context, ReadOnlyMemory<ProductInputDescriptor> directIntents, ReadOnlyMemory<ProductInputMapping> physicalMappings, InputCursorMode cursorMode = InputCursorMode.PointerLock)
    {
        Binding = binding;
        Context = context;
        DirectIntents = directIntents;
        PhysicalMappings = physicalMappings;
        CursorMode = cursorMode;
    }

    public InputBinding Binding { get; }
    public InputContext Context { get; }
    public ReadOnlyMemory<ProductInputDescriptor> DirectIntents { get; }
    public ReadOnlyMemory<ProductInputMapping> PhysicalMappings { get; }
    public InputCursorMode CursorMode { get; }
}

/// <summary>One input fact: a physical control, or an intent mapped from one or claimed by the UI.</summary>
public readonly record struct ProductInputEvent(
    InputEventKind Kind,
    InputEdge Edge,
    InputDevice Device,
    InputChannel Channel,
    InputAxis Axis,
    KeyboardControl Keyboard,
    PointerButton PointerButton,
    ControllerButton ControllerButton,
    ControllerAxis ControllerAxis,
    InputClearReason ClearReason,
    InputValueKind ValueKind,
    InputPhase Phase,
    InputProvenance Provenance,
    InputBinding Binding,
    InputSequence Sequence,
    InputContext Context,
    float X,
    float Y,
    ReadOnlyMemory<byte> Label,
    ReadOnlyMemory<byte> MappingId,
    ReadOnlyMemory<byte> Intent,
    ReadOnlyMemory<byte> PayloadContract,
    ReadOnlyMemory<byte> PayloadData)
{
    /// <summary>X and Y are a cursor position on the presentation surface, normalized and bottom-left based like a camera viewport: on PointerPosition events, and on PointerButton events while the pointer is not locked.</summary>
    public bool HasPosition { get; init; }
}
