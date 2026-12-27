using System.Numerics;
using System.Runtime.InteropServices;
using System.Text;

namespace Rusty.Engine.NativeProduct;

/// <summary>
/// The conversions whose safe type is written by hand, and the scalars. The binding generator adds the ABI's own
/// enums and structs, and calls these by the same names.
/// </summary>
internal static unsafe partial class NativeConversions
{
    private const int FeedbackTextBytes = 96;
    private static readonly UTF8Encoding StrictUtf8 = new(false, true);

    // Clips and their events come round again, so each name is one string. The content a game loads bounds how many there are.
    [ThreadStatic] private static HashSet<string>? feedbackTexts;

    internal static string FromNative(NativeAnimationFeedbackText value)
    {
        if (value.len > FeedbackTextBytes) throw new InvalidOperationException("Inline animation feedback text exceeded its ABI bound.");
        Span<char> read = stackalloc char[FeedbackTextBytes];
        read = read[..StrictUtf8.GetChars(MemoryMarshal.CreateReadOnlySpan(ref value.bytes.e0, (int)value.len), read)];
        HashSet<string>.AlternateLookup<ReadOnlySpan<char>> known = (feedbackTexts ??= new(StringComparer.Ordinal)).GetAlternateLookup<ReadOnlySpan<char>>();
        if (known.TryGetValue(read, out string? text)) return text;
        text = read.ToString();
        feedbackTexts.Add(text);
        return text;
    }

    internal static NativeAnimationFeedbackText ToNative(string value) => throw new NotSupportedException("Animation feedback text is observation-only.");

    internal static string CopyUtf8(NativeUtf8Slice value)
    {
        if (value.len == 0) return string.Empty;
        if (value.bytes is null) throw new InvalidOperationException("Native UTF-8 slice had length without bytes.");
        return StrictUtf8.GetString(new ReadOnlySpan<byte>(value.bytes, checked((int)value.len)));
    }

    private static ReadOnlyMemory<byte> CopyBytes(NativeByteSlice value)
    {
        if (value.len == 0) return ReadOnlyMemory<byte>.Empty;
        if (value.bytes is null) throw new InvalidOperationException("Native byte slice had length without bytes.");
        return new ReadOnlySpan<byte>(value.bytes, checked((int)value.len)).ToArray();
    }

    internal static NativeVec2 ToNative(Vector2 value) => new() { x = value.X, y = value.Y };
    internal static Vector2 FromNative(NativeVec2 value) => new(value.x, value.y);
    internal static NativeVec3 ToNative(Vector3 value) => new() { x = value.X, y = value.Y, z = value.Z };
    internal static Vector3 FromNative(NativeVec3 value) => new(value.x, value.y, value.z);
    internal static NativeVec4 ToNative(Vector4 value) => new() { x = value.X, y = value.Y, z = value.Z, w = value.W };
    internal static Vector4 FromNative(NativeVec4 value) => new(value.x, value.y, value.z, value.w);
    internal static NativeQuat ToNative(Quaternion value) => new() { x = value.X, y = value.Y, z = value.Z, w = value.W };
    internal static Quaternion FromNative(NativeQuat value) => new(value.x, value.y, value.z, value.w);

    internal static byte ToNativeBool(bool value) => value ? (byte)1 : (byte)0;
    internal static bool FromNativeBool(byte value) => value != 0;

    internal static byte ToNative(byte value) => value;
    internal static byte FromNative(byte value) => value;
    internal static short ToNative(short value) => value;
    internal static short FromNative(short value) => value;
    internal static ushort ToNative(ushort value) => value;
    internal static ushort FromNative(ushort value) => value;
    internal static int ToNative(int value) => value;
    internal static int FromNative(int value) => value;
    internal static uint ToNative(uint value) => value;
    internal static uint FromNative(uint value) => value;
    internal static long ToNative(long value) => value;
    internal static long FromNative(long value) => value;
    internal static ulong ToNative(ulong value) => value;
    internal static ulong FromNative(ulong value) => value;
    internal static nuint ToNative(nuint value) => value;
    internal static nuint FromNative(nuint value) => value;
    internal static float ToNative(float value) => value;
    internal static float FromNative(float value) => value;
    internal static double ToNative(double value) => value;
    internal static double FromNative(double value) => value;
}
