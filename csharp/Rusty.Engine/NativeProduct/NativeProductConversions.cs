namespace Rusty.Engine.NativeProduct;

internal static unsafe partial class NativeConversions
{
    internal static NativeInputMapping ToNative(in ProductInputMapping value, in NativeRequestMemory memory) => new()
    {
        id = memory.Pin(value.Id),
        id_len = (nuint)value.Id.Length,
        intent = memory.Pin(value.Intent),
        intent_len = (nuint)value.Intent.Length,
        trigger_kind = ToNative(value.TriggerKind),
        edge = ToNative(value.Edge),
        axis = ToNative(value.Axis),
        keyboard = ToNative(value.Keyboard),
        pointer_button = ToNative(value.PointerButton),
        controller_button = ToNative(value.ControllerButton),
        controller_axis = ToNative(value.ControllerAxis),
        // Both enums are the ABI's own values as a uint.
        chord = (NativeKeyboardControl*)memory.Pin(value.Chord),
        chord_len = (nuint)value.Chord.Length,
        context = memory.Pin(value.Context.Value),
        context_len = (nuint)value.Context.Value.Length,
    };

    internal static NativeStructuredValue ToNative(UiValue value, in NativeRequestMemory memory) => new()
    {
        // A generated record's fields are its ABI struct's, in order.
        nodes = (NativeStructuredValueNode*)memory.Pin(value.Nodes),
        node_count = (nuint)value.Nodes.Length,
        edges = memory.Pin(value.Edges),
        edge_count = (nuint)value.Edges.Length,
        root = value.Root,
        utf8 = memory.Pin(value.Utf8),
        utf8_len = (nuint)value.Utf8.Length,
    };
}
