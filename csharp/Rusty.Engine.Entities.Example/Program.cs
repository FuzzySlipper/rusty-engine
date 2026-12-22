using System.Buffers;
using System.Numerics;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.Json.Serialization.Metadata;
using Rusty.Engine;
using Rusty.Engine.Entities;
using Rusty.Engine.Mechanics;
using Rusty.Engine.Persistence;
using Rusty.Engine.StateMachine;
using Rusty.Engine.Testing;
using MechanicsStackingPolicy = Rusty.Engine.Mechanics.MechanicsStackingPolicy;
using StateMachineDefinition = Rusty.Engine.StateMachine.StateMachineDefinition;
using StateMachineInstance = Rusty.Engine.StateMachine.StateMachineInstance;
using StateMachineTransition = Rusty.Engine.StateMachine.StateMachineTransition;
using StateMachineTransitionReceipt = Rusty.Engine.StateMachine.StateMachineTransitionReceipt;
using StateMachineTransitionRequest = Rusty.Engine.StateMachine.StateMachineTransitionRequest;

// This executable is a deliberately broad managed-helper proof harness. It is not a recommended
// product architecture or a template for assembling unrelated gameplay domains in one program.

const uint HealthLocalComponentId = 1;
const uint ArmorLocalComponentId = 2;
const int InitialHealth = 10;
const int InitialArmor = 3;

var health = ComponentType<Health>.Create(
    ProductComponentKeys.Create(HealthLocalComponentId),
    validator: ValidateHealth);
var armor = ComponentType<Armor>.Create(ProductComponentKeys.Create(ArmorLocalComponentId));
using var world = new EntityStore([EngineComponentTypes.Transform, EngineComponentTypes.CharacterMotion, health, armor]);

EntityId actor = world.Create();
EntityId pack = world.Create();
EntityId pouch = world.Create(EntityLifecycle.Disabled);
ContainmentReceipt contained = world.SetContainment(pouch, pack);
Require(contained.Changed && world.TryGetContainedIn(pouch, out EntityId container) && container == pack,
    "canonical containment did not preserve its parent");
Require(world.ContainedEntities(pack).SequenceEqual([pouch]), "reverse containment was not deterministic");
Throws(() => world.SetContainment(pack, pouch), "containment cycle was not rejected");
world.ClearContainment(pouch);
world.SetContainment(pouch, pack);
Require(world.TryGetContainedIn(pouch, out container) && container == pack, "explicit reparenting lost containment");
world.Set(actor, health, new Health(InitialHealth));
Throws(() => world.Set(actor, health, new Health(-1)), "typed component validator did not reject invalid state");
world.Set(actor, armor, new Armor(InitialArmor));

ulong revisionBeforeEdit = world.Revision;
EntityBatchReceipt receipt = world.Commit(new EntityBatch().Set(actor, health, new Health(6)));
Require(receipt.RevisionBefore == revisionBeforeEdit && receipt.RevisionAfter == revisionBeforeEdit + 1,
    "a one-write batch should advance the change counter once");
world.SetLifecycle(actor, EntityLifecycle.Disabled);
Require(world.Query(health).Count == 0, "disabled entities are omitted from normal queries");
Require(world.Query(health, includeDisabled: true).Single().Value.Current == 6, "typed replacement did not commit");
Require(world.Query(health, armor, includeDisabled: true).Single().Second.Current == InitialArmor, "two-component query did not join typed columns");
Throws(
    () => world.Commit(new EntityBatch()
        .Set(actor, health, new Health(4))
        .Set(new EntityId(999), health, new Health(1))),
    "a batch must report its failing write");
Require(world.Get(actor, health).Current == 4, "writes before the failing one stay applied");
world.SetLifecycle(actor, EntityLifecycle.Active);
world.Set(actor, health, new Health(InitialHealth));
Require(world.Diagnostics().Components.Single(component => component.Key == health.Key).ValueCount == 1, "diagnostics lost the component table");

ClassComponentExercise.Run();
ActorExercise.Run();
ExercisePreparedValueEdits();
ExerciseManagedMechanics();
ExerciseManagedStateMachine();

// The adapters and stores that call the Engine run against its own services, in process.
string saves = Directory.CreateTempSubdirectory("rusty-entities-example-").FullName;
try
{
    using EngineTestHost host = EngineTestHost.Create(new EngineTestHostOptions { PersistenceRoot = saves });
    host.Call(engine => MechanicsPersistenceExercise.Run(engine.Persistence));
    host.Call(engine => ExerciseJsonPersistence(engine.Persistence));
    host.Call(engine => ExerciseEntityPersistence(engine.Persistence, world, actor, health));
    host.Call(ExerciseSpatialEntityProjection);
    host.Call(ExerciseCharacterEntityComposition);
    host.Call(ExerciseAppearanceEntityComposition);
    host.Call(ExerciseWorldOriginEntityComposition);
    host.Call(ExerciseMotionEntityComposition);
    host.Call(ExerciseKinematicEntityComposition);
    host.Call(ExerciseDynamicsEntityComposition);
}
finally
{
    Directory.Delete(saves, recursive: true);
}

// Writes bytes no codec made, as a damaged save would hold them.
static void SaveRaw(IPersistenceService persistence, string scope, string key, ReadOnlyMemory<byte> payload)
{
    using PersistenceStore raw = persistence.OpenStore(new(scope));
    persistence.Save(new(raw, key, PersistenceRevisionGuard.Any, 0, payload));
}

