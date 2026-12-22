namespace Rusty.Engine;

/// <summary>
/// The structured value one <see cref="UiProjection"/> carries: nodes, the edges to their children, the
/// root's index and the UTF-8 text the nodes name. <see cref="UiValueBuilder"/> writes one, or
/// <see cref="UiValues.FromJson"/> from JSON; a product lays out no nodes itself.
/// </summary>
public sealed class UiValue
{
    public UiValue(ReadOnlyMemory<StructuredValueNode> nodes, ReadOnlyMemory<uint> edges, uint root, ReadOnlyMemory<byte> utf8) =>
        Set(nodes, edges, root, utf8);

    public ReadOnlyMemory<StructuredValueNode> Nodes { get; private set; }
    public ReadOnlyMemory<uint> Edges { get; private set; }
    public uint Root { get; private set; }
    public ReadOnlyMemory<byte> Utf8 { get; private set; }

    /// <summary>Points a value its publisher owns at the next contents, so publishing allocates none.</summary>
    internal void Set(ReadOnlyMemory<StructuredValueNode> nodes, ReadOnlyMemory<uint> edges, uint root, ReadOnlyMemory<byte> utf8)
    {
        Nodes = nodes;
        Edges = edges;
        Root = root;
        Utf8 = utf8;
    }
}
