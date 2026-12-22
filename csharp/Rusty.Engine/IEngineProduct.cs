using Rusty.Engine.Debugging;

namespace Rusty.Engine;

/// <summary>What a product implements: the Engine creates it, runs its updates and disposes it.</summary>
public interface IEngineProduct : IDisposable
{
    void Start();
    ProductUpdateResult Update(ProductUpdate update);
    void Pause();
    void Resume();
    void Restart();
    void Shutdown();
    void HandlePausedIntents(ReadOnlySpan<ProductInputEvent> intents) { }
}

/// <summary>What the product's constructor receives.</summary>
public sealed class ProductCreateContext
{
    public ProductCreateContext(IEngineContext engine, ProductContent content, ProductInputConfiguration input, DebugExecutionContext? debugging = null, PreparationJobs? jobs = null)
    {
        Engine = engine ?? throw new ArgumentNullException(nameof(engine));
        Content = content ?? throw new ArgumentNullException(nameof(content));
        Input = input ?? throw new ArgumentNullException(nameof(input));
        Debugging = debugging ?? new DebugExecutionContext();
        Jobs = jobs ?? new PreparationJobs();
    }

    public IEngineContext Engine { get; }
    public ProductContent Content { get; }
    public ProductInputConfiguration Input { get; }
    public DebugExecutionContext Debugging { get; }

    /// <summary>The product's worker lane: pure preparation jobs run beside the update, cancelled by Restart and Shutdown.</summary>
    public PreparationJobs Jobs { get; }
}

/// <summary>One update's facts, input and re-admitted content; its spans last for the update alone.</summary>
public readonly ref struct ProductUpdate
{
    public ProductUpdate(ProductUpdateFacts facts, ReadOnlySpan<ProductInputEvent> input) : this(facts, input, default) { }

    public ProductUpdate(ProductUpdateFacts facts, ReadOnlySpan<ProductInputEvent> input, ReadOnlySpan<ContentChange> contentChanges)
    {
        Facts = facts;
        Input = input;
        ContentChanges = contentChanges;
    }

    public ProductUpdateFacts Facts { get; }
    public ReadOnlySpan<ProductInputEvent> Input { get; }

    /// <summary>Live loose content files `rusty dev` re-admitted since the last update, with their new identity. <see cref="ProductContent"/> already reads the new bytes.</summary>
    public ReadOnlySpan<ContentChange> ContentChanges { get; }
}

public readonly record struct ProductRuntimeBinding(ulong InstanceId, ulong Generation, ulong ControlRevision);
