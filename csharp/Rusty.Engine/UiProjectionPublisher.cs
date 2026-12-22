namespace Rusty.Engine;

/// <summary>
/// Publishes one stream's projection from a <see cref="UiValueBuilder"/>, and only when it differs from the
/// last one published. The Engine sends the UI no unchanged value either way; skipping it here also spares
/// the call, so a projection rebuilt every update costs its comparison while it stands still. The value
/// published lives in this publisher's own storage, which its next projection rewrites: the Engine copies a
/// projection during the call.
/// </summary>
public sealed class UiProjectionPublisher(IUiService ui, UiStream stream)
{
    private readonly IUiService _ui = ui ?? throw new ArgumentNullException(nameof(ui));
    private readonly UiStream _stream = stream ?? throw new ArgumentNullException(nameof(stream));
    private readonly UiValue _value = new(default, default, 0, default);
    private StructuredValueNode[] _nodes = [];
    private uint[] _edges = [];
    private byte[] _utf8 = [];
    private bool _published;

    /// <summary>Publishes the builder's value rooted at <paramref name="root"/> unless it is the one last published.</summary>
    /// <returns>Whether it was published.</returns>
    public bool Publish(UiValueBuilder builder, uint root)
    {
        ArgumentNullException.ThrowIfNull(builder);
        builder.RequireWritten(root, nameof(root));
        if (_published && root == _value.Root
            && builder.Nodes.SequenceEqual(_value.Nodes.Span)
            && builder.Edges.SequenceEqual(_value.Edges.Span)
            && builder.Utf8.SequenceEqual(_value.Utf8.Span))
            return false;

        // A refused publish leaves nothing to compare with, so the same value is tried again.
        _published = false;
        _value.Set(Keep(builder.Nodes, ref _nodes), Keep(builder.Edges, ref _edges), root, Keep(builder.Utf8, ref _utf8));
        _ui.PublishProjection(new UiProjection(_stream, _value));
        _published = true;
        return true;
    }

    private static ReadOnlyMemory<T> Keep<T>(ReadOnlySpan<T> source, ref T[] storage)
    {
        if (source.Length > storage.Length) storage = new T[Math.Max(source.Length, storage.Length * 2)];
        source.CopyTo(storage);
        return storage.AsMemory(0, source.Length);
    }
}