static SpatialSession OpenSession(IEngineContext engine) => engine.Spatial.CreateSession(new(1, 16, VoxelSurfaceMode.GreedyCubes));

static void Require(bool condition, string message)
{
    if (!condition)
    {
        throw new InvalidOperationException(message);
    }
}

static void Throws(Action action, string message)
{
    try
    {
        action();
    }
    catch (Exception exception) when (exception is InvalidOperationException or ArgumentException or ObjectDisposedException or EngineCallException)
    {
        return;
    }
    throw new InvalidOperationException(message);
}

static bool IsOrWrapsProbe(Exception? error)
{
    for (Exception? current = error; current is not null; current = current.InnerException)
    {
        if (current is ResolverProbeException)
        {
            return true;
        }
    }
    return false;
}

static void ExercisePreparedValueEdits()
{
    ComponentType<ReferenceComponent> references = ComponentType<ReferenceComponent>.Create(ProductComponentKeys.Create(90));
    ComponentType<int> values = ComponentType<int>.Create(ProductComponentKeys.Create(91));
    using var store = new EntityStore([references, values]);
    EntityId entity = store.Create();
    int[] source = [1];
    store.Set(entity, references, new ReferenceComponent(source));
    source[0] = 99;
    Require(store.Get(entity, references).Values[0] == 99, "ordinary values must retain C# nested reference semantics");
    store.Commit(new EntityBatch().Set(entity, values, 4));
    Require(store.Get(entity, values) == 4, "a batch write did not apply");
    Require(ReferenceEquals(store.Get(entity, references).Values, source), "a batch write copied an unrelated family");
    store.Dispose();
    Throws(() => store.Diagnostics(), "disposed store allowed diagnostics");
}

static void ValidateHealth(in Health health)
{
    if (health.Current < 0)
    {
        throw new ArgumentOutOfRangeException(nameof(health), "Health cannot be negative.");
    }
}

static void ExerciseEntityPersistence(
    IPersistenceService persistence,
    EntityStore world,
    EntityId actor,
    ComponentType<Health> health)
{
    using var store = new ProductStateStore<EntityCheckpoint>(
        persistence, "entities-example", new EntityCheckpointCodec());
    PersistenceSaveReceipt saved = store.Save("checkpoint", new EntityCheckpoint(world.Get(actor, health).Current));
    Require(saved.Outcome == PersistenceSaveOutcome.Saved,
        "the ordinary save did not report success");
    world.Set(actor, health, new Health(4));
    ProductStateLoad<EntityCheckpoint> loaded = store.Load("checkpoint");
    Require(loaded.Present && loaded.State.Health == InitialHealth && loaded.Revision == saved.Revision,
        "product-owned persistence did not decode the selected value with its revision");
    // This product owns the adoption. For a multi-object save, build and validate
    // a replacement graph before swapping its owner; the byte store never rolls back gameplay.
    world.Set(actor, health, new Health(loaded.State.Health));
    Require(world.Get(actor, health).Current == InitialHealth,
        "explicit product adoption did not apply the loaded value");
    // A guard refuses to overwrite a revision the caller has not read.
    store.Save("checkpoint", new EntityCheckpoint(InitialHealth), PersistenceRevisionGuard.Exact, loaded.Revision);
    PersistenceSaveReceipt stale = store.Save("checkpoint", new EntityCheckpoint(1), PersistenceRevisionGuard.Exact, loaded.Revision);
    Require(stale.Outcome == PersistenceSaveOutcome.RevisionConflict && store.Load("checkpoint").State.Health == InitialHealth,
        "a stale revision guard did not reach storage");
    // Absent keys report absent, and malformed bytes fail in the codec rather than partially succeeding.
    ProductStateLoad<EntityCheckpoint> missing = store.Load("never-saved");
    Require(!missing.Present && missing.Revision == 0,
        "a missing save did not report absent");
    SaveRaw(persistence, "entities-example", "corrupt", new byte[] { 0xFF, 0xFF });
    Exception? malformed = null;
    try
    {
        store.Load("corrupt");
    }
    catch (InvalidOperationException error) when (error.Message.Contains("unexpected length", StringComparison.Ordinal))
    {
        malformed = error;
    }
    Require(malformed is not null, "malformed current bytes did not fail in the codec");
}

