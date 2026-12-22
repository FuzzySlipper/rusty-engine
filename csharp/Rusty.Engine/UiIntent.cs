using System.Diagnostics.CodeAnalysis;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization.Metadata;

namespace Rusty.Engine;

/// <summary>
/// One intent the product's UI claims with a payload, as the project declares it:
/// <c>&lt;RustyEngineProductInputIntent Include="name" Value="payload:contract" /&gt;</c>. It picks its own
/// events out of an update's input and reads what they carry.
/// </summary>
public sealed class UiIntent
{
    private readonly byte[] _name;
    private readonly byte[] _payloadContract;

    public UiIntent(string name, string payloadContract)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(name);
        ArgumentException.ThrowIfNullOrWhiteSpace(payloadContract);
        Name = name;
        PayloadContract = payloadContract;
        _name = Encoding.UTF8.GetBytes(name);
        _payloadContract = Encoding.UTF8.GetBytes(payloadContract);
    }

    public string Name { get; }

    public string PayloadContract { get; }

    /// <summary>Whether <paramref name="input"/> is this intent, carrying a payload of this contract.</summary>
    public bool Matches(in ProductInputEvent input) =>
        input.ValueKind == InputValueKind.ProductPayload
        && input.Intent.Span.SequenceEqual(_name)
        && input.PayloadContract.Span.SequenceEqual(_payloadContract);

    /// <summary>The payload's bytes as the UI sent them, or false for any other input.</summary>
    public bool TryRead(in ProductInputEvent input, out ReadOnlyMemory<byte> payload)
    {
        bool matches = Matches(input);
        payload = matches ? input.PayloadData : default;
        return matches;
    }

    /// <summary>
    /// The payload's JSON as a <typeparamref name="T"/>, or false for any other input. JSON of another shape,
    /// null included, throws <see cref="JsonException"/>: the UI that sends it ships with the product.
    /// </summary>
    public bool TryRead<T>(in ProductInputEvent input, JsonTypeInfo<T> type, [NotNullWhen(true)] out T? payload)
    {
        ArgumentNullException.ThrowIfNull(type);
        payload = default;
        if (!Matches(input)) return false;
        payload = JsonSerializer.Deserialize(input.PayloadData.Span, type)
            ?? throw new JsonException($"UI intent {Name} ({PayloadContract}) carried JSON null.");
        return true;
    }
}
