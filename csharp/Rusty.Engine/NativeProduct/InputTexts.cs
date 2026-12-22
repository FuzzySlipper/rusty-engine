namespace Rusty.Engine.NativeProduct;

/// <summary>
/// The names input events repeat: contexts, control labels, mapping ids, intents and payload contracts. Each
/// is copied out of native memory once and handed out again whenever an event names it, so events allocate
/// nothing for them. The product's input declarations and the Engine's controls bound how many there are.
/// </summary>
internal sealed unsafe class InputTexts
{
    private readonly Dictionary<byte[], byte[]>.AlternateLookup<ReadOnlySpan<byte>> _texts =
        new Dictionary<byte[], byte[]>(new ByteComparer()).GetAlternateLookup<ReadOnlySpan<byte>>();

    internal ReadOnlyMemory<byte> Copy(byte* source, nuint length)
    {
        if (length == 0) return default;
        ReadOnlySpan<byte> text = new(source, checked((int)length));
        if (_texts.TryGetValue(text, out byte[]? copy)) return copy;
        copy = text.ToArray();
        _texts[copy] = copy;
        return copy;
    }

    private sealed class ByteComparer : IEqualityComparer<byte[]>, IAlternateEqualityComparer<ReadOnlySpan<byte>, byte[]>
    {
        public bool Equals(byte[]? left, byte[]? right) => left.AsSpan().SequenceEqual(right);
        public int GetHashCode(byte[] value) => GetHashCode(value.AsSpan());
        public bool Equals(ReadOnlySpan<byte> alternate, byte[] other) => alternate.SequenceEqual(other);
        public byte[] Create(ReadOnlySpan<byte> alternate) => alternate.ToArray();

        public int GetHashCode(ReadOnlySpan<byte> value)
        {
            HashCode hash = new();
            hash.AddBytes(value);
            return hash.ToHashCode();
        }
    }
}