static void ExerciseJsonPersistence(IPersistenceService persistence)
{
    var log = new QuestLog
    {
        Title = "Harbor Lights",
        Objectives =
        [
            new QuestObjective { Name = "Light the beacon", Done = true },
            new QuestObjective { Name = "Return to the harbor", Done = false },
        ],
        Reputation = new Dictionary<string, int> { ["harbor"] = 3, ["beacon"] = 1 },
    };
    // The payload stays focused on product state, without storage compatibility
    // metadata or a migration branch.
    string json = JsonSerializer.Serialize(log, QuestLogJsonContext.Default.QuestLog);
    Require(!json.Contains("schema", StringComparison.OrdinalIgnoreCase)
        && !json.Contains("migrat", StringComparison.OrdinalIgnoreCase)
        && !json.Contains("fingerprint", StringComparison.OrdinalIgnoreCase),
        "the example save shape smuggled in versioning vocabulary");

    using var store = new ProductStateStore<QuestLog>(
        persistence, "json-example",
        new JsonProductStateCodec<QuestLog>(QuestLogJsonContext.Default.QuestLog));
    PersistenceSaveReceipt saved = store.Save("quest", log);
    Require(saved.Outcome == PersistenceSaveOutcome.Saved,
        "the JSON save did not report success");
    ProductStateLoad<QuestLog> loaded = store.Load("quest");
    QuestLog? quest = loaded.State;
    Require(loaded.Present && loaded.Revision == saved.Revision && quest is not null
        && quest.Title == "Harbor Lights"
        && quest.Objectives.Count == 2
        && quest.Objectives[0].Name == "Light the beacon" && quest.Objectives[0].Done
        && !quest.Objectives[1].Done
        && quest.Reputation["harbor"] == 3 && quest.Reputation["beacon"] == 1,
        "the JSON roundtrip did not preserve nested data and collections");

    ProductStateLoad<QuestLog> missing = store.Load("never-saved");
    Require(!missing.Present && missing.Revision == 0, "a missing JSON save did not report absent");
    SaveRaw(persistence, "json-example", "corrupt", "{not json"u8.ToArray());
    JsonException? malformed = null;
    try
    {
        store.Load("corrupt");
    }
    catch (JsonException error)
    {
        malformed = error;
    }
    Require(malformed is not null, "invalid JSON did not fail with an understandable error");
    SaveRaw(persistence, "json-example", "nulldoc", "null"u8.ToArray());
    InvalidOperationException? nullDoc = null;
    try
    {
        store.Load("nulldoc");
    }
    catch (InvalidOperationException error) when (error.Message.Contains("decoded to null", StringComparison.Ordinal))
    {
        nullDoc = error;
    }
    Require(nullDoc is not null, "a JSON null document did not fail the load");

    // The options overload is CoreCLR convenience over reflection-based metadata: prove it
    // resolves the right type and honors its options through public behavior. Trailing commas
    // decode only because AllowTrailingCommas flows through; default options would throw.
    using var trailingStore = new ProductStateStore<QuestLog>(
        persistence, "json-example",
        new JsonProductStateCodec<QuestLog>(new JsonSerializerOptions { AllowTrailingCommas = true }));
    SaveRaw(persistence, "json-example", "trailing", """{"Title":"Seeded","Objectives":[],"Reputation":{},}"""u8.ToArray());
    ProductStateLoad<QuestLog> trailing = trailingStore.Load("trailing");
    Require(trailing.Present && trailing.State is not null && trailing.State.Title == "Seeded",
        "the options-based codec did not honor its serialization options");

    // The caller's configured chain is consulted before any reflection fallback: a resolver
    // that explodes on consultation must surface its own failure, not a metadata error.
    var probeOptions = new JsonSerializerOptions();
    var probe = new ExplodingResolver();
    probeOptions.TypeInfoResolverChain.Add(probe);
    Exception? probeFailure = null;
    try
    {
        _ = new JsonProductStateCodec<QuestLog>(probeOptions);
    }
    catch (Exception error)
    {
        probeFailure = error;
    }
    Require(probe.Consulted && IsOrWrapsProbe(probeFailure),
        "the configured resolver was not consulted first");

    // Null options mean the shared defaults; reflection still resolves the shape.
    using var defaultStore = new ProductStateStore<QuestLog>(
        persistence, "json-example",
        new JsonProductStateCodec<QuestLog>((JsonSerializerOptions?)null));
    SaveRaw(persistence, "json-example", "defaulted", """{"Title":"Defaulted","Objectives":[],"Reputation":{}}"""u8.ToArray());
    ProductStateLoad<QuestLog> defaulted = defaultStore.Load("defaulted");
    Require(defaulted.Present && defaulted.State is not null && defaulted.State.Title == "Defaulted",
        "null options did not resolve shared-default metadata");
}

