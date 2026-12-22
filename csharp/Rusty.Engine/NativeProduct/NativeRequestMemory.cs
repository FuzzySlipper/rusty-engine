using System.Buffers;
using System.Runtime.CompilerServices;
using System.Text;

namespace Rusty.Engine.NativeProduct;

/// <summary>
/// What one Engine call writes its request into: native copies of its streams and text, and pins on the
/// caller's own memory. Native code reads a request only during the call, so the next call on the same thread
/// writes over it, and once a thread's memory holds its largest request, calls allocate nothing. Each thread
/// has its own, and a call made while another on the thread is still open writes after what that one wrote, so
/// no two live calls share any of it.
/// </summary>
internal readonly unsafe ref struct NativeRequestMemory
{
    private readonly ThreadMemory _memory;
    private readonly byte[] _block;
    private readonly int _used, _pinned;

    private NativeRequestMemory(ThreadMemory memory)
    {
        _memory = memory;
        _block = memory.Block;
        _used = memory.Used;
        _pinned = memory.Pins.Count;
        memory.Open++;
    }

    /// <summary>Opens the calling thread's memory for one call, which disposes it when native code returns.</summary>
    internal static NativeRequestMemory Enter() => new(ThreadMemory.Current ??= new ThreadMemory());

    public void Dispose()
    {
        for (int index = _memory.Pins.Count; index > _pinned; index--)
        {
            _memory.Pins[index - 1].Dispose();
            _memory.Pins.RemoveAt(index - 1);
        }
        if (--_memory.Open == 0) _memory.Reset();
        // A block this call outgrew stays readable for the calls around it, and is let go with the last of them.
        else if (_memory.Block == _block) _memory.Used = _used;
    }

    /// <summary>Room for a stream of <paramref name="count"/> elements; null for an empty one.</summary>
    internal T* Take<T>(int count) where T : unmanaged => count == 0 ? null : (T*)_memory.Take(checked(count * sizeof(T)));

    internal NativeUtf8Slice Utf8(string value, [CallerArgumentExpression(nameof(value))] string? argument = null)
    {
        ArgumentNullException.ThrowIfNull(value, argument);
        int length = Encoding.UTF8.GetByteCount(value);
        byte* bytes = Take<byte>(length);
        Encoding.UTF8.GetBytes(value, new Span<byte>(bytes, length));
        return new NativeUtf8Slice { bytes = bytes, len = (nuint)length };
    }

    internal NativeByteSlice Bytes(ReadOnlyMemory<byte> value) => new() { bytes = Pin(value), len = (nuint)value.Length };

    /// <summary>The caller's own bytes, for the Engine to fill during the call.</summary>
    internal NativeWritableByteSlice WritableBytes(Memory<byte> value) => new() { bytes = Pin<byte>(value), len = (nuint)value.Length };

    /// <summary>The caller's own elements, held in place until the call returns; null for an empty stream.</summary>
    internal T* Pin<T>(ReadOnlyMemory<T> value) where T : unmanaged
    {
        if (value.IsEmpty) return null;
        MemoryHandle pin = value.Pin();
        _memory.Pins.Add(pin);
        return (T*)pin.Pointer;
    }

    private sealed class ThreadMemory
    {
        private const int FirstBlockBytes = 4096;
        // The widest field an ABI struct has.
        private const int Alignment = sizeof(ulong);
        // A thread that once sent more than this, a level's meshes say, does not keep the room for it.
        private const int KeptBytes = 16 * 1024 * 1024;

        [ThreadStatic] internal static ThreadMemory? Current;

        // Blocks that filled up during the open calls, which still point into them.
        private readonly List<byte[]> _outgrown = [];
        internal readonly List<MemoryHandle> Pins = [];
        internal byte[] Block = NewBlock(FirstBlockBytes);
        internal int Used, Open;

        internal byte* Take(int bytes)
        {
            int start = Align(Used);
            if (bytes > Block.Length - start)
            {
                _outgrown.Add(Block);
                Block = NewBlock((int)Math.Min(2L * Math.Max(bytes, Block.Length), Array.MaxLength));
                start = Align(0);
            }
            Used = start + bytes;
            return Address(Block) + start;
        }

        internal void Reset()
        {
            Used = 0;
            if (_outgrown.Count > 0) _outgrown.Clear();
            if (Block.Length > KeptBytes) Block = NewBlock(FirstBlockBytes);
        }

        private int Align(int used)
        {
            nuint address = (nuint)Address(Block) + (nuint)used;
            return used + (int)((Alignment - address % Alignment) % Alignment);
        }

        private static byte[] NewBlock(int bytes) => GC.AllocateUninitializedArray<byte>(bytes, pinned: true);

        private static byte* Address(byte[] block) => (byte*)Unsafe.AsPointer(ref block[0]);
    }
}
