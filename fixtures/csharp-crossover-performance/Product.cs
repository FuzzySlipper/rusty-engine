using Rusty.Engine;

namespace CsharpCrossoverPerformance;

/// <summary>Small one-step workload shared by the CoreCLR and NativeAOT crossover probes.</summary>
public sealed class Product : IEngineProduct
{
    private readonly IEngineContext _engine;
    private readonly UiStream _stream;
    private readonly UiProjectionPublisher _ui;
    private readonly UiValueBuilder _value = new();
    private ulong _publishes;

    public Product(ProductCreateContext context)
    {
        _engine = context.Engine;
        _stream = _engine.Ui.OpenStream(new UiStreamRequest(
            "crossover-performance",
            "crossover.performance.v1"));
        _ui = new(_engine.Ui, _stream);
    }

    public void Start() => Publish();

    public ProductUpdateResult Update(ProductUpdate update)
    {
        Publish();
        return ProductUpdateResult.None;
    }

    public void Pause() { }
    public void Resume() { }
    public void Restart() { }
    public void Shutdown() { }
    public void Dispose() => _stream.Dispose();

    private void Publish()
    {
        _value.Clear();
        _ui.Publish(_value, _value.Number(_publishes++));
    }
}