static void ExerciseManagedMechanics()
{
    const long BaseStrength = 10;
    const long StrengthBonus = 5;
    const double BaseSpeed = 2.0;
    const double SpeedBonus = 0.5;
    const long MaximumHealth = 100;
    const long StartingHealth = 80;
    const long HealthSpend = 15;
    const double MaximumStamina = 100.0;
    const double StartingStamina = 60.0;
    const double StaminaSpend = 12.5;

    var strength = new Stat(BaseStrength, minimum: 0, maximum: MaximumHealth);
    strength.AddModifier(StrengthBonus);
    Require(strength.ValueInt64 == BaseStrength + StrengthBonus,
        "ordinary strength modifier did not apply");
    var speed = new Stat(BaseSpeed, minimum: 0, maximum: 10);
    speed.AddModifier(SpeedBonus);
    Require(speed.Value == BaseSpeed + SpeedBonus,
        "ordinary stat did not retain fractional speed");

    var healthTrack = new Track(MaximumHealth, current: StartingHealth);
    double healthSpent = healthTrack.Spend(HealthSpend);
    Require(healthTrack.Value == StartingHealth - HealthSpend && healthSpent == HealthSpend,
        "direct managed track mutation did not update product-owned state");

    var staminaTrack = new Track(MaximumStamina, current: StartingStamina);
    double staminaSpent = staminaTrack.Spend(StaminaSpend);
    Require(Math.Abs(staminaTrack.Value - (StartingStamina - StaminaSpend)) < 0.0001
        && Math.Abs(staminaSpent - StaminaSpend) < 0.0001,
        "direct managed track mutation did not update product-owned state");

    var inventory = new InventoryStore();
    EntityId hero = new(1);
    EntityId chest = new(2);
    EntityId swordEntity = new(3);
    CapacityMetricId weight = CapacityMetricId.Parse("weight");
    ItemClassificationId weapon = ItemClassificationId.Parse("weapon");
    SourceDefinitionId swordSource = SourceDefinitionId.Parse("sword-source");
    ItemDefinition potion = new(
        ItemDefinitionId.Parse("potion"),
        ItemKind.Fungible,
        maximumQuantity: 20,
        capacityCosts: [new ItemCapacityCost(weight, 1)]);
    ItemDefinition sword = new(
        ItemDefinitionId.Parse("sword"),
        ItemKind.Unique,
        maximumQuantity: 1,
        classifications: [weapon],
        capacityCosts: [new ItemCapacityCost(weight, 3)],
        equipment: new ItemEquipmentPolicy(1),
        sourceDefinitions: [swordSource]);

    inventory.RegisterInventory(new InventoryState(
        hero,
        [new InventoryCapacityLimit(weight, 20)]));
    inventory.RegisterEquipment(new EquipmentState(hero));
    inventory.RegisterInventory(new InventoryState(
        chest,
        [new InventoryCapacityLimit(weight, 20)]));

    InventoryStackId heroPotions = InventoryStackId.Parse("hero-potions");
    InventoryMutationReceipt potions = inventory.Grant(hero, potion, heroPotions, 3);
    Require(potions.AfterQuantity == 3, "managed inventory did not grant the requested stack");
    inventory.MaterializeUnique(new ItemState(swordEntity, sword), hero);
    EquipmentSlotDefinition mainHand = new(
        EquipmentSlotId.Parse("main-hand"),
        [weapon]);
    EquipmentMutationReceipt equipped = inventory.Equip(hero, swordEntity, [mainHand]);
    Require(equipped.SourceActivations.Count == 1
        && inventory.View(hero).UniqueItems.Single().Entity == swordEntity,
        "managed equipment did not publish the equipped item and its source activation");

    Throws(
        () => inventory.TransferUnique(swordEntity, hero, chest),
        "managed inventory allowed an equipped unique item to transfer");
    inventory.Unequip(hero, swordEntity);
    ItemTransferReceipt transferred = inventory.TransferUnique(swordEntity, hero, chest);
    Require(transferred.ToOwner == chest
        && inventory.View(chest).UniqueItems.Single().Entity == swordEntity,
        "managed inventory did not transfer the unequipped unique item");

    InventoryEdit candidate = inventory.Prepare();
    InventoryStackId chestPotionStack = InventoryStackId.Parse("chest-potions");
    InventoryMutationReceipt chestPotions = candidate.Grant(chest, potion, chestPotionStack, 2);
    candidate.Publish();
    Require(chestPotions.AfterQuantity == 2 && inventory.View(chest).Stacks.Single().Quantity == 2,
        "managed inventory candidate did not publish one atomic product mutation");
}

static void ExerciseManagedStateMachine()
{
    const ulong MachineId = 1;
    const ulong IdleState = 0;
    const ulong ActiveState = 1;

    var definition = new StateMachineDefinition(
        MachineId,
        [IdleState, ActiveState],
        [new StateMachineTransition(IdleState, ActiveState), new StateMachineTransition(ActiveState, IdleState)]);
    StateMachineInstance instance = definition.CreateInstance(IdleState);
    StateMachineTransitionReceipt transition = definition.Transition(
        instance,
        new StateMachineTransitionRequest(IdleState, ActiveState, ExpectedRevision: 0));
    Require(transition.Instance.Current == ActiveState && transition.Revision == 1,
        "direct managed state-machine transition did not return the updated caller-owned value");
    Throws(
        () => definition.Transition(instance, new StateMachineTransitionRequest(ActiveState, IdleState)),
        "managed state-machine accepted a transition from a mismatched current state");
}

