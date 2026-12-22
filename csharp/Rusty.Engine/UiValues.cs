using System.Globalization;
using System.Text.Json.Nodes;

namespace Rusty.Engine;

/// <summary>
/// Builds the <see cref="UiValue"/> a <see cref="UiProjection"/> carries from ordinary JSON, for a value
/// published now and then. A projection rebuilt every update uses a <see cref="UiValueBuilder"/>.
/// </summary>
public static class UiValues
{
    /// <summary>The structured form of <paramref name="value"/>; null becomes JSON null.</summary>
    public static UiValue FromJson(JsonNode? value)
    {
        UiValueBuilder builder = new();
        return builder.Build(Add(builder, value));
    }

    private static uint Add(UiValueBuilder builder, JsonNode? value) => value switch
    {
        null => builder.Null(),
        JsonObject members => builder.Object([.. members.Select(member => (member.Key, Add(builder, member.Value)))]),
        JsonArray items => builder.Array([.. items.Select(item => Add(builder, item))]),
        JsonValue scalar when scalar.TryGetValue(out bool flag) => builder.Boolean(flag),
        JsonValue scalar when scalar.TryGetValue(out string? text) => builder.String(text),
        // A node built from an int or long holds that type, not double.
        JsonValue scalar => builder.Number(scalar.TryGetValue(out double exact)
            ? exact
            : double.Parse(scalar.ToJsonString(), CultureInfo.InvariantCulture)),
        _ => throw new ArgumentException($"unsupported JSON node {value.GetType().Name}", nameof(value)),
    };
}
