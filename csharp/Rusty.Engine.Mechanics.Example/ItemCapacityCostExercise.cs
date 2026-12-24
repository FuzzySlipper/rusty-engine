using Rusty.Engine.Entities;
using Rusty.Engine.Mechanics;

/// <summary>
/// Items of one definition that weigh differently, and an item whose weight
/// changes while carried: inventory capacity follows each item's own costs.
/// </summary>
internal static class ItemCapacityCostExercise
{
    private const ulong LanternWeight = 10;
    private const ulong HeavyLanternWeight = 40;
    private const ulong PackLimit = 60;
    private const ulong WagonLimit = 30;

    public static void Run()
    {
        CapacityMetricId weight = CapacityMetricId.Parse("cost-weight");
        CapacityMetricId bulk = CapacityMetricId.Parse("cost-bulk");
        EntityId pack = new(81);
        EntityId wagon = new(82);
        EntityId heavy = new(90);
        EntityId plain = new(91);
        ItemDefinition lantern = new(
            ItemDefinitionId.Parse("cost-lantern"),
            ItemKind.Unique,
            maximumQuantity: 1,
            capacityCosts: [new ItemCapacityCost(weight, LanternWeight)],
            equipment: new ItemEquipmentPolicy(requiredSlots: 1));
        EquipmentSlotDefinition hand = new(EquipmentSlotId.Parse("cost-hand"));

        var store = new InventoryStore();
        store.RegisterInventory(new InventoryState(pack, [new InventoryCapacityLimit(weight, PackLimit)]));
        store.RegisterEquipment(new EquipmentState(pack));
        store.RegisterInventory(new InventoryState(wagon, [new InventoryCapacityLimit(weight, WagonLimit)]));

        // Same definition, different weights.
        store.MaterializeUnique(new ItemState(heavy, lantern, [new ItemCapacityCost(weight, HeavyLanternWeight)]), pack);
        store.MaterializeUnique(new ItemState(plain, lantern), pack);
        Require(Weight(store, pack, weight) == HeavyLanternWeight + LanternWeight, "per-item costs were not counted");
        // A state read from a store carries the unique items' costs in that store; another store
        // that admits it counts only the stacks, because it holds none of those items.
        Require(store.TryGetInventory(pack, out InventoryState? packSnapshot), "the pack inventory was missing");
        var other = new InventoryStore();
        other.RegisterInventory(packSnapshot!);
        Require(Weight(other, pack, weight) == 0, "an admitted inventory kept another store's unique-item costs");
        Require(store.TryGetItem(heavy, out ItemState? heavyState) && heavyState!.Definition == lantern
            && heavyState.CapacityCosts.Single().Units == HeavyLanternWeight,
            "an item with its own costs lost its definition or costs");

        // Changed while equipped; equipment, containment and definition stay.
        store.Equip(pack, plain, [hand]);
        ulong packRevision = store.View(pack).InventoryRevision;
        ItemCapacityCostReceipt heavier = store.SetCapacityCosts(plain, [new ItemCapacityCost(weight, 20)]);
        Require(heavier.Container == pack && heavier.CapacityBefore.Single().Used == 50
            && heavier.CapacityAfter.Single().Used == PackLimit
            && store.View(pack).InventoryRevision == packRevision + 1,
            "a live cost change was not admitted against its container");
        Require(store.TryGetEquipment(pack, out EquipmentState? equipped) && equipped!.ContainsItem(plain)
            && store.TryGetContainer(plain, out EntityId container) && container == pack,
            "a cost change moved or unequipped the item");

        // A change the container cannot hold is refused and changes nothing.
        ExpectUnchangedRefusal(store, MechanicsRefusal.Capacity,
            () => store.SetCapacityCosts(plain, [new ItemCapacityCost(weight, 21)]),
            "a cost change beyond the container's capacity was admitted");
        Require(Weight(store, pack, weight) == PackLimit, "a refused cost change changed capacity");
        store.SetCapacityCosts(plain, [new ItemCapacityCost(weight, 1), new ItemCapacityCost(weight, 2)]);
        Require(Weight(store, pack, weight) == HeavyLanternWeight + 3,
            "a cost list naming a metric twice did not count both costs");

        // Null returns to the definition's costs; an empty list costs nothing.
        store.SetCapacityCosts(plain, null);
        Require(Weight(store, pack, weight) == HeavyLanternWeight + LanternWeight
            && store.TryGetItem(plain, out ItemState? cleared) && cleared!.CapacityCostOverride is null,
            "clearing did not return to the definition's costs");
        store.SetCapacityCosts(plain, []);
        Require(Weight(store, pack, weight) == HeavyLanternWeight, "an empty cost list was counted");
        store.SetCapacityCosts(plain, [new ItemCapacityCost(bulk, 3)]);
        Require(Weight(store, pack, weight) == HeavyLanternWeight
            && store.View(pack).Capacity.Single(usage => usage.Metric == bulk).Used == 3,
            "an item's own metric was not counted");

        // Transfer admits the item's own weight at the destination.
        ExpectUnchangedRefusal(store, MechanicsRefusal.Capacity, () => store.TransferUnique(heavy, pack, wagon),
            "a transfer beyond the destination's capacity was admitted");
        using (InventoryEdit edit = store.Prepare())
        {
            edit.SetCapacityCosts(heavy, [new ItemCapacityCost(weight, 25)]);
            edit.TransferUnique(heavy, pack, wagon);
            Require(Weight(store, pack, weight) == HeavyLanternWeight, "an unpublished edit changed the store");
            edit.Publish();
        }
        Require(Weight(store, wagon, weight) == 25 && Weight(store, pack, weight) == 0,
            "a cost change and transfer in one edit did not apply together");

        // A product save stores each item's own costs and restores them.
        var saved = store.ItemEntities
            .Select(item => store.TryGetItem(item, out ItemState? state) && store.TryGetContainer(item, out EntityId owner)
                ? (state!, owner)
                : throw new InvalidOperationException("an item lost its state"))
            .ToArray();
        var restored = new InventoryStore();
        restored.RegisterInventory(new InventoryState(pack, [new InventoryCapacityLimit(weight, PackLimit)]));
        restored.RegisterInventory(new InventoryState(wagon, [new InventoryCapacityLimit(weight, WagonLimit)]));
        foreach ((ItemState state, EntityId owner) in saved)
            restored.RestoreUnique(new ItemState(state.Entity, state.Definition, state.CapacityCostOverride), owner);
        Require(restored.View(pack).Capacity.SequenceEqual(store.View(pack).Capacity)
            && restored.View(wagon).Capacity.SequenceEqual(store.View(wagon).Capacity),
            "restored items did not keep their own costs");

        RestoreAboveALoweredLimit(weight, lantern);

        LeaveATooHeavyItemBehind(weight, lantern);

        // Removing an item removes its own weight.
        store.DestroyUnique(heavy);
        Require(Weight(store, wagon, weight) == 0, "a destroyed item still weighed");
        ExpectUnchangedRefusal(store, MechanicsRefusal.NotFound, () => store.SetCapacityCosts(heavy, null),
            "a destroyed item's costs were changed");
        Console.WriteLine("passed: unique items carry their own capacity costs through change, equipment, transfer, refusal and restore");
    }

