namespace Rusty.Engine.Allocation.Example;

/// <summary>A HUD rebuilt every update: its value, its comparison and its publish allocate nothing.</summary>
internal static class UiAllocations
{
    private const int InventoryRows = 40;

    internal static void Measure(IEngineContext engine)
    {
        using UiStream stream = engine.Ui.OpenStream(new("allocation.hud", "allocation.hud.v1"));
        UiProjectionPublisher publisher = new(engine.Ui, stream);
        UiValueBuilder builder = new();
        uint[] rows = new uint[InventoryRows];
        double health = 0;
        int published = 0;

        void Publish()
        {
            builder.Clear();
            for (int row = 0; row < rows.Length; row++)
                rows[row] = builder.Object(("name", builder.String("Torch")), ("count", builder.Number(row)));
            uint root = builder.Object(
                ("health", builder.Number(health)),
                ("alive", builder.Boolean(true)),
                ("target", builder.Null()),
                ("inventory", builder.Array(rows)));
            if (publisher.Publish(builder, root)) published++;
        }

        Allocation.Require("HUD publish, a value changed", () => { health++; Publish(); });
        int changes = published;
        Allocation.Require("HUD publish, nothing changed", Publish);
        if (changes != (int)health || published != changes)
            throw new InvalidOperationException($"{health} changes published {changes} times, and {published - changes} unchanged ones did.");
    }
}