static void ExerciseWorldOriginEntityComposition(IEngineContext engine)
{
    const uint GlobalPositionLocalComponentId = 40;
    var globalPositions = ComponentType<WorldOriginGlobalPosition>.Create(
        ProductComponentKeys.Create(GlobalPositionLocalComponentId));
    using var world = new EntityStore([EngineComponentTypes.Transform, EngineComponentTypes.CharacterMotion, globalPositions]);
    EntityId entity = world.Create();
    world.Set(entity, EngineComponentTypes.Transform, new Transform(
        new Vector3(100.0f, 2.0f, -3.0f), Quaternion.Identity, new Vector3(2.0f, 3.0f, 4.0f)));
    world.Set(entity, globalPositions, new WorldOriginGlobalPosition(100, 2, -3, 0.0, 0.0, 0.0));
    world.Set(entity, EngineComponentTypes.CharacterMotion, default(CharacterMotion) with
    {
        SupportEntityPresent = true,
        SupportEntity = 9,
        SupportPreviousTranslation = new Vector3(100.0f, 1.0f, 0.0f),
        SupportPreviousRotation = Quaternion.Identity,
        FallOriginY = 2.0f,
        PeakY = 2.0f,
    });
    using SpatialSession session = OpenSession(engine);
    var adapter = new EntityOriginRebaser(world, engine.WorldOrigin, session, globalPositions);

    using EntityOriginRebaserPrepared prepared = adapter.Prepare(100, 0, 0);
    Require(prepared.Receipt.Affected.Length == 1
        && prepared.Receipt.Affected.Span[0].EntityId == entity.Value,
        "world-origin prepare did not retain one deterministic root fact");
    EntityOriginRebaserCommitReceipt committed = prepared.Commit();
    Require(committed.Native.OriginAfterCellX == 100
        && world.Get(entity, EngineComponentTypes.Transform).Translation.X == 0.0f,
        "world-origin commit did not pair the native receipt with one managed transform batch");
    Require(committed.Native.LocalDelta == new Vector3(-100.0f, 0.0f, 0.0f)
        && world.Get(entity, EngineComponentTypes.CharacterMotion).SupportPreviousTranslation == new Vector3(0.0f, 1.0f, 0.0f),
        "world-origin commit left stored character motion in the old frame");

    // A root 20 km from the next target lies outside the envelope: without
    // opting in the prepare refuses; opting in leaves it out by name, rebases
    // the other root, and leaves the excluded root's motion as it was.
    EntityId distant = world.Create();
    world.Set(distant, EngineComponentTypes.Transform, new Transform(new Vector3(20_000.0f, 0.0f, 0.0f), Quaternion.Identity, Vector3.One));
    world.Set(distant, globalPositions, new WorldOriginGlobalPosition(20_100, 0, 0, 0.0, 0.0, 0.0));
    world.Set(distant, EngineComponentTypes.CharacterMotion, default(CharacterMotion) with
    {
        SupportEntityPresent = true,
        SupportEntity = 9,
        SupportPreviousTranslation = new Vector3(20_000.0f, 1.0f, 0.0f),
        SupportPreviousRotation = Quaternion.Identity,
    });
    Throws(() => adapter.Prepare(200, 0, 0), "an out-of-envelope root did not refuse the rebase without opting in");
    using (EntityOriginRebaserPrepared partial = adapter.Prepare(200, 0, 0, excludeOutsideEnvelope: true))
    {
        Require(partial.Receipt.Affected.Length == 1
            && partial.Receipt.Affected.Span[0].EntityId == entity.Value
            && partial.Receipt.Excluded.Length == 1
            && partial.Receipt.Excluded.Span[0].EntityId == distant.Value,
            "the prepare did not exclude the distant root by name");
        EntityOriginRebaserCommitReceipt partialCommit = partial.Commit();
        Require(partialCommit.Native.ExcludedEntityCount == 1
            && world.Get(entity, EngineComponentTypes.Transform).Translation.X == -100.0f
            && world.Get(entity, EngineComponentTypes.CharacterMotion).SupportPreviousTranslation.X == -100.0f
            && world.Get(distant, EngineComponentTypes.Transform).Translation.X == 20_000.0f
            && world.Get(distant, EngineComponentTypes.CharacterMotion).SupportPreviousTranslation.X == 20_000.0f,
            "the commit did not rebase only the included root and its motion");
    }
}

static void ExerciseMotionEntityComposition(IEngineContext engine)
{
    using var world = new EntityStore([EngineComponentTypes.Transform, EngineComponentTypes.SpatialCollider]);
    EntityId mover = world.Create();
    EntityId wall = world.Create();
    world.Set(mover, EngineComponentTypes.Transform, new Transform(
        Vector3.Zero, Quaternion.Identity, Vector3.One));
    world.Set(mover, EngineComponentTypes.SpatialCollider, new SpatialCollider(
        new Vector3(-0.5f), new Vector3(0.5f), 0, 0, true, false, false));
    world.Set(wall, EngineComponentTypes.Transform, new Transform(
        new Vector3(2.0f, 0.0f, 0.0f), Quaternion.Identity, Vector3.One));
    world.Set(wall, EngineComponentTypes.SpatialCollider, new SpatialCollider(
        new Vector3(-0.5f), new Vector3(0.5f), 0, 0, true, true, false));
    var adapter = new EntityMotionResolver(world, engine.Motion, EngineComponentTypes.SpatialCollider);

    EntityMotionResolverReceipt moved = adapter.Resolve(mover, new Vector3(1.0f, 0.0f, 0.0f));
    Require(moved.Resolution.Outcome == MotionOutcome.Moved
        && world.Get(mover, EngineComponentTypes.Transform).Translation.X == 1.0f,
        "motion adapter did not apply the pure candidate transform in one managed batch");
}