    /// <summary>A save with stacks and unique items comes back whole after the product lowered the limit.</summary>
    private static void RestoreAboveALoweredLimit(CapacityMetricId weight, ItemDefinition lantern)
    {
        EntityId owner = new(83);
        EntityId kept = new(92);
        EntityId heavy = new(93);
        EntityId found = new(94);
        ItemDefinition apple = new(
            ItemDefinitionId.Parse("cost-apple"),
            ItemKind.Fungible,
            maximumQuantity: 99,
            capacityCosts: [new ItemCapacityCost(weight, 1)]);
        InventoryStackId apples = InventoryStackId.Parse("apples");
        var store = new InventoryStore();
        store.RegisterInventory(InventoryState.Restore(
            owner, [new InventoryStackCapture(apples, apple, 9)], [new InventoryCapacityLimit(weight, 12)]));

        // An item new to the game is still refused, on the store and on an edit.
        ExpectUnchangedRefusal(store, MechanicsRefusal.Capacity,
            () => store.MaterializeUnique(new ItemState(kept, lantern), owner),
            "a new item was admitted above the limit");
        store.RestoreUnique(new ItemState(kept, lantern), owner);
        using (InventoryEdit edit = store.Prepare())
        {
            edit.RestoreUnique(new ItemState(heavy, lantern, [new ItemCapacityCost(weight, HeavyLanternWeight)]), owner);
            edit.Publish();
        }
        Require(Weight(store, owner, weight) == 9 + LanternWeight + HeavyLanternWeight
            && store.View(owner).UniqueItems.Count == 2,
            "a save above a lowered limit did not come back whole");

        ExpectUnchangedRefusal(store, MechanicsRefusal.AlreadyPresent,
            () => store.RestoreUnique(new ItemState(kept, lantern), owner),
            "one item was restored twice");
        ExpectUnchangedRefusal(store, MechanicsRefusal.Capacity,
            () => store.Grant(owner, apple, apples, 1),
            "a restored inventory grew further above its limit");
        ExpectUnchangedRefusal(store, MechanicsRefusal.Capacity,
            () => store.MaterializeUnique(new ItemState(found, lantern), owner),
            "a restored inventory took a new item above its limit");
        store.Consume(owner, apples, 9);
        store.DestroyUnique(heavy);
        Require(Weight(store, owner, weight) == LanternWeight, "a restored inventory could not shed its load");
    }

