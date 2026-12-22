using System.Text;

namespace Rusty.Engine;

/// <summary>
/// Writes a <see cref="UiValue"/> from the leaves up: each method adds one value and returns its index,
/// which an enclosing <see cref="Object"/> or <see cref="Array"/> takes. A builder keeps its storage when
/// cleared, so one rebuilt every update grows once and then allocates nothing. Publish it through a
/// <see cref="UiProjectionPublisher"/>, or take a value of its own with <see cref="Build"/>.
/// </summary>
public sealed class UiValueBuilder
{
    private const int InitialNodes = 64;
    private const int InitialUtf8 = 1024;

    private StructuredValueNode[] _nodes = new StructuredValueNode[InitialNodes];
    private uint[] _edges = new uint[InitialNodes];
    private byte[] _utf8 = new byte[InitialUtf8];
    private int _nodeCount, _edgeCount, _utf8Count;

    /// <summary>The nodes written since the builder was made or last cleared.</summary>
    public ReadOnlySpan<StructuredValueNode> Nodes => _nodes.AsSpan(0, _nodeCount);

    /// <summary>The edges written since the builder was made or last cleared.</summary>
    public ReadOnlySpan<uint> Edges => _edges.AsSpan(0, _edgeCount);

    /// <summary>The UTF-8 text written since the builder was made or last cleared.</summary>
    public ReadOnlySpan<byte> Utf8 => _utf8.AsSpan(0, _utf8Count);

    /// <summary>Forgets every value written, keeping the storage for the next.</summary>
    public void Clear() => _nodeCount = _edgeCount = _utf8Count = 0;

    public uint Null() => Add(new() { Kind = StructuredValueKind.Null });

    public uint Boolean(bool value) => Add(new() { Kind = StructuredValueKind.Bool, BoolValue = value ? 1u : 0u });

    public uint Number(double value) => Add(new() { Kind = StructuredValueKind.Number, NumberValue = value });

    public uint String(string value)
    {
        (uint offset, uint length) = Text(value);
        return Add(new() { Kind = StructuredValueKind.String, TextOffset = offset, TextLen = length });
    }

    /// <summary>An object of values already written, its fields in the order given.</summary>
    public uint Object(params ReadOnlySpan<(string Key, uint Value)> fields)
    {
        uint firstEdge = (uint)_edgeCount;
        foreach ((string key, uint value) in fields)
        {
            RequireWritten(value, nameof(fields));
            (uint offset, uint length) = Text(key);
            // The key belongs to this field alone: the value may be another field's or an element too.
            Append(ref _edges, ref _edgeCount, Add(_nodes[value] with { KeyOffset = offset, KeyLen = length }));
        }
        return Add(new() { Kind = StructuredValueKind.Object, FirstEdge = firstEdge, ChildCount = (uint)fields.Length });
    }

    /// <summary>An array of values already written, its elements in the order given.</summary>
    public uint Array(params ReadOnlySpan<uint> values)
    {
        uint firstEdge = (uint)_edgeCount;
        foreach (uint value in values)
        {
            RequireWritten(value, nameof(values));
            Append(ref _edges, ref _edgeCount, value);
        }
        return Add(new() { Kind = StructuredValueKind.Array, FirstEdge = firstEdge, ChildCount = (uint)values.Length });
    }

    /// <summary>A value of its own, copied out of the builder, rooted at <paramref name="root"/>.</summary>
    public UiValue Build(uint root)
    {
        RequireWritten(root, nameof(root));
        return new UiValue(Nodes.ToArray(), Edges.ToArray(), root, Utf8.ToArray());
    }

    internal void RequireWritten(uint value, string argument)
    {
        if (value >= (uint)_nodeCount) throw new ArgumentOutOfRangeException(argument, value, "The value was not written to this builder since it was last cleared.");
    }

    private uint Add(StructuredValueNode node)
    {
        Append(ref _nodes, ref _nodeCount, node);
        return (uint)_nodeCount - 1;
    }

    private (uint Offset, uint Length) Text(string value)
    {
        ArgumentNullException.ThrowIfNull(value);
        Reserve(ref _utf8, _utf8Count + Encoding.UTF8.GetByteCount(value));
        int offset = _utf8Count;
        _utf8Count += Encoding.UTF8.GetBytes(value, _utf8.AsSpan(offset));
        return ((uint)offset, (uint)(_utf8Count - offset));
    }

    private static void Append<T>(ref T[] storage, ref int count, T value)
    {
        Reserve(ref storage, count + 1);
        storage[count++] = value;
    }

    private static void Reserve<T>(ref T[] storage, int needed)
    {
        if (needed > storage.Length) System.Array.Resize(ref storage, Math.Max(needed, storage.Length * 2));
    }
}