static void ExerciseKinematicEntityComposition(IEngineContext engine)
{
    using var world = new EntityStore([
        EngineComponentTypes.Transform,
        EngineComponentTypes.Kinematic,
        EngineComponentTypes.SpatialCollider]);
    EntityId mover = world.Create();
    EntityId selectedPeer = world.Create();
    EntityId blocker = world.Create();
    world.Set(mover, EngineComponentTypes.Transform, new Transform(Vector3.Zero, Quaternion.Identity, Vector3.One));
    world.Set(mover, EngineComponentTypes.Kinematic, new Kinematic(new Vector3(0.4f), new Vector3(2.0f, 0.0f, 2.0f)));
    world.Set(mover, EngineComponentTypes.SpatialCollider, new SpatialCollider(new Vector3(-0.4f), new Vector3(0.4f), 0, 0, true, false, false));
    world.Set(selectedPeer, EngineComponentTypes.Transform, new Transform(new Vector3(1.0f, 0.0f, 0.0f), Quaternion.Identity, Vector3.One));
    world.Set(selectedPeer, EngineComponentTypes.Kinematic, new Kinematic(new Vector3(0.4f), Vector3.Zero));
    world.Set(selectedPeer, EngineComponentTypes.SpatialCollider, new SpatialCollider(new Vector3(-0.4f), new Vector3(0.4f), 0, 0, true, false, false));
    world.Set(blocker, EngineComponentTypes.Transform, new Transform(new Vector3(2.0f, 0.0f, 1.0f), Quaternion.Identity, Vector3.One));
    world.Set(blocker, EngineComponentTypes.Kinematic, new Kinematic(new Vector3(0.4f), Vector3.Zero));
    world.Set(blocker, EngineComponentTypes.SpatialCollider, new SpatialCollider(new Vector3(-0.4f), new Vector3(0.4f), 0, 0, true, false, false));
    using SpatialSession session = OpenSession(engine);
    var adapter = new EntityKinematicMotion(world, engine.Kinematic, EngineComponentTypes.SpatialCollider);

    ulong before = world.Revision;
    EntityKinematicMotionReceipt applied = adapter.Step(
        session,
        deltaSeconds: 1.0f,
        selection: new EntityId[] { mover, selectedPeer });
    Require(applied.Motion.BodiesConsidered == 2
        && applied.Motion.Candidates.Span.Length == 1
        && applied.Motion.Facts.Span.Length == 2
        && applied.Motion.Facts.Span[0].Kind == KinematicMotionFactKind.Blocked
        && applied.Motion.Facts.Span[0].EntityId == mover.Value
        && applied.Motion.Facts.Span[1].Kind == KinematicMotionFactKind.Moved
        && applied.Motion.Facts.Span[1].EntityId == mover.Value,
        "Kinematic step did not preserve deterministic selected blocked and moved facts");
    Require(applied.Managed.RevisionBefore == before
        && applied.Managed.RevisionAfter == before + 2
        && world.Get(mover, EngineComponentTypes.Transform).Translation == new Vector3(2.0f, 0.0f, 0.0f)
        && world.Get(mover, EngineComponentTypes.Kinematic).Velocity == new Vector3(2.0f, 0.0f, 0.0f)
        && world.Get(blocker, EngineComponentTypes.Transform).Translation == new Vector3(2.0f, 0.0f, 1.0f)
        && world.Get(blocker, EngineComponentTypes.Kinematic).Velocity == Vector3.Zero,
        "Kinematic step did not write the mover's transform and velocity while retaining the blocker");

    ulong noOpBefore = world.Revision;
    EntityKinematicMotionReceipt noOp = adapter.Step(
        session,
        1.0f,
        ReadOnlyMemory<EntityId>.Empty);
    Require(noOp.Managed.RevisionBefore == noOpBefore && noOp.Managed.RevisionAfter == noOpBefore,
        "Kinematic empty selected phase changed the managed world revision");
}

static void ExerciseDynamicsEntityComposition(IEngineContext engine)
{
    using var entities = new EntityStore([
        EngineComponentTypes.Transform,
        EngineComponentTypes.DynamicsMotion]);
    EntityId entity = entities.Create();
    entities.Set(entity, EngineComponentTypes.Transform, new Transform(Vector3.Zero, Quaternion.Identity, new Vector3(2.0f, 3.0f, 4.0f)));
    entities.Set(entity, EngineComponentTypes.DynamicsMotion, new DynamicsMotion(Vector3.Zero, Vector3.Zero, false));
    const float StepSeconds = 1.0f / 60.0f;
    const float Force = 3.0f;
    using DynamicsWorld dynamicsWorld = engine.Dynamics.CreateWorld(new(Vector3.Zero));
    using DynamicsBody body = engine.Dynamics.CreateBody(new(dynamicsWorld, new DynamicsBodyConfig(
        new Transform(Vector3.Zero, Quaternion.Identity, Vector3.One), new Vector3(0.5f), 1.0f,
        new DynamicsMassPolicy(DynamicsMassPolicyKind.DeriveFromShapeAndMass, default), default, 0.0f)));
    var adapter = new EntityDynamicsAdapter(entities, engine.Dynamics, dynamicsWorld);

    ulong before = entities.Revision;
    EntityDynamicsAdapterReceipt receipt = adapter.Step(
        stepSeconds: StepSeconds,
        steps: 1,
        bindings: new[] { new DynamicsEntityBinding(entity, body) },
        actions: new[] { new DynamicsEntityAction(entity, new Vector3(Force, 0.0f, 0.0f), Vector3.Zero, Vector3.Zero, Vector3.Zero, true) });
    Require(receipt.Native.Bodies.Length == 1
        && receipt.Native.Bodies.Span[0].Body.Value == body.Handle.Value
        && receipt.Managed.RevisionBefore == before
        && receipt.Managed.RevisionAfter == before + 2
        && entities.Get(entity, EngineComponentTypes.Transform).Translation == receipt.Native.Bodies.Span[0].Readout.Transform.Translation
        && entities.Get(entity, EngineComponentTypes.Transform).Translation.X > 0.0f
        && entities.Get(entity, EngineComponentTypes.Transform).Scale == new Vector3(2.0f, 3.0f, 4.0f)
        && MathF.Abs(entities.Get(entity, EngineComponentTypes.DynamicsMotion).LinearVelocity.X - Force * StepSeconds) < 1e-4f,
        "Dynamics adapter did not write the one correlated native body readout");
}