    /// <summary>An edit reads the costs it gave its items, and so moves only what fits.</summary>
    private static void LeaveATooHeavyItemBehind(CapacityMetricId weight, ItemDefinition lantern)
    {
        EntityId chest = new(84);
        EntityId pack = new(85);
        EntityId changed = new(95);
        EntityId added = new(96);
        var store = new InventoryStore();
        store.RegisterInventory(new InventoryState(chest));
        store.RegisterInventory(new InventoryState(pack, [new InventoryCapacityLimit(weight, 30)]));
        store.MaterializeUnique(new ItemState(changed, lantern), chest);

        using (InventoryEdit edit = store.Prepare())
        {
            Require(!edit.TryGetItem(added, out ItemState? absent) && absent is null, "an edit reported an item it does not have");
            edit.MaterializeUnique(new ItemState(added, lantern, [new ItemCapacityCost(weight, 35)]), chest);
            edit.SetCapacityCosts(changed, [new ItemCapacityCost(weight, 25)]);
            foreach ((EntityId item, ulong units) in new[] { (added, 35UL), (changed, 25UL) })
            {
                Require(edit.TryGetItem(item, out ItemState? state) && state!.CapacityCosts.Single().Units == units,
                    "an edit did not report its item as the edit left it");
                if (state!.CapacityCosts.Single().Units <= 30) edit.TransferUnique(item, chest, pack);
            }

            Require(!store.TryGetItem(added, out _)
                && store.TryGetItem(changed, out ItemState? before) && before!.CapacityCosts.Single().Units == LanternWeight,
                "an unpublished edit changed the store's items");
            edit.Publish();
        }
        Require(Weight(store, pack, weight) == 25 && Weight(store, chest, weight) == 35,
            "the edit did not leave the too-heavy item behind");
    }

    private static ulong Weight(InventoryStore store, EntityId owner, CapacityMetricId metric) =>
        store.View(owner).Capacity.Single(usage => usage.Metric == metric).Used;

    private static void ExpectUnchangedRefusal(InventoryStore store, MechanicsRefusal reason, Action action, string message)
    {
        ulong revision = store.Revision;
        try
        {
            action();
        }
        catch (MechanicsException exception) when (exception.Reason == reason)
        {
            Require(store.Revision == revision, $"{message} (the store revision changed)");
            return;
        }

        throw new InvalidOperationException(message);
    }

    private static void Require(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }
}
