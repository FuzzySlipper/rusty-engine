using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using Rusty.Engine;

/// <summary>A UI value reads back as the JSON it stands for, and a UI intent takes only its own payload.</summary>
internal static class UiExercise
{
    private static readonly UiIntent Take = new("container.take", "container.take.v1");

    public static void Run()
    {
        UiValueBuilder builder = new();
        uint shared = builder.Number(3);
        UiValue built = builder.Build(builder.Object(
            ("title", builder.String("Café")),
            ("open", builder.Boolean(true)),
            ("none", builder.Null()),
            ("first", shared),
            ("second", shared),
            ("rows", builder.Array(shared, builder.Object(), builder.Array()))));
        const string Expected = """{"title":"Caf\u00E9","open":true,"none":null,"first":3,"second":3,"rows":[3,{},[]]}""";
        Require(Read(built)!.ToJsonString() == Expected, "a built value did not read back");
        Require(Read(UiValues.FromJson(JsonNode.Parse(Expected)))!.ToJsonString() == Expected, "a value from JSON did not read back");
        Require(Read(UiValues.FromJson(null)) is null, "JSON null did not read back");

        // Far more than the builder's first storage, and nothing of what it held before.
        builder.Clear();
        string longText = new('x', 5_000);
        uint[] many = [.. Enumerable.Range(0, 500).Select(index => builder.Number(index))];
        JsonNode grown = Read(builder.Build(builder.Object(("many", builder.Array(many)), ("text", builder.String(longText)))))!;
        Require(grown["many"]!.AsArray().Count == many.Length && (double)grown["many"]![499]! == 499 && (string)grown["text"]! == longText,
            "a grown value did not read back");
        builder.Clear();
        Refuses<ArgumentOutOfRangeException>(() => builder.Object(("stale", 0u)), "a cleared value was taken as a field");

        ProductInputEvent take = Claim("container.take", "container.take.v1", """{"item":"Key"}""");
        Require(Take.TryRead(take, UiExerciseJson.Default.TakeItem, out TakeItem? item) && item.Item == "Key", "a UI intent did not read its payload");
        Require(Take.TryRead(take, out ReadOnlyMemory<byte> payload) && payload.Equals(take.PayloadData), "a UI intent did not hand over its payload's bytes");
        foreach (ProductInputEvent other in new[]
        {
            Claim("container.close", "container.take.v1", "{}"),
            Claim("container.take", "container.take.v2", "{}"),
            take with { ValueKind = InputValueKind.Digital },
            default,
        })
            Require(!Take.Matches(other) && !Take.TryRead(other, out _) && !Take.TryRead(other, UiExerciseJson.Default.TakeItem, out _),
                "a UI intent took another input");
        Refuses<JsonException>(() => Take.TryRead(Claim("container.take", "container.take.v1", "null"), UiExerciseJson.Default.TakeItem, out _),
            "a UI intent took JSON null for a payload");
    }

    private static ProductInputEvent Claim(string intent, string contract, string json) => default(ProductInputEvent) with
    {
        Kind = InputEventKind.DirectProductPayload,
        ValueKind = InputValueKind.ProductPayload,
        Intent = Encoding.UTF8.GetBytes(intent),
        PayloadContract = Encoding.UTF8.GetBytes(contract),
        PayloadData = Encoding.UTF8.GetBytes(json),
    };

    /// <summary>What the Engine reads out of a value, as its service decodes the nodes.</summary>
    private static JsonNode? Read(UiValue value) => Read(value, value.Root);

    private static JsonNode? Read(UiValue value, uint index)
    {
        StructuredValueNode node = value.Nodes.Span[(int)index];
        ReadOnlySpan<uint> children = value.Edges.Span.Slice((int)node.FirstEdge, (int)node.ChildCount);
        switch (node.Kind)
        {
            case StructuredValueKind.Bool: return node.BoolValue != 0;
            case StructuredValueKind.Number: return node.NumberValue;
            case StructuredValueKind.String: return Text(value, node.TextOffset, node.TextLen);
            case StructuredValueKind.Array:
                JsonArray items = [];
                foreach (uint child in children) items.Add(Read(value, child));
                return items;
            case StructuredValueKind.Object:
                JsonObject fields = [];
                foreach (uint child in children)
                {
                    StructuredValueNode field = value.Nodes.Span[(int)child];
                    fields.Add(Text(value, field.KeyOffset, field.KeyLen), Read(value, child));
                }
                return fields;
            default: return null;
        }
    }

    private static string Text(UiValue value, uint offset, uint length) =>
        Encoding.UTF8.GetString(value.Utf8.Span.Slice((int)offset, (int)length));

    private static void Refuses<TException>(Action action, string message) where TException : Exception
    {
        try { action(); }
        catch (TException) { return; }
        throw new InvalidOperationException(message);
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}

internal sealed record TakeItem(string Item);

[JsonSourceGenerationOptions(PropertyNamingPolicy = JsonKnownNamingPolicy.CamelCase)]
[JsonSerializable(typeof(TakeItem))]
internal sealed partial class UiExerciseJson : JsonSerializerContext;