static void ExerciseSpatialEntityProjection(IEngineContext engine)
{
    using var world = new EntityStore([EngineComponentTypes.Transform, EngineComponentTypes.SpatialCollider]);
    using SpatialSession session = OpenSession(engine);
    var adapter = new EntityTriggerProjection(world, engine.Spatial, session, EngineComponentTypes.SpatialCollider);
    EntityId actor = world.Create();
    world.Set(actor, EngineComponentTypes.Transform, new Transform(
        new Vector3(10f, 2f, -3f),
        Quaternion.Identity,
        new Vector3(2f, 1f, 1f)));
    world.Set(actor, EngineComponentTypes.SpatialCollider,
        new SpatialCollider(
            new Vector3(-1f, -1f, -1f),
            new Vector3(1f, 1f, 1f),
            CollisionGroup: 1,
            CollisionMask: 1,
            Enabled: true,
            StaticCollider: false,
            Trigger: true));

    // Something standing in the actor's trigger enters it.
    engine.Spatial.RegisterTrigger(new(session, actor.Value, "example", "zone", SpatialTriggerGeometry.ActiveCollision));
    var visitor = new SpatialEntityCollider(901, new Vector3(9f, 1f, -4f), new Vector3(10f, 2f, -3f), 1, 1, true, false, false);
    EntityTriggerProjectionReconcileReceipt receipt = adapter.ReconcileTriggers(
        tick: 7,
        cause: SpatialTriggerCause.Movement,
        [visitor]);
    Require(receipt.Entities.Length == 2, "spatial projection did not produce one active entity and the visitor");
    SpatialEntityCollider projected = receipt.Entities.Span[0];
    Require(projected.Entity == actor.Value
        && projected.Min == new Vector3(8f, 1f, -4f)
        && projected.Max == new Vector3(12f, 3f, -2f),
        "spatial projection did not inject the canonical entity identity and transformed bounds");
    Require(receipt.Trigger.Tick == 7
        && receipt.Facts.Length == 1
        && receipt.Facts.Span[0] == new SpatialTriggerFact(true, actor.Value, visitor.Entity, 7, SpatialTriggerCause.Movement),
        "spatial reconciliation did not report the visitor entering the actor's trigger");

    // The public per-entity projection is the one the reconcile applied, with
    // rotation and scale bounded over the box's corners: a quarter turn about
    // Y swaps the scaled x and z extents.
    var turned = new Transform(
        new Vector3(10f, 2f, -3f),
        Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI / 2f),
        new Vector3(2f, 1f, 3f));
    var box = new SpatialCollider(new Vector3(-1f, -1f, -1f), new Vector3(1f, 2f, 1f), 1, 1, true, false, false);
    SpatialEntityCollider projectedTurned = EntityTriggerProjection.Project(actor, turned, box);
    Require(Vector3.Distance(projectedTurned.Min, new Vector3(7f, 1f, -5f)) < 1e-4f
        && Vector3.Distance(projectedTurned.Max, new Vector3(13f, 4f, -1f)) < 1e-4f
        && projectedTurned.Entity == actor.Value
        && !projectedTurned.Trigger,
        $"per-entity projection did not bound the rotated, scaled box: {projectedTurned.Min} .. {projectedTurned.Max}");
    world.Set(actor, EngineComponentTypes.Transform, turned);
    world.Set(actor, EngineComponentTypes.SpatialCollider, box);
    Require(adapter.ReconcileTriggers(8, SpatialTriggerCause.Movement).Entities.Span[0] == projectedTurned
        && adapter.ProjectEntities().Length == 1
        && adapter.ProjectEntities()[0] == projectedTurned,
        "the reconcile and ProjectEntities disagree with the public projection");

    // A caller-projected subject that is not a store entity joins the same
    // reconcile and the same restore baseline, after the store's rows. The
    // restore names the trigger it re-registers as active, so nothing enters.
    world.Set(actor, EngineComponentTypes.SpatialCollider, box with { Trigger = true });
    EntityTriggerProjectionReconcileReceipt withVisitor = adapter.ReconcileTriggers(9, SpatialTriggerCause.Movement, [visitor]);
    Require(withVisitor.Entities.Length == 2
        && withVisitor.Entities.Span[0] == projectedTurned with { Trigger = true }
        && withVisitor.Entities.Span[1] == visitor
        && withVisitor.Facts.Length == 1,
        "a caller-supplied subject did not reach the reconcile after the projected entities");
    EntityTriggerProjectionRestoreReceipt restored = adapter.RestoreTriggers(new ulong[] { actor.Value }, [visitor]);
    Require(restored.Entities.Length == 2
        && restored.Entities.Span[1] == visitor
        && restored.Trigger.RegisteredCount == 1
        && restored.Trigger.ActiveCount == 1
        && restored.Trigger.ActiveOverlapCount == 1
        && adapter.ReconcileTriggers(10, SpatialTriggerCause.Movement, [visitor]).Facts.IsEmpty,
        "the restore baseline was not built from the projection plus the caller's subject");
}

static void ExerciseCharacterEntityComposition(IEngineContext engine)
{
    using var world = new EntityStore([EngineComponentTypes.Transform, EngineComponentTypes.CharacterMotion]);
    _ = world.Create();
    EntityId actor = world.Create();
    Quaternion actorRotation = Quaternion.CreateFromAxisAngle(Vector3.UnitY, MathF.PI / 2.0f);
    Vector3 actorScale = new(2.0f, 3.0f, 4.0f);
    world.Set(actor, EngineComponentTypes.Transform, new Transform(Vector3.Zero, actorRotation, actorScale));
    world.Set(actor, EngineComponentTypes.CharacterMotion, new CharacterMotion(
        Vector3.Zero,
        Vector3.Zero,
        false,
        CharacterStance.Standing,
        0,
        0,
        0,
        false,
        0,
        Vector3.Zero,
        Vector3.Zero,
        Quaternion.Identity,
        Vector3.Zero,
        0,
        0,
        0,
        0));
    using SpatialSession session = OpenSession(engine);
    var adapter = new EntityCharacterController(world, engine.Spatial);
    var command = new CharacterControllerCommand(
        Vector2.Zero, 0, false, false, false, Vector3.Zero, Vector3.Zero, 1.0f / 60.0f, 7);

    ulong before = world.Revision;
    EntityCharacterControllerReceipt receipt = adapter.Step(
        actor,
        session,
        default,
        engine.Spatial.DefaultCharacterControllerConfig(),
        command);
    Require(receipt.Entity == actor
        && receipt.Managed.RevisionBefore == before
        && receipt.Managed.RevisionAfter == before + 2
        && world.Get(actor, EngineComponentTypes.Transform).Translation == receipt.Native.Transform.Translation
        && receipt.Native.Transform.Translation.Y < 0.0f
        && world.Get(actor, EngineComponentTypes.Transform).Rotation == actorRotation
        && world.Get(actor, EngineComponentTypes.Transform).Scale == actorScale
        && world.Get(actor, EngineComponentTypes.CharacterMotion).LastCommandSequence == command.Sequence,
        "character adapter did not preserve a non-native managed identity and transform shape while publishing its returned state");
}

static void ExerciseAppearanceEntityComposition(IEngineContext engine)
{
    using var world = new EntityStore([EngineComponentTypes.Transform]);
    EntityId first = world.Create();
    EntityId second = world.Create();
    world.Set(first, EngineComponentTypes.Transform, new Transform(Vector3.Zero, Quaternion.Identity, Vector3.One));
    world.Set(second, EngineComponentTypes.Transform, new Transform(new Vector3(2, 0, 0), Quaternion.Identity, Vector3.One));
    using Appearance firstHandle = engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Cube, false, new Color(1, 1, 1, 1)));
    using Appearance secondHandle = engine.Graphics.CreatePrimitive(new(PrimitiveGeometry.Sphere, false, new Color(1, 1, 1, 1)));
    var adapter = new EntityGraphicsProjection(world, engine.Graphics);
    EntityGraphicsProjectionEntry[] entries =
    [
        new(second, secondHandle, true, RenderLayer.Debug, first),
        new(first, firstHandle, true, RenderLayer.Scene),
    ];

    EntityGraphicsProjectionReceipt receipt = adapter.Publish(entries);
    Require(receipt.Facts.Span.Length == 2
        && engine.Graphics.ReadPresentation().RetainedObjectCount == 2
        && receipt.Facts.Span[0].ObjectId == second.Value
        && receipt.Facts.Span[0].Appearance == secondHandle
        && receipt.Facts.Span[0].HasParentObject
        && receipt.Facts.Span[0].ParentObjectId == first.Value
        && receipt.Facts.Span[1].ObjectId == first.Value
        && receipt.Facts.Span[1].Appearance == firstHandle
        && !receipt.Facts.Span[1].HasParentObject,
        "graphics adapter did not publish caller-owned handles and hierarchy in the caller's order");

    // The Engine judges the hierarchy against the whole snapshot; the adapter forwards it as given.
    Throws(() => adapter.Publish(new EntityGraphicsProjectionEntry[] { new(second, secondHandle, true, RenderLayer.Debug, new EntityId(999)) }),
        "a parent outside the snapshot was taken");
    engine.Graphics.PublishSnapshot([]);
}

readonly record struct Health(int Current);
readonly record struct Armor(int Current);
readonly record struct ReferenceComponent(int[] Values);
readonly record struct EntityCheckpoint(int Health);

sealed class QuestObjective
{
    public string Name { get; set; } = string.Empty;
    public bool Done { get; set; }
}

sealed class QuestLog
{
    public string Title { get; set; } = string.Empty;
    public List<QuestObjective> Objectives { get; set; } = [];
    public Dictionary<string, int> Reputation { get; set; } = new();
}

[JsonSerializable(typeof(QuestLog))]
internal partial class QuestLogJsonContext : JsonSerializerContext
{
}

/// <summary>Test-only failure proving resolver consultation order.</summary>
sealed class ResolverProbeException : Exception;

/// <summary>Test-only resolver exploding when consulted, instead of covering any type.</summary>
sealed class ExplodingResolver : IJsonTypeInfoResolver
{
    public bool Consulted { get; private set; }

    public JsonTypeInfo? GetTypeInfo(Type type, JsonSerializerOptions options)
    {
        Consulted = true;
        throw new ResolverProbeException();
    }
}

sealed class EntityCheckpointCodec : IProductStateCodec<EntityCheckpoint>
{
    private const int PayloadLength = 1;

    public void Encode(in EntityCheckpoint state, IBufferWriter<byte> destination)
    {
        destination.GetSpan(PayloadLength)[0] = checked((byte)state.Health);
        destination.Advance(PayloadLength);
    }

    public EntityCheckpoint Decode(ReadOnlySpan<byte> payload)
        => payload.Length == PayloadLength
            ? new EntityCheckpoint(payload[0])
            : throw new InvalidOperationException("entity checkpoint payload had an unexpected length");
}
